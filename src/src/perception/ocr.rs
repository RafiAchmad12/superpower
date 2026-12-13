use std::{process::Stdio, time::Duration};

use image::{DynamicImage, GrayImage, ImageEncoder, codecs::png::PngEncoder, imageops};
use serde::{Deserialize, Serialize};
use tokio::{io::AsyncWriteExt, process::Command};

use crate::backend::traits::{BackendError, Rect};

/// Configurable OCR parameters derived from `SafetyPolicy`.
#[derive(Debug, Clone)]
pub struct OcrOptions {
    pub lang: String,
    pub min_confidence: f32,
    pub timeout_ms: u64,
}

impl Default for OcrOptions {
    fn default() -> Self {
        Self {
            lang: "eng".to_string(),
            min_confidence: 20.0,
            timeout_ms: 10_000,
        }
    }
}

/// Text match located visually on screen via local OCR.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OcrMatch {
    pub text: String,
    pub confidence: f32,
    pub bounds: Rect,
    pub center_x: f64,
    pub center_y: f64,
}

#[derive(Debug, Clone)]
struct OcrWord {
    line_key: (i32, i32, i32, i32),
    text: String,
    confidence: f32,
    bounds: Rect,
}

/// Runs local Tesseract OCR on an image (or cropped region) with configurable options,
/// automatically upscaling small/dark UI regions and encoding 1-channel L8 PNG for speed.
pub async fn find_text_in_image_with_options(
    img: DynamicImage,
    query: &str,
    offset_x: i32,
    offset_y: i32,
    opts: &OcrOptions,
) -> Result<Vec<OcrMatch>, BackendError> {
    let q = query.trim();
    if q.is_empty() {
        return Err(BackendError::InvalidTarget(
            "find_text query cannot be empty".into(),
        ));
    }

    let (png_bytes, scale) = tokio::task::spawn_blocking(move || {
        let (prepared, scale) = preprocess_for_ui_ocr(&img);
        let bytes = encode_luma_png_bytes(&prepared)?;
        Ok::<(Vec<u8>, i32), BackendError>((bytes, scale))
    })
    .await
    .map_err(|e| BackendError::Internal(format!("OCR preprocess task panicked: {e}")))??;

    let tsv = run_tesseract_tsv(png_bytes, &opts.lang, opts.timeout_ms).await?;
    let words = parse_tesseract_tsv(&tsv, offset_x, offset_y, scale, opts.min_confidence);
    Ok(match_ocr_query(&words, q))
}

fn encode_luma_png_bytes(luma: &GrayImage) -> Result<Vec<u8>, BackendError> {
    let mut buf = Vec::new();
    PngEncoder::new(&mut buf)
        .write_image(
            luma.as_raw(),
            luma.width(),
            luma.height(),
            image::ExtendedColorType::L8,
        )
        .map_err(|e| BackendError::Internal(format!("encoding OCR PNG: {e}")))?;
    Ok(buf)
}

/// Converts dark UI panels (mean luma < 110) to dark-on-light and upscales small regions 2x,
/// returning `(prepared_gray_image, scale_factor)` as a single source of truth.
pub fn preprocess_for_ui_ocr(img: &DynamicImage) -> (GrayImage, i32) {
    let mut luma = img.to_luma8();
    let total: u64 = luma.pixels().step_by(7).map(|p| u64::from(p.0[0])).sum();
    let count = (luma.pixels().len() / 7).max(1) as u64;
    let avg_luma = total / count;

    if avg_luma < 110 {
        imageops::invert(&mut luma);
    }

    if img.width() < 1200 || img.height() < 800 {
        let resized = imageops::resize(
            &luma,
            luma.width().saturating_mul(2),
            luma.height().saturating_mul(2),
            imageops::FilterType::CatmullRom,
        );
        (resized, 2)
    } else {
        (luma, 1)
    }
}

