use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::Arc,
    time::Duration,
};

use futures_util::stream::{self, StreamExt};
use serde::Deserialize;
use tokio::sync::Mutex;
use zbus::{Connection, OwnedObjectPath, Proxy, proxy::CacheProperties};

use crate::{
    backend::{
        traits::{BackendError, BoxFuture, InputDriver, Rect, WindowInfo, WindowManager},
        windows_kde::KWinWindowManager,
    },
    config::SafetyPolicy,
};

const GNOME_WINDOWS_DEST: &str = "org.gnome.Shell";
const GNOME_WINDOWS_PATH: &str = "/org/gnome/Shell/Extensions/Windows";
const GNOME_WINDOWS_IFACE: &str = "org.gnome.Shell.Extensions.Windows";

const ATSPI_REGISTRY_DEST: &str = "org.a11y.atspi.Registry";
const ATSPI_ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
const ATSPI_ACCESSIBLE_IFACE: &str = "org.a11y.atspi.Accessible";
const ATSPI_COMPONENT_IFACE: &str = "org.a11y.atspi.Component";

const ATSPI_ROLE_DIALOG: u32 = 16;
const ATSPI_ROLE_FRAME: u32 = 23;
const ATSPI_ROLE_WINDOW: u32 = 69;
pub(crate) const ATSPI_STATE_ACTIVE: usize = 1;
pub(crate) const ATSPI_STATE_EDITABLE: usize = 7;
pub(crate) const ATSPI_STATE_ENABLED: usize = 8;
pub(crate) const ATSPI_STATE_FOCUSED: usize = 12;
pub(crate) const ATSPI_STATE_SHOWING: usize = 25;
pub(crate) const ATSPI_STATE_VISIBLE: usize = 30;
const ATSPI_COORD_SCREEN: u32 = 0;

#[derive(Debug, Clone)]
enum WindowRef {
    KdeKWin(u64),
    GnomeShell(u64),
    Atspi {
        bus_name: String,
        object_path: String,
    },
}

#[derive(Debug, Deserialize)]
struct GnomeExtWindow {
    id: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    wm_class: String,
    #[serde(default)]
    focus: bool,
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
    #[serde(default)]
    width: i32,
    #[serde(default)]
    height: i32,
}

/// Builds a lightweight D-Bus `Proxy` with property caching disabled so AT-SPI2 walks
/// avoid subscribing/unsubscribing hundreds of `PropertiesChanged` match rules.
pub(crate) async fn uncached_proxy<'a>(
    conn: &'a Connection,
    dest: &'a str,
    path: &'a str,
    iface: &'a str,
) -> zbus::Result<Proxy<'a>> {
    zbus::proxy::Builder::new(conn)
        .destination(dest)
        .path(path)
        .interface(iface)
        .cache_properties(CacheProperties::No)
        .build()
        .await
}

/// Manages desktop windows across KDE Plasma 6 (`org.kde.KWin`),
/// GNOME (`org.gnome.Shell.Extensions.Windows`), and zero-setup AT-SPI2 fallback.
pub struct UbuntuWindowManager {
    session_bus: Mutex<Option<Connection>>,
    atspi_bus: Mutex<Option<Connection>>,
    window_refs: Mutex<HashMap<u64, WindowRef>>,
    input: Mutex<Option<Arc<dyn InputDriver>>>,
    ignored_apps: Mutex<Vec<String>>,
    atspi_timeout_ms: Mutex<u64>,
    kwin: KWinWindowManager,
}

impl UbuntuWindowManager {
    pub fn new() -> Self {
        let defaults = SafetyPolicy::default();
        Self {
            session_bus: Mutex::new(None),
            atspi_bus: Mutex::new(None),
            window_refs: Mutex::new(HashMap::new()),
            input: Mutex::new(None),
            ignored_apps: Mutex::new(defaults.ignored_window_apps),
            atspi_timeout_ms: Mutex::new(defaults.atspi_timeout_ms),
            kwin: KWinWindowManager::new(),
        }
    }

