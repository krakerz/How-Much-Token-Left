//! Pure-Rust Lucide vector icons for `egui` and ARGB32 tray pixmaps.

use std::f32::consts::PI;

use eframe::egui::{self, Color32, Painter, Pos2, Rect, Shape, Stroke};

const VIEWBOX: f32 = 24.0;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "single-size 24x24 helper kept for tests and compatibility"
    )
)]
const TRAY_SIZE: usize = 24;
#[cfg_attr(
    not(any(target_os = "linux", test)),
    expect(dead_code, reason = "used by Linux StatusNotifierItem tray and tests")
)]
const TRAY_SIZES: [usize; 3] = [22, 32, 48];
const TRAY_BG_RGB: (f32, f32, f32) = (24.0, 24.0, 27.0); // #18181b
const TRAY_BG_ALPHA: f32 = 217.0 / 255.0; // ~85%
const TRAY_BG_RADIUS: f32 = 11.2;
const TRAY_HALF_STROKE: f32 = 1.6;

/// High-level quota status used to tint the system tray icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayStatus {
    Ok,
    Warning,
    Critical,
    Idle,
}

impl TrayStatus {
    const fn rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Ok => (34, 197, 94),
            Self::Warning => (245, 158, 11),
            Self::Critical => (239, 68, 68),
            Self::Idle => (156, 163, 175),
        }
    }
}

fn map_point(rect: Rect, x: f32, y: f32) -> Pos2 {
    egui::pos2(
        rect.left() + (x / VIEWBOX) * rect.width(),
        rect.top() + (y / VIEWBOX) * rect.height(),
    )
}

fn scaled_stroke(rect: Rect, color: Color32) -> Stroke {
    let scale = rect.width().min(rect.height()) / VIEWBOX;
    Stroke::new((scale * 2.0).max(1.2), color)
}

fn arc_points(
    rect: Rect,
    cx: f32,
    cy: f32,
    radius: f32,
    start_angle: f32,
    end_angle: f32,
    segments: usize,
) -> Vec<Pos2> {
    (0..=segments)
        .map(|i| {
            let t = i as f32 / segments as f32;
            let angle = start_angle + (end_angle - start_angle) * t;
            map_point(rect, cx + radius * angle.cos(), cy + radius * angle.sin())
        })
        .collect()
}

/// Paints the Lucide `gauge` icon inside `rect`.
pub fn paint_gauge(painter: &Painter, rect: Rect, color: Color32) {
    let stroke = scaled_stroke(rect, color);
    // Arc from (3.34, 19) clockwise over the top to (20.66, 19), centered at (12, 14) r=10.
    let points = arc_points(rect, 12.0, 14.0, 10.0, 5.0 * PI / 6.0, 13.0 * PI / 6.0, 24);
    painter.add(Shape::line(points, stroke));

    let origin = map_point(rect, 12.0, 14.0);
    let tip = map_point(rect, 16.0, 10.0);
    painter.line_segment([origin, tip], stroke);
    painter.circle_filled(origin, stroke.width * 0.5, color);
}

/// Paints the Lucide `refresh-cw` icon inside `rect`.
pub fn paint_refresh(painter: &Painter, rect: Rect, color: Color32) {
    let stroke = scaled_stroke(rect, color);

    let mut top_arc = arc_points(rect, 12.0, 12.0, 9.0, PI, 7.0 * PI / 4.0, 18);
    top_arc.push(map_point(rect, 21.0, 8.0));
    painter.add(Shape::line(top_arc, stroke));
    painter.add(Shape::line(
        vec![
            map_point(rect, 21.0, 3.0),
            map_point(rect, 21.0, 8.0),
            map_point(rect, 16.0, 8.0),
        ],
        stroke,
    ));

    let mut bottom_arc = arc_points(rect, 12.0, 12.0, 9.0, 0.0, 3.0 * PI / 4.0, 18);
    bottom_arc.push(map_point(rect, 3.0, 16.0));
    painter.add(Shape::line(bottom_arc, stroke));
    painter.add(Shape::line(
        vec![
            map_point(rect, 8.0, 16.0),
            map_point(rect, 3.0, 16.0),
            map_point(rect, 3.0, 21.0),
        ],
        stroke,
    ));
}

