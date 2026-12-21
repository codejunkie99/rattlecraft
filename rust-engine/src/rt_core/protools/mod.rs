// AUTO-GENERATED from crates/protools (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Pure Rattle pro interactive retouching, transform, cubic Bezier path,
/// brush dynamics, magnetic Sobel snapping, and monotone Hermite Curves LUT (L2).
/// Zero `std`, zero floats — deterministic fixed-point integer arithmetic.

use std::vec::Vec;
use crate::rt_core::color::{Hsl, Rgba8, clamp_u8_i32, hsl_to_rgb, lerp_u8, luma_u8, rgb_to_hsl};
use crate::rt_core::geom::{MAX_DIM, Point, abs_i32, canvas_coord, canvas_coord_x16, clamp_i32, clamp_u32, cos_deg_fp, eval_cubic_bezier, isqrt_u64, sin_deg_fp};
use crate::rt_core::raster::{Mask8, Surface};
use crate::rt_core::retouch::{fill_polygon_path_fp, rasterize_polygon_mask_fp, stroke_polygon_path_fp};

fn sel_w(has_sel: bool, sel: &Mask8, x: u32, y: u32) -> u8 {
    if has_sel { sel.get(x, y) } else { 255 }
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

/// Interpolated sine/cosine in `0.1`-degree steps, scaled by `10000`.
pub fn sin_deg_x10_fp(deg_x10: i32) -> i32 {
    let mut a = deg_x10 % 3600;
    if a < 0 {
        a += 3600;
    }
    let d0 = a / 10;
    let rem = a % 10;
    let s0 = sin_deg_fp(d0) as i64;
    let s1 = sin_deg_fp(d0 + 1) as i64;
    (s0 + ((s1 - s0) * (rem as i64)) / 10) as i32
}

pub fn cos_deg_x10_fp(deg_x10: i32) -> i32 {
    sin_deg_x10_fp(deg_x10 + 900)
}

pub fn tan_deg_x10_fp(deg_x10: i32) -> i32 {
    let clamped = clamp_i32(deg_x10, -750, 750);
    let s = sin_deg_x10_fp(clamped) as i64;
    let c = cos_deg_x10_fp(clamped) as i64;
    if c == 0 { 0 } else { ((s * 10000) / c) as i32 }
}

/// Simple integer atan2 approximation returning angle in `0.1`-degree steps (`-1800..=1800`).
fn atan2_deg_x10(dy: i64, dx: i64) -> i32 {
    if dx == 0 && dy == 0 {
        return 0;
    }
    let ax = if dx < 0 { 0 - dx } else { dx };
    let ay = if dy < 0 { 0 - dy } else { dy };
    let mx = if ax > ay { ax } else { ay };
    let mn = if ax < ay { ax } else { ay };
    // atan(mn/mx) in degrees ~ 45 * r + 15 * r * (1 - r) where r = mn/mx
    let r = (mn * 1000) / mx;
    let mut deg_x10 = ((450 * r) / 1000 + (150 * r * (1000 - r)) / 1000000) as i32;
    if ay > ax {
        deg_x10 = 900 - deg_x10;
    }
    if dx < 0 {
        deg_x10 = 1800 - deg_x10;
    }
    if dy < 0 {
        deg_x10 = 0 - deg_x10;
    }
    deg_x10
}

/// Deterministic 64-bit LCG PRNG for brush jitter, scatter, and art history dabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rng {
    pub state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng { state: seed }
    }

    pub fn next_u32(&mut self) -> u32 {
        self.state = self
            .state
            .wrapping_mul(6364136223846793005u64)
            .wrapping_add(1442695040888963407u64);
        (self.state >> 32) as u32
    }

    /// Returns value in `0..=10000`.
    pub fn next_bp(&mut self) -> i32 {
        let v = self.next_u32() as u64;
        ((v * 10000u64) / 4294967295u64) as i32
    }

    /// Returns value in `-10000..=10000`.
    pub fn signed_bp(&mut self) -> i32 {
        self.next_bp() * 2 - 10000
    }
}

/// Fixed-point Photoshop-style brush dynamics settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrushDynamicsFp {
    pub spacing_pct: u32,
    pub size_jitter_pct: u32,
    pub angle_jitter_deg: u32,
    pub scatter_px: u32,
    pub flow_pct: u32,
    pub roundness_pct: u32,
    pub angle_deg_x10: i32,
    pub wet_pct: u32,
    pub load_pct: u32,
    pub mix_pct: u32,
}

impl BrushDynamicsFp {
    pub fn default_cfg() -> BrushDynamicsFp {
        BrushDynamicsFp {
            spacing_pct: 20,
            size_jitter_pct: 0,
            angle_jitter_deg: 0,
            scatter_px: 0,
            flow_pct: 100,
            roundness_pct: 100,
            angle_deg_x10: 0,
            wet_pct: 50,
            load_pct: 70,
            mix_pct: 50,
        }
    }
}

