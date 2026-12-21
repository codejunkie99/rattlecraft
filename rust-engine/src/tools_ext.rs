//! Extended interactive Photoshop / PhotoCraft tool kernels and filters for RattleCraft.
//! Pure safe Rust (`#![forbid(unsafe_code)]`) operating directly on Rattle `Surface` & `Mask8`.

use crate::rt_core::color::{Rgba8, lerp_u8, luma_u8};
use crate::rt_core::raster::{Mask8, Surface};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetouchMode {
    Blur,
    Sharpen,
    Smudge,
    SpongeSat,
    SpongeDesat,
}

#[inline]
fn sel_weight(has_sel: bool, sel: &Mask8, x: u32, y: u32) -> u8 {
    if has_sel { sel.get(x, y) } else { 255 }
}

/// Even-odd scanline polygon rasterizer into a `Mask8` (used by Lasso and Pen → Selection).
pub fn rasterize_polygon_mask(w: u32, h: u32, pts: &[(f32, f32)]) -> Mask8 {
    let mut mask = Mask8::new(w, h, 0);
    if pts.len() < 3 || w == 0 || h == 0 {
        return mask;
    }
    let mut xs = Vec::with_capacity(pts.len());
    for y in 0..h {
        let yf = y as f32 + 0.5;
        xs.clear();
        let n = pts.len();
        for i in 0..n {
            let (x0, y0) = pts[i];
            let (x1, y1) = pts[(i + 1) % n];
            if (y0 <= yf && y1 > yf) || (y1 <= yf && y0 > yf) {
                let t = (yf - y0) / (y1 - y0);
                xs.push(x0 + t * (x1 - x0));
            }
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut i = 0;
        while i + 1 < xs.len() {
            let start = xs[i].floor().clamp(0.0, w as f32) as u32;
            let end = xs[i + 1].ceil().clamp(0.0, w as f32) as u32;
            for x in start..end.min(w) {
                mask.set(x, y, 255);
            }
            i += 2;
        }
    }
    mask
}

/// Strokes an open or closed polyline path onto `surf`.
pub fn stroke_polygon_path(
    surf: &mut Surface,
    pts: &[(f32, f32)],
    closed: bool,
    color: Rgba8,
    radius: u32,
    has_sel: bool,
    sel: &Mask8,
) {
    if pts.len() < 2 {
        return;
    }
    let r = radius.max(1) as i32;
    let r2 = r * r;
    let segs = if closed { pts.len() } else { pts.len() - 1 };
    for i in 0..segs {
        let (ax, ay) = pts[i];
        let (bx, by) = pts[(i + 1) % pts.len()];
        let dist = ((bx - ax).hypot(by - ay)).ceil().max(1.0) as i32;
        for s in 0..=dist {
            let t = s as f32 / dist as f32;
            let cx = (ax + (bx - ax) * t).round() as i32;
            let cy = (ay + (by - ay) * t).round() as i32;
            for dy in -r..=r {
                let py = cy + dy;
                if py < 0 || py >= surf.h as i32 { continue; }
                for dx in -r..=r {
                    if dx * dx + dy * dy > r2 { continue; }
                    let px = cx + dx;
                    if px < 0 || px >= surf.w as i32 { continue; }
                    let sw = sel_weight(has_sel, sel, px as u32, py as u32);
                    if sw > 0 {
                        surf.blend_pixel_over(px as u32, py as u32, color, sw);
                    }
                }
            }
        }
    }
}

/// Fills a closed polygon path onto `surf`.
pub fn fill_polygon_path(surf: &mut Surface, pts: &[(f32, f32)], color: Rgba8, has_sel: bool, sel: &Mask8) {
    let mask = rasterize_polygon_mask(surf.w, surf.h, pts);
    for y in 0..surf.h {
        for x in 0..surf.w {
            let m = mask.get(x, y);
            if m > 0 {
                let sw = ((m as u32 * sel_weight(has_sel, sel, x, y) as u32) / 255) as u8;
                if sw > 0 {
                    surf.blend_pixel_over(x, y, color, sw);
                }
            }
        }
    }
}

/// Clone Stamp dab/segment from `src_snap` offset by `(src_dx, src_dy)` into `dst`.
#[allow(clippy::too_many_arguments)]
pub fn clone_stamp_segment(
    dst: &mut Surface,
    src_snap: &Surface,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    src_dx: i32,
    src_dy: i32,
    radius: u32,
    opacity: u8,
    has_sel: bool,
    sel: &Mask8,
) {
    let r = radius.max(2) as i32;
    let r2 = (r * r) as f32;
    let dist = ((x1 - x0) as f32).hypot((y1 - y0) as f32);
    let steps = (dist / (r as f32 * 0.35).max(1.0)).ceil().max(1.0) as i32;
    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let cx = (x0 as f32 + (x1 - x0) as f32 * t).round() as i32;
        let cy = (y0 as f32 + (y1 - y0) as f32 * t).round() as i32;
        for dy in -r..=r {
            let py = cy + dy;
            let sy = py + src_dy;
            if py < 0 || py >= dst.h as i32 || sy < 0 || sy >= src_snap.h as i32 { continue; }
            for dx in -r..=r {
                let d2 = (dx * dx + dy * dy) as f32;
                if d2 > r2 { continue; }
                let px = cx + dx;
                let sx = px + src_dx;
                if px < 0 || px >= dst.w as i32 || sx < 0 || sx >= src_snap.w as i32 { continue; }
                let sw = sel_weight(has_sel, sel, px as u32, py as u32);
                if sw == 0 { continue; }
                let fall = (1.0 - (d2.sqrt() / r as f32)).clamp(0.0, 1.0);
                let alpha = ((fall * opacity as f32 * sw as f32) / 255.0).round().clamp(0.0, 255.0) as u8;
                if alpha > 0 {
                    let sc = src_snap.get_pixel(sx as u32, sy as u32);
                    let dc = dst.get_pixel(px as u32, py as u32);
                    dst.set_pixel(
                        px as u32,
                        py as u32,
                        Rgba8::new(lerp_u8(dc.r, sc.r, alpha), lerp_u8(dc.g, sc.g, alpha), lerp_u8(dc.b, sc.b, alpha), dc.a.max(sc.a)),
                    );
                }
            }
        }
    }
}

