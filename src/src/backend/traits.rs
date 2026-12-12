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

/// Converts physical screenshot pixel coordinates into logical compositor coordinates
/// for HiDPI / fractional scaling and multi-monitor offsets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CoordMapper {
    pub logical_origin_x: f64,
    pub logical_origin_y: f64,
    pub logical_width: f64,
    pub logical_height: f64,
}

impl CoordMapper {
    pub fn from_logical_bounds(origin_x: i32, origin_y: i32, width: u32, height: u32) -> Self {
        Self {
            logical_origin_x: f64::from(origin_x),
            logical_origin_y: f64::from(origin_y),
            logical_width: f64::from(width),
            logical_height: f64::from(height),
        }
    }

    /// Maps screenshot `(px_x, px_y)` to logical compositor coordinates given the
    /// captured screenshot's `(phys_w, phys_h)`. Falls back to identity if dimensions are unknown.
    pub fn screenshot_to_logical(
        &self,
        px_x: f64,
        px_y: f64,
        phys_dims: Option<(u32, u32)>,
    ) -> (f64, f64) {
        let Some((phys_w, phys_h)) = phys_dims else {
            return (self.logical_origin_x + px_x, self.logical_origin_y + px_y);
        };
        if phys_w == 0 || phys_h == 0 || self.logical_width <= 0.0 || self.logical_height <= 0.0 {
            return (px_x, px_y);
        }
        let lx = self.logical_origin_x + px_x * (self.logical_width / f64::from(phys_w));
        let ly = self.logical_origin_y + px_y * (self.logical_height / f64::from(phys_h));
        (lx, ly)
    }

    /// Maps logical compositor `(lx, ly)` back to physical screenshot pixels.
    pub fn logical_to_screenshot(
        &self,
        lx: f64,
        ly: f64,
        phys_dims: Option<(u32, u32)>,
    ) -> (f64, f64) {
        let Some((phys_w, phys_h)) = phys_dims else {
            return (lx - self.logical_origin_x, ly - self.logical_origin_y);
        };
        if phys_w == 0 || phys_h == 0 || self.logical_width <= 0.0 || self.logical_height <= 0.0 {
            return (lx, ly);
        }
        let px = (lx - self.logical_origin_x) * (f64::from(phys_w) / self.logical_width);
        let py = (ly - self.logical_origin_y) * (f64::from(phys_h) / self.logical_height);
        (px, py)
    }

    /// Maps a logical compositor rectangle (e.g., from AT-SPI2 / KWin) into physical screenshot pixels.
    pub fn logical_rect_to_screenshot(&self, rect: Rect, phys_dims: Option<(u32, u32)>) -> Rect {
        let Some((phys_w, phys_h)) = phys_dims else {
            return rect;
        };
        if phys_w == 0 || phys_h == 0 || self.logical_width <= 0.0 || self.logical_height <= 0.0 {
            return rect;
        }
        let sx = f64::from(phys_w) / self.logical_width;
        let sy = f64::from(phys_h) / self.logical_height;
        Rect {
            x: ((f64::from(rect.x) - self.logical_origin_x) * sx).round() as i32,
            y: ((f64::from(rect.y) - self.logical_origin_y) * sy).round() as i32,
            width: ((f64::from(rect.width) * sx).round() as u32).max(1),
            height: ((f64::from(rect.height) * sy).round() as u32).max(1),
        }
    }
}

#[cfg(test)]
mod coord_tests {
    use super::*;

    #[test]
    fn maps_hidpi_screenshot_pixels_to_logical_coords() {
        // 2x HiDPI monitor: physical 2880x1800 -> logical 1440x900 at origin (0, 0).
        let mapper = CoordMapper::from_logical_bounds(0, 0, 1440, 900);
        let (lx, ly) = mapper.screenshot_to_logical(1000.0, 500.0, Some((2880, 1800)));
        assert!((lx - 500.0).abs() < 1e-6);
        assert!((ly - 250.0).abs() < 1e-6);

        // 150% fractional scaling with multi-monitor X offset.
        let offset_mapper = CoordMapper::from_logical_bounds(1920, 0, 1280, 720);
        let (ox, oy) = offset_mapper.screenshot_to_logical(960.0, 540.0, Some((1920, 1080)));
        assert!((ox - 2560.0).abs() < 1e-6);
        assert!((oy - 360.0).abs() < 1e-6);

        // Inverse mapping for 125% fractional scaling (1920x1080 -> 1536x864).
        let frac = CoordMapper::from_logical_bounds(0, 0, 1536, 864);
        let (px, py) = frac.logical_to_screenshot(320.0, 86.4, Some((1920, 1080)));
        assert!((px - 400.0).abs() < 1e-6);
        assert!((py - 108.0).abs() < 1e-6);
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    #[default]
    Jpeg,
    Png,
    Webp,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq, Hash)]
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
