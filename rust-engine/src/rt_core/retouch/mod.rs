// AUTO-GENERATED from crates/retouch (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Pure Rattle extended interactive retouching, selection, and filter kernels (L2).
/// Zero `std`, zero floats — deterministic fixed-point integer arithmetic operating
/// directly on `Surface` and `Mask8`.

use std::vec::Vec;
use crate::rt_core::color::{Rgba8, clamp_u8_i32, clamp_u8_u32, lerp_u8, luma_u8};
use crate::rt_core::geom::{MAX_DIM, abs_i32, canvas_coord, clamp_i32, clamp_u32, cos_deg_fp, isqrt_u64, sin_deg_fp};
use crate::rt_core::raster::{Mask8, Surface};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetouchMode {
    Blur,
    Sharpen,
    Smudge,
    SpongeSat,
    SpongeDesat,
}

impl RetouchMode {
    pub fn to_u8(self) -> u8 {
        match self {
            RetouchMode::Blur => 0,
            RetouchMode::Sharpen => 1,
            RetouchMode::Smudge => 2,
            RetouchMode::SpongeSat => 3,
            RetouchMode::SpongeDesat => 4,
        }
    }

    pub fn from_u8(v: u8) -> RetouchMode {
        match v {
            0 => RetouchMode::Blur,
            1 => RetouchMode::Sharpen,
            2 => RetouchMode::Smudge,
            3 => RetouchMode::SpongeSat,
            _ => RetouchMode::SpongeDesat,
        }
    }
}

fn sel_weight(has_sel: bool, sel: &Mask8, x: u32, y: u32) -> u8 {
    if has_sel { sel.get(x, y) } else { 255 }
}

fn insertion_sort_i32(xs: &mut Vec<i32>) {
    let n = xs.len();
    let mut i: usize = 1;
    while i < n {
        let key = xs[i];
        let mut j = i;
        while j > 0 && xs[j - 1] > key {
            xs[j] = xs[j - 1];
            j -= 1;
        }
        xs[j] = key;
        i += 1;
    }
}

fn insertion_sort_u8_9(arr: &mut [u8; 9]) {
    let mut i: usize = 1;
    while i < 9 {
        let key = arr[i];
        let mut j = i;
        while j > 0 && arr[j - 1] > key {
            arr[j] = arr[j - 1];
            j -= 1;
        }
        arr[j] = key;
        i += 1;
    }
}

fn round_div_i64(num: i64, den: i64) -> i64 {
    if den == 0 {
        return 0;
    }
    if num >= 0 {
        (num + den / 2) / den
    } else {
        0 - ((0 - num + den / 2) / den)
    }
}

/// Even-odd scanline polygon rasterizer into `Mask8`.
/// Coordinates `xs_x16`, `ys_x16` are in 1/16-pixel fixed-point (`px * 16`).
pub fn rasterize_polygon_mask_fp(w: u32, h: u32, xs_x16: &[i32], ys_x16: &[i32]) -> Mask8 {
    let mut mask = Mask8::new(w, h, 0);
    let n = if xs_x16.len() < ys_x16.len() { xs_x16.len() } else { ys_x16.len() };
    if n < 3 || w == 0 || h == 0 {
        return mask;
    }
    let mut hits: Vec<i32> = Vec::with_capacity(n);
    let mut y: u32 = 0;
    while y < h {
        let yf: i64 = (y as i64) * 16 + 8;
        hits = Vec::new();
        let mut i: usize = 0;
        while i < n {
            let next = if i + 1 < n { i + 1 } else { 0 };
            let x0 = xs_x16[i] as i64;
            let y0 = ys_x16[i] as i64;
            let x1 = xs_x16[next] as i64;
            let y1 = ys_x16[next] as i64;
            if (y0 <= yf && y1 > yf) || (y1 <= yf && y0 > yf) {
                let dy = y1 - y0;
                if dy != 0 {
                    let ix = x0 + ((yf - y0) * (x1 - x0)) / dy;
                    hits.push(ix as i32);
                }
            }
            i += 1;
        }
        insertion_sort_i32(&mut hits);
        let mut k: usize = 0;
        while k + 1 < hits.len() {
            let raw_s = hits[k] as i64;
            let raw_e = hits[k + 1] as i64;
            let s_px = if raw_s <= 0 { 0i64 } else { raw_s / 16 };
            let e_px = if raw_e <= 0 { 0i64 } else { (raw_e + 15) / 16 };
            let x_start = if s_px > (w as i64) { w } else { s_px as u32 };
            let x_end = if e_px > (w as i64) { w } else { e_px as u32 };
            let mut x = x_start;
            while x < x_end {
                mask.set(x, y, 255);
                x += 1;
            }
            k += 2;
        }
        y += 1;
    }
    mask
}

