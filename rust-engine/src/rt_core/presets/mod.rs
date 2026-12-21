// AUTO-GENERATED from crates/presets (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Pure Rattle preset binary codecs, procedural patterns, gradient rendering,
/// RGGB Bayer RAW linear demosaic, PDF RGB flatten/layout math, and deterministic
/// plugin pixel filter kernels (L3). Zero `std`, zero floats.

use crate::rt_core::algo::{add_noise, apply_adjustment_surface, find_edges_filter, gaussian_blur};
use std::vec::Vec;
use crate::rt_core::color::{Rgba8, clamp_u8_i32, lerp_u8, luma_u8};
use crate::rt_core::colormode::{cmyk_to_rgb_bp, exp2_ev_bp, lin_to_srgb_bp};
use crate::rt_core::doc::AdjustmentParams;
use crate::rt_core::geom::{MAX_DIM, clamp_i32, clamp_u32};
use crate::rt_core::raster::{Mask8, Surface};

fn push_u16_be(out: &mut Vec<u8>, v: u16) {
    out.push(((v >> 8) & 255) as u8);
    out.push((v & 255) as u8);
}

fn push_u32_be(out: &mut Vec<u8>, v: u32) {
    out.push(((v >> 24) & 255) as u8);
    out.push(((v >> 16) & 255) as u8);
    out.push(((v >> 8) & 255) as u8);
    out.push((v & 255) as u8);
}

fn read_u16_be(data: &[u8], off: usize) -> u16 {
    ((data[off] as u16) << 8) | (data[off + 1] as u16)
}

fn read_u32_be(data: &[u8], off: usize) -> u32 {
    ((data[off] as u32) << 24)
        | ((data[off + 1] as u32) << 16)
        | ((data[off + 2] as u32) << 8)
        | (data[off + 3] as u32)
}

fn read_u16_le(data: &[u8], off: usize) -> u16 {
    (data[off] as u16) | ((data[off + 1] as u16) << 8)
}

fn read_u32_le(data: &[u8], off: usize) -> u32 {
    (data[off] as u32)
        | ((data[off + 1] as u32) << 8)
        | ((data[off + 2] as u32) << 16)
        | ((data[off + 3] as u32) << 24)
}

// ---------------------------------------------------------------------------
// 1. Adobe Swatches (.aco v1/v2) binary codec
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct AcoSwatchList {
    pub colors: Vec<Rgba8>,
    pub names_bytes: Vec<u8>,
    pub name_offs: Vec<usize>,
    pub name_lens: Vec<usize>,
}

fn write_aco_section(
    out: &mut Vec<u8>,
    ver: u16,
    colors: &[Rgba8],
    names_bytes: &[u8],
    name_offs: &[usize],
    name_lens: &[usize],
) {
    push_u16_be(out, ver);
    push_u16_be(out, colors.len() as u16);
    let mut i: usize = 0;
    while i < colors.len() {
        let c = colors[i];
        push_u16_be(out, 0);
        push_u16_be(out, (c.r as u16) * 257);
        push_u16_be(out, (c.g as u16) * 257);
        push_u16_be(out, (c.b as u16) * 257);
        push_u16_be(out, 0);
        if ver == 2 {
            let noff = if i < name_offs.len() { name_offs[i] } else { 0 };
            let nlen = if i < name_lens.len() && noff + name_lens[i] <= names_bytes.len() {
                name_lens[i]
            } else {
                0
            };
            push_u32_be(out, (nlen + 1) as u32);
            let mut j: usize = 0;
            while j < nlen {
                push_u16_be(out, names_bytes[noff + j] as u16);
                j += 1;
            }
            push_u16_be(out, 0);
        }
        i += 1;
    }
}

pub fn encode_aco_raw(
    colors: &[Rgba8],
    names_bytes: &[u8],
    name_offs: &[usize],
    name_lens: &[usize],
) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(colors.len() * 24 + 8);
    write_aco_section(&mut out, 1, colors, names_bytes, name_offs, name_lens);
    write_aco_section(&mut out, 2, colors, names_bytes, name_offs, name_lens);
    out
}