/// Applies dynamic round/elliptical brush strokes with spacing, scatter, jitter, and flow.
/// Coordinates `ax_x16..by_x16` are in 1/16-pixel fixed-point.
pub fn apply_dynamic_brush_segment(
    surf: &mut Surface,
    ax_x16: i32,
    ay_x16: i32,
    bx_x16: i32,
    by_x16: i32,
    radius: u32,
    hardness_pct: u8,
    opacity: u8,
    color: Rgba8,
    dyn_cfg: BrushDynamicsFp,
    seed: u64,
    has_sel: bool,
    sel: &Mask8,
) {
    let ax_x16 = canvas_coord_x16(ax_x16);
    let ay_x16 = canvas_coord_x16(ay_x16);
    let bx_x16 = canvas_coord_x16(bx_x16);
    let by_x16 = canvas_coord_x16(by_x16);
    let ax_px = (ax_x16 / 16) as u64;
    let ay_px = (ay_x16 / 16) as u64;
    let mut rng = Rng::new(seed ^ (ax_px << 16) ^ ay_px.wrapping_mul(31u64));
    let base_r_x16 = clamp_u32(radius, 1, MAX_DIM) as i64 * 16;
    let spacing = if dyn_cfg.spacing_pct < 5 { 5 } else { dyn_cfg.spacing_pct } as i64;
    let mut step_x16 = (base_r_x16 * 2 * spacing) / 100;
    if step_x16 < 16 {
        step_x16 = 16;
    }
    let ddx = (bx_x16 - ax_x16) as i64;
    let ddy = (by_x16 - ay_x16) as i64;
    let dist_x16 = isqrt_u64((ddx * ddx + ddy * ddy) as u64) as i64;
    let mut n = (dist_x16 + step_x16 - 1) / step_x16;
    if n < 1 {
        n = 1;
    }
    let hard_bp = clamp_u32(hardness_pct as u32, 0, 99) as i64 * 100;
    let flow_pct = clamp_u32(dyn_cfg.flow_pct, 5, 100) as i64;
    let round_pct = clamp_u32(dyn_cfg.roundness_pct, 15, 100) as i64;
    let sj_pct = if dyn_cfg.size_jitter_pct > 95 { 95 } else { dyn_cfg.size_jitter_pct } as i64;
    let w_i = surf.w as i32;
    let h_i = surf.h as i32;

    let mut i: i64 = 0;
    while i <= n {
        let sc_x16 = if dyn_cfg.scatter_px > 0 {
            ((rng.signed_bp() as i64) * (dyn_cfg.scatter_px as i64) * 16) / 10000
        } else {
            0
        };
        let sc_y16 = if dyn_cfg.scatter_px > 0 {
            ((rng.signed_bp() as i64) * (dyn_cfg.scatter_px as i64) * 16) / 10000
        } else {
            0
        };
        let cx_x16 = (ax_x16 as i64) + (ddx * i) / n + sc_x16;
        let cy_x16 = (ay_x16 as i64) + (ddy * i) / n + sc_y16;
        let sj_bp = 10000 - (sj_pct * (rng.next_bp() as i64)) / 100;
        let mut rx_x16 = (base_r_x16 * sj_bp) / 10000;
        if rx_x16 < 16 { rx_x16 = 16; }
        let mut ry_x16 = (rx_x16 * round_pct) / 100;
        if ry_x16 < 16 { ry_x16 = 16; }
        let ang_x10 = dyn_cfg.angle_deg_x10 + (rng.signed_bp() * (dyn_cfg.angle_jitter_deg as i32) * 10) / 10000;
        let sa = sin_deg_x10_fp(ang_x10) as i64;
        let ca = cos_deg_x10_fp(ang_x10) as i64;
        let bound = ((rx_x16 + 15) / 16) as i32 + 1;
        let icx = round_div_i64(cx_x16, 16) as i32;
        let icy = round_div_i64(cy_x16, 16) as i32;
        let mut dy: i32 = 0 - bound;
        while dy <= bound {
            let py = icy + dy;
            if py >= 0 && py < h_i {
                let mut dx: i32 = 0 - bound;
                while dx <= bound {
                    let px = icx + dx;
                    if px >= 0 && px < w_i {
                        // Local rotated coordinates scaled by 16
                        let lx_x16 = ((dx as i64) * 16 * ca + (dy as i64) * 16 * sa) / 10000;
                        let ly_x16 = (((0 - dx) as i64) * 16 * sa + (dy as i64) * 16 * ca) / 10000;
                        let nx_bp = (lx_x16 * 1000) / rx_x16;
                        let ny_bp = (ly_x16 * 1000) / ry_x16;
                        let n2 = nx_bp * nx_bp + ny_bp * ny_bp;
                        if n2 <= 1000000 {
                            let norm_bp = isqrt_u64((n2 as u64) * 100u64) as i64;
                            let fall_bp = if norm_bp <= hard_bp {
                                10000
                            } else {
                                let den = if 10000 - hard_bp < 100 { 100 } else { 10000 - hard_bp };
                                let f = 10000 - ((norm_bp - hard_bp) * 10000) / den;
                                if f < 0 { 0 } else { f }
                            };
                            let sw = sel_w(has_sel, sel, px as u32, py as u32) as i64;
                            let num = (opacity as i64) * flow_pct * fall_bp * sw * (color.a as i64);
                            let a = clamp_u8_i32((num / (100i64 * 10000i64 * 255i64 * 255i64)) as i32);
                            if a > 0 {
                                let dst = surf.get_pixel(px as u32, py as u32);
                                let out_a = if dst.a > a { dst.a } else { a };
                                surf.set_pixel(
                                    px as u32,
                                    py as u32,
                                    Rgba8::new(
                                        lerp_u8(dst.r, color.r, a),
                                        lerp_u8(dst.g, color.g, a),
                                        lerp_u8(dst.b, color.b, a),
                                        out_a,
                                    ),
                                );
                            }
                        }
                    }
                    dx += 1;
                }
            }
            dy += 1;
        }
        i += 1;
    }
}