async fn run_tesseract_tsv(
    png_bytes: Vec<u8>,
    lang: &str,
    timeout_ms: u64,
) -> Result<String, BackendError> {
    let lang = if lang.trim().is_empty() { "eng" } else { lang };
    let timeout = Duration::from_millis(timeout_ms.clamp(1_000, 60_000));

    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "-l", lang, "--psm", "11", "tsv"])
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            BackendError::Unavailable(format!(
                "tesseract OCR binary unavailable ({e}); install with `sudo apt install tesseract-ocr`"
            ))
        })?;

    let mut stdin = child.stdin.take();
    let output = tokio::time::timeout(timeout, async move {
        if let Some(mut s) = stdin.take() {
            s.write_all(&png_bytes)
                .await
                .map_err(|e| BackendError::Internal(format!("writing PNG to tesseract: {e}")))?;
            drop(s);
        }
        child
            .wait_with_output()
            .await
            .map_err(|e| BackendError::Internal(format!("waiting on tesseract: {e}")))
    })
    .await
    .map_err(|_| {
        BackendError::Internal(format!(
            "tesseract OCR timed out after {}ms",
            timeout.as_millis()
        ))
    })??;

    if !output.status.success() {
        let err_msg = String::from_utf8_lossy(&output.stderr);
        return Err(BackendError::Internal(format!(
            "tesseract failed: {}",
            err_msg.trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn parse_tesseract_tsv(
    tsv: &str,
    offset_x: i32,
    offset_y: i32,
    scale: i32,
    min_confidence: f32,
) -> Vec<OcrWord> {
    let mut words = Vec::new();
    let div = scale.max(1);

    for (idx, line) in tsv.lines().enumerate() {
        if idx == 0 {
            continue; // Header
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 12 {
            continue;
        }
        let level: i32 = cols[0].parse().unwrap_or(0);
        if level != 5 {
            continue;
        }
        let text = cols[11].trim();
        if text.is_empty() {
            continue;
        }
        let conf: f32 = cols[10].parse().unwrap_or(-1.0);
        if conf < min_confidence {
            continue;
        }

        let block_num: i32 = cols[2].parse().unwrap_or(0);
        let par_num: i32 = cols[3].parse().unwrap_or(0);
        let line_num: i32 = cols[4].parse().unwrap_or(0);
        let page_num: i32 = cols[1].parse().unwrap_or(0);

        let left: i32 = cols[6].parse().unwrap_or(0) / div + offset_x;
        let top: i32 = cols[7].parse().unwrap_or(0) / div + offset_y;
        let width: u32 = (cols[8].parse::<i32>().unwrap_or(0) / div).max(1) as u32;
        let height: u32 = (cols[9].parse::<i32>().unwrap_or(0) / div).max(1) as u32;

        words.push(OcrWord {
            line_key: (page_num, block_num, par_num, line_num),
            text: text.to_string(),
            confidence: conf,
            bounds: Rect {
                x: left,
                y: top,
                width,
                height,
            },
        });
    }
    words
}

fn match_ocr_query(words: &[OcrWord], query: &str) -> Vec<OcrMatch> {
    let q_lower = query.trim().to_lowercase();
    let mut matches = Vec::new();

    // 1. Check single-word substring matches.
    for w in words {
        if w.text.to_lowercase().contains(&q_lower) {
            matches.push(to_match(w.text.clone(), w.confidence, w.bounds));
        }
    }

    // 2. If query has multiple words (or no single-word hit), check contiguous same-line phrases.
    if q_lower.contains(char::is_whitespace) || matches.is_empty() {
        let mut idx = 0;
        while idx < words.len() {
            let line_key = words[idx].line_key;
            let mut end = idx + 1;
            while end < words.len() && words[end].line_key == line_key {
                end += 1;
            }
            let line_words = &words[idx..end];
            if line_words.len() > 1 {
                for start in 0..line_words.len() {
                    for stop in (start + 2)..=line_words.len() {
                        let phrase = line_words[start..stop]
                            .iter()
                            .map(|w| w.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" ");
                        if phrase.to_lowercase().contains(&q_lower) {
                            let union = union_rects(&line_words[start..stop]);
                            let avg_conf = line_words[start..stop]
                                .iter()
                                .map(|w| w.confidence)
                                .sum::<f32>()
                                / (stop - start) as f32;
                            matches.push(to_match(phrase, avg_conf, union));
                            break;
                        }
                    }
                }
            }
            idx = end;
        }
    }

    matches.sort_by(|a, b| {
        b.confidence
            .partial_cmp(&a.confidence)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    matches
}

fn union_rects(words: &[OcrWord]) -> Rect {
    let min_x = words.iter().map(|w| w.bounds.x).min().unwrap_or(0);
    let min_y = words.iter().map(|w| w.bounds.y).min().unwrap_or(0);
    let max_x = words
        .iter()
        .map(|w| w.bounds.x + w.bounds.width as i32)
        .max()
        .unwrap_or(min_x);
    let max_y = words
        .iter()
        .map(|w| w.bounds.y + w.bounds.height as i32)
        .max()
        .unwrap_or(min_y);
    Rect {
        x: min_x,
        y: min_y,
        width: (max_x - min_x).max(1) as u32,
        height: (max_y - min_y).max(1) as u32,
    }
}

fn to_match(text: String, confidence: f32, bounds: Rect) -> OcrMatch {
    OcrMatch {
        text,
        confidence,
        bounds,
        center_x: f64::from(bounds.x) + f64::from(bounds.width) / 2.0,
        center_y: f64::from(bounds.y) + f64::from(bounds.height) / 2.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn parses_tsv_and_matches_single_and_multi_word_queries() {
        let tsv = "\
level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext
1\t1\t0\t0\t0\t0\t0\t0\t800\t600\t-1\t
5\t1\t1\t1\t1\t1\t200\t100\t60\t24\t92.5\tAdd
5\t1\t1\t1\t1\t2\t270\t100\t100\t24\t90.0\tModifier
5\t1\t2\t1\t1\t1\t40\t40\t80\t20\t95.0\tRender
";
        let words = parse_tesseract_tsv(tsv, 10, 20, 2, 20.0);
        assert_eq!(words.len(), 3);

        let single = match_ocr_query(&words, "render");
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].bounds.x, 30); // 40/2 + 10
        assert_eq!(single[0].bounds.y, 40); // 40/2 + 20

        let phrase = match_ocr_query(&words, "add modifier");
        assert_eq!(phrase.len(), 1);
        assert_eq!(phrase[0].text, "Add Modifier");
        assert_eq!(phrase[0].bounds.width, 85); // (270+100)/2 - 200/2 = 185 - 100
    }

    #[test]
    fn preprocess_inverts_dark_themes_and_upscales_small_regions() {
        let dark =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(300, 200, Rgba([20, 20, 20, 255])));
        let (out, scale) = preprocess_for_ui_ocr(&dark);
        assert_eq!(scale, 2);
        assert_eq!(out.width(), 600);
        assert_eq!(out.height(), 400);
        // Dark pixel (20) inverted -> bright (~235).
        assert!(out.get_pixel(10, 10).0[0] > 200);
    }
}
