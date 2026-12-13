use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use ashpd::desktop::{Session, remote_desktop::RemoteDesktop};
use futures_util::StreamExt;
use tokio::sync::Mutex;

use crate::{
    backend::{
        capture::PortalScreenCapture,
        clipboard::DesktopClipboard,
        ei_input::EiInputDriver,
        portal_session::establish_portal_session,
        traits::{BackendError, CoordMapper, InputDriver, Rect, WindowInfo, WindowManager},
        windows_gnome::UbuntuWindowManager,
    },
    config::{AppPaths, SafetyPolicy},
    perception::atspi_tree::{AtspiInspector, UiElement},
    safety::guardrails::{
        check_clipboard_read_allowed, check_element_typing_allowed, check_key_chord_allowed,
        check_mutation_allowed, check_window_allowed,
    },
};

const TERMINAL_APP_MARKERS: &[&str] = &[
    "ptyxis",
    "gnome-terminal",
    "konsole",
    "kitty",
    "alacritty",
    "wezterm",
    "foot",
    "tilix",
    "terminator",
    "xterm",
    "xfce4-terminal",
    "mate-terminal",
    "ghostty",
];

struct ActiveSession {
    _session: Arc<Session<RemoteDesktop>>,
    session_closed: Arc<AtomicBool>,
    capture: Arc<PortalScreenCapture>,
    input: Arc<EiInputDriver>,
    logical_mapper: Option<CoordMapper>,
}

struct CachedPolicy {
    mtime: Option<SystemTime>,
    policy: SafetyPolicy,
}

/// Coordinates lazy 1-time portal initialization and provides capture, input,
/// window management, clipboard, safety guardrails, and AT-SPI2 semantic inspection.
#[derive(Clone)]
pub struct UbuntuBackend {
    paths: AppPaths,
    policy_cache: Arc<std::sync::Mutex<CachedPolicy>>,
    action_window: Arc<std::sync::Mutex<VecDeque<Instant>>>,
    session: Arc<Mutex<Option<ActiveSession>>>,
    clipboard: Arc<DesktopClipboard>,
    windows: Arc<UbuntuWindowManager>,
    inspector: Arc<AtspiInspector>,
}

impl UbuntuBackend {
    pub fn new(paths: AppPaths) -> Self {
        if paths.pause_file.exists() && std::env::var_os("SUPERPOWER_START_PAUSED").is_none() {
            if let Err(err) = std::fs::remove_file(&paths.pause_file) {
                tracing::warn!(
                    path = %paths.pause_file.display(),
                    error = %err,
                    "failed to clear stale pause file on startup"
                );
            } else {
                tracing::info!(
                    path = %paths.pause_file.display(),
                    "cleared stale pause file from previous session"
                );
            }
        }
        let mtime = std::fs::metadata(&paths.policy_file)
            .ok()
            .and_then(|m| m.modified().ok());
        let policy = paths.load_policy().unwrap_or_default();
        Self {
            paths,
            policy_cache: Arc::new(std::sync::Mutex::new(CachedPolicy { mtime, policy })),
            action_window: Arc::new(std::sync::Mutex::new(VecDeque::new())),
            session: Arc::new(Mutex::new(None)),
            clipboard: Arc::new(DesktopClipboard::new()),
            windows: Arc::new(UbuntuWindowManager::new()),
            inspector: Arc::new(AtspiInspector::new()),
        }
    }

