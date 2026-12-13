use std::io::Cursor;

use image::{
    DynamicImage, ImageEncoder, codecs::jpeg::JpegEncoder, codecs::png::PngEncoder,
    codecs::webp::WebPEncoder,
};

use crate::backend::traits::{BackendError, ImageFormat, Rect};

const DEFAULT_JPEG_QUALITY: u8 = 82;

/// Crops a `DynamicImage` to `region`, clamping safely to image boundaries.
pub fn crop_image(img: &DynamicImage, region: Rect) -> Result<DynamicImage, BackendError> {
    if region.width == 0 || region.height == 0 {
        return Err(BackendError::InvalidTarget(
            "crop region width and height must be > 0".into(),
        ));
    }
    let img_w = img.width();
    let img_h = img.height();
    if img_w == 0 || img_h == 0 {
        return Err(BackendError::Internal("captured image is empty".into()));
    }

    let x = region.x.max(0) as u32;
    let y = region.y.max(0) as u32;
    if x >= img_w || y >= img_h {
        return Err(BackendError::InvalidTarget(format!(
            "crop origin ({x}, {y}) is outside image bounds ({img_w}x{img_h})"
        )));
    }

    let right = (i64::from(region.x) + i64::from(region.width)).clamp(0, i64::from(img_w)) as u32;
    let bottom = (i64::from(region.y) + i64::from(region.height)).clamp(0, i64::from(img_h)) as u32;
    let w = right.saturating_sub(x);
    let h = bottom.saturating_sub(y);
    if w == 0 || h == 0 {
        return Err(BackendError::InvalidTarget(
            "clamped crop region has zero area".into(),
        ));
    }

    Ok(img.crop_imm(x, y, w, h))
}

/// Nearest-neighbor integer upscaling (`1..=4`) for crisp pixel-level UI zoom inspection.
pub fn upscale_nearest(img: &DynamicImage, scale: u8) -> DynamicImage {
    let factor = u32::from(scale.clamp(1, 4));
    if factor <= 1 {
        return img.clone();
    }
    img.resize_exact(
        img.width().saturating_mul(factor),
        img.height().saturating_mul(factor),
        image::imageops::FilterType::Nearest,
    )
}

/// Downscales an image proportionally so its width does not exceed `max_width` (for token savings),
/// returning the resized image and the coordinate scale ratio (`new_width / orig_width`).
pub fn downscale_to_max_width(img: &DynamicImage, max_width: u32) -> (DynamicImage, f64) {
    let orig_w = img.width();
    let orig_h = img.height();
    if max_width == 0 || orig_w <= max_width || orig_w == 0 || orig_h == 0 {
        return (img.clone(), 1.0);
    }
    let ratio = f64::from(max_width) / f64::from(orig_w);
    let new_h = ((f64::from(orig_h) * ratio).round() as u32).max(1);
    let resized = img.resize_exact(max_width, new_h, image::imageops::FilterType::Triangle);
    let actual_w = resized.width();
    (resized, f64::from(actual_w) / f64::from(orig_w))
}

/// Encodes a `DynamicImage` into JPEG, PNG, or lossless WebP bytes with default JPEG quality.
pub fn encode_image(
    img: &DynamicImage,
    format: ImageFormat,
) -> Result<(Vec<u8>, &'static str), BackendError> {
    encode_image_with_quality(img, format, DEFAULT_JPEG_QUALITY)
}