    /// Updates dynamic window filtering & AT-SPI scan timeout from `SafetyPolicy`.
    pub async fn apply_policy(&self, policy: &SafetyPolicy) {
        *self.ignored_apps.lock().await = policy.ignored_window_apps.clone();
        *self.atspi_timeout_ms.lock().await = policy.atspi_timeout_ms;
    }

    /// Attaches an `InputDriver` so `close_window` can fall back to `alt+F4` when
    /// no GNOME Shell window extension is installed.
    pub async fn attach_input(&self, driver: Arc<dyn InputDriver>) {
        *self.input.lock().await = Some(driver);
    }

    async fn get_session_bus(&self) -> Result<Connection, BackendError> {
        let mut guard = self.session_bus.lock().await;
        if let Some(conn) = guard.as_ref() {
            return Ok(conn.clone());
        }
        let conn = Connection::session()
            .await
            .map_err(|e| BackendError::Unavailable(format!("session D-Bus unavailable: {e}")))?;
        *guard = Some(conn.clone());
        Ok(conn)
    }

    async fn get_atspi_bus(&self) -> Result<Connection, BackendError> {
        let mut guard = self.atspi_bus.lock().await;
        if let Some(conn) = guard.as_ref() {
            return Ok(conn.clone());
        }
        let session = self.get_session_bus().await?;
        let bus_proxy = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus")
            .await
            .map_err(|e| BackendError::Unavailable(format!("AT-SPI bus proxy: {e}")))?;
        let addr: String = bus_proxy
            .call("GetAddress", &())
            .await
            .map_err(|e| BackendError::Unavailable(format!("AT-SPI GetAddress failed: {e}")))?;

        let conn = zbus::connection::Builder::address(addr.as_str())
            .build()
            .await
            .map_err(|e| BackendError::Unavailable(format!("connecting AT-SPI bus: {e}")))?;

        *guard = Some(conn.clone());
        Ok(conn)
    }

    async fn list_via_kde_kwin(&self, ignored: &[String]) -> Option<Vec<WindowInfo>> {
        let conn = self.get_session_bus().await.ok()?;
        if !KWinWindowManager::is_available(&conn).await {
            return None;
        }
        let raw_windows = self.kwin.list_windows(&conn).await.ok()?;
        let windows = filter_window_noise(raw_windows, ignored);
        let new_refs = windows
            .iter()
            .map(|w| (w.id, WindowRef::KdeKWin(w.id)))
            .collect();
        *self.window_refs.lock().await = new_refs;
        Some(windows)
    }

    async fn list_via_gnome_extension(&self, ignored: &[String]) -> Option<Vec<WindowInfo>> {
        let conn = self.get_session_bus().await.ok()?;
        let proxy = uncached_proxy(
            &conn,
            GNOME_WINDOWS_DEST,
            GNOME_WINDOWS_PATH,
            GNOME_WINDOWS_IFACE,
        )
        .await
        .ok()?;
        let raw_json: String =
            tokio::time::timeout(Duration::from_millis(1000), proxy.call("List", &()))
                .await
                .ok()?
                .ok()?;
        let items: Vec<GnomeExtWindow> = serde_json::from_str(&raw_json).ok()?;

        let raw_windows: Vec<WindowInfo> = items
            .into_iter()
            .map(|w| WindowInfo {
                id: w.id,
                title: w.title,
                app_id: w.wm_class,
                frame: Rect {
                    x: w.x,
                    y: w.y,
                    width: w.width.max(0) as u32,
                    height: w.height.max(0) as u32,
                },
                is_focused: w.focus,
            })
            .collect();
        let mut windows = filter_window_noise(raw_windows, ignored);
        windows.sort_by_key(|w| (!w.is_focused, w.title.to_lowercase()));
        let new_refs = windows
            .iter()
            .map(|w| (w.id, WindowRef::GnomeShell(w.id)))
            .collect();
        *self.window_refs.lock().await = new_refs;
        Some(windows)
    }

