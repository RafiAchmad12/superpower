use std::{
    collections::HashMap,
    fs,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering},
    },
    time::Duration,
};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{Notify, RwLock},
    task::AbortHandle,
};
use zbus::{
    Connection, OwnedObjectPath, OwnedVariant, Proxy, Variant, interface,
    object_server::SignalEmitter,
};

use crate::config::AppPaths;

const SNI_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const WATCHER_DEST: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const WATCHER_IFACE: &str = "org.kde.StatusNotifierWatcher";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LiveStatus {
    pub state: String,
    pub tool: String,
    pub step: u64,
    pub paused: bool,
    pub pid: u32,
}

impl Default for LiveStatus {
    fn default() -> Self {
        Self {
            state: "idle".to_string(),
            tool: String::new(),
            step: 0,
            paused: false,
            pid: std::process::id(),
        }
    }
}

/// Tracks live MCP tool activity in `live_status.json` and publishes a cross-distro
/// D-Bus `StatusNotifierItem` (`org.kde.StatusNotifierItem` + `com.canonical.dbusmenu`)
/// panel indicator with zero dock icon and zero focus stealing.
pub struct StatusTracker {
    paths: AppPaths,
    step: AtomicU64,
    in_flight: AtomicUsize,
    live: Arc<RwLock<LiveStatus>>,
    notify: Arc<Notify>,
    task: Mutex<Option<AbortHandle>>,
}

impl Drop for StatusTracker {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.paths.status_file);
        if let Ok(mut guard) = self.task.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}

impl StatusTracker {
    pub fn new(paths: AppPaths) -> Self {
        Self {
            paths,
            step: AtomicU64::new(0),
            in_flight: AtomicUsize::new(0),
            live: Arc::new(RwLock::new(LiveStatus::default())),
            notify: Arc::new(Notify::new()),
            task: Mutex::new(None),
        }
    }

    /// Starts the in-process D-Bus `StatusNotifierItem` panel indicator when enabled
    /// and a session D-Bus is available (works on Ubuntu GNOME, KDE, Mint/Cinnamon, XFCE).
    pub fn maybe_spawn_bar(&self, enabled: bool) {
        if !enabled || std::env::var_os("SUPERPOWER_NO_STATUS_BAR").is_some() {
            return;
        }
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return;
        }
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };

        let paths = self.paths.clone();
        let live = Arc::clone(&self.live);
        let notify = Arc::clone(&self.notify);
        let handle = rt.spawn(async move {
            if let Err(err) = run_sni_service(paths, live, notify).await {
                tracing::debug!(error = %err, "StatusNotifierItem panel indicator unavailable");
            }
        });
        if let Ok(mut guard) = self.task.lock() {
            *guard = Some(handle.abort_handle());
        }
    }

    pub fn begin_tool(&self, tool: &str) {
        self.in_flight.fetch_add(1, Ordering::Relaxed);
        let step = self.step.fetch_add(1, Ordering::Relaxed) + 1;
        self.write_status("working", tool, step);
    }

    pub fn end_tool(&self, tool: &str) {
        let prev = self.in_flight.fetch_sub(1, Ordering::Relaxed);
        let remaining = prev.saturating_sub(1);
        let step = self.step.load(Ordering::Relaxed);
        let state = if self.paths.pause_file.exists() {
            "paused"
        } else if remaining > 0 {
            "working"
        } else {
            "idle"
        };
        self.write_status(state, tool, step);
    }

    fn write_status(&self, state: &str, tool: &str, step: u64) {
        let payload = LiveStatus {
            state: state.to_string(),
            tool: tool.to_string(),
            step,
            paused: self.paths.pause_file.exists(),
            pid: std::process::id(),
        };
        if let Ok(mut guard) = self.live.try_write() {
            *guard = payload.clone();
        } else if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let live = Arc::clone(&self.live);
            let notify = Arc::clone(&self.notify);
            let clone = payload.clone();
            rt.spawn(async move {
                *live.write().await = clone;
                notify.notify_one();
            });
        }
        self.notify.notify_one();

        if let Ok(json) = serde_json::to_string(&payload) {
            let _ = fs::create_dir_all(&self.paths.runtime_dir);
            let tmp = self
                .paths
                .runtime_dir
                .join(format!(".live_status.{}.tmp", std::process::id()));
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(&tmp, &self.paths.status_file);
            }
        }
    }
}

