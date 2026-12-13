use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};
#[cfg(test)]
use std::{os::unix::fs::PermissionsExt, path::Path};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const APP_DIR_NAME: &str = "superpower-mcp";
const STATE_FILE_NAME: &str = "state.json";
const POLICY_FILE_NAME: &str = "policy.json";
const LIVE_STATUS_FILE_NAME: &str = "live_status.json";
const PAUSE_FILE_NAME: &str = "pause";

/// Configurable human-like input timing parameters (in milliseconds / steps).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct InputTimingConfig {
    /// Minimum interpolation steps for human-like cursor moves.
    pub human_move_min_steps: u32,
    /// Maximum interpolation steps for human-like cursor moves.
    pub human_move_max_steps: u32,
    /// Delay per cursor interpolation step in milliseconds.
    pub human_step_ms: u64,
    /// Button hold time in milliseconds during clicks.
    pub click_hold_ms: u64,
    /// Pause between multi-click presses in milliseconds.
    pub click_gap_ms: u64,
    /// Base keystroke interval in milliseconds when `human_like=true`.
    pub type_key_ms: u64,
    /// Maximum hold_keys duration in seconds.
    pub max_hold_secs: u64,
    /// EIS handshake and capability discovery timeout in milliseconds.
    pub eis_timeout_ms: u64,
    /// Poll interval in milliseconds when `verify_changed=true`.
    pub verify_poll_ms: u64,
    /// Maximum wait in milliseconds for `verify_changed=true`.
    pub verify_timeout_ms: u64,
}

impl Default for InputTimingConfig {
    fn default() -> Self {
        Self {
            human_move_min_steps: 4,
            human_move_max_steps: 8,
            human_step_ms: 12,
            click_hold_ms: 18,
            click_gap_ms: 25,
            type_key_ms: 16,
            max_hold_secs: 10,
            eis_timeout_ms: 4_000,
            verify_poll_ms: 45,
            verify_timeout_ms: 450,
        }
    }
}

/// Configurable safety guardrails, timeouts, and universal-LLM harness defaults.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SafetyPolicy {
    /// When true, blocks all mouse, keyboard, clipboard write, and window close/move actions.
    pub read_only: bool,
    /// When true, blocks `get_clipboard` so untrusted/prompt-injected agents cannot read secrets.
    pub block_clipboard_read: bool,
    /// Block typing into AT-SPI `password text` fields and polkit/authentication prompts.
    pub block_password_fields: bool,
    /// Pause automation automatically when the compositor pauses EIS (`DevicePaused`).
    pub pause_on_human_override: bool,
    /// Maximum mutating actions allowed per 60 seconds (runaway-loop circuit breaker; 0 = unlimited).
    pub max_actions_per_minute: u32,
    /// Case-insensitive key chords blocked to prevent accidental TTY switches or session exits.
    pub blocked_key_chords: Vec<String>,
    /// Case-insensitive substrings of sensitive apps/window titles to block interaction with.
    pub blocked_apps: Vec<String>,
    /// Case-insensitive substrings identifying system authentication / credential dialogs.
    pub sensitive_dialog_markers: Vec<String>,
    /// Case-insensitive app IDs/titles treated as desktop shell noise and filtered from `list_windows`.
    pub ignored_window_apps: Vec<String>,
    /// Default pixel ruler & cursor crosshair overlay on screenshots (helps any vision LLM).
    pub default_ruler: bool,
    /// Default human-like smooth pointer movement & natural typing cadence.
    pub default_human_like: bool,
    /// Optional default max width in pixels for full screenshots (e.g. 1280 saves ~55% vision tokens).
    pub default_max_width: Option<u32>,
    /// Default JPEG encoding quality (1..=100).
    pub jpeg_quality: u8,
    /// Show the cross-distro D-Bus `StatusNotifierItem` panel indicator when serving.
    pub show_status_bar: bool,
    /// Tesseract OCR language pack (overridden by `SUPERPOWER_OCR_LANG` env var).
    pub ocr_lang: String,
    /// Minimum OCR word confidence (0.0..=100.0).
    pub ocr_min_confidence: f32,
    /// Timeout in milliseconds for local OCR subprocess execution.
    pub ocr_timeout_ms: u64,
    /// Maximum AT-SPI2 nodes visited per `get_ui_tree` / `find_elements` walk.
    pub atspi_max_nodes: usize,
    /// Timeout in milliseconds for AT-SPI2 app/tree scans.
    pub atspi_timeout_ms: u64,
    /// Timeout in milliseconds for D-Bus / portal / clipboard operations.
    pub dbus_timeout_ms: u64,
    /// Human-like pointer, typing, and verification timing parameters.
    pub input_timing: InputTimingConfig,
}

