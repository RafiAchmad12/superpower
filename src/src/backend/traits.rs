#![allow(dead_code)]

use std::future::Future;
use std::pin::Pin;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Boxed future helper so backend traits remain object-safe across dynamic adapters.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, BackendError>> + Send + 'a>>;

#[derive(Debug, Error)]
pub enum BackendError {
    #[error("feature not implemented yet: {0}")]
    NotImplemented(&'static str),
    #[error("permission denied or cancelled by user: {0}")]
    PermissionDenied(String),
    #[error("backend unavailable: {0}")]
    Unavailable(String),
    #[error("invalid target: {0}")]
    InvalidTarget(String),
    #[error("internal backend error: {0}")]
    Internal(String),
}

impl From<BackendError> for rmcp::ErrorData {
    fn from(err: BackendError) -> Self {
        match err {
            BackendError::InvalidTarget(msg) => rmcp::ErrorData::invalid_params(msg, None),
            other => rmcp::ErrorData::internal_error(other.to_string(), None),
        }
    }
}

/// Rectangle in desktop/screenshot pixel coordinates.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    #[default]
    Jpeg,
    Png,
    Webp,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

impl MouseButton {
    /// Linux evdev button code (`BTN_LEFT` / `BTN_RIGHT` / `BTN_MIDDLE`).
    pub const fn to_evdev(self) -> u32 {
        match self {
            Self::Left => 0x110,
            Self::Right => 0x111,
            Self::Middle => 0x112,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum KeyModifier {
    Ctrl,
    Shift,
    Alt,
    Super,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub mime_type: String,
    pub bytes: Vec<u8>,
    pub changed: bool,
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowInfo {
    pub id: u64,
    pub title: String,
    pub app_id: String,
    pub frame: Rect,
    pub is_focused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppInfo {
    pub id: String,
    pub name: String,
}

/// Captures full desktop or cropped region frames.
pub trait ScreenCapture: Send + Sync {
    fn capture_full(&self, format: ImageFormat) -> BoxFuture<'_, CapturedFrame>;
    fn capture_region(&self, region: Rect, format: ImageFormat) -> BoxFuture<'_, CapturedFrame>;
}

/// Injects pointer and keyboard events on the active desktop session.
pub trait InputDriver: Send + Sync {
    fn move_pointer(&self, x: f64, y: f64) -> BoxFuture<'_, ()>;
    fn click(
        &self,
        x: f64,
        y: f64,
        button: MouseButton,
        count: u8,
        modifiers: &[KeyModifier],
    ) -> BoxFuture<'_, ()>;
    fn drag(
        &self,
        start_x: f64,
        start_y: f64,
        end_x: f64,
        end_y: f64,
        button: MouseButton,
    ) -> BoxFuture<'_, ()>;
    fn mouse_down(&self, button: MouseButton, pos: Option<(f64, f64)>) -> BoxFuture<'_, ()>;
    fn mouse_up(&self, button: MouseButton, pos: Option<(f64, f64)>) -> BoxFuture<'_, ()>;
    fn scroll(&self, horizontal: i32, vertical: i32, pos: Option<(f64, f64)>) -> BoxFuture<'_, ()>;
    fn cursor_position(&self) -> BoxFuture<'_, (f64, f64)>;
    fn type_text(&self, text: &str) -> BoxFuture<'_, ()>;
    fn press_keys(&self, keys: &str, repeat: u32) -> BoxFuture<'_, ()>;
    fn hold_keys(&self, keys: &str, seconds: f64) -> BoxFuture<'_, ()>;
}

/// Lists and controls application windows (implemented in Milestone 2).
pub trait WindowManager: Send + Sync {
    fn list_windows(&self) -> BoxFuture<'_, Vec<WindowInfo>>;
    fn activate_window(&self, window_id: u64) -> BoxFuture<'_, ()>;
    fn set_window_frame(&self, window_id: u64, frame: Rect) -> BoxFuture<'_, Rect>;
    fn close_window(&self, window_id: u64) -> BoxFuture<'_, ()>;
}

/// Reads and writes desktop clipboard text (implemented in Milestone 2).
pub trait Clipboard: Send + Sync {
    fn get_text(&self) -> BoxFuture<'_, String>;
    fn set_text(&self, text: &str) -> BoxFuture<'_, ()>;
}
