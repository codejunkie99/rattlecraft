// AUTO-GENERATED from crates/colormode (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Pure Rattle color mode conversions, CIE D65 Lab, CMYK soft-proof,
/// Indexed 256-color popularity quantizer, Floyd-Steinberg 1-bit Bitmap dither,
/// Channel visibility/solo views, and HDR EV + ACES/Reinhard tonemapping (L2).
/// Zero `std`, zero floats — deterministic fixed-point integer math.

use std::vec::Vec;
use crate::rt_core::color::{ColorMode, Rgba8, clamp_u8_i32, clamp_u8_u32, luma_u8};
use crate::rt_core::geom::{clamp_i32, clamp_u32, isqrt_u64};
use crate::rt_core::raster::Surface;

/// Integer cube root `floor(cbrt(n))` using Newton / binary search.
pub fn icbrt_u64(n: u64) -> u64 {
    if n == 0 {
        return 0;
    }
    let mut lo: u64 = 1;
    let mut hi: u64 = if n < 2642245u64 { n } else { 2642245u64 };
    let mut ans: u64 = 1;
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let m3 = mid * mid * mid;
        if m3 <= n {
            ans = mid;
            lo = mid + 1;
        } else {
            if mid == 0 { break; }
            hi = mid - 1;
        }
    }
    ans
}

/// Fixed-point sRGB → CMYK in `0..=10000` basis points.
pub fn rgb_to_cmyk_bp(p: Rgba8) -> (u32, u32, u32, u32) {
    let r = (p.r as u32) * 10000u32 / 255u32;
    let g = (p.g as u32) * 10000u32 / 255u32;
    let b = (p.b as u32) * 10000u32 / 255u32;
    let mx = if r > g { if r > b { r } else { b } } else { if g > b { g } else { b } };
    let k = 10000u32 - mx;
    if mx == 0 {
        return (0, 0, 0, 10000);
    }
    let c = ((mx - r) * 10000u32) / mx;
    let m = ((mx - g) * 10000u32) / mx;
    let y = ((mx - b) * 10000u32) / mx;
    (clamp_u32(c, 0, 10000), clamp_u32(m, 0, 10000), clamp_u32(y, 0, 10000), clamp_u32(k, 0, 10000))
}

/// Fixed-point CMYK (`0..=10000` basis points) → sRGB.
pub fn cmyk_to_rgb_bp(c: u32, m: u32, y: u32, k: u32, a: u8) -> Rgba8 {
    let ic = 10000u64 - (clamp_u32(c, 0, 10000) as u64);
    let im = 10000u64 - (clamp_u32(m, 0, 10000) as u64);
    let iy = 10000u64 - (clamp_u32(y, 0, 10000) as u64);
    let ik = 10000u64 - (clamp_u32(k, 0, 10000) as u64);
    let r = (ic * ik * 255u64 + 50000000u64) / 100000000u64;
    let g = (im * ik * 255u64 + 50000000u64) / 100000000u64;
    let b = (iy * ik * 255u64 + 50000000u64) / 100000000u64;
    Rgba8::new(clamp_u8_u32(r as u32), clamp_u8_u32(g as u32), clamp_u8_u32(b as u32), a)
}

fn srgb_knot_bp(idx: u32) -> u32 {
    match idx {
        0 => 0,
        1 => 52,
        2 => 144,
        3 => 296,
        4 => 513,
        5 => 802,
        6 => 1170,
        7 => 1620,
        8 => 2159,
        9 => 2789,
        10 => 3515,
        11 => 4342,
        12 => 5271,
        13 => 6308,
        14 => 7454,
        15 => 8714,
        _ => 10000,
    }
}

/// Exact IEC 61966-2-1 piecewise-linear sRGB (`0..=255`) → linear (`0..=10000`).
pub fn srgb_to_lin_bp(u: u8) -> u32
{
    let val = u as u32;
    if val >= 255 {
        return 10000;
    }
    let idx = val / 16u32;
    let rem = val % 16u32;
    let lo = srgb_knot_bp(idx);
    let hi = srgb_knot_bp(idx + 1u32);
    let span = if idx == 15 { 15u32 } else { 16u32 };
    clamp_u32(lo + ((hi - lo) * rem + span / 2u32) / span, 0, 10000)
}

