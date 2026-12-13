use std::{
    collections::{HashMap, VecDeque},
    fmt::Write as _,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use zbus::{Connection, OwnedObjectPath, Proxy};

use crate::backend::{
    traits::{BackendError, Rect, WindowInfo},
    windows_gnome::{
        ATSPI_STATE_ACTIVE, ATSPI_STATE_EDITABLE, ATSPI_STATE_ENABLED, ATSPI_STATE_FOCUSED,
        ATSPI_STATE_SHOWING, ATSPI_STATE_VISIBLE, has_atspi_state, uncached_proxy,
    },
};

const ATSPI_REGISTRY_DEST: &str = "org.a11y.atspi.Registry";
const ATSPI_ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
const ATSPI_ACCESSIBLE_IFACE: &str = "org.a11y.atspi.Accessible";
const ATSPI_COMPONENT_IFACE: &str = "org.a11y.atspi.Component";
const ATSPI_ACTION_IFACE: &str = "org.a11y.atspi.Action";

const ATSPI_COORD_SCREEN: u32 = 0;

const DEFAULT_MAX_DEPTH: usize = 8;
const MAX_CACHED_ELEMENTS: usize = 2_000;

/// Interactive or labeled UI element discovered via AT-SPI2.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiElement {
    pub id: String,
    pub som_index: usize,
    pub window_id: u64,
    pub role: String,
    pub name: String,
    pub bounds: Rect,
    pub focused: bool,
    pub enabled: bool,
    pub editable: bool,
    pub is_password: bool,
    #[serde(skip)]
    pub bus_name: String,
    #[serde(skip)]
    pub object_path: String,
}

impl UiElement {
    pub fn center(&self) -> (f64, f64) {
        (
            f64::from(self.bounds.x) + f64::from(self.bounds.width) / 2.0,
            f64::from(self.bounds.y) + f64::from(self.bounds.height) / 2.0,
        )
    }
}

/// Async AT-SPI2 tree walker with a monotonic bounded `@eN` reference cache so prior
/// element handles never silently renumber onto unrelated widgets after subsequent scans.
pub struct AtspiInspector {
    bus: Mutex<Option<Connection>>,
    cache: Arc<Mutex<HashMap<String, UiElement>>>,
    cache_order: Arc<Mutex<VecDeque<String>>>,
    next_element_id: AtomicUsize,
}

impl AtspiInspector {
    pub fn new() -> Self {
        Self {
            bus: Mutex::new(None),
            cache: Arc::new(Mutex::new(HashMap::new())),
            cache_order: Arc::new(Mutex::new(VecDeque::new())),
            next_element_id: AtomicUsize::new(1),
        }
    }

