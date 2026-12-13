use image::{DynamicImage, Rgba, RgbaImage};

use crate::perception::atspi_tree::UiElement;

const PALETTE: [Rgba<u8>; 4] = [
    Rgba([0, 210, 255, 255]),  // Cyan
    Rgba([255, 130, 0, 255]),  // Orange
    Rgba([80, 230, 100, 255]), // Lime
    Rgba([255, 70, 190, 255]), // Magenta
];

const TEXT_WHITE: Rgba<u8> = Rgba([255, 255, 255, 255]);
const BADGE_BG: Rgba<u8> = Rgba([20, 20, 24, 240]);

/// 3x5 bitmap font glyphs for digits `0`..`9` (row-major 3 bits wide).
const DIGITS_3X5: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111], // 0
    [0b010, 0b110, 0b010, 0b010, 0b111], // 1
    [0b111, 0b001, 0b111, 0b100, 0b111], // 2
    [0b111, 0b001, 0b111, 0b001, 0b111], // 3
    [0b101, 0b101, 0b111, 0b001, 0b001], // 4
    [0b111, 0b100, 0b111, 0b001, 0b111], // 5
    [0b111, 0b100, 0b111, 0b101, 0b111], // 6
    [0b111, 0b001, 0b001, 0b010, 0b010], // 7
    [0b111, 0b101, 0b111, 0b101, 0b111], // 8
    [0b111, 0b101, 0b111, 0b001, 0b111], // 9
];

/// Draws numbered Set-of-Mark bounding boxes and badges onto a cloned image (1:1 coordinates).
#[cfg(test)]
pub fn render_som_overlay(img: &DynamicImage, elements: &[UiElement]) -> DynamicImage {
    let mut canvas = img.to_rgba8();
    draw_som_on_canvas(&mut canvas, elements, 0, 0, 1.0);
    DynamicImage::ImageRgba8(canvas)
}

/// Renders optional Set-of-Mark bounding boxes and/or the pixel-coordinate ruler in a single
/// `RgbaImage` pass, scaling elements to match `origin_x/origin_y` and `coord_scale` cleanly.
pub fn render_overlays(
    img: &DynamicImage,
    som_elements: Option<&[UiElement]>,
    ruler: bool,
    origin_x: i32,
    origin_y: i32,
    coord_scale: f64,
    cursor_full_px: Option<(f64, f64)>,
) -> DynamicImage {
    let mut canvas = img.to_rgba8();
    if let Some(elements) = som_elements {
        draw_som_on_canvas(&mut canvas, elements, origin_x, origin_y, coord_scale);
    }
    if ruler {
        draw_ruler_on_canvas(&mut canvas, origin_x, origin_y, coord_scale, cursor_full_px);
    }
    DynamicImage::ImageRgba8(canvas)
}

fn draw_som_on_canvas(
    canvas: &mut RgbaImage,
    elements: &[UiElement],
    origin_x: i32,
    origin_y: i32,
    coord_scale: f64,
) {
    let max_w = canvas.width() as i32;
    let max_h = canvas.height() as i32;
    if max_w == 0 || max_h == 0 {
        return;
    }
    let s = if coord_scale > 0.0 { coord_scale } else { 1.0 };

    for (idx, el) in elements.iter().enumerate() {
        let rx0 = ((f64::from(el.bounds.x - origin_x)) * s).round() as i32;
        let ry0 = ((f64::from(el.bounds.y - origin_y)) * s).round() as i32;
        let rx1 = ((f64::from(el.bounds.x + el.bounds.width as i32 - origin_x)) * s).round() as i32;
        let ry1 =
            ((f64::from(el.bounds.y + el.bounds.height as i32 - origin_y)) * s).round() as i32;

        // Skip elements completely outside the cropped/visible region instead of clamping onto edges.
        if rx1 <= 0 || ry1 <= 0 || rx0 >= max_w || ry0 >= max_h {
            continue;
        }

        let color = PALETTE[idx % PALETTE.len()];
        let x0 = rx0.clamp(0, max_w - 1);
        let y0 = ry0.clamp(0, max_h - 1);
        let x1 = rx1.clamp(x0, max_w - 1);
        let y1 = ry1.clamp(y0, max_h - 1);

        draw_rect_border(canvas, x0, y0, x1, y1, 2, color);

        let label = el.som_index.to_string();
        draw_badge(canvas, x0, y0, &label, color);
    }
}

