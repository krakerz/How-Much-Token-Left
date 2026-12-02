//! Pure-Rust Lucide vector icons for `egui` and ARGB32 tray pixmaps.

use std::f32::consts::PI;

use eframe::egui::{self, Color32, Painter, Pos2, Rect, Shape, Stroke};

use crate::model::ProviderId;

/// Square pixel dimension for tray menu item icons.
pub const MENU_ICON_SIZE: usize = 24;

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

/// Short window-category badge rendered as a colored tray menu icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowBadgeKind {
    FiveHour,
    Weekly,
    Daily,
    Other,
}

impl WindowBadgeKind {
    /// Classifies a provider window label into a compact badge kind.
    #[must_use]
    pub fn from_label(label: &str) -> Self {
        let lower = label.to_ascii_lowercase();
        if lower.contains("5h") || lower.contains("session") {
            Self::FiveHour
        } else if lower.contains("wk") || lower.contains("week") || lower.contains("7d") {
            Self::Weekly
        } else if lower.contains("day")
            || lower.contains("daily")
            || lower.contains("24h")
            || lower.contains("1d")
        {
            Self::Daily
        } else {
            Self::Other
        }
    }
}

/// Renders a `24x24` straight RGBA8 official-style brand icon for `provider`.
#[must_use]
pub fn provider_menu_icon_rgba(provider: ProviderId) -> Vec<u8> {
    let size = MENU_ICON_SIZE;
    let mut buf = vec![0_u8; size * size * 4];
    match provider {
        ProviderId::Claude => render_claude_brand_icon(&mut buf, size),
        ProviderId::Agy => render_antigravity_brand_icon(&mut buf, size),
        ProviderId::Opencode => render_opencode_brand_icon(&mut buf, size),
        ProviderId::Codex => render_codex_brand_icon(&mut buf, size),
        ProviderId::Gemini => render_gemini_brand_icon(&mut buf, size),
    }
    buf
}

fn render_claude_brand_icon(buf: &mut [u8], size: usize) {
    // Official Claude terracotta/coral 12-ray starburst (#D97757).
    const COLOR: (u8, u8, u8) = (217, 119, 87);
    let cx = 12.0_f32;
    let cy = 12.0_f32;

    for py in 0..size {
        for px in 0..size {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;
            let mut min_d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - 2.3;

            for ray in 0..12 {
                let angle = (ray as f32) * (PI / 6.0) + (PI / 12.0);
                let len = if ray % 2 == 0 { 9.8 } else { 7.6 };
                let ex = cx + angle.cos() * len;
                let ey = cy + angle.sin() * len;
                let d = dist_to_segment(x, y, cx, cy, ex, ey) - 0.95;
                min_d = min_d.min(d);
            }

            let alpha = (0.7 - min_d).clamp(0.0, 1.0);
            if alpha > 0.0 {
                let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                let idx = (py * size + px) * 4;
                buf[idx..idx + 4].copy_from_slice(&[COLOR.0, COLOR.1, COLOR.2, a]);
            }
        }
    }
}

fn render_antigravity_brand_icon(buf: &mut [u8], size: usize) {
    // Official Google Antigravity sweeping A-arch with Google 4-color crest.
    let left_leg = [
        (3.8_f32, 20.4_f32),
        (6.4, 15.8),
        (8.4, 9.6),
        (10.2, 5.2),
        (12.0, 3.8),
    ];
    let right_leg = [
        (12.0_f32, 3.8_f32),
        (13.8, 5.2),
        (15.6, 9.6),
        (17.6, 15.8),
        (20.2, 20.4),
    ];
    let inner_arch = [
        (6.8_f32, 16.4_f32),
        (9.4, 13.0),
        (12.0, 11.8),
        (14.6, 13.0),
        (17.2, 16.4),
    ];

    for py in 0..size {
        for px in 0..size {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;

            let mut min_d = f32::MAX;
            for seg in left_leg.windows(2) {
                let d = dist_to_segment(x, y, seg[0].0, seg[0].1, seg[1].0, seg[1].1) - 1.95;
                min_d = min_d.min(d);
            }
            for seg in right_leg.windows(2) {
                let d = dist_to_segment(x, y, seg[0].0, seg[0].1, seg[1].0, seg[1].1) - 1.95;
                min_d = min_d.min(d);
            }
            for seg in inner_arch.windows(2) {
                let d = dist_to_segment(x, y, seg[0].0, seg[0].1, seg[1].0, seg[1].1) - 1.55;
                min_d = min_d.min(d);
            }

            let alpha = (0.7 - min_d).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }

            // Google 4-color mapping matching Antigravity's official icon.
            let (r, g, b) = if y < 6.8 && (x - 12.0).abs() < 3.2 {
                (251_u8, 188_u8, 5_u8) // Yellow apex
            } else if y < 11.2 && x < 12.0 {
                (52, 168, 83) // Green upper-left
            } else if y < 11.2 && x >= 12.0 {
                (234, 67, 53) // Red upper-right
            } else {
                (66, 133, 244) // Blue sweeping legs
            };

            let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            let idx = (py * size + px) * 4;
            buf[idx..idx + 4].copy_from_slice(&[r, g, b, a]);
        }
    }
}