/// Spot Healing Brush: samples surrounding ring texture/color and blends harmonically inward.
pub fn spot_healing_stroke(
    surf: &mut Surface,
    cx: i32,
    cy: i32,
    radius: u32,
    has_sel: bool,
    sel: &Mask8,
) {
    let cx = canvas_coord(cx);
    let cy = canvas_coord(cy);
    let r = clamp_u32(radius, 3, MAX_DIM) as i32;
    let half_r = if r / 2 < 3 { 3 } else { r / 2 };
    let outer = (r + half_r) as i64;
    let src = surf.clone_surface();
    let w_i = src.w as i32;
    let h_i = src.h as i32;
    let mut ring_x: Vec<i32> = Vec::new();
    let mut ring_y: Vec<i32> = Vec::new();
    let mut ring_c: Vec<Rgba8> = Vec::new();
    let mut sr: i64 = 0;
    let mut sg: i64 = 0;
    let mut sb: i64 = 0;
    let mut a_idx: i32 = 0;
    while a_idx < 24 {
        let deg = a_idx * 15;
        let sx = cx + round_div_i64((cos_deg_fp(deg) as i64) * outer, 10000) as i32;
        let sy = cy + round_div_i64((sin_deg_fp(deg) as i64) * outer, 10000) as i32;
        if sx >= 0 && sy >= 0 && sx < w_i && sy < h_i {
            let p = src.get_pixel(sx as u32, sy as u32);
            ring_x.push(sx);
            ring_y.push(sy);
            ring_c.push(p);
            sr += p.r as i64;
            sg += p.g as i64;
            sb += p.b as i64;
        }
        a_idx += 1;
    }
    let cnt = ring_c.len() as i64;
    if cnt == 0 {
        return;
    }
    let avg_r = sr / cnt;
    let avg_g = sg / cnt;
    let avg_b = sb / cnt;
    let r2 = (r as i64) * (r as i64);

    let mut dy: i32 = 0 - r;
    while dy <= r {
        let py = cy + dy;
        if py >= 0 && py < h_i {
            let mut dx: i32 = 0 - r;
            while dx <= r {
                let px = cx + dx;
                let d2 = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
                if px >= 0 && px < w_i && d2 <= r2 {
                    let sw = sel_w(has_sel, sel, px as u32, py as u32) as i64;
                    let mut wr: i64 = 0;
                    let mut wg: i64 = 0;
                    let mut wb: i64 = 0;
                    let mut wt: i64 = 0;
                    let mut ri: usize = 0;
                    while ri < ring_c.len() {
                        let ddx = (px - ring_x[ri]) as i64;
                        let ddy = (py - ring_y[ri]) as i64;
                        let mut dd = ddx * ddx + ddy * ddy;
                        if dd < 1 { dd = 1; }
                        let w = 1000000i64 / dd;
                        let p = ring_c[ri];
                        wr += (p.r as i64) * w;
                        wg += (p.g as i64) * w;
                        wb += (p.b as i64) * w;
                        wt += w;
                        ri += 1;
                    }
                    let tr = if wt > 0 { wr / wt } else { avg_r };
                    let tg = if wt > 0 { wg / wt } else { avg_g };
                    let tb = if wt > 0 { wb / wt } else { avg_b };
                    let ox = clamp_i32(cx - dx * 2, 0, w_i - 1) as u32;
                    let oy = clamp_i32(cy - dy * 2, 0, h_i - 1) as u32;
                    let op = src.get_pixel(ox, oy);
                    let hr = clamp_u8_i32((tr + ((op.r as i64) - avg_r) / 4) as i32);
                    let hg = clamp_u8_i32((tg + ((op.g as i64) - avg_g) / 4) as i32);
                    let hb = clamp_u8_i32((tb + ((op.b as i64) - avg_b) / 4) as i32);
                    let fall = 1000 - (d2 * 1000) / r2;
                    let alpha = clamp_u8_i32(((fall * 235 * sw) / (1000 * 255)) as i32);
                    let dst = src.get_pixel(px as u32, py as u32);
                    surf.set_pixel(
                        px as u32,
                        py as u32,
                        Rgba8::new(lerp_u8(dst.r, hr, alpha), lerp_u8(dst.g, hg, alpha), lerp_u8(dst.b, hb, alpha), dst.a),
                    );
                }
                dx += 1;
            }
        }
        dy += 1;
    }
}

fn sample_disk_mean(img: &Surface, cx: i32, cy: i32, r: i32) -> (i64, i64, i64) {
    let mut sr: i64 = 0;
    let mut sg: i64 = 0;
    let mut sb: i64 = 0;
    let mut c: i64 = 0;
    let r2 = (r as i64) * (r as i64);
    let w_i = img.w as i32;
    let h_i = img.h as i32;
    let mut dy: i32 = 0 - r;
    while dy <= r {
        let mut dx: i32 = 0 - r;
        while dx <= r {
            let px = cx + dx;
            let py = cy + dy;
            let d2 = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
            if px >= 0 && py >= 0 && px < w_i && py < h_i && d2 <= r2 {
                let p = img.get_pixel(px as u32, py as u32);
                sr += p.r as i64;
                sg += p.g as i64;
                sb += p.b as i64;
                c += 1;
            }
            dx += 2;
        }
        dy += 2;
    }
    if c == 0 { (128, 128, 128) } else { (sr / c, sg / c, sb / c) }
}

/// Healing Brush: transfers high-frequency texture from `(src_dx, src_dy)` matching target tone.
pub fn healing_brush_stroke(
    surf: &mut Surface,
    dst_x: i32,
    dst_y: i32,
    src_dx: i32,
    src_dy: i32,
    radius: u32,
    has_sel: bool,
    sel: &Mask8,
) {
    let dst_x = canvas_coord(dst_x);
    let dst_y = canvas_coord(dst_y);
    let src_dx = canvas_coord(src_dx);
    let src_dy = canvas_coord(src_dy);
    let r = clamp_u32(radius, 3, MAX_DIM) as i32;
    let r2 = (r as i64) * (r as i64);
    let src_snap = surf.clone_surface();
    let (dmr, dmg, dmb) = sample_disk_mean(&src_snap, dst_x, dst_y, r);
    let (smr, smg, smb) = sample_disk_mean(&src_snap, dst_x + src_dx, dst_y + src_dy, r);
    let w_i = surf.w as i32;
    let h_i = surf.h as i32;

    let mut dy: i32 = 0 - r;
    while dy <= r {
        let py = dst_y + dy;
        let sy = py + src_dy;
        if py >= 0 && py < h_i && sy >= 0 && sy < h_i {
            let mut dx: i32 = 0 - r;
            while dx <= r {
                let px = dst_x + dx;
                let sx = px + src_dx;
                let d2 = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
                if px >= 0 && px < w_i && sx >= 0 && sx < w_i && d2 <= r2 {
                    let sw = sel_w(has_sel, sel, px as u32, py as u32) as i64;
                    let sp = src_snap.get_pixel(sx as u32, sy as u32);
                    let dp = src_snap.get_pixel(px as u32, py as u32);
                    let hr = clamp_u8_i32((dmr + ((sp.r as i64) - smr)) as i32);
                    let hg = clamp_u8_i32((dmg + ((sp.g as i64) - smg)) as i32);
                    let hb = clamp_u8_i32((dmb + ((sp.b as i64) - smb)) as i32);
                    let fall = 1000 - (d2 * 1000) / r2;
                    let a = clamp_u8_i32(((fall * 240 * sw) / (1000 * 255)) as i32);
                    surf.set_pixel(
                        px as u32,
                        py as u32,
                        Rgba8::new(lerp_u8(dp.r, hr, a), lerp_u8(dp.g, hg, a), lerp_u8(dp.b, hb, a), dp.a),
                    );
                }
                dx += 1;
            }
        }
        dy += 1;
    }
}