/// Draws a pixel-coordinate ruler grid, top/left coordinate labels, and an optional
/// live cursor crosshair onto an image (adapted from precision visual QA rulers).
pub fn render_ruler_overlay(
    img: &DynamicImage,
    origin_x: i32,
    origin_y: i32,
    coord_scale: f64,
    cursor_full_px: Option<(f64, f64)>,
) -> DynamicImage {
    let mut canvas = img.to_rgba8();
    draw_ruler_on_canvas(&mut canvas, origin_x, origin_y, coord_scale, cursor_full_px);
    DynamicImage::ImageRgba8(canvas)
}

fn draw_ruler_on_canvas(
    canvas: &mut RgbaImage,
    origin_x: i32,
    origin_y: i32,
    coord_scale: f64,
    cursor_full_px: Option<(f64, f64)>,
) {
    let w = canvas.width() as i32;
    let h = canvas.height() as i32;
    if w < 16 || h < 16 {
        return;
    }

    let s = if coord_scale > 0.0 { coord_scale } else { 1.0 };
    let desktop_w = (f64::from(w) / s).round() as i32;
    let major_step = if desktop_w <= 480 {
        50
    } else if desktop_w <= 1000 {
        100
    } else {
        200
    };
    let minor_step = (major_step / 2).max(10);

    // Subtle blended grid lines on major (200px) & minor (100px) steps + compact edge labels.
    let first_x = (origin_x + minor_step - 1).div_euclid(minor_step) * minor_step;
    let end_x = origin_x + desktop_w;
    for dx in (first_x..end_x).step_by(minor_step as usize) {
        let px = (f64::from(dx - origin_x) * s).round() as i32;
        if px <= 0 || px >= w {
            continue;
        }
        let is_major = dx.rem_euclid(major_step) == 0;
        let tick_len = if is_major { 10 } else { 6 };
        let line_alpha = if is_major { 75 } else { 32 };
        let line_step = if is_major { 2 } else { 4 };
        for y in (tick_len..h).step_by(line_step) {
            blend_pixel(canvas, px as u32, y as u32, Rgba([0, 210, 255, line_alpha]));
        }
        if px + 28 < w {
            let border = if is_major { PALETTE[0] } else { PALETTE[2] };
            draw_badge_compact(canvas, px + 2, 2, &dx.to_string(), border);
        }
        for y in 0..tick_len.min(h) {
            canvas.put_pixel(px as u32, y as u32, Rgba([255, 220, 60, 255]));
        }
    }

    let first_y = (origin_y + minor_step - 1).div_euclid(minor_step) * minor_step;
    let end_y = origin_y + (f64::from(h) / s).round() as i32;
    for dy in (first_y..end_y).step_by(minor_step as usize) {
        let py = (f64::from(dy - origin_y) * s).round() as i32;
        if py <= 0 || py >= h {
            continue;
        }
        let is_major = dy.rem_euclid(major_step) == 0;
        let tick_len = if is_major { 10 } else { 6 };
        let line_alpha = if is_major { 75 } else { 32 };
        let line_step = if is_major { 2 } else { 4 };
        for x in (tick_len..w).step_by(line_step) {
            blend_pixel(canvas, x as u32, py as u32, Rgba([0, 210, 255, line_alpha]));
        }
        if py + 14 < h {
            let border = if is_major { PALETTE[1] } else { PALETTE[2] };
            draw_badge_compact(canvas, 2, py + 2, &dy.to_string(), border);
        }
        for x in 0..tick_len.min(w) {
            canvas.put_pixel(x as u32, py as u32, Rgba([255, 220, 60, 255]));
        }
    }

    // Live cursor crosshair + coordinate badge if cursor lies within this view.
    if let Some((cx_full, cy_full)) = cursor_full_px {
        let lx = ((cx_full - f64::from(origin_x)) * s).round() as i32;
        let ly = ((cy_full - f64::from(origin_y)) * s).round() as i32;
        if lx >= 0 && lx < w && ly >= 0 && ly < h {
            let cross_col = Rgba([255, 60, 120, 255]);
            for d in -14..=14 {
                if (lx + d) >= 0 && (lx + d) < w {
                    canvas.put_pixel((lx + d) as u32, ly as u32, cross_col);
                }
                if (ly + d) >= 0 && (ly + d) < h {
                    canvas.put_pixel(lx as u32, (ly + d) as u32, cross_col);
                }
            }
            draw_rect_border(
                canvas,
                (lx - 4).max(0),
                (ly - 4).max(0),
                (lx + 4).min(w - 1),
                (ly + 4).min(h - 1),
                1,
                Rgba([255, 255, 255, 255]),
            );
            let bx = (lx + 10).min((w - 50).max(0));
            let by = (ly + 10).min((h - 16).max(0));
            let label = format!("{},{}", cx_full.round() as i32, cy_full.round() as i32);
            draw_badge_compact(canvas, bx, by, &label, cross_col);
        }
    }
}