/// Strokes an open or closed fixed-point (`x16`) polyline path onto `surf`.
pub fn stroke_polygon_path_fp(
    surf: &mut Surface,
    xs_x16: &[i32],
    ys_x16: &[i32],
    closed: bool,
    color: Rgba8,
    radius: u32,
    has_sel: bool,
    sel: &Mask8,
) {
    let n = if xs_x16.len() < ys_x16.len() { xs_x16.len() } else { ys_x16.len() };
    if n < 2 {
        return;
    }
    let r = clamp_u32(radius, 1, MAX_DIM) as i32;
    let r2: i64 = (r as i64) * (r as i64);
    let segs = if closed { n } else { n - 1 };
    let mut i: usize = 0;
    while i < segs {
        let next = if i + 1 < n { i + 1 } else { 0 };
        let ax = xs_x16[i] as i64;
        let ay = ys_x16[i] as i64;
        let bx = xs_x16[next] as i64;
        let by = ys_x16[next] as i64;
        let ddx = bx - ax;
        let ddy = by - ay;
        let dist_x16 = isqrt_u64((ddx * ddx + ddy * ddy) as u64) as i64;
        let mut steps = (dist_x16 + 15) / 16;
        if steps < 1 {
            steps = 1;
        }
        let mut s: i64 = 0;
        while s <= steps {
            let cx = round_div_i64(ax + (ddx * s) / steps, 16) as i32;
            let cy = round_div_i64(ay + (ddy * s) / steps, 16) as i32;
            let mut dy: i32 = 0 - r;
            while dy <= r {
                let py = cy + dy;
                if py >= 0 && py < (surf.h as i32) {
                    let mut dx: i32 = 0 - r;
                    while dx <= r {
                        let d2 = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
                        if d2 <= r2 {
                            let px = cx + dx;
                            if px >= 0 && px < (surf.w as i32) {
                                let sw = sel_weight(has_sel, sel, px as u32, py as u32);
                                if sw > 0 {
                                    surf.blend_pixel_over(px as u32, py as u32, color, sw);
                                }
                            }
                        }
                        dx += 1;
                    }
                }
                dy += 1;
            }
            s += 1;
        }
        i += 1;
    }
}

/// Fills a closed fixed-point (`x16`) polygon path onto `surf`.
pub fn fill_polygon_path_fp(
    surf: &mut Surface,
    xs_x16: &[i32],
    ys_x16: &[i32],
    color: Rgba8,
    has_sel: bool,
    sel: &Mask8,
) {
    let mask = rasterize_polygon_mask_fp(surf.w, surf.h, xs_x16, ys_x16);
    let mut y: u32 = 0;
    while y < surf.h {
        let mut x: u32 = 0;
        while x < surf.w {
            let m = mask.get(x, y);
            if m > 0 {
                let sw = (((m as u32) * (sel_weight(has_sel, sel, x, y) as u32)) / 255u32) as u8;
                if sw > 0 {
                    surf.blend_pixel_over(x, y, color, sw);
                }
            }
            x += 1;
        }
        y += 1;
    }
}