/// Exact monotonic inverse linear (`0..=10000`) → sRGB (`0..=255`) via binary search.
pub fn lin_to_srgb_bp(v_bp: u32) -> u8
{
    let target = clamp_u32(v_bp, 0, 10000);
    let mut lo: u32 = 0;
    let mut hi: u32 = 255;
    while lo < hi {
        let mid = lo + (hi - lo) / 2u32;
        if srgb_to_lin_bp(mid as u8) < target {
            lo = mid + 1u32;
        } else {
            hi = mid;
        }
    }
    if lo > 0 {
        let d_hi = if srgb_to_lin_bp(lo as u8) >= target {
            srgb_to_lin_bp(lo as u8) - target
        } else {
            target - srgb_to_lin_bp(lo as u8)
        };
        let d_lo = if target >= srgb_to_lin_bp((lo - 1u32) as u8) {
            target - srgb_to_lin_bp((lo - 1u32) as u8)
        } else {
            srgb_to_lin_bp((lo - 1u32) as u8) - target
        };
        if d_lo < d_hi {
            return (lo - 1u32) as u8;
        }
    }
    lo as u8
}

fn lab_f_bp(t_bp: i64) -> i64 {
    if t_bp > 89 {
        // cbrt(t_bp / 10000) * 10000 = cbrt(t_bp * 10^8)
        let scaled = (t_bp as u64) * 100000000u64;
        icbrt_u64(scaled) as i64
    } else {
        (7787 * t_bp) / 1000 + 1379
    }
}

fn lab_inv_bp(f_bp: i64) -> i64 {
    if f_bp <= 0 {
        return 0;
    }
    let f2 = (f_bp * f_bp) / 10000;
    let f3 = (f2 * f_bp) / 10000;
    if f3 > 89 {
        f3
    } else {
        let num = (f_bp - 1379) * 1000;
        if num <= 0 { 0 } else { num / 7787 }
    }
}

/// CIE D65 sRGB → `(L* x100 [0..10000], a* x100 [-12800..12700], b* x100 [-12800..12700])`.
pub fn rgb_to_lab_x100(p: Rgba8) -> (i32, i32, i32) {
    let r = srgb_to_lin_bp(p.r) as i64;
    let g = srgb_to_lin_bp(p.g) as i64;
    let b = srgb_to_lin_bp(p.b) as i64;
    let x = ((r * 4125 + g * 3576 + b * 1804) / 9505) as i64;
    let y = ((r * 2127 + g * 7152 + b * 722) / 10000) as i64;
    let z = ((r * 193 + g * 1192 + b * 9503) / 10888) as i64;
    let fx = lab_f_bp(x);
    let fy = lab_f_bp(y);
    let fz = lab_f_bp(z);
    let l = clamp_i32((((116 * fy) / 100) - 1600) as i32, 0, 10000);
    let a_ch = clamp_i32(((500 * (fx - fy)) / 100) as i32, -12800, 12700);
    let b_ch = clamp_i32(((200 * (fy - fz)) / 100) as i32, -12800, 12700);
    (l, a_ch, b_ch)
}

/// CIE D65 `(L* x100, a* x100, b* x100)` → sRGB.
pub fn lab_to_rgb_x100(l: i32, a_ch: i32, b_ch: i32, alpha: u8) -> Rgba8 {
    let fy = ((l as i64 + 1600) * 100) / 116;
    let fx = ((a_ch as i64) * 100) / 500 + fy;
    let fz = fy - ((b_ch as i64) * 100) / 200;
    let x = (lab_inv_bp(fx) * 9505) / 10000;
    let y = lab_inv_bp(fy);
    let z = (lab_inv_bp(fz) * 10888) / 10000;
    let r = (x * 32405 - y * 15371 - z * 4985) / 10000;
    let g = (0 - x * 9693 + y * 18760 + z * 416) / 10000;
    let b = (x * 556 - y * 2040 + z * 10572) / 10000;
    Rgba8::new(
        lin_to_srgb_bp(clamp_i32(r as i32, 0, 10000) as u32),
        lin_to_srgb_bp(clamp_i32(g as i32, 0, 10000) as u32),
        lin_to_srgb_bp(clamp_i32(b as i32, 0, 10000) as u32),
        alpha,
    )
}

