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

/// Draws numbered Set-of-Mark bounding boxes and badges onto a cloned image.
pub fn render_som_overlay(img: &DynamicImage, elements: &[UiElement]) -> DynamicImage {
    let mut canvas = img.to_rgba8();
    let max_w = canvas.width() as i32;
    let max_h = canvas.height() as i32;
    if max_w == 0 || max_h == 0 {
        return DynamicImage::ImageRgba8(canvas);
    }

    for (idx, el) in elements.iter().enumerate() {
        let color = PALETTE[idx % PALETTE.len()];
        let x0 = el.bounds.x.clamp(0, max_w - 1);
        let y0 = el.bounds.y.clamp(0, max_h - 1);
        let x1 = (el.bounds.x + el.bounds.width as i32).clamp(x0, max_w - 1);
        let y1 = (el.bounds.y + el.bounds.height as i32).clamp(y0, max_h - 1);

        draw_rect_border(&mut canvas, x0, y0, x1, y1, 2, color);

        let label = el.som_index.to_string();
        draw_badge(&mut canvas, x0, y0, &label, color);
    }

    DynamicImage::ImageRgba8(canvas)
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
}