    async fn get_bus(&self) -> Result<Connection, BackendError> {
        let mut guard = self.bus.lock().await;
        if let Some(conn) = guard.as_ref() {
            return Ok(conn.clone());
        }
        let session = Connection::session()
            .await
            .map_err(|e| BackendError::Unavailable(format!("session D-Bus unavailable: {e}")))?;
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

    /// Walks the accessibility tree with configurable budgets and optional cross-DE `window_hint`
    /// (so KDE KWin and GNOME Window Calls window IDs resolve cleanly to their AT-SPI2 tree).
    pub async fn inspect_tree_with_options(
        &self,
        window_id: Option<u64>,
        window_hint: Option<&WindowInfo>,
        max_depth: Option<usize>,
        interactive_only: bool,
        max_nodes: usize,
        timeout_ms: u64,
    ) -> Result<Vec<UiElement>, BackendError> {
        let walk_timeout = Duration::from_millis(timeout_ms.clamp(300, 15_000));
        let per_app_timeout = Duration::from_millis((timeout_ms / 2).clamp(300, 2_000));
        let node_cap = max_nodes.clamp(50, 5_000);

        let conn = self.get_bus().await?;
        let root = uncached_proxy(
            &conn,
            ATSPI_REGISTRY_DEST,
            ATSPI_ROOT_PATH,
            ATSPI_ACCESSIBLE_IFACE,
        )
        .await
        .map_err(|e| BackendError::Unavailable(format!("AT-SPI root proxy: {e}")))?;

        let apps: Vec<(String, OwnedObjectPath)> =
            tokio::time::timeout(walk_timeout, root.call("GetChildren", &()))
                .await
                .map_err(|_| BackendError::Unavailable("AT-SPI GetChildren timed out".into()))?
                .map_err(|e| BackendError::Unavailable(format!("AT-SPI GetChildren: {e}")))?;

        let depth_limit = max_depth.unwrap_or(DEFAULT_MAX_DEPTH).clamp(1, 20);
        let mut target_windows: Vec<(u64, String, String)> = Vec::new();
        let hint_title = window_hint.map(|h| h.title.trim().to_ascii_lowercase());
        let hint_app = window_hint.map(|h| h.app_id.trim().to_ascii_lowercase());

        for (app_bus, app_path) in apps {
            let scan_res = tokio::time::timeout(per_app_timeout, async {
                let Ok(app_proxy) = uncached_proxy(
                    &conn,
                    app_bus.as_str(),
                    app_path.as_str(),
                    ATSPI_ACCESSIBLE_IFACE,
                )
                .await
                else {
                    return Vec::new();
                };
                let (app_name_res, children_res) = tokio::join!(
                    app_proxy.get_property::<String>("Name"),
                    app_proxy.call::<_, _, Vec<(String, OwnedObjectPath)>>("GetChildren", &())
                );
                let app_name_l = app_name_res.unwrap_or_default().to_ascii_lowercase();
                let Ok(children) = children_res else {
                    return Vec::new();
                };

                let mut matched = Vec::new();
                for (win_bus, win_path) in children {
                    let atspi_win_id = crate::backend::windows_gnome::stable_window_id(
                        &win_bus,
                        win_path.as_str(),
                    );
                    let direct_match = window_id == Some(atspi_win_id);

                    let Ok(win_acc) = uncached_proxy(
                        &conn,
                        win_bus.as_str(),
                        win_path.as_str(),
                        ATSPI_ACCESSIBLE_IFACE,
                    )
                    .await
                    else {
                        continue;
                    };
                    let (title_res, states_res) = tokio::join!(
                        win_acc.get_property::<String>("Name"),
                        win_acc.call::<_, _, Vec<u32>>("GetState", &())
                    );
                    let win_title_l = title_res.unwrap_or_default().trim().to_ascii_lowercase();
                    let states = states_res.unwrap_or_default();
                    let is_active = has_atspi_state(&states, ATSPI_STATE_ACTIVE);
                    let is_showing = has_atspi_state(&states, ATSPI_STATE_SHOWING)
                        || has_atspi_state(&states, ATSPI_STATE_VISIBLE);

                    let hint_match = if let Some(ht) = hint_title.as_deref()
                        && !ht.is_empty()
                    {
                        win_title_l == ht
                            || (!win_title_l.is_empty()
                                && (win_title_l.contains(ht) || ht.contains(&win_title_l)))
                            || (is_active
                                && hint_app
                                    .as_deref()
                                    .is_some_and(|ha| !ha.is_empty() && app_name_l.contains(ha)))
                    } else {
                        false
                    };

                    if let Some(requested) = window_id {
                        if direct_match || hint_match {
                            matched.push((requested, win_bus, win_path.to_string()));
                        }
                    } else if is_active && is_showing {
                        matched.push((atspi_win_id, win_bus, win_path.to_string()));
                    }
                }
                matched
            })
            .await;

            if let Ok(found) = scan_res {
                target_windows.extend(found);
            }
        }

        if target_windows.is_empty() && window_id.is_some() {
            return Err(BackendError::InvalidTarget(format!(
                "window {} not found on AT-SPI bus; call list_windows to refresh IDs or use find_text / screenshot for custom-canvas apps",
                window_id.unwrap_or_default()
            )));
        }

        let mut collected = Vec::new();
        let mut visited = 0usize;

        for (win_id, bus, path) in target_windows {
            let _ = tokio::time::timeout(
                walk_timeout,
                walk_node(
                    &conn,
                    win_id,
                    &bus,
                    &path,
                    0,
                    depth_limit,
                    interactive_only,
                    node_cap,
                    &mut visited,
                    &mut collected,
                ),
            )
            .await;
            if visited >= node_cap {
                break;
            }
        }

        // Assign monotonic session-wide `@eN` IDs so previously returned handles never collide.
        for el in &mut collected {
            let seq = self.next_element_id.fetch_add(1, Ordering::Relaxed);
            el.id = format!("@e{seq}");
            el.som_index = seq;
        }

        let mut cache = self.cache.lock().await;
        let mut order = self.cache_order.lock().await;
        for el in &collected {
            cache.insert(el.id.clone(), el.clone());
            order.push_back(el.id.clone());
            while order.len() > MAX_CACHED_ELEMENTS {
                if let Some(oldest) = order.pop_front() {
                    cache.remove(&oldest);
                }
            }
        }

        Ok(collected)
    }

    /// Searches freshly inspected elements by case-insensitive query and optional role.
    pub async fn find_elements(
        &self,
        query: &str,
        role: Option<&str>,
        window_id: Option<u64>,
        window_hint: Option<&WindowInfo>,
        max_nodes: usize,
        timeout_ms: u64,
    ) -> Result<Vec<UiElement>, BackendError> {
        let elements = self
            .inspect_tree_with_options(window_id, window_hint, None, true, max_nodes, timeout_ms)
            .await?;
        Ok(filter_elements(&elements, query, role))
    }

    pub async fn get_cached(&self, element_id: &str) -> Option<UiElement> {
        let normalized = normalize_element_id(element_id);
        self.cache.lock().await.get(&normalized).cloned()
    }

    /// Invokes AT-SPI `Action::DoAction(0)` on an element when supported (bounded by timeout).
    pub async fn try_do_default_action(&self, el: &UiElement) -> Result<bool, BackendError> {
        let conn = self.get_bus().await?;
        let action = uncached_proxy(
            &conn,
            el.bus_name.as_str(),
            el.object_path.as_str(),
            ATSPI_ACTION_IFACE,
        )
        .await
        .map_err(|e| BackendError::Unavailable(format!("AT-SPI Action proxy: {e}")))?;

        let n_actions: i32 =
            tokio::time::timeout(Duration::from_millis(800), action.get_property("NActions"))
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or(0);
        if n_actions <= 0 {
            return Ok(false);
        }
        let ok: bool = tokio::time::timeout(
            Duration::from_millis(1200),
            action.call("DoAction", &(0i32,)),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or(false);
        Ok(ok)
    }
}

#[allow(clippy::too_many_arguments)]
fn walk_node<'a>(
    conn: &'a Connection,
    window_id: u64,
    bus_name: &'a str,
    object_path: &'a str,
    depth: usize,
    max_depth: usize,
    interactive_only: bool,
    max_nodes: usize,
    visited: &'a mut usize,
    out: &'a mut Vec<UiElement>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        if depth > max_depth || *visited >= max_nodes {
            return;
        }
        *visited += 1;

