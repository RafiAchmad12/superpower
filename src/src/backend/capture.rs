use std::{
    os::fd::{AsRawFd, OwnedFd},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use ashpd::desktop::screenshot::Screenshot;
use image::{DynamicImage, RgbaImage};
use tokio::{io::AsyncReadExt, process::Command, sync::RwLock};

use crate::{
    backend::traits::{BackendError, BoxFuture, CapturedFrame, ImageFormat, Rect, ScreenCapture},
    perception::image_codec::{crop_image, encode_image, fast_frame_hash},
};

#[derive(Clone)]
struct CachedFrame {
    image: DynamicImage,
    hash: u64,
    source: &'static str,
}

/// Captures frames from a persistent PipeWire GStreamer stream when available,
/// falling back transparently to `org.freedesktop.portal.Screenshot`.
pub struct PortalScreenCapture {
    latest: Arc<RwLock<Option<CachedFrame>>>,
    last_returned_hash: AtomicU64,
}

impl PortalScreenCapture {
    pub fn new() -> Self {
        Self {
            latest: Arc::new(RwLock::new(None)),
            last_returned_hash: AtomicU64::new(0),
        }
    }

    /// Starts a background PipeWire frame reader using `gst-launch-1.0` + `pipewiresrc`
    /// when `gst-launch-1.0` and stream geometry are available.
    pub fn start_pipewire_stream(
        &self,
        pipewire_fd: OwnedFd,
        node_id: u32,
        width: u32,
        height: u32,
    ) {
        if width == 0 || height == 0 {
            tracing::warn!("PipeWire stream missing dimensions; using portal screenshot fallback");
            return;
        }
        if !gst_pipewire_available() {
            tracing::info!(
                "gst-launch-1.0/pipewiresrc unavailable; using portal screenshot capture"
            );
            return;
        }

        let latest = Arc::clone(&self.latest);
        tokio::spawn(async move {
            if let Err(err) =
                run_gst_pipewire_reader(pipewire_fd, node_id, width, height, latest).await
            {
                tracing::warn!(error = %err, "PipeWire GStreamer stream stopped; falling back to portal screenshot");
            }
        });
    }

    /// Captures the full desktop as an encoded frame after optionally running an image transform
    /// (such as Set-of-Mark annotation) before encoding.
    pub async fn capture_with_overlay<F>(
        &self,
        region: Option<Rect>,
        format: ImageFormat,
        transform: F,
    ) -> Result<CapturedFrame, BackendError>
    where
        F: FnOnce(&DynamicImage) -> DynamicImage,
    {
        let frame = self.acquire_frame().await?;
        let base = match region {
            Some(r) => crop_image(&frame.image, r)?,
            None => frame.image,
        };
        let transformed = transform(&base);
        let changed = self.mark_changed(frame.hash);
        let width = transformed.width();
        let height = transformed.height();
        let (bytes, mime_type) = encode_image(&transformed, format)?;
        Ok(CapturedFrame {
            width,
            height,
            mime_type: mime_type.to_string(),
            bytes,
            changed,
            source: frame.source.to_string(),
        })
    }

    /// Returns a raw `DynamicImage` (optionally cropped) along with its desktop `(x, y)` offset.
    pub async fn capture_raw(
        &self,
        region: Option<Rect>,
    ) -> Result<(DynamicImage, i32, i32, u64), BackendError> {
        let frame = self.acquire_frame().await?;
        match region {
            Some(r) => {
                let cropped = crop_image(&frame.image, r)?;
                Ok((cropped, r.x.max(0), r.y.max(0), frame.hash))
            }
            None => Ok((frame.image, 0, 0, frame.hash)),
        }
    }

    /// Waits until consecutive frames remain unchanged for `stable_ms`, up to `timeout_ms`.
    pub async fn wait_for_ui_idle(
        &self,
        timeout_ms: u64,
        stable_ms: u64,
    ) -> Result<bool, BackendError> {
        let start = tokio::time::Instant::now();
        let timeout = tokio::time::Duration::from_millis(timeout_ms.clamp(100, 30_000));
        let stable_needed = tokio::time::Duration::from_millis(stable_ms.clamp(100, 5_000));

        let mut last_hash = self.acquire_frame().await?.hash;
        let mut unchanged_since = tokio::time::Instant::now();

        loop {
            if unchanged_since.elapsed() >= stable_needed {
                return Ok(true);
            }
            if start.elapsed() >= timeout {
                return Ok(false);
            }
            tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
            let current_hash = self.acquire_frame().await?.hash;
            if current_hash != last_hash {
                last_hash = current_hash;
                unchanged_since = tokio::time::Instant::now();
            }
        }
    }

    async fn acquire_frame(&self) -> Result<CachedFrame, BackendError> {
        if let Some(frame) = self.latest.read().await.clone()
            && frame.source == "pipewire-stream"
        {
            return Ok(frame);
        }

        // Fallback: XDG Screenshot portal (non-interactive).
        let response = Screenshot::request()
            .interactive(false)
            .modal(false)
            .send()
            .await
            .map_err(|e| {
                BackendError::Unavailable(format!("Screenshot portal request failed: {e}"))
            })?
            .response()
            .map_err(|e| {
                BackendError::PermissionDenied(format!("Screenshot portal denied: {e}"))
            })?;

        let path = file_uri_to_path(response.uri().as_str())?;

        let img = tokio::task::spawn_blocking(move || {
            let loaded = image::open(&path).map_err(|e| {
                BackendError::Internal(format!("decoding screenshot {}: {e}", path.display()))
            })?;
            let _ = std::fs::remove_file(&path);
            Ok::<DynamicImage, BackendError>(loaded)
        })
        .await
        .map_err(|e| BackendError::Internal(format!("screenshot decode task panicked: {e}")))??;

        let rgba = img.to_rgba8();
        let hash = fast_frame_hash(rgba.as_raw(), img.width(), img.height());
        let frame = CachedFrame {
            image: img,
            hash,
            source: "xdg-portal-screenshot",
        };
        *self.latest.write().await = Some(frame.clone());
        Ok(frame)
    }

    fn mark_changed(&self, new_hash: u64) -> bool {
        let prev = self.last_returned_hash.swap(new_hash, Ordering::Relaxed);
        prev != new_hash
    }
}

impl ScreenCapture for PortalScreenCapture {
    fn capture_full(&self, format: ImageFormat) -> BoxFuture<'_, CapturedFrame> {
        Box::pin(async move {
            let frame = self.acquire_frame().await?;
            let changed = self.mark_changed(frame.hash);
            let width = frame.image.width();
            let height = frame.image.height();
            let (bytes, mime_type) = encode_image(&frame.image, format)?;

            Ok(CapturedFrame {
                width,
                height,
                mime_type: mime_type.to_string(),
                bytes,
                changed,
                source: frame.source.to_string(),
            })
        })
    }

    fn capture_region(&self, region: Rect, format: ImageFormat) -> BoxFuture<'_, CapturedFrame> {
        Box::pin(async move {
            let frame = self.acquire_frame().await?;
            let cropped = crop_image(&frame.image, region)?;
            let changed = self.mark_changed(frame.hash);
            let width = cropped.width();
            let height = cropped.height();
            let (bytes, mime_type) = encode_image(&cropped, format)?;

            Ok(CapturedFrame {
                width,
                height,
                mime_type: mime_type.to_string(),
                bytes,
                changed,
                source: frame.source.to_string(),
            })
        })
    }
}