/// Clone Stamp dab/segment from `src_snap` offset by `(src_dx, src_dy)` into `dst`.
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
    let x0 = canvas_coord(x0);
    let y0 = canvas_coord(y0);
    let x1 = canvas_coord(x1);
    let y1 = canvas_coord(y1);
    let src_dx = canvas_coord(src_dx);
    let src_dy = canvas_coord(src_dy);
    let r = clamp_u32(radius, 2, MAX_DIM) as i32;
    let r64 = r as i64;
    let r2 = r64 * r64;
    let ddx = (x1 - x0) as i64;
    let ddy = (y1 - y0) as i64;
    let dist = isqrt_u64((ddx * ddx + ddy * ddy) as u64) as i64;
    let step_den = if (r64 * 35) / 100 < 1 { 1 } else { (r64 * 35) / 100 };
    let mut steps = (dist + step_den - 1) / step_den;
    if steps < 1 {
        steps = 1;
    }
    let mut s: i64 = 0;
    while s <= steps {
        let cx = x0 + round_div_i64(ddx * s, steps) as i32;
        let cy = y0 + round_div_i64(ddy * s, steps) as i32;
        let mut dy: i32 = 0 - r;
        while dy <= r {
            let py = cy + dy;
            let sy = py + src_dy;
            if py >= 0 && py < (dst.h as i32) && sy >= 0 && sy < (src_snap.h as i32) {
                let mut dx: i32 = 0 - r;
                while dx <= r {
                    let d2 = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
                    if d2 <= r2 {
                        let px = cx + dx;
                        let sx = px + src_dx;
                        if px >= 0 && px < (dst.w as i32) && sx >= 0 && sx < (src_snap.w as i32) {
                            let sw = sel_weight(has_sel, sel, px as u32, py as u32);
                            if sw > 0 {
                                let d_x256 = isqrt_u64((d2 as u64) * 65536u64) as i64;
                                let mut fall = 255i64 - (d_x256 * 255i64) / (r64 * 256i64);
                                if fall < 0 { fall = 0; }
                                if fall > 255 { fall = 255; }
                                let alpha_u = (fall * (opacity as i64) * (sw as i64)) / (255i64 * 255i64);
                                let alpha = clamp_u8_i32(alpha_u as i32);
                                if alpha > 0 {
                                    let sc = src_snap.get_pixel(sx as u32, sy as u32);
                                    let dc = dst.get_pixel(px as u32, py as u32);
                                    let oa = if dc.a > sc.a { dc.a } else { sc.a };
                                    dst.set_pixel(
                                        px as u32,
                                        py as u32,
                                        Rgba8::new(
                                            lerp_u8(dc.r, sc.r, alpha),
                                            lerp_u8(dc.g, sc.g, alpha),
                                            lerp_u8(dc.b, sc.b, alpha),
                                            oa,
                                        ),
                                    );
                                }
                            }
                        }
                    }
                    dx += 1;
                }
            }
            dy += 1;
        }
        s += 1;
    }
}

