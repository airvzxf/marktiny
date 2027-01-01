//! `tiny-skia` vector primitives and `cosmic-text` glyph rasterization with Unicode highlights.

use cosmic_text::{Buffer, Color as CtColor, FontSystem, SwashCache};
use marktiny_core::{BreezePalette, Rgb, find_unicode_match_ranges};
use tiny_skia::{
    Color, FillRule, Paint, PathBuilder, Pixmap, PremultipliedColorU8, Rect, Stroke, Transform,
};

use crate::cache::INLINE_CODE_METADATA;
use crate::hit::RectF;

/// Converts an [`Rgb`] + alpha byte into a `tiny_skia::Color`.
#[must_use]
pub fn skia_color(rgb: Rgb, alpha: u8) -> Color {
    Color::from_rgba8(rgb.r, rgb.g, rgb.b, alpha)
}

/// Fills an axis-aligned rectangle clipped safely to `pixmap` bounds.
pub fn fill_rect(pixmap: &mut Pixmap, rect: RectF, rgb: Rgb, alpha: u8, clip: Option<RectF>) {
    let Some(clamped) = intersect_clip(rect, clip, pixmap.width() as f32, pixmap.height() as f32)
    else {
        return;
    };
    let Some(sk_rect) = Rect::from_xywh(clamped.x, clamped.y, clamped.w, clamped.h) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(skia_color(rgb, alpha));
    paint.anti_alias = false;
    pixmap.fill_rect(sk_rect, &paint, Transform::identity(), None);
}

/// Fills a rounded rectangle using `tiny-skia` vector path anti-aliasing.
pub fn fill_rounded_rect(pixmap: &mut Pixmap, rect: RectF, radius: f32, rgb: Rgb, alpha: u8) {
    if rect.w <= 0.5 || rect.h <= 0.5 {
        return;
    }
    let r = radius.clamp(0.0, (rect.w.min(rect.h)) * 0.5);
    let Some(path) = build_rounded_rect_path(rect, r) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(skia_color(rgb, alpha));
    paint.anti_alias = true;
    pixmap.fill_path(
        &path,
        &paint,
        FillRule::Winding,
        Transform::identity(),
        None,
    );
}

