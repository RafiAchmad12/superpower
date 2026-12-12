mod backend;
mod config;
mod mcp;
mod perception;
mod safety;
mod setup;
mod status;

use anyhow::Result;
use clap::{Parser, Subcommand};
use rmcp::{ServiceExt, transport::stdio};
use tracing_subscriber::EnvFilter;

use crate::{
    config::AppPaths,
    mcp::server::{ServerProfile, SuperpowerServer},
    setup::run_setup,
    status::run_status_bar,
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
    Serve {
        /// Tool profile: `full` (all 29 tools) or `compact` (11 core low-token tools for small LLMs).
        #[arg(long, value_enum, default_value_t = ServerProfile::Full)]
        profile: ServerProfile,
        /// Disable launching the floating "Agent is working with MCP" desktop status pill.
        #[arg(long)]
        no_status_bar: bool,
    },
    /// Launch the floating "Agent is working with MCP" GTK4 status pill.
    StatusBar,
    /// Check Ubuntu Wayland, portal, PipeWire, and AT-SPI2 readiness.
    Doctor,
    /// Run 1-time interactive setup (portal consent + MCP client registration).
    Setup {
        /// Skip portal authorization prompt and only register MCP client config.
        #[arg(long)]
        config_only: bool,
        /// Also register with Claude Code (~/.claude.json) and Codex (~/.codex/config.toml).
        #[arg(long)]
        all_clients: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let paths = AppPaths::resolve()?;

    match cli.command.unwrap_or(Commands::Serve {
        profile: ServerProfile::Full,
        no_status_bar: false,
    }) {
        Commands::Serve {
            profile,
            no_status_bar,
        } => run_serve(paths, profile, no_status_bar).await,
        Commands::StatusBar => run_status_bar(&paths),
        Commands::Doctor => run_doctor(&paths),
        Commands::Setup {
            config_only,
            all_clients,
        } => run_setup(&paths, config_only, all_clients).await,
    }
}

async fn run_serve(paths: AppPaths, profile: ServerProfile, no_status_bar: bool) -> Result<()> {
    // CRITICAL: stdout is reserved exclusively for MCP JSON-RPC frames.
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .without_time()
        .init();

    tracing::info!(
        config_dir = %paths.config_dir.display(),
        ?profile,
        "starting superpower-mcp stdio server"
    );

    let service = SuperpowerServer::with_options(paths, profile, !no_status_bar)
        .serve(stdio())
        .await?;
    service.waiting().await?;
    Ok(())
}

fn run_doctor(paths: &AppPaths) -> Result<()> {
    println!("superpower-mcp v{} diagnostics", env!("CARGO_PKG_VERSION"));
    println!("  config_dir: {}", paths.config_dir.display());
    println!("  policy_file: {}", paths.policy_file.display());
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

    let policy = paths.load_policy()?;
    println!(
        "  safety_policy: read_only={}, block_password_fields={}, pause_on_human_override={}",
        policy.read_only, policy.block_password_fields, policy.pause_on_human_override
    );
    println!(
        "  harness_defaults: ruler={}, human_like={}, max_width={:?}, status_bar={}",
        policy.default_ruler,
        policy.default_human_like,
        policy.default_max_width,
        policy.show_status_bar
    );

    for bin in [
        "xdg-desktop-portal-gnome",
        "xdg-desktop-portal-kde",
        "pipewire",
        "gst-launch-1.0",
        "gst-inspect-1.0",
        "tesseract",
        "wl-copy",
        "wl-paste",
        "ydotool",
        "gio",
        "python3",
    ] {
        let present = command_exists(bin);
        println!(
            "  binary {bin}: {}",
            if present { "found" } else { "missing" }
        );
    }

    if command_exists("gst-inspect-1.0") {
        for elem in ["pipewiresrc", "pnmenc"] {
            let ok = std::process::Command::new("gst-inspect-1.0")
                .arg(elem)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            println!(
                "  gstreamer {elem}: {}",
                if ok { "ready" } else { "missing" }
            );
        }
    }

    if env_or_missing("XDG_CURRENT_DESKTOP")
        .to_lowercase()
        .contains("gnome")
        && command_exists("gsettings")
        && let Ok(out) = std::process::Command::new("gsettings")
            .args([
                "get",
                "org.gnome.desktop.interface",
                "toolkit-accessibility",
            ])
            .output()
    {
        let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
        println!("  gnome toolkit-accessibility: {val}");
        if val == "false" {
            println!(
                "  tip: run `gsettings set org.gnome.desktop.interface toolkit-accessibility true` for richer AT-SPI2 trees"
            );
        }
    }

    if env_or_missing("XDG_CURRENT_DESKTOP")
        .to_lowercase()
        .contains("kde")
        && std::env::var("QT_ACCESSIBILITY").as_deref() != Ok("1")
    {
        println!(
            "  note: on KDE Plasma, set QT_ACCESSIBILITY=1 (or enable Screen Reader/Accessibility) for full Qt AT-SPI2 trees"
        );
    }

    Ok(())
}

fn env_or_missing(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| "unset".to_string())
}

fn command_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join(bin);
        candidate.is_file()
    })
}
