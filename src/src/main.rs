mod backend;
mod config;
mod mcp;
mod perception;

use std::{fs, path::PathBuf, process::Command};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use rmcp::{ServiceExt, transport::stdio};
use serde_json::{Map, Value};
use tracing_subscriber::EnvFilter;

use crate::{
    backend::portal_session::establish_portal_session, config::AppPaths,
    mcp::server::SuperpowerServer,
};

#[derive(Debug, Parser)]
#[command(
    name = "superpower-mcp",
    version,
    about = "Cross-distro Wayland desktop automation MCP server"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Run the MCP server over stdio (default).
    Serve,
    /// Check Ubuntu Wayland, portal, PipeWire, and AT-SPI2 readiness.
    Doctor,
    /// Run 1-time interactive setup (portal consent + MCP client registration).
    Setup {
        /// Skip portal authorization prompt and only register MCP client config.
        #[arg(long)]
        config_only: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let paths = AppPaths::resolve()?;

    match cli.command.unwrap_or(Commands::Serve) {
        Commands::Serve => run_serve(paths).await,
        Commands::Doctor => run_doctor(&paths),
        Commands::Setup { config_only } => run_setup(&paths, config_only).await,
    }
}

async fn run_serve(paths: AppPaths) -> Result<()> {
    // CRITICAL: stdout is reserved exclusively for MCP JSON-RPC frames.
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .without_time()
        .init();

    tracing::info!(
        config_dir = %paths.config_dir.display(),
        "starting superpower-mcp stdio server"
    );

    let service = SuperpowerServer::new(paths).serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}

fn run_doctor(paths: &AppPaths) -> Result<()> {
    println!("superpower-mcp v{} diagnostics", env!("CARGO_PKG_VERSION"));
    println!("  config_dir: {}", paths.config_dir.display());
    println!("  XDG_SESSION_TYPE: {}", env_or_missing("XDG_SESSION_TYPE"));
    println!(
        "  XDG_CURRENT_DESKTOP: {}",
        env_or_missing("XDG_CURRENT_DESKTOP")
    );
    println!("  WAYLAND_DISPLAY: {}", env_or_missing("WAYLAND_DISPLAY"));
    println!(
        "  DBUS_SESSION_BUS_ADDRESS: {}",
        if std::env::var("DBUS_SESSION_BUS_ADDRESS").is_ok() {
            "set"
        } else {
            "missing"
        }
    );

    let state = paths.load_state()?;
    println!(
        "  restore_token: {}",
        if state.restore_token.is_some() {
            "present"
        } else {
            "not set (run `superpower-mcp setup` on Ubuntu GNOME)"
        }
    );

    for bin in [
        "xdg-desktop-portal-gnome",
        "pipewire",
        "gst-launch-1.0",
        "tesseract",
        "wl-copy",
        "wl-paste",
        "ydotool",
        "gio",
    ] {
        let present = command_exists(bin);
        println!(
            "  binary {bin}: {}",
            if present { "found" } else { "missing" }
        );
    }

    Ok(())
}

async fn run_setup(paths: &AppPaths, config_only: bool) -> Result<()> {
    let state = paths.load_state()?;
    paths.save_state(&state)?;
    println!("Config directory ready: {}", paths.config_dir.display());

    if !config_only {
        println!("Requesting 1-time Ubuntu RemoteDesktop + ScreenCast portal consent...");
        match establish_portal_session(paths).await {
            Ok(handles) => {
                println!(
                    "Portal session established (restored_from_token={}).",
                    handles.restored_from_token
                );
            }
            Err(err) => {
                println!("Portal session could not be established on this host: {err}");
                println!(
                    "Run `superpower-mcp setup` inside an Ubuntu GNOME Wayland session to save the 1-time restore_token."
                );
            }
        }
    }

    let registered = register_antigravity_mcp()?;
    println!("Registered superpower-mcp in {}", registered.display());
    Ok(())
}

fn register_antigravity_mcp() -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME environment variable is not set")?;
    let config_path = PathBuf::from(home).join(".gemini/config/mcp_config.json");
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut root: Map<String, Value> = match fs::read_to_string(&config_path) {
        Ok(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)
            .with_context(|| format!("parsing {}", config_path.display()))?,
        _ => Map::new(),
    };

    let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("superpower-mcp"));
    let servers = root
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .context("mcpServers must be a JSON object")?;

    servers.insert(
        "superpower-mcp".to_string(),
        serde_json::json!({
            "command": exe_path.display().to_string(),
            "args": ["serve"]
        }),
    );

    let pretty = serde_json::to_string_pretty(&root)?;
    fs::write(&config_path, format!("{pretty}\n"))?;
    Ok(config_path)
}

fn env_or_missing(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| "unset".to_string())
}

fn command_exists(bin: &str) -> bool {
    Command::new("sh")
        .arg("-c")
        .arg(format!("command -v {bin} >/dev/null 2>&1"))
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}