/// Local retouching brush: Blur, Sharpen, Smudge, Sponge (Saturate / Desaturate).
#[allow(clippy::too_many_arguments)]
pub fn retouch_brush_segment(
    surf: &mut Surface,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    mode: RetouchMode,
    radius: u32,
    strength: u8,
    has_sel: bool,
    sel: &Mask8,
) {
    let r = radius.max(2) as i32;
    let r2 = (r * r) as f32;
    let vx = (x0 - x1).clamp(-12, 12);
    let vy = (y0 - y1).clamp(-12, 12);
    let dist = ((x1 - x0) as f32).hypot((y1 - y0) as f32);
    let steps = (dist / (r as f32 * 0.5).max(1.0)).ceil().max(1.0) as i32;
    let w_i = surf.w as i32;
    let h_i = surf.h as i32;

    for s in 0..=steps {
        let t = s as f32 / steps as f32;
        let cx = (x0 as f32 + (x1 - x0) as f32 * t).round() as i32;
        let cy = (y0 as f32 + (y1 - y0) as f32 * t).round() as i32;
        let snap = surf.clone_surface();
        for dy in -r..=r {
            let py = cy + dy;
            if py < 0 || py >= h_i { continue; }
            for dx in -r..=r {
                let d2 = (dx * dx + dy * dy) as f32;
                if d2 > r2 { continue; }
                let px = cx + dx;
                if px < 0 || px >= w_i { continue; }
                let sw = sel_weight(has_sel, sel, px as u32, py as u32);
                if sw == 0 { continue; }
                let fall = (1.0 - (d2.sqrt() / r as f32)).clamp(0.0, 1.0);
                let amt = ((fall * strength as f32 * sw as f32) / 255.0).round().clamp(0.0, 255.0) as u8;
                if amt == 0 { continue; }
                let orig = snap.get_pixel(px as u32, py as u32);
                let out = match mode {
                    RetouchMode::Smudge => {
                        let sx = (px + vx).clamp(0, w_i - 1) as u32;
                        let sy = (py + vy).clamp(0, h_i - 1) as u32;
                        let sc = snap.get_pixel(sx, sy);
                        Rgba8::new(lerp_u8(orig.r, sc.r, amt), lerp_u8(orig.g, sc.g, amt), lerp_u8(orig.b, sc.b, amt), orig.a)
                    }
                    RetouchMode::Blur | RetouchMode::Sharpen => {
                        let (mut sr, mut sg, mut sb, mut cnt) = (0u32, 0u32, 0u32, 0u32);
                        for ky in -1..=1 {
                            for kx in -1..=1 {
                                let nx = (px + kx).clamp(0, w_i - 1) as u32;
                                let ny = (py + ky).clamp(0, h_i - 1) as u32;
                                let p = snap.get_pixel(nx, ny);
                                sr += p.r as u32;
                                sg += p.g as u32;
                                sb += p.b as u32;
                                cnt += 1;
                            }
                        }
                        let (br, bg, bb) = ((sr / cnt) as i32, (sg / cnt) as i32, (sb / cnt) as i32);
                        if mode == RetouchMode::Blur {
                            Rgba8::new(lerp_u8(orig.r, br as u8, amt), lerp_u8(orig.g, bg as u8, amt), lerp_u8(orig.b, bb as u8, amt), orig.a)
                        } else {
                            let f = amt as f32 / 255.0 * 1.6;
                            let nr = (orig.r as f32 + (orig.r as i32 - br) as f32 * f).round().clamp(0.0, 255.0) as u8;
                            let ng = (orig.g as f32 + (orig.g as i32 - bg) as f32 * f).round().clamp(0.0, 255.0) as u8;
                            let nb = (orig.b as f32 + (orig.b as i32 - bb) as f32 * f).round().clamp(0.0, 255.0) as u8;
                            Rgba8::new(nr, ng, nb, orig.a)
                        }
                    }
                    RetouchMode::SpongeSat | RetouchMode::SpongeDesat => {
                        let l = luma_u8(orig.r, orig.g, orig.b) as f32;
                        let k = if mode == RetouchMode::SpongeSat { 1.0 + amt as f32 / 255.0 * 0.65 } else { 1.0 - amt as f32 / 255.0 * 0.65 };
                        let nr = (l + (orig.r as f32 - l) * k).round().clamp(0.0, 255.0) as u8;
                        let ng = (l + (orig.g as f32 - l) * k).round().clamp(0.0, 255.0) as u8;
                        let nb = (l + (orig.b as f32 - l) * k).round().clamp(0.0, 255.0) as u8;
                        Rgba8::new(nr, ng, nb, orig.a)
                    }
                };
                surf.set_pixel(px as u32, py as u32, out);
            }
        }
    }
}