    /// Ensures the combined `RemoteDesktop` + `ScreenCast` + `libei` session is connected.
    pub async fn ensure_session(
        &self,
    ) -> Result<(Arc<PortalScreenCapture>, Arc<EiInputDriver>), BackendError> {
        let mut guard = self.session.lock().await;
        if let Some(active) = guard.as_ref()
            && !active.session_closed.load(Ordering::Relaxed)
            && !active.input.is_disconnected().await
        {
            return Ok((Arc::clone(&active.capture), Arc::clone(&active.input)));
        }

        // Drop any previous session (also aborts its PipeWire child task via Drop).
        *guard = None;

        let handles = establish_portal_session(&self.paths).await?;
        let capture = Arc::new(PortalScreenCapture::new());
        if let Some(stream) = &handles.stream {
            capture
                .start_pipewire_stream(handles.pipewire_fd, stream.pipe_wire_node_id())
                .await;
        }

        let stream_mapper = handles.stream.as_ref().and_then(|s| {
            let (w, h) = s.size()?;
            if w > 0 && h > 0 {
                let (ox, oy) = s.position().unwrap_or((0, 0));
                Some(CoordMapper::from_logical_bounds(ox, oy, w as u32, h as u32))
            } else {
                None
            }
        });

        if let Some((cb_proxy, shared_session)) = handles.clipboard {
            self.clipboard.attach_portal(cb_proxy, shared_session).await;
        }

        let policy = self.policy();
        self.windows.apply_policy(&policy).await;
        let input = Arc::new(EiInputDriver::connect(handles.eis_fd, policy.input_timing).await?);
        let dyn_input: Arc<dyn InputDriver> = input.clone();
        self.windows.attach_input(dyn_input).await;

        let logical_mapper = input.logical_bounds().await.or(stream_mapper);

        let session_closed = Arc::new(AtomicBool::new(false));
        let closed_flag = Arc::clone(&session_closed);
        let watch_session = Arc::clone(&handles.session);
        tokio::spawn(async move {
            if let Ok(stream) = watch_session.receive_closed().await {
                tokio::pin!(stream);
                if stream.next().await.is_some() {
                    closed_flag.store(true, Ordering::Relaxed);
                    tracing::info!("XDG portal session closed by desktop/user");
                }
            }
        });

        *guard = Some(ActiveSession {
            _session: handles.session,
            session_closed,
            capture: Arc::clone(&capture),
            input: Arc::clone(&input),
            logical_mapper,
        });
        Ok((capture, input))
    }

    /// Converts screenshot pixel coordinates into logical compositor coordinates for HiDPI displays.
    pub async fn screenshot_to_logical(&self, px_x: f64, px_y: f64) -> (f64, f64) {
        let guard = self.session.lock().await;
        let Some(active) = guard.as_ref() else {
            return (px_x, px_y);
        };
        let Some(mapper) = active.logical_mapper else {
            return (px_x, px_y);
        };
        let phys = active.capture.latest_physical_size().await;
        mapper.screenshot_to_logical(px_x, px_y, phys)
    }

    /// Converts logical compositor coordinates back into physical screenshot pixel coordinates.
    pub async fn logical_to_screenshot(&self, lx: f64, ly: f64) -> (f64, f64) {
        let guard = self.session.lock().await;
        let Some(active) = guard.as_ref() else {
            return (lx, ly);
        };
        let Some(mapper) = active.logical_mapper else {
            return (lx, ly);
        };
        let phys = active.capture.latest_physical_size().await;
        mapper.logical_to_screenshot(lx, ly, phys)
    }

    /// Converts a logical window rectangle into physical screenshot pixels for cropping/OCR.
    pub async fn logical_rect_to_screenshot(&self, rect: Rect) -> Rect {
        let guard = self.session.lock().await;
        let Some(active) = guard.as_ref() else {
            return rect;
        };
        let Some(mapper) = active.logical_mapper else {
            return rect;
        };
        let phys = active.capture.latest_physical_size().await;
        mapper.logical_rect_to_screenshot(rect, phys)
    }

    /// Converts a batch of logical rectangles into physical screenshot pixels in one lock pass.
    pub async fn logical_rects_to_screenshot(&self, rects: &[Rect]) -> Vec<Rect> {
        let guard = self.session.lock().await;
        let Some(active) = guard.as_ref() else {
            return rects.to_vec();
        };
        let Some(mapper) = active.logical_mapper else {
            return rects.to_vec();
        };
        let phys = active.capture.latest_physical_size().await;
        rects
            .iter()
            .map(|&r| mapper.logical_rect_to_screenshot(r, phys))
            .collect()
    }