fn render_opencode_brand_icon(buf: &mut [u8], size: usize) {
    // Official OpenCode geometric nested square mark.
    for py in 0..size {
        for px in 0..size {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;

            let outer = dist_to_rounded_rect(x, y, 3.0, 3.0, 21.0, 21.0, 2.5);
            let hole = dist_to_rounded_rect(x, y, 6.5, 6.5, 17.5, 17.5, 1.0);
            let frame_d = outer.max(-hole);
            let core_d = dist_to_rounded_rect(x, y, 9.0, 9.0, 15.0, 15.0, 1.0);

            let frame_a = (0.6 - frame_d).clamp(0.0, 1.0);
            let core_a = (0.6 - core_d).clamp(0.0, 1.0);
            if frame_a > 0.0 {
                let a = (frame_a * 255.0).round().clamp(0.0, 255.0) as u8;
                let idx = (py * size + px) * 4;
                buf[idx..idx + 4].copy_from_slice(&[244, 244, 245, a]);
            } else if core_a > 0.0 {
                let a = (core_a * 255.0).round().clamp(0.0, 255.0) as u8;
                let idx = (py * size + px) * 4;
                buf[idx..idx + 4].copy_from_slice(&[161, 161, 170, a]);
            }
        }
    }
}

fn render_codex_brand_icon(buf: &mut [u8], size: usize) {
    // Official OpenAI 6-petal hexagonal blossom in crisp white.
    let cx = 12.0_f32;
    let cy = 12.0_f32;
    for py in 0..size {
        for px in 0..size {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;
            let mut min_d = f32::MAX;
            for i in 0..6 {
                let angle = (i as f32) * (PI / 3.0) + (PI / 6.0);
                let px_c = cx + angle.cos() * 4.2;
                let py_c = cy + angle.sin() * 4.2;
                let d_ring = (((x - px_c).powi(2) + (y - py_c).powi(2)).sqrt() - 4.4).abs() - 0.9;
                min_d = min_d.min(d_ring);
            }
            let alpha = (0.65 - min_d).clamp(0.0, 1.0);
            if alpha > 0.0 {
                let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
                let idx = (py * size + px) * 4;
                buf[idx..idx + 4].copy_from_slice(&[244, 244, 245, a]);
            }
        }
    }
}

fn render_gemini_brand_icon(buf: &mut [u8], size: usize) {
    // Official Google Gemini 4-pointed concave diamond star with blue-to-purple gradient.
    let cx = 12.0_f32;
    let cy = 12.0_f32;
    let r = 10.5_f32;

    for py in 0..size {
        for px in 0..size {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;
            let dx = ((x - cx).abs() / r).max(1e-5);
            let dy = ((y - cy).abs() / r).max(1e-5);
            let val = dx.powf(0.55) + dy.powf(0.55);
            let d = (val - 1.0) * 6.0;
            let alpha = (0.65 - d).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let t = ((x + y) / 48.0).clamp(0.0, 1.0);
            let r_c = (66.0 + (197.0 - 66.0) * t).round() as u8;
            let g_c = (133.0 + (138.0 - 133.0) * t).round() as u8;
            let b_c = (244.0 + (249.0 - 244.0) * t).round() as u8;
            let a = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            let idx = (py * size + px) * 4;
            buf[idx..idx + 4].copy_from_slice(&[r_c, g_c, b_c, a]);
        }
    }
}