/// Magic Eraser: erases matching colors (contiguous flood or global) directly to transparent.
pub fn magic_eraser_flood(surf: &mut Surface, x: u32, y: u32, tolerance: u8, contiguous: bool, has_sel: bool, sel: &Mask8) {
    if x >= surf.w || y >= surf.h { return; }
    let seed = surf.get_pixel(x, y);
    let tol = tolerance as i32;
    let matches = |c: Rgba8| -> bool {
        (c.r as i32 - seed.r as i32).abs() <= tol
            && (c.g as i32 - seed.g as i32).abs() <= tol
            && (c.b as i32 - seed.b as i32).abs() <= tol
            && (c.a as i32 - seed.a as i32).abs() <= tol
    };
    if !contiguous {
        for py in 0..surf.h {
            for px in 0..surf.w {
                if sel_weight(has_sel, sel, px, py) > 0 && matches(surf.get_pixel(px, py)) {
                    surf.set_pixel(px, py, Rgba8::transparent());
                }
            }
        }
        return;
    }
    let w = surf.w as usize;
    let h = surf.h as usize;
    let mut visited = vec![false; w * h];
    let mut stack = vec![(x as i32, y as i32)];
    while let Some((px, py)) = stack.pop() {
        if px < 0 || py < 0 || px >= surf.w as i32 || py >= surf.h as i32 { continue; }
        let idx = py as usize * w + px as usize;
        if visited[idx] { continue; }
        visited[idx] = true;
        if sel_weight(has_sel, sel, px as u32, py as u32) == 0 { continue; }
        if matches(surf.get_pixel(px as u32, py as u32)) {
            surf.set_pixel(px as u32, py as u32, Rgba8::transparent());
            stack.push((px + 1, py));
            stack.push((px - 1, py));
            stack.push((px, py + 1));
            stack.push((px, py - 1));
        }
    }
}

pub fn modify_selection_expand(mask: &Mask8, radius: u32) -> Mask8 {
    let r = radius.clamp(1, 20) as i32;
    let mut out = Mask8::new(mask.w, mask.h, 0);
    for y in 0..mask.h as i32 {
        for x in 0..mask.w as i32 {
            let mut m = 0u8;
            for dy in -r..=r {
                let ny = (y + dy).clamp(0, mask.h as i32 - 1) as u32;
                for dx in -r..=r {
                    let nx = (x + dx).clamp(0, mask.w as i32 - 1) as u32;
                    m = m.max(mask.get(nx, ny));
                }
            }
            out.set(x as u32, y as u32, m);
        }
    }
    out
}

