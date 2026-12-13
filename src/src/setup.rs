use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde_json::{Map, Value};

use crate::{
    backend::{
        apps::scan_applications, portal_session::establish_portal_session, traits::WindowManager,
        windows_gnome::UbuntuWindowManager,
    },
    config::AppPaths,
    mcp::server::ServerProfile,
};

/// Runs the 1-click E2E onboarding flow: config/policy init, 1-time Wayland portal
/// consent, multi-client MCP registration, and a self-test.
pub async fn run_setup(
    paths: &AppPaths,
    config_only: bool,
    all_clients: bool,
    custom_config_path: Option<PathBuf>,
    profile: ServerProfile,
) -> Result<()> {
    let state = paths.load_state()?;
    paths.save_state(&state)?;

    if !paths.policy_file.exists() {
        let policy = paths.load_policy()?;
        paths.save_policy(&policy)?;
    }

    println!("1/4 Config & policy ready: {}", paths.config_dir.display());

    if !config_only {
        println!("2/4 Requesting 1-time Wayland RemoteDesktop + ScreenCast portal consent...");
        match establish_portal_session(paths).await {
            Ok(handles) => {
                println!(
                    "    Portal session established (restored_from_token={}).",
                    handles.restored_from_token
                );
            }
            Err(err) => {
                println!("    Portal session skipped/unavailable on this host: {err}");
                println!(
                    "    Run `superpower-mcp setup` inside your desktop Wayland session to save the 1-time restore_token."
                );
            }
        }
    } else {
        println!("2/4 Portal consent skipped (--config-only).");
    }

    println!("3/4 Registering superpower-mcp with MCP clients...");
    let home = std::env::var("HOME").context("HOME environment variable is not set")?;
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("superpower-mcp"));
    let serve_args = serve_args_for_profile(profile);
    let mut registered = Vec::new();
    if let Some(custom) = custom_config_path {
        upsert_json_mcp_server(&custom, &exe.display().to_string(), &serve_args)?;
        registered.push(custom);
    } else {
        registered.extend(register_clients(
            Path::new(&home),
            &exe,
            all_clients,
            &serve_args,
        )?);
    }
    for path in registered {
        println!("    Updated {}", path.display());
    }

    println!("4/4 Running quick self-test...");
    let app_count = tokio::task::spawn_blocking(scan_applications)
        .await
        .map(|apps| apps.len())
        .unwrap_or(0);
    let windows_res = UbuntuWindowManager::new().list_windows().await;
    println!("    Discovered {app_count} .desktop applications.");
    match windows_res {
        Ok(wins) => println!("    AT-SPI2/Window probe ok ({} open windows).", wins.len()),
        Err(err) => println!("    AT-SPI2/Window probe note: {err}"),
    }

    println!("\nSetup complete! Start a new AI session to use superpower-mcp.");
    Ok(())
}

fn serve_args_for_profile(profile: ServerProfile) -> Vec<String> {
    match profile {
        ServerProfile::Full => vec!["serve".to_string()],
        ServerProfile::Compact => vec![
            "serve".to_string(),
            "--profile".to_string(),
            "compact".to_string(),
        ],
    }
}

fn register_clients(
    home: &Path,
    exe: &Path,
    all_clients: bool,
    serve_args: &[String],
) -> Result<Vec<PathBuf>> {
    let mut updated = Vec::new();
    let exe_str = exe.display().to_string();

    let json_clients: &[(&str, bool)] = &[
        (".gemini/config/mcp_config.json", true), // Antigravity CLI
        (".claude.json", false),                  // Claude Code
        (".cursor/mcp.json", false),              // Cursor
        (".config/Claude/claude_desktop_config.json", false), // Claude Desktop
    ];

    for (rel, detect_parent) in json_clients {
        let cfg = home.join(rel);
        let present = cfg.exists() || (*detect_parent && cfg.parent().is_some_and(|p| p.exists()));
        if all_clients || present {
            upsert_json_mcp_server(&cfg, &exe_str, serve_args)?;
            updated.push(cfg);
        }
    }

    // Codex CLI (~/.codex/config.toml) if present or requested.
    let codex_cfg = home.join(".codex/config.toml");
    if all_clients || codex_cfg.exists() || codex_cfg.parent().is_some_and(|p| p.exists()) {
        upsert_codex_toml(&codex_cfg, &exe_str, serve_args)?;
        updated.push(codex_cfg);
    }

    // If no known client directory existed yet, register Antigravity config by default.
    if updated.is_empty() {
        let agy_cfg = home.join(".gemini/config/mcp_config.json");
        upsert_json_mcp_server(&agy_cfg, &exe_str, serve_args)?;
        updated.push(agy_cfg);
    }

    Ok(updated)
}

