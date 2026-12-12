use schemars::JsonSchema;
use serde::Deserialize;

use crate::backend::traits::{ImageFormat, KeyModifier, MouseButton, Rect};

#[derive(Debug, Deserialize, JsonSchema, Default)]
pub struct ScreenshotParams {
    /// Seconds to wait before capturing (0-30).
    pub delay: Option<f64>,
    /// Optional crop region in desktop pixels.
    pub region: Option<Rect>,
    /// Output image format (`jpeg`, `png`, or `webp`; defaults to `jpeg`).
    pub format: Option<ImageFormat>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ZoomParams {
    /// Left edge column in latest screenshot pixels.
    pub x: i32,
    /// Top edge row in latest screenshot pixels.
    pub y: i32,
    /// Width of the crop region in pixels.
    pub width: u32,
    /// Height of the crop region in pixels.
    pub height: u32,
    /// Output image format (`jpeg`, `png`, or `webp`; defaults to `png` for sharp text).
    pub format: Option<ImageFormat>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ClickParams {
    /// Screenshot pixel column.
    pub x: f64,
    /// Screenshot pixel row.
    pub y: f64,
    /// Mouse button (`left`, `right`, or `middle`; defaults to `left`).
    pub button: Option<MouseButton>,
    /// Click count (1-3; 2 for double-click).
    pub count: Option<u8>,
    /// Modifiers held during the click.
    pub modifiers: Option<Vec<KeyModifier>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MovePointerParams {
    /// Screenshot pixel column.
    pub x: f64,
    /// Screenshot pixel row.
    pub y: f64,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DragParams {
    pub start_x: f64,
    pub start_y: f64,
    pub end_x: f64,
    pub end_y: f64,
    /// Mouse button (`left`, `right`, or `middle`; defaults to `left`).
    pub button: Option<MouseButton>,
}

#[derive(Debug, Deserialize, JsonSchema, Default)]
pub struct MouseButtonParams {
    /// Mouse button (`left`, `right`, or `middle`; defaults to `left`).
    pub button: Option<MouseButton>,
    /// Optional pixel column to move to before pressing/releasing.
    pub x: Option<f64>,
    /// Optional pixel row to move to before pressing/releasing.
    pub y: Option<f64>,
}

#[derive(Debug, Deserialize, JsonSchema, Default)]
pub struct ScrollParams {
    /// Horizontal wheel clicks (positive scrolls right).
    pub horizontal: Option<i32>,
    /// Vertical wheel clicks (positive scrolls down).
    pub vertical: Option<i32>,
    /// Optional pixel column to scroll at.
    pub x: Option<f64>,
    /// Optional pixel row to scroll at.
    pub y: Option<f64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TypeTextParams {
    /// Text to type into the currently focused window.
    pub text: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PressKeysParams {
    /// Key or shortcut chord, e.g. `"Return"`, `"ctrl+s"`, `"ctrl+shift+t"`, `"super"`.
    pub keys: String,
    /// Number of times to repeat (1-50; defaults to 1).
    pub repeat: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct HoldKeysParams {
    /// Key or shortcut chord to hold down.
    pub keys: String,
    /// Duration in seconds (0-10).
    pub seconds: f64,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct OpenApplicationParams {
    /// Application name or desktop ID (from `list_applications`).
    pub name: String,
    /// Wait briefly for the application's window to appear (defaults to true).
    pub wait: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct OpenParams {
    /// Absolute path, `~/...` path, directory, or URL.
    pub target: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WindowIdParams {
    /// Numeric window ID from `list_windows`.
    pub window: u64,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetWindowFrameParams {
    /// Numeric window ID from `list_windows`.
    pub window: u64,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SetClipboardParams {
    /// Text to place on the desktop clipboard.
    pub text: String,
}