pub fn decode_aco_raw(data: &[u8]) -> AcoSwatchList {
    let mut colors: Vec<Rgba8> = Vec::new();
    let mut names_bytes: Vec<u8> = Vec::new();
    let mut name_offs: Vec<usize> = Vec::new();
    let mut name_lens: Vec<usize> = Vec::new();
    let mut off: usize = 0;
    while off + 4 <= data.len() {
        let ver = read_u16_be(data, off);
        let cnt = read_u16_be(data, off + 2) as usize;
        off += 4;
        if ver != 1 && ver != 2 {
            break;
        }
        let mut p_colors: Vec<Rgba8> = Vec::with_capacity(cnt);
        let mut p_names: Vec<u8> = Vec::new();
        let mut p_offs: Vec<usize> = Vec::with_capacity(cnt);
        let mut p_lens: Vec<usize> = Vec::with_capacity(cnt);
        let mut i: usize = 0;
        while i < cnt {
            if off + 10 > data.len() {
                break;
            }
            let cs = read_u16_be(data, off);
            let w = read_u16_be(data, off + 2) as u32;
            let x = read_u16_be(data, off + 4) as u32;
            let y = read_u16_be(data, off + 6) as u32;
            let z = read_u16_be(data, off + 8) as u32;
            off += 10;
            let col = if cs == 2 {
                let c_bp = 10000u32 - (w * 10000u32) / 65535u32;
                let m_bp = 10000u32 - (x * 10000u32) / 65535u32;
                let y_bp = 10000u32 - (y * 10000u32) / 65535u32;
                let k_bp = 10000u32 - (z * 10000u32) / 65535u32;
                cmyk_to_rgb_bp(c_bp, m_bp, y_bp, k_bp, 255)
            } else if cs == 8 {
                let g = ((w * 255u32) / 65535u32) as u8;
                Rgba8::new(g, g, g, 255)
            } else {
                Rgba8::new(
                    ((w * 255u32) / 65535u32) as u8,
                    ((x * 255u32) / 65535u32) as u8,
                    ((y * 255u32) / 65535u32) as u8,
                    255,
                )
            };
            let n_start = p_names.len();
            if ver == 2 && off + 4 <= data.len() {
                let nlen = read_u32_be(data, off) as usize;
                off += 4;
                if off + nlen * 2 <= data.len() {
                    let mut j: usize = 0;
                    while j < nlen {
                        let u = read_u16_be(data, off + j * 2);
                        if u != 0 && u < 128 {
                            p_names.push(u as u8);
                        }
                        j += 1;
                    }
                    off += nlen * 2;
                }
            }
            p_colors.push(col);
            p_offs.push(n_start);
            p_lens.push(p_names.len() - n_start);
            i += 1;
        }
        if ver == 2 || colors.len() == 0 {
            colors = p_colors;
            names_bytes = p_names;
            name_offs = p_offs;
            name_lens = p_lens;
        }
    }
    AcoSwatchList { colors, names_bytes, name_offs, name_lens }
}

// ---------------------------------------------------------------------------
// 2. Gradient Preset Stop Renderer
// ---------------------------------------------------------------------------

pub fn render_gradient_stops(
    surf: &mut Surface,
    pos: &[u8],
    rs: &[u8],
    gs: &[u8],
    bs: &[u8],
    as_: &[u8],
    vertical: bool,
) {
    let n = pos.len();
    if n < 2 || rs.len() < n || gs.len() < n || bs.len() < n || as_.len() < n {
        return;
    }
    let w_den = if surf.w == 0 { 1u32 } else { surf.w };
    let h_den = if surf.h == 0 { 1u32 } else { surf.h };
    let mut y: u32 = 0;
    while y < surf.h {
        let mut x: u32 = 0;
        while x < surf.w {
            let t = if vertical {
                clamp_u8_i32((((y * 255u32) + h_den / 2) / h_den) as i32)
            } else {
                clamp_u8_i32((((x * 255u32) + w_den / 2) / w_den) as i32)
            };
            let mut ai: usize = 0;
            let mut bi: usize = n - 1;
            let mut w_i: usize = 0;
            while w_i + 1 < n {
                if t >= pos[w_i] && t <= pos[w_i + 1] {
                    ai = w_i;
                    bi = w_i + 1;
                    break;
                }
                w_i += 1;
            }
            let span = if pos[bi] > pos[ai] { (pos[bi] - pos[ai]) as u32 } else { 1u32 };
            let dt = if t > pos[ai] { (t - pos[ai]) as u32 } else { 0u32 };
            let k = clamp_u8_i32(((dt * 255u32 + span / 2) / span) as i32);
            surf.set_pixel(
                x,
                y,
                Rgba8::new(
                    lerp_u8(rs[ai], rs[bi], k),
                    lerp_u8(gs[ai], gs[bi], k),
                    lerp_u8(bs[ai], bs[bi], k),
                    lerp_u8(as_[ai], as_[bi], k),
                ),
            );
            x += 1;
        }
        y += 1;
    }
}