        let Ok(acc) = uncached_proxy(conn, bus_name, object_path, ATSPI_ACCESSIBLE_IFACE).await
        else {
            return;
        };

        let states: Vec<u32> = acc.call("GetState", &()).await.unwrap_or_default();
        let showing = has_atspi_state(&states, ATSPI_STATE_SHOWING)
            || has_atspi_state(&states, ATSPI_STATE_VISIBLE);
        if !showing && depth > 0 {
            return;
        }

        let (role_res, name_res) = tokio::join!(
            acc.call::<_, _, String>("GetRoleName", &()),
            acc.get_property::<String>("Name")
        );
        let role = role_res.unwrap_or_else(|_| "unknown".to_string());
        let name = name_res.unwrap_or_default();

        // Pre-filter before issuing an extra D-Bus `GetExtents` call on non-interactive containers.
        let might_keep = if interactive_only {
            is_interactive_role(&role)
        } else {
            !name.trim().is_empty() || is_interactive_role(&role)
        };

        if might_keep
            && let Ok(comp) =
                uncached_proxy(conn, bus_name, object_path, ATSPI_COMPONENT_IFACE).await
        {
            let (x, y, w, h): (i32, i32, i32, i32) = comp
                .call("GetExtents", &(ATSPI_COORD_SCREEN,))
                .await
                .unwrap_or((0, 0, 0, 0));
            let bounds = Rect {
                x,
                y,
                width: w.max(0) as u32,
                height: h.max(0) as u32,
            };
            if should_keep_element(&role, &name, bounds, interactive_only) {
                let role_lower = role.to_ascii_lowercase();
                out.push(UiElement {
                    id: String::new(),
                    som_index: 0,
                    window_id,
                    role: role.clone(),
                    name: name.trim().to_string(),
                    bounds,
                    focused: has_atspi_state(&states, ATSPI_STATE_FOCUSED),
                    enabled: has_atspi_state(&states, ATSPI_STATE_ENABLED),
                    editable: has_atspi_state(&states, ATSPI_STATE_EDITABLE),
                    is_password: role_lower == "password text",
                    bus_name: bus_name.to_string(),
                    object_path: object_path.to_string(),
                });
            }
        }

        if depth == max_depth || *visited >= max_nodes {
            return;
        }

        if let Ok(children) = acc
            .call::<_, _, Vec<(String, OwnedObjectPath)>>("GetChildren", &())
            .await
        {
            for (child_bus, child_path) in children {
                if *visited >= max_nodes {
                    break;
                }
                walk_node(
                    conn,
                    window_id,
                    &child_bus,
                    child_path.as_str(),
                    depth + 1,
                    max_depth,
                    interactive_only,
                    max_nodes,
                    visited,
                    out,
                )
                .await;
            }
        }
    })
}