/// Patch Tool: heals active selection region from offset `(src_dx, src_dy)` matching mean luminance.
pub fn patch_selection(surf: &mut Surface, has_sel: bool, sel: &Mask8, src_dx: i32, src_dy: i32) {
    let src_dx = canvas_coord(src_dx);
    let src_dy = canvas_coord(src_dy);
    if !has_sel {
        return;
    }
    let snap = surf.clone_surface();
    let max_x = if surf.w > 0 { (surf.w - 1) as i32 } else { 0 };
    let max_y = if surf.h > 0 { (surf.h - 1) as i32 } else { 0 };
    let mut dsr: i64 = 0; let mut dsg: i64 = 0; let mut dsb: i64 = 0;
    let mut ssr: i64 = 0; let mut ssg: i64 = 0; let mut ssb: i64 = 0;
    let mut cnt: i64 = 0;
    let mut y: u32 = 0;
    while y < surf.h {
        let mut x: u32 = 0;
        while x < surf.w {
            if sel.get(x, y) > 128 {
                let sx = clamp_i32((x as i32) + src_dx, 0, max_x) as u32;
                let sy = clamp_i32((y as i32) + src_dy, 0, max_y) as u32;
                let dp = snap.get_pixel(x, y);
                let sp = snap.get_pixel(sx, sy);
                dsr += dp.r as i64; dsg += dp.g as i64; dsb += dp.b as i64;
                ssr += sp.r as i64; ssg += sp.g as i64; ssb += sp.b as i64;
                cnt += 1;
            }
            x += 1;
        }
        y += 1;
    }
    if cnt == 0 {
        return;
    }
    let br = ((dsr - ssr) * 65) / (cnt * 100);
    let bg = ((dsg - ssg) * 65) / (cnt * 100);
    let bb = ((dsb - ssb) * 65) / (cnt * 100);
    let mut y2: u32 = 0;
    while y2 < surf.h {
        let mut x2: u32 = 0;
        while x2 < surf.w {
            let m = sel.get(x2, y2);
            if m > 0 {
                let sx = clamp_i32((x2 as i32) + src_dx, 0, max_x) as u32;
                let sy = clamp_i32((y2 as i32) + src_dy, 0, max_y) as u32;
                let dp = snap.get_pixel(x2, y2);
                let sp = snap.get_pixel(sx, sy);
                let hr = clamp_u8_i32(((sp.r as i64) + br) as i32);
                let hg = clamp_u8_i32(((sp.g as i64) + bg) as i32);
                let hb = clamp_u8_i32(((sp.b as i64) + bb) as i32);
                surf.set_pixel(
                    x2,
                    y2,
                    Rgba8::new(lerp_u8(dp.r, hr, m), lerp_u8(dp.g, hg, m), lerp_u8(dp.b, hb, m), dp.a),
                );
            }
            x2 += 1;
        }
        y2 += 1;
    }
}

/// Red Eye Removal: neutralizes overly saturated red pupils while protecting specular catchlights.
pub fn red_eye_remove(surf: &mut Surface, cx: i32, cy: i32, radius: u32, darken_pct: u8) {
    let cx = canvas_coord(cx);
    let cy = canvas_coord(cy);
    let r = clamp_u32(radius, 4, MAX_DIM) as i32;
    let r2 = (r as i64) * (r as i64);
    let dark_bp = 10000 - (clamp_u32(darken_pct as u32, 10, 95) as i64) * 65;
    let w_i = surf.w as i32;
    let h_i = surf.h as i32;
    let mut dy: i32 = 0 - r;
    while dy <= r {
        let py = cy + dy;
        if py >= 0 && py < h_i {
            let mut dx: i32 = 0 - r;
            while dx <= r {
                let px = cx + dx;
                let d2 = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
                if px >= 0 && px < w_i && d2 <= r2 {
                    let p = surf.get_pixel(px as u32, py as u32);
                    let sum_gb = (p.g as i64) + (p.b as i64);
                    // avg_gb * 1.35 + 18 == (sum_gb * 135) / 200 + 18
                    if (p.r as i64) * 200 > sum_gb * 135 + 3600 && sum_gb < 390 {
                        let base = (sum_gb * 4 + (p.r as i64) * 2) / 10;
                        let lum = clamp_u8_i32(((base * dark_bp) / 10000) as i32);
                        surf.set_pixel(px as u32, py as u32, Rgba8::new(lum, lum, lum, p.a));
                    }
                }
                dx += 1;
            }
        }
        dy += 1;
    }
}

/// Mixer Brush: stateful wet pigment brush blending reservoir color with canvas paint.
pub fn mixer_brush_stroke(
    surf: &mut Surface,
    ax_x16: i32,
    ay_x16: i32,
    bx_x16: i32,
    by_x16: i32,
    radius: u32,
    reservoir: &mut Rgba8,
    fg: Rgba8,
    dyn_cfg: BrushDynamicsFp,
    has_sel: bool,
    sel: &Mask8,
) {
    let ax_x16 = canvas_coord_x16(ax_x16);
    let ay_x16 = canvas_coord_x16(ay_x16);
    let bx_x16 = canvas_coord_x16(bx_x16);
    let by_x16 = canvas_coord_x16(by_x16);
    let r = clamp_u32(radius, 2, MAX_DIM) as i32;
    let r64 = r as i64;
    let r2 = r64 * r64;
    let wet = clamp_u32(dyn_cfg.wet_pct, 5, 98) as i64;
    let load = clamp_u32(dyn_cfg.load_pct, 5, 98) as i64;
    let mix = clamp_u32(dyn_cfg.mix_pct, 0, 100) as i64;
    let ddx = ((bx_x16 - ax_x16) / 16) as i64;
    let ddy = ((by_x16 - ay_x16) / 16) as i64;
    let mut dist = isqrt_u64((ddx * ddx + ddy * ddy) as u64) as i64;
    if dist < 1 { dist = 1; }
    let step = if r64 / 2 < 1 { 1 } else { r64 / 2 };
    let w_i = surf.w as i32;
    let h_i = surf.h as i32;
    let pickup = clamp_u8_i32(((wet * 255) / 100) as i32);
    let reload = clamp_u8_i32((((100 - mix) * load * 96) / 10000) as i32);

    let mut i: i64 = 0;
    while i <= dist {
        let cx = (ax_x16 / 16) + round_div_i64(ddx * i, dist) as i32;
        let cy = (ay_x16 / 16) + round_div_i64(ddy * i, dist) as i32;
        if cx >= 0 && cy >= 0 && cx < w_i && cy < h_i {
            let under = surf.get_pixel(cx as u32, cy as u32);
            reservoir.r = lerp_u8(lerp_u8(reservoir.r, under.r, pickup), fg.r, reload);
            reservoir.g = lerp_u8(lerp_u8(reservoir.g, under.g, pickup), fg.g, reload);
            reservoir.b = lerp_u8(lerp_u8(reservoir.b, under.b, pickup), fg.b, reload);
            reservoir.a = 255;
        }
        let mut dy: i32 = 0 - r;
        while dy <= r {
            let py = cy + dy;
            if py >= 0 && py < h_i {
                let mut dx: i32 = 0 - r;
                while dx <= r {
                    let px = cx + dx;
                    let d2 = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
                    if px >= 0 && px < w_i && d2 <= r2 {
                        let d_x256 = isqrt_u64((d2 as u64) * 65536u64) as i64;
                        let mut fall = 1000 - (d_x256 * 1000) / (r64 * 256);
                        if fall < 0 { fall = 0; }
                        let sw = sel_w(has_sel, sel, px as u32, py as u32) as i64;
                        let a = clamp_u8_i32(((fall * load * 190 * sw) / (1000i64 * 100i64 * 255i64)) as i32);
                        let dst = surf.get_pixel(px as u32, py as u32);
                        let oa = if dst.a > a { dst.a } else { a };
                        surf.set_pixel(
                            px as u32,
                            py as u32,
                            Rgba8::new(
                                lerp_u8(dst.r, reservoir.r, a),
                                lerp_u8(dst.g, reservoir.g, a),
                                lerp_u8(dst.b, reservoir.b, a),
                                oa,
                            ),
                        );
                    }
                    dx += 1;
                }
            }
            dy += 1;
        }
        i += step;
    }
}

