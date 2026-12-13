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
            WindowInfo, WindowManager,
        },
        ubuntu::UbuntuBackend,
    },
    config::AppPaths,
    mcp::{
        batch::run_actions,
        schema::{
            ActionsParams, ClickElementParams, ClickParams, DragParams, FindElementsParams,
            FindTextParams, GetUiTreeParams, HoldKeysParams, ListApplicationsParams,
            ListWindowsParams, MouseButtonParams, MovePointerParams, OpenApplicationParams,
            OpenParams, PressKeysParams, ScreenshotParams, ScrollParams, SetClipboardParams,
            SetWindowFrameParams, TypeIntoParams, TypeTextParams, WaitCondition, WaitForParams,
            WindowIdParams, ZoomParams,
        },
    },
    perception::{
        atspi_tree::{filter_elements, format_ui_tree},
        image_codec::{downscale_to_max_width, upscale_nearest},
        ocr::{OcrMatch, OcrOptions, find_text_in_image_with_options},
        som_overlay::{render_overlays, render_ruler_overlay},
    },
    status::StatusTracker,
};

const FULL_SERVER_INSTRUCTIONS: &str = "\
Superpower Desktop MCP gives any LLM fast, reliable Linux desktop control.
1. Coordinates: all click/move/zoom coordinates use native desktop pixels matching the screenshot pixel ruler (even when screenshots are downscaled via max_width).
2. Standard apps: prefer list_windows + get_ui_tree / find_elements + click_element / type_into (low tokens, zero pixel guessing).
3. Custom-canvas or non-accessible apps (Blender, CAD, editors, games): use press_keys shortcuts, find_text (OCR) to locate labels, and zoom / screenshot.
4. Multi-step workflows: batch steps with actions and wait_for (screen_changed / ui_idle / text_visible / window_open) instead of fixed sleeps.
5. Pass target_window on type_text / press_keys when focus may have shifted.";

const COMPACT_SERVER_INSTRUCTIONS: &str = "\
Superpower Desktop MCP (compact universal profile):
1. Coordinates: click/zoom always use native desktop pixels matching the ruler numbers on screenshots.
2. Standard apps: use list_windows + get_ui_tree + click_element / type_into.
3. Visual/canvas apps: use find_text (OCR), zoom, press_keys, and click with verify_changed=true.
4. Batch multi-step sequences with actions and wait_for (screen_changed / ui_idle / text_visible).";

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct HealthStatus {
    pub server: String,
    pub version: String,
    pub profile: String,
    pub session_type: String,
    pub desktop: String,
    pub config_dir: String,
    pub runtime_dir: String,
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
    /// Low-token 15-tool universal core profile optimized for small/distilled local LLMs.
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
    "list_windows",
    "get_ui_tree",
    "click_element",
    "type_into",
    "find_text",
    "wait_for",
    "actions",
];

#[derive(Debug)]
pub(crate) struct RenderedFrame {
    pub frame: CapturedFrame,
    pub desktop_width: u32,
    pub desktop_height: u32,
    pub coord_scale: f64,
}