/// Local retouching brush: Blur, Sharpen, Smudge, Sponge (Saturate / Desaturate).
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
    let x0 = canvas_coord(x0);
    let y0 = canvas_coord(y0);
    let x1 = canvas_coord(x1);
    let y1 = canvas_coord(y1);
    let r = clamp_u32(radius, 2, MAX_DIM) as i32;
    let r64 = r as i64;
    let r2 = r64 * r64;
    let vx = clamp_i32(x0 - x1, -12, 12);
    let vy = clamp_i32(y0 - y1, -12, 12);
    let ddx = (x1 - x0) as i64;
    let ddy = (y1 - y0) as i64;
    let dist = isqrt_u64((ddx * ddx + ddy * ddy) as u64) as i64;
    let step_den = if r64 / 2 < 1 { 1 } else { r64 / 2 };
    let mut steps = (dist + step_den - 1) / step_den;
    if steps < 1 {
        steps = 1;
    }
    let w_i = surf.w as i32;
    let h_i = surf.h as i32;
    let mode_id = mode.to_u8();

    let mut s: i64 = 0;
    while s <= steps {
        let cx = x0 + round_div_i64(ddx * s, steps) as i32;
        let cy = y0 + round_div_i64(ddy * s, steps) as i32;
        let snap = surf.clone_surface();
        let mut dy: i32 = 0 - r;
        while dy <= r {
            let py = cy + dy;
            if py >= 0 && py < h_i {
                let mut dx: i32 = 0 - r;
                while dx <= r {
                    let d2 = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
                    if d2 <= r2 {
                        let px = cx + dx;
                        if px >= 0 && px < w_i {
                            let sw = sel_weight(has_sel, sel, px as u32, py as u32);
                            if sw > 0 {
                                let d_x256 = isqrt_u64((d2 as u64) * 65536u64) as i64;
                                let mut fall = 255i64 - (d_x256 * 255i64) / (r64 * 256i64);
                                if fall < 0 { fall = 0; }
                                if fall > 255 { fall = 255; }
                                let amt = clamp_u8_i32(((fall * (strength as i64) * (sw as i64)) / (255i64 * 255i64)) as i32);
                                if amt > 0 {
                                    let orig = snap.get_pixel(px as u32, py as u32);
                                    if mode_id == 2 {
                                        let sx = clamp_i32(px + vx, 0, w_i - 1) as u32;
                                        let sy = clamp_i32(py + vy, 0, h_i - 1) as u32;
                                        let sc = snap.get_pixel(sx, sy);
                                        surf.set_pixel(
                                            px as u32,
                                            py as u32,
                                            Rgba8::new(
                                                lerp_u8(orig.r, sc.r, amt),
                                                lerp_u8(orig.g, sc.g, amt),
                                                lerp_u8(orig.b, sc.b, amt),
                                                orig.a,
                                            ),
                                        );
                                    } else if mode_id == 0 || mode_id == 1 {
                                        let mut sr: u32 = 0;
                                        let mut sg: u32 = 0;
                                        let mut sb: u32 = 0;
                                        let mut ky: i32 = -1;
                                        while ky <= 1 {
                                            let ny = clamp_i32(py + ky, 0, h_i - 1) as u32;
                                            let mut kx: i32 = -1;
                                            while kx <= 1 {
                                                let nx = clamp_i32(px + kx, 0, w_i - 1) as u32;
                                                let p = snap.get_pixel(nx, ny);
                                                sr += p.r as u32;
                                                sg += p.g as u32;
                                                sb += p.b as u32;
                                                kx += 1;
                                            }
                                            ky += 1;
                                        }
                                        let br = (sr / 9u32) as i32;
                                        let bg = (sg / 9u32) as i32;
                                        let bb = (sb / 9u32) as i32;
                                        if mode_id == 0 {
                                            surf.set_pixel(
                                                px as u32,
                                                py as u32,
                                                Rgba8::new(
                                                    lerp_u8(orig.r, br as u8, amt),
                                                    lerp_u8(orig.g, bg as u8, amt),
                                                    lerp_u8(orig.b, bb as u8, amt),
                                                    orig.a,
                                                ),
                                            );
                                        } else {
                                            // f = amt/255 * 1.6  => numerator = amt * 16, den = 2550
                                            let nr = clamp_u8_i32((orig.r as i32) + ((orig.r as i32 - br) * (amt as i32) * 16) / 2550);
                                            let ng = clamp_u8_i32((orig.g as i32) + ((orig.g as i32 - bg) * (amt as i32) * 16) / 2550);
                                            let nb = clamp_u8_i32((orig.b as i32) + ((orig.b as i32 - bb) * (amt as i32) * 16) / 2550);
                                            surf.set_pixel(px as u32, py as u32, Rgba8::new(nr, ng, nb, orig.a));
                                        }
                                    } else {
                                        let l = luma_u8(orig.r, orig.g, orig.b) as i64;
                                        let delta = ((amt as i64) * 650) / 255;
                                        let k = if mode_id == 3 { 1000 + delta } else { 1000 - delta };
                                        let nr = clamp_u8_i32((l + (((orig.r as i64) - l) * k) / 1000) as i32);
                                        let ng = clamp_u8_i32((l + (((orig.g as i64) - l) * k) / 1000) as i32);
                                        let nb = clamp_u8_i32((l + (((orig.b as i64) - l) * k) / 1000) as i32);
                                        surf.set_pixel(px as u32, py as u32, Rgba8::new(nr, ng, nb, orig.a));
                                    }
                                }
                            }
                        }
                    }
                    dx += 1;
                }
            }
            dy += 1;
        }
        s += 1;
    }
}

fn color_matches(c: Rgba8, seed: Rgba8, tol: u32) -> bool {
    abs_i32((c.r as i32) - (seed.r as i32)) <= tol
        && abs_i32((c.g as i32) - (seed.g as i32)) <= tol
        && abs_i32((c.b as i32) - (seed.b as i32)) <= tol
        && abs_i32((c.a as i32) - (seed.a as i32)) <= tol
}