/// Art History Brush: painterly impressionist dabs pulling color from `history_snap`.
pub fn art_history_stroke(
    surf: &mut Surface,
    history_snap: &Surface,
    ax_x16: i32,
    ay_x16: i32,
    bx_x16: i32,
    by_x16: i32,
    radius: u32,
    seed: u64,
    has_sel: bool,
    sel: &Mask8,
) {
    let ax_x16 = canvas_coord_x16(ax_x16);
    let ay_x16 = canvas_coord_x16(ay_x16);
    let bx_x16 = canvas_coord_x16(bx_x16);
    let by_x16 = canvas_coord_x16(by_x16);
    let mut rng = Rng::new(seed ^ (((bx_x16 / 16) as u64) << 12) ^ ((by_x16 / 16) as u64));
    let r_x16 = clamp_u32(radius, 3, MAX_DIM) as i64 * 16;
    let ddx = (bx_x16 - ax_x16) as i64;
    let ddy = (by_x16 - ay_x16) as i64;
    let dist_x16 = isqrt_u64((ddx * ddx + ddy * ddy) as u64) as i64;
    let step_den = if (r_x16 * 45) / 100 < 16 { 16 } else { (r_x16 * 45) / 100 };
    let dabs = clamp_i32(((dist_x16 + step_den - 1) / step_den) as i32, 3, 18) as i64;
    let base_ang = atan2_deg_x10(ddy, ddx);
    let max_sx = if history_snap.w > 0 { (history_snap.w - 1) as i32 } else { 0 };
    let max_sy = if history_snap.h > 0 { (history_snap.h - 1) as i32 } else { 0 };
    let w_i = surf.w as i32;
    let h_i = surf.h as i32;

    let mut i: i64 = 0;
    while i < dabs {
        let jx = ((rng.signed_bp() as i64) * r_x16 * 7) / 100000;
        let jy = ((rng.signed_bp() as i64) * r_x16 * 7) / 100000;
        let cx_x16 = (ax_x16 as i64) + (ddx * i) / dabs + jx;
        let cy_x16 = (ay_x16 as i64) + (ddy * i) / dabs + jy;
        let sx = clamp_i32(round_div_i64(cx_x16, 16) as i32, 0, max_sx) as u32;
        let sy = clamp_i32(round_div_i64(cy_x16, 16) as i32, 0, max_sy) as u32;
        let col = history_snap.get_pixel(sx, sy);
        let mut rx_x16 = (r_x16 * (450 + ((rng.next_bp() as i64) * 650) / 10000)) / 1000;
        if rx_x16 < 24 { rx_x16 = 24; }
        let mut ry_x16 = (rx_x16 * (280 + ((rng.next_bp() as i64) * 350) / 10000)) / 1000;
        if ry_x16 < 16 { ry_x16 = 16; }
        let ang_x10 = base_ang + (rng.signed_bp() * 315) / 10000;
        let sa = sin_deg_x10_fp(ang_x10) as i64;
        let ca = cos_deg_x10_fp(ang_x10) as i64;
        let bnd = ((rx_x16 + 15) / 16) as i32 + 1;
        let icx = round_div_i64(cx_x16, 16) as i32;
        let icy = round_div_i64(cy_x16, 16) as i32;
        let mut dy: i32 = 0 - bnd;
        while dy <= bnd {
            let py = icy + dy;
            if py >= 0 && py < h_i {
                let mut dx: i32 = 0 - bnd;
                while dx <= bnd {
                    let px = icx + dx;
                    if px >= 0 && px < w_i {
                        let lx_x16 = ((dx as i64) * 16 * ca + (dy as i64) * 16 * sa) / 10000;
                        let ly_x16 = (((0 - dx) as i64) * 16 * sa + (dy as i64) * 16 * ca) / 10000;
                        let nx = (lx_x16 * 1000) / rx_x16;
                        let ny = (ly_x16 * 1000) / ry_x16;
                        let n2 = nx * nx + ny * ny;
                        if n2 <= 1000000 {
                            let sw = sel_w(has_sel, sel, px as u32, py as u32) as i64;
                            let a = clamp_u8_i32((((1000000 - n2) * 210 * sw) / (1000000i64 * 255i64)) as i32);
                            let dst = surf.get_pixel(px as u32, py as u32);
                            let oa = if dst.a > a { dst.a } else { a };
                            surf.set_pixel(
                                px as u32,
                                py as u32,
                                Rgba8::new(lerp_u8(dst.r, col.r, a), lerp_u8(dst.g, col.g, a), lerp_u8(dst.b, col.b, a), oa),
                            );
                        }
                    }
                    dx += 1;
                }
            }
            dy += 1;
        }
        i += 1;
    }
}

