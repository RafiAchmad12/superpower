use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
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
        traits::{BackendError, CoordMapper, InputDriver, WindowManager},
        windows_gnome::UbuntuWindowManager,
    },
    config::{AppPaths, SafetyPolicy},
    perception::atspi_tree::{AtspiInspector, UiElement},
    safety::guardrails::{
        check_element_typing_allowed, check_mutation_allowed, check_window_allowed,
    },
};

struct ActiveSession {
    _session: Arc<Session<RemoteDesktop>>,
    session_closed: Arc<AtomicBool>,
    capture: Arc<PortalScreenCapture>,
    input: Arc<EiInputDriver>,
    logical_mapper: Option<CoordMapper>,
}

/// Coordinates lazy 1-time portal initialization and provides capture, input,
/// window management, clipboard, safety guardrails, and AT-SPI2 semantic inspection.
#[derive(Clone)]
pub struct UbuntuBackend {
    paths: AppPaths,
    policy: SafetyPolicy,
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
        let policy = paths.load_policy().unwrap_or_default();
        Self {
            paths,
            policy,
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

        let input = Arc::new(EiInputDriver::connect(handles.eis_fd).await?);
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
    pub async fn logical_rect_to_screenshot(
        &self,
        rect: crate::backend::traits::Rect,
    ) -> crate::backend::traits::Rect {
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

    pub fn policy(&self) -> &SafetyPolicy {
        &self.policy
    }

    pub async fn guard_mutation(&self) -> Result<(), BackendError> {
        let paused = self.is_paused().await;
        check_mutation_allowed(&self.policy, paused)
    }

    pub async fn guard_focused_window(&self) -> Result<(), BackendError> {
        if let Ok(windows) = self.windows.list_windows().await
            && let Some(focused) = windows.iter().find(|w| w.is_focused)
        {
            check_window_allowed(&self.policy, focused)?;
        }
        Ok(())
    }

    pub fn guard_element_typing(&self, el: &UiElement) -> Result<(), BackendError> {
        check_element_typing_allowed(&self.policy, el)
    }
}
