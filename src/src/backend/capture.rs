use std::{
    os::fd::{AsRawFd, OwnedFd},
    process::Stdio,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use ashpd::desktop::screenshot::Screenshot;
use image::{DynamicImage, RgbImage};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::Command,
    sync::{Mutex, RwLock},
    task::AbortHandle,
};

use crate::{
    backend::traits::{BackendError, BoxFuture, CapturedFrame, ImageFormat, Rect, ScreenCapture},
    perception::image_codec::{
        crop_image, encode_image, encode_image_with_quality, fast_frame_hash,
    },
};

#[derive(Clone)]
struct CachedFrame {
    image: Arc<DynamicImage>,
    hash: u64,
    source: &'static str,
}

/// Captures frames from a persistent PipeWire GStreamer (`pnmenc`) stream when available,
/// falling back transparently to `org.freedesktop.portal.Screenshot`.
pub struct PortalScreenCapture {
    latest: Arc<RwLock<Option<CachedFrame>>>,
    stream_alive: Arc<AtomicBool>,
    last_returned_hash: AtomicU64,
    stream_task: Mutex<Option<AbortHandle>>,
}

impl Drop for PortalScreenCapture {
    fn drop(&mut self) {
        self.stream_alive.store(false, Ordering::Relaxed);
        if let Ok(mut guard) = self.stream_task.try_lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}

impl PortalScreenCapture {
    pub fn new() -> Self {
        Self {
            latest: Arc::new(RwLock::new(None)),
            stream_alive: Arc::new(AtomicBool::new(false)),
            last_returned_hash: AtomicU64::new(0),
            stream_task: Mutex::new(None),
        }
    }

    /// Starts a background PipeWire frame reader using `gst-launch-1.0` + `pipewiresrc` + `pnmenc`
    /// so physical dimensions and monitor changes are handled dynamically without orphaned processes.
    pub async fn start_pipewire_stream(&self, pipewire_fd: OwnedFd, node_id: u32) {
        let caps = tokio::task::spawn_blocking(gst_pipewire_caps)
            .await
            .unwrap_or_default();
        if !caps.can_stream {
            tracing::info!(
                "gst-launch-1.0/pipewiresrc/pnmenc unavailable; using portal screenshot capture"
            );
            return;
        }

        let mut task_guard = self.stream_task.lock().await;
        if let Some(prev) = task_guard.take() {
            prev.abort();
        }

        self.stream_alive.store(true, Ordering::Relaxed);
        let latest = Arc::clone(&self.latest);
        let alive = Arc::clone(&self.stream_alive);
        let use_videorate = caps.has_videorate;
        let handle = tokio::spawn(async move {
            let res =
                run_gst_pipewire_reader(pipewire_fd, node_id, Arc::clone(&latest), use_videorate)
                    .await;
            alive.store(false, Ordering::Relaxed);
            // Clear stale PipeWire frame so subsequent captures fall back cleanly to portal screenshot.
            let mut guard = latest.write().await;
            if guard
                .as_ref()
                .is_some_and(|f| f.source == "pipewire-stream")
            {
                *guard = None;
            }
            if let Err(err) = res {
                tracing::warn!(error = %err, "PipeWire GStreamer stream stopped; falling back to portal screenshot");
            }
        });
        *task_guard = Some(handle.abort_handle());
    }

    /// Returns the latest captured frame's physical `(width, height)`, if available.
    pub async fn latest_physical_size(&self) -> Option<(u32, u32)> {
        self.latest
            .read()
            .await
            .as_ref()
            .map(|f| (f.image.width(), f.image.height()))
    }

