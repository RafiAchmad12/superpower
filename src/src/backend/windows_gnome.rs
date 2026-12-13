use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::Arc,
};

use serde::Deserialize;
use tokio::sync::Mutex;
use zbus::{Connection, OwnedObjectPath, Proxy};

use crate::backend::{
    traits::{BackendError, BoxFuture, InputDriver, Rect, WindowInfo, WindowManager},
    windows_kde::KWinWindowManager,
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

/// Manages desktop windows across KDE Plasma 6 (`org.kde.KWin`),
/// GNOME (`org.gnome.Shell.Extensions.Windows`), and zero-setup AT-SPI2 fallback.
pub struct UbuntuWindowManager {
    session_bus: Mutex<Option<Connection>>,
    atspi_bus: Mutex<Option<Connection>>,
    window_refs: Mutex<HashMap<u64, WindowRef>>,
    input: Mutex<Option<Arc<dyn InputDriver>>>,
    kwin: KWinWindowManager,
}

impl UbuntuWindowManager {
    pub fn new() -> Self {
        Self {
            session_bus: Mutex::new(None),
            atspi_bus: Mutex::new(None),
            window_refs: Mutex::new(HashMap::new()),
            input: Mutex::new(None),
            kwin: KWinWindowManager::new(),
        }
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

    async fn list_via_kde_kwin(&self) -> Option<Vec<WindowInfo>> {
        let conn = self.get_session_bus().await.ok()?;
        if !KWinWindowManager::is_available(&conn).await {
            return None;
        }
        let windows = self.kwin.list_windows(&conn).await.ok()?;
        let mut refs = self.window_refs.lock().await;
        for w in &windows {
            refs.insert(w.id, WindowRef::KdeKWin(w.id));
        }
        Some(windows)
    }

    async fn list_via_gnome_extension(&self) -> Option<Vec<WindowInfo>> {
        let conn = self.get_session_bus().await.ok()?;
        let proxy = Proxy::new(
            &conn,
            GNOME_WINDOWS_DEST,
            GNOME_WINDOWS_PATH,
            GNOME_WINDOWS_IFACE,
        )
        .await
        .ok()?;
        let raw_json: String = proxy.call("List", &()).await.ok()?;
        let items: Vec<GnomeExtWindow> = serde_json::from_str(&raw_json).ok()?;

        let mut refs = self.window_refs.lock().await;
        let mut windows = Vec::with_capacity(items.len());
        for w in items {
            refs.insert(w.id, WindowRef::GnomeShell(w.id));
            windows.push(WindowInfo {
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
            });
        }
        Some(windows)
    }

    async fn list_via_atspi(&self) -> Result<Vec<WindowInfo>, BackendError> {
        let conn = self.get_atspi_bus().await?;
        let root = Proxy::new(
            &conn,
            ATSPI_REGISTRY_DEST,
            ATSPI_ROOT_PATH,
            ATSPI_ACCESSIBLE_IFACE,
        )
        .await
        .map_err(|e| BackendError::Unavailable(format!("AT-SPI root proxy: {e}")))?;

        let apps: Vec<(String, OwnedObjectPath)> = root
            .call("GetChildren", &())
            .await
            .map_err(|e| BackendError::Unavailable(format!("AT-SPI GetChildren: {e}")))?;

        let mut windows = Vec::new();
        let mut refs = self.window_refs.lock().await;

        for (app_bus, app_path) in apps {
            let scan_res = tokio::time::timeout(
                std::time::Duration::from_millis(750),
                scan_atspi_app_windows(&conn, &app_bus, app_path.as_str()),
            )
            .await;
            let Ok(app_windows) = scan_res else {
                tracing::debug!(app_bus, "AT-SPI window scan timed out for app");
                continue;
            };
            for (win_ref, info) in app_windows {
                refs.insert(info.id, win_ref);
                windows.push(info);
            }
        }

        // Sort focused window first for consistent MRU-like ordering.
        windows.sort_by_key(|w| (!w.is_focused, w.title.to_lowercase()));
        Ok(windows)
    }

    /// Verifies that `window_id` holds focus, activating it and confirming focus changed.
    pub async fn ensure_focused(&self, window_id: u64) -> Result<(), BackendError> {
        let windows = self.list_windows().await?;
        let Some(target) = windows.iter().find(|w| w.id == window_id).cloned() else {
            return Err(BackendError::InvalidTarget(format!(
                "window {window_id} not found"
            )));
        };
        if target.is_focused {
            return Ok(());
        }

        self.activate_window(window_id).await?;
        for _ in 0..3 {
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            if let Ok(updated) = self.list_windows().await
                && updated.iter().any(|w| w.id == window_id && w.is_focused)
            {
                return Ok(());
            }
        }

        Err(BackendError::Unavailable(format!(
            "could not focus window {} ({:?}); on stock GNOME Wayland without Window Calls extension, click the window directly first",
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
            if let Some(kde_windows) = self.list_via_kde_kwin().await {
                return Ok(kde_windows);
            }
            if let Some(ext_windows) = self.list_via_gnome_extension().await {
                return Ok(ext_windows);
            }
            self.list_via_atspi().await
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
                    self.activate_window(window_id).await?;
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
    let Ok(app_proxy) = Proxy::new(conn, app_bus, app_path, ATSPI_ACCESSIBLE_IFACE).await else {
        return Vec::new();
    };
    let app_name: String = app_proxy.get_property("Name").await.unwrap_or_default();
    let Ok(children) = app_proxy
        .call::<_, _, Vec<(String, OwnedObjectPath)>>("GetChildren", &())
        .await
    else {
        return Vec::new();
    };

    let mut found = Vec::new();
    for (win_bus, win_path) in children {
        let Ok(win_acc) = Proxy::new(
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

        let title: String = win_acc.get_property("Name").await.unwrap_or_default();
        let states: Vec<u32> = win_acc.call("GetState", &()).await.unwrap_or_default();
        let is_showing = has_atspi_state(&states, ATSPI_STATE_SHOWING)
            || has_atspi_state(&states, ATSPI_STATE_VISIBLE);
        if !is_showing && title.is_empty() {
            continue;
        }
        let is_focused = has_atspi_state(&states, ATSPI_STATE_ACTIVE);

        let frame = if let Ok(comp) = Proxy::new(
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
}