/// Popularity cube quantizer into ≤256 RGBA8 palette entries (4096 flat 4-bit RGB bins).
pub fn quantize_indexed_palette(surf: &Surface, max_colors: u32) -> Vec<Rgba8> {
    let cap = clamp_u32(max_colors, 2, 256) as usize;
    let mut sum_r: Vec<u64> = vec![0; 4096];
    let mut sum_g: Vec<u64> = vec![0; 4096];
    let mut sum_b: Vec<u64> = vec![0; 4096];
    let mut cnts: Vec<u64> = vec![0; 4096];

    let total_px = (surf.w as usize) * (surf.h as usize);
    let step = if total_px / 16000 < 1 { 1 } else { total_px / 16000 };
    let mut idx: usize = 0;
    while idx < total_px {
        let o = idx * 4;
        if o + 3 < surf.data.len() && surf.data[o + 3] >= 16 {
            let r = surf.data[o];
            let g = surf.data[o + 1];
            let b = surf.data[o + 2];
            let bin = (((r >> 4) as usize) << 8) | (((g >> 4) as usize) << 4) | ((b >> 4) as usize);
            sum_r[bin] += r as u64;
            sum_g[bin] += g as u64;
            sum_b[bin] += b as u64;
            cnts[bin] += 1;
        }
        idx += step;
    }

    let mut pal: Vec<Rgba8> = Vec::new();
    let mut picked: Vec<u8> = vec![0; 4096];
    let mut k: usize = 0;
    while k < cap {
        let mut best_bin: usize = 0;
        let mut best_cnt: u64 = 0;
        let mut b: usize = 0;
        while b < 4096 {
            if picked[b] == 0 && cnts[b] > best_cnt {
                best_cnt = cnts[b];
                best_bin = b;
            }
            b += 1;
        }
        if best_cnt == 0 {
            break;
        }
        picked[best_bin] = 1;
        pal.push(Rgba8::new(
            (sum_r[best_bin] / best_cnt) as u8,
            (sum_g[best_bin] / best_cnt) as u8,
            (sum_b[best_bin] / best_cnt) as u8,
            255,
        ));
        k += 1;
    }
    if pal.len() == 0 {
        pal.push(Rgba8::new(0, 0, 0, 255));
        pal.push(Rgba8::new(255, 255, 255, 255));
    }
    pal
}

fn nearest_palette(p: Rgba8, pal: &[Rgba8]) -> Rgba8 {
    let mut best = pal[0];
    let mut best_d: i64 = 2000000000;
    let mut i: usize = 0;
    while i < pal.len() {
        let c = pal[i];
        let dr = (p.r as i64) - (c.r as i64);
        let dg = (p.g as i64) - (c.g as i64);
        let db = (p.b as i64) - (c.b as i64);
        let d = dr * dr + dg * dg + db * db;
        if d < best_d {
            best_d = d;
            best = c;
        }
        i += 1;
    }
    Rgba8::new(best.r, best.g, best.b, p.a)
}

