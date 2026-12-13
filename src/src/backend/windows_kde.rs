use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use serde::Deserialize;
use tokio::sync::{Mutex, oneshot};
use zbus::{Connection, Proxy, interface};

use crate::backend::traits::{BackendError, Rect, WindowInfo};

const KWIN_DEST: &str = "org.kde.KWin";
const KWIN_SCRIPTING_PATH: &str = "/Scripting";
const KWIN_SCRIPTING_IFACE: &str = "org.kde.kwin.Scripting";
const KWIN_SCRIPT_IFACE: &str = "org.kde.kwin.Script";
const BRIDGE_PATH: &str = "/SuperpowerKWinBridge";
const BRIDGE_IFACE: &str = "org.superpower.KWinBridge";

#[derive(Debug, Deserialize)]
struct KWinWindowJson {
    #[serde(rename = "internalId")]
    internal_id: String,
    #[serde(default)]
    title: String,
    #[serde(rename = "appId", default)]
    app_id: String,
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
    #[serde(default)]
    width: i32,
    #[serde(default)]
    height: i32,
    #[serde(default)]
    focused: bool,
}

struct KWinBridge {
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<String>>>>,
}

#[interface(name = "org.superpower.KWinBridge")]
impl KWinBridge {
    async fn report(&self, token: &str, payload: &str) {
        if let Some(tx) = self.pending.lock().await.remove(token) {
            let _ = tx.send(payload.to_string());
        }
    }
}

/// KDE Plasma 6 (KWin Wayland) window manager using `org.kde.kwin.Scripting`
/// with a `callDBus` callback bridge (zero external tools or journald parsing).
pub struct KWinWindowManager {
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<String>>>>,
    bridge_registered: Mutex<bool>,
    seq: AtomicU64,
    id_to_internal: Mutex<HashMap<u64, String>>,
}

impl KWinWindowManager {
    pub fn new() -> Self {
        Self {
            pending: Arc::new(Mutex::new(HashMap::new())),
            bridge_registered: Mutex::new(false),
            seq: AtomicU64::new(1),
            id_to_internal: Mutex::new(HashMap::new()),
        }
    }

    pub async fn is_available(conn: &Connection) -> bool {
        let Ok(proxy) =
            Proxy::new(conn, KWIN_DEST, KWIN_SCRIPTING_PATH, KWIN_SCRIPTING_IFACE).await
        else {
            return false;
        };
        proxy.introspect().await.is_ok()
    }

    async fn ensure_bridge(&self, conn: &Connection) -> Result<String, BackendError> {
        let mut reg = self.bridge_registered.lock().await;
        if !*reg {
            let bridge = KWinBridge {
                pending: Arc::clone(&self.pending),
            };
            conn.object_server()
                .at(BRIDGE_PATH, bridge)
                .await
                .map_err(|e| {
                    BackendError::Internal(format!("registering KWin D-Bus bridge: {e}"))
                })?;
            *reg = true;
        }
        conn.unique_name()
            .map(|n| n.as_str().to_string())
            .ok_or_else(|| {
                BackendError::Unavailable("session D-Bus connection has no unique name".into())
            })
    }

    async fn run_script(
        &self,
        conn: &Connection,
        script_body: &str,
    ) -> Result<String, BackendError> {
        let bus_name = self.ensure_bridge(conn).await?;
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let token = format!("sp-{}-{seq}", std::process::id());
        let plugin_name = format!("superpower_kwin_{token}");

        let full_js = format!(
            "const __SP_BUS = {bus};\nconst __SP_TOKEN = {tok};\nfunction __spReport(val) {{ callDBus(__SP_BUS, {path}, {iface}, \"Report\", __SP_TOKEN, JSON.stringify(val)); }}\n{script_body}\n",
            bus = serde_json::to_string(&bus_name).unwrap_or_default(),
            tok = serde_json::to_string(&token).unwrap_or_default(),
            path = serde_json::to_string(BRIDGE_PATH).unwrap_or_default(),
            iface = serde_json::to_string(BRIDGE_IFACE).unwrap_or_default(),
        );

        let script_path = write_private_temp_script(&token, &full_js)?;
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(token.clone(), tx);

        let result = self
            .execute_loaded_script(conn, &script_path, &plugin_name, rx)
            .await;

        self.pending.lock().await.remove(&token);
        let _ = fs::remove_file(&script_path);
        result
    }