    /// Captures the full desktop as an encoded frame after optionally running an image transform
    /// (such as Set-of-Mark annotation) before encoding.
    pub async fn capture_with_overlay<F>(
        &self,
        region: Option<Rect>,
        format: ImageFormat,
        jpeg_quality: u8,
        transform: F,
    ) -> Result<(CapturedFrame, u32, u32), BackendError>
    where
        F: FnOnce(&DynamicImage) -> DynamicImage + Send + 'static,
    {
        let frame = self.acquire_frame().await?;
        let changed = self.mark_changed(frame.hash);
        let source = frame.source.to_string();
        let desktop_w = frame.image.width();
        let desktop_h = frame.image.height();
        let (width, height, bytes, mime_type) = tokio::task::spawn_blocking(move || {
            let transformed = match region {
                Some(r) => {
                    let cropped = crop_image(&frame.image, r)?;
                    transform(&cropped)
                }
                None => transform(&frame.image),
            };
            let width = transformed.width();
            let height = transformed.height();
            let (bytes, mime_type) = encode_image_with_quality(&transformed, format, jpeg_quality)?;
            Ok::<(u32, u32, Vec<u8>, &'static str), BackendError>((width, height, bytes, mime_type))
        })
        .await
        .map_err(|e| BackendError::Internal(format!("image encode task panicked: {e}")))??;

        Ok((
            CapturedFrame {
                width,
                height,
                mime_type: mime_type.to_string(),
                bytes,
                changed,
                source,
            },
            desktop_w,
            desktop_h,
        ))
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
            None => Ok(((*frame.image).clone(), 0, 0, frame.hash)),
        }
    }

    /// Returns the hash of the most recently acquired frame without cloning image pixels when streaming.
    pub async fn capture_frame_hash(&self) -> Result<u64, BackendError> {
        if self.stream_alive.load(Ordering::Relaxed)
            && let Some(frame) = self.latest.read().await.as_ref()
            && frame.source == "pipewire-stream"
        {
            return Ok(frame.hash);
        }
        Ok(self.acquire_frame().await?.hash)
    }

    /// Returns the hash of the last frame returned to the MCP client (`0` if none yet).
    pub fn last_returned_hash(&self) -> u64 {
        self.last_returned_hash.load(Ordering::Relaxed)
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

        let initial = self.acquire_frame().await?;
        let mut last_hash = initial.hash;
        let mut unchanged_since = tokio::time::Instant::now();

        loop {
            if unchanged_since.elapsed() >= stable_needed {
                return Ok(true);
            }
            if start.elapsed() >= timeout {
                return Ok(false);
            }
            let is_streaming = self.stream_alive.load(Ordering::Relaxed)
                && self
                    .latest
                    .read()
                    .await
                    .as_ref()
                    .is_some_and(|f| f.source == "pipewire-stream");
            let poll_ms = if is_streaming { 100 } else { 600 };
            tokio::time::sleep(tokio::time::Duration::from_millis(poll_ms)).await;
            let current_hash = self.capture_frame_hash().await?;
            if current_hash != last_hash {
                last_hash = current_hash;
                unchanged_since = tokio::time::Instant::now();
            }
        }
    }