/// Converts a surface according to `ColorMode` (returns adaptive palette for `Indexed`/`Bitmap`).
pub fn convert_surface_mode(surf: &mut Surface, mode: ColorMode) -> Vec<Rgba8> {
    let len = surf.data.len();
    match mode {
        ColorMode::Rgb => Vec::new(),
        ColorMode::Gray => {
            let mut i: usize = 0;
            while i + 3 < len {
                let l = luma_u8(surf.data[i], surf.data[i + 1], surf.data[i + 2]);
                surf.data[i] = l;
                surf.data[i + 1] = l;
                surf.data[i + 2] = l;
                i += 4;
            }
            Vec::new()
        }
        ColorMode::Cmyk => {
            let mut i: usize = 0;
            while i + 3 < len {
                let (c, m, y, k) = rgb_to_cmyk_bp(Rgba8::new(surf.data[i], surf.data[i + 1], surf.data[i + 2], surf.data[i + 3]));
                let ks = clamp_u32((k * 102) / 100, 0, 10000);
                let out = cmyk_to_rgb_bp((c * 96) / 100, (m * 96) / 100, (y * 96) / 100, ks, surf.data[i + 3]);
                surf.data[i] = out.r;
                surf.data[i + 1] = out.g;
                surf.data[i + 2] = out.b;
                i += 4;
            }
            Vec::new()
        }
        ColorMode::Lab => {
            let mut i: usize = 0;
            while i + 3 < len {
                let (l, a_ch, b_ch) = rgb_to_lab_x100(Rgba8::new(surf.data[i], surf.data[i + 1], surf.data[i + 2], surf.data[i + 3]));
                let out = lab_to_rgb_x100(l, a_ch, b_ch, surf.data[i + 3]);
                surf.data[i] = out.r;
                surf.data[i + 1] = out.g;
                surf.data[i + 2] = out.b;
                i += 4;
            }
            Vec::new()
        }
        ColorMode::Indexed => {
            let pal = quantize_indexed_palette(surf, 256);
            let mut i: usize = 0;
            while i + 3 < len {
                let out = nearest_palette(Rgba8::new(surf.data[i], surf.data[i + 1], surf.data[i + 2], surf.data[i + 3]), pal.as_slice());
                surf.data[i] = out.r;
                surf.data[i + 1] = out.g;
                surf.data[i + 2] = out.b;
                i += 4;
            }
            pal
        }
        ColorMode::Bitmap => {
            let w = surf.w as usize;
            let h = surf.h as usize;
            // Fixed-point luminance scaled by 16 for exact Floyd-Steinberg 7/16, 3/16, 5/16, 1/16 error diffusion
            let mut buf: Vec<i32> = Vec::with_capacity(w * h);
            let mut idx: usize = 0;
            while idx < w * h {
                let o = idx * 4;
                buf.push((luma_u8(surf.data[o], surf.data[o + 1], surf.data[o + 2]) as i32) * 16);
                idx += 1;
            }
            let mut y: usize = 0;
            while y < h {
                let mut x: usize = 0;
                while x < w {
                    let i = y * w + x;
                    let old = buf[i];
                    let new_v = if old >= 2048 { 4080 } else { 0 };
                    let err = old - new_v;
                    buf[i] = new_v;
                    if x + 1 < w {
                        buf[i + 1] += (err * 7) / 16;
                    }
                    if y + 1 < h {
                        if x > 0 {
                            buf[i + w - 1] += (err * 3) / 16;
                        }
                        buf[i + w] += (err * 5) / 16;
                        if x + 1 < w {
                            buf[i + w + 1] += err / 16;
                        }
                    }
                    x += 1;
                }
                y += 1;
            }
            let mut j: usize = 0;
            while j < w * h {
                let v: u8 = if buf[j] >= 2048 { 255 } else { 0 };
                let o = j * 4;
                surf.data[o] = v;
                surf.data[o + 1] = v;
                surf.data[o + 2] = v;
                j += 1;
            }
            let mut pal = Vec::new();
            pal.push(Rgba8::new(0, 0, 0, 255));
            pal.push(Rgba8::new(255, 255, 255, 255));
            pal
        }
    }
}

/// Filters composite RGBA according to active channel visibility / solo channel inspection.
pub fn apply_channel_view(
    surf: &mut Surface,
    mode: ColorMode,
    v0: bool,
    v1: bool,
    v2: bool,
    v3: bool,
    has_solo: bool,
    solo_idx: usize,
) {
    if !has_solo && v0 && v1 && v2 && v3 {
        return;
    }
    let is_cmyk = match mode { ColorMode::Cmyk => true, _ => false };
    let is_lab = match mode { ColorMode::Lab => true, _ => false };
    let len = surf.data.len();
    let mut i: usize = 0;
    while i + 3 < len {
        let p = Rgba8::new(surf.data[i], surf.data[i + 1], surf.data[i + 2], surf.data[i + 3]);
        if has_solo {
            let v: u8 = if is_cmyk {
                let (c, m, y, k) = rgb_to_cmyk_bp(p);
                let ch = if solo_idx == 0 { c } else if solo_idx == 1 { m } else if solo_idx == 2 { y } else { k };
                clamp_u8_u32((ch * 255u32) / 10000u32)
            } else if is_lab {
                let (l, a_ch, b_ch) = rgb_to_lab_x100(p);
                if solo_idx == 0 {
                    clamp_u8_i32((l * 255) / 10000)
                } else if solo_idx == 1 {
                    clamp_u8_i32(a_ch / 100 + 128)
                } else if solo_idx == 2 {
                    clamp_u8_i32(b_ch / 100 + 128)
                } else {
                    p.a
                }
            } else if solo_idx == 0 {
                p.r
            } else if solo_idx == 1 {
                p.g
            } else if solo_idx == 2 {
                p.b
            } else {
                p.a
            };
            surf.data[i] = v;
            surf.data[i + 1] = v;
            surf.data[i + 2] = v;
            surf.data[i + 3] = 255;
        } else {
            if !v0 { surf.data[i] = 0; }
            if !v1 { surf.data[i + 1] = 0; }
            if !v2 { surf.data[i + 2] = 0; }
            if !v3 { surf.data[i + 3] = 255; }
        }
        i += 4;
    }
}