fn blend_pixel(canvas: &mut RgbaImage, x: u32, y: u32, overlay: Rgba<u8>) {
    let dst = *canvas.get_pixel(x, y);
    let a = u16::from(overlay[3]);
    let inv = 255 - a;
    let r = ((u16::from(dst[0]) * inv + u16::from(overlay[0]) * a) / 255) as u8;
    let g = ((u16::from(dst[1]) * inv + u16::from(overlay[1]) * a) / 255) as u8;
    let b = ((u16::from(dst[2]) * inv + u16::from(overlay[2]) * a) / 255) as u8;
    canvas.put_pixel(x, y, Rgba([r, g, b, 255]));
}

/// Compact 1x-scaled badge supporting digits, `-`, and `,` for ruler ticks and cursor tags.
fn draw_badge_compact(canvas: &mut RgbaImage, x: i32, y: i32, text: &str, border: Rgba<u8>) {
    enum Glyph {
        Digit(usize),
        Comma,
        Minus,
    }
    let char_w = 3i32;
    let char_h = 5i32;
    let gap = 1i32;
    let pad = 2i32;
    let glyphs: Vec<Glyph> = text
        .bytes()
        .filter_map(|b| {
            if b.is_ascii_digit() {
                Some(Glyph::Digit((b - b'0') as usize))
            } else if b == b',' {
                Some(Glyph::Comma)
            } else if b == b'-' {
                Some(Glyph::Minus)
            } else {
                None
            }
        })
        .collect();
    if glyphs.is_empty() {
        return;
    }

    let text_w = glyphs.len() as i32 * char_w + (glyphs.len() as i32 - 1) * gap;
    let box_w = text_w + pad * 2;
    let box_h = char_h + pad * 2;
    let img_w = canvas.width() as i32;
    let img_h = canvas.height() as i32;
    if img_w < box_w || img_h < box_h {
        return;
    }
    let bx = x.clamp(0, img_w - box_w);
    let by = y.clamp(0, img_h - box_h);

    for dy in 0..box_h {
        for dx in 0..box_w {
            let is_edge = dx == 0 || dy == 0 || dx == box_w - 1 || dy == box_h - 1;
            canvas.put_pixel(
                (bx + dx) as u32,
                (by + dy) as u32,
                if is_edge { border } else { BADGE_BG },
            );
        }
    }

    for (idx, g) in glyphs.iter().enumerate() {
        let ox = bx + pad + idx as i32 * (char_w + gap);
        let oy = by + pad;
        match g {
            Glyph::Digit(d) => {
                let bits_rows = DIGITS_3X5[*d];
                for (row, &bits) in bits_rows.iter().enumerate() {
                    for col in 0..3 {
                        if (bits & (1 << (2 - col))) != 0 {
                            canvas.put_pixel(
                                (ox + col) as u32,
                                (oy + row as i32) as u32,
                                TEXT_WHITE,
                            );
                        }
                    }
                }
            }
            Glyph::Comma => {
                canvas.put_pixel((ox + 1) as u32, (oy + 3) as u32, TEXT_WHITE);
                canvas.put_pixel(ox as u32, (oy + 4) as u32, TEXT_WHITE);
            }
            Glyph::Minus => {
                for col in 0..3 {
                    canvas.put_pixel((ox + col) as u32, (oy + 2) as u32, TEXT_WHITE);
                }
            }
        }
    }
}

fn draw_rect_border(
    canvas: &mut RgbaImage,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    thickness: i32,
    color: Rgba<u8>,
) {
    let w = canvas.width() as i32;
    let h = canvas.height() as i32;
    for t in 0..thickness {
        let top = (y0 + t).clamp(0, h - 1) as u32;
        let bot = (y1 - t).clamp(0, h - 1) as u32;
        for x in x0.max(0)..=x1.min(w - 1) {
            canvas.put_pixel(x as u32, top, color);
            canvas.put_pixel(x as u32, bot, color);
        }
        let left = (x0 + t).clamp(0, w - 1) as u32;
        let right = (x1 - t).clamp(0, w - 1) as u32;
        for y in y0.max(0)..=y1.min(h - 1) {
            canvas.put_pixel(left, y as u32, color);
            canvas.put_pixel(right, y as u32, color);
        }
    }
}

