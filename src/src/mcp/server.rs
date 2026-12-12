use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use rmcp::{
    ErrorData, ServerHandler,
    handler::server::{
        tool::ToolRouter,
        wrapper::{Json, Parameters},
    },
    model::{CallToolResult, ContentBlock, ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
};
use serde::Serialize;

use crate::{
    backend::{
        apps::{find_application, launch_application, open_target, scan_applications},
        traits::{
            AppInfo, CapturedFrame, Clipboard, ImageFormat, InputDriver, MouseButton, Rect,
            ScreenCapture, WindowManager,
        },
        ubuntu::UbuntuBackend,
    },
    config::AppPaths,
    mcp::schema::{
        ClickParams, DragParams, HoldKeysParams, MouseButtonParams, MovePointerParams,
        OpenApplicationParams, OpenParams, PressKeysParams, ScreenshotParams, ScrollParams,
        SetClipboardParams, SetWindowFrameParams, TypeTextParams, WindowIdParams, ZoomParams,
    },
};

const SERVER_INSTRUCTIONS: &str = "\
Superpower Desktop MCP controls an Ubuntu/Wayland desktop reliably with 1-time portal persistence.
Take a screenshot first so x/y coordinates match the latest desktop dimensions.
Use zoom for dense/small UI controls (like Blender panels), press_keys for shortcuts, and verify \
window focus before type_text.";

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct HealthStatus {
    pub server: String,
    pub version: String,
    pub milestone: String,
    pub session_type: String,
    pub desktop: String,
    pub config_dir: String,
    pub has_restore_token: bool,
    pub portal_connected: bool,
    pub capabilities_ready: Vec<String>,
    pub capabilities_pending: Vec<String>,
}

#[derive(Clone)]
pub struct SuperpowerServer {
    paths: AppPaths,
    backend: UbuntuBackend,
    tool_router: ToolRouter<Self>,
}

impl SuperpowerServer {
    pub fn new(paths: AppPaths) -> Self {
        let backend = UbuntuBackend::new(paths.clone());
        Self {
            paths,
            backend,
            tool_router: Self::tool_router(),
        }
    }

    fn frame_to_result(frame: CapturedFrame) -> CallToolResult {
        let meta = serde_json::json!({
            "width": frame.width,
            "height": frame.height,
            "mime_type": frame.mime_type,
            "changed": frame.changed,
            "source": frame.source,
        });
        let encoded = BASE64.encode(&frame.bytes);
        CallToolResult::success(vec![
            ContentBlock::text(meta.to_string()),
            ContentBlock::image(encoded, frame.mime_type),
        ])
    }
}

#[tool_router]
impl SuperpowerServer {
    #[tool(
        name = "health_check",
        description = "Check superpower-mcp server readiness, desktop session info, and cached portal token status"
    )]
    async fn health_check(&self) -> Json<HealthStatus> {
        let has_restore_token = self
            .paths
            .load_state()
            .ok()
            .and_then(|s| s.restore_token)
            .is_some();

        let status = HealthStatus {
            server: env!("CARGO_PKG_NAME").to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            milestone: "Milestone 2 (apps, windows & bidirectional clipboard)".to_string(),
            session_type: std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into()),
            desktop: std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "unknown".into()),
            config_dir: self.paths.config_dir.display().to_string(),
            has_restore_token,
            portal_connected: self.backend.is_connected().await,
            capabilities_ready: vec![
                "stdio_mcp".into(),
                "persistent_state_store".into(),
                "ubuntu_portal_persistence".into(),
                "screen_capture".into(),
                "libei_input_driver".into(),
                "app_and_window_manager".into(),
                "clipboard_read_write".into(),
            ],
            capabilities_pending: vec![
                "atspi_semantic_tree".into(),
                "focus_guards_and_som".into(),
                "local_ocr_find_text".into(),
                "smart_waits_and_batch_actions".into(),
            ],
        };
        Json(status)
    }

    #[tool(
        name = "screenshot",
        description = "Capture the full desktop or a cropped region. Coordinates of pointer tools use pixels of the latest screenshot."
    )]
    async fn screenshot(
        &self,
        Parameters(params): Parameters<ScreenshotParams>,
    ) -> Result<CallToolResult, ErrorData> {
        if let Some(delay) = params.delay {
            tokio::time::sleep(Duration::from_secs_f64(delay.clamp(0.0, 30.0))).await;
        }
        let (capture, _) = self.backend.ensure_session().await?;
        let fmt = params.format.unwrap_or(ImageFormat::Jpeg);
        let frame = match params.region {
            Some(region) => capture.capture_region(region, fmt).await?,
            None => capture.capture_full(fmt).await?,
        };
        Ok(Self::frame_to_result(frame))
    }

    #[tool(
        name = "zoom",
        description = "Capture a cropped region of the desktop at full resolution to inspect small text or dense UIs."
    )]
    async fn zoom(
        &self,
        Parameters(params): Parameters<ZoomParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let (capture, _) = self.backend.ensure_session().await?;
        let fmt = params.format.unwrap_or(ImageFormat::Png);
        let frame = capture
            .capture_region(
                Rect {
                    x: params.x,
                    y: params.y,
                    width: params.width,
                    height: params.height,
                },
                fmt,
            )
            .await?;
        Ok(Self::frame_to_result(frame))
    }

    #[tool(
        name = "click",
        description = "Move the pointer to (x, y) in screenshot pixels and click."
    )]
    async fn click(
        &self,
        Parameters(params): Parameters<ClickParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let (_, input) = self.backend.ensure_session().await?;
        let button = params.button.unwrap_or(MouseButton::Left);
        let count = params.count.unwrap_or(1).clamp(1, 3);
        let mods = params.modifiers.unwrap_or_default();
        input
            .click(params.x, params.y, button, count, &mods)
            .await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Clicked ({}, {})",
            params.x, params.y
        ))]))
    }

    #[tool(
        name = "move_pointer",
        description = "Move the pointer to (x, y) in screenshot pixels without clicking."
    )]
    async fn move_pointer(
        &self,
        Parameters(params): Parameters<MovePointerParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let (_, input) = self.backend.ensure_session().await?;
        input.move_pointer(params.x, params.y).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Moved pointer to ({}, {})",
            params.x, params.y
        ))]))
    }

    #[tool(
        name = "drag",
        description = "Press a mouse button at (start_x, start_y), move smoothly to (end_x, end_y), and release."
    )]
    async fn drag(
        &self,
        Parameters(params): Parameters<DragParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let (_, input) = self.backend.ensure_session().await?;
        let button = params.button.unwrap_or(MouseButton::Left);
        input
            .drag(
                params.start_x,
                params.start_y,
                params.end_x,
                params.end_y,
                button,
            )
            .await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Dragged ({}, {}) -> ({}, {})",
            params.start_x, params.start_y, params.end_x, params.end_y
        ))]))
    }

    #[tool(
        name = "mouse_down",
        description = "Press and hold a mouse button, optionally moving to (x, y) first."
    )]
    async fn mouse_down(
        &self,
        Parameters(params): Parameters<MouseButtonParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let (_, input) = self.backend.ensure_session().await?;
        let button = params.button.unwrap_or(MouseButton::Left);
        let pos = params.x.zip(params.y);
        input.mouse_down(button, pos).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            "Mouse button pressed",
        )]))
    }

    #[tool(
        name = "mouse_up",
        description = "Release a held mouse button, optionally moving to (x, y) first."
    )]
    async fn mouse_up(
        &self,
        Parameters(params): Parameters<MouseButtonParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let (_, input) = self.backend.ensure_session().await?;
        let button = params.button.unwrap_or(MouseButton::Left);
        let pos = params.x.zip(params.y);
        input.mouse_up(button, pos).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            "Mouse button released",
        )]))
    }

    #[tool(
        name = "scroll",
        description = "Scroll by discrete wheel clicks, optionally moving to (x, y) first."
    )]
    async fn scroll(
        &self,
        Parameters(params): Parameters<ScrollParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let (_, input) = self.backend.ensure_session().await?;
        let pos = params.x.zip(params.y);
        input
            .scroll(
                params.horizontal.unwrap_or(0),
                params.vertical.unwrap_or(0),
                pos,
            )
            .await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            "Scrolled",
        )]))
    }

    #[tool(
        name = "cursor_position",
        description = "Return the last known pointer (x, y) coordinates."
    )]
    async fn cursor_position(&self) -> Result<CallToolResult, ErrorData> {
        let (_, input) = self.backend.ensure_session().await?;
        let (x, y) = input.cursor_position().await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            serde_json::json!({ "x": x, "y": y }).to_string(),
        )]))
    }

    #[tool(
        name = "type_text",
        description = "Type text into the currently focused window (line breaks become Enter, tabs become Tab)."
    )]
    async fn type_text(
        &self,
        Parameters(params): Parameters<TypeTextParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let (_, input) = self.backend.ensure_session().await?;
        input.type_text(&params.text).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            "Typed text",
        )]))
    }

    #[tool(
        name = "press_keys",
        description = "Press a key or shortcut chord (e.g. 'Return', 'ctrl+s', 'ctrl+shift+t', 'super')."
    )]
    async fn press_keys(
        &self,
        Parameters(params): Parameters<PressKeysParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let (_, input) = self.backend.ensure_session().await?;
        let repeat = params.repeat.unwrap_or(1).clamp(1, 50);
        input.press_keys(&params.keys, repeat).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Pressed {}",
            params.keys
        ))]))
    }

    #[tool(
        name = "hold_keys",
        description = "Hold a key or shortcut chord down for up to 10 seconds, then release."
    )]
    async fn hold_keys(
        &self,
        Parameters(params): Parameters<HoldKeysParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let (_, input) = self.backend.ensure_session().await?;
        input.hold_keys(&params.keys, params.seconds).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Held {} for {:.2}s",
            params.keys,
            params.seconds.clamp(0.0, 10.0)
        ))]))
    }

    #[tool(
        name = "list_applications",
        description = "List installed desktop applications by name and desktop ID."
    )]
    async fn list_applications(&self) -> Result<CallToolResult, ErrorData> {
        let apps: Vec<AppInfo> = tokio::task::spawn_blocking(scan_applications)
            .await
            .map_err(|e| ErrorData::internal_error(format!("app scan panicked: {e}"), None))?
            .iter()
            .map(AppInfo::from)
            .collect();
        let json = serde_json::to_string(&apps)
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(json)]))
    }

    #[tool(
        name = "open_application",
        description = "Launch an installed application by name or desktop ID and optionally wait for its window."
    )]
    async fn open_application(
        &self,
        Parameters(params): Parameters<OpenApplicationParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let apps = tokio::task::spawn_blocking(scan_applications)
            .await
            .map_err(|e| ErrorData::internal_error(format!("app scan panicked: {e}"), None))?;
        let app = find_application(&apps, &params.name).ok_or_else(|| {
            ErrorData::invalid_params(format!("application '{}' not found", params.name), None)
        })?;

        let before_ids: std::collections::HashSet<u64> = self
            .backend
            .windows()
            .list_windows()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|w| w.id)
            .collect();

        launch_application(app).await?;

        let mut new_window = None;
        if params.wait.unwrap_or(true) {
            for _ in 0..15 {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if let Ok(windows) = self.backend.windows().list_windows().await
                    && let Some(found) = windows
                        .into_iter()
                        .find(|w| !before_ids.contains(&w.id) && !w.title.is_empty())
                {
                    new_window = Some(found);
                    break;
                }
            }
        }

        let payload = serde_json::json!({
            "launched": { "id": app.id, "name": app.name },
            "window": new_window,
        });
        Ok(CallToolResult::success(vec![ContentBlock::text(
            payload.to_string(),
        )]))
    }

    #[tool(
        name = "open",
        description = "Open a file path, ~/... path, folder, or URL in its default application."
    )]
    async fn open(
        &self,
        Parameters(params): Parameters<OpenParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let opened = open_target(&params.target).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Opened {opened}"
        ))]))
    }

    #[tool(
        name = "list_windows",
        description = "List open desktop windows with numeric IDs, titles, app IDs, bounds, and focus state."
    )]
    async fn list_windows(&self) -> Result<CallToolResult, ErrorData> {
        let windows = self.backend.windows().list_windows().await?;
        let json = serde_json::to_string(&windows)
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(json)]))
    }

    #[tool(
        name = "activate_window",
        description = "Bring a window forward and focus it using its ID from list_windows."
    )]
    async fn activate_window(
        &self,
        Parameters(params): Parameters<WindowIdParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.backend
            .windows()
            .activate_window(params.window)
            .await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Activated window {}",
            params.window
        ))]))
    }

    #[tool(
        name = "set_window_frame",
        description = "Move and resize a window in desktop pixels, returning the resulting frame."
    )]
    async fn set_window_frame(
        &self,
        Parameters(params): Parameters<SetWindowFrameParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let rect = self
            .backend
            .windows()
            .set_window_frame(
                params.window,
                Rect {
                    x: params.x,
                    y: params.y,
                    width: params.width,
                    height: params.height,
                },
            )
            .await?;
        let json = serde_json::to_string(&rect)
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(json)]))
    }

    #[tool(
        name = "close_window",
        description = "Close a window by ID from list_windows."
    )]
    async fn close_window(
        &self,
        Parameters(params): Parameters<WindowIdParams>,
    ) -> Result<CallToolResult, ErrorData> {
        // Ensure input driver is available if AT-SPI fallback needs alt+F4.
        let _ = self.backend.ensure_session().await;
        self.backend.windows().close_window(params.window).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(format!(
            "Closed window {}",
            params.window
        ))]))
    }

    #[tool(
        name = "get_clipboard",
        description = "Read current text from the desktop clipboard."
    )]
    async fn get_clipboard(&self) -> Result<CallToolResult, ErrorData> {
        let _ = self.backend.ensure_session().await;
        let text = self.backend.clipboard().get_text().await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
    }

    #[tool(
        name = "set_clipboard",
        description = "Write text to the desktop clipboard (faster and cleaner than type_text for long/multi-line text)."
    )]
    async fn set_clipboard(
        &self,
        Parameters(params): Parameters<SetClipboardParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let _ = self.backend.ensure_session().await;
        self.backend.clipboard().set_text(&params.text).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            "Clipboard updated",
        )]))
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

    #[tokio::test]
    async fn health_check_reports_milestone_1_metadata() {
        let server = SuperpowerServer::new(AppPaths::from_base_dir(&PathBuf::from("/tmp")));
        let Json(status) = server.health_check().await;
        assert_eq!(status.server, "superpower-mcp");
        assert!(
            status
                .capabilities_ready
                .contains(&"libei_input_driver".to_string())
        );
        assert!(!status.portal_connected);
    }

    #[test]
    fn server_registers_all_milestone_2_tools() {
        let server = SuperpowerServer::new(AppPaths::from_base_dir(&PathBuf::from("/tmp")));
        let info = ServerHandler::get_info(&server);
        assert!(info.capabilities.tools.is_some());
        assert_eq!(info.instructions.as_deref(), Some(SERVER_INSTRUCTIONS));

        for tool_name in [
            "health_check",
            "screenshot",
            "zoom",
            "click",
            "move_pointer",
            "drag",
            "mouse_down",
            "mouse_up",
            "scroll",
            "cursor_position",
            "type_text",
            "press_keys",
            "hold_keys",
            "list_applications",
            "open_application",
            "open",
            "list_windows",
            "activate_window",
            "set_window_frame",
            "close_window",
            "get_clipboard",
            "set_clipboard",
        ] {
            assert!(
                server.tool_router.has_route(tool_name),
                "missing tool route {tool_name}"
            );
        }
    }
}