pub fn should_keep_element(role: &str, name: &str, bounds: Rect, interactive_only: bool) -> bool {
    if bounds.width == 0 || bounds.height == 0 {
        return false;
    }
    if !interactive_only {
        return !name.trim().is_empty() || is_interactive_role(role);
    }
    is_interactive_role(role)
}

pub fn is_interactive_role(role: &str) -> bool {
    matches!(
        role.to_ascii_lowercase().as_str(),
        "push button"
            | "toggle button"
            | "check box"
            | "radio button"
            | "text"
            | "entry"
            | "password text"
            | "combo box"
            | "menu"
            | "menu item"
            | "check menu item"
            | "radio menu item"
            | "link"
            | "page tab"
            | "slider"
            | "spin button"
            | "list item"
            | "tree item"
            | "switch"
            | "document web"
            | "autocomplete"
    )
}

pub fn filter_elements(elements: &[UiElement], query: &str, role: Option<&str>) -> Vec<UiElement> {
    let q = query.trim().to_lowercase();
    let role_q = role.map(|r| r.trim().to_lowercase());
    elements
        .iter()
        .filter(|el| {
            let name_match = q.is_empty() || el.name.to_lowercase().contains(&q);
            let role_match = role_q
                .as_ref()
                .is_none_or(|rq| el.role.to_lowercase().contains(rq));
            name_match && role_match
        })
        .cloned()
        .collect()
}

/// Formats UI elements into a compact, token-efficient text representation.
pub fn format_ui_tree(elements: &[UiElement]) -> String {
    if elements.is_empty() {
        return "No accessible UI elements found (custom canvas apps like Blender require find_text OCR or zoom/shortcuts).".to_string();
    }
    let mut out = String::new();
    for el in elements {
        let mut flags = Vec::new();
        if el.focused {
            flags.push("focused");
        }
        if el.editable {
            flags.push("editable");
        }
        if !el.enabled {
            flags.push("disabled");
        }
        if el.is_password {
            flags.push("password");
        }
        let flag_str = if flags.is_empty() {
            String::new()
        } else {
            format!(" {{{}}}", flags.join(","))
        };
        let label = if el.name.is_empty() {
            "<unlabeled>"
        } else {
            el.name.as_str()
        };
        let _ = writeln!(
            out,
            "{} [{}] {:?} ({},{} {}x{}){}",
            el.id,
            el.role,
            label,
            el.bounds.x,
            el.bounds.y,
            el.bounds.width,
            el.bounds.height,
            flag_str
        );
    }
    out
}

pub fn normalize_element_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("@e") {
        trimmed.to_string()
    } else if let Some(num) = trimmed.strip_prefix('e')
        && num.chars().all(|c| c.is_ascii_digit())
    {
        format!("@{trimmed}")
    } else if trimmed.chars().all(|c| c.is_ascii_digit()) {
        format!("@e{trimmed}")
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_el(id: &str, idx: usize, role: &str, name: &str) -> UiElement {
        UiElement {
            id: id.into(),
            som_index: idx,
            window_id: 1,
            role: role.into(),
            name: name.into(),
            bounds: Rect {
                x: 100,
                y: 200,
                width: 80,
                height: 30,
            },
            focused: false,
            enabled: true,
            editable: role == "text",
            is_password: false,
            bus_name: ":1.1".into(),
            object_path: "/obj".into(),
        }
    }

    #[test]
    fn filters_noise_and_interactive_roles() {
        let valid_box = Rect {
            x: 10,
            y: 10,
            width: 50,
            height: 20,
        };
        let zero_box = Rect {
            x: 0,
            y: 0,
            width: 0,
            height: 20,
        };
        assert!(should_keep_element("push button", "Save", valid_box, true));
        assert!(!should_keep_element("filler", "", valid_box, true));
        assert!(!should_keep_element("push button", "Save", zero_box, true));
        assert!(should_keep_element("label", "Status", valid_box, false));
    }

    #[test]
    fn searches_and_formats_compact_tree() {
        let elements = vec![
            sample_el("@e1", 1, "text", "Address and search bar"),
            sample_el("@e2", 2, "push button", "Download"),
        ];
        let found = filter_elements(&elements, "address", Some("text"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "@e1");

        let rendered = format_ui_tree(&elements);
        assert!(
            rendered.contains("@e1 [text] \"Address and search bar\" (100,200 80x30) {editable}")
        );
        assert!(rendered.contains("@e2 [push button] \"Download\""));
    }

    #[test]
    fn normalizes_element_id_forms() {
        assert_eq!(normalize_element_id("@e12"), "@e12");
        assert_eq!(normalize_element_id("e12"), "@e12");
        assert_eq!(normalize_element_id("12"), "@e12");
    }
}