    async fn list_via_atspi(&self, ignored: &[String]) -> Result<Vec<WindowInfo>, BackendError> {
        let per_app_timeout =
            Duration::from_millis((*self.atspi_timeout_ms.lock().await).clamp(300, 10_000));
        let conn = self.get_atspi_bus().await?;
        let root = uncached_proxy(
            &conn,
            ATSPI_REGISTRY_DEST,
            ATSPI_ROOT_PATH,
            ATSPI_ACCESSIBLE_IFACE,
        )
        .await
        .map_err(|e| BackendError::Unavailable(format!("AT-SPI root proxy: {e}")))?;

        let apps: Vec<(String, OwnedObjectPath)> =
            tokio::time::timeout(per_app_timeout, root.call("GetChildren", &()))
                .await
                .map_err(|_| BackendError::Unavailable("AT-SPI GetChildren timed out".into()))?
                .map_err(|e| BackendError::Unavailable(format!("AT-SPI GetChildren: {e}")))?;

        // Scan AT-SPI applications concurrently without holding `window_refs` across awaits.
        let batches = stream::iter(apps)
            .map(|(app_bus, app_path)| {
                let conn = conn.clone();
                async move {
                    match tokio::time::timeout(
                        per_app_timeout,
                        scan_atspi_app_windows(&conn, &app_bus, app_path.as_str()),
                    )
                    .await
                    {
                        Ok(found) => found,
                        Err(_) => {
                            tracing::debug!(app_bus, "AT-SPI window scan timed out for app");
                            Vec::new()
                        }
                    }
                }
            })
            .buffer_unordered(8)
            .collect::<Vec<_>>()
            .await;

        let mut new_refs = HashMap::new();
        let mut raw_windows = Vec::new();
        for batch in batches {
            for (win_ref, info) in batch {
                if !is_noise_window(&info, ignored) {
                    new_refs.insert(info.id, win_ref);
                    raw_windows.push(info);
                }
            }
        }

        // Replace `window_refs` atomically so closed windows do not accumulate indefinitely.
        *self.window_refs.lock().await = new_refs;

        // Sort focused window first for consistent MRU-like ordering.
        raw_windows.sort_by_key(|w| (!w.is_focused, w.title.to_lowercase()));
        Ok(raw_windows)
    }

    /// Verifies that `window_id` holds focus, activating it and confirming focus changed,
    /// returning the latest window snapshot so callers can reuse it for safety checks.
    pub async fn ensure_focused(&self, window_id: u64) -> Result<Vec<WindowInfo>, BackendError> {
        let windows = self.list_windows().await?;
        let Some(target) = windows.iter().find(|w| w.id == window_id).cloned() else {
            return Err(BackendError::InvalidTarget(format!(
                "window {window_id} not found; call list_windows to refresh IDs"
            )));
        };
        if target.is_focused {
            return Ok(windows);
        }

        self.activate_window(window_id).await?;
        for _ in 0..5 {
            tokio::time::sleep(Duration::from_millis(80)).await;
            if let Ok(updated) = self.list_windows().await
                && updated.iter().any(|w| w.id == window_id && w.is_focused)
            {
                return Ok(updated);
            }
        }

        Err(BackendError::Unavailable(format!(
            "could not focus window {} ({:?}); on stock GNOME Wayland without Window Calls extension, click the window or its dock icon directly first",
            window_id, target.title
        )))
    }

    async fn resolve_window_ref(&self, window_id: u64) -> Result<WindowRef, BackendError> {
        if let Some(found) = self.window_refs.lock().await.get(&window_id).cloned() {
            return Ok(found);
        }
        let _ = self.list_windows().await?;
        self.window_refs
            .lock()
            .await
            .get(&window_id)
            .cloned()
            .ok_or_else(|| BackendError::InvalidTarget(format!("unknown window id {window_id}")))
    }
}