// ---------------------------------------------------------------------------
// 3. Patterns (`8BPT` codec + 5 procedural 16x16 patterns + tile filler)
// ---------------------------------------------------------------------------

pub fn pat_wrap_coord(coord: u32, dim: u32) -> u32
{
    coord % dim
}

pub fn make_procedural_pattern(idx: u8) -> Surface {
    let mut s = Surface::blank(16, 16);
    let mut y: u32 = 0;
    while y < 16 {
        let mut x: u32 = 0;
        while x < 16 {
            let col = if idx == 0 {
                if x == 0 || y == 0 {
                    Rgba8::new(140, 150, 170, 180)
                } else {
                    Rgba8::new(40, 44, 52, 80)
                }
            } else if idx == 1 {
                if (x + y) % 8 < 3 {
                    Rgba8::new(220, 224, 232, 160)
                } else {
                    Rgba8::new(30, 32, 38, 60)
                }
            } else if idx == 2 {
                let dx = (x as i32) - 8;
                let dy = (y as i32) - 8;
                if dx * dx + dy * dy <= 16 {
                    Rgba8::new(255, 255, 255, 190)
                } else {
                    Rgba8::new(0, 0, 0, 40)
                }
            } else if idx == 3 {
                let v = if ((x / 4) + (y / 4)) % 2 == 0 {
                    42 + (x % 4) * 6
                } else {
                    28 + (y % 4) * 6
                };
                Rgba8::new(v as u8, v as u8, (v + 4) as u8, 220)
            } else {
                let h = (x.wrapping_mul(374761393u32).wrapping_add(y.wrapping_mul(668265263u32)) >> 24) & 31u32;
                let v = (212u32 + h) as u8;
                Rgba8::new(v, v - 4, v - 12, 110)
            };
            s.set_pixel(x, y, col);
            x += 1;
        }
        y += 1;
    }
    s
}

#[derive(Clone, Debug)]
pub struct PatData {
    pub name: Vec<u8>,
    pub w: u32,
    pub h: u32,
    pub pixels: Vec<u8>,
}

pub fn encode_pat_raw(name: &[u8], w: u32, h: u32, pixels: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(b"8BPT");
    out.push(0);
    out.push(1);
    push_u32_be(&mut out, w);
    push_u32_be(&mut out, h);
    push_u16_be(&mut out, name.len() as u16);
    out.extend_from_slice(name);
    out.extend_from_slice(pixels);
    out
}

pub fn decode_pat_raw(data: &[u8]) -> Option<PatData> {
    if data.len() < 16 || data[0] != b'8' || data[1] != b'B' || data[2] != b'P' || data[3] != b'T' {
        return None;
    }
    let w = clamp_u32(read_u32_be(data, 6), 1, 2048);
    let h = clamp_u32(read_u32_be(data, 10), 1, 2048);
    let nlen = read_u16_be(data, 14) as usize;
    if data.len() < 16 + nlen {
        return None;
    }
    let mut name: Vec<u8> = Vec::with_capacity(nlen);
    let mut i: usize = 0;
    while i < nlen {
        name.push(data[16 + i]);
        i += 1;
    }
    let needed = (w as usize) * (h as usize) * 4;
    if data.len() < 16 + nlen + needed {
        return None;
    }
    let mut pixels: Vec<u8> = Vec::with_capacity(needed);
    let mut k: usize = 0;
    while k < needed {
        pixels.push(data[16 + nlen + k]);
        k += 1;
    }
    Some(PatData { name, w, h, pixels })
}

