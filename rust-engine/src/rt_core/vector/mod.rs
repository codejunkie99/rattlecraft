// AUTO-GENERATED from crates/vector (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Pure Rattle L2 vector shape rasterizer (Rectangle, Rounded Rect, Ellipse, Triangle, Polygon, Star, Line).

use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{ShapeKind, ShapeStyle};
use crate::rt_core::geom::isqrt_u64;
use crate::rt_core::raster::Surface;

fn inside_rounded_rect(px: i64, py: i64, w: i64, h: i64, r: i64) -> bool {
    if px < 0 || py < 0 || px >= w || py >= h {
        return false;
    }
    if r <= 0 {
        return true;
    }
    let rx = if r * 2 > w { w / 2 } else { r };
    let ry = if r * 2 > h { h / 2 } else { r };
    let rad = if rx < ry { rx } else { ry };
    let cx = if px < rad { rad } else if px >= w - rad { w - 1 - rad } else { px };
    let cy = if py < rad { rad } else if py >= h - rad { h - 1 - rad } else { py };
    let dx = px - cx;
    let dy = py - cy;
    dx * dx + dy * dy <= rad * rad
}

fn inside_ellipse(px: i64, py: i64, w: i64, h: i64) -> bool {
    if px < 0 || py < 0 || px >= w || py >= h {
        return false;
    }
    // The products have four factors and must stay below 2^63, so a size above 32768 is scaled.
    let mut k: i64 = 1;
    while w / k > 32768 || h / k > 32768 {
        k = k * 2;
    }
    let dx = (px * 2 + 1 - w) / k;
    let dy = (py * 2 + 1 - h) / k;
    let rx2 = (w / k) * (w / k);
    let ry2 = (h / k) * (h / k);
    dx * dx * ry2 + dy * dy * rx2 <= rx2 * ry2
}

/// A power of two. Each side of a shape divided by this number is 2^20 at most, so products of three sides stay
/// below 2^63. The number is 1 for all shapes that fit in a document.
fn size_scale(w: i64, h: i64) -> i64 {
    let a = if w < 0 { 0 - w } else { w };
    let b = if h < 0 { 0 - h } else { h };
    let largest = if a > b { a } else { b };
    // Without a division for the usual sizes, because this function runs for each pixel.
    let mut k: i64 = 1;
    let mut limit: i64 = 1048576;
    while largest > limit {
        k = k * 2;
        limit = limit * 2;
    }
    k
}

fn inside_triangle(px: i64, py: i64, w: i64, h: i64) -> bool {
    if py < 0 || py >= h || w <= 0 || h <= 0 {
        return false;
    }
    let k = size_scale(w, h);
    let half_span = (py * (w / k)) / (2 * h) * k;
    let mid = w / 2;
    px >= mid - half_span && px <= mid + half_span
}

fn dist_to_segment(px: i64, py: i64, x0: i64, y0: i64, x1: i64, y1: i64) -> u64 {
    let k = size_scale(x1 - x0, y1 - y0);
    let vx = (x1 - x0) / k;
    let vy = (y1 - y0) / k;
    let qx = (px - x0) / k;
    let qy = (py - y0) / k;
    let len2 = vx * vx + vy * vy;
    if len2 <= 0 {
        return isqrt_u64((qx * qx + qy * qy) as u64) * (k as u64);
    }
    let dot = qx * vx + qy * vy;
    let t = if dot < 0 { 0 } else if dot > len2 { len2 } else { dot };
    let dx = qx - (vx * t) / len2;
    let dy = qy - (vy * t) / len2;
    isqrt_u64((dx * dx + dy * dy) as u64) * (k as u64)
}

/// Limits a coordinate to `0..=size`.
fn pixel_bound(v: i64, size: u32) -> u32 {
    if v <= 0 {
        0
    } else if v >= (size as i64) {
        size
    } else {
        v as u32
    }
}