pub fn upsert_json_mcp_server(
    config_path: &Path,
    exe_command: &str,
    serve_args: &[String],
) -> Result<()> {
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut root: Map<String, Value> = match fs::read_to_string(config_path) {
        Ok(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)
            .with_context(|| format!("parsing {}", config_path.display()))?,
        _ => Map::new(),
    };

    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .context("mcpServers must be a JSON object")?;

    servers.insert(
        "superpower-mcp".to_string(),
        serde_json::json!({
            "command": exe_command,
            "args": serve_args
        }),
    );

    let pretty = serde_json::to_string_pretty(&root)?;
    fs::write(config_path, format!("{pretty}\n"))?;
    Ok(())
}

pub fn upsert_codex_toml(
    config_path: &Path,
    exe_command: &str,
    serve_args: &[String],
) -> Result<()> {
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let existing = fs::read_to_string(config_path).unwrap_or_default();
    let header = "[mcp_servers.superpower-mcp]";
    let args_toml = serve_args
        .iter()
        .map(|a| format!("{a:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    let block = format!("{header}\ncommand = {exe_command:?}\nargs = [{args_toml}]\n");

    let updated = if let Some(start) = existing.find(header) {
        let rest = &existing[start + header.len()..];
        let end = rest
            .find("\n[")
            .map(|offset| start + header.len() + offset + 1)
            .unwrap_or(existing.len());
        format!("{}{}{}", &existing[..start], block, &existing[end..])
    } else if existing.trim().is_empty() {
        block
    } else {
        format!("{}\n\n{block}", existing.trim_end())
    };

    fs::write(config_path, updated)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!("superpower-setup-{label}-{nanos}"))
    }

    #[test]
    fn json_registration_preserves_existing_servers() {
        let root = temp_dir("json");
        let cfg = root.join(".gemini/config/mcp_config.json");
        fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        fs::write(
            &cfg,
            r#"{"mcpServers":{"cutefish-computer-use":{"command":"/usr/bin/cutefish-computer-use"}}}"#,
        )
        .unwrap();

        let args = vec!["serve".to_string()];
        upsert_json_mcp_server(&cfg, "/usr/local/bin/superpower-mcp", &args).unwrap();
        let parsed: Value = serde_json::from_str(&fs::read_to_string(&cfg).unwrap()).unwrap();
        assert!(parsed["mcpServers"]["cutefish-computer-use"].is_object());
        assert_eq!(
            parsed["mcpServers"]["superpower-mcp"]["command"],
            "/usr/local/bin/superpower-mcp"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn codex_toml_registration_is_idempotent() {
        let root = temp_dir("toml");
        let cfg = root.join(".codex/config.toml");
        fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        fs::write(&cfg, "model = \"gpt-5\"\n").unwrap();

        let args = vec!["serve".to_string()];
        upsert_codex_toml(&cfg, "/bin/superpower-mcp", &args).unwrap();
        upsert_codex_toml(&cfg, "/usr/bin/superpower-mcp", &args).unwrap();

        let text = fs::read_to_string(&cfg).unwrap();
        assert_eq!(text.matches("[mcp_servers.superpower-mcp]").count(), 1);
        assert!(text.contains("/usr/bin/superpower-mcp"));
        assert!(text.contains("model = \"gpt-5\""));

        let _ = fs::remove_dir_all(&root);
    }
}