/// Magic Eraser: erases matching colors (contiguous flood or global) directly to transparent.
pub fn magic_eraser_flood(
    surf: &mut Surface,
    x: u32,
    y: u32,
    tolerance: u8,
    contiguous: bool,
    has_sel: bool,
    sel: &Mask8,
) {
    if x >= surf.w || y >= surf.h {
        return;
    }
    let seed = surf.get_pixel(x, y);
    let tol = tolerance as u32;
    if !contiguous {
        let mut py: u32 = 0;
        while py < surf.h {
            let mut px: u32 = 0;
            while px < surf.w {
                if sel_weight(has_sel, sel, px, py) > 0 && color_matches(surf.get_pixel(px, py), seed, tol) {
                    surf.set_pixel(px, py, Rgba8::transparent());
                }
                px += 1;
            }
            py += 1;
        }
        return;
    }
    let w = surf.w as usize;
    let h = surf.h as usize;
    let mut visited: Vec<u8> = vec![0; w * h];
    let mut sx_stack: Vec<i32> = Vec::new();
    let mut sy_stack: Vec<i32> = Vec::new();
    sx_stack.push(x as i32);
    sy_stack.push(y as i32);
    let w_i = surf.w as i32;
    let h_i = surf.h as i32;
    let max_steps = w * h * 4;
    let mut steps: usize = 0;
    while sx_stack.len() > 0 && steps < max_steps {
        steps += 1;
        let px = match sx_stack.pop() { Some(v) => v, None => break };
        let py = match sy_stack.pop() { Some(v) => v, None => break };
        if px < 0 || py < 0 || px >= w_i || py >= h_i {
            continue;
        }
        let idx = (py as usize) * w + (px as usize);
        if visited[idx] != 0 {
            continue;
        }
        visited[idx] = 1;
        if sel_weight(has_sel, sel, px as u32, py as u32) == 0 {
            continue;
        }
        if color_matches(surf.get_pixel(px as u32, py as u32), seed, tol) {
            surf.set_pixel(px as u32, py as u32, Rgba8::transparent());
            sx_stack.push(px + 1); sy_stack.push(py);
            sx_stack.push(px - 1); sy_stack.push(py);
            sx_stack.push(px);     sy_stack.push(py + 1);
            sx_stack.push(px);     sy_stack.push(py - 1);
        }
    }
}

pub fn modify_selection_expand(mask: &Mask8, radius: u32) -> Mask8 {
    let r = clamp_u32(radius, 1, 20) as i32;
    let mut out = Mask8::new(mask.w, mask.h, 0);
    let w_i = mask.w as i32;
    let h_i = mask.h as i32;
    let mut y: i32 = 0;
    while y < h_i {
        let mut x: i32 = 0;
        while x < w_i {
            let mut m: u8 = 0;
            let mut dy: i32 = 0 - r;
            while dy <= r {
                let ny = clamp_i32(y + dy, 0, h_i - 1) as u32;
                let mut dx: i32 = 0 - r;
                while dx <= r {
                    let nx = clamp_i32(x + dx, 0, w_i - 1) as u32;
                    let v = mask.get(nx, ny);
                    if v > m { m = v; }
                    dx += 1;
                }
                dy += 1;
            }
            out.set(x as u32, y as u32, m);
            x += 1;
        }
        y += 1;
    }
    out
}

pub fn modify_selection_contract(mask: &Mask8, radius: u32) -> Mask8 {
    let r = clamp_u32(radius, 1, 20) as i32;
    let mut out = Mask8::new(mask.w, mask.h, 0);
    let w_i = mask.w as i32;
    let h_i = mask.h as i32;
    let mut y: i32 = 0;
    while y < h_i {
        let mut x: i32 = 0;
        while x < w_i {
            let mut m: u8 = 255;
            let mut dy: i32 = 0 - r;
            while dy <= r {
                let ny = clamp_i32(y + dy, 0, h_i - 1) as u32;
                let mut dx: i32 = 0 - r;
                while dx <= r {
                    let nx = clamp_i32(x + dx, 0, w_i - 1) as u32;
                    let v = mask.get(nx, ny);
                    if v < m { m = v; }
                    dx += 1;
                }
                dy += 1;
            }
            out.set(x as u32, y as u32, m);
            x += 1;
        }
        y += 1;
    }
    out
}