pub fn modify_selection_contract(mask: &Mask8, radius: u32) -> Mask8 {
    let r = radius.clamp(1, 20) as i32;
    let mut out = Mask8::new(mask.w, mask.h, 0);
    for y in 0..mask.h as i32 {
        for x in 0..mask.w as i32 {
            let mut m = 255u8;
            for dy in -r..=r {
                let ny = (y + dy).clamp(0, mask.h as i32 - 1) as u32;
                for dx in -r..=r {
                    let nx = (x + dx).clamp(0, mask.w as i32 - 1) as u32;
                    m = m.min(mask.get(nx, ny));
                }
            }
            out.set(x as u32, y as u32, m);
        }
    }
    out
}

pub fn modify_selection_feather(mask: &Mask8, radius: u32) -> Mask8 {
    let r = radius.clamp(1, 20) as i32;
    let mut tmp = Mask8::new(mask.w, mask.h, 0);
    let mut out = Mask8::new(mask.w, mask.h, 0);
    let cnt = (2 * r + 1) as u32;
    for y in 0..mask.h {
        for x in 0..mask.w as i32 {
            let mut acc = 0u32;
            for dx in -r..=r {
                let nx = (x + dx).clamp(0, mask.w as i32 - 1) as u32;
                acc += mask.get(nx, y) as u32;
            }
            tmp.set(x as u32, y, (acc / cnt) as u8);
        }
    }
    for y in 0..mask.h as i32 {
        for x in 0..mask.w {
            let mut acc = 0u32;
            for dy in -r..=r {
                let ny = (y + dy).clamp(0, mask.h as i32 - 1) as u32;
                acc += tmp.get(x, ny) as u32;
            }
            out.set(x, y as u32, (acc / cnt) as u8);
        }
    }
    out
}