pub fn fill_pattern_surface(surf: &mut Surface, pat_w: u32, pat_h: u32, pat_pixels: &[u8], opacity: u8) {
    if pat_w == 0 || pat_h == 0 || pat_pixels.len() < (pat_w as usize) * (pat_h as usize) * 4 {
        return;
    }
    let mut y: u32 = 0;
    while y < surf.h {
        let py = pat_wrap_coord(y, pat_h);
        let mut x: u32 = 0;
        while x < surf.w {
            let px = pat_wrap_coord(x, pat_w);
            let o = ((py as usize) * (pat_w as usize) + (px as usize)) * 4;
            let a = (((pat_pixels[o + 3] as u32) * (opacity as u32)) / 255u32) as u8;
            let d = surf.get_pixel(x, y);
            let oa = if d.a > a { d.a } else { a };
            surf.set_pixel(
                x,
                y,
                Rgba8::new(
                    lerp_u8(d.r, pat_pixels[o], a),
                    lerp_u8(d.g, pat_pixels[o + 1], a),
                    lerp_u8(d.b, pat_pixels[o + 2], a),
                    oa,
                ),
            );
            x += 1;
        }
        y += 1;
    }
}

// ---------------------------------------------------------------------------
// 4. Clean-room RCRAW RGGB Bayer Linear Demosaic + EV/WB post-process
// ---------------------------------------------------------------------------

fn bayer_at_bp(data: &[u8], w: u32, h: u32, x: i32, y: i32) -> u32 {
    let cx = clamp_i32(x, 0, (w as i32) - 1) as usize;
    let cy = clamp_i32(y, 0, (h as i32) - 1) as usize;
    let o = 13 + (cy * (w as usize) + cx) * 2;
    ((read_u16_le(data, o) as u32) * 10000u32) / 65535u32
}

pub fn demosaic_gain_u8(raw_bp: u32, gain_bp: u32, wb_pct: u32) -> u8
{
    let v = ((raw_bp as u64) * (gain_bp as u64) * (wb_pct as u64)) / 1000000u64;
    let clamped = clamp_u32(v as u32, 0, 10000);
    lin_to_srgb_bp(clamped)
}

pub fn decode_rcraw_bayer(data: &[u8], ev_x100: i32, warmth_x100: i32) -> Option<Surface> {
    if data.len() < 13
        || data[0] != b'R'
        || data[1] != b'C'
        || data[2] != b'R'
        || data[3] != b'A'
        || data[4] != b'W'
    {
        return None;
    }
    let w = clamp_u32(read_u32_le(data, 5), 2, if MAX_DIM < 8192 { MAX_DIM } else { 8192 });
    let h = clamp_u32(read_u32_le(data, 9), 2, if MAX_DIM < 8192 { MAX_DIM } else { 8192 });
    let needed = (w as usize) * (h as usize) * 2;
    if data.len() < 13 + needed {
        return None;
    }
    let gain_bp = exp2_ev_bp(ev_x100);
    let r_wb = clamp_i32(100 + (warmth_x100 * 3) / 10, 20, 200) as u32;
    let b_wb = clamp_i32(100 - (warmth_x100 * 3) / 10, 20, 200) as u32;
    let mut s = Surface::new(w, h, Rgba8::new(0, 0, 0, 255));
    let mut y: i32 = 0;
    while y < (h as i32) {
        let mut x: i32 = 0;
        while x < (w as i32) {
            let xp = x & 1;
            let yp = y & 1;
            let mut r_bp: u32 = 0;
            let mut g_bp: u32 = 0;
            let mut b_bp: u32 = 0;
            if xp == 0 && yp == 0 {
                r_bp = bayer_at_bp(data, w, h, x, y);
                g_bp = (bayer_at_bp(data, w, h, x - 1, y) + bayer_at_bp(data, w, h, x + 1, y)
                    + bayer_at_bp(data, w, h, x, y - 1) + bayer_at_bp(data, w, h, x, y + 1)) / 4u32;
                b_bp = (bayer_at_bp(data, w, h, x - 1, y - 1) + bayer_at_bp(data, w, h, x + 1, y - 1)
                    + bayer_at_bp(data, w, h, x - 1, y + 1) + bayer_at_bp(data, w, h, x + 1, y + 1)) / 4u32;
            } else if xp == 1 && yp == 0 {
                r_bp = (bayer_at_bp(data, w, h, x - 1, y) + bayer_at_bp(data, w, h, x + 1, y)) / 2u32;
                g_bp = bayer_at_bp(data, w, h, x, y);
                b_bp = (bayer_at_bp(data, w, h, x, y - 1) + bayer_at_bp(data, w, h, x, y + 1)) / 2u32;
            } else if xp == 0 && yp == 1 {
                r_bp = (bayer_at_bp(data, w, h, x, y - 1) + bayer_at_bp(data, w, h, x, y + 1)) / 2u32;
                g_bp = bayer_at_bp(data, w, h, x, y);
                b_bp = (bayer_at_bp(data, w, h, x - 1, y) + bayer_at_bp(data, w, h, x + 1, y)) / 2u32;
            } else {
                r_bp = (bayer_at_bp(data, w, h, x - 1, y - 1) + bayer_at_bp(data, w, h, x + 1, y - 1)
                    + bayer_at_bp(data, w, h, x - 1, y + 1) + bayer_at_bp(data, w, h, x + 1, y + 1)) / 4u32;
                g_bp = (bayer_at_bp(data, w, h, x - 1, y) + bayer_at_bp(data, w, h, x + 1, y)
                    + bayer_at_bp(data, w, h, x, y - 1) + bayer_at_bp(data, w, h, x, y + 1)) / 4u32;
                b_bp = bayer_at_bp(data, w, h, x, y);
            }
            s.set_pixel(
                x as u32,
                y as u32,
                Rgba8::new(
                    demosaic_gain_u8(r_bp, gain_bp, r_wb),
                    demosaic_gain_u8(g_bp, gain_bp, 100),
                    demosaic_gain_u8(b_bp, gain_bp, b_wb),
                    255,
                ),
            );
            x += 1;
        }
        y += 1;
    }
    Some(s)
}