    async fn acquire_frame(&self) -> Result<CachedFrame, BackendError> {
        if self.stream_alive.load(Ordering::Relaxed)
            && let Some(frame) = self.latest.read().await.clone()
            && frame.source == "pipewire-stream"
        {
            return Ok(frame);
        }

        // Fallback: XDG Screenshot portal (non-interactive, bounded by timeout).
        let response = tokio::time::timeout(
            Duration::from_secs(6),
            Screenshot::request().interactive(false).modal(false).send(),
        )
        .await
        .map_err(|_| BackendError::Unavailable("Screenshot portal request timed out".into()))?
        .map_err(|e| BackendError::Unavailable(format!("Screenshot portal request failed: {e}")))?
        .response()
        .map_err(|e| BackendError::PermissionDenied(format!("Screenshot portal denied: {e}")))?;

        let path = file_uri_to_path(response.uri().as_str())?;

        let (img, hash) = tokio::task::spawn_blocking(move || {
            let loaded = image::open(&path).map_err(|e| {
                BackendError::Internal(format!("decoding screenshot {}: {e}", path.display()))
            })?;
            let _ = std::fs::remove_file(&path);
            let rgba = loaded.to_rgba8();
            let hash = fast_frame_hash(rgba.as_raw(), loaded.width(), loaded.height());
            Ok::<(DynamicImage, u64), BackendError>((loaded, hash))
        })
        .await
        .map_err(|e| BackendError::Internal(format!("screenshot decode task panicked: {e}")))??;

        let frame = CachedFrame {
            image: Arc::new(img),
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
            let source = frame.source.to_string();
            let (width, height, bytes, mime_type) = tokio::task::spawn_blocking(move || {
                let width = frame.image.width();
                let height = frame.image.height();
                let (bytes, mime_type) = encode_image(&frame.image, format)?;
                Ok::<(u32, u32, Vec<u8>, &'static str), BackendError>((
                    width, height, bytes, mime_type,
                ))
            })
            .await
            .map_err(|e| BackendError::Internal(format!("image encode task panicked: {e}")))??;

            Ok(CapturedFrame {
                width,
                height,
                mime_type: mime_type.to_string(),
                bytes,
                changed,
                source,
            })
        })
    }

    fn capture_region(&self, region: Rect, format: ImageFormat) -> BoxFuture<'_, CapturedFrame> {
        Box::pin(async move {
            let frame = self.acquire_frame().await?;
            let changed = self.mark_changed(frame.hash);
            let source = frame.source.to_string();
            let (width, height, bytes, mime_type) = tokio::task::spawn_blocking(move || {
                let cropped = crop_image(&frame.image, region)?;
                let width = cropped.width();
                let height = cropped.height();
                let (bytes, mime_type) = encode_image(&cropped, format)?;
                Ok::<(u32, u32, Vec<u8>, &'static str), BackendError>((
                    width, height, bytes, mime_type,
                ))
            })
            .await
            .map_err(|e| BackendError::Internal(format!("image encode task panicked: {e}")))??;

            Ok(CapturedFrame {
                width,
                height,
                mime_type: mime_type.to_string(),
                bytes,
                changed,
                source,
            })
        })
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct GstPipewireCaps {
    can_stream: bool,
    has_videorate: bool,
}

fn gst_pipewire_caps() -> GstPipewireCaps {
    static CAPS: OnceLock<GstPipewireCaps> = OnceLock::new();
    *CAPS.get_or_init(|| {
        let has_launch = std::process::Command::new("gst-launch-1.0")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let has_pw = std::process::Command::new("gst-inspect-1.0")
            .arg("pipewiresrc")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let has_pnm = std::process::Command::new("gst-inspect-1.0")
            .arg("pnmenc")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let has_videorate = std::process::Command::new("gst-inspect-1.0")
            .arg("videorate")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        GstPipewireCaps {
            can_stream: has_launch && has_pw && has_pnm,
            has_videorate,
        }
    })
}

async fn run_gst_pipewire_reader(
    pipewire_fd: OwnedFd,
    node_id: u32,
    latest: Arc<RwLock<Option<CachedFrame>>>,
    use_videorate: bool,
) -> Result<(), BackendError> {
    let raw_fd = pipewire_fd.as_raw_fd();
    let fd_arg = format!("fd={raw_fd}");
    let path_arg = format!("path={node_id}");

    let mut args = vec![
        "-q",
        "pipewiresrc",
        fd_arg.as_str(),
        path_arg.as_str(),
        "do-timestamp=true",
        "!",
    ];
    if use_videorate {
        args.extend(["videorate", "drop-only=true", "max-rate=10", "!"]);
    }
    args.extend([
        "videoconvert",
        "!",
        "video/x-raw,format=RGB",
        "!",
        "pnmenc",
        "!",
        "fdsink",
        "fd=1",
    ]);

    let mut cmd = Command::new("gst-launch-1.0");
    cmd.args(args)
        .kill_on_drop(true)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: clears FD_CLOEXEC strictly inside the forked child before exec, avoiding FD leaks in parent.
    unsafe {
        cmd.pre_exec(move || clear_cloexec_raw(raw_fd).map_err(std::io::Error::other));
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| BackendError::Unavailable(format!("spawning gst-launch-1.0: {e}")))?;

    // Parent closes its duplicate once child has spawned.
    drop(pipewire_fd);

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| BackendError::Internal("gst-launch-1.0 missing stdout pipe".into()))?;
    let mut reader = BufReader::new(stdout);

    loop {
        match read_ppm_frame(&mut reader).await {
            Ok((width, height, rgb)) => {
                let hash = fast_frame_hash(&rgb, width, height);
                if let Some(img) = RgbImage::from_raw(width, height, rgb) {
                    *latest.write().await = Some(CachedFrame {
                        image: Arc::new(DynamicImage::ImageRgb8(img)),
                        hash,
                        source: "pipewire-stream",
                    });
                }
            }
            Err(err) => {
                let _ = child.kill().await;
                return Err(err);
            }
        }
    }
}