pub fn motion_blur_filter(src: &Surface, distance: u32, angle_deg: i32) -> Surface {
    let dist = distance.clamp(1, 64) as i32;
    let rad = (angle_deg as f32).to_radians();
    let dx = rad.cos();
    let dy = rad.sin();
    let mut out = Surface::blank(src.w, src.h);
    let half = dist / 2;
    let cnt = (half * 2 + 1) as u32;
    for y in 0..src.h {
        for x in 0..src.w {
            let (mut sr, mut sg, mut sb, mut sa) = (0u32, 0u32, 0u32, 0u32);
            for k in -half..=half {
                let sx = (x as f32 + dx * k as f32).round().clamp(0.0, (src.w - 1) as f32) as u32;
                let sy = (y as f32 + dy * k as f32).round().clamp(0.0, (src.h - 1) as f32) as u32;
                let c = src.get_pixel(sx, sy);
                sr += c.r as u32;
                sg += c.g as u32;
                sb += c.b as u32;
                sa += c.a as u32;
            }
            out.set_pixel(x, y, Rgba8::new((sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8, (sa / cnt) as u8));
        }
    }
    out
}

pub fn radial_blur_filter(src: &Surface, strength: u32) -> Surface {
    let samples = strength.clamp(2, 16) as i32;
    let cx = src.w as f32 * 0.5;
    let cy = src.h as f32 * 0.5;
    let mut out = Surface::blank(src.w, src.h);
    for y in 0..src.h {
        for x in 0..src.w {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let (mut sr, mut sg, mut sb, mut sa) = (0u32, 0u32, 0u32, 0u32);
            for i in 0..samples {
                let a = (i as f32 / samples as f32) * 0.14 - 0.07;
                let sx = (cx + dx * a.cos() - dy * a.sin()).clamp(0.0, (src.w - 1) as f32) as u32;
                let sy = (cy + dx * a.sin() + dy * a.cos()).clamp(0.0, (src.h - 1) as f32) as u32;
                let c = src.get_pixel(sx, sy);
                sr += c.r as u32;
                sg += c.g as u32;
                sb += c.b as u32;
                sa += c.a as u32;
            }
            let cnt = samples as u32;
            out.set_pixel(x, y, Rgba8::new((sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8, (sa / cnt) as u8));
        }
    }
    out
}

pub fn spherize_or_pinch_filter(src: &Surface, strength_pct: i32) -> Surface {
    let s = (strength_pct.clamp(-100, 100) as f32) / 100.0;
    let cx = src.w as f32 * 0.5;
    let cy = src.h as f32 * 0.5;
    let rx = cx.max(1.0);
    let ry = cy.max(1.0);
    let mut out = Surface::blank(src.w, src.h);
    for y in 0..src.h {
        for x in 0..src.w {
            let nx = (x as f32 - cx) / rx;
            let ny = (y as f32 - cy) / ry;
            let r = nx.hypot(ny);
            let (sx, sy) = if r < 1.0 && r > 0.0001 {
                let factor = if s >= 0.0 {
                    r.powf(1.0 + s * 1.4) / r
                } else {
                    r.powf(1.0 / (1.0 - s * 1.4)) / r
                };
                (
                    (cx + nx * factor * rx).clamp(0.0, (src.w - 1) as f32) as u32,
                    (cy + ny * factor * ry).clamp(0.0, (src.h - 1) as f32) as u32,
                )
            } else {
                (x, y)
            };
            out.set_pixel(x, y, src.get_pixel(sx, sy));
        }
    }
    out
}

pub fn solarize_filter(src: &Surface, threshold: u8) -> Surface {
    let mut out = src.clone_surface();
    for px in out.data.chunks_exact_mut(4) {
        if px[0] > threshold { px[0] = 255 - px[0]; }
        if px[1] > threshold { px[1] = 255 - px[1]; }
        if px[2] > threshold { px[2] = 255 - px[2]; }
    }
    out
}

pub fn median_filter_3x3(src: &Surface) -> Surface {
    let mut out = Surface::blank(src.w, src.h);
    let (mut rs, mut gs, mut bs) = ([0u8; 9], [0u8; 9], [0u8; 9]);
    for y in 0..src.h as i32 {
        for x in 0..src.w as i32 {
            let mut k = 0;
            for dy in -1..=1 {
                let ny = (y + dy).clamp(0, src.h as i32 - 1) as u32;
                for dx in -1..=1 {
                    let nx = (x + dx).clamp(0, src.w as i32 - 1) as u32;
                    let c = src.get_pixel(nx, ny);
                    rs[k] = c.r;
                    gs[k] = c.g;
                    bs[k] = c.b;
                    k += 1;
                }
            }
            rs.sort_unstable();
            gs.sort_unstable();
            bs.sort_unstable();
            let a = src.get_pixel(x as u32, y as u32).a;
            out.set_pixel(x as u32, y as u32, Rgba8::new(rs[4], gs[4], bs[4], a));
        }
    }
    out
}

pub fn auto_contrast_surface(surf: &mut Surface) {
    let (mut min_l, mut max_l) = (255u8, 0u8);
    for px in surf.data.chunks_exact(4) {
        let l = luma_u8(px[0], px[1], px[2]);
        min_l = min_l.min(l);
        max_l = max_l.max(l);
    }
    let span = max_l.saturating_sub(min_l).max(1) as f32;
    for px in surf.data.chunks_exact_mut(4) {
        for c in 0..3 {
            px[c] = (((px[c] as f32 - min_l as f32) / span) * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

pub fn auto_color_surface(surf: &mut Surface) {
    let mut mins = [255u8; 3];
    let mut maxs = [0u8; 3];
    for px in surf.data.chunks_exact(4) {
        for c in 0..3 {
            mins[c] = mins[c].min(px[c]);
            maxs[c] = maxs[c].max(px[c]);
        }
    }
    for px in surf.data.chunks_exact_mut(4) {
        for c in 0..3 {
            let span = maxs[c].saturating_sub(mins[c]).max(1) as f32;
            px[c] = (((px[c] as f32 - mins[c] as f32) / span) * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

pub fn equalize_surface(surf: &mut Surface) {
    let mut hist = [0u32; 256];
    let total = (surf.w as u64 * surf.h as u64).max(1);
    for px in surf.data.chunks_exact(4) {
        hist[luma_u8(px[0], px[1], px[2]) as usize] += 1;
    }
    let mut lut = [0u8; 256];
    let mut acc = 0u64;
    for i in 0..256 {
        acc += hist[i] as u64;
        lut[i] = ((acc * 255) / total).min(255) as u8;
    }
    for px in surf.data.chunks_exact_mut(4) {
        let l = luma_u8(px[0], px[1], px[2]).max(1) as f32;
        let target = lut[l as usize] as f32;
        let s = target / l;
        px[0] = (px[0] as f32 * s).round().clamp(0.0, 255.0) as u8;
        px[1] = (px[1] as f32 * s).round().clamp(0.0, 255.0) as u8;
        px[2] = (px[2] as f32 * s).round().clamp(0.0, 255.0) as u8;
    }
}
