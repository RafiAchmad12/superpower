use rmcp::{
    ServerHandler,
    handler::server::{tool::ToolRouter, wrapper::Json},
    model::{ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
};
use serde::Serialize;

use crate::config::AppPaths;

const SERVER_INSTRUCTIONS: &str = "\
Superpower Desktop MCP controls a Linux Wayland desktop reliably and with minimal tokens.
Prefer semantic UI tree tools before vision screenshots when available, verify window focus \
before sending keystrokes, and batch multi-step interactions when no visual check is needed.";

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct HealthStatus {
    pub server: String,
    pub version: String,
    pub milestone: String,
    pub session_type: String,
    pub desktop: String,
    pub config_dir: String,
    pub has_restore_token: bool,
    pub capabilities_ready: Vec<String>,
    pub capabilities_pending: Vec<String>,
}

#[derive(Clone)]
pub struct SuperpowerServer {
    paths: AppPaths,
    tool_router: ToolRouter<Self>,
}

impl SuperpowerServer {
    pub fn new(paths: AppPaths) -> Self {
        Self {
            paths,
            tool_router: Self::tool_router(),
        }
    }
}

#[tool_router]
impl SuperpowerServer {
    /// Checks server health, environment readiness, and whether a 1-time portal token is cached.
    #[tool(
        name = "health_check",
        description = "Check superpower-mcp server readiness, desktop session info, and cached portal token status"
    )]
    fn health_check(&self) -> Json<HealthStatus> {
        let has_restore_token = self
            .paths
            .load_state()
            .ok()
            .and_then(|s| s.restore_token)
            .is_some();

        let status = HealthStatus {
            server: env!("CARGO_PKG_NAME").to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            milestone: "Milestone 0 (foundation & diagnostics)".to_string(),
            session_type: std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into()),
            desktop: std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "unknown".into()),
            config_dir: self.paths.config_dir.display().to_string(),
            has_restore_token,
            capabilities_ready: vec![
                "stdio_mcp".into(),
                "persistent_state_store".into(),
                "health_check".into(),
            ],
            capabilities_pending: vec![
                "ubuntu_portal_screen_capture".into(),
                "libei_input_driver".into(),
                "atspi_semantic_tree".into(),
                "local_ocr_find_text".into(),
            ],
        };
        Json(status)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for SuperpowerServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions(SERVER_INSTRUCTIONS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn health_check_reports_server_metadata() {
        let server = SuperpowerServer::new(AppPaths::from_base_dir(&PathBuf::from("/tmp")));
        let Json(status) = server.health_check();
        assert_eq!(status.server, "superpower-mcp");
        assert!(status.capabilities_ready.contains(&"stdio_mcp".to_string()));
        assert!(!status.has_restore_token);
    }

    #[test]
    fn server_handler_registers_tools_and_instructions() {
        let server = SuperpowerServer::new(AppPaths::from_base_dir(&PathBuf::from("/tmp")));
        let info = ServerHandler::get_info(&server);
        assert!(info.capabilities.tools.is_some());
        assert_eq!(info.instructions.as_deref(), Some(SERVER_INSTRUCTIONS));
        assert!(server.tool_router.has_route("health_check"));
    }
}
