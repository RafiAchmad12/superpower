use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use rmcp::{
    ErrorData,
    model::{CallToolResult, ContentBlock},
};
use serde::de::DeserializeOwned;

use crate::mcp::{
    schema::{
        ActionStep, ActionsParams, AssertWindowParams, BatchTool, ClickElementParams, ClickParams,
        DragParams, FindElementsParams, FindTextParams, GetUiTreeParams, HoldKeysParams,
        ListWindowsParams, MouseButtonParams, MovePointerParams, OpenApplicationParams, OpenParams,
        PressKeysParams, ScreenshotParams, ScrollParams, SetClipboardParams, SleepParams,
        TypeIntoParams, TypeTextParams, WaitForParams, WindowIdParams, ZoomParams,
    },
    server::{RenderedFrame, SuperpowerServer},
};

#[derive(Debug)]
pub enum StepOutcome {
    Message(String),
    Image {
        summary: String,
        rendered: RenderedFrame,
    },
}

/// Executes a batch of 1-50 UI steps and inline assertions in a single MCP round-trip,
/// returning concise per-step logs and only the final captured image (if any).
pub async fn run_actions(
    server: &SuperpowerServer,
    params: ActionsParams,
) -> Result<CallToolResult, ErrorData> {
    if params.steps.is_empty() || params.steps.len() > 50 {
        return Err(ErrorData::invalid_params(
            "actions.steps must contain between 1 and 50 steps",
            None,
        ));
    }

    let stop_on_error = params.stop_on_error.unwrap_or(true);
    let mut log_lines = Vec::with_capacity(params.steps.len());
    let mut last_rendered: Option<RenderedFrame> = None;
    let mut last_step_hash: u64 = 0;

    for (idx, step) in params.steps.iter().enumerate() {
        let next_needs_baseline = params
            .steps
            .get(idx + 1)
            .is_some_and(|next| next.tool == BatchTool::AssertScreenChanged);
        if next_needs_baseline && last_step_hash == 0 {
            last_step_hash = server.snapshot_current_hash().await;
        }

        let max_attempts = u32::from(step.retries.unwrap_or(0).min(3)) + 1;
        let mut attempt = 0;
        let result = loop {
            attempt += 1;
            match execute_step(server, step, last_step_hash).await {
                Ok(outcome) => break Ok(outcome),
                Err(err) if attempt < max_attempts => {
                    tracing::debug!(step = idx + 1, attempt, error = %err.message, "retrying batch step");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                Err(err) => break Err(err),
            }
        };

        match result {
            Ok(StepOutcome::Message(msg)) => {
                log_lines.push(format!("[{}] {:?}: {}", idx + 1, step.tool, msg));
                if step.tool == BatchTool::AssertScreenChanged {
                    last_step_hash = server.snapshot_current_hash().await;
                }
            }
            Ok(StepOutcome::Image { summary, rendered }) => {
                log_lines.push(format!("[{}] {:?}: {}", idx + 1, step.tool, summary));
                last_rendered = Some(rendered);
                last_step_hash = server.snapshot_current_hash().await;
            }
            Err(err) => {
                log_lines.push(format!(
                    "[{}] {:?} FAILED: {}",
                    idx + 1,
                    step.tool,
                    err.message
                ));
                if stop_on_error {
                    let mut contents = vec![ContentBlock::text(log_lines.join("\n"))];
                    if let Some(rendered) = last_rendered {
                        contents.push(ContentBlock::image(
                            BASE64.encode(&rendered.frame.bytes),
                            rendered.frame.mime_type,
                        ));
                    }
                    return Ok(CallToolResult::error(contents));
                }
            }
        }
    }

    let mut contents = vec![ContentBlock::text(log_lines.join("\n"))];
    if let Some(rendered) = last_rendered {
        contents.push(ContentBlock::text(rendered.meta_json().to_string()));
        contents.push(ContentBlock::image(
            BASE64.encode(&rendered.frame.bytes),
            rendered.frame.mime_type,
        ));
    }
    Ok(CallToolResult::success(contents))
}

fn parse_args<T: DeserializeOwned>(step: &ActionStep) -> Result<T, ErrorData> {
    let val = step
        .arguments
        .clone()
        .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
    serde_json::from_value(val).map_err(|e| {
        ErrorData::invalid_params(format!("invalid arguments for {:?}: {e}", step.tool), None)
    })
}

async fn execute_step(
    server: &SuperpowerServer,
    step: &ActionStep,
    baseline_hash: u64,
) -> Result<StepOutcome, ErrorData> {
    match step.tool {
        BatchTool::Screenshot => {
            let args: ScreenshotParams = parse_args(step)?;
            let (maybe_rendered, summary) = server.exec_screenshot(args).await?;
            match maybe_rendered {
                Some(rendered) => Ok(StepOutcome::Image { summary, rendered }),
                None => Ok(StepOutcome::Message(summary)),
            }
        }
        BatchTool::Zoom => {
            let args: ZoomParams = parse_args(step)?;
            let rendered = server.exec_zoom(args).await?;
            let summary = format!(
                "{}x{} zoom (desktop {}x{})",
                rendered.frame.width,
                rendered.frame.height,
                rendered.desktop_width,
                rendered.desktop_height
            );
            Ok(StepOutcome::Image { summary, rendered })
        }
        BatchTool::Click => {
            let args: ClickParams = parse_args(step)?;
            let msg = server.exec_click(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::MovePointer => {
            let args: MovePointerParams = parse_args(step)?;
            let msg = server.exec_move_pointer(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::Drag => {
            let args: DragParams = parse_args(step)?;
            let msg = server.exec_drag(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::MouseDown => {
            let args: MouseButtonParams = parse_args(step)?;
            let msg = server.exec_mouse_down(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::MouseUp => {
            let args: MouseButtonParams = parse_args(step)?;
            let msg = server.exec_mouse_up(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::Scroll => {
            let args: ScrollParams = parse_args(step)?;
            let msg = server.exec_scroll(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::TypeText => {
            let args: TypeTextParams = parse_args(step)?;
            let msg = server.exec_type_text(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::PressKeys => {
            let args: PressKeysParams = parse_args(step)?;
            let msg = server.exec_press_keys(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::HoldKeys => {
            let args: HoldKeysParams = parse_args(step)?;
            let msg = server.exec_hold_keys(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::GetClipboard => {
            let msg = server.exec_get_clipboard().await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::SetClipboard => {
            let args: SetClipboardParams = parse_args(step)?;
            let msg = server.exec_set_clipboard(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::OpenApplication => {
            let args: OpenApplicationParams = parse_args(step)?;
            let msg = server.exec_open_application(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::Open => {
            let args: OpenParams = parse_args(step)?;
            let msg = server.exec_open(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::ListWindows => {
            let args: ListWindowsParams = parse_args(step)?;
            let msg = server.exec_list_windows(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::ActivateWindow => {
            let args: WindowIdParams = parse_args(step)?;
            let msg = server.exec_activate_window(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::GetUiTree => {
            let args: GetUiTreeParams = parse_args(step)?;
            let msg = server.exec_get_ui_tree(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::FindElements => {
            let args: FindElementsParams = parse_args(step)?;
            let msg = server.exec_find_elements(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::ClickElement => {
            let args: ClickElementParams = parse_args(step)?;
            let msg = server.exec_click_element(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::TypeInto => {
            let args: TypeIntoParams = parse_args(step)?;
            let msg = server.exec_type_into(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::FindText => {
            let args: FindTextParams = parse_args(step)?;
            let matches = server.exec_find_text(args).await?;
            if matches.is_empty() {
                Ok(StepOutcome::Message("0 matches".to_string()))
            } else {
                let preview = matches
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
                    .collect::<Vec<_>>()
                    .join("; ");
                Ok(StepOutcome::Message(format!(
                    "{} match(es): {preview}",
                    matches.len()
                )))
            }
        }
        BatchTool::WaitFor => {
            let args: WaitForParams = parse_args(step)?;
            let msg = server.exec_wait_for(args).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::AssertFocused => {
            let args: AssertWindowParams = parse_args(step)?;
            let msg = server.exec_assert_focused(&args.target).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::AssertScreenChanged => {
            let msg = server.exec_assert_screen_changed(baseline_hash).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::AssertTextVisible => {
            let args: FindTextParams = parse_args(step)?;
            if let Ok(semantic) = server
                .exec_find_semantic_text(&args.query, args.window)
                .await
                && !semantic.is_empty()
            {
                return Ok(StepOutcome::Message(format!(
                    "verified semantic {} {:?}",
                    semantic[0].id, semantic[0].name
                )));
            }
            let matches = server.exec_find_text(args).await?;
            if matches.is_empty() {
                return Err(ErrorData::internal_error(
                    "assertion failed: text not visible via AT-SPI2 or OCR",
                    None,
                ));
            }
            Ok(StepOutcome::Message(format!(
                "verified '{}' at ({:.0}, {:.0})",
                matches[0].text, matches[0].center_x, matches[0].center_y
            )))
        }
        BatchTool::AssertWindowOpen => {
            let args: AssertWindowParams = parse_args(step)?;
            let msg = server.exec_assert_window_open(&args.target).await?;
            Ok(StepOutcome::Message(msg))
        }
        BatchTool::Sleep => {
            let args: SleepParams = parse_args(step)?;
            let ms = args.ms.min(10_000);
            tokio::time::sleep(Duration::from_millis(ms)).await;
            Ok(StepOutcome::Message(format!("slept {ms}ms")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppPaths;
    use std::path::PathBuf;

    #[tokio::test]
    async fn rejects_empty_batch_steps() {
        let server = SuperpowerServer::new(AppPaths::from_base_dir(&PathBuf::from("/tmp")));
        let res = run_actions(
            &server,
            ActionsParams {
                steps: Vec::new(),
                stop_on_error: Some(true),
            },
        )
        .await;
        assert!(res.is_err());
    }

    #[test]
    fn parses_step_arguments_and_defaults() {
        let step = ActionStep {
            tool: BatchTool::Sleep,
            arguments: Some(serde_json::json!({ "ms": 250 })),
            retries: Some(1),
        };
        let parsed: SleepParams = parse_args(&step).unwrap();
        assert_eq!(parsed.ms, 250);
    }
}
