use std::sync::Arc;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use clap::ValueEnum;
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
        apps::{
            find_application, launch_application, open_target, scan_applications,
            suggest_applications,
        },
        traits::{
            AppInfo, CapturedFrame, Clipboard, ImageFormat, InputDriver, MouseButton, Rect,
            ScreenCapture, WindowInfo, WindowManager,
        },
        ubuntu::UbuntuBackend,
    },
    config::AppPaths,
    mcp::{
        batch::run_actions,
        schema::{
            ActionsParams, ClickElementParams, ClickParams, DragParams, FindElementsParams,
            FindTextParams, GetUiTreeParams, HoldKeysParams, ListApplicationsParams,
            MouseButtonParams, MovePointerParams, OpenApplicationParams, OpenParams,
            PressKeysParams, ScreenshotParams, ScrollParams, SetClipboardParams,
            SetWindowFrameParams, TypeIntoParams, TypeTextParams, WaitCondition, WaitForParams,
            WindowIdParams, ZoomParams,
        },
    },
    perception::{
        atspi_tree::format_ui_tree,
        image_codec::{downscale_to_max_width, upscale_nearest},
        ocr::{OcrMatch, find_text_in_image},
        som_overlay::{render_ruler_overlay, render_som_overlay},
    },
    status::StatusTracker,
};

const SERVER_INSTRUCTIONS: &str = "\
Superpower Desktop MCP controls any Linux/Ubuntu Wayland app reliably and efficiently.
1. Standard apps: prefer get_ui_tree / find_elements + click_element / type_into (low tokens, zero pixel guessing).
2. Custom-canvas or non-accessible apps (Blender, CAD, editors, games): use press_keys shortcuts, find_text (local OCR) to locate labels, and zoom / screenshot for visual inspection.
3. Multi-step workflows: batch steps with actions and wait_for (ui_idle / text_visible / window_open) instead of fixed sleeps.
4. Pass target_window on type_text / press_keys when focus may have shifted.";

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
    pub paused_by_user: bool,
    pub read_only_policy: bool,
    pub capabilities_ready: Vec<String>,
    pub capabilities_pending: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, ValueEnum, PartialEq, Eq)]
pub enum ServerProfile {
    /// Full 29-tool surface.
    #[default]
    Full,
    /// Low-token 11-tool core profile optimized for small/distilled local LLMs.
    Compact,
}

const COMPACT_TOOLS: &[&str] = &[
    "health_check",
    "screenshot",
    "zoom",
    "click",
    "type_text",
    "press_keys",
    "scroll",
    "open_application",
    "find_text",
    "get_ui_tree",
    "actions",
];

struct ToolActivityGuard {
    status: Arc<StatusTracker>,
    label: String,
}

impl ToolActivityGuard {
    fn start(status: &Arc<StatusTracker>, label: impl Into<String>) -> Self {
        let label = label.into();
        status.begin_tool(&label);
        Self {
            status: Arc::clone(status),
            label,
        }
    }
}

impl Drop for ToolActivityGuard {
    fn drop(&mut self) {
        self.status.end_tool(&self.label);
    }
}

#[derive(Clone)]
pub struct SuperpowerServer {
    paths: AppPaths,
    backend: UbuntuBackend,
    status: Arc<StatusTracker>,
    tool_router: ToolRouter<Self>,
}

impl SuperpowerServer {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn new(paths: AppPaths) -> Self {
        Self::with_options(paths, ServerProfile::Full, false)
    }

    pub fn with_options(paths: AppPaths, profile: ServerProfile, spawn_status_bar: bool) -> Self {
        let backend = UbuntuBackend::new(paths.clone());
        let status = Arc::new(StatusTracker::new(paths.clone()));
        if spawn_status_bar {
            status.maybe_spawn_bar(backend.policy().show_status_bar);
        }
        let mut tool_router = Self::tool_router();
        if profile == ServerProfile::Compact {
            let names: Vec<String> = tool_router
                .list_all()
                .into_iter()
                .map(|t| t.name.to_string())
                .filter(|n| !COMPACT_TOOLS.contains(&n.as_str()))
                .collect();
            for name in names {
                tool_router.remove_route(&name);
            }
        }
        Self {
            paths,
            backend,
            status,
            tool_router,
        }
    }

    fn frame_to_result(frame: CapturedFrame, extra_text: Option<String>) -> CallToolResult {
        let meta = serde_json::json!({
            "width": frame.width,
            "height": frame.height,
            "mime_type": frame.mime_type,
            "changed": frame.changed,
            "source": frame.source,
        });
        let text = match extra_text {
            Some(extra) => format!("{meta}\n{extra}"),
            None => meta.to_string(),
        };
        let encoded = BASE64.encode(&frame.bytes);
        CallToolResult::success(vec![
            ContentBlock::text(text),
            ContentBlock::image(encoded, frame.mime_type),
        ])
    }