/// Renders a `24x24` straight RGBA8 colored window badge icon (`5h`, `Wk`, `1d`, or dot),
/// visually right-shifted with a subtle left gutter so it reads indented under provider rows.
#[must_use]
pub fn window_badge_icon_rgba(kind: WindowBadgeKind, status: TrayStatus) -> Vec<u8> {
    let size = MENU_ICON_SIZE;
    let (sr, sg, sb) = status.rgb();
    let mut buf = vec![0_u8; size * size * 4];

    let fg = [sr, sg, sb, 255];
    match kind {
        WindowBadgeKind::FiveHour => {
            blit_bitmap_2x(&mut buf, size, GLYPH_5, 6, 6, fg);
            blit_bitmap_2x(&mut buf, size, GLYPH_H, 16, 6, fg);
        }
        WindowBadgeKind::Weekly => {
            blit_bitmap_2x(&mut buf, size, GLYPH_W, 5, 6, fg);
            blit_bitmap_2x(&mut buf, size, GLYPH_K, 16, 6, fg);
        }
        WindowBadgeKind::Daily => {
            blit_bitmap_2x(&mut buf, size, GLYPH_1, 6, 6, fg);
            blit_bitmap_2x(&mut buf, size, GLYPH_D, 16, 6, fg);
        }
        WindowBadgeKind::Other => {
            for py in 0..size {
                for px in 0..size {
                    let x = px as f32 + 0.5;
                    let y = py as f32 + 0.5;
                    let d = ((x - 15.0).powi(2) + (y - 12.0).powi(2)).sqrt() - 3.5;
                    let a = (0.5 - d).clamp(0.0, 1.0);
                    if a > 0.5 {
                        let idx = (py * size + px) * 4;
                        buf[idx..idx + 4].copy_from_slice(&fg);
                    }
                }
            }
        }
    }

    buf
}

/// Encodes [`provider_menu_icon_rgba`] as a PNG for Linux DBusMenu `icon_data`.
#[must_use]
#[cfg_attr(
    not(any(target_os = "linux", test)),
    expect(dead_code, reason = "used by Linux StatusNotifierItem menu and tests")
)]
pub fn provider_menu_icon_png(provider: ProviderId) -> Vec<u8> {
    let rgba = provider_menu_icon_rgba(provider);
    encode_rgba_png(MENU_ICON_SIZE as u32, MENU_ICON_SIZE as u32, &rgba)
}

/// Encodes [`window_badge_icon_rgba`] as a PNG for Linux DBusMenu `icon_data`.
#[must_use]
#[cfg_attr(
    not(any(target_os = "linux", test)),
    expect(dead_code, reason = "used by Linux StatusNotifierItem menu and tests")
)]
pub fn window_badge_icon_png(kind: WindowBadgeKind, status: TrayStatus) -> Vec<u8> {
    let rgba = window_badge_icon_rgba(kind, status);
    encode_rgba_png(MENU_ICON_SIZE as u32, MENU_ICON_SIZE as u32, &rgba)
}

const GLYPH_5: &[&str] = &["####", "#...", "###.", "...#", "...#", "###."];
const GLYPH_H: &[&str] = &["#...", "#...", "###.", "#..#", "#..#", "#..#"];
const GLYPH_W: &[&str] = &["#...#", "#...#", "#.#.#", "#.#.#", "##.##", "#...#"];
const GLYPH_K: &[&str] = &["#...", "#..#", "##..", "#.#.", "#..#", "#..#"];
const GLYPH_1: &[&str] = &[".##.", "..#.", "..#.", "..#.", "..#.", "####"];
const GLYPH_D: &[&str] = &["...#", "...#", ".###", "#..#", "#..#", ".###"];