pub fn apply_ev_wb_surface(surf: &mut Surface, ev_x100: i32, warmth_x100: i32) {
    let g = exp2_ev_bp(ev_x100) as u64;
    let r_wb = clamp_i32(100 + (warmth_x100 * 25) / 100, 20, 200) as u64;
    let b_wb = clamp_i32(100 - (warmth_x100 * 25) / 100, 20, 200) as u64;
    let mut i: usize = 0;
    while i + 3 < surf.data.len() {
        surf.data[i] = clamp_u8_i32((((surf.data[i] as u64) * g * r_wb) / 1000000u64) as i32);
        surf.data[i + 1] = clamp_u8_i32((((surf.data[i + 1] as u64) * g) / 10000u64) as i32);
        surf.data[i + 2] = clamp_u8_i32((((surf.data[i + 2] as u64) * g * b_wb) / 1000000u64) as i32);
        i += 4;
    }
}

// ---------------------------------------------------------------------------
// 5. PDF 1.4 Print Layout & RGB-on-White Flatten
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PdfLayoutFp {
    pub pw_x100: i32,
    pub ph_x100: i32,
    pub dw_x100: i32,
    pub dh_x100: i32,
    pub ox_x100: i32,
    pub oy_x100: i32,
}

pub fn pdf_fit_rect_x100(
    doc_w: u32,
    doc_h: u32,
    page_w_x100: i32,
    page_h_x100: i32,
    landscape: bool,
    scale_pct: u32,
) -> PdfLayoutFp {
    let pw = if landscape { page_h_x100 } else { page_w_x100 } as i64;
    let ph = if landscape { page_w_x100 } else { page_h_x100 } as i64;
    let margin: i64 = 3600;
    let avail_w = if pw - margin * 2 < 3200 { 3200 } else { pw - margin * 2 };
    let avail_h = if ph - margin * 2 < 3200 { 3200 } else { ph - margin * 2 };
    let dw_src = (if doc_w == 0 { 1 } else { doc_w }) as i64;
    let dh_src = (if doc_h == 0 { 1 } else { doc_h }) as i64;
    let mut dw: i64 = 0;
    let mut dh: i64 = 0;
    if avail_w * dh_src > avail_h * dw_src {
        dh = avail_h;
        dw = (avail_h * dw_src) / dh_src;
    } else {
        dw = avail_w;
        dh = (avail_w * dh_src) / dw_src;
    }
    let sc = clamp_u32(scale_pct, 10, 100) as i64;
    dw = (dw * sc) / 100;
    dh = (dh * sc) / 100;
    let ox = (pw - dw) / 2;
    let oy = (ph - dh) / 2;
    PdfLayoutFp {
        pw_x100: pw as i32,
        ph_x100: ph as i32,
        dw_x100: dw as i32,
        dh_x100: dh as i32,
        ox_x100: ox as i32,
        oy_x100: oy as i32,
    }
}