fn gst_pipewire_available() -> bool {
    std::process::Command::new("sh")
        .args(["-c", "command -v gst-launch-1.0 >/dev/null 2>&1 && gst-inspect-1.0 pipewiresrc >/dev/null 2>&1"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

async fn run_gst_pipewire_reader(
    pipewire_fd: OwnedFd,
    node_id: u32,
    width: u32,
    height: u32,
    latest: Arc<RwLock<Option<CachedFrame>>>,
) -> Result<(), BackendError> {
    let raw_fd = pipewire_fd.as_raw_fd();
    // Clear FD_CLOEXEC so gst-launch-1.0 inherits the PipeWire remote FD.
    clear_cloexec(raw_fd)?;

    let caps = format!("video/x-raw,format=RGBA,width={width},height={height}");
    let mut child = Command::new("gst-launch-1.0")
        .args([
            "-q",
            "pipewiresrc",
            &format!("fd={raw_fd}"),
            &format!("path={node_id}"),
            "do-timestamp=true",
            "!",
            "videoconvert",
            "!",
            &caps,
            "!",
            "fdsink",
            "fd=1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| BackendError::Unavailable(format!("spawning gst-launch-1.0: {e}")))?;

    // Parent can close its duplicate once child has spawned.
    drop(pipewire_fd);

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| BackendError::Internal("gst-launch-1.0 missing stdout pipe".into()))?;

    let frame_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| BackendError::Internal("frame dimensions overflow".into()))?;

    let mut buf = vec![0u8; frame_len];
    loop {
        if let Err(err) = stdout.read_exact(&mut buf).await {
            let _ = child.kill().await;
            return Err(BackendError::Unavailable(format!(
                "PipeWire stream EOF: {err}"
            )));
        }
        let hash = fast_frame_hash(&buf, width, height);
        if let Some(rgba) = RgbaImage::from_raw(width, height, buf.clone()) {
            *latest.write().await = Some(CachedFrame {
                image: DynamicImage::ImageRgba8(rgba),
                hash,
                source: "pipewire-stream",
            });
        }
    }
}

fn clear_cloexec(fd: i32) -> Result<(), BackendError> {
    const F_GETFD: i32 = 1;
    const F_SETFD: i32 = 2;
    const FD_CLOEXEC: i32 = 1;
    // SAFETY: fcntl on an open OwnedFd to clear FD_CLOEXEC before child spawn.
    unsafe {
        let flags = libc_fcntl(fd, F_GETFD);
        if flags < 0 {
            return Err(BackendError::Internal("fcntl(F_GETFD) failed".into()));
        }
        if libc_fcntl(fd, F_SETFD, flags & !FD_CLOEXEC) < 0 {
            return Err(BackendError::Internal("fcntl(F_SETFD) failed".into()));
        }
    }
    Ok(())
}

unsafe extern "C" {
    #[link_name = "fcntl"]
    fn libc_fcntl(fd: i32, cmd: i32, ...) -> i32;
}

fn file_uri_to_path(uri: &str) -> Result<std::path::PathBuf, BackendError> {
    let raw = uri
        .strip_prefix("file://")
        .ok_or_else(|| BackendError::Internal(format!("expected file:// URI, got {uri}")))?;
    let mut decoded = Vec::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            decoded.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    let s = String::from_utf8(decoded)
        .map_err(|e| BackendError::Internal(format!("invalid UTF-8 in screenshot URI: {e}")))?;
    Ok(std::path::PathBuf::from(s))
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_percent_encoded_file_uris() {
        let p = file_uri_to_path("file:///home/rafi/Pictures/My%20Shot%231.png").unwrap();
        assert_eq!(
            p,
            std::path::PathBuf::from("/home/rafi/Pictures/My Shot#1.png")
        );
        assert!(file_uri_to_path("https://example.com/a.png").is_err());
    }
}