    /// Returns the last known cursor position in screenshot pixels, or `None` if no motion occurred yet.
    pub async fn known_cursor_screenshot_px(&self) -> Option<(f64, f64)> {
        let guard = self.session.lock().await;
        let active = guard.as_ref()?;
        let (lx, ly) = active.input.known_cursor_position().await?;
        let phys = active.capture.latest_physical_size().await;
        Some(match active.logical_mapper {
            Some(mapper) => mapper.logical_to_screenshot(lx, ly, phys),
            None => (lx, ly),
        })
    }

    /// Lists windows after syncing the latest hot-reloaded `SafetyPolicy` filters.
    pub async fn list_windows(&self) -> Result<Vec<WindowInfo>, BackendError> {
        let policy = self.policy();
        self.windows.apply_policy(&policy).await;
        self.windows.list_windows().await
    }

    /// Looks up cached/live metadata for `window_id` so AT-SPI2 can match KWin/GNOME-ext IDs.
    pub async fn window_hint(&self, window_id: u64) -> Option<WindowInfo> {
        self.list_windows()
            .await
            .ok()?
            .into_iter()
            .find(|w| w.id == window_id)
    }

    pub fn clipboard(&self) -> &Arc<DesktopClipboard> {
        &self.clipboard
    }

    pub fn windows(&self) -> &Arc<UbuntuWindowManager> {
        &self.windows
    }

    pub fn inspector(&self) -> &Arc<AtspiInspector> {
        &self.inspector
    }

    pub async fn is_connected(&self) -> bool {
        let guard = self.session.lock().await;
        match guard.as_ref() {
            Some(active) => !active.session_closed.load(Ordering::Relaxed),
            None => false,
        }
    }

    pub async fn is_paused(&self) -> bool {
        if self.paths.pause_file.exists() {
            return true;
        }
        let guard = self.session.lock().await;
        match guard.as_ref() {
            Some(active) => active.input.is_paused().await,
            None => false,
        }
    }