/// Rasterizes a vector `ShapeStyle` onto `surf`.
pub fn rasterize_shape(surf: &mut Surface, st: ShapeStyle) {
    let w = st.w as i64;
    let h = st.h as i64;
    if w <= 0 || h <= 0 {
        return;
    }
    let sx0 = st.x as i64;
    let sy0 = st.y as i64;
    let sw = st.stroke_width as i64;
    // The end of a shape that is left of the surface or above it is negative.
    let min_x = pixel_bound(sx0 - sw, surf.w);
    let min_y = pixel_bound(sy0 - sw, surf.h);
    let max_x = pixel_bound(sx0 + w + sw, surf.w);
    let max_y = pixel_bound(sy0 + h + sw, surf.h);
    let is_line = match st.kind {
        ShapeKind::Line => true,
        _ => false,
    };
    let is_rect = match st.kind {
        ShapeKind::Rect => true,
        _ => false,
    };
    let is_rrect = match st.kind {
        ShapeKind::RoundedRect => true,
        _ => false,
    };
    let mut y = min_y;
    while y < max_y {
        let ly = (y as i64) - sy0;
        let mut x = min_x;
        while x < max_x {
            let lx = (x as i64) - sx0;
            let hit_fill = match st.kind {
                ShapeKind::Rect => lx >= 0 && ly >= 0 && lx < w && ly < h,
                ShapeKind::RoundedRect => inside_rounded_rect(lx, ly, w, h, st.corner_radius as i64),
                ShapeKind::Ellipse => inside_ellipse(lx, ly, w, h),
                ShapeKind::Triangle => inside_triangle(lx, ly, w, h),
                ShapeKind::Polygon => inside_polygon_approx(lx, ly, w, h, st.sides),
                ShapeKind::Star => inside_star_approx(lx, ly, w, h),
                ShapeKind::Line => {
                    let d = dist_to_segment(lx, ly, 0, 0, w, h);
                    let lw = if sw < 1 { 2u64 } else { sw as u64 };
                    d <= lw
                }
            };
            if hit_fill {
                let col: Rgba8 = if is_line { st.stroke } else { st.fill };
                surf.blend_pixel_over(x, y, col, 255);
            }
            x += 1;
        }
        y += 1;
    }
    if sw > 0 && (is_rect || is_rrect) {
        let rad = if is_rrect { st.corner_radius as i64 } else { 0 };
        let mut sy = min_y;
        while sy < max_y {
            let ly = (sy as i64) - sy0;
            let mut sx = min_x;
            while sx < max_x {
                let lx = (sx as i64) - sx0;
                let outer = inside_rounded_rect(lx, ly, w, h, rad);
                let inner_rad = if rad > sw { rad - sw } else { 0 };
                let inner = inside_rounded_rect(lx - sw, ly - sw, w - 2 * sw, h - 2 * sw, inner_rad);
                if outer && !inner {
                    surf.blend_pixel_over(sx, sy, st.stroke, 255);
                }
                sx += 1;
            }
            sy += 1;
        }
    }
}

fn inside_polygon_approx(px: i64, py: i64, w: i64, h: i64, sides: u8) -> bool {
    let n: i64 = if sides < 3 { 6 } else if sides > 12 { 12 } else { sides as i64 };
    let cx = w / 2;
    let cy = h / 2;
    let rx = if cx < 1 { 1 } else { cx };
    let ry = if cy < 1 { 1 } else { cy };
    // Exact half-plane test for regular n-gon in normalized coordinates
    let dx = ((px - cx) * 1000) / rx;
    let dy = ((py - cy) * 1000) / ry;
    let apothem = (crate::rt_core::geom::cos_deg_fp((180 / n) as i32) as i64) / 10;
    let mut k: i64 = 0;
    while k < n {
        let ang = ((k * 360) / n) as i32;
        let nx = (crate::rt_core::geom::cos_deg_fp(ang) as i64) / 10;
        let ny = (crate::rt_core::geom::sin_deg_fp(ang) as i64) / 10;
        let proj = (dx * nx + dy * ny) / 1000;
        if proj > apothem {
            return false;
        }
        k += 1;
    }
    true
}

fn inside_star_approx(px: i64, py: i64, w: i64, h: i64) -> bool {
    let cx = w / 2;
    let cy = h / 2;
    let rx = if cx < 1 { 1 } else { cx };
    let ry = if cy < 1 { 1 } else { cy };
    let dx = ((px - cx) * 1000) / rx;
    let dy = ((py - cy) * 1000) / ry;
    // Union of two upright/inverted triangles forms a crisp hexagram star;
    // check distance to 5-pointed star lobes via cos(5*theta) radial threshold.
    let r2 = dx * dx + dy * dy;
    if r2 > 1000000 {
        return false;
    }
    let r = isqrt_u64(r2 as u64) as i64;
    if r < 400 {
        return true;
    }
    // Check 5 star tip triangles radiating from center
    let mut k: i64 = 0;
    while k < 5 {
        let ang = ((k * 72) - 90) as i32;
        let vx = (crate::rt_core::geom::cos_deg_fp(ang) as i64) / 10;
        let vy = (crate::rt_core::geom::sin_deg_fp(ang) as i64) / 10;
        let proj = (dx * vx + dy * vy) / 1000;
        let perp_raw = (dx * vy - dy * vx) / 1000;
        let perp = if perp_raw < 0 { 0 - perp_raw } else { perp_raw };
        if proj >= 0 && proj <= 1000 && perp * 3 <= (1000 - proj) {
            return true;
        }
        k += 1;
    }
    false
}