/// Strokes a rounded rectangle outline.
pub fn stroke_rounded_rect(
    pixmap: &mut Pixmap,
    rect: RectF,
    radius: f32,
    width: f32,
    rgb: Rgb,
    alpha: u8,
) {
    if rect.w <= 1.0 || rect.h <= 1.0 {
        return;
    }
    let r = radius.clamp(0.0, (rect.w.min(rect.h)) * 0.5);
    let Some(path) = build_rounded_rect_path(rect, r) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(skia_color(rgb, alpha));
    paint.anti_alias = true;
    let stroke = Stroke {
        width: width.max(1.0),
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

/// Draws a line segment with anti-aliased stroke.
#[allow(clippy::too_many_arguments)]
pub fn draw_line(
    pixmap: &mut Pixmap,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    width: f32,
    rgb: Rgb,
    alpha: u8,
) {
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
    let Some(path) = pb.finish() else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color(skia_color(rgb, alpha));
    paint.anti_alias = true;
    let stroke = Stroke {
        width: width.max(1.0),
        ..Stroke::default()
    };
    pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

/// Draws a vector task-list checkbox (`[ ]` or `[x]`).
pub fn draw_task_checkbox(
    pixmap: &mut Pixmap,
    rect: RectF,
    checked: bool,
    palette: &BreezePalette,
    scale: f32,
) {
    let radius = (3.0 * scale).clamp(1.5, 5.0);
    if checked {
        fill_rounded_rect(pixmap, rect, radius, palette.accent, 255);
        let mut pb = PathBuilder::new();
        pb.move_to(rect.x + rect.w * 0.22, rect.y + rect.h * 0.52);
        pb.line_to(rect.x + rect.w * 0.44, rect.y + rect.h * 0.74);
        pb.line_to(rect.x + rect.w * 0.78, rect.y + rect.h * 0.28);
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            let check_rgb = if palette.is_dark {
                Rgb::new(20, 22, 24)
            } else {
                Rgb::new(255, 255, 255)
            };
            paint.set_color(skia_color(check_rgb, 255));
            paint.anti_alias = true;
            let stroke = Stroke {
                width: (1.8 * scale).max(1.4),
                ..Stroke::default()
            };
            pixmap.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    } else {
        fill_rounded_rect(pixmap, rect, radius, palette.bg_code, 255);
        stroke_rounded_rect(
            pixmap,
            rect,
            radius,
            (1.3 * scale).max(1.0),
            palette.border,
            255,
        );
    }
}

/// Paints a shaped `cosmic_text::Buffer` at `(origin_x, origin_y)` inside `clip`,
/// including inline-code pill backgrounds and Unicode-safe search highlight boxes.
#[allow(clippy::too_many_arguments)]
pub fn draw_shaped_buffer(
    pixmap: &mut Pixmap,
    font_system: &mut FontSystem,
    swash_cache: &mut SwashCache,
    buffer: &mut Buffer,
    origin_x: f32,
    origin_y: f32,
    default_rgb: Rgb,
    palette: &BreezePalette,
    highlight_query: Option<&str>,
    is_active_match_block: bool,
    clip: RectF,
) {
    // 1. Pre-pass over visible layout runs: inline code pills + Unicode search highlights.
    for run in buffer.layout_runs() {
        let line_y_top = origin_y + run.line_top;
        let line_h = run.line_height;
        if line_y_top + line_h < clip.y || line_y_top > clip.y + clip.h {
            continue;
        }

        let mut code_span_x: Option<(f32, f32)> = None;
        for glyph in run.glyphs {
            if glyph.metadata == INLINE_CODE_METADATA {
                let gx0 = origin_x + glyph.x;
                let gx1 = gx0 + glyph.w;
                code_span_x = Some(match code_span_x {
                    Some((x0, x1)) => (x0.min(gx0), x1.max(gx1)),
                    None => (gx0, gx1),
                });
            } else if let Some((x0, x1)) = code_span_x.take() {
                fill_rect(
                    pixmap,
                    RectF::new(
                        x0 - 2.0,
                        line_y_top + 1.0,
                        (x1 - x0) + 4.0,
                        (line_h - 2.0).max(4.0),
                    ),
                    palette.bg_code,
                    235,
                    Some(clip),
                );
            }
        }
        if let Some((x0, x1)) = code_span_x.take() {
            fill_rect(
                pixmap,
                RectF::new(
                    x0 - 2.0,
                    line_y_top + 1.0,
                    (x1 - x0) + 4.0,
                    (line_h - 2.0).max(4.0),
                ),
                palette.bg_code,
                235,
                Some(clip),
            );
        }

        if let Some(query) = highlight_query {
            let match_ranges = find_unicode_match_ranges(run.text, query);
            for range in match_ranges {
                let mut bounds: Option<(f32, f32)> = None;
                for glyph in run.glyphs {
                    if glyph.end > range.start && glyph.start < range.end {
                        let gx0 = origin_x + glyph.x;
                        let gx1 = gx0 + glyph.w;
                        bounds = Some(match bounds {
                            Some((x0, x1)) => (x0.min(gx0), x1.max(gx1)),
                            None => (gx0, gx1),
                        });
                    }
                }
                if let Some((x0, x1)) = bounds {
                    let hl_rgb = if is_active_match_block {
                        palette.alert_warning
                    } else {
                        palette.accent
                    };
                    let hl_alpha = if is_active_match_block { 125 } else { 85 };
                    fill_rect(
                        pixmap,
                        RectF::new(x0 - 1.0, line_y_top, (x1 - x0) + 2.0, line_h),
                        hl_rgb,
                        hl_alpha,
                        Some(clip),
                    );
                }
            }
        }
    }

    // 2. Glyph & decoration rasterization pass via `SwashCache`.
    let clip_min_x = clip.x.floor() as i32;
    let clip_min_y = clip.y.floor() as i32;
    let clip_max_x = (clip.x + clip.w).ceil() as i32;
    let clip_max_y = (clip.y + clip.h).ceil() as i32;
    let pm_w = pixmap.width() as i32;
    let pm_h = pixmap.height() as i32;
    let ox = origin_x.round() as i32;
    let oy = origin_y.round() as i32;
    let pixels = pixmap.pixels_mut();

    let base_ct = CtColor::rgb(default_rgb.r, default_rgb.g, default_rgb.b);
    buffer.draw(
        font_system,
        swash_cache,
        base_ct,
        |gx, gy, gw, gh, color| {
            let a = color.a();
            if a == 0 || gw == 0 || gh == 0 {
                return;
            }
            let x0 = (ox + gx).max(clip_min_x).max(0);
            let y0 = (oy + gy).max(clip_min_y).max(0);
            let x1 = (ox + gx + gw as i32).min(clip_max_x).min(pm_w);
            let y1 = (oy + gy + gh as i32).min(clip_max_y).min(pm_h);
            if x0 >= x1 || y0 >= y1 {
                return;
            }

            let sr = u32::from(color.r());
            let sg = u32::from(color.g());
            let sb = u32::from(color.b());
            let sa = u32::from(a);
            let inv_a = 255 - sa;
            let stride = pm_w as usize;

            for py in y0..y1 {
                let row_start = (py as usize) * stride;
                for px in x0..x1 {
                    if let Some(dst) = pixels.get_mut(row_start + (px as usize)) {
                        let out_r = ((sr * sa + u32::from(dst.red()) * inv_a + 127) / 255) as u8;
                        let out_g = ((sg * sa + u32::from(dst.green()) * inv_a + 127) / 255) as u8;
                        let out_b = ((sb * sa + u32::from(dst.blue()) * inv_a + 127) / 255) as u8;
                        if let Some(pm) = PremultipliedColorU8::from_rgba(out_r, out_g, out_b, 255)
                        {
                            *dst = pm;
                        }
                    }
                }
            }
        },
    );
}

fn intersect_clip(rect: RectF, clip: Option<RectF>, max_w: f32, max_h: f32) -> Option<RectF> {
    let mut x0 = rect.x.max(0.0);
    let mut y0 = rect.y.max(0.0);
    let mut x1 = (rect.x + rect.w).min(max_w);
    let mut y1 = (rect.y + rect.h).min(max_h);
    if let Some(c) = clip {
        x0 = x0.max(c.x);
        y0 = y0.max(c.y);
        x1 = x1.min(c.x + c.w);
        y1 = y1.min(c.y + c.h);
    }
    if x1 - x0 <= 0.0 || y1 - y0 <= 0.0 {
        None
    } else {
        Some(RectF::new(x0, y0, x1 - x0, y1 - y0))
    }
}

fn build_rounded_rect_path(rect: RectF, r: f32) -> Option<tiny_skia::Path> {
    if r <= 0.25 {
        let sk_rect = Rect::from_xywh(rect.x, rect.y, rect.w, rect.h)?;
        return Some(PathBuilder::from_rect(sk_rect));
    }
    let x0 = rect.x;
    let y0 = rect.y;
    let x1 = rect.x + rect.w;
    let y1 = rect.y + rect.h;
    let mut pb = PathBuilder::new();
    pb.move_to(x0 + r, y0);
    pb.line_to(x1 - r, y0);
    pb.quad_to(x1, y0, x1, y0 + r);
    pb.line_to(x1, y1 - r);
    pb.quad_to(x1, y1, x1 - r, y1);
    pb.line_to(x0 + r, y1);
    pb.quad_to(x0, y1, x0, y1 - r);
    pb.line_to(x0, y0 + r);
    pb.quad_to(x0, y0, x0 + r, y0);
    pb.close();
    pb.finish()
}