impl RenderedFrame {
    pub fn meta_json(&self) -> serde_json::Value {
        serde_json::json!({
            "width": self.frame.width,
            "height": self.frame.height,
            "desktop_width": self.desktop_width,
            "desktop_height": self.desktop_height,
            "coord_scale": (self.coord_scale * 10000.0).round() / 10000.0,
            "coordinate_space": "desktop_pixels",
            "mime_type": self.frame.mime_type,
            "changed": self.frame.changed,
            "source": self.frame.source,
        })
    }
}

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
    profile: ServerProfile,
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
            profile,
            backend,
            status,
            tool_router,
        }
    }

    fn frame_to_result(rendered: RenderedFrame, extra_text: Option<String>) -> CallToolResult {
        let meta = rendered.meta_json();
        let text = match extra_text {
            Some(extra) => format!("{meta}\n{extra}"),
            None => meta.to_string(),
        };
        let encoded = BASE64.encode(&rendered.frame.bytes);
        CallToolResult::success(vec![
            ContentBlock::text(text),
            ContentBlock::image(encoded, rendered.frame.mime_type),
        ])
    }

    pub(crate) async fn snapshot_current_hash(&self) -> u64 {
        let Ok((capture, _)) = self.backend.ensure_session().await else {
            return 0;
        };
        capture.capture_frame_hash().await.unwrap_or(0)
    }

    pub(crate) async fn exec_screenshot(
        &self,
        params: ScreenshotParams,
    ) -> Result<(Option<RenderedFrame>, String), ErrorData> {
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
                    .inspect_tree_with_options(
                        None,
                        None,
                        None,
                        true,
                        policy.atspi_max_nodes,
                        policy.atspi_timeout_ms,
                    )
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let mut elements_for_overlay = elements.clone();
            if !elements_for_overlay.is_empty() {
                let logical_rects: Vec<Rect> =
                    elements_for_overlay.iter().map(|e| e.bounds).collect();
                let phys_rects = self
                    .backend
                    .logical_rects_to_screenshot(&logical_rects)
                    .await;
                for (el, scaled) in elements_for_overlay.iter_mut().zip(phys_rects) {
                    el.bounds = scaled;
                }
            }
            let origin_x = params.region.map_or(0, |r| r.x.max(0));
            let origin_y = params.region.map_or(0, |r| r.y.max(0));
            let cursor_px = if draw_ruler {
                self.backend.known_cursor_screenshot_px().await
            } else {
                None
            };
            let (frame, desktop_w, desktop_h) = capture
                .capture_with_overlay(params.region, fmt, policy.jpeg_quality, move |img| {
                    let (base, coord_scale) = if max_width > 0 {
                        downscale_to_max_width(img, max_width)
                    } else {
                        (img.clone(), 1.0)
                    };
                    if draw_som || draw_ruler {
                        render_overlays(
                            &base,
                            draw_som.then_some(elements_for_overlay.as_slice()),
                            draw_ruler,
                            origin_x,
                            origin_y,
                            coord_scale,
                            cursor_px,
                        )
                    } else {
                        base
                    }
                })
                .await?;
            let effective_w = params
                .region
                .map_or(desktop_w, |r| r.width.min(desktop_w.max(1)));
            let coord_scale = if effective_w > 0 {
                f64::from(frame.width) / f64::from(effective_w)
            } else {
                1.0
            };
            let summary = if draw_som {
                format_ui_tree(&elements)
            } else {
                format!(
                    "{}x{} (desktop {}x{}, {}, ruler={draw_ruler})",
                    frame.width, frame.height, desktop_w, desktop_h, frame.source
                )
            };
            return Ok((
                Some(RenderedFrame {
                    frame,
                    desktop_width: desktop_w,
                    desktop_height: desktop_h,
                    coord_scale,
                }),
                summary,
            ));
        }

        let (frame, desktop_w, desktop_h) = capture
            .capture_with_overlay(params.region, fmt, policy.jpeg_quality, |img| img.clone())
            .await?;
        let summary = format!(
            "{}x{} (desktop {}x{}, {})",
            frame.width, frame.height, desktop_w, desktop_h, frame.source
        );
        Ok((
            Some(RenderedFrame {
                frame,
                desktop_width: desktop_w,
                desktop_height: desktop_h,
                coord_scale: 1.0,
            }),
            summary,
        ))
    }

    pub(crate) async fn exec_zoom(&self, params: ZoomParams) -> Result<RenderedFrame, ErrorData> {
        let _activity = ToolActivityGuard::start(
            &self.status,
            format!(
                "zoom({}, {}, {}x{})",
                params.x, params.y, params.width, params.height
            ),
        );
        let (capture, _) = self.backend.ensure_session().await?;
        let policy = self.backend.policy();
        let fmt = params.format.unwrap_or(ImageFormat::Png);
        let scale = params.scale.unwrap_or(1).clamp(1, 4);
        let draw_ruler = params.ruler.unwrap_or(policy.default_ruler);
        let region = Rect {
            x: params.x,
            y: params.y,
            width: params.width,
            height: params.height,
        };
        let origin_x = region.x.max(0);
        let origin_y = region.y.max(0);
        let cursor_px = if draw_ruler {
            self.backend.known_cursor_screenshot_px().await
        } else {
            None
        };
        let (frame, desktop_w, desktop_h) = capture
            .capture_with_overlay(Some(region), fmt, policy.jpeg_quality, move |img| {
                let scaled = upscale_nearest(img, scale);
                if draw_ruler {
                    render_ruler_overlay(&scaled, origin_x, origin_y, f64::from(scale), cursor_px)
                } else {
                    scaled
                }
            })
            .await?;
        Ok(RenderedFrame {
            frame,
            desktop_width: desktop_w,
            desktop_height: desktop_h,
            coord_scale: f64::from(scale),
        })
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
        let timing = self.backend.policy().input_timing;
        let poll = Duration::from_millis(timing.verify_poll_ms.clamp(20, 500));
        let deadline = tokio::time::Instant::now()
            + Duration::from_millis(timing.verify_timeout_ms.clamp(100, 5_000));
        let (capture, _) = self.backend.ensure_session().await?;
        loop {
            tokio::time::sleep(poll).await;
            let after = capture.capture_frame_hash().await?;
            if after != prev {
                return Ok(Some(true));
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(ErrorData::internal_error(
                    format!(
                        "{action_label}: screen pixels did not change within {}ms (target missed or window unfocused; try screenshot/zoom or find_text)",
                        timing.verify_timeout_ms
                    ),
                    None,
                ));
            }
        }
    }

    pub(crate) async fn exec_click(&self, params: ClickParams) -> Result<String, ErrorData> {
        let _activity = ToolActivityGuard::start(
            &self.status,
            format!("click({}, {})", params.x.round(), params.y.round()),
        );
        self.backend.guard_mutation().await?;
        let (_, input) = self.backend.ensure_session().await?;
        let (lx, ly) = self.backend.screenshot_to_logical(params.x, params.y).await;
        self.backend.guard_pointer_target(lx, ly).await?;
        let before = self.snapshot_hash_if(params.verify_changed).await;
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
        let _activity = ToolActivityGuard::start(&self.status, "drag");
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
        self.backend.guard_pointer_target(sx, sy).await?;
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
            Some((x, y)) => {
                let (lx, ly) = self.backend.screenshot_to_logical(x, y).await;
                self.backend.guard_pointer_target(lx, ly).await?;
                Some((lx, ly))
            }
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
        let _activity = ToolActivityGuard::start(&self.status, "scroll");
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

    /// Enters text cleanly across all Linux apps: automatically uses lossless clipboard paste
    /// (preserving the user's prior clipboard) when text contains non-keymap Unicode characters
    /// (emoji, CJK, accented scripts) or long non-human-like blocks, falling back to keystrokes.
    async fn type_text_smart(
        &self,
        input: &crate::backend::ei_input::EiInputDriver,
        text: &str,
        human_like: bool,
        prefetched_windows: Option<&[WindowInfo]>,
    ) -> Result<(), ErrorData> {
        let needs_unicode_paste = input.has_unmapped_chars(text).await;
        let prefer_fast_paste = !human_like && text.chars().count() >= 80;
        if needs_unicode_paste || prefer_fast_paste {
            let allow_read_restore = !self.backend.policy().block_clipboard_read;
            let prior_clipboard = if allow_read_restore {
                self.backend.clipboard().get_text().await.ok()
            } else {
                None
            };
            if self.backend.clipboard().set_text(text).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(40)).await;
                let paste_chord = if self.backend.is_focused_terminal(prefetched_windows).await {
                    "ctrl+shift+v"
                } else {
                    "ctrl+v"
                };
                let paste_res = input.press_keys(paste_chord, 1).await;
                if let Some(prev) = prior_clipboard {
                    tokio::time::sleep(Duration::from_millis(60)).await;
                    let _ = self.backend.clipboard().set_text(&prev).await;
                }
                if paste_res.is_ok() {
                    return Ok(());
                }
            }
        }
        input.type_text_with_mode(text, human_like).await?;
        Ok(())
    }

    pub(crate) async fn exec_type_text(&self, params: TypeTextParams) -> Result<String, ErrorData> {
        let _activity = ToolActivityGuard::start(&self.status, "type_text");
        self.backend.guard_mutation().await?;
        let prefetched = if let Some(win_id) = params.target_window {
            Some(self.backend.windows().ensure_focused(win_id).await?)
        } else {
            None
        };
        self.backend
            .guard_focused_window_with(prefetched.as_deref())
            .await?;
        let before = self.snapshot_hash_if(params.verify_changed).await;
        let (_, input) = self.backend.ensure_session().await?;
        let human_like = params
            .human_like
            .unwrap_or(self.backend.policy().default_human_like);
        self.type_text_smart(&input, &params.text, human_like, prefetched.as_deref())
            .await?;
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
        self.backend.guard_key_chord(&params.keys)?;
        let prefetched = if let Some(win_id) = params.target_window {
            Some(self.backend.windows().ensure_focused(win_id).await?)
        } else {
            None
        };
        self.backend
            .guard_focused_window_with(prefetched.as_deref())
            .await?;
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
        let _activity =
            ToolActivityGuard::start(&self.status, format!("hold_keys({})", params.keys));
        self.backend.guard_mutation().await?;
        self.backend.guard_key_chord(&params.keys)?;
        self.backend.guard_focused_window().await?;
        let (_, input) = self.backend.ensure_session().await?;
        let max_secs = self.backend.policy().input_timing.max_hold_secs.max(1) as f64;
        let clamped = params.seconds.clamp(0.0, max_secs);
        input.hold_keys(&params.keys, clamped).await?;
        Ok(format!("Held {} for {:.2}s", params.keys, clamped))
    }

    pub(crate) async fn exec_get_clipboard(&self) -> Result<String, ErrorData> {
        self.backend.guard_clipboard_read()?;
        let _ = self.backend.ensure_session().await;
        Ok(self.backend.clipboard().get_text().await?)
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

    pub(crate) async fn exec_list_windows(
        &self,
        params: ListWindowsParams,
    ) -> Result<String, ErrorData> {
        let windows = self.backend.list_windows().await?;
        if params.compact.unwrap_or(false) {
            if windows.is_empty() {
                return Ok("No open desktop windows reported".to_string());
            }
            let lines: Vec<String> = windows
                .iter()
                .map(|w| {
                    let focus = if w.is_focused { "*" } else { " " };
                    format!(
                        "{focus}{} [{}] {:?} ({},{} {}x{})",
                        w.id,
                        w.app_id,
                        w.title,
                        w.frame.x,
                        w.frame.y,
                        w.frame.width,
                        w.frame.height
                    )
                })
                .collect();
            return Ok(lines.join("\n"));
        }
        serde_json::to_string(&windows).map_err(|e| ErrorData::internal_error(e.to_string(), None))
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

    pub(crate) async fn exec_open_application(
        &self,
        params: OpenApplicationParams,
    ) -> Result<String, ErrorData> {
        let _activity =
            ToolActivityGuard::start(&self.status, format!("open_application({})", params.name));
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

        let before_windows = self.backend.list_windows().await.unwrap_or_default();
        let before_ids: std::collections::HashSet<u64> =
            before_windows.iter().map(|w| w.id).collect();
        let app_name_l = app.name.to_lowercase();
        let app_id_l = app.id.to_lowercase();

        launch_application(app).await?;

        let mut matched_window = None;
        if params.wait.unwrap_or(true) {
            for attempt in 0..15 {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if let Ok(windows) = self.backend.list_windows().await {
                    if let Some(found) = windows
                        .iter()
                        .find(|w| !before_ids.contains(&w.id) && !w.title.is_empty())
                    {
                        matched_window = Some(found.clone());
                        break;
                    }
                    // Single-instance apps (Chrome/VS Code/Firefox) focus an existing window instead of creating a new ID.
                    if attempt >= 2
                        && let Some(focused) = windows.iter().find(|w| {
                            w.is_focused
                                && (w.app_id.to_lowercase().contains(&app_name_l)
                                    || w.app_id.to_lowercase().contains(&app_id_l)
                                    || w.title.to_lowercase().contains(&app_name_l))
                        })
                    {
                        matched_window = Some(focused.clone());
                        break;
                    }
                }
            }
        }

        let payload = serde_json::json!({
            "launched": { "id": app.id, "name": app.name },
            "window": matched_window,
        });
        Ok(payload.to_string())
    }

    pub(crate) async fn exec_open(&self, params: OpenParams) -> Result<String, ErrorData> {
        let _activity = ToolActivityGuard::start(&self.status, "open");
        self.backend.guard_mutation().await?;
        let opened = open_target(&params.target).await?;
        Ok(format!("Opened {opened}"))
    }

    pub(crate) async fn exec_get_ui_tree(
        &self,
        params: GetUiTreeParams,
    ) -> Result<String, ErrorData> {
        let _activity = ToolActivityGuard::start(&self.status, "get_ui_tree");
        let policy = self.backend.policy();
        let interactive_only = params.interactive_only.unwrap_or(true);
        let hint = match params.window {
            Some(id) => self.backend.window_hint(id).await,
            None => None,
        };
        let elements = self
            .backend
            .inspector()
            .inspect_tree_with_options(
                params.window,
                hint.as_ref(),
                params.max_depth,
                interactive_only,
                policy.atspi_max_nodes,
                policy.atspi_timeout_ms,
            )
            .await?;
        Ok(format_ui_tree(&elements))
    }

    pub(crate) async fn exec_find_elements(
        &self,
        params: FindElementsParams,
    ) -> Result<String, ErrorData> {
        let _activity = ToolActivityGuard::start(&self.status, "find_elements");
        let policy = self.backend.policy();
        let hint = match params.window {
            Some(id) => self.backend.window_hint(id).await,
            None => None,
        };
        let matches = self
            .backend
            .inspector()
            .find_elements(
                &params.query,
                params.role.as_deref(),
                params.window,
                hint.as_ref(),
                policy.atspi_max_nodes,
                policy.atspi_timeout_ms,
            )
            .await?;
        Ok(format_ui_tree(&matches))
    }

    pub(crate) async fn exec_click_element(
        &self,
        params: ClickElementParams,
    ) -> Result<String, ErrorData> {
        let _activity = ToolActivityGuard::start(
            &self.status,
            format!("click_element({})", params.element_id),
        );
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

        let prefetched = self
            .backend
            .windows()
            .ensure_focused(el.window_id)
            .await
            .ok();
        self.backend
            .guard_focused_window_with(prefetched.as_deref())
            .await?;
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
        self.backend.guard_pointer_target(cx, cy).await?;
        let (_, input) = self.backend.ensure_session().await?;
        let human_like = self.backend.policy().default_human_like;
        input
            .click_with_mode(cx, cy, button, count, &[], human_like)
            .await?;
        Ok(format!(
            "Clicked {} [{}] {:?} at ({:.0}, {:.0})",
            el.id, el.role, el.name, cx, cy
        ))
    }

    pub(crate) async fn exec_type_into(&self, params: TypeIntoParams) -> Result<String, ErrorData> {
        let _activity =
            ToolActivityGuard::start(&self.status, format!("type_into({})", params.element_id));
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
        let prefetched = self.backend.windows().ensure_focused(el.window_id).await?;
        self.backend
            .guard_focused_window_with(Some(&prefetched))
            .await?;
        let (_, input) = self.backend.ensure_session().await?;
        let (cx, cy) = el.center();
        let human_like = self.backend.policy().default_human_like;
        input
            .click_with_mode(cx, cy, MouseButton::Left, 1, &[], human_like)
            .await?;
        tokio::time::sleep(Duration::from_millis(60)).await;

        if params.clear.unwrap_or(false) {
            input.press_keys("ctrl+a", 1).await?;
            input.press_keys("BackSpace", 1).await?;
        }
        self.type_text_smart(&input, &params.text, human_like, Some(&prefetched))
            .await?;
        if params.submit.unwrap_or(false) {
            input.press_keys("Return", 1).await?;
        }
        Ok(format!("Typed into {} [{}] {:?}", el.id, el.role, el.name))
    }

    pub(crate) async fn exec_find_text(
        &self,
        params: FindTextParams,
    ) -> Result<Vec<OcrMatch>, ErrorData> {
        let _activity = ToolActivityGuard::start(&self.status, "find_text");
        let (capture, _) = self.backend.ensure_session().await?;
        let region = match (params.region, params.window) {
            (Some(r), _) => Some(r),
            (None, Some(win_id)) => {
                let windows = self.backend.list_windows().await?;
                let win = windows
                    .into_iter()
                    .find(|w| w.id == win_id && w.frame.width > 0 && w.frame.height > 0)
                    .ok_or_else(|| {
                        ErrorData::invalid_params(
                            format!(
                                "window {win_id} not found or has empty bounds; call list_windows or omit window to scan full desktop"
                            ),
                            None,
                        )
                    })?;
                Some(self.backend.logical_rect_to_screenshot(win.frame).await)
            }
            (None, None) => None,
        };
        let (img, ox, oy, _) = capture.capture_raw(region).await?;
        let policy = self.backend.policy();
        let opts = OcrOptions {
            lang: policy.ocr_lang,
            min_confidence: policy.ocr_min_confidence,
            timeout_ms: policy.ocr_timeout_ms,
        };
        let matches = find_text_in_image_with_options(img, &params.query, ox, oy, &opts).await?;
        Ok(matches)
    }

    pub(crate) async fn exec_find_semantic_text(
        &self,
        query: &str,
        window: Option<u64>,
    ) -> Result<Vec<crate::perception::atspi_tree::UiElement>, ErrorData> {
        let policy = self.backend.policy();
        let hint = match window {
            Some(id) => self.backend.window_hint(id).await,
            None => None,
        };
        // Include non-interactive labels/headings so semantic assertions don't fall back to OCR unnecessarily.
        let elements = self
            .backend
            .inspector()
            .inspect_tree_with_options(
                window,
                hint.as_ref(),
                None,
                false,
                policy.atspi_max_nodes,
                policy.atspi_timeout_ms,
            )
            .await?;
        Ok(filter_elements(&elements, query, None))
    }

    pub(crate) async fn exec_wait_for(&self, params: WaitForParams) -> Result<String, ErrorData> {
        let _activity = ToolActivityGuard::start(&self.status, "wait_for");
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
                    if let Ok(windows) = self.backend.list_windows().await
                        && let Some(win) = find_matching_window(&windows, &query)
                    {
                        return Ok(format!(
                            "Window {} [{}] {:?} open (focused={})",
                            win.id, win.app_id, win.title, win.is_focused
                        ));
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
                    if let Ok(windows) = self.backend.list_windows().await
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
                let policy = self.backend.policy();
                let hint = match params.window {
                    Some(id) => self.backend.window_hint(id).await,
                    None => None,
                };
                loop {
                    if let Ok(matches) = self
                        .backend
                        .inspector()
                        .find_elements(
                            &query,
                            None,
                            params.window,
                            hint.as_ref(),
                            policy.atspi_max_nodes,
                            policy.atspi_timeout_ms,
                        )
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
                        let lines: Vec<String> = matches
                            .iter()
                            .take(5)
                            .map(|m| {
                                format!(
                                    "{:?} @({:.0}, {:.0}) [{}%]",
                                    m.text,
                                    m.center_x,
                                    m.center_y,
                                    m.confidence.round()
                                )
                            })
                            .collect();
                        return Ok(lines.join("\n"));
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
        let windows = self.backend.list_windows().await?;
        if windows.is_empty() {
            return Err(ErrorData::internal_error(
                format!(
                    "assertion failed: cannot verify focus on '{target}' because no windows were reported (ensure AT-SPI2 toolkit-accessibility is enabled)"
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
        let windows = self.backend.list_windows().await?;
        if windows.is_empty() {
            return Err(ErrorData::internal_error(
                format!(
                    "assertion failed: cannot verify window '{target}' because no windows were reported (ensure AT-SPI2 toolkit-accessibility is enabled)"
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

        let mut capabilities_ready = vec![
            "stdio_mcp".into(),
            "screen_capture".into(),
            "libei_input".into(),
            "atspi_semantic_tree".into(),
            "batch_actions".into(),
            "safety_guardrails".into(),
        ];
        if has_restore_token {
            capabilities_ready.push("portal_persistence".into());
        }

        let status = HealthStatus {
            server: env!("CARGO_PKG_NAME").to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            profile: match self.profile {
                ServerProfile::Full => "full".to_string(),
                ServerProfile::Compact => "compact".to_string(),
            },
            session_type: std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into()),
            desktop: std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_else(|_| "unknown".into()),
            config_dir: self.paths.config_dir.display().to_string(),
            runtime_dir: self.paths.runtime_dir.display().to_string(),
            has_restore_token,
            portal_connected: self.backend.is_connected().await,
            paused_by_user: self.backend.is_paused().await,
            read_only_policy: self.backend.policy().read_only,
            capabilities_ready,
            capabilities_pending: Vec::new(),
        };
        Json(status)
    }

    #[tool(
        name = "screenshot",
        description = "Capture the full desktop or a cropped region, with desktop-pixel ruler (default on), optional SoM (annotate=true), max_width scaling, and skip_if_unchanged."
    )]
    async fn screenshot(
        &self,
        Parameters(params): Parameters<ScreenshotParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let annotate = params.annotate.unwrap_or(false);
        let (maybe_rendered, summary) = self.exec_screenshot(params).await?;
        match maybe_rendered {
            Some(rendered) => Ok(Self::frame_to_result(rendered, annotate.then_some(summary))),
            None => Ok(CallToolResult::success(vec![ContentBlock::text(summary)])),
        }
    }

    #[tool(
        name = "zoom",
        description = "Capture a cropped desktop region at 1x-4x resolution with optional desktop-pixel ruler to inspect small text or dense UIs."
    )]
    async fn zoom(
        &self,
        Parameters(params): Parameters<ZoomParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let rendered = self.exec_zoom(params).await?;
        Ok(Self::frame_to_result(rendered, None))
    }

    #[tool(
        name = "click",
        description = "Move the pointer to (x, y) in native desktop/ruler pixels and click."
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
        let msg = self.exec_open_application(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "open",
        description = "Open a file path, ~/... path, folder, or URL in its default application."
    )]
    async fn open(
        &self,
        Parameters(params): Parameters<OpenParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_open(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
    }

    #[tool(
        name = "list_windows",
        description = "List open desktop windows with numeric IDs, titles, app IDs, bounds, and focus state (supports compact=true)."
    )]
    async fn list_windows(
        &self,
        Parameters(params): Parameters<ListWindowsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let msg = self.exec_list_windows(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(msg)]))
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
        let text = self.exec_get_clipboard().await?;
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
        let tree = self.exec_get_ui_tree(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(tree)]))
    }

    #[tool(
        name = "find_elements",
        description = "Search accessible UI elements by name substring and optional role, returning @eN IDs and bounds."
    )]
    async fn find_elements(
        &self,
        Parameters(params): Parameters<FindElementsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let matches = self.exec_find_elements(params).await?;
        Ok(CallToolResult::success(vec![ContentBlock::text(matches)]))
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
        description = "Smart wait for ui_idle (frame stability), screen_changed, window_open, window_focused, element_visible, or text_visible."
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
        let instructions = match self.profile {
            ServerProfile::Full => FULL_SERVER_INSTRUCTIONS,
            ServerProfile::Compact => COMPACT_SERVER_INSTRUCTIONS,
        };
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions(instructions)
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
        assert_eq!(status.profile, "full");
        assert!(status.capabilities_pending.is_empty());
        assert!(status.capabilities_ready.contains(&"stdio_mcp".to_string()));
        assert!(!status.portal_connected);
    }

    #[test]
    fn server_registers_all_v1_tools() {
        let server = SuperpowerServer::new(AppPaths::from_base_dir(&PathBuf::from("/tmp")));
        let info = ServerHandler::get_info(&server);
        assert!(info.capabilities.tools.is_some());
        assert_eq!(info.instructions.as_deref(), Some(FULL_SERVER_INSTRUCTIONS));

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