/// Paints the Lucide `settings` gear icon inside `rect`.
pub fn paint_settings(painter: &Painter, rect: Rect, color: Color32) {
    let stroke = scaled_stroke(rect, color);
    let scale = rect.width().min(rect.height()) / VIEWBOX;
    let center = map_point(rect, 12.0, 12.0);
    painter.circle_stroke(center, 3.0 * scale, stroke);

    // 8-tooth gear profile around (12, 12) between r=7.0 and r=9.8.
    let mut ring = Vec::with_capacity(33);
    for i in 0..8 {
        let base = i as f32 * (PI / 4.0);
        let a0 = base - 0.16;
        let a1 = base + 0.16;
        let a2 = base + 0.28;
        let a3 = base + (PI / 4.0) - 0.28;
        for (angle, r) in [(a0, 9.8), (a1, 9.8), (a2, 7.0), (a3, 7.0)] {
            ring.push(map_point(
                rect,
                12.0 + r * angle.cos(),
                12.0 + r * angle.sin(),
            ));
        }
    }
    if let Some(&first) = ring.first() {
        ring.push(first);
    }
    painter.add(Shape::line(ring, stroke));
}

/// Renders a 24x24 straight (non-premultiplied) ARGB32 Lucide `gauge` icon
/// tinted by `status` for `StatusNotifierItem`.
#[must_use]
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "single-size 24x24 helper kept for tests and compatibility"
    )
)]
pub fn tray_icon_pixmap(status: TrayStatus) -> Vec<u8> {
    render_tray_pixmap(status, TRAY_SIZE)
}

/// Renders standard-size (`22`, `32`, `48`) straight (non-premultiplied) ARGB32
/// Lucide `gauge` icons tinted by `status` for `StatusNotifierItem`.
#[must_use]
#[cfg_attr(
    not(any(target_os = "linux", test)),
    expect(dead_code, reason = "used by Linux StatusNotifierItem tray and tests")
)]
pub fn tray_icon_pixmaps(status: TrayStatus) -> Vec<(i32, i32, Vec<u8>)> {
    TRAY_SIZES
        .into_iter()
        .map(|size| {
            let dim = size as i32;
            (dim, dim, render_tray_pixmap(status, size))
        })
        .collect()
}

/// Renders a `size`x`size` straight (non-premultiplied) RGBA8 Lucide `gauge` icon
/// tinted by `status` for Windows tray icons.
#[must_use]
#[cfg_attr(
    not(any(target_os = "windows", test)),
    expect(
        dead_code,
        reason = "used by Windows system tray integration and tests"
    )
)]
pub fn tray_icon_rgba(status: TrayStatus, size: usize) -> Vec<u8> {
    render_tray_pixels(status, size, PixelOrder::Rgba)
}

#[derive(Clone, Copy)]
enum PixelOrder {
    Argb,
    Rgba,
}

fn render_tray_pixmap(status: TrayStatus, size: usize) -> Vec<u8> {
    render_tray_pixels(status, size, PixelOrder::Argb)
}

fn render_tray_pixels(status: TrayStatus, size: usize, order: PixelOrder) -> Vec<u8> {
    let (r, g, b) = status.rgb();
    let fg_rgb = (r as f32, g as f32, b as f32);
    let mut buf = Vec::with_capacity(size * size * 4);
    let aa = 0.5 * (VIEWBOX / size as f32);

    for py in 0..size {
        for px in 0..size {
            let x = ((px as f32 + 0.5) / size as f32) * VIEWBOX;
            let y = ((py as f32 + 0.5) / size as f32) * VIEWBOX;

            let d_bg = ((x - 12.0).powi(2) + (y - 12.0).powi(2)).sqrt() - TRAY_BG_RADIUS;
            let bg_a = (aa - d_bg).clamp(0.0, 1.0) * TRAY_BG_ALPHA;

            let d_arc = dist_to_gauge_arc(x, y);
            let d_needle = dist_to_segment(x, y, 12.0, 14.0, 16.0, 10.0);
            let dist = d_arc.min(d_needle);
            let fg_a = (TRAY_HALF_STROKE + aa - dist).clamp(0.0, 1.0);

            let out_a = fg_a + bg_a * (1.0 - fg_a);
            let a = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
            if a == 0 || out_a <= 0.0 {
                buf.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                // Straight (non-premultiplied) channels per StatusNotifierItem / Win32 icon specs.
                let inv_a = 1.0 / out_a;
                let bg_contrib = bg_a * (1.0 - fg_a);
                let out_r = ((fg_rgb.0 * fg_a + TRAY_BG_RGB.0 * bg_contrib) * inv_a)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let out_g = ((fg_rgb.1 * fg_a + TRAY_BG_RGB.1 * bg_contrib) * inv_a)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                let out_b = ((fg_rgb.2 * fg_a + TRAY_BG_RGB.2 * bg_contrib) * inv_a)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                match order {
                    PixelOrder::Argb => buf.extend_from_slice(&[a, out_r, out_g, out_b]),
                    PixelOrder::Rgba => buf.extend_from_slice(&[out_r, out_g, out_b, a]),
                }
            }
        }
    }

    buf
}

