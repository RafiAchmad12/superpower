// Scaffolding traits implemented in Milestones 1-3.
#![allow(dead_code)]

use std::future::Future;
use std::pin::Pin;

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

/// Rectangle in desktop/screenshot pixel coordinates.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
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

/// Captures full desktop, region, or window frames.
pub trait ScreenCapture: Send + Sync {
    fn capture_full(&self) -> BoxFuture<'_, CapturedFrame>;
    fn capture_region(&self, region: Rect) -> BoxFuture<'_, CapturedFrame>;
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
    fn type_text(&self, text: &str) -> BoxFuture<'_, ()>;
    fn press_keys(&self, keys: &str, repeat: u32) -> BoxFuture<'_, ()>;
}

/// Lists and controls application windows.
pub trait WindowManager: Send + Sync {
    fn list_windows(&self) -> BoxFuture<'_, Vec<WindowInfo>>;
    fn activate_window(&self, window_id: u64) -> BoxFuture<'_, ()>;
    fn set_window_frame(&self, window_id: u64, frame: Rect) -> BoxFuture<'_, Rect>;
    fn close_window(&self, window_id: u64) -> BoxFuture<'_, ()>;
}

/// Reads and writes desktop clipboard text.
pub trait Clipboard: Send + Sync {
    fn get_text(&self) -> BoxFuture<'_, String>;
    fn set_text(&self, text: &str) -> BoxFuture<'_, ()>;
}