/// Renders a crisp 24x24 big-endian ARGB32 status badge for `IconPixmap`.
fn render_status_pixmap(state: &str) -> Vec<(i32, i32, Vec<u8>)> {
    const SIZE: i32 = 24;
    let (r, g, b) = match state {
        "working" => (255u8, 159u8, 67u8), // Amber/orange: agent actively working
        "paused" => (255u8, 71u8, 87u8),   // Red: paused by user
        _ => (46u8, 213u8, 115u8),         // Emerald: idle & ready
    };

    let mut data = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    let center = 11.5_f32;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = dx.hypot(dy);
            if dist <= 8.5 {
                // Dark border ring + bright inner status dot.
                let (pr, pg, pb, pa) = if dist >= 6.8 {
                    (24, 26, 32, 240)
                } else {
                    (r, g, b, 255)
                };
                data.extend_from_slice(&[pa, pr, pg, pb]);
            } else if dist <= 9.6 {
                let alpha = ((9.6 - dist) * 200.0).clamp(0.0, 200.0) as u8;
                data.extend_from_slice(&[alpha, 24, 26, 32]);
            } else {
                data.extend_from_slice(&[0, 0, 0, 0]);
            }
        }
    }
    vec![(SIZE, SIZE, data)]
}

fn toggle_pause_file(paths: &AppPaths) -> bool {
    if paths.pause_file.exists() {
        let _ = fs::remove_file(&paths.pause_file);
        false
    } else {
        let _ = fs::create_dir_all(&paths.runtime_dir);
        let _ = fs::write(&paths.pause_file, "paused\n");
        true
    }
}

fn format_status_lines(live: &LiveStatus, paused: bool) -> (String, String) {
    let effective = if paused {
        "paused"
    } else {
        live.state.as_str()
    };
    match effective {
        "working" => (
            "Agent is working with MCP".to_string(),
            if live.tool.is_empty() {
                format!("Step {}", live.step)
            } else {
                format!("Step {}: {}", live.step, live.tool)
            },
        ),
        "paused" => (
            "Agent paused by user".to_string(),
            "Click Resume to allow MCP input".to_string(),
        ),
        _ => (
            "Agent idle (MCP ready)".to_string(),
            if live.tool.is_empty() {
                "Superpower Desktop MCP".to_string()
            } else {
                format!("Last: {} (step {})", live.tool, live.step)
            },
        ),
    }
}

struct SniItem {
    paths: AppPaths,
    live: Arc<RwLock<LiveStatus>>,
    notify: Arc<Notify>,
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl SniItem {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "superpower-mcp"
    }