/// Encodes a `DynamicImage` into JPEG (using `jpeg_quality` 1..=100), PNG, or lossless WebP bytes.
pub fn encode_image_with_quality(
    img: &DynamicImage,
    format: ImageFormat,
    jpeg_quality: u8,
) -> Result<(Vec<u8>, &'static str), BackendError> {
    let mut out = Vec::new();
    match format {
        ImageFormat::Jpeg => {
            let rgb = img.to_rgb8();
            let encoder = JpegEncoder::new_with_quality(&mut out, jpeg_quality.clamp(1, 100));
            encoder
                .write_image(
                    rgb.as_raw(),
                    rgb.width(),
                    rgb.height(),
                    image::ExtendedColorType::Rgb8,
                )
                .map_err(|e| BackendError::Internal(format!("jpeg encode: {e}")))?;
            Ok((out, "image/jpeg"))
        }
        ImageFormat::Png => {
            let rgba = img.to_rgba8();
            let encoder = PngEncoder::new(&mut out);
            encoder
                .write_image(
                    rgba.as_raw(),
                    rgba.width(),
                    rgba.height(),
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(|e| BackendError::Internal(format!("png encode: {e}")))?;
            Ok((out, "image/png"))
        }
        ImageFormat::Webp => {
            let rgba = img.to_rgba8();
            let encoder = WebPEncoder::new_lossless(Cursor::new(&mut out));
            encoder
                .write_image(
                    rgba.as_raw(),
                    rgba.width(),
                    rgba.height(),
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(|e| BackendError::Internal(format!("webp encode: {e}")))?;
            Ok((out, "image/webp"))
        }
    }
}

/// Computes a fast strided FNV-1a hash over RGBA pixel samples for frame-diff detection.
pub fn fast_frame_hash(rgba: &[u8], width: u32, height: u32) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;

    let mut hash = FNV_OFFSET;
    for dim in [width, height] {
        for b in dim.to_le_bytes() {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(FNV_PRIME);
        }
    }

    // Sample every 31st byte (~3% of pixels) for sub-millisecond diff checks.
    for &byte in rgba.iter().step_by(31) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn sample_image(w: u32, h: u32) -> DynamicImage {
        let mut img = RgbaImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                img.put_pixel(x, y, Rgba([(x % 255) as u8, (y % 255) as u8, 128, 255]));
            }
        }
        DynamicImage::ImageRgba8(img)
    }

    #[test]
    fn crop_clamps_and_rejects_invalid_regions() {
        let img = sample_image(100, 80);

        let cropped = crop_image(
            &img,
            Rect {
                x: 80,
                y: 60,
                width: 50,
                height: 50,
            },
        )
        .unwrap();
        assert_eq!(cropped.width(), 20);
        assert_eq!(cropped.height(), 20);

        assert!(
            crop_image(
                &img,
                Rect {
                    x: 120,
                    y: 0,
                    width: 10,
                    height: 10
                }
            )
            .is_err()
        );
        assert!(
            crop_image(
                &img,
                Rect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 10
                }
            )
            .is_err()
        );
    }

    #[test]
    fn encodes_all_supported_formats() {
        let img = sample_image(32, 24);
        for (fmt, expected_mime) in [
            (ImageFormat::Jpeg, "image/jpeg"),
            (ImageFormat::Png, "image/png"),
            (ImageFormat::Webp, "image/webp"),
        ] {
            let (bytes, mime) = encode_image(&img, fmt).unwrap();
            assert_eq!(mime, expected_mime);
            assert!(!bytes.is_empty());
        }
    }

    #[test]
    fn frame_hash_detects_pixel_changes() {
        let img_a = sample_image(64, 64);
        let mut img_b = img_a.to_rgba8();
        img_b.put_pixel(31, 0, Rgba([255, 0, 0, 255]));

        let h1 = fast_frame_hash(img_a.to_rgba8().as_raw(), 64, 64);
        let h2 = fast_frame_hash(img_a.to_rgba8().as_raw(), 64, 64);
        let h3 = fast_frame_hash(img_b.as_raw(), 64, 64);

        assert_eq!(h1, h2);
        assert_ne!(h1, h3);
    }

    #[test]
    fn upscales_nearest_within_bounds() {
        let img = sample_image(10, 8);
        let zoomed = upscale_nearest(&img, 3);
        assert_eq!(zoomed.width(), 30);
        assert_eq!(zoomed.height(), 24);
        assert_eq!(upscale_nearest(&img, 9).width(), 40);
    }

    #[test]
    fn downscales_to_max_width_preserving_ratio() {
        let img = sample_image(1920, 1080);
        let (small, ratio) = downscale_to_max_width(&img, 960);
        assert_eq!(small.width(), 960);
        assert_eq!(small.height(), 540);
        assert!((ratio - 0.5).abs() < 1e-6);

        let (same, r_same) = downscale_to_max_width(&img, 0);
        assert_eq!(same.width(), 1920);
        assert!((r_same - 1.0).abs() < 1e-6);
    }

    #[test]
    fn negative_crop_origin_shrinks_dimensions_instead_of_shifting() {
        let img = sample_image(100, 100);
        let cropped = crop_image(
            &img,
            Rect {
                x: -20,
                y: -10,
                width: 50,
                height: 40,
            },
        )
        .unwrap();
        assert_eq!(cropped.width(), 30);
        assert_eq!(cropped.height(), 30);
    }
}