/// Color Replacement Brush: replaces hue/saturation toward `fg` while preserving pixel luminance.
pub fn color_replacement_stroke(
    surf: &mut Surface,
    cx: i32,
    cy: i32,
    radius: u32,
    fg: Rgba8,
    tolerance: u8,
    has_sel: bool,
    sel: &Mask8,
) {
    let cx = canvas_coord(cx);
    let cy = canvas_coord(cy);
    let r = clamp_u32(radius, 2, MAX_DIM) as i32;
    let r2 = (r as i64) * (r as i64);
    let max_x = if surf.w > 0 { (surf.w - 1) as i32 } else { 0 };
    let max_y = if surf.h > 0 { (surf.h - 1) as i32 } else { 0 };
    let center = surf.get_pixel(clamp_i32(cx, 0, max_x) as u32, clamp_i32(cy, 0, max_y) as u32);
    let fh = rgb_to_hsl(fg.r, fg.g, fg.b);
    let tol = (if tolerance < 8 { 8 } else { tolerance } as u32) * 3;
    let w_i = surf.w as i32;
    let h_i = surf.h as i32;
    let mut dy: i32 = 0 - r;
    while dy <= r {
        let py = cy + dy;
        if py >= 0 && py < h_i {
            let mut dx: i32 = 0 - r;
            while dx <= r {
                let px = cx + dx;
                let d2 = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
                if px >= 0 && px < w_i && d2 <= r2 {
                    let dst = surf.get_pixel(px as u32, py as u32);
                    let diff = abs_i32((dst.r as i32) - (center.r as i32))
                        + abs_i32((dst.g as i32) - (center.g as i32))
                        + abs_i32((dst.b as i32) - (center.b as i32));
                    if diff <= tol {
                        let dh = rgb_to_hsl(dst.r, dst.g, dst.b);
                        let (rr, rg, rb) = hsl_to_rgb(Hsl { h: fh.h, s: fh.s, l: dh.l });
                        let sw = sel_w(has_sel, sel, px as u32, py as u32);
                        surf.set_pixel(
                            px as u32,
                            py as u32,
                            Rgba8::new(lerp_u8(dst.r, rr, sw), lerp_u8(dst.g, rg, sw), lerp_u8(dst.b, rb, sw), dst.a),
                        );
                    }
                }
                dx += 1;
            }
        }
        dy += 1;
    }
}

fn luma_clamped(surf: &Surface, px: i32, py: i32) -> i32 {
    let max_x = if surf.w > 0 { (surf.w - 1) as i32 } else { 0 };
    let max_y = if surf.h > 0 { (surf.h - 1) as i32 } else { 0 };
    let p = surf.get_pixel(clamp_i32(px, 0, max_x) as u32, clamp_i32(py, 0, max_y) as u32);
    luma_u8(p.r, p.g, p.b) as i32
}

/// Magnetic Lasso: snaps `(x_x16, y_x16)` to strongest local Sobel edge within `search_radius`.
pub fn magnetic_lasso_snap(surf: &Surface, x_x16: i32, y_x16: i32, search_radius: i32) -> Point {
    let x_x16 = canvas_coord_x16(x_x16);
    let y_x16 = canvas_coord_x16(y_x16);
    let cx = round_div_i64(x_x16 as i64, 16) as i32;
    let cy = round_div_i64(y_x16 as i64, 16) as i32;
    let r = clamp_i32(search_radius, 2, 24);
    let r2 = (r as i64) * (r as i64);
    let mut best_x = x_x16;
    let mut best_y = y_x16;
    let mut best_g: i32 = -1;
    let w_i = surf.w as i32;
    let h_i = surf.h as i32;
    let mut dy: i32 = 0 - r;
    while dy <= r {
        let py = cy + dy;
        if py > 0 && py < h_i - 1 {
            let mut dx: i32 = 0 - r;
            while dx <= r {
                let px = cx + dx;
                let d2 = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
                if px > 0 && px < w_i - 1 && d2 <= r2 {
                    let gx = 0 - luma_clamped(surf, px - 1, py - 1) + luma_clamped(surf, px + 1, py - 1)
                        - 2 * luma_clamped(surf, px - 1, py) + 2 * luma_clamped(surf, px + 1, py)
                        - luma_clamped(surf, px - 1, py + 1) + luma_clamped(surf, px + 1, py + 1);
                    let gy = 0 - luma_clamped(surf, px - 1, py - 1) - 2 * luma_clamped(surf, px, py - 1) - luma_clamped(surf, px + 1, py - 1)
                        + luma_clamped(surf, px - 1, py + 1) + 2 * luma_clamped(surf, px, py + 1) + luma_clamped(surf, px + 1, py + 1);
                    let dist_pen = (abs_i32(dx) + abs_i32(dy)) as i32 * 2;
                    let g = (abs_i32(gx) + abs_i32(gy)) as i32 - dist_pen;
                    if g > best_g {
                        best_g = g;
                        best_x = px * 16;
                        best_y = py * 16;
                    }
                }
                dx += 1;
            }
        }
        dy += 1;
    }
    Point { x: best_x, y: best_y }
}

/// Fixed-point Free Transform parameters (`tx_x16/ty_x16` in 1/16 px, `scale_*_fp` = 10000 => 1.0x, `rotate/skew_x10` in 0.1 deg).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransformParamsFp {
    pub tx_x16: i32,
    pub ty_x16: i32,
    pub scale_x_fp: i32,
    pub scale_y_fp: i32,
    pub rotate_x10: i32,
    pub skew_x_x10: i32,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl TransformParamsFp {
    pub fn identity() -> TransformParamsFp {
        TransformParamsFp {
            tx_x16: 0,
            ty_x16: 0,
            scale_x_fp: 10000,
            scale_y_fp: 10000,
            rotate_x10: 0,
            skew_x_x10: 0,
            flip_h: false,
            flip_v: false,
        }
    }

    pub fn is_identity(self) -> bool {
        abs_i32(self.tx_x16) == 0
            && abs_i32(self.ty_x16) == 0
            && abs_i32(self.scale_x_fp - 10000) <= 10
            && abs_i32(self.scale_y_fp - 10000) <= 10
            && abs_i32(self.rotate_x10) == 0
            && abs_i32(self.skew_x_x10) == 0
            && !self.flip_h
            && !self.flip_v
    }
}

fn bilerp_ch(a: u8, b: u8, c: u8, d: u8, fx: i64, fy: i64) -> u8 {
    let ifx = 256 - fx;
    let ify = 256 - fy;
    let top = (a as i64) * ifx + (b as i64) * fx;
    let bot = (c as i64) * ifx + (d as i64) * fx;
    let val = (top * ify + bot * fy + 32768) / 65536;
    clamp_u8_i32(val as i32)
}

