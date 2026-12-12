use std::{
    fs,
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::AppPaths;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LiveStatus {
    pub state: String,
    pub tool: String,
    pub step: u64,
    pub paused: bool,
    pub pid: u32,
}

/// Tracks live MCP tool activity in `live_status.json` and optionally manages the
/// floating desktop status-bar companion process.
pub struct StatusTracker {
    paths: AppPaths,
    step: AtomicU64,
    child: Mutex<Option<Child>>,
}

impl Drop for StatusTracker {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.paths.status_file);
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl StatusTracker {
    pub fn new(paths: AppPaths) -> Self {
        Self {
            paths,
            step: AtomicU64::new(0),
            child: Mutex::new(None),
        }
    }

    /// Spawns the `superpower-mcp status-bar` companion process when running in a live
    /// desktop session and `show_status_bar` is enabled.
    pub fn maybe_spawn_bar(&self, enabled: bool) {
        if !enabled || std::env::var_os("SUPERPOWER_NO_STATUS_BAR").is_some() {
            return;
        }
        let has_display =
            std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
        if !has_display {
            return;
        }
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let mut cmd = Command::new(exe);
        cmd.arg("status-bar")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Ok(child) = cmd.spawn()
            && let Ok(mut guard) = self.child.lock()
        {
            *guard = Some(child);
        }
    }

    pub fn begin_tool(&self, tool: &str) {
        let step = self.step.fetch_add(1, Ordering::Relaxed) + 1;
        self.write_status("working", tool, step);
    }

    pub fn end_tool(&self, tool: &str) {
        let step = self.step.load(Ordering::Relaxed);
        let state = if self.paths.pause_file.exists() {
            "paused"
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
        let Ok(json) = serde_json::to_string(&payload) else {
            return;
        };
        let _ = fs::create_dir_all(&self.paths.config_dir);
        let tmp = self.paths.status_file.with_extension("json.tmp");
        if fs::write(&tmp, json).is_ok() {
            let _ = fs::rename(&tmp, &self.paths.status_file);
        }
    }
}

const STATUS_BAR_PY: &str = r#"
import json, os, sys
import gi
gi.require_version("Gtk", "4.0")
from gi.repository import Gtk, GLib, Gdk

STATUS_FILE = sys.argv[1]
PAUSE_FILE = sys.argv[2]

CSS = b"""
window.status-pill {
  background-color: rgba(20, 22, 28, 0.92);
  border-radius: 14px;
  border: 1px solid rgba(255, 145, 50, 0.65);
  color: #f4f6fa;
}
.dot-working { color: #ff9f43; font-weight: bold; }
.dot-idle { color: #2ed573; font-weight: bold; }
.dot-paused { color: #ff4757; font-weight: bold; }
.pill-text { font-size: 13px; font-weight: 600; color: #f4f6fa; }
.pill-sub { font-size: 11px; color: #a4b0be; }
button.pause-btn {
  background: rgba(255, 255, 255, 0.12);
  color: #ffffff;
  border-radius: 8px;
  padding: 2px 10px;
  font-size: 11px;
}
"""

def pid_alive(pid):
    if not pid:
        return True
    try:
        os.kill(int(pid), 0)
        return True
    except OSError:
        return False

class StatusBarApp(Gtk.Application):
    def __init__(self):
        super().__init__(application_id="dev.superpower.StatusBar")
        self.win = None
        self.dot = None
        self.title_lbl = None
        self.sub_lbl = None
        self.pause_btn = None
        self.last_pid = None

    def do_activate(self):
        provider = Gtk.CssProvider()
        provider.load_from_data(CSS)
        Gtk.StyleContext.add_provider_for_display(
            Gdk.Display.get_default(), provider, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION
        )

        self.win = Gtk.ApplicationWindow(application=self)
        self.win.set_title("Superpower MCP Status")
        self.win.set_decorated(False)
        self.win.set_resizable(False)
        self.win.add_css_class("status-pill")

        box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        box.set_margin_top(7)
        box.set_margin_bottom(7)
        box.set_margin_start(12)
        box.set_margin_end(10)

        self.dot = Gtk.Label(label="●")
        self.dot.add_css_class("dot-idle")

        text_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=1)
        self.title_lbl = Gtk.Label(label="Agent is idle (MCP ready)")
        self.title_lbl.set_halign(Gtk.Align.START)
        self.title_lbl.add_css_class("pill-text")
        self.sub_lbl = Gtk.Label(label="Superpower Desktop MCP")
        self.sub_lbl.set_halign(Gtk.Align.START)
        self.sub_lbl.add_css_class("pill-sub")
        text_box.append(self.title_lbl)
        text_box.append(self.sub_lbl)

        self.pause_btn = Gtk.Button(label="Pause")
        self.pause_btn.add_css_class("pause-btn")
        self.pause_btn.connect("clicked", self.on_toggle_pause)

        box.append(self.dot)
        box.append(text_box)
        box.append(self.pause_btn)
        self.win.set_child(box)
        self.win.present()

        GLib.timeout_add(150, self.poll_status)

    def on_toggle_pause(self, _btn):
        if os.path.exists(PAUSE_FILE):
            try:
                os.remove(PAUSE_FILE)
            except OSError:
                pass
        else:
            try:
                os.makedirs(os.path.dirname(PAUSE_FILE), exist_ok=True)
                with open(PAUSE_FILE, "w") as f:
                    f.write("paused\n")
            except OSError:
                pass
        self.poll_status()

    def poll_status(self):
        paused = os.path.exists(PAUSE_FILE)
        self.pause_btn.set_label("Resume" if paused else "Pause")
        data = None
        if os.path.exists(STATUS_FILE):
            try:
                with open(STATUS_FILE, "r") as f:
                    data = json.load(f)
            except Exception:
                data = None

        if data:
            self.last_pid = data.get("pid")
            if not pid_alive(self.last_pid):
                self.quit()
                return False
            st = "paused" if paused else data.get("state", "idle")
            tool = data.get("tool", "")
            step = data.get("step", 0)
            for cls in ("dot-working", "dot-idle", "dot-paused"):
                self.dot.remove_css_class(cls)
            if st == "working":
                self.dot.add_css_class("dot-working")
                self.title_lbl.set_text("Agent is working with MCP")
                self.sub_lbl.set_text(f"Step {step}: {tool}" if tool else f"Step {step}")
            elif st == "paused":
                self.dot.add_css_class("dot-paused")
                self.title_lbl.set_text("Agent paused by user")
                self.sub_lbl.set_text("Click Resume to allow MCP input")
            else:
                self.dot.add_css_class("dot-idle")
                self.title_lbl.set_text("Agent idle (MCP connected)")
                self.sub_lbl.set_text(f"Last: {tool} (step {step})" if tool else "Ready")
        elif paused:
            self.dot.remove_css_class("dot-working")
            self.dot.remove_css_class("dot-idle")
            self.dot.add_css_class("dot-paused")
            self.title_lbl.set_text("Agent paused by user")
            self.sub_lbl.set_text("Click Resume to allow MCP input")
        return True

StatusBarApp().run(None)
"#;

/// Launches the lightweight GTK4 floating status bar ("Agent is working with MCP").
pub fn run_status_bar(paths: &AppPaths) -> Result<()> {
    fs::create_dir_all(&paths.config_dir)?;
    let status = Command::new("python3")
        .arg("-c")
        .arg(STATUS_BAR_PY)
        .arg(&paths.status_file)
        .arg(&paths.pause_file)
        .status()
        .context("failed to launch python3 GTK4 status bar")?;
    if !status.success() {
        anyhow::bail!("status-bar exited with {status}");
    }
    Ok(())
}