impl Default for SafetyPolicy {
    fn default() -> Self {
        let ocr_lang = std::env::var("SUPERPOWER_OCR_LANG")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "eng".to_string());
        Self {
            read_only: false,
            block_clipboard_read: false,
            block_password_fields: true,
            pause_on_human_override: true,
            max_actions_per_minute: 120,
            blocked_key_chords: vec![
                "ctrl+alt+delete".to_string(),
                "ctrl+alt+del".to_string(),
                "ctrl+alt+backspace".to_string(),
                "ctrl+alt+f1".to_string(),
                "ctrl+alt+f2".to_string(),
                "ctrl+alt+f3".to_string(),
                "ctrl+alt+f4".to_string(),
                "ctrl+alt+f5".to_string(),
                "ctrl+alt+f6".to_string(),
                "ctrl+alt+f7".to_string(),
            ],
            blocked_apps: vec![
                "1password".to_string(),
                "bitwarden".to_string(),
                "keepassxc".to_string(),
                "proton-pass".to_string(),
                "enpass".to_string(),
                "seahorse".to_string(),
                "kwalletmanager".to_string(),
                "pinentry".to_string(),
            ],
            sensitive_dialog_markers: vec![
                "authentication required".to_string(),
                "polkit".to_string(),
                "org.freedesktop.policykit".to_string(),
                "unlock keyring".to_string(),
                "unlock login keyring".to_string(),
                "pinentry".to_string(),
                "sudo password".to_string(),
                "enter passphrase".to_string(),
                "kwallet".to_string(),
                "gnome-keyring".to_string(),
            ],
            ignored_window_apps: vec![
                "gnome-shell".to_string(),
                "gjs".to_string(),
                "ibus-ui-gtk3".to_string(),
                "xdg-desktop-portal".to_string(),
                "xdg-desktop-portal-gnome".to_string(),
                "xdg-desktop-portal-gtk".to_string(),
                "xdg-desktop-portal-kde".to_string(),
            ],
            default_ruler: true,
            default_human_like: true,
            default_max_width: Some(1280),
            jpeg_quality: 82,
            show_status_bar: true,
            ocr_lang,
            ocr_min_confidence: 20.0,
            ocr_timeout_ms: 10_000,
            atspi_max_nodes: 600,
            atspi_timeout_ms: 2_000,
            dbus_timeout_ms: 3_000,
            input_timing: InputTimingConfig::default(),
        }
    }
}

/// Persistent runtime state stored locally (never committed to git).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersistedState {
    /// Rotating XDG RemoteDesktop portal restore token for 1-time consent.
    pub restore_token: Option<String>,
    /// Last active backend identifier (e.g., "gnome-portal-ei").
    pub active_backend: Option<String>,
}

/// Resolved filesystem paths for configuration, persistent state, and ephemeral runtime files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub state_file: PathBuf,
    pub policy_file: PathBuf,
    pub status_file: PathBuf,
    pub pause_file: PathBuf,
}

impl AppPaths {
    /// Resolves config paths from `SUPERPOWER_CONFIG_DIR` / `XDG_CONFIG_HOME` / `$HOME/.config`,
    /// and ephemeral runtime paths from `XDG_RUNTIME_DIR` (falling back to `config_dir`).
    pub fn resolve() -> Result<Self> {
        let config_dir = if let Ok(explicit) = std::env::var("SUPERPOWER_CONFIG_DIR")
            && !explicit.trim().is_empty()
        {
            PathBuf::from(explicit)
        } else if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.trim().is_empty()
        {
            PathBuf::from(xdg).join(APP_DIR_NAME)
        } else {
            let home = std::env::var("HOME").context("HOME environment variable is not set")?;
            PathBuf::from(home).join(".config").join(APP_DIR_NAME)
        };

        let runtime_dir = if let Ok(xdg_rt) = std::env::var("XDG_RUNTIME_DIR")
            && !xdg_rt.trim().is_empty()
        {
            PathBuf::from(xdg_rt).join(APP_DIR_NAME)
        } else {
            config_dir.clone()
        };

        Ok(Self::from_dirs(config_dir, runtime_dir))
    }