pub fn modify_selection_feather(mask: &Mask8, radius: u32) -> Mask8 {
    let r = clamp_u32(radius, 1, 20) as i32;
    let mut tmp = Mask8::new(mask.w, mask.h, 0);
    let mut out = Mask8::new(mask.w, mask.h, 0);
    let cnt = (2 * r + 1) as u32;
    let w_i = mask.w as i32;
    let h_i = mask.h as i32;
    let mut y: u32 = 0;
    while y < mask.h {
        let mut x: i32 = 0;
        while x < w_i {
            let mut acc: u32 = 0;
            let mut dx: i32 = 0 - r;
            while dx <= r {
                let nx = clamp_i32(x + dx, 0, w_i - 1) as u32;
                acc += mask.get(nx, y) as u32;
                dx += 1;
            }
            tmp.set(x as u32, y, (acc / cnt) as u8);
            x += 1;
        }
        y += 1;
    }
    let mut y2: i32 = 0;
    while y2 < h_i {
        let mut x2: u32 = 0;
        while x2 < mask.w {
            let mut acc: u32 = 0;
            let mut dy: i32 = 0 - r;
            while dy <= r {
                let ny = clamp_i32(y2 + dy, 0, h_i - 1) as u32;
                acc += tmp.get(x2, ny) as u32;
                dy += 1;
            }
            out.set(x2, y2 as u32, (acc / cnt) as u8);
            x2 += 1;
        }
        y2 += 1;
    }
    out
}

