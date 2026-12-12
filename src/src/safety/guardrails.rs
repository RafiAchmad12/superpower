use crate::{
    backend::traits::{BackendError, WindowInfo},
    config::SafetyPolicy,
    perception::atspi_tree::UiElement,
};

const SENSITIVE_DIALOG_MARKERS: &[&str] = &[
    "authentication required",
    "polkit",
    "org.freedesktop.policykit",
    "unlock keyring",
    "unlock login keyring",
    "pinentry",
    "sudo password",
    "enter passphrase",
];

/// Validates whether mutating automation is permitted under the active `SafetyPolicy`.
pub fn check_mutation_allowed(
    policy: &SafetyPolicy,
    paused_by_user: bool,
) -> Result<(), BackendError> {
    if policy.read_only {
        return Err(BackendError::PermissionDenied(
            "read_only safety policy is enabled in ~/.config/superpower-mcp/policy.json".into(),
        ));
    }
    if policy.pause_on_human_override && paused_by_user {
        return Err(BackendError::PermissionDenied(
            "automation paused by user/compositor; resume remote control to continue".into(),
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
                "blocked interaction with sensitive app '{}' ({:?})",
                win.app_id, win.title
            )));
        }
    }

    if policy.block_password_fields
        && SENSITIVE_DIALOG_MARKERS
            .iter()
            .any(|m| title_l.contains(m) || app_l.contains(m))
    {
        return Err(BackendError::PermissionDenied(format!(
            "blocked automated input into system authentication/credential dialog ({:?}); ask the user directly",
            win.title
        )));
    }

    Ok(())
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
        assert!(check_mutation_allowed(&policy, false).is_ok());
        assert!(check_mutation_allowed(&policy, true).is_err());

        policy.read_only = true;
        assert!(check_mutation_allowed(&policy, false).is_err());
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
}