    #[zbus(property)]
    async fn title(&self) -> String {
        let live = self.live.read().await;
        let (title, _) = format_status_lines(&live, self.paths.pause_file.exists());
        title
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> u32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    async fn icon_pixmap(&self) -> Vec<(i32, i32, Vec<u8>)> {
        let state = if self.paths.pause_file.exists() {
            "paused".to_string()
        } else {
            self.live.read().await.state.clone()
        };
        render_status_pixmap(&state)
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    async fn tool_tip(&self) -> (String, Vec<(i32, i32, Vec<u8>)>, String, String) {
        let live = self.live.read().await;
        let paused = self.paths.pause_file.exists();
        let (title, desc) = format_status_lines(&live, paused);
        let state = if paused {
            "paused"
        } else {
            live.state.as_str()
        };
        (String::new(), render_status_pixmap(state), title, desc)
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(MENU_PATH).expect("valid menu object path")
    }

    async fn activate(&self, _x: i32, _y: i32) {
        toggle_pause_file(&self.paths);
        self.notify.notify_one();
    }

    async fn secondary_activate(&self, _x: i32, _y: i32) {
        toggle_pause_file(&self.paths);
        self.notify.notify_one();
    }

    fn context_menu(&self, _x: i32, _y: i32) {}
    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
}

type MenuLayoutNode = (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>);

struct DbusMenu {
    paths: AppPaths,
    live: Arc<RwLock<LiveStatus>>,
    notify: Arc<Notify>,
    revision: AtomicU32,
}

fn prop_str(s: &str) -> OwnedVariant {
    Variant::from(s.to_string())
        .try_into()
        .expect("string OwnedVariant")
}

fn prop_bool(b: bool) -> OwnedVariant {
    Variant::from(b).try_into().expect("bool OwnedVariant")
}

fn node_to_owned_value(node: MenuLayoutNode) -> OwnedVariant {
    Variant::from(node)
        .try_into()
        .expect("tuple MenuLayoutNode OwnedVariant")
}

#[interface(name = "com.canonical.dbusmenu")]
impl DbusMenu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    async fn get_layout(
        &self,
        _parent_id: i32,
        _recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> (u32, MenuLayoutNode) {
        let live = self.live.read().await;
        let paused = self.paths.pause_file.exists();
        let (title, desc) = format_status_lines(&live, paused);

        let mut info_props = HashMap::new();
        info_props.insert("label".to_string(), prop_str(&format!("{title} — {desc}")));
        info_props.insert("enabled".to_string(), prop_bool(false));

        let mut pause_props = HashMap::new();
        pause_props.insert(
            "label".to_string(),
            prop_str(if paused {
                "Resume Agent"
            } else {
                "Pause Agent"
            }),
        );
        pause_props.insert("enabled".to_string(), prop_bool(true));

        let mut root_props = HashMap::new();
        root_props.insert("children-display".to_string(), prop_str("submenu"));

        let children = vec![
            node_to_owned_value((1, info_props, Vec::new())),
            node_to_owned_value((2, pause_props, Vec::new())),
        ];

        let rev = self.revision.load(Ordering::Relaxed);
        (rev, (0, root_props, children))
    }

    async fn get_group_properties(
        &self,
        ids: Vec<i32>,
        _property_names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, OwnedVariant>)> {
        let live = self.live.read().await;
        let paused = self.paths.pause_file.exists();
        let (title, desc) = format_status_lines(&live, paused);
        ids.into_iter()
            .map(|id| {
                let mut props = HashMap::new();
                match id {
                    1 => {
                        props.insert("label".to_string(), prop_str(&format!("{title} — {desc}")));
                        props.insert("enabled".to_string(), prop_bool(false));
                    }
                    2 => {
                        props.insert(
                            "label".to_string(),
                            prop_str(if paused {
                                "Resume Agent"
                            } else {
                                "Pause Agent"
                            }),
                        );
                        props.insert("enabled".to_string(), prop_bool(true));
                    }
                    _ => {}
                }
                (id, props)
            })
            .collect()
    }

    fn get_property(&self, _id: i32, _name: &str) -> OwnedVariant {
        prop_str("")
    }

    async fn event(&self, id: i32, event_id: &str, _data: OwnedVariant, _timestamp: u32) {
        if id == 2 && event_id == "clicked" {
            toggle_pause_file(&self.paths);
            self.revision.fetch_add(1, Ordering::Relaxed);
            self.notify.notify_one();
        }
    }

    fn about_to_show(&self, _id: i32) -> bool {
        true
    }

    #[zbus(signal)]
    async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

async fn run_sni_service(
    paths: AppPaths,
    live: Arc<RwLock<LiveStatus>>,
    notify: Arc<Notify>,
) -> Result<()> {
    let conn = Connection::session().await?;
    let bus_name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
    conn.object_server()
        .at(
            SNI_PATH,
            SniItem {
                paths: paths.clone(),
                live: Arc::clone(&live),
                notify: Arc::clone(&notify),
            },
        )
        .await?;
    conn.object_server()
        .at(
            MENU_PATH,
            DbusMenu {
                paths,
                live,
                notify: Arc::clone(&notify),
                revision: AtomicU32::new(1),
            },
        )
        .await?;
    conn.request_name(bus_name.as_str()).await?;

    let watcher = Proxy::new(&conn, WATCHER_DEST, WATCHER_PATH, WATCHER_IFACE).await?;
    watcher
        .call::<_, _, ()>("RegisterStatusNotifierItem", &(bus_name.as_str(),))
        .await?;

    let sni_ref = conn
        .object_server()
        .interface::<_, SniItem>(SNI_PATH)
        .await?;
    let menu_ref = conn
        .object_server()
        .interface::<_, DbusMenu>(MENU_PATH)
        .await?;

    let mut rev = 1u32;
    loop {
        notify.notified().await;
        rev = rev.wrapping_add(1);
        let _ = SniItem::new_icon(sni_ref.signal_emitter()).await;
        let _ = SniItem::new_tool_tip(sni_ref.signal_emitter()).await;
        let _ = SniItem::new_status(sni_ref.signal_emitter(), "Active").await;
        let _ = DbusMenu::layout_updated(menu_ref.signal_emitter(), rev, 0).await;
    }
}

/// Standalone `superpower-mcp status-bar` command running the cross-distro `StatusNotifierItem`
/// and tailing `live_status.json` for external MCP server activity.
pub async fn run_status_bar(paths: &AppPaths) -> Result<()> {
    let live = Arc::new(RwLock::new(
        fs::read_to_string(&paths.status_file)
            .ok()
            .and_then(|raw| serde_json::from_str::<LiveStatus>(&raw).ok())
            .unwrap_or_default(),
    ));
    let notify = Arc::new(Notify::new());

    let poll_paths = paths.clone();
    let poll_live = Arc::clone(&live);
    let poll_notify = Arc::clone(&notify);
    let poller = tokio::spawn(async move {
        let mut last_raw = String::new();
        let mut last_paused = poll_paths.pause_file.exists();
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let raw = fs::read_to_string(&poll_paths.status_file).unwrap_or_default();
            let paused = poll_paths.pause_file.exists();
            if raw != last_raw || paused != last_paused {
                last_raw = raw.clone();
                last_paused = paused;
                let mut next = serde_json::from_str::<LiveStatus>(&raw).unwrap_or_default();
                next.paused = paused;
                if paused {
                    next.state = "paused".to_string();
                }
                *poll_live.write().await = next;
                poll_notify.notify_one();
            }
        }
    });

    let res = run_sni_service(paths.clone(), live, notify).await;
    poller.abort();
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_argb32_status_pixmaps_for_all_states() {
        for state in ["idle", "working", "paused"] {
            let pix = render_status_pixmap(state);
            assert_eq!(pix.len(), 1);
            assert_eq!(pix[0].0, 24);
            assert_eq!(pix[0].1, 24);
            assert_eq!(pix[0].2.len(), 24 * 24 * 4);
        }
    }

    #[test]
    fn toggles_pause_file_cleanly() {
        let base = std::env::temp_dir().join("superpower-status-test");
        let paths = AppPaths::from_base_dir(&base);
        let _ = fs::remove_dir_all(&base);

        assert!(!paths.pause_file.exists());
        assert!(toggle_pause_file(&paths));
        assert!(paths.pause_file.exists());
        assert!(!toggle_pause_file(&paths));
        assert!(!paths.pause_file.exists());

        let _ = fs::remove_dir_all(&base);
    }
}