fn dist_to_gauge_arc(x: f32, y: f32) -> f32 {
    let dx = x - 12.0;
    let dy = y - 14.0;
    let theta = dy.atan2(dx);
    if theta > PI / 6.0 && theta < 5.0 * PI / 6.0 {
        let d_left = ((x - 3.34).powi(2) + (y - 19.0).powi(2)).sqrt();
        let d_right = ((x - 20.66).powi(2) + (y - 19.0).powi(2)).sqrt();
        d_left.min(d_right)
    } else {
        ((dx * dx + dy * dy).sqrt() - 10.0).abs()
    }
}

fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let vx = bx - ax;
    let vy = by - ay;
    let wx = px - ax;
    let wy = py - ay;
    let len_sq = vx * vx + vy * vy;
    let t = if len_sq > 0.0 {
        ((wx * vx + wy * vy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let proj_x = ax + t * vx;
    let proj_y = ay + t * vy;
    ((px - proj_x).powi(2) + (py - proj_y).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_pixmap_dimensions_and_non_transparent_pixels() {
        for status in [
            TrayStatus::Ok,
            TrayStatus::Warning,
            TrayStatus::Critical,
            TrayStatus::Idle,
        ] {
            let bytes = tray_icon_pixmap(status);
            assert_eq!(bytes.len(), 24 * 24 * 4, "status {status:?}");
            let has_opaque = bytes.as_chunks::<4>().0.iter().any(|px| px[0] > 0);
            assert!(has_opaque, "expected visible pixels for {status:?}");
        }
    }

    #[test]
    fn tray_pixmaps_multiple_sizes_and_straight_argb32() {
        for status in [
            TrayStatus::Ok,
            TrayStatus::Warning,
            TrayStatus::Critical,
            TrayStatus::Idle,
        ] {
            let pixmaps = tray_icon_pixmaps(status);
            let dims: Vec<(i32, i32)> = pixmaps.iter().map(|(w, h, _)| (*w, *h)).collect();
            assert_eq!(dims, vec![(22, 22), (32, 32), (48, 48)]);

            for (w, h, bytes) in pixmaps {
                assert_eq!(bytes.len(), (w as usize) * (h as usize) * 4);
                let chunks = bytes.as_chunks::<4>().0;
                // Backing circle pixels should be straight (non-premultiplied) #18181b at alpha 217.
                let has_backing = chunks.contains(&[217, 24, 24, 27]);
                assert!(
                    has_backing,
                    "expected straight ARGB32 backing for {status:?} at {w}x{h}"
                );

                // Foreground stroke pixels should reach full status color at alpha 255.
                let (r, g, b) = status.rgb();
                let has_fg = chunks.contains(&[255, r, g, b]);
                assert!(
                    has_fg,
                    "expected full-alpha stroke for {status:?} at {w}x{h}"
                );
            }
        }
    }

    #[test]
    fn tray_icon_rgba_produces_straight_rgba8() {
        for status in [
            TrayStatus::Ok,
            TrayStatus::Warning,
            TrayStatus::Critical,
            TrayStatus::Idle,
        ] {
            let bytes = tray_icon_rgba(status, 32);
            assert_eq!(bytes.len(), 32 * 32 * 4);
            let chunks = bytes.as_chunks::<4>().0;
            assert!(
                chunks.contains(&[24, 24, 27, 217]),
                "expected straight RGBA8 backing for {status:?}"
            );
            let (r, g, b) = status.rgb();
            assert!(
                chunks.contains(&[r, g, b, 255]),
                "expected full-alpha RGBA8 stroke for {status:?}"
            );
        }
    }
}