    async fn execute_loaded_script(
        &self,
        conn: &Connection,
        script_path: &Path,
        plugin_name: &str,
        rx: oneshot::Receiver<String>,
    ) -> Result<String, BackendError> {
        let scripting = Proxy::new(conn, KWIN_DEST, KWIN_SCRIPTING_PATH, KWIN_SCRIPTING_IFACE)
            .await
            .map_err(|e| BackendError::Unavailable(format!("KWin Scripting proxy: {e}")))?;

        let path_str = script_path.display().to_string();
        let script_id: i32 = scripting
            .call("loadScript", &(path_str.as_str(), plugin_name))
            .await
            .map_err(|e| BackendError::Unavailable(format!("KWin loadScript failed: {e}")))?;

        let obj_path = format!("/Scripting/Script{script_id}");
        if let Ok(script_proxy) =
            Proxy::new(conn, KWIN_DEST, obj_path.as_str(), KWIN_SCRIPT_IFACE).await
        {
            let run_res = script_proxy.call::<_, _, ()>("run", &()).await;
            if let Err(err) = run_res {
                let _ = scripting
                    .call::<_, _, bool>("unloadScript", &(plugin_name,))
                    .await;
                return Err(BackendError::Internal(format!(
                    "KWin Script.run failed: {err}"
                )));
            }
        }

        let wait_res = tokio::time::timeout(Duration::from_secs(2), rx).await;
        // Always unload the temporary KWin script even if waiting timed out.
        let _ = scripting
            .call::<_, _, bool>("unloadScript", &(plugin_name,))
            .await;

        let payload = wait_res
            .map_err(|_| {
                BackendError::Internal("timed out waiting for KWin script callback".into())
            })?
            .map_err(|_| BackendError::Internal("KWin script callback channel closed".into()))?;
        Ok(payload)
    }

    pub async fn list_windows(&self, conn: &Connection) -> Result<Vec<WindowInfo>, BackendError> {
        let js = r#"
const out = [];
const active = workspace.activeWindow;
for (const w of workspace.windowList()) {
    if (!w || w.specialWindow || w.desktopWindow || w.dock || w.skipTaskbar) continue;
    const g = w.frameGeometry;
    if (!g || g.width <= 0 || g.height <= 0) continue;
    const title = w.caption || "";
    if (!title.trim()) continue;
    out.push({
        internalId: String(w.internalId),
        title: title,
        appId: w.resourceClass || w.desktopFileName || "",
        x: Math.round(g.x),
        y: Math.round(g.y),
        width: Math.round(g.width),
        height: Math.round(g.height),
        focused: active === w
    });
}
__spReport(out);
"#;
        let payload = self.run_script(conn, js).await?;
        let (windows, map) = parse_kwin_windows(&payload)?;
        *self.id_to_internal.lock().await = map;
        Ok(windows)
    }

    async fn resolve_internal_id(
        &self,
        conn: &Connection,
        window_id: u64,
    ) -> Result<String, BackendError> {
        if let Some(id) = self.id_to_internal.lock().await.get(&window_id).cloned() {
            return Ok(id);
        }
        let _ = self.list_windows(conn).await?;
        self.id_to_internal
            .lock()
            .await
            .get(&window_id)
            .cloned()
            .ok_or_else(|| BackendError::InvalidTarget(format!("unknown KWin window {window_id}")))
    }

    pub async fn activate_window(
        &self,
        conn: &Connection,
        window_id: u64,
    ) -> Result<(), BackendError> {
        let internal = self.resolve_internal_id(conn, window_id).await?;
        let js = format!(
            r#"
const target = {target};
let ok = false;
for (const w of workspace.windowList()) {{
    if (String(w.internalId) === target) {{
        if (w.minimized) w.minimized = false;
        workspace.activeWindow = w;
        ok = true;
        break;
    }}
}}
__spReport({{ ok }});
"#,
            target = serde_json::to_string(&internal).unwrap_or_default()
        );
        let payload = self.run_script(conn, &js).await?;
        check_ok_response(&payload, "KWin activate_window")
    }