/// Parses a binary P6 PPM frame from an async buffered reader.
pub async fn read_ppm_frame<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> Result<(u32, u32, Vec<u8>), BackendError> {
    let mut tokens = Vec::with_capacity(4);
    let mut line = String::new();

    while tokens.len() < 4 {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| BackendError::Unavailable(format!("PipeWire PPM read: {e}")))?;
        if n == 0 {
            return Err(BackendError::Unavailable("PipeWire stream EOF".into()));
        }
        let clean = line.split('#').next().unwrap_or("");
        for tok in clean.split_whitespace() {
            tokens.push(tok.to_string());
        }
    }

    if tokens[0] != "P6" {
        return Err(BackendError::Internal(format!(
            "expected P6 PPM header, got '{}'",
            tokens[0]
        )));
    }
    let width: u32 = tokens[1]
        .parse()
        .map_err(|e| BackendError::Internal(format!("invalid PPM width: {e}")))?;
    let height: u32 = tokens[2]
        .parse()
        .map_err(|e| BackendError::Internal(format!("invalid PPM height: {e}")))?;
    let maxval: u32 = tokens[3]
        .parse()
        .map_err(|e| BackendError::Internal(format!("invalid PPM maxval: {e}")))?;
    if maxval != 255 || width == 0 || height == 0 || width > 16_384 || height > 16_384 {
        return Err(BackendError::Internal(format!(
            "unsupported PPM parameters {width}x{height} max={maxval}"
        )));
    }

    let payload_len = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(3))
        .filter(|&bytes| bytes <= 256 * 1024 * 1024)
        .ok_or_else(|| BackendError::Internal("PPM frame dimensions exceed safety cap".into()))?;
    let mut rgb = vec![0u8; payload_len];
    reader
        .read_exact(&mut rgb)
        .await
        .map_err(|e| BackendError::Unavailable(format!("PipeWire PPM payload EOF: {e}")))?;
    Ok((width, height, rgb))
}

fn clear_cloexec_raw(fd: i32) -> Result<(), &'static str> {
    const F_GETFD: i32 = 1;
    const F_SETFD: i32 = 2;
    const FD_CLOEXEC: i32 = 1;
    // SAFETY: async-signal-safe fcntl on an inherited OwnedFd inside pre_exec before exec.
    unsafe {
        let flags = libc_fcntl(fd, F_GETFD);
        if flags < 0 {
            return Err("fcntl(F_GETFD) failed");
        }
        if libc_fcntl(fd, F_SETFD, flags & !FD_CLOEXEC) < 0 {
            return Err("fcntl(F_SETFD) failed");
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

    #[tokio::test]
    async fn parses_binary_p6_ppm_frames() {
        let mut payload = b"P6\n# gstreamer\n2 2\n255\n".to_vec();
        payload.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
        let mut reader = BufReader::new(&payload[..]);
        let (w, h, rgb) = read_ppm_frame(&mut reader).await.unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(rgb.len(), 12);
    }
}
