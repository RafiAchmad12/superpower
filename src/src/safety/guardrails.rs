use std::path::Path;

use crate::{
    backend::traits::{BackendError, WindowInfo},
    config::SafetyPolicy,
    perception::atspi_tree::UiElement,
};

/// Validates whether mutating automation is permitted under the active `SafetyPolicy`.
pub fn check_mutation_allowed(
    policy: &SafetyPolicy,
    paused_by_user: bool,
    policy_path: Option<&Path>,
) -> Result<(), BackendError> {
    if policy.read_only {
        let location = policy_path
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "policy.json".to_string());
        return Err(BackendError::PermissionDenied(format!(
            "read_only safety policy is enabled in {location}; set \"read_only\": false to allow input"
        )));
    }
    if policy.pause_on_human_override && paused_by_user {
        return Err(BackendError::PermissionDenied(
            "automation paused by user/compositor; click Resume in the top-bar indicator or clear the pause file to continue".into(),
        ));
    }
    Ok(())
}

/// Checks if a target window belongs to a blocked app or sensitive credential dialog.
pub fn check_window_allowed(policy: &SafetyPolicy, win: &WindowInfo) -> Result<(), BackendError> {
    let title_l = win.title.to_lowercase();
    let app_l = win.app_id.to_lowercase();

    for blocked in &policy.blocked_apps {
        let needle = blocked.trim().to_lowercase();
        if !needle.is_empty() && (title_l.contains(&needle) || app_l.contains(&needle)) {
            return Err(BackendError::PermissionDenied(format!(
                "blocked interaction with sensitive app '{}' ({:?}); ask the user directly or adjust blocked_apps in policy.json",
                win.app_id, win.title
            )));
        }
    }

    if policy.block_password_fields
        && policy.sensitive_dialog_markers.iter().any(|m| {
            let needle = m.trim().to_lowercase();
            !needle.is_empty() && (title_l.contains(&needle) || app_l.contains(&needle))
        })
    {
        return Err(BackendError::PermissionDenied(format!(
            "blocked automated input into system authentication/credential dialog ({:?}); ask the user directly",
            win.title
        )));
    }

    Ok(())
}

/// Blocks dangerous system key chords configured in `SafetyPolicy::blocked_key_chords`
/// (e.g. `ctrl+alt+delete`, `ctrl+alt+f1`..`f7`) so local models cannot disrupt the desktop session.
pub fn check_key_chord_allowed(policy: &SafetyPolicy, keys: &str) -> Result<(), BackendError> {
    let normalized = normalize_chord_for_guard(keys);
    if normalized.is_empty() {
        return Ok(());
    }
    for blocked in &policy.blocked_key_chords {
        if normalize_chord_for_guard(blocked) == normalized {
            return Err(BackendError::PermissionDenied(format!(
                "blocked dangerous key chord '{keys}' (configured in blocked_key_chords in policy.json)"
            )));
        }
    }
    Ok(())
}

/// Blocks clipboard read when `SafetyPolicy::block_clipboard_read` is enabled.
pub fn check_clipboard_read_allowed(
    policy: &SafetyPolicy,
    policy_path: Option<&Path>,
) -> Result<(), BackendError> {
    if policy.block_clipboard_read {
        let location = policy_path
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "policy.json".to_string());
        return Err(BackendError::PermissionDenied(format!(
            "clipboard read is blocked by block_clipboard_read in {location}"
        )));
    }
    Ok(())
}

fn normalize_chord_for_guard(chord: &str) -> String {
    let mut parts: Vec<String> = chord
        .split('+')
        .map(|p| match p.trim().to_ascii_lowercase().as_str() {
            "control" => "ctrl".to_string(),
            "del" => "delete".to_string(),
            "meta" | "win" | "cmd" | "command" => "super".to_string(),
            other => other.to_string(),
        })
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() > 1 {
        let last = parts.pop().unwrap();
        parts.sort();
        parts.dedup();
        parts.push(last);
    }
    parts.join("+")
}

/// Refuses automated typing into AT-SPI `password text` elements when enabled.
pub fn check_element_typing_allowed(
    policy: &SafetyPolicy,
    el: &UiElement,
) -> Result<(), BackendError> {
    if policy.block_password_fields && el.is_password {
        return Err(BackendError::PermissionDenied(format!(
            "blocked automated typing into password field {} ({:?}); ask the user to enter credentials",
            el.id, el.name
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::traits::Rect;

    fn sample_window(title: &str, app_id: &str) -> WindowInfo {
        WindowInfo {
            id: 1,
            title: title.into(),
            app_id: app_id.into(),
            frame: Rect {
                x: 0,
                y: 0,
                width: 400,
                height: 300,
            },
            is_focused: true,
        }
    }

    #[test]
    fn enforces_read_only_and_human_pause() {
        let mut policy = SafetyPolicy::default();
        assert!(check_mutation_allowed(&policy, false, None).is_ok());
        assert!(check_mutation_allowed(&policy, true, None).is_err());

        policy.read_only = true;
        assert!(check_mutation_allowed(&policy, false, None).is_err());
    }

    #[test]
    fn blocks_credential_dialogs_and_password_fields() {
        let policy = SafetyPolicy::default();
        assert!(
            check_window_allowed(
                &policy,
                &sample_window("Authentication Required", "polkit-gnome")
            )
            .is_err()
        );
        assert!(
            check_window_allowed(&policy, &sample_window("Vault - Bitwarden", "bitwarden"))
                .is_err()
        );
        assert!(check_window_allowed(&policy, &sample_window("Blender 4.3", "blender")).is_ok());

        let pwd = UiElement {
            id: "@e1".into(),
            som_index: 1,
            window_id: 1,
            role: "password text".into(),
            name: "Password".into(),
            bounds: Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 30,
            },
            focused: true,
            enabled: true,
            editable: true,
            is_password: true,
            bus_name: String::new(),
            object_path: String::new(),
        };
        assert!(check_element_typing_allowed(&policy, &pwd).is_err());
    }

    #[test]
    fn blocks_dangerous_chords_and_optional_clipboard_reads() {
        let mut policy = SafetyPolicy::default();
        assert!(check_key_chord_allowed(&policy, "ctrl+alt+delete").is_err());
        assert!(check_key_chord_allowed(&policy, "ALT+CONTROL+DEL").is_err());
        assert!(check_key_chord_allowed(&policy, "Ctrl+Alt+F2").is_err());
        assert!(check_key_chord_allowed(&policy, "ctrl+s").is_ok());

        assert!(check_clipboard_read_allowed(&policy, None).is_ok());
        policy.block_clipboard_read = true;
        assert!(check_clipboard_read_allowed(&policy, None).is_err());
    }
}
