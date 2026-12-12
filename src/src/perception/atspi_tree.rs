use std::{collections::HashMap, fmt::Write as _, sync::Arc};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use zbus::{Connection, OwnedObjectPath, Proxy};

use crate::backend::{
    traits::{BackendError, Rect},
    windows_gnome::has_atspi_state,
};

const ATSPI_REGISTRY_DEST: &str = "org.a11y.atspi.Registry";
const ATSPI_ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
const ATSPI_ACCESSIBLE_IFACE: &str = "org.a11y.atspi.Accessible";
const ATSPI_COMPONENT_IFACE: &str = "org.a11y.atspi.Component";
const ATSPI_ACTION_IFACE: &str = "org.a11y.atspi.Action";

const ATSPI_STATE_ACTIVE: usize = 1;
const ATSPI_STATE_EDITABLE: usize = 6;
const ATSPI_STATE_ENABLED: usize = 7;
const ATSPI_STATE_FOCUSED: usize = 11;
const ATSPI_STATE_SHOWING: usize = 26;
const ATSPI_STATE_VISIBLE: usize = 29;
const ATSPI_COORD_SCREEN: u32 = 0;

const DEFAULT_MAX_DEPTH: usize = 8;
const MAX_NODES_PER_WALK: usize = 400;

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

/// Async AT-SPI2 tree walker with an ephemeral `@eN` reference cache.
pub struct AtspiInspector {
    bus: Mutex<Option<Connection>>,
    cache: Arc<Mutex<HashMap<String, UiElement>>>,
    ordered_ids: Arc<Mutex<Vec<String>>>,
}