fn blit_bitmap_2x(
    buf: &mut [u8],
    size: usize,
    rows: &[&str],
    origin_x: usize,
    origin_y: usize,
    rgba: [u8; 4],
) {
    for (gy, row) in rows.iter().enumerate() {
        for (gx, ch) in row.bytes().enumerate() {
            if ch != b'#' {
                continue;
            }
            for dy in 0..2 {
                for dx in 0..2 {
                    let px = origin_x + gx * 2 + dx;
                    let py = origin_y + gy * 2 + dy;
                    if px < size && py < size {
                        let idx = (py * size + px) * 4;
                        buf[idx..idx + 4].copy_from_slice(&rgba);
                    }
                }
            }
        }
    }
}

fn dist_to_rounded_rect(
    x: f32,
    y: f32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    radius: f32,
) -> f32 {
    let cx = (left + right) * 0.5;
    let cy = (top + bottom) * 0.5;
    let hx = (right - left) * 0.5 - radius;
    let hy = (bottom - top) * 0.5 - radius;
    let qx = (x - cx).abs() - hx;
    let qy = (y - cy).abs() - hy;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

#[cfg_attr(
    not(any(target_os = "linux", test)),
    expect(dead_code, reason = "used by Linux StatusNotifierItem menu and tests")
)]
fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let row_bytes = (width as usize) * 4;
    let mut raw = Vec::with_capacity((row_bytes + 1) * (height as usize));
    for y in 0..(height as usize) {
        raw.push(0); // Filter type 0 (None)
        let start = y * row_bytes;
        raw.extend_from_slice(&rgba[start..start + row_bytes]);
    }

    // Wrap raw scanlines in a valid uncompressed zlib stream (store blocks <= 65535 bytes).
    let mut zlib = Vec::with_capacity(raw.len() + 16);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let mut offset = 0;
    while offset < raw.len() {
        let chunk_len = (raw.len() - offset).min(65535);
        let is_final = u8::from(offset + chunk_len == raw.len());
        zlib.push(is_final);
        let len_u16 = chunk_len as u16;
        zlib.extend_from_slice(&len_u16.to_le_bytes());
        zlib.extend_from_slice(&(!len_u16).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + chunk_len]);
        offset += chunk_len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA

    let mut out = Vec::with_capacity(zlib.len() + 64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    write_png_chunk(&mut out, *b"IHDR", &ihdr);
    write_png_chunk(&mut out, *b"IDAT", &zlib);
    write_png_chunk(&mut out, *b"IEND", &[]);
    out
}

#[cfg_attr(
    not(any(target_os = "linux", test)),
    expect(dead_code, reason = "used by Linux StatusNotifierItem menu and tests")
)]
fn write_png_chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let crc = crc32(&kind, data);
    out.extend_from_slice(&crc.to_be_bytes());
}

#[cfg_attr(
    not(any(target_os = "linux", test)),
    expect(dead_code, reason = "used by Linux StatusNotifierItem menu and tests")
)]
fn crc32(kind: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &byte in kind.iter().chain(data.iter()) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

#[cfg_attr(
    not(any(target_os = "linux", test)),
    expect(dead_code, reason = "used by Linux StatusNotifierItem menu and tests")
)]
fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65521;
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &byte in data {
        s1 = (s1 + u32::from(byte)) % MOD_ADLER;
        s2 = (s2 + s1) % MOD_ADLER;
    }
    (s2 << 16) | s1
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

    #[test]
    fn menu_badge_icons_produce_valid_rgba_and_png() {
        for provider in ProviderId::ALL {
            let png = provider_menu_icon_png(provider);
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
            assert!(png.ends_with(b"IEND\xaeB`\x82"));
        }

        for kind in [
            WindowBadgeKind::FiveHour,
            WindowBadgeKind::Weekly,
            WindowBadgeKind::Daily,
            WindowBadgeKind::Other,
        ] {
            let rgba = window_badge_icon_rgba(kind, TrayStatus::Critical);
            assert_eq!(rgba.len(), MENU_ICON_SIZE * MENU_ICON_SIZE * 4);
            let (r, g, b) = TrayStatus::Critical.rgb();
            assert!(rgba.as_chunks::<4>().0.contains(&[r, g, b, 255]));

            let png = window_badge_icon_png(kind, TrayStatus::Warning);
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
            assert!(png.ends_with(b"IEND\xaeB`\x82"));
        }
    }
}