/// Bilinear inverse-mapped Free Transform producing an `out_w × out_h` surface.
pub fn apply_free_transform(src: &Surface, out_w: u32, out_h: u32, tf: TransformParamsFp) -> Surface {
    let mut dst = Surface::new(out_w, out_h, Rgba8::transparent());
    let cx_x16 = (out_w as i64) * 8;
    let cy_x16 = (out_h as i64) * 8;
    let scx_x256 = (src.w as i64) * 128;
    let scy_x256 = (src.h as i64) * 128;
    let sr = sin_deg_x10_fp(0 - tf.rotate_x10) as i64;
    let cr = cos_deg_x10_fp(0 - tf.rotate_x10) as i64;
    let sx = if tf.flip_h { 0 - (tf.scale_x_fp as i64) } else { tf.scale_x_fp as i64 };
    let sy = if tf.flip_v { 0 - (tf.scale_y_fp as i64) } else { tf.scale_y_fp as i64 };
    let sx_safe = if (if sx < 0 { 0 - sx } else { sx }) < 100 { 10000 } else { sx };
    let sy_safe = if (if sy < 0 { 0 - sy } else { sy }) < 100 { 10000 } else { sy };
    let skew = tan_deg_x10_fp(0 - tf.skew_x_x10) as i64;
    let max_sx_x256 = if src.w > 1 { ((src.w - 1) as i64) * 256 } else { 0 };
    let max_sy_x256 = if src.h > 1 { ((src.h - 1) as i64) * 256 } else { 0 };

    let mut y: u32 = 0;
    while y < out_h {
        let dy_x16 = (y as i64) * 16 - cy_x16 - (tf.ty_x16 as i64);
        let mut x: u32 = 0;
        while x < out_w {
            let dx_x16 = (x as i64) * 16 - cx_x16 - (tf.tx_x16 as i64);
            let rx_x16 = (dx_x16 * cr - dy_x16 * sr) / 10000;
            let ry_x16 = (dx_x16 * sr + dy_x16 * cr) / 10000;
            let ux_pre = rx_x16 + (skew * ry_x16) / 10000;
            let ux_x256 = (ux_pre * 160000) / sx_safe + scx_x256;
            let uy_x256 = (ry_x16 * 160000) / sy_safe + scy_x256;
            if ux_x256 >= 0 && uy_x256 >= 0 && ux_x256 < max_sx_x256 && uy_x256 < max_sy_x256 {
                let x0 = (ux_x256 / 256) as u32;
                let y0 = (uy_x256 / 256) as u32;
                let fx = ux_x256 % 256;
                let fy = uy_x256 % 256;
                let p00 = src.get_pixel(x0, y0);
                let p10 = src.get_pixel(x0 + 1, y0);
                let p01 = src.get_pixel(x0, y0 + 1);
                let p11 = src.get_pixel(x0 + 1, y0 + 1);
                dst.set_pixel(
                    x,
                    y,
                    Rgba8::new(
                        bilerp_ch(p00.r, p10.r, p01.r, p11.r, fx, fy),
                        bilerp_ch(p00.g, p10.g, p01.g, p11.g, fx, fy),
                        bilerp_ch(p00.b, p10.b, p01.b, p11.b, fx, fy),
                        bilerp_ch(p00.a, p10.a, p01.a, p11.a, fx, fy),
                    ),
                );
            }
            x += 1;
        }
        y += 1;
    }
    dst
}

/// Editable cubic Bezier anchor node in 1/16-pixel fixed-point coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BezierNodeFp {
    pub x_x16: i32,
    pub y_x16: i32,
    pub in_dx_x16: i32,
    pub in_dy_x16: i32,
    pub out_dx_x16: i32,
    pub out_dy_x16: i32,
}

#[derive(Clone, Debug)]
pub struct PolylineFp {
    pub xs_x16: Vec<i32>,
    pub ys_x16: Vec<i32>,
}

/// Flattens a cubic Bezier path into 1/16-pixel polyline vertices via `crate::rt_core::geom::eval_cubic_bezier`.
pub fn flatten_cubic_bezier(nodes: &[BezierNodeFp], closed: bool, steps_per_seg: u32) -> PolylineFp {
    let mut xs_x16: Vec<i32> = Vec::new();
    let mut ys_x16: Vec<i32> = Vec::new();
    let n = nodes.len();
    if n == 0 {
        return PolylineFp { xs_x16, ys_x16 };
    }
    if n == 1 {
        xs_x16.push(nodes[0].x_x16);
        ys_x16.push(nodes[0].y_x16);
        return PolylineFp { xs_x16, ys_x16 };
    }
    let segs = if closed { n } else { n - 1 };
    let steps = if steps_per_seg < 4 { 4 } else { steps_per_seg };
    let mut i: usize = 0;
    while i < segs {
        let next = if i + 1 < n { i + 1 } else { 0 };
        let a = nodes[i];
        let b = nodes[next];
        let p0 = Point { x: a.x_x16, y: a.y_x16 };
        let p1 = Point { x: a.x_x16 + a.out_dx_x16, y: a.y_x16 + a.out_dy_x16 };
        let p2 = Point { x: b.x_x16 + b.in_dx_x16, y: b.y_x16 + b.in_dy_x16 };
        let p3 = Point { x: b.x_x16, y: b.y_x16 };
        let mut s: u32 = 0;
        while s < steps {
            let t_fp = (s * 10000u32) / steps;
            let pt = eval_cubic_bezier(p0, p1, p2, p3, t_fp);
            xs_x16.push(pt.x);
            ys_x16.push(pt.y);
            s += 1;
        }
        i += 1;
    }
    let last = if closed { nodes[0] } else { nodes[n - 1] };
    xs_x16.push(last.x_x16);
    ys_x16.push(last.y_x16);
    PolylineFp { xs_x16, ys_x16 }
}

pub fn stroke_bezier_path(
    surf: &mut Surface,
    nodes: &[BezierNodeFp],
    closed: bool,
    color: Rgba8,
    radius: u32,
    has_sel: bool,
    sel: &Mask8,
) {
    let flat = flatten_cubic_bezier(nodes, closed, 24);
    stroke_polygon_path_fp(surf, flat.xs_x16.as_slice(), flat.ys_x16.as_slice(), closed, color, radius, has_sel, sel);
}

pub fn fill_bezier_path(
    surf: &mut Surface,
    nodes: &[BezierNodeFp],
    closed: bool,
    color: Rgba8,
    has_sel: bool,
    sel: &Mask8,
) {
    let flat = flatten_cubic_bezier(nodes, closed, 24);
    fill_polygon_path_fp(surf, flat.xs_x16.as_slice(), flat.ys_x16.as_slice(), color, has_sel, sel);
}