impl AtspiInspector {
    pub fn new() -> Self {
        Self {
            bus: Mutex::new(None),
            cache: Arc::new(Mutex::new(HashMap::new())),
            ordered_ids: Arc::new(Mutex::new(Vec::new())),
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

    /// Walks the accessibility tree for a specific window (or the active focused window).
    pub async fn inspect_tree(
        &self,
        window_id: Option<u64>,
        max_depth: Option<usize>,
        interactive_only: bool,
    ) -> Result<Vec<UiElement>, BackendError> {
        let conn = self.get_bus().await?;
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

        let depth_limit = max_depth.unwrap_or(DEFAULT_MAX_DEPTH).clamp(1, 20);
        let mut target_windows: Vec<(u64, String, String)> = Vec::new();

        for (app_bus, app_path) in apps {
            let Ok(app_proxy) = Proxy::new(
                &conn,
                app_bus.as_str(),
                app_path.as_str(),
                ATSPI_ACCESSIBLE_IFACE,
            )
            .await
            else {
                continue;
            };
            let Ok(children) = app_proxy
                .call::<_, _, Vec<(String, OwnedObjectPath)>>("GetChildren", &())
                .await
            else {
                continue;
            };

            for (win_bus, win_path) in children {
                let win_id =
                    crate::backend::windows_gnome::stable_window_id(&win_bus, win_path.as_str());
                if let Some(requested) = window_id
                    && win_id != requested
                {
                    continue;
                }

                let Ok(win_acc) = Proxy::new(
                    &conn,
                    win_bus.as_str(),
                    win_path.as_str(),
                    ATSPI_ACCESSIBLE_IFACE,
                )
                .await
                else {
                    continue;
                };
                let states: Vec<u32> = win_acc.call("GetState", &()).await.unwrap_or_default();
                let is_active = has_atspi_state(&states, ATSPI_STATE_ACTIVE);
                let is_showing = has_atspi_state(&states, ATSPI_STATE_SHOWING)
                    || has_atspi_state(&states, ATSPI_STATE_VISIBLE);

                if window_id.is_none() && !is_active {
                    continue;
                }
                if is_showing || window_id.is_some() {
                    target_windows.push((win_id, win_bus, win_path.to_string()));
                }
            }
        }

        if target_windows.is_empty() && window_id.is_some() {
            return Err(BackendError::InvalidTarget(format!(
                "window {} not found on AT-SPI bus",
                window_id.unwrap_or_default()
            )));
        }

        let mut collected = Vec::new();
        let mut visited = 0usize;

        for (win_id, bus, path) in target_windows {
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(1500),
                walk_node(
                    &conn,
                    win_id,
                    &bus,
                    &path,
                    0,
                    depth_limit,
                    interactive_only,
                    &mut visited,
                    &mut collected,
                ),
            )
            .await;
            if visited >= MAX_NODES_PER_WALK {
                break;
            }
        }

        let mut cache = self.cache.lock().await;
        let mut order = self.ordered_ids.lock().await;
        cache.clear();
        order.clear();
        for el in &collected {
            cache.insert(el.id.clone(), el.clone());
            order.push(el.id.clone());
        }

        Ok(collected)
    }

    /// Searches cached (or freshly inspected) elements by case-insensitive query and optional role.
    pub async fn find_elements(
        &self,
        query: &str,
        role: Option<&str>,
        window_id: Option<u64>,
    ) -> Result<Vec<UiElement>, BackendError> {
        let elements = self.inspect_tree(window_id, None, true).await?;
        Ok(filter_elements(&elements, query, role))
    }

    pub async fn get_cached(&self, element_id: &str) -> Option<UiElement> {
        let normalized = normalize_element_id(element_id);
        self.cache.lock().await.get(&normalized).cloned()
    }

    /// Invokes AT-SPI `Action::DoAction(0)` on an element when supported.
    pub async fn try_do_default_action(&self, el: &UiElement) -> Result<bool, BackendError> {
        let conn = self.get_bus().await?;
        let action = Proxy::new(
            &conn,
            el.bus_name.as_str(),
            el.object_path.as_str(),
            ATSPI_ACTION_IFACE,
        )
        .await
        .map_err(|e| BackendError::Unavailable(format!("AT-SPI Action proxy: {e}")))?;

        let n_actions: i32 = action.get_property("NActions").await.unwrap_or(0);
        if n_actions <= 0 {
            return Ok(false);
        }
        let ok: bool = action.call("DoAction", &(0i32,)).await.unwrap_or(false);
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
    visited: &'a mut usize,
    out: &'a mut Vec<UiElement>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        if depth > max_depth || *visited >= MAX_NODES_PER_WALK {
            return;
        }
        *visited += 1;

        let Ok(acc) = Proxy::new(conn, bus_name, object_path, ATSPI_ACCESSIBLE_IFACE).await else {
            return;
        };

        let states: Vec<u32> = acc.call("GetState", &()).await.unwrap_or_default();
        let showing = has_atspi_state(&states, ATSPI_STATE_SHOWING)
            || has_atspi_state(&states, ATSPI_STATE_VISIBLE);
        if !showing && depth > 0 {
            return;
        }

        let role: String = acc
            .call("GetRoleName", &())
            .await
            .unwrap_or_else(|_| "unknown".to_string());
        let name: String = acc.get_property("Name").await.unwrap_or_default();

        // Pre-filter before issuing an extra D-Bus `GetExtents` call on non-interactive containers.
        let might_keep = if interactive_only {
            is_interactive_role(&role)
        } else {
            !name.trim().is_empty() || is_interactive_role(&role)
        };

        if might_keep
            && let Ok(comp) = Proxy::new(conn, bus_name, object_path, ATSPI_COMPONENT_IFACE).await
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
                let idx = out.len() + 1;
                let role_lower = role.to_ascii_lowercase();
                out.push(UiElement {
                    id: format!("@e{idx}"),
                    som_index: idx,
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

        if depth == max_depth || *visited >= MAX_NODES_PER_WALK {
            return;
        }

        if let Ok(children) = acc
            .call::<_, _, Vec<(String, OwnedObjectPath)>>("GetChildren", &())
            .await
        {
            for (child_bus, child_path) in children {
                if *visited >= MAX_NODES_PER_WALK {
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