pub fn flatten_rgb_on_white(surf: &Surface) -> Vec<u8> {
    let total = (surf.w as usize) * (surf.h as usize);
    let mut rgb: Vec<u8> = Vec::with_capacity(total * 3);
    let mut i: usize = 0;
    while i < total {
        let o = i * 4;
        let a = surf.data[o + 3] as u32;
        let inv = 255u32 - a;
        rgb.push((((surf.data[o] as u32) * a + 255u32 * inv + 127u32) / 255u32) as u8);
        rgb.push((((surf.data[o + 1] as u32) * a + 255u32 * inv + 127u32) / 255u32) as u8);
        rgb.push((((surf.data[o + 2] as u32) * a + 255u32 * inv + 127u32) / 255u32) as u8);
        i += 1;
    }
    rgb
}

// ---------------------------------------------------------------------------
// 6. Safe Deterministic Plugin Pixel Kernels
//    kind_id: 0=orton, 1=film_grain, 2=teal_orange, 3=duotone, 4=edge_sketch
// ---------------------------------------------------------------------------

pub fn run_plugin_kernel(surf: &mut Surface, kind_id: u8, param_x100: i32) {
    if kind_id == 0 {
        let soft = gaussian_blur(surf, 4);
        let p = clamp_i32(param_x100, 5, 100) as u32;
        let k = ((p * 255u32) / 100u32) as u8;
        let mut i: usize = 0;
        while i + 3 < surf.data.len() && i + 3 < soft.data.len() {
            let sr = 255u8 - (((255u32 - (surf.data[i] as u32)) * (255u32 - (soft.data[i] as u32))) / 255u32) as u8;
            let sg = 255u8 - (((255u32 - (surf.data[i + 1] as u32)) * (255u32 - (soft.data[i + 1] as u32))) / 255u32) as u8;
            let sb = 255u8 - (((255u32 - (surf.data[i + 2] as u32)) * (255u32 - (soft.data[i + 2] as u32))) / 255u32) as u8;
            surf.data[i] = lerp_u8(surf.data[i], sr, k);
            surf.data[i + 1] = lerp_u8(surf.data[i + 1], sg, k);
            surf.data[i + 2] = lerp_u8(surf.data[i + 2], sb, k);
            i += 4;
        }
    } else if kind_id == 1 {
        let amt = clamp_i32(param_x100 / 100, 2, 80) as u8;
        *surf = add_noise(surf, amt, true, 4242);
    } else if kind_id == 2 {
        let k = clamp_i32(param_x100, 10, 100) as i64;
        let mut i: usize = 0;
        while i + 3 < surf.data.len() {
            let r = surf.data[i] as i64;
            let g = surf.data[i + 1] as i64;
            let b = surf.data[i + 2] as i64;
            let l_bp = ((luma_u8(surf.data[i], surf.data[i + 1], surf.data[i + 2]) as i64) * 100) / 255;
            let d_mid = if l_bp >= 50 { l_bp - 50 } else { 50 - l_bp };
            let nr = r + (((l_bp - 35) * 58 * k) / 10000);
            let ng = g - ((d_mid * 12 * k) / 10000);
            let nb = b + (((45 - l_bp) * 66 * k) / 10000);
            surf.data[i] = clamp_u8_i32(nr as i32);
            surf.data[i + 1] = clamp_u8_i32(ng as i32);
            surf.data[i + 2] = clamp_u8_i32(nb as i32);
            i += 4;
        }
    } else if kind_id == 3 {
        let mut i: usize = 0;
        while i + 3 < surf.data.len() {
            let l = luma_u8(surf.data[i], surf.data[i + 1], surf.data[i + 2]);
            surf.data[i] = lerp_u8(16, 250, l);
            surf.data[i + 1] = lerp_u8(52, 200, l);
            surf.data[i + 2] = lerp_u8(88, 92, l);
            i += 4;
        }
    } else if kind_id == 4 {
        *surf = find_edges_filter(surf);
        let ns = Mask8::new(1, 1, 0);
        apply_adjustment_surface(surf, AdjustmentParams::Invert, false, &ns);
        let mut i: usize = 0;
        while i + 3 < surf.data.len() {
            let l = luma_u8(surf.data[i], surf.data[i + 1], surf.data[i + 2]);
            surf.data[i] = l;
            surf.data[i + 1] = l;
            surf.data[i + 2] = l;
            i += 4;
        }
    }
}