pub fn bezier_to_mask(w: u32, h: u32, nodes: &[BezierNodeFp], closed: bool) -> Mask8 {
    let flat = flatten_cubic_bezier(nodes, closed, 24);
    rasterize_polygon_mask_fp(w, h, flat.xs_x16.as_slice(), flat.ys_x16.as_slice())
}

/// Evaluates monotone cubic Hermite (Fritsch-Carlson) interpolation into a 256-entry LUT.
/// Pure fixed-point `i64` arithmetic scaled by `SCALE = 10000`.
pub fn build_curves_lut(xs_in: &[u8], ys_in: &[u8]) -> Vec<u8> {
    let raw_n = if xs_in.len() < ys_in.len() { xs_in.len() } else { ys_in.len() };
    let mut sx: Vec<u8> = Vec::new();
    let mut sy: Vec<u8> = Vec::new();
    let mut k: usize = 0;
    while k < raw_n {
        sx.push(xs_in[k]);
        sy.push(ys_in[k]);
        k += 1;
    }
    // Sort by x (insertion sort)
    let mut i: usize = 1;
    while i < sx.len() {
        let kx = sx[i];
        let ky = sy[i];
        let mut j = i;
        while j > 0 && sx[j - 1] > kx {
            sx[j] = sx[j - 1];
            sy[j] = sy[j - 1];
            j -= 1;
        }
        sx[j] = kx;
        sy[j] = ky;
        i += 1;
    }
    // Deduplicate equal x values
    let mut xs: Vec<i64> = Vec::new();
    let mut ys: Vec<i64> = Vec::new();
    let mut u: usize = 0;
    while u < sx.len() {
        if xs.len() == 0 || (sx[u] as i64) != xs[xs.len() - 1] {
            xs.push(sx[u] as i64);
            ys.push(sy[u] as i64);
        }
        u += 1;
    }
    if xs.len() < 2 {
        xs = Vec::new();
        ys = Vec::new();
        xs.push(0); ys.push(0);
        xs.push(255); ys.push(255);
    }
    let n = xs.len();
    let scale: i64 = 10000;
    let mut d: Vec<i64> = Vec::with_capacity(n - 1);
    let mut di: usize = 0;
    while di < n - 1 {
        let mut h = xs[di + 1] - xs[di];
        if h < 1 { h = 1; }
        d.push(((ys[di + 1] - ys[di]) * scale) / h);
        di += 1;
    }
    let mut m: Vec<i64> = Vec::with_capacity(n);
    m.push(d[0]);
    let mut mi: usize = 1;
    while mi < n - 1 {
        if (d[mi - 1] <= 0 && d[mi] >= 0) || (d[mi - 1] >= 0 && d[mi] <= 0) {
            m.push(0);
        } else {
            m.push((d[mi - 1] + d[mi]) / 2);
        }
        mi += 1;
    }
    m.push(d[n - 2]);

    let mut ci: usize = 0;
    while ci < n - 1 {
        let dc = d[ci];
        if dc == 0 {
            m[ci] = 0;
            m[ci + 1] = 0;
        } else {
            // a, b scaled by 1000
            let a = (m[ci] * 1000) / dc;
            let b = (m[ci + 1] * 1000) / dc;
            let s = a * a + b * b;
            if s > 9000000 {
                let root = isqrt_u64(s as u64) as i64;
                if root > 0 {
                    let tau_x1000 = 3000000 / root;
                    m[ci] = (tau_x1000 * a * dc) / 1000000;
                    m[ci + 1] = (tau_x1000 * b * dc) / 1000000;
                }
            }
        }
        ci += 1;
    }

    let mut lut: Vec<u8> = Vec::with_capacity(256);
    let mut x: i64 = 0;
    while x < 256 {
        if x <= xs[0] {
            lut.push(clamp_u8_i32(ys[0] as i32));
        } else if x >= xs[n - 1] {
            lut.push(clamp_u8_i32(ys[n - 1] as i32));
        } else {
            let mut seg: usize = 0;
            let mut si: usize = 0;
            while si < n - 1 {
                if x >= xs[si] && x <= xs[si + 1] {
                    seg = si;
                    break;
                }
                si += 1;
            }
            let mut h = xs[seg + 1] - xs[seg];
            if h < 1 { h = 1; }
            // t in 0..=1000
            let t = ((x - xs[seg]) * 1000) / h;
            let t2 = (t * t) / 1000;
            let t3 = (t2 * t) / 1000;
            let h00 = 2 * t3 - 3 * t2 + 1000;
            let h10 = t3 - 2 * t2 + t;
            let h01 = 0 - 2 * t3 + 3 * t2;
            let h11 = t3 - t2;
            let y0 = ys[seg] * scale;
            let y1 = ys[seg + 1] * scale;
            let val_s = (h00 * y0 + h10 * h * m[seg] + h01 * y1 + h11 * h * m[seg + 1]) / 1000;
            lut.push(clamp_u8_i32(round_div_i64(val_s, scale) as i32));
        }
        x += 1;
    }
    lut
}

/// Identity-safe lookup helper (clamps index and falls back to `v` if LUT short).
pub fn lut_at(lut: &[u8], v: u8) -> u8
{
    let idx = v as usize;
    if idx < lut.len() { lut[idx] } else { v }
}

/// Applies RGB + R/G/B curve spline LUTs to `surf` respecting active selection.
pub fn apply_curves_luts(
    surf: &mut Surface,
    lut0: &[u8],
    lut1: &[u8],
    lut2: &[u8],
    lut3: &[u8],
    has_sel: bool,
    sel: &Mask8,
) {
    let mut y: u32 = 0;
    while y < surf.h {
        let mut x: u32 = 0;
        while x < surf.w {
            let w = sel_w(has_sel, sel, x, y);
            if w > 0 {
                let p = surf.get_pixel(x, y);
                let nr = lut_at(lut1, lut_at(lut0, p.r));
                let ng = lut_at(lut2, lut_at(lut0, p.g));
                let nb = lut_at(lut3, lut_at(lut0, p.b));
                surf.set_pixel(x, y, Rgba8::new(lerp_u8(p.r, nr, w), lerp_u8(p.g, ng, w), lerp_u8(p.b, nb, w), p.a));
            }
            x += 1;
        }
        y += 1;
    }
}