fn draw_badge(canvas: &mut RgbaImage, anchor_x: i32, anchor_y: i32, text: &str, border: Rgba<u8>) {
    let scale = 2i32;
    let char_w = 3 * scale;
    let char_h = 5 * scale;
    let gap = scale;
    let pad = 3i32;

    let digits: Vec<usize> = text
        .bytes()
        .filter_map(|b| b.is_ascii_digit().then_some((b - b'0') as usize))
        .collect();
    if digits.is_empty() {
        return;
    }

    let text_w = digits.len() as i32 * char_w + (digits.len() as i32 - 1) * gap;
    let box_w = text_w + pad * 2;
    let box_h = char_h + pad * 2;

    let img_w = canvas.width() as i32;
    let img_h = canvas.height() as i32;
    if img_w < box_w || img_h < box_h {
        return;
    }

    let bx = anchor_x.clamp(0, img_w - box_w);
    let by = if anchor_y >= box_h {
        anchor_y - box_h
    } else {
        anchor_y.clamp(0, img_h - box_h)
    };

    for dy in 0..box_h {
        for dx in 0..box_w {
            let is_edge = dx == 0 || dy == 0 || dx == box_w - 1 || dy == box_h - 1;
            let px = (bx + dx) as u32;
            let py = (by + dy) as u32;
            canvas.put_pixel(px, py, if is_edge { border } else { BADGE_BG });
        }
    }

    for (idx, &d) in digits.iter().enumerate() {
        let ox = bx + pad + idx as i32 * (char_w + gap);
        let oy = by + pad;
        let glyph = DIGITS_3X5[d];
        for (row, &bits) in glyph.iter().enumerate() {
            for col in 0..3 {
                if (bits & (1 << (2 - col))) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = (ox + col * scale + sx) as u32;
                            let py = (oy + row as i32 * scale + sy) as u32;
                            canvas.put_pixel(px, py, TEXT_WHITE);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::traits::Rect;

    #[test]
    fn draws_som_boxes_within_bounds() {
        let base =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(200, 120, Rgba([30, 30, 30, 255])));
        let el = UiElement {
            id: "@e1".into(),
            som_index: 1,
            window_id: 1,
            role: "push button".into(),
            name: "Submit".into(),
            bounds: Rect {
                x: 40,
                y: 30,
                width: 90,
                height: 32,
            },
            focused: false,
            enabled: true,
            editable: false,
            is_password: false,
            bus_name: String::new(),
            object_path: String::new(),
        };

        let out = render_som_overlay(&base, &[el]);
        let rgba = out.to_rgba8();
        // Top border at (45, 30) should be cyan.
        assert_eq!(*rgba.get_pixel(45, 30), PALETTE[0]);
        // Untouched corner remains background.
        assert_eq!(*rgba.get_pixel(0, 0), Rgba([30, 30, 30, 255]));
    }

    #[test]
    fn draws_ruler_ticks_and_cursor_crosshair() {
        let base =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(300, 200, Rgba([20, 20, 20, 255])));
        let out = render_ruler_overlay(&base, 100, 50, 1.0, Some((250.0, 150.0)));
        let rgba = out.to_rgba8();
        // Cursor at (250, 150) with origin (100, 50) maps to local (150, 100).
        assert_eq!(*rgba.get_pixel(150, 100), Rgba([255, 60, 120, 255]));
        // Top ruler major tick at local x = 100 (desktop x = 200).
        assert_eq!(*rgba.get_pixel(100, 0), Rgba([255, 220, 60, 255]));

        // Downscaled (0.5x): 200px desktop coordinate lands at x=100 in rendered image.
        let down =
            DynamicImage::ImageRgba8(RgbaImage::from_pixel(400, 200, Rgba([20, 20, 20, 255])));
        let out_down = render_ruler_overlay(&down, 0, 0, 0.5, Some((400.0, 200.0)));
        let rgba_down = out_down.to_rgba8();
        assert_eq!(*rgba_down.get_pixel(200, 100), Rgba([255, 60, 120, 255]));
        assert_eq!(*rgba_down.get_pixel(100, 0), Rgba([255, 220, 60, 255]));
    }
}