impl WindowManager for UbuntuWindowManager {
    fn list_windows(&self) -> BoxFuture<'_, Vec<WindowInfo>> {
        Box::pin(async move {
            let ignored = self.ignored_apps.lock().await.clone();
            let desktop = std::env::var("XDG_CURRENT_DESKTOP")
                .unwrap_or_default()
                .to_ascii_lowercase();

            // Probe only the compositor-native backend matching the active desktop first.
            if desktop.contains("kde") || desktop.contains("plasma") {
                if let Some(kde_windows) = self.list_via_kde_kwin(&ignored).await {
                    return Ok(kde_windows);
                }
            } else if desktop.contains("gnome") {
                if let Some(ext_windows) = self.list_via_gnome_extension(&ignored).await {
                    return Ok(ext_windows);
                }
            } else {
                if let Some(kde_windows) = self.list_via_kde_kwin(&ignored).await {
                    return Ok(kde_windows);
                }
                if let Some(ext_windows) = self.list_via_gnome_extension(&ignored).await {
                    return Ok(ext_windows);
                }
            }

            self.list_via_atspi(&ignored).await
        })
    }

    fn activate_window(&self, window_id: u64) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match self.resolve_window_ref(window_id).await? {
                WindowRef::KdeKWin(id) => {
                    let conn = self.get_session_bus().await?;
                    self.kwin.activate_window(&conn, id).await
                }
                WindowRef::GnomeShell(id) => {
                    let conn = self.get_session_bus().await?;
                    let proxy = Proxy::new(
                        &conn,
                        GNOME_WINDOWS_DEST,
                        GNOME_WINDOWS_PATH,
                        GNOME_WINDOWS_IFACE,
                    )
                    .await
                    .map_err(|e| BackendError::Unavailable(format!("GNOME Windows proxy: {e}")))?;
                    proxy
                        .call::<_, _, ()>("Activate", &(id as u32,))
                        .await
                        .map_err(|e| {
                            BackendError::Internal(format!("GNOME Activate failed: {e}"))
                        })?;
                    Ok(())
                }
                WindowRef::Atspi {
                    bus_name,
                    object_path,
                } => {
                    let conn = self.get_atspi_bus().await?;
                    let comp = Proxy::new(
                        &conn,
                        bus_name.as_str(),
                        object_path.as_str(),
                        ATSPI_COMPONENT_IFACE,
                    )
                    .await
                    .map_err(|e| BackendError::Unavailable(format!("AT-SPI Component: {e}")))?;
                    let ok: bool = comp
                        .call("GrabFocus", &())
                        .await
                        .map_err(|e| BackendError::Internal(format!("AT-SPI GrabFocus: {e}")))?;
                    if !ok {
                        tracing::debug!(window_id, "AT-SPI GrabFocus returned false");
                    }
                    Ok(())
                }
            }
        })
    }

    fn set_window_frame(&self, window_id: u64, frame: Rect) -> BoxFuture<'_, Rect> {
        Box::pin(async move {
            match self.resolve_window_ref(window_id).await? {
                WindowRef::KdeKWin(id) => {
                    let conn = self.get_session_bus().await?;
                    self.kwin.set_window_frame(&conn, id, frame).await
                }
                WindowRef::GnomeShell(id) => {
                    let conn = self.get_session_bus().await?;
                    let proxy = Proxy::new(
                        &conn,
                        GNOME_WINDOWS_DEST,
                        GNOME_WINDOWS_PATH,
                        GNOME_WINDOWS_IFACE,
                    )
                    .await
                    .map_err(|e| BackendError::Unavailable(format!("GNOME Windows proxy: {e}")))?;
                    proxy
                        .call::<_, _, ()>(
                            "MoveResize",
                            &(
                                id as u32,
                                frame.x,
                                frame.y,
                                frame.width as i32,
                                frame.height as i32,
                            ),
                        )
                        .await
                        .map_err(|e| BackendError::Internal(format!("GNOME MoveResize: {e}")))?;
                    Ok(frame)
                }
                WindowRef::Atspi {
                    bus_name,
                    object_path,
                } => {
                    let conn = self.get_atspi_bus().await?;
                    let comp = Proxy::new(
                        &conn,
                        bus_name.as_str(),
                        object_path.as_str(),
                        ATSPI_COMPONENT_IFACE,
                    )
                    .await
                    .map_err(|e| BackendError::Unavailable(format!("AT-SPI Component: {e}")))?;
                    let _ok: bool = comp
                        .call(
                            "SetExtents",
                            &(
                                frame.x,
                                frame.y,
                                frame.width as i32,
                                frame.height as i32,
                                ATSPI_COORD_SCREEN,
                            ),
                        )
                        .await
                        .map_err(|e| BackendError::Internal(format!("AT-SPI SetExtents: {e}")))?;
                    let (x, y, w, h): (i32, i32, i32, i32) = comp
                        .call("GetExtents", &(ATSPI_COORD_SCREEN,))
                        .await
                        .unwrap_or((frame.x, frame.y, frame.width as i32, frame.height as i32));
                    Ok(Rect {
                        x,
                        y,
                        width: w.max(0) as u32,
                        height: h.max(0) as u32,
                    })
                }
            }
        })
    }

    fn close_window(&self, window_id: u64) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            match self.resolve_window_ref(window_id).await? {
                WindowRef::KdeKWin(id) => {
                    let conn = self.get_session_bus().await?;
                    self.kwin.close_window(&conn, id).await
                }
                WindowRef::GnomeShell(id) => {
                    let conn = self.get_session_bus().await?;
                    let proxy = Proxy::new(
                        &conn,
                        GNOME_WINDOWS_DEST,
                        GNOME_WINDOWS_PATH,
                        GNOME_WINDOWS_IFACE,
                    )
                    .await
                    .map_err(|e| BackendError::Unavailable(format!("GNOME Windows proxy: {e}")))?;
                    proxy
                        .call::<_, _, ()>("Close", &(id as u32,))
                        .await
                        .map_err(|e| BackendError::Internal(format!("GNOME Close: {e}")))?;
                    Ok(())
                }
                WindowRef::Atspi { .. } => {
                    // Verify focus actually shifted before sending alt+F4 so we never close the wrong window.
                    let _ = self.ensure_focused(window_id).await?;
                    let driver = self.input.lock().await.clone().ok_or_else(|| {
                        BackendError::Unavailable(
                            "closing window requires active input session or GNOME Window Calls extension".into(),
                        )
                    })?;
                    driver.press_keys("alt+F4", 1).await
                }
            }
        })
    }
}