pub fn motion_blur_filter(src: &Surface, distance: u32, angle_deg: i32) -> Surface {
    let dist = clamp_u32(distance, 1, 64) as i32;
    let dx_fp = cos_deg_fp(angle_deg) as i64;
    let dy_fp = sin_deg_fp(angle_deg) as i64;
    let mut out = Surface::blank(src.w, src.h);
    let half = dist / 2;
    let cnt = (half * 2 + 1) as u32;
    let max_x = if src.w > 0 { (src.w - 1) as i32 } else { 0 };
    let max_y = if src.h > 0 { (src.h - 1) as i32 } else { 0 };
    let mut y: u32 = 0;
    while y < src.h {
        let mut x: u32 = 0;
        while x < src.w {
            let mut sr: u32 = 0;
            let mut sg: u32 = 0;
            let mut sb: u32 = 0;
            let mut sa: u32 = 0;
            let mut k: i32 = 0 - half;
            while k <= half {
                let sx_i = (x as i32) + round_div_i64(dx_fp * (k as i64), 10000) as i32;
                let sy_i = (y as i32) + round_div_i64(dy_fp * (k as i64), 10000) as i32;
                let sx = clamp_i32(sx_i, 0, max_x) as u32;
                let sy = clamp_i32(sy_i, 0, max_y) as u32;
                let c = src.get_pixel(sx, sy);
                sr += c.r as u32;
                sg += c.g as u32;
                sb += c.b as u32;
                sa += c.a as u32;
                k += 1;
            }
            out.set_pixel(x, y, Rgba8::new((sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8, (sa / cnt) as u8));
            x += 1;
        }
        y += 1;
    }
    out
}

pub fn radial_blur_filter(src: &Surface, strength: u32) -> Surface {
    let samples = clamp_u32(strength, 2, 16) as i32;
    let cx = (src.w as i64) / 2;
    let cy = (src.h as i64) / 2;
    let max_x = if src.w > 0 { (src.w - 1) as i32 } else { 0 };
    let max_y = if src.h > 0 { (src.h - 1) as i32 } else { 0 };
    let mut out = Surface::blank(src.w, src.h);
    let mut y: u32 = 0;
    while y < src.h {
        let mut x: u32 = 0;
        while x < src.w {
            let dx = (x as i64) - cx;
            let dy = (y as i64) - cy;
            let mut sr: u32 = 0;
            let mut sg: u32 = 0;
            let mut sb: u32 = 0;
            let mut sa: u32 = 0;
            let mut i: i32 = 0;
            while i < samples {
                // Spin angle in [-70..70] mrad (scale 10000 => [-700..700])
                let a = ((i as i64) * 1400) / (samples as i64) - 700;
                let ca = 10000 - (a * a) / 20000;
                let sa_s = a;
                let sx_i = (cx + (dx * ca - dy * sa_s) / 10000) as i32;
                let sy_i = (cy + (dx * sa_s + dy * ca) / 10000) as i32;
                let c = src.get_pixel(clamp_i32(sx_i, 0, max_x) as u32, clamp_i32(sy_i, 0, max_y) as u32);
                sr += c.r as u32;
                sg += c.g as u32;
                sb += c.b as u32;
                sa += c.a as u32;
                i += 1;
            }
            let cnt = samples as u32;
            out.set_pixel(x, y, Rgba8::new((sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8, (sa / cnt) as u8));
            x += 1;
        }
        y += 1;
    }
    out
}

pub fn spherize_or_pinch_filter(src: &Surface, strength_pct: i32) -> Surface {
    let s = clamp_i32(strength_pct, -100, 100) as i64;
    let cx = (src.w as i64) * 500;
    let cy = (src.h as i64) * 500;
    let rx = if cx < 1000 { 1000 } else { cx };
    let ry = if cy < 1000 { 1000 } else { cy };
    let max_x = if src.w > 0 { (src.w - 1) as i32 } else { 0 };
    let max_y = if src.h > 0 { (src.h - 1) as i32 } else { 0 };
    let mut out = Surface::blank(src.w, src.h);
    let mut y: u32 = 0;
    while y < src.h {
        let ny = (((y as i64) * 1000 - cy) * 1000) / ry;
        let mut x: u32 = 0;
        while x < src.w {
            let nx = (((x as i64) * 1000 - cx) * 1000) / rx;
            let r2 = nx * nx + ny * ny;
            let r = isqrt_u64(r2 as u64) as i64;
            let mut sx = x;
            let mut sy = y;
            if r < 1000 && r > 0 {
                // Smooth radial warp: factor ~ 1 + s * (1 - r^2) / 150
                let bend = 1000i64 - (r * r) / 1000;
                let mult = if s >= 0 {
                    1000 - (s * bend * 65) / 10000
                } else {
                    1000 + ((0 - s) * bend * 65) / 10000
                };
                let safe_m = if mult < 250 { 250 } else { mult };
                let sx_i = ((cx + (((nx * safe_m) / 1000) * rx) / 1000) / 1000) as i32;
                let sy_i = ((cy + (((ny * safe_m) / 1000) * ry) / 1000) / 1000) as i32;
                sx = clamp_i32(sx_i, 0, max_x) as u32;
                sy = clamp_i32(sy_i, 0, max_y) as u32;
            }
            out.set_pixel(x, y, src.get_pixel(sx, sy));
            x += 1;
        }
        y += 1;
    }
    out
}

pub fn solarize_channel(v: u8, threshold: u8) -> u8
{
    if v > threshold { 255u8 - v } else { v }
}

pub fn solarize_filter(src: &Surface, threshold: u8) -> Surface {
    let mut out = src.clone_surface();
    let mut i: usize = 0;
    let len = out.data.len();
    while i + 3 < len {
        let r = out.data[i];
        let g = out.data[i + 1];
        let b = out.data[i + 2];
        out.data[i] = solarize_channel(r, threshold);
        out.data[i + 1] = solarize_channel(g, threshold);
        out.data[i + 2] = solarize_channel(b, threshold);
        i += 4;
    }
    out
}

pub fn median_filter_3x3(src: &Surface) -> Surface {
    let mut out = Surface::blank(src.w, src.h);
    let max_x = if src.w > 0 { (src.w - 1) as i32 } else { 0 };
    let max_y = if src.h > 0 { (src.h - 1) as i32 } else { 0 };
    let mut rs = [0u8; 9];
    let mut gs = [0u8; 9];
    let mut bs = [0u8; 9];
    let mut y: i32 = 0;
    while y < (src.h as i32) {
        let mut x: i32 = 0;
        while x < (src.w as i32) {
            let mut k: usize = 0;
            let mut dy: i32 = -1;
            while dy <= 1 {
                let ny = clamp_i32(y + dy, 0, max_y) as u32;
                let mut dx: i32 = -1;
                while dx <= 1 {
                    let nx = clamp_i32(x + dx, 0, max_x) as u32;
                    let c = src.get_pixel(nx, ny);
                    rs[k] = c.r;
                    gs[k] = c.g;
                    bs[k] = c.b;
                    k += 1;
                    dx += 1;
                }
                dy += 1;
            }
            insertion_sort_u8_9(&mut rs);
            insertion_sort_u8_9(&mut gs);
            insertion_sort_u8_9(&mut bs);
            let a = src.get_pixel(x as u32, y as u32).a;
            out.set_pixel(x as u32, y as u32, Rgba8::new(rs[4], gs[4], bs[4], a));
            x += 1;
        }
        y += 1;
    }
    out
}

pub fn stretch_channel_u8(v: u8, min_v: u8, max_v: u8) -> u8
{
    let span = if max_v > min_v { (max_v - min_v) as i32 } else { 1 };
    clamp_u8_i32((((v as i32) - (min_v as i32)) * 255 + span / 2) / span)
}

pub fn auto_contrast_surface(surf: &mut Surface) {
    let mut min_l: u8 = 255;
    let mut max_l: u8 = 0;
    let len = surf.data.len();
    let mut i: usize = 0;
    while i + 3 < len {
        let l = luma_u8(surf.data[i], surf.data[i + 1], surf.data[i + 2]);
        if l < min_l { min_l = l; }
        if l > max_l { max_l = l; }
        i += 4;
    }
    let mut j: usize = 0;
    while j + 3 < len {
        let r = surf.data[j];
        let g = surf.data[j + 1];
        let b = surf.data[j + 2];
        surf.data[j] = stretch_channel_u8(r, min_l, max_l);
        surf.data[j + 1] = stretch_channel_u8(g, min_l, max_l);
        surf.data[j + 2] = stretch_channel_u8(b, min_l, max_l);
        j += 4;
    }
}

pub fn auto_color_surface(surf: &mut Surface) {
    let mut min_r: u8 = 255; let mut max_r: u8 = 0;
    let mut min_g: u8 = 255; let mut max_g: u8 = 0;
    let mut min_b: u8 = 255; let mut max_b: u8 = 0;
    let len = surf.data.len();
    let mut i: usize = 0;
    while i + 3 < len {
        let r = surf.data[i];
        let g = surf.data[i + 1];
        let b = surf.data[i + 2];
        if r < min_r { min_r = r; } if r > max_r { max_r = r; }
        if g < min_g { min_g = g; } if g > max_g { max_g = g; }
        if b < min_b { min_b = b; } if b > max_b { max_b = b; }
        i += 4;
    }
    let mut j: usize = 0;
    while j + 3 < len {
        let r = surf.data[j];
        let g = surf.data[j + 1];
        let b = surf.data[j + 2];
        surf.data[j] = stretch_channel_u8(r, min_r, max_r);
        surf.data[j + 1] = stretch_channel_u8(g, min_g, max_g);
        surf.data[j + 2] = stretch_channel_u8(b, min_b, max_b);
        j += 4;
    }
}

pub fn equalize_surface(surf: &mut Surface) {
    let mut hist = [0u32; 256];
    let len = surf.data.len();
    let total = (surf.w as u64) * (surf.h as u64);
    let denom = if total == 0 { 1u64 } else { total };
    let mut i: usize = 0;
    while i + 3 < len {
        let l = luma_u8(surf.data[i], surf.data[i + 1], surf.data[i + 2]) as usize;
        hist[l] += 1;
        i += 4;
    }
    let mut lut = [0u8; 256];
    let mut acc: u64 = 0;
    let mut k: usize = 0;
    while k < 256 {
        acc += hist[k] as u64;
        lut[k] = clamp_u8_u32(((acc * 255u64) / denom) as u32);
        k += 1;
    }
    let mut j: usize = 0;
    while j + 3 < len {
        let r = surf.data[j];
        let g = surf.data[j + 1];
        let b = surf.data[j + 2];
        let l_raw = luma_u8(r, g, b);
        let l = if l_raw == 0 { 1u32 } else { l_raw as u32 };
        let target = lut[l as usize] as u32;
        surf.data[j] = clamp_u8_u32(((r as u32) * target + l / 2) / l);
        surf.data[j + 1] = clamp_u8_u32(((g as u32) * target + l / 2) / l);
        surf.data[j + 2] = clamp_u8_u32(((b as u32) * target + l / 2) / l);
        j += 4;
    }
}
