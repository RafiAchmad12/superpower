mod backend;
mod config;
mod mcp;

use std::process::Command;

use anyhow::Result;
use clap::{Parser, Subcommand};
use rmcp::{ServiceExt, transport::stdio};
use tracing_subscriber::EnvFilter;

use crate::{config::AppPaths, mcp::server::SuperpowerServer};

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
    Setup,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let paths = AppPaths::resolve()?;

    match cli.command.unwrap_or(Commands::Serve) {
        Commands::Serve => run_serve(paths).await,
        Commands::Doctor => run_doctor(&paths),
        Commands::Setup => run_setup(&paths),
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
            "not set (will be created in Milestone 1 setup)"
        }
    );

    for bin in [
        "xdg-desktop-portal-gnome",
        "pipewire",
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

fn run_setup(paths: &AppPaths) -> Result<()> {
    let state = paths.load_state()?;
    paths.save_state(&state)?;
    println!(
        "Initialized config directory at {}",
        paths.config_dir.display()
    );
    println!(
        "1-time Ubuntu RemoteDesktop portal consent and MCP auto-registration will be enabled in Milestone 1 & Milestone 5."
    );
    Ok(())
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