async fn scan_atspi_app_windows(
    conn: &Connection,
    app_bus: &str,
    app_path: &str,
) -> Vec<(WindowRef, WindowInfo)> {
    let Ok(app_proxy) = uncached_proxy(conn, app_bus, app_path, ATSPI_ACCESSIBLE_IFACE).await
    else {
        return Vec::new();
    };
    let (app_name_res, children_res) = tokio::join!(
        app_proxy.get_property::<String>("Name"),
        app_proxy.call::<_, _, Vec<(String, OwnedObjectPath)>>("GetChildren", &())
    );
    let app_name = app_name_res.unwrap_or_default();
    let Ok(children) = children_res else {
        return Vec::new();
    };

    let mut found = Vec::new();
    for (win_bus, win_path) in children {
        let Ok(win_acc) = uncached_proxy(
            conn,
            win_bus.as_str(),
            win_path.as_str(),
            ATSPI_ACCESSIBLE_IFACE,
        )
        .await
        else {
            continue;
        };

        let role: u32 = win_acc.call("GetRole", &()).await.unwrap_or(0);
        if !matches!(
            role,
            ATSPI_ROLE_FRAME | ATSPI_ROLE_WINDOW | ATSPI_ROLE_DIALOG
        ) {
            continue;
        }

        let (title_res, states_res) = tokio::join!(
            win_acc.get_property::<String>("Name"),
            win_acc.call::<_, _, Vec<u32>>("GetState", &())
        );
        let title = title_res.unwrap_or_default();
        let states = states_res.unwrap_or_default();
        let is_showing = has_atspi_state(&states, ATSPI_STATE_SHOWING)
            || has_atspi_state(&states, ATSPI_STATE_VISIBLE);
        if !is_showing {
            continue;
        }
        let is_focused = has_atspi_state(&states, ATSPI_STATE_ACTIVE);

        let frame = if let Ok(comp) = uncached_proxy(
            conn,
            win_bus.as_str(),
            win_path.as_str(),
            ATSPI_COMPONENT_IFACE,
        )
        .await
        {
            let (x, y, w, h): (i32, i32, i32, i32) = comp
                .call("GetExtents", &(ATSPI_COORD_SCREEN,))
                .await
                .unwrap_or((0, 0, 0, 0));
            Rect {
                x,
                y,
                width: w.max(0) as u32,
                height: h.max(0) as u32,
            }
        } else {
            Rect {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            }
        };

        let id = stable_window_id(&win_bus, win_path.as_str());
        found.push((
            WindowRef::Atspi {
                bus_name: win_bus,
                object_path: win_path.to_string(),
            },
            WindowInfo {
                id,
                title,
                app_id: app_name.clone(),
                frame,
                is_focused,
            },
        ));
    }
    found
}