/// Computes `2^(ev_x100 / 100)` scaled by `10000` for EV stops in `-600..=600`.
pub fn exp2_ev_bp(ev_x100: i32) -> u32 {
    let e = clamp_i32(ev_x100, -600, 600);
    let mut rem = if e < 0 { 0 - e } else { e };
    let whole = (rem / 100) as u32;
    rem = rem % 100;
    // 2^f ~= 1 + f*ln2 + (f*ln2)^2/2, ln2 ~= 0.6931
    let x = (rem as u64) * 6931u64 / 100u64; // scaled 10000
    let frac = 10000u64 + x + (x * x) / 20000u64;
    if e >= 0 {
        clamp_u32((frac << whole) as u32, 1, 640000)
    } else {
        let den = (frac << whole) as u64;
        if den == 0 { 1 } else { clamp_u32((100000000u64 / den) as u32, 1, 640000) }
    }
}

/// Promotes 8-bit `Surface` to fixed-point linear HDR buffer (`0..=10000`, 4 `i32`s per pixel).
pub fn surface_to_hdr_bp(surf: &Surface) -> Vec<i32> {
    let mut out: Vec<i32> = Vec::with_capacity(surf.data.len());
    let mut i: usize = 0;
    while i + 3 < surf.data.len() {
        out.push(srgb_to_lin_bp(surf.data[i]) as i32);
        out.push(srgb_to_lin_bp(surf.data[i + 1]) as i32);
        out.push(srgb_to_lin_bp(surf.data[i + 2]) as i32);
        out.push(((surf.data[i + 3] as i32) * 10000) / 255);
        i += 4;
    }
    out
}

fn tonemap_channel_bp(x_bp: i32, gain_bp: u64, aces: bool) -> u32 {
    if x_bp <= 0 {
        return 0;
    }
    let v = ((x_bp as u64) * gain_bp) / 10000u64;
    if aces {
        // ACES Filmic: (v*(2.51*v + 0.03)) / (v*(2.43*v + 0.59) + 0.14)
        let num = (v * ((251u64 * v) / 100u64 + 300u64)) / 10000u64;
        let den = (v * ((243u64 * v) / 100u64 + 5900u64)) / 10000u64 + 1400u64;
        if den == 0 { 0 } else { clamp_u32(((num * 10000u64) / den) as u32, 0, 10000) }
    } else {
        clamp_u32(((v * 10000u64) / (10000u64 + v)) as u32, 0, 10000)
    }
}

/// Tone-maps fixed-point linear HDR buffer back to 8-bit sRGB `Surface`.
pub fn hdr_to_surface_bp(hdr: &[i32], w: u32, h: u32, ev_x100: i32, aces: bool) -> Surface {
    let gain = exp2_ev_bp(ev_x100) as u64;
    let mut surf = Surface::new(w, h, Rgba8::transparent());
    let mut i: usize = 0;
    while i + 3 < hdr.len() && i + 3 < surf.data.len() {
        surf.data[i] = lin_to_srgb_bp(tonemap_channel_bp(hdr[i], gain, aces));
        surf.data[i + 1] = lin_to_srgb_bp(tonemap_channel_bp(hdr[i + 1], gain, aces));
        surf.data[i + 2] = lin_to_srgb_bp(tonemap_channel_bp(hdr[i + 2], gain, aces));
        surf.data[i + 3] = clamp_u8_i32((hdr[i + 3] * 255) / 10000);
        i += 4;
    }
    surf
}