    pub(crate) async fn exec_screenshot(
        &self,
        params: ScreenshotParams,
    ) -> Result<(Option<CapturedFrame>, String), ErrorData> {
        let _activity = ToolActivityGuard::start(&self.status, "screenshot");
        if let Some(delay) = params.delay {
            tokio::time::sleep(Duration::from_secs_f64(delay.clamp(0.0, 30.0))).await;
        }
        let (capture, _) = self.backend.ensure_session().await?;
        let policy = self.backend.policy();
        let fmt = params.format.unwrap_or(ImageFormat::Jpeg);
        let draw_som = params.annotate.unwrap_or(false);
        let draw_ruler = params.ruler.unwrap_or(policy.default_ruler);
        let max_width = if params.region.is_some() {
            params.max_width.unwrap_or(0)
        } else {
            params
                .max_width
                .unwrap_or(policy.default_max_width.unwrap_or(0))
        };

        if params.skip_if_unchanged.unwrap_or(false) {
            let prev = capture.last_returned_hash();
            if prev != 0 && capture.capture_frame_hash().await? == prev {
                return Ok((None, "Screen unchanged (same frame hash)".to_string()));
            }
        }

        if draw_som || draw_ruler || max_width > 0 {
            let elements = if draw_som {
                self.backend
                    .inspector()
                    .inspect_tree(None, None, true)
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let mut elements_for_overlay = elements.clone();
            for el in &mut elements_for_overlay {
                let mut scaled = self.backend.logical_rect_to_screenshot(el.bounds).await;
                if let Some(r) = params.region {
                    scaled.x -= r.x;
                    scaled.y -= r.y;
                }
                el.bounds = scaled;
            }
            let origin_x = params.region.map_or(0, |r| r.x.max(0));
            let origin_y = params.region.map_or(0, |r| r.y.max(0));
            let cursor_px = if draw_ruler {
                self.current_cursor_screenshot_px().await
            } else {
                None
            };
            let frame = capture
                .capture_with_overlay(params.region, fmt, move |img| {
                    let mut out = if draw_som {
                        render_som_overlay(img, &elements_for_overlay)
                    } else {
                        img.clone()
                    };
                    let mut coord_scale = 1.0;
                    if max_width > 0 {
                        let (resized, ratio) = downscale_to_max_width(&out, max_width);
                        out = resized;
                        coord_scale = ratio;
                    }
                    if draw_ruler {
                        out =
                            render_ruler_overlay(&out, origin_x, origin_y, coord_scale, cursor_px);
                    }
                    out
                })
                .await?;
            let summary = if draw_som {
                format_ui_tree(&elements)
            } else {
                format!(
                    "{}x{} ({}, ruler={draw_ruler})",
                    frame.width, frame.height, frame.source
                )
            };
            return Ok((Some(frame), summary));
        }

        let frame = match params.region {
            Some(region) => capture.capture_region(region, fmt).await?,
            None => capture.capture_full(fmt).await?,
        };
        let summary = format!("{}x{} ({})", frame.width, frame.height, frame.source);
        Ok((Some(frame), summary))
    }

    pub(crate) async fn exec_zoom(&self, params: ZoomParams) -> Result<CapturedFrame, ErrorData> {
        let _activity = ToolActivityGuard::start(
            &self.status,
            format!(
                "zoom({}, {}, {}x{})",
                params.x, params.y, params.width, params.height
            ),
        );
        let (capture, _) = self.backend.ensure_session().await?;
        let fmt = params.format.unwrap_or(ImageFormat::Png);
        let scale = params.scale.unwrap_or(1).clamp(1, 4);
        let draw_ruler = params.ruler.unwrap_or(self.backend.policy().default_ruler);
        let region = Rect {
            x: params.x,
            y: params.y,
            width: params.width,
            height: params.height,
        };
        if scale > 1 || draw_ruler {
            let origin_x = region.x.max(0);
            let origin_y = region.y.max(0);
            let cursor_px = if draw_ruler {
                self.current_cursor_screenshot_px().await
            } else {
                None
            };
            return Ok(capture
                .capture_with_overlay(Some(region), fmt, move |img| {
                    let scaled = upscale_nearest(img, scale);
                    if draw_ruler {
                        render_ruler_overlay(
                            &scaled,
                            origin_x,
                            origin_y,
                            f64::from(scale),
                            cursor_px,
                        )
                    } else {
                        scaled
                    }
                })
                .await?);
        }
        let frame = capture.capture_region(region, fmt).await?;
        Ok(frame)
    }

    async fn current_cursor_screenshot_px(&self) -> Option<(f64, f64)> {
        let (_, input) = self.backend.ensure_session().await.ok()?;
        let (lx, ly) = input.cursor_position().await.ok()?;
        Some(self.backend.logical_to_screenshot(lx, ly).await)
    }

    async fn snapshot_hash_if(&self, enabled: Option<bool>) -> Option<u64> {
        if !enabled.unwrap_or(false) {
            return None;
        }
        let (capture, _) = self.backend.ensure_session().await.ok()?;
        capture.capture_frame_hash().await.ok()
    }

    async fn verify_changed_if(
        &self,
        before_hash: Option<u64>,
        action_label: &str,
    ) -> Result<Option<bool>, ErrorData> {
        let Some(prev) = before_hash else {
            return Ok(None);
        };
        tokio::time::sleep(Duration::from_millis(180)).await;
        let (capture, _) = self.backend.ensure_session().await?;
        let after = capture.capture_frame_hash().await?;
        if after == prev {
            return Err(ErrorData::internal_error(
                format!(
                    "{action_label}: screen pixels did not change (target missed or window unfocused)"
                ),
                None,
            ));
        }
        Ok(Some(true))
    }

    pub(crate) async fn exec_click(&self, params: ClickParams) -> Result<String, ErrorData> {
        let _activity = ToolActivityGuard::start(
            &self.status,
            format!("click({}, {})", params.x.round(), params.y.round()),
        );
        self.backend.guard_mutation().await?;
        let before = self.snapshot_hash_if(params.verify_changed).await;
        let (_, input) = self.backend.ensure_session().await?;
        let (lx, ly) = self.backend.screenshot_to_logical(params.x, params.y).await;
        let button = params.button.unwrap_or(MouseButton::Left);
        let count = params.count.unwrap_or(1).clamp(1, 3);
        let mods = params.modifiers.unwrap_or_default();
        let human_like = params
            .human_like
            .unwrap_or(self.backend.policy().default_human_like);
        input
            .click_with_mode(lx, ly, button, count, &mods, human_like)
            .await?;
        let verified = self
            .verify_changed_if(before, &format!("click({}, {})", params.x, params.y))
            .await?;
        if verified == Some(true) {
            Ok(format!(
                "Clicked ({}, {}) [verified changed]",
                params.x, params.y
            ))
        } else {
            Ok(format!("Clicked ({}, {})", params.x, params.y))
        }
    }

    pub(crate) async fn exec_move_pointer(
        &self,
        params: MovePointerParams,
    ) -> Result<String, ErrorData> {
        let _activity = ToolActivityGuard::start(
            &self.status,
            format!("move_pointer({}, {})", params.x.round(), params.y.round()),
        );
        self.backend.guard_mutation().await?;
        let (_, input) = self.backend.ensure_session().await?;
        let (lx, ly) = self.backend.screenshot_to_logical(params.x, params.y).await;
        let human_like = params
            .human_like
            .unwrap_or(self.backend.policy().default_human_like);
        if human_like {
            input.move_pointer_human(lx, ly).await?;
        } else {
            input.move_pointer(lx, ly).await?;
        }
        Ok(format!("Moved pointer to ({}, {})", params.x, params.y))
    }

    pub(crate) async fn exec_drag(&self, params: DragParams) -> Result<String, ErrorData> {
        self.backend.guard_mutation().await?;
        let (_, input) = self.backend.ensure_session().await?;
        let (sx, sy) = self
            .backend
            .screenshot_to_logical(params.start_x, params.start_y)
            .await;
        let (ex, ey) = self
            .backend
            .screenshot_to_logical(params.end_x, params.end_y)
            .await;
        let button = params.button.unwrap_or(MouseButton::Left);
        input.drag(sx, sy, ex, ey, button).await?;
        Ok(format!(
            "Dragged ({}, {}) -> ({}, {})",
            params.start_x, params.start_y, params.end_x, params.end_y
        ))
    }

    pub(crate) async fn exec_mouse_down(
        &self,
        params: MouseButtonParams,
    ) -> Result<String, ErrorData> {
        self.backend.guard_mutation().await?;
        let (_, input) = self.backend.ensure_session().await?;
        let button = params.button.unwrap_or(MouseButton::Left);
        let pos = match params.x.zip(params.y) {
            Some((x, y)) => Some(self.backend.screenshot_to_logical(x, y).await),
            None => None,
        };
        input.mouse_down(button, pos).await?;
        Ok("Mouse button pressed".to_string())
    }

    pub(crate) async fn exec_mouse_up(
        &self,
        params: MouseButtonParams,
    ) -> Result<String, ErrorData> {
        self.backend.guard_mutation().await?;
        let (_, input) = self.backend.ensure_session().await?;
        let button = params.button.unwrap_or(MouseButton::Left);
        let pos = match params.x.zip(params.y) {
            Some((x, y)) => Some(self.backend.screenshot_to_logical(x, y).await),
            None => None,
        };
        input.mouse_up(button, pos).await?;
        Ok("Mouse button released".to_string())
    }

    pub(crate) async fn exec_scroll(&self, params: ScrollParams) -> Result<String, ErrorData> {
        self.backend.guard_mutation().await?;
        let (_, input) = self.backend.ensure_session().await?;
        let pos = match params.x.zip(params.y) {
            Some((x, y)) => Some(self.backend.screenshot_to_logical(x, y).await),
            None => None,
        };
        input
            .scroll(
                params.horizontal.unwrap_or(0),
                params.vertical.unwrap_or(0),
                pos,
            )
            .await?;
        Ok("Scrolled".to_string())
    }

    pub(crate) async fn exec_type_text(&self, params: TypeTextParams) -> Result<String, ErrorData> {
        let _activity = ToolActivityGuard::start(&self.status, "type_text");
        self.backend.guard_mutation().await?;
        if let Some(win_id) = params.target_window {
            self.backend.windows().ensure_focused(win_id).await?;
        }
        self.backend.guard_focused_window().await?;
        let before = self.snapshot_hash_if(params.verify_changed).await;
        let (_, input) = self.backend.ensure_session().await?;
        let human_like = params
            .human_like
            .unwrap_or(self.backend.policy().default_human_like);
        input.type_text_with_mode(&params.text, human_like).await?;
        if self.verify_changed_if(before, "type_text").await? == Some(true) {
            Ok("Typed text [verified changed]".to_string())
        } else {
            Ok("Typed text".to_string())
        }
    }

    pub(crate) async fn exec_press_keys(
        &self,
        params: PressKeysParams,
    ) -> Result<String, ErrorData> {
        let _activity =
            ToolActivityGuard::start(&self.status, format!("press_keys({})", params.keys));
        self.backend.guard_mutation().await?;
        if let Some(win_id) = params.target_window {
            self.backend.windows().ensure_focused(win_id).await?;
        }
        self.backend.guard_focused_window().await?;
        let before = self.snapshot_hash_if(params.verify_changed).await;
        let (_, input) = self.backend.ensure_session().await?;
        let repeat = params.repeat.unwrap_or(1).clamp(1, 50);
        input.press_keys(&params.keys, repeat).await?;
        if self
            .verify_changed_if(before, &format!("press_keys({})", params.keys))
            .await?
            == Some(true)
        {
            Ok(format!("Pressed {} [verified changed]", params.keys))
        } else {
            Ok(format!("Pressed {}", params.keys))
        }
    }

    pub(crate) async fn exec_hold_keys(&self, params: HoldKeysParams) -> Result<String, ErrorData> {
        self.backend.guard_mutation().await?;
        self.backend.guard_focused_window().await?;
        let (_, input) = self.backend.ensure_session().await?;
        input.hold_keys(&params.keys, params.seconds).await?;
        Ok(format!(
            "Held {} for {:.2}s",
            params.keys,
            params.seconds.clamp(0.0, 10.0)
        ))
    }

    pub(crate) async fn exec_set_clipboard(
        &self,
        params: SetClipboardParams,
    ) -> Result<String, ErrorData> {
        self.backend.guard_mutation().await?;
        let _ = self.backend.ensure_session().await;
        self.backend.clipboard().set_text(&params.text).await?;
        Ok("Clipboard updated".to_string())
    }

    pub(crate) async fn exec_activate_window(
        &self,
        params: WindowIdParams,
    ) -> Result<String, ErrorData> {
        self.backend.guard_mutation().await?;
        self.backend
            .windows()
            .activate_window(params.window)
            .await?;
        Ok(format!("Activated window {}", params.window))
    }

    pub(crate) async fn exec_click_element(
        &self,
        params: ClickElementParams,
    ) -> Result<String, ErrorData> {
        self.backend.guard_mutation().await?;
        let el = self
            .backend
            .inspector()
            .get_cached(&params.element_id)
            .await
            .ok_or_else(|| {
                ErrorData::invalid_params(
                    format!(
                        "element '{}' not in cache; run get_ui_tree or find_elements first",
                        params.element_id
                    ),
                    None,
                )
            })?;

        let _ = self.backend.windows().ensure_focused(el.window_id).await;
        self.backend.guard_focused_window().await?;
        let button = params.button.unwrap_or(MouseButton::Left);
        let count = params.count.unwrap_or(1).clamp(1, 3);

        if button == MouseButton::Left
            && count == 1
            && self
                .backend
                .inspector()
                .try_do_default_action(&el)
                .await
                .unwrap_or(false)
        {
            return Ok(format!("Activated {} [{}] {:?}", el.id, el.role, el.name));
        }

        let (cx, cy) = el.center();
        let (_, input) = self.backend.ensure_session().await?;
        input.click(cx, cy, button, count, &[]).await?;
        Ok(format!(
            "Clicked {} [{}] {:?} at ({:.0}, {:.0})",
            el.id, el.role, el.name, cx, cy
        ))
    }

    pub(crate) async fn exec_type_into(&self, params: TypeIntoParams) -> Result<String, ErrorData> {
        self.backend.guard_mutation().await?;
        let el = self
            .backend
            .inspector()
            .get_cached(&params.element_id)
            .await
            .ok_or_else(|| {
                ErrorData::invalid_params(
                    format!(
                        "element '{}' not in cache; run get_ui_tree or find_elements first",
                        params.element_id
                    ),
                    None,
                )
            })?;

        self.backend.guard_element_typing(&el)?;
        let _ = self.backend.windows().ensure_focused(el.window_id).await;
        self.backend.guard_focused_window().await?;
        let (_, input) = self.backend.ensure_session().await?;
        let (cx, cy) = el.center();
        input.click(cx, cy, MouseButton::Left, 1, &[]).await?;
        tokio::time::sleep(Duration::from_millis(60)).await;

        if params.clear.unwrap_or(false) {
            input.press_keys("ctrl+a", 1).await?;
            input.press_keys("BackSpace", 1).await?;
        }
        input.type_text(&params.text).await?;
        if params.submit.unwrap_or(false) {
            input.press_keys("Return", 1).await?;
        }
        Ok(format!("Typed into {} [{}] {:?}", el.id, el.role, el.name))
    }

    pub(crate) async fn exec_find_text(
        &self,
        params: FindTextParams,
    ) -> Result<Vec<OcrMatch>, ErrorData> {
        let (capture, _) = self.backend.ensure_session().await?;
        let region = match (params.region, params.window) {
            (Some(r), _) => Some(r),
            (None, Some(win_id)) => {
                let windows = self.backend.windows().list_windows().await?;
                match windows
                    .into_iter()
                    .find(|w| w.id == win_id && w.frame.width > 0 && w.frame.height > 0)
                {
                    Some(w) => Some(self.backend.logical_rect_to_screenshot(w.frame).await),
                    None => None,
                }
            }
            (None, None) => None,
        };
        let (img, ox, oy, _) = capture.capture_raw(region).await?;
        let matches = find_text_in_image(&img, &params.query, ox, oy).await?;
        Ok(matches)
    }

    pub(crate) async fn exec_find_semantic_text(
        &self,
        query: &str,
        window: Option<u64>,
    ) -> Result<Vec<crate::perception::atspi_tree::UiElement>, ErrorData> {
        Ok(self
            .backend
            .inspector()
            .find_elements(query, None, window)
            .await?)
    }

    pub(crate) async fn exec_wait_for(&self, params: WaitForParams) -> Result<String, ErrorData> {
        let timeout_ms = params.timeout_ms.unwrap_or(5_000).clamp(100, 30_000);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);

        match params.condition {
            WaitCondition::UiIdle => {
                let (capture, _) = self.backend.ensure_session().await?;
                let stable_ms = params.stable_ms.unwrap_or(400);
                let idle = capture.wait_for_ui_idle(timeout_ms, stable_ms).await?;
                if idle {
                    return Ok(format!("UI stabilized ({stable_ms}ms)"));
                }
                Err(ErrorData::internal_error(
                    format!("timed out after {timeout_ms}ms waiting for ui_idle"),
                    None,
                ))
            }
            WaitCondition::WindowOpen => {
                let query = required_value(&params.value, "window_open")?.to_lowercase();
                loop {
                    if let Ok(windows) = self.backend.windows().list_windows().await
                        && let Some(win) = find_matching_window(&windows, &query)
                    {
                        return Ok(serde_json::to_string(&win).unwrap_or(win.title));
                    }
                    if tokio::time::Instant::now() >= deadline {
                        return Err(ErrorData::internal_error(
                            format!("timed out waiting for window '{query}'"),
                            None,
                        ));
                    }
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }
            }
            WaitCondition::WindowFocused => {
                let query = required_value(&params.value, "window_focused")?.to_lowercase();
                loop {
                    if let Ok(windows) = self.backend.windows().list_windows().await
                        && let Some(win) = find_matching_window(&windows, &query)
                        && win.is_focused
                    {
                        return Ok(format!("Window {} ({:?}) focused", win.id, win.title));
                    }
                    if tokio::time::Instant::now() >= deadline {
                        return Err(ErrorData::internal_error(
                            format!("timed out waiting for focus on '{query}'"),
                            None,
                        ));
                    }
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
            }
            WaitCondition::ElementVisible => {
                let query = required_value(&params.value, "element_visible")?.to_string();
                loop {
                    if let Ok(matches) = self
                        .backend
                        .inspector()
                        .find_elements(&query, None, params.window)
                        .await
                        && !matches.is_empty()
                    {
                        return Ok(format_ui_tree(&matches));
                    }
                    if tokio::time::Instant::now() >= deadline {
                        return Err(ErrorData::internal_error(
                            format!("timed out waiting for element '{query}'"),
                            None,
                        ));
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
            WaitCondition::TextVisible => {
                let query = required_value(&params.value, "text_visible")?.to_string();
                loop {
                    if let Ok(matches) = self
                        .exec_find_text(FindTextParams {
                            query: query.clone(),
                            window: params.window,
                            region: None,
                            compact: None,
                        })
                        .await
                        && !matches.is_empty()
                    {
                        let json = serde_json::to_string(&matches).unwrap_or_default();
                        return Ok(json);
                    }
                    if tokio::time::Instant::now() >= deadline {
                        return Err(ErrorData::internal_error(
                            format!("timed out waiting for text '{query}'"),
                            None,
                        ));
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
            WaitCondition::ScreenChanged => {
                let (capture, _) = self.backend.ensure_session().await?;
                let initial_hash = capture.capture_frame_hash().await?;
                loop {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    let current = capture.capture_frame_hash().await?;
                    if current != initial_hash {
                        return Ok("Screen changed".to_string());
                    }
                    if tokio::time::Instant::now() >= deadline {
                        return Err(ErrorData::internal_error(
                            format!("timed out after {timeout_ms}ms waiting for screen_changed"),
                            None,
                        ));
                    }
                }
            }
        }
    }

    pub(crate) async fn exec_assert_screen_changed(
        &self,
        baseline_hash: u64,
    ) -> Result<String, ErrorData> {
        let (capture, _) = self.backend.ensure_session().await?;
        let prev = if baseline_hash != 0 {
            baseline_hash
        } else {
            capture.last_returned_hash()
        };
        if prev == 0 {
            return Err(ErrorData::invalid_params(
                "assert_screen_changed requires a prior screenshot or frame hash",
                None,
            ));
        }
        let current = capture.capture_frame_hash().await?;
        if current == prev {
            return Err(ErrorData::internal_error(
                "assertion failed: screen pixels did not change since previous frame",
                None,
            ));
        }
        Ok("verified screen changed".to_string())
    }

    pub(crate) async fn exec_assert_focused(&self, target: &str) -> Result<String, ErrorData> {
        let windows = self.backend.windows().list_windows().await?;
        if windows.is_empty() {
            return Err(ErrorData::internal_error(
                format!(
                    "assertion failed: cannot verify focus on '{target}' because no windows were reported (enable GNOME Window Calls extension or AT-SPI2 toolkit-accessibility)"
                ),
                None,
            ));
        }
        let win = find_matching_window(&windows, &target.to_lowercase()).ok_or_else(|| {
            ErrorData::internal_error(
                format!("assertion failed: window '{target}' not found"),
                None,
            )
        })?;
        if !win.is_focused {
            return Err(ErrorData::internal_error(
                format!(
                    "assertion failed: window {} ({:?}) is not focused",
                    win.id, win.title
                ),
                None,
            ));
        }
        Ok(format!("verified focus on {} ({:?})", win.id, win.title))
    }

    pub(crate) async fn exec_assert_window_open(&self, target: &str) -> Result<String, ErrorData> {
        let windows = self.backend.windows().list_windows().await?;
        if windows.is_empty() {
            return Err(ErrorData::internal_error(
                format!(
                    "assertion failed: cannot verify window '{target}' because no windows were reported (enable GNOME Window Calls extension or AT-SPI2 toolkit-accessibility)"
                ),
                None,
            ));
        }
        let win = find_matching_window(&windows, &target.to_lowercase()).ok_or_else(|| {
            ErrorData::internal_error(
                format!("assertion failed: window '{target}' is not open"),
                None,
            )
        })?;
        Ok(format!("verified open window {} ({:?})", win.id, win.title))
    }
}

fn required_value<'a>(val: &'a Option<String>, condition: &str) -> Result<&'a str, ErrorData> {
    val.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ErrorData::invalid_params(format!("wait_for({condition}) requires `value`"), None)
        })
}

fn find_matching_window(windows: &[WindowInfo], query_lower: &str) -> Option<WindowInfo> {
    if let Ok(num_id) = query_lower.parse::<u64>()
        && let Some(win) = windows.iter().find(|w| w.id == num_id)
    {
        return Some(win.clone());
    }
    windows
        .iter()
        .find(|w| {
            w.title.to_lowercase().contains(query_lower)
                || w.app_id.to_lowercase().contains(query_lower)
        })
        .cloned()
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
            milestone: "v1.0 (ready)".to_string(),
            session_type: std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into()),
            desktop: std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "unknown".into()),
            config_dir: self.paths.config_dir.display().to_string(),
            has_restore_token,
            portal_connected: self.backend.is_connected().await,
            paused_by_user: self.backend.is_paused().await,
            read_only_policy: self.backend.policy().read_only,
            capabilities_ready: vec![
                "stdio_mcp".into(),
                "persistent_state_store".into(),
                "ubuntu_portal_persistence".into(),
                "screen_capture".into(),
                "libei_input_driver".into(),
                "app_and_window_manager".into(),
                "clipboard_read_write".into(),
                "atspi_semantic_tree".into(),
                "focus_guards_and_som".into(),
                "local_ocr_find_text".into(),
                "smart_waits_and_batch_actions".into(),
                "safety_guardrails_and_human_override".into(),
                "e2e_packaging".into(),
            ],
            capabilities_pending: Vec::new(),
        };
        Json(status)
    }

    #[tool(
        name = "screenshot",
        description = "Capture the full desktop or a cropped region, with pixel ruler (default on), optional SoM (annotate=true), max_width scaling, and skip_if_unchanged."
    )]
    async fn screenshot(
        &self,
        Parameters(params): Parameters<ScreenshotParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let annotate = params.annotate.unwrap_or(false);
        let (maybe_frame, summary) = self.exec_screenshot(params).await?;
        match maybe_frame {
            Some(frame) => Ok(Self::frame_to_result(frame, annotate.then_some(summary))),
            None => Ok(CallToolResult::success(vec![ContentBlock::text(summary)])),
        }
    }

    #[tool(
        name = "zoom",
        description = "Capture a cropped region of the desktop at full resolution to inspect small text or dense UIs."
    )]
    async fn zoom(
        &self,
        Parameters(params): Parameters<ZoomParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let frame = self.exec_zoom(params).await?;
        Ok(Self::frame_to_result(frame, None))
    }

    #[tool(
        name = "click",
        description = "Move the pointer to (x, y) in screenshot pixels and click."
    )]
    async fn click(
        &self,
        Parameters(params): Parameters<ClickParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_click(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "move_pointer",
        description = "Move the pointer to (x, y) in screenshot pixels without clicking."
    )]
    async fn move_pointer(
        &self,
        Parameters(params): Parameters<MovePointerParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_move_pointer(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "drag",
        description = "Press a mouse button at (start_x, start_y), move smoothly to (end_x, end_y), and release."
    )]
    async fn drag(
        &self,
        Parameters(params): Parameters<DragParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_drag(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "mouse_down",
        description = "Press and hold a mouse button, optionally moving to (x, y) first."
    )]
    async fn mouse_down(
        &self,
        Parameters(params): Parameters<MouseButtonParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_mouse_down(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "mouse_up",
        description = "Release a held mouse button, optionally moving to (x, y) first."
    )]
    async fn mouse_up(
        &self,
        Parameters(params): Parameters<MouseButtonParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_mouse_up(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "scroll",
        description = "Scroll by discrete wheel clicks, optionally moving to (x, y) first."
    )]
    async fn scroll(
        &self,
        Parameters(params): Parameters<ScrollParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_scroll(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "cursor_position",
        description = "Return the pointer coordinates in both logical compositor space and physical screenshot pixels."
    )]
    async fn cursor_position(&self) -> Result<CallToolResult, ErrorData> {
        let (_, input) = self.backend.ensure_session().await?;
        let (x, y) = input.cursor_position().await?;
        let (sx, sy) = self.backend.logical_to_screenshot(x, y).await;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            serde_json::json!({
                "x": x,
                "y": y,
                "screenshot_x": sx.round(),
                "screenshot_y": sy.round()
            })
            .to_string(),
        )]))
    }

    #[tool(
        name = "type_text",
        description = "Type text into the focused window (optionally verifying target_window focus first)."
    )]
    async fn type_text(
        &self,
        Parameters(params): Parameters<TypeTextParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_type_text(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "press_keys",
        description = "Press a key or shortcut chord (e.g. 'Return', 'ctrl+s', 'ctrl+shift+t', 'super')."
    )]
    async fn press_keys(
        &self,
        Parameters(params): Parameters<PressKeysParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_press_keys(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "hold_keys",
        description = "Hold a key or shortcut chord down for up to 10 seconds, then release."
    )]
    async fn hold_keys(
        &self,
        Parameters(params): Parameters<HoldKeysParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_hold_keys(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "list_applications",
        description = "List installed desktop applications by name and desktop ID (supports query filter and compact mode)."
    )]
    async fn list_applications(
        &self,
        Parameters(params): Parameters<ListApplicationsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let query_lower = params.query.as_deref().map(str::to_lowercase);
        let apps: Vec<AppInfo> = tokio::task::spawn_blocking(scan_applications)
            .await
            .map_err(|e| ErrorData::internal_error(format!("app scan panicked: {e}"), None))?
            .iter()
            .filter(|a| match &query_lower {
                Some(q) if !q.is_empty() => {
                    a.id.to_lowercase().contains(q) || a.name.to_lowercase().contains(q)
                }
                _ => true,
            })
            .map(AppInfo::from)
            .collect();
        if params.compact.unwrap_or(false) {
            let lines: Vec<String> = apps
                .iter()
                .map(|a| format!("{} [{}]", a.name, a.id))
                .collect();
            return Ok(CallToolResult::success(vec![ContentBlock::text(
                lines.join("\n"),
            )]));
        }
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
        self.backend.guard_mutation().await?;
        let apps = tokio::task::spawn_blocking(scan_applications)
            .await
            .map_err(|e| ErrorData::internal_error(format!("app scan panicked: {e}"), None))?;
        let app = find_application(&apps, &params.name).ok_or_else(|| {
            let hints = suggest_applications(&apps, &params.name);
            let hint_msg = if hints.is_empty() {
                String::new()
            } else {
                format!(" (did you mean: {}?)", hints.join(", "))
            };
            ErrorData::invalid_params(
                format!("application '{}' not found{hint_msg}", params.name),
                None,
            )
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
        self.backend.guard_mutation().await?;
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
        let msg = self.exec_activate_window(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "set_window_frame",
        description = "Move and resize a window in desktop pixels, returning the resulting frame."
    )]
    async fn set_window_frame(
        &self,
        Parameters(params): Parameters<SetWindowFrameParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.backend.guard_mutation().await?;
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
        self.backend.guard_mutation().await?;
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
        let msg = self.exec_set_clipboard(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "get_ui_tree",
        description = "Inspect the semantic AT-SPI2 UI tree of the active (or specified) window with @eN element IDs and bounds."
    )]
    async fn get_ui_tree(
        &self,
        Parameters(params): Parameters<GetUiTreeParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let interactive_only = params.interactive_only.unwrap_or(true);
        let elements = self
            .backend
            .inspector()
            .inspect_tree(params.window, params.max_depth, interactive_only)
            .await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            format_ui_tree(&elements),
        )]))
    }

    #[tool(
        name = "find_elements",
        description = "Search accessible UI elements by name substring and optional role, returning @eN IDs and bounds."
    )]
    async fn find_elements(
        &self,
        Parameters(params): Parameters<FindElementsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let matches = self
            .backend
            .inspector()
            .find_elements(&params.query, params.role.as_deref(), params.window)
            .await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(
            format_ui_tree(&matches),
        )]))
    }

    #[tool(
        name = "click_element",
        description = "Focus target window and click a semantic element ID (from get_ui_tree or find_elements) without pixel guessing."
    )]
    async fn click_element(
        &self,
        Parameters(params): Parameters<ClickElementParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_click_element(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "type_into",
        description = "Focus window, click a semantic input element ID, optionally clear it, and type text (optionally pressing Enter)."
    )]
    async fn type_into(
        &self,
        Parameters(params): Parameters<TypeIntoParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_type_into(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "find_text",
        description = "Locate text visually on screen using local OCR (ideal for custom-canvas/non-accessible apps like Blender, CAD, editors, or games)."
    )]
    async fn find_text(
        &self,
        Parameters(params): Parameters<FindTextParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let compact = params.compact.unwrap_or(false);
        let matches = self.exec_find_text(params).await?;
        if compact {
            let lines: Vec<String> = matches
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    format!(
                        "{}. {:?} @({:.0}, {:.0}) [{}%]",
                        i + 1,
                        m.text,
                        m.center_x,
                        m.center_y,
                        m.confidence.round()
                    )
                })
                .collect();
            let text = if lines.is_empty() {
                "No OCR text matches found".to_string()
            } else {
                lines.join("\n")
            };
            return Ok(CallToolResult::success(vec![ContentBlock::text(text)]));
        }
        let json = serde_json::to_string(&matches)
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        Ok(CallToolResult::success(vec![ContentBlock::text(json)]))
    }

    #[tool(
        name = "wait_for",
        description = "Smart wait for ui_idle (frame stability), window_open, window_focused, element_visible, or text_visible."
    )]
    async fn wait_for(
        &self,
        Parameters(params): Parameters<WaitForParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_wait_for(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "actions",
        description = "Execute 1-50 UI steps and assertions in one round-trip, returning logs and only the last captured image."
    )]
    async fn actions(
        &self,
        Parameters(params): Parameters<ActionsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let _activity = ToolActivityGuard::start(
            &self.status,
            format!("actions ({} steps)", params.steps.len()),
        );
        run_actions(self, params).await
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
    async fn health_check_reports_v1_metadata() {
        let server = SuperpowerServer::new(AppPaths::from_base_dir(&PathBuf::from("/tmp")));
        let Json(status) = server.health_check().await;
        assert_eq!(status.server, "superpower-mcp");
        assert!(status.capabilities_pending.is_empty());
        assert!(
            status
                .capabilities_ready
                .contains(&"e2e_packaging".to_string())
        );
        assert!(!status.portal_connected);
    }

    #[test]
    fn server_registers_all_v1_tools() {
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
            "get_ui_tree",
            "find_elements",
            "click_element",
            "type_into",
            "find_text",
            "wait_for",
            "actions",
        ] {
            assert!(
                server.tool_router.has_route(tool_name),
                "missing tool route {tool_name}"
            );
        }
    }

    #[test]
    fn compact_profile_keeps_only_core_tools() {
        let server = SuperpowerServer::with_options(
            AppPaths::from_base_dir(&PathBuf::from("/tmp")),
            ServerProfile::Compact,
            false,
        );
        assert_eq!(server.tool_router.list_all().len(), COMPACT_TOOLS.len());
        assert!(server.tool_router.has_route("screenshot"));
        assert!(server.tool_router.has_route("actions"));
        assert!(!server.tool_router.has_route("mouse_down"));
        assert!(!server.tool_router.has_route("hold_keys"));
    }
}