/// Filters desktop shell overlays, DING desktop-icon pseudo-windows, empty-title frames,
/// and zero-area windows so LLMs receive a clean list of real user windows.
pub fn is_noise_window(win: &WindowInfo, ignored_apps: &[String]) -> bool {
    let title = win.title.trim();
    if title.is_empty() || title.starts_with("@!") || title.starts_with("Desktop Icons") {
        return true;
    }
    if win.frame.width == 0 || win.frame.height == 0 {
        return true;
    }
    let app_l = win.app_id.trim().to_ascii_lowercase();
    ignored_apps.iter().any(|ign| {
        let needle = ign.trim().to_ascii_lowercase();
        !needle.is_empty() && app_l == needle
    })
}

fn filter_window_noise(windows: Vec<WindowInfo>, ignored_apps: &[String]) -> Vec<WindowInfo> {
    windows
        .into_iter()
        .filter(|w| !is_noise_window(w, ignored_apps))
        .collect()
}

pub fn has_atspi_state(states: &[u32], state_id: usize) -> bool {
    let word = state_id / 32;
    let bit = state_id % 32;
    states.get(word).is_some_and(|w| (w & (1u32 << bit)) != 0)
}

pub fn stable_window_id(bus_name: &str, object_path: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    bus_name.hash(&mut hasher);
    object_path.hash(&mut hasher);
    // Avoid 0 so IDs stay positive and distinct from unset sentinel values.
    hasher.finish() | 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_atspi_state_bitmask() {
        let states = vec![(1 << ATSPI_STATE_ACTIVE) | (1 << ATSPI_STATE_SHOWING), 0];
        assert!(has_atspi_state(&states, ATSPI_STATE_ACTIVE));
        assert!(has_atspi_state(&states, ATSPI_STATE_SHOWING));
        assert!(!has_atspi_state(&states, ATSPI_STATE_VISIBLE));
        assert!(!has_atspi_state(&states, 100));
        assert_eq!(ATSPI_ROLE_DIALOG, 16);
        assert_eq!(ATSPI_ROLE_FRAME, 23);
        assert_eq!(ATSPI_ROLE_WINDOW, 69);
        assert_eq!(ATSPI_STATE_SHOWING, 25);
        assert_eq!(ATSPI_STATE_VISIBLE, 30);
    }

    #[test]
    fn stable_window_ids_are_deterministic_and_nonzero() {
        let a = stable_window_id(":1.42", "/org/a11y/atspi/accessible/12");
        let b = stable_window_id(":1.42", "/org/a11y/atspi/accessible/12");
        let c = stable_window_id(":1.43", "/org/a11y/atspi/accessible/12");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, 0);
    }

    #[test]
    fn filters_desktop_shell_noise_windows() {
        let ignored = SafetyPolicy::default().ignored_window_apps;
        let real = WindowInfo {
            id: 1,
            title: "Google Chrome".into(),
            app_id: "google-chrome".into(),
            frame: Rect {
                x: 0,
                y: 0,
                width: 1200,
                height: 800,
            },
            is_focused: true,
        };
        let ding = WindowInfo {
            id: 2,
            title: "Desktop Icons 1".into(),
            app_id: "gjs".into(),
            ..real.clone()
        };
        let empty = WindowInfo {
            id: 3,
            title: "   ".into(),
            ..real.clone()
        };
        let zero = WindowInfo {
            id: 4,
            frame: Rect {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            },
            ..real.clone()
        };
        assert!(!is_noise_window(&real, &ignored));
        assert!(is_noise_window(&ding, &ignored));
        assert!(is_noise_window(&empty, &ignored));
        assert!(is_noise_window(&zero, &ignored));
    }
}