    /// Returns the active `SafetyPolicy`, hot-reloading `policy.json` whenever its mtime changes.
    pub fn policy(&self) -> SafetyPolicy {
        let disk_mtime = std::fs::metadata(&self.paths.policy_file)
            .ok()
            .and_then(|m| m.modified().ok());
        if let Ok(mut guard) = self.policy_cache.lock() {
            if guard.mtime != disk_mtime {
                match self.paths.load_policy() {
                    Ok(fresh) => {
                        guard.policy = fresh;
                        guard.mtime = disk_mtime;
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "failed to reload policy.json; keeping cached policy");
                    }
                }
            }
            return guard.policy.clone();
        }
        self.paths.load_policy().unwrap_or_default()
    }

    pub async fn guard_mutation(&self) -> Result<(), BackendError> {
        let paused = self.is_paused().await;
        let policy = self.policy();
        check_mutation_allowed(&policy, paused, Some(&self.paths.policy_file))?;
        if let Ok(mut window) = self.action_window.lock() {
            check_rate_limit(&mut window, Instant::now(), policy.max_actions_per_minute)?;
        }
        Ok(())
    }

    pub fn guard_key_chord(&self, keys: &str) -> Result<(), BackendError> {
        let policy = self.policy();
        check_key_chord_allowed(&policy, keys)
    }

    pub fn guard_clipboard_read(&self) -> Result<(), BackendError> {
        let policy = self.policy();
        check_clipboard_read_allowed(&policy, Some(&self.paths.policy_file))
    }

    /// Returns true if the focused window looks like a terminal emulator (which uses `ctrl+shift+v` for paste).
    pub async fn is_focused_terminal(&self, prefetched: Option<&[WindowInfo]>) -> bool {
        let check = |windows: &[WindowInfo]| {
            windows.iter().find(|w| w.is_focused).is_some_and(|w| {
                let app_l = w.app_id.to_ascii_lowercase();
                let title_l = w.title.to_ascii_lowercase();
                TERMINAL_APP_MARKERS
                    .iter()
                    .any(|m| app_l.contains(m) || title_l.contains(m))
            })
        };
        if let Some(windows) = prefetched {
            return check(windows);
        }
        self.list_windows()
            .await
            .map(|w| check(&w))
            .unwrap_or(false)
    }

    pub async fn guard_focused_window(&self) -> Result<(), BackendError> {
        self.guard_focused_window_with(None).await
    }

    /// Checks whether the currently focused window is allowed, optionally reusing an already-fetched window list.
    pub async fn guard_focused_window_with(
        &self,
        prefetched: Option<&[WindowInfo]>,
    ) -> Result<(), BackendError> {
        let policy = self.policy();
        if let Some(windows) = prefetched {
            if let Some(focused) = windows.iter().find(|w| w.is_focused) {
                check_window_allowed(&policy, focused)?;
            }
            return Ok(());
        }
        if let Ok(windows) = self.list_windows().await
            && let Some(focused) = windows.iter().find(|w| w.is_focused)
        {
            check_window_allowed(&policy, focused)?;
        }
        Ok(())
    }

    /// Blocks pointer actions landing inside a focused blocked app or system authentication dialog.
    pub async fn guard_pointer_target(
        &self,
        logical_x: f64,
        logical_y: f64,
    ) -> Result<(), BackendError> {
        let policy = self.policy();
        if let Ok(windows) = self.list_windows().await {
            for win in windows.iter().filter(|w| w.is_focused) {
                let in_x = logical_x >= f64::from(win.frame.x)
                    && logical_x <= f64::from(win.frame.x) + f64::from(win.frame.width);
                let in_y = logical_y >= f64::from(win.frame.y)
                    && logical_y <= f64::from(win.frame.y) + f64::from(win.frame.height);
                if in_x && in_y {
                    check_window_allowed(&policy, win)?;
                }
            }
        }
        Ok(())
    }

    pub fn guard_element_typing(&self, el: &UiElement) -> Result<(), BackendError> {
        let policy = self.policy();
        check_element_typing_allowed(&policy, el)
    }
}

fn check_rate_limit(
    window: &mut VecDeque<Instant>,
    now: Instant,
    max_per_minute: u32,
) -> Result<(), BackendError> {
    if max_per_minute == 0 {
        return Ok(());
    }
    let cutoff = Duration::from_secs(60);
    while let Some(&front) = window.front() {
        if now.duration_since(front) >= cutoff {
            window.pop_front();
        } else {
            break;
        }
    }
    if window.len() >= max_per_minute as usize {
        let retry_secs = window
            .front()
            .map(|&oldest| {
                cutoff
                    .saturating_sub(now.duration_since(oldest))
                    .as_secs()
                    .max(1)
            })
            .unwrap_or(1);
        return Err(BackendError::PermissionDenied(format!(
            "runaway-loop circuit breaker tripped ({max_per_minute} actions/min limit); wait ~{retry_secs}s or raise max_actions_per_minute in policy.json"
        )));
    }
    window.push_back(now);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_circuit_breaker_trips_and_recovers() {
        let mut window = VecDeque::new();
        let t0 = Instant::now();
        assert!(check_rate_limit(&mut window, t0, 2).is_ok());
        assert!(check_rate_limit(&mut window, t0 + Duration::from_secs(1), 2).is_ok());
        assert!(check_rate_limit(&mut window, t0 + Duration::from_secs(2), 2).is_err());
        // Once the 60s sliding window advances past t0, actions succeed again.
        assert!(check_rate_limit(&mut window, t0 + Duration::from_secs(61), 2).is_ok());
        // Limit 0 disables the breaker.
        assert!(check_rate_limit(&mut window, t0 + Duration::from_secs(61), 0).is_ok());
    }
}