    /// Builds paths rooted under the given config base directory (keeps runtime files colocated for tests).
    #[cfg(test)]
    pub fn from_base_dir(base_dir: &Path) -> Self {
        let config_dir = base_dir.join(APP_DIR_NAME);
        Self::from_dirs(config_dir.clone(), config_dir)
    }

    fn from_dirs(config_dir: PathBuf, runtime_dir: PathBuf) -> Self {
        let state_file = config_dir.join(STATE_FILE_NAME);
        let policy_file = config_dir.join(POLICY_FILE_NAME);
        let status_file = runtime_dir.join(LIVE_STATUS_FILE_NAME);
        let pause_file = runtime_dir.join(PAUSE_FILE_NAME);
        Self {
            config_dir,
            runtime_dir,
            state_file,
            policy_file,
            status_file,
            pause_file,
        }
    }

    /// Loads safety policy if present, or returns defaults when missing.
    pub fn load_policy(&self) -> Result<SafetyPolicy> {
        match fs::read_to_string(&self.policy_file) {
            Ok(raw) => serde_json::from_str(&raw)
                .with_context(|| format!("invalid JSON in {}", self.policy_file.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(SafetyPolicy::default()),
            Err(err) => Err(err).with_context(|| format!("reading {}", self.policy_file.display())),
        }
    }

    /// Saves safety policy to disk, creating `config_dir` if needed.
    pub fn save_policy(&self, policy: &SafetyPolicy) -> Result<()> {
        fs::create_dir_all(&self.config_dir)
            .with_context(|| format!("creating {}", self.config_dir.display()))?;
        let pretty = serde_json::to_string_pretty(policy)?;
        fs::write(&self.policy_file, format!("{pretty}\n"))
            .with_context(|| format!("writing {}", self.policy_file.display()))?;
        Ok(())
    }

    /// Loads persisted state if present, or returns defaults when missing.
    pub fn load_state(&self) -> Result<PersistedState> {
        match fs::read_to_string(&self.state_file) {
            Ok(raw) => serde_json::from_str(&raw)
                .with_context(|| format!("invalid JSON in {}", self.state_file.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(PersistedState::default()),
            Err(err) => Err(err).with_context(|| format!("reading {}", self.state_file.display())),
        }
    }

    /// Atomically writes state to disk with `0600` permissions so `restore_token` stays private.
    pub fn save_state(&self, state: &PersistedState) -> Result<()> {
        fs::create_dir_all(&self.config_dir)
            .with_context(|| format!("creating {}", self.config_dir.display()))?;

        let tmp_path = self
            .config_dir
            .join(format!(".state.json.{}.tmp", std::process::id()));
        let _ = fs::remove_file(&tmp_path);
        let payload = serde_json::to_vec_pretty(state)?;

        {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&tmp_path)
                .with_context(|| format!("opening {}", tmp_path.display()))?;
            file.write_all(&payload)?;
            file.sync_all()?;
        }

        fs::rename(&tmp_path, &self.state_file)
            .with_context(|| format!("renaming temp state to {}", self.state_file.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_test_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("superpower-mcp-test-{label}-{nanos}"))
    }

    #[test]
    fn state_round_trip_and_private_permissions() {
        let root = temp_test_dir("roundtrip");
        let paths = AppPaths::from_base_dir(&root);

        assert_eq!(paths.load_state().unwrap(), PersistedState::default());

        let state = PersistedState {
            restore_token: Some("secret-token-123".to_string()),
            active_backend: Some("ubuntu-portal".to_string()),
        };
        paths.save_state(&state).unwrap();

        let loaded = paths.load_state().unwrap();
        assert_eq!(loaded, state);

        let mode = fs::metadata(&paths.state_file)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);

        let _ = fs::remove_dir_all(&root);
    }
}