    pub async fn set_window_frame(
        &self,
        conn: &Connection,
        window_id: u64,
        frame: Rect,
    ) -> Result<Rect, BackendError> {
        let internal = self.resolve_internal_id(conn, window_id).await?;
        let js = format!(
            r#"
const target = {target};
let res = null;
for (const w of workspace.windowList()) {{
    if (String(w.internalId) === target) {{
        if (w.minimized) w.minimized = false;
        w.setMaximize(false, false);
        w.frameGeometry = {{ x: {x}, y: {y}, width: {w}, height: {h} }};
        const g = w.frameGeometry;
        res = {{ x: Math.round(g.x), y: Math.round(g.y), width: Math.round(g.width), height: Math.round(g.height) }};
        break;
    }}
}}
__spReport(res);
"#,
            target = serde_json::to_string(&internal).unwrap_or_default(),
            x = frame.x,
            y = frame.y,
            w = frame.width,
            h = frame.height,
        );
        let payload = self.run_script(conn, &js).await?;
        let rect: Option<Rect> = serde_json::from_str(&payload)
            .map_err(|e| BackendError::Internal(format!("invalid KWin frame JSON: {e}")))?;
        rect.ok_or_else(|| BackendError::InvalidTarget(format!("window {window_id} not found")))
    }

    pub async fn close_window(
        &self,
        conn: &Connection,
        window_id: u64,
    ) -> Result<(), BackendError> {
        let internal = self.resolve_internal_id(conn, window_id).await?;
        let js = format!(
            r#"
const target = {target};
let ok = false;
for (const w of workspace.windowList()) {{
    if (String(w.internalId) === target) {{
        w.closeWindow();
        ok = true;
        break;
    }}
}}
__spReport({{ ok }});
"#,
            target = serde_json::to_string(&internal).unwrap_or_default()
        );
        let payload = self.run_script(conn, &js).await?;
        check_ok_response(&payload, "KWin close_window")
    }
}

fn write_private_temp_script(token: &str, contents: &str) -> Result<PathBuf, BackendError> {
    let base = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let path = base.join(format!("superpower-kwin-{token}.js"));
    let _ = fs::remove_file(&path);

    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .map_err(|e| {
            BackendError::Internal(format!("creating KWin script {}: {e}", path.display()))
        })?;
    file.write_all(contents.as_bytes())
        .map_err(|e| BackendError::Internal(format!("writing KWin script: {e}")))?;
    Ok(path)
}

pub fn parse_kwin_windows(
    payload: &str,
) -> Result<(Vec<WindowInfo>, HashMap<u64, String>), BackendError> {
    let raw: Vec<KWinWindowJson> = serde_json::from_str(payload)
        .map_err(|e| BackendError::Internal(format!("invalid KWin window list JSON: {e}")))?;
    let mut windows = Vec::with_capacity(raw.len());
    let mut map = HashMap::with_capacity(raw.len());

    for item in raw {
        let id = crate::backend::windows_gnome::stable_window_id("kwin", &item.internal_id);
        map.insert(id, item.internal_id);
        windows.push(WindowInfo {
            id,
            title: item.title,
            app_id: item.app_id,
            frame: Rect {
                x: item.x,
                y: item.y,
                width: item.width.max(0) as u32,
                height: item.height.max(0) as u32,
            },
            is_focused: item.focused,
        });
    }
    windows.sort_by_key(|w| (!w.is_focused, w.title.to_lowercase()));
    Ok((windows, map))
}

fn check_ok_response(payload: &str, action: &str) -> Result<(), BackendError> {
    #[derive(Deserialize)]
    struct OkResp {
        ok: bool,
    }
    let resp: OkResp = serde_json::from_str(payload)
        .map_err(|e| BackendError::Internal(format!("{action} response parse: {e}")))?;
    if !resp.ok {
        return Err(BackendError::InvalidTarget(format!(
            "{action}: target window not found"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kwin_window_list_json_and_sorts_focused_first() {
        let json = r#"[
            {"internalId":"{111}","title":"Konsole","appId":"org.kde.konsole","x":10,"y":20,"width":800,"height":600,"focused":false},
            {"internalId":"{222}","title":"Blender","appId":"blender","x":0,"y":0,"width":1920,"height":1080,"focused":true}
        ]"#;
        let (windows, map) = parse_kwin_windows(json).unwrap();
        assert_eq!(windows.len(), 2);
        assert!(windows[0].is_focused);
        assert_eq!(windows[0].title, "Blender");
        assert_eq!(map.get(&windows[0].id).map(String::as_str), Some("{222}"));
    }
}
