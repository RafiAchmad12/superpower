use schemars::JsonSchema;
use serde::Deserialize;

use crate::backend::traits::{ImageFormat, KeyModifier, MouseButton, Rect};

#[derive(Debug, Deserialize, JsonSchema, Default)]
pub struct ScreenshotParams {
    /// Seconds to wait before capturing (0-30).
    pub delay: Option<f64>,
    /// Optional crop region in desktop pixels.
    pub region: Option<Rect>,
    /// Output image format (`jpeg`, `png`, or `webp` [lossless]; defaults to `jpeg`).
    pub format: Option<ImageFormat>,
    /// Overlay Set-of-Mark numbered bounding boxes on interactive AT-SPI2 elements (defaults to false).
    pub annotate: Option<bool>,
    /// Overlay desktop-pixel coordinate ruler grid and live cursor crosshair (defaults to policy.default_ruler).
    pub ruler: Option<bool>,
    /// Optional max display width in pixels for vision token savings (e.g. 1280 or 960; 0 = native). Click/ruler coordinates always remain in native desktop pixels.
    pub max_width: Option<u32>,
    /// Skip returning base64 image bytes if screen pixels did not change since last screenshot.
    pub skip_if_unchanged: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ZoomParams {
    /// Left edge column in native desktop/ruler pixels.
    pub x: i32,
    /// Top edge row in native desktop/ruler pixels.
    pub y: i32,
    /// Width of the crop region in desktop pixels.
    pub width: u32,
    /// Height of the crop region in desktop pixels.
    pub height: u32,
    /// Output image format (`jpeg`, `png`, or `webp` [lossless]; defaults to `png` for sharp text).
    pub format: Option<ImageFormat>,
    /// Nearest-neighbor upscale factor (`1..=4`; defaults to `1`).
    pub scale: Option<u8>,
    /// Overlay desktop-pixel ruler ticks and cursor crosshair onto the zoomed crop (defaults to policy.default_ruler).
    pub ruler: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ClickParams {
    /// Native desktop/ruler pixel column (use ruler numbers directly even when screenshot is downscaled).
    pub x: f64,
    /// Native desktop/ruler pixel row (use ruler numbers directly even when screenshot is downscaled).
    pub y: f64,
    /// Mouse button (`left`, `right`, or `middle`; defaults to `left`).
    pub button: Option<MouseButton>,
    /// Click count (1-3; 2 for double-click).
    pub count: Option<u8>,
    /// Modifiers held during the click.
    pub modifiers: Option<Vec<KeyModifier>>,
    /// Verify that screen pixels changed after clicking (returns an error if UI did not respond).
    pub verify_changed: Option<bool>,
    /// Use smooth human-like cursor interpolation instead of instant jump (defaults to policy.default_human_like).
    pub human_like: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct MovePointerParams {
    /// Native desktop/ruler pixel column.
    pub x: f64,
    /// Native desktop/ruler pixel row.
    pub y: f64,
    /// Use smooth human-like cursor interpolation (defaults to policy.default_human_like).
    pub human_like: Option<bool>,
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
    /// Optional window ID to focus and verify before typing (prevents keystroke leaks).
    pub target_window: Option<u64>,
    /// Verify that screen pixels changed after typing (returns an error if UI did not respond).
    pub verify_changed: Option<bool>,
    /// Use natural human-like keystroke cadence (defaults to policy.default_human_like).
    pub human_like: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct PressKeysParams {
    /// Key or shortcut chord, e.g. `"Return"`, `"ctrl+s"`, `"ctrl+shift+t"`, `"super"`.
    pub keys: String,
    /// Number of times to repeat (1-50; defaults to 1).
    pub repeat: Option<u32>,
    /// Optional window ID to focus and verify before pressing keys.
    pub target_window: Option<u64>,
    /// Verify that screen pixels changed after pressing keys (returns an error if UI did not respond).
    pub verify_changed: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct HoldKeysParams {
    /// Key or shortcut chord to hold down.
    pub keys: String,
    /// Duration in seconds (0-10).
    pub seconds: f64,
}

#[derive(Debug, Deserialize, JsonSchema, Default)]
pub struct ListApplicationsParams {
    /// Optional case-insensitive substring filter on app name or desktop ID.
    pub query: Option<String>,
    /// Return compact one-line-per-app format instead of JSON (saves tokens; defaults to false).
    pub compact: Option<bool>,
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

#[derive(Debug, Deserialize, JsonSchema, Default)]
pub struct ListWindowsParams {
    /// Return compact one-line-per-window text instead of JSON (saves tokens; defaults to false).
    pub compact: Option<bool>,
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

#[derive(Debug, Deserialize, JsonSchema, Default)]
pub struct GetUiTreeParams {
    /// Optional window ID from `list_windows` (defaults to active focused window).
    pub window: Option<u64>,
    /// Maximum traversal depth (1-20; defaults to 8).
    pub max_depth: Option<usize>,
    /// Include only interactive controls (defaults to true for token efficiency).
    pub interactive_only: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct FindElementsParams {
    /// Case-insensitive substring to match against accessible element names (empty matches all).
    pub query: String,
    /// Optional AT-SPI role filter (e.g. `"button"`, `"text"`, `"link"`).
    pub role: Option<String>,
    /// Optional window ID from `list_windows` (defaults to active focused window).
    pub window: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ClickElementParams {
    /// Element reference from `get_ui_tree` or `find_elements` (e.g. `"@e12"` or `"12"`).
    pub element_id: String,
    /// Mouse button (`left`, `right`, or `middle`; defaults to `left`).
    pub button: Option<MouseButton>,
    /// Click count (1-3; defaults to 1).
    pub count: Option<u8>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TypeIntoParams {
    /// Target input element ID from `get_ui_tree` or `find_elements` (e.g. `"@e3"`).
    pub element_id: String,
    /// Text to enter.
    pub text: String,
    /// Select all and clear existing contents before typing (defaults to false).
    pub clear: Option<bool>,
    /// Press Return/Enter after typing (defaults to false).
    pub submit: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema, Default)]
pub struct FindTextParams {
    /// Text to locate visually via local OCR (case-insensitive substring or phrase).
    pub query: String,
    /// Optional window ID to restrict OCR to that window's bounds (faster & cleaner).
    pub window: Option<u64>,
    /// Optional explicit pixel region to restrict OCR to.
    pub region: Option<Rect>,
    /// Return compact one-line-per-match format instead of JSON (saves tokens; defaults to false).
    pub compact: Option<bool>,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WaitCondition {
    /// Wait until a window matching `value` (title or app_id substring) opens.
    WindowOpen,
    /// Wait until a window matching `value` (numeric ID or title substring) has focus.
    WindowFocused,
    /// Wait until an AT-SPI2 accessible element matching `value` appears.
    ElementVisible,
    /// Wait until OCR locates text matching `value` on screen.
    TextVisible,
    /// Wait until screen pixels stabilize (no visual changes for `stable_ms`).
    UiIdle,
    /// Wait until screen pixels change relative to the initial frame.
    ScreenChanged,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WaitForParams {
    /// Condition to wait for.
    pub condition: WaitCondition,
    /// Query/window matcher (required for all conditions except `ui_idle` and `screen_changed`).
    pub value: Option<String>,
    /// Optional window ID scope for `element_visible` or `text_visible`.
    pub window: Option<u64>,
    /// Maximum wait duration in milliseconds (defaults to 5000, max 30000).
    pub timeout_ms: Option<u64>,
    /// Stability duration in milliseconds for `ui_idle` (defaults to 400).
    pub stable_ms: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AssertWindowParams {
    /// Window ID or title/app substring expected to be focused/open.
    pub target: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SleepParams {
    /// Milliseconds to pause between steps (0-10000).
    pub ms: u64,
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BatchTool {
    Screenshot,
    Zoom,
    Click,
    MovePointer,
    Drag,
    MouseDown,
    MouseUp,
    Scroll,
    TypeText,
    PressKeys,
    HoldKeys,
    GetClipboard,
    SetClipboard,
    OpenApplication,
    Open,
    ListWindows,
    ActivateWindow,
    GetUiTree,
    FindElements,
    ClickElement,
    TypeInto,
    FindText,
    WaitFor,
    AssertFocused,
    AssertScreenChanged,
    AssertTextVisible,
    AssertWindowOpen,
    Sleep,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ActionStep {
    /// Tool or assertion to execute.
    pub tool: BatchTool,
    /// Arguments matching that tool's own schema (omit for parameterless calls).
    pub arguments: Option<serde_json::Value>,
    /// Optional retries (0-3) if this step fails due to transient UI lag.
    pub retries: Option<u8>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ActionsParams {
    /// Ordered list of 1-50 UI steps or assertions to run in one round-trip.
    pub steps: Vec<ActionStep>,
    /// Stop immediately on first error or failed assertion (defaults to true).
    pub stop_on_error: Option<bool>,
}
