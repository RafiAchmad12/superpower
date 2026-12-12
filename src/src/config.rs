#[cfg(test)]
use std::os::unix::fs::PermissionsExt;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const APP_DIR_NAME: &str = "superpower-mcp";
const STATE_FILE_NAME: &str = "state.json";
const POLICY_FILE_NAME: &str = "policy.json";
const LIVE_STATUS_FILE_NAME: &str = "live_status.json";
const PAUSE_FILE_NAME: &str = "pause";

/// Configurable safety guardrails and small-LLM harness defaults.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SafetyPolicy {
    /// When true, blocks all mouse, keyboard, clipboard write, and window close/move actions.
    pub read_only: bool,
    /// Block typing into AT-SPI `password text` fields and polkit/authentication prompts.
    pub block_password_fields: bool,
    /// Pause automation automatically when the compositor pauses EIS (`DevicePaused`).
    pub pause_on_human_override: bool,
    /// Case-insensitive substrings of sensitive apps/window titles to block interaction with.
    pub blocked_apps: Vec<String>,
    /// Default pixel ruler & cursor crosshair overlay on screenshots (helps small LLMs).
    pub default_ruler: bool,
    /// Default human-like smooth pointer movement & natural typing cadence.
    pub default_human_like: bool,
    /// Optional default max width in pixels for full screenshots (e.g. 1280 saves ~55% vision tokens).
    pub default_max_width: Option<u32>,
    /// Show the floating "Agent is working with MCP" desktop status pill when serving.
    pub show_status_bar: bool,
}

impl Default for SafetyPolicy {
    fn default() -> Self {
        Self {
            read_only: false,
            block_password_fields: true,
            pause_on_human_override: true,
            blocked_apps: vec![
                "1password".to_string(),
                "bitwarden".to_string(),
                "keepassxc".to_string(),
            ],
            default_ruler: true,
            default_human_like: true,
            default_max_width: Some(1280),
            show_status_bar: true,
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

/// Resolved filesystem paths for configuration and state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub state_file: PathBuf,
    pub policy_file: PathBuf,
    pub status_file: PathBuf,
    pub pause_file: PathBuf,
}

impl AppPaths {
    /// Resolves config paths from `XDG_CONFIG_HOME` or `$HOME/.config`.
    pub fn resolve() -> Result<Self> {
        let base = if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.is_empty()
        {
            PathBuf::from(xdg)
        } else {
            let home = std::env::var("HOME").context("HOME environment variable is not set")?;
            PathBuf::from(home).join(".config")
        };

        Ok(Self::from_base_dir(&base))
    }

    /// Builds paths rooted under the given config base directory.
    pub fn from_base_dir(base_dir: &Path) -> Self {
        let config_dir = base_dir.join(APP_DIR_NAME);
        let state_file = config_dir.join(STATE_FILE_NAME);
        let policy_file = config_dir.join(POLICY_FILE_NAME);
        let status_file = config_dir.join(LIVE_STATUS_FILE_NAME);
        let pause_file = config_dir.join(PAUSE_FILE_NAME);
        Self {
            config_dir,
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

        let tmp_path = self.config_dir.join(".state.json.tmp");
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
