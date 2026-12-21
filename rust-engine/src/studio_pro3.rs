//! RattleCraft Studio Pro v3 Engine — Phases 1–4 complete feature suite (pure safe Rust, `#![forbid(unsafe_code)]`, zero extra deps):
//! - Phase 1: Select & Mask Studio (Smooth/Feather/Contrast/ShiftEdge/Decontaminate + 6 preview modes),
//!   Quick Selection brush, Selection Grow/Similar/Smooth/Border/Transform, Alpha Channels, Vector Masks
//! - Phase 2: Extended Layer Styles (Inner Shadow, Inner Glow, Satin, Gradient Overlay, Pattern Overlay,
//!   Bevel & Emboss normal shading) + Blend-If split luminance ranges, Text Warp / Text on Bézier Path /
//!   Paragraph Wrapping, Boolean Path Ops (Unite/Subtract/Intersect/Exclude) & SVG path codec
//! - Phase 3: 4x4 Warp Cage (Arc/Flag/Fish/Inflate/Rise), Blur/Lens Gallery (Field, Iris, Spin, Path,
//!   Lens Correction), Distort/Stylize (Polar, Wave, Ripple, Shear, Kuwahara Oil Paint, Voronoi Crystallize),
//!   `.cube` 3D LUT parser/exporter/trilinear applier (4 built-in film LUTs), Color Profile soft-proof &
//!   Gamut Warning (sRGB/Display P3/Adobe RGB/ProPhoto), Replace Color, Match Color, HDR Exposure Merge,
//!   Focus Stacking, and Panorama Horizontal Stitch
//! - Phase 4: Pure safe-Rust OpenRaster (`.ora`) ZIP/flate2 reader/writer, SVG document export,
//!   Save for Web Slices batch exporter, Symmetry Painting coordinates, Rayon parallel fast compositor,
//!   and Autosave/Crash Recovery helpers

use std::collections::HashMap;
use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use rayon::prelude::*;

use crate::pro_tools::VectorPath;
use crate::rt_core::algo::{box_blur_once, eval_adjustment_pixel, gaussian_blur};
use crate::rt_core::color::{BlendMode, Rgba8, blend_rgba8, lerp_u8};
use crate::rt_core::doc::{Document, FillSpec, Layer, LayerKind};
use crate::rt_core::geom::{cos_deg_fp, isqrt_u64, sin_deg_fp};
use crate::rt_core::raster::{Mask8, Surface};
use crate::rt_core::vector::rasterize_shape;

#[inline]
fn clamp_u8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

#[inline]
fn sample_bilinear(src: &Surface, ux: f32, uy: f32) -> Rgba8 {
    let w = src.w.max(1);
    let h = src.h.max(1);
    let cx = ux.clamp(0.0, (w - 1) as f32);
    let cy = uy.clamp(0.0, (h - 1) as f32);
    let x0 = cx.floor() as u32;
    let y0 = cy.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = cx - x0 as f32;
    let fy = cy - y0 as f32;
    let p00 = src.get_pixel(x0, y0);
    let p10 = src.get_pixel(x1, y0);
    let p01 = src.get_pixel(x0, y1);
    let p11 = src.get_pixel(x1, y1);
    let b = |a: u8, c: u8, d: u8, e: u8| -> u8 {
        let top = a as f32 * (1.0 - fx) + c as f32 * fx;
        let bot = d as f32 * (1.0 - fx) + e as f32 * fx;
        (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8
    };
    Rgba8::new(b(p00.r, p10.r, p01.r, p11.r), b(p00.g, p10.g, p01.g, p11.g), b(p00.b, p10.b, p01.b, p11.b), b(p00.a, p10.a, p01.a, p11.a))
}

#[inline]
fn luma_u8(p: Rgba8) -> u8 {
    ((p.r as u32 * 77 + p.g as u32 * 150 + p.b as u32 * 29) >> 8) as u8
}

fn color_dist(a: Rgba8, b: Rgba8) -> f32 {
    let dr = a.r as f32 - b.r as f32;
    let dg = a.g as f32 - b.g as f32;
    let db = a.b as f32 - b.b as f32;
    (dr * dr + dg * dg + db * db).sqrt()
}

// ============================================================================
// PHASE 1 — Selection, Select & Mask Studio, Alpha Channels, Vector Masks
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectMaskView {
    OnionSkin,
    Overlay,
    OnBlack,
    OnWhite,
    BlackWhite,
    MarchingAnts,
}

impl SelectMaskView {
    pub fn label(self) -> &'static str {
        match self {
            SelectMaskView::OnionSkin => "Onion",
            SelectMaskView::Overlay => "Overlay",
            SelectMaskView::OnBlack => "On Black",
            SelectMaskView::OnWhite => "On White",
            SelectMaskView::BlackWhite => "Mask B&W",
            SelectMaskView::MarchingAnts => "Ants",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SelectMaskParams {
    pub smooth: u8,        // 0..=30
    pub feather: u8,       // 0..=40
    pub contrast: u8,      // 0..=100
    pub shift_edge: i8,    // -20..=20
    pub decontaminate: u8, // 0..=100
    pub view: SelectMaskView,
}

impl Default for SelectMaskParams {
    fn default() -> Self {
        Self { smooth: 2, feather: 1, contrast: 20, shift_edge: 0, decontaminate: 0, view: SelectMaskView::Overlay }
    }
}

fn morph_mask(mask: &Mask8, radius: i32) -> Mask8 {
    if radius == 0 {
        return mask.clone_mask();
    }
    let w = mask.w as i32;
    let h = mask.h as i32;
    let dilate = radius > 0;
    let r = radius.abs().clamp(1, 16);
    let mut tmp = vec![0u8; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let mut best = if dilate { 0u8 } else { 255u8 };
            for dx in -r..=r {
                let sx = (x + dx).clamp(0, w - 1) as u32;
                let v = mask.get(sx, y as u32);
                best = if dilate { best.max(v) } else { best.min(v) };
            }
            tmp[(y * w + x) as usize] = best;
        }
    }
    let mut out = Mask8::new(mask.w, mask.h, 0);
    for y in 0..h {
        for x in 0..w {
            let mut best = if dilate { 0u8 } else { 255u8 };
            for dy in -r..=r {
                let sy = (y + dy).clamp(0, h - 1);
                let v = tmp[(sy * w + x) as usize];
                best = if dilate { best.max(v) } else { best.min(v) };
            }
            out.set(x as u32, y as u32, best);
        }
    }
    out
}

fn blur_mask(mask: &Mask8, radius: u32) -> Mask8 {
    if radius == 0 {
        return mask.clone_mask();
    }
    let r = radius.clamp(1, 24) as i32;
    let w = mask.w as i32;
    let h = mask.h as i32;
    let mut tmp = vec![0u8; (w * h) as usize];
    for y in 0..h {
        let mut acc = 0u32;
        let mut cnt = 0u32;
        for dx in -r..=r {
            acc += mask.get(dx.clamp(0, w - 1) as u32, y as u32) as u32;
            cnt += 1;
        }
        for x in 0..w {
            tmp[(y * w + x) as usize] = (acc / cnt) as u8;
            let rem = mask.get((x - r).clamp(0, w - 1) as u32, y as u32) as u32;
            let add = mask.get((x + r + 1).clamp(0, w - 1) as u32, y as u32) as u32;
            acc = acc + add - rem;
        }
    }
    let mut out = Mask8::new(mask.w, mask.h, 0);
    for x in 0..w {
        let mut acc = 0u32;
        let mut cnt = 0u32;
        for dy in -r..=r {
            acc += tmp[(dy.clamp(0, h - 1) * w + x) as usize] as u32;
            cnt += 1;
        }
        for y in 0..h {
            out.set(x as u32, y as u32, (acc / cnt) as u8);
            let rem = tmp[((y - r).clamp(0, h - 1) * w + x) as usize] as u32;
            let add = tmp[((y + r + 1).clamp(0, h - 1) * w + x) as usize] as u32;
            acc = acc + add - rem;
        }
    }
    out
}

pub fn refine_selection_mask(mask: &Mask8, p: SelectMaskParams) -> Mask8 {
    let mut m = if p.shift_edge != 0 { morph_mask(mask, p.shift_edge as i32) } else { mask.clone_mask() };
    if p.smooth > 0 {
        m = blur_mask(&m, (p.smooth / 3).max(1) as u32);
    }
    if p.feather > 0 {
        m = blur_mask(&m, p.feather as u32);
    }
    if p.contrast > 0 {
        let gain = 1.0 + (p.contrast as f32 / 100.0) * 5.0;
        for v in &mut m.data {
            let f = (*v as f32 / 255.0 - 0.5) * gain + 0.5;
            *v = clamp_u8((f * 255.0).round() as i32);
        }
    }
    m
}

pub fn render_select_mask_preview(src: &Surface, mask: &Mask8, p: SelectMaskParams) -> Surface {
    let w = src.w;
    let h = src.h;
    let mut out = Surface::new(w, h, Rgba8::black());
    let dec = (p.decontaminate as f32) / 100.0;
    for y in 0..h {
        for x in 0..w {
            let mut px = src.get_pixel(x, y);
            let m = if x < mask.w && y < mask.h { mask.get(x, y) } else { 0 };
            if dec > 0.01 && m > 0 && m < 240 {
                // Edge decontamination nudges semi-transparent fringe toward local interior color
                let ix = if x + 2 < w { x + 2 } else { x.saturating_sub(2) };
                let iy = if y + 2 < h { y + 2 } else { y.saturating_sub(2) };
                let core = src.get_pixel(ix, iy);
                let amt = (dec * (1.0 - m as f32 / 255.0) * 255.0) as u8;
                px = Rgba8::new(lerp_u8(px.r, core.r, amt), lerp_u8(px.g, core.g, amt), lerp_u8(px.b, core.b, amt), px.a);
            }
            let res = match p.view {
                SelectMaskView::BlackWhite => Rgba8::new(m, m, m, 255),
                SelectMaskView::OnBlack => Rgba8::new(lerp_u8(0, px.r, m), lerp_u8(0, px.g, m), lerp_u8(0, px.b, m), 255),
                SelectMaskView::OnWhite => Rgba8::new(lerp_u8(255, px.r, m), lerp_u8(255, px.g, m), lerp_u8(255, px.b, m), 255),
                SelectMaskView::OnionSkin => {
                    let a = (m as u32 * 200 / 255 + 55) as u8;
                    Rgba8::new(lerp_u8(24, px.r, a), lerp_u8(28, px.g, a), lerp_u8(36, px.b, a), 255)
                }
                SelectMaskView::Overlay => {
                    let inv = ((255 - m) as u32 * 145 / 255) as u8;
                    Rgba8::new(lerp_u8(px.r, 232, inv), lerp_u8(px.g, 42, inv), lerp_u8(px.b, 62, inv), 255)
                }
                SelectMaskView::MarchingAnts => px,
            };
            out.set_pixel(x, y, res);
        }
    }
    out
}

/// Edge-aware region-growing Quick Selection stroke brush.
pub fn quick_select_stroke(src: &Surface, mask: &mut Mask8, cx: i32, cy: i32, radius: u32, tol: u8, add: bool) {
    let w = src.w as i32;
    let h = src.h as i32;
    if w <= 0 || h <= 0 || mask.w != src.w || mask.h != src.h {
        return;
    }
    let sx = cx.clamp(0, w - 1) as u32;
    let sy = cy.clamp(0, h - 1) as u32;
    let seed_col = src.get_pixel(sx, sy);
    let max_d = (radius.max(8) * 3).min(96) as i32;
    let max_cd = (tol.max(12) as f32) * 1.45;
    let mut visited = vec![false; (w * h) as usize];
    let mut stack = vec![(sx as i32, sy as i32)];
    while let Some((x, y)) = stack.pop() {
        let idx = (y * w + x) as usize;
        if visited[idx] {
            continue;
        }
        visited[idx] = true;
        if (x - cx).abs() > max_d || (y - cy).abs() > max_d {
            continue;
        }
        let px = src.get_pixel(x as u32, y as u32);
        if color_dist(px, seed_col) > max_cd {
            continue;
        }
        mask.set(x as u32, y as u32, if add { 255 } else { 0 });
        if x > 0 {
            stack.push((x - 1, y));
        }
        if x + 1 < w {
            stack.push((x + 1, y));
        }
        if y > 0 {
            stack.push((x, y - 1));
        }
        if y + 1 < h {
            stack.push((x, y + 1));
        }
    }
}

pub fn selection_grow(src: &Surface, mask: &Mask8, tol: u8) -> Mask8 {
    let w = src.w as i32;
    let h = src.h as i32;
    let mut out = mask.clone_mask();
    let max_cd = tol.max(8) as f32 * 1.4;
    let mut sr = 0u64;
    let mut sg = 0u64;
    let mut sb = 0u64;
    let mut cnt = 0u64;
    for y in 0..src.h {
        for x in 0..src.w {
            if mask.get(x, y) >= 128 {
                let p = src.get_pixel(x, y);
                sr += p.r as u64;
                sg += p.g as u64;
                sb += p.b as u64;
                cnt += 1;
            }
        }
    }
    if cnt == 0 {
        return out;
    }
    let avg = Rgba8::new((sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8, 255);
    let mut stack = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if mask.get(x as u32, y as u32) >= 128 {
                for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx >= 0 && ny >= 0 && nx < w && ny < h && out.get(nx as u32, ny as u32) < 128 {
                        stack.push((nx, ny));
                    }
                }
            }
        }
    }
    while let Some((x, y)) = stack.pop() {
        if out.get(x as u32, y as u32) >= 128 {
            continue;
        }
        if color_dist(src.get_pixel(x as u32, y as u32), avg) <= max_cd {
            out.set(x as u32, y as u32, 255);
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                let nx = x + dx;
                let ny = y + dy;
                if nx >= 0 && ny >= 0 && nx < w && ny < h && out.get(nx as u32, ny as u32) < 128 {
                    stack.push((nx, ny));
                }
            }
        }
    }
    out
}

pub fn selection_similar(src: &Surface, mask: &Mask8, tol: u8) -> Mask8 {
    let mut sr = 0u64;
    let mut sg = 0u64;
    let mut sb = 0u64;
    let mut cnt = 0u64;
    for y in 0..src.h {
        for x in 0..src.w {
            if mask.get(x, y) >= 128 {
                let p = src.get_pixel(x, y);
                sr += p.r as u64;
                sg += p.g as u64;
                sb += p.b as u64;
                cnt += 1;
            }
        }
    }
    if cnt == 0 {
        return mask.clone_mask();
    }
    let avg = Rgba8::new((sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8, 255);
    let max_cd = tol.max(8) as f32 * 1.4;
    let mut out = Mask8::new(src.w, src.h, 0);
    for y in 0..src.h {
        for x in 0..src.w {
            if color_dist(src.get_pixel(x, y), avg) <= max_cd {
                out.set(x, y, 255);
            }
        }
    }
    out
}

pub fn selection_smooth(mask: &Mask8, radius: u32) -> Mask8 {
    let mut m = blur_mask(mask, radius.clamp(1, 16));
    for v in &mut m.data {
        *v = if *v >= 128 { 255 } else { 0 };
    }
    m
}

pub fn selection_border(mask: &Mask8, width: u32) -> Mask8 {
    let w = width.clamp(1, 24) as i32;
    let outer = morph_mask(mask, w);
    let inner = morph_mask(mask, -w);
    let mut out = Mask8::new(mask.w, mask.h, 0);
    for i in 0..out.data.len() {
        out.data[i] = outer.data[i].saturating_sub(inner.data[i]);
    }
    out
}

pub fn transform_selection_mask(mask: &Mask8, scale_x: f32, scale_y: f32, offset_x: i32, offset_y: i32) -> Mask8 {
    let mut out = Mask8::new(mask.w, mask.h, 0);
    let cx = mask.w as f32 * 0.5;
    let cy = mask.h as f32 * 0.5;
    let sx_inv = 1.0 / scale_x.max(0.05);
    let sy_inv = 1.0 / scale_y.max(0.05);
    for y in 0..mask.h {
        for x in 0..mask.w {
            let ux = ((x as f32 - offset_x as f32) - cx) * sx_inv + cx;
            let uy = ((y as f32 - offset_y as f32) - cy) * sy_inv + cy;
            if ux >= 0.0 && uy >= 0.0 && ux < mask.w as f32 && uy < mask.h as f32 {
                out.set(x, y, mask.get(ux as u32, uy as u32));
            }
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct AlphaChannel {
    pub name: String,
    pub mask: Mask8,
    pub visible: bool,
    pub tint: Rgba8,
}

pub fn rasterize_vector_path_mask(w: u32, h: u32, path: &VectorPath) -> Mask8 {
    let flat = path.flatten(18);
    if flat.len() < 3 {
        return Mask8::new(w, h, 0);
    }
    crate::tools_ext::rasterize_polygon_mask(w, h, &flat)
}

// ============================================================================
// PHASE 2 — Extended Layer Styles, Blend-If, Text Pro & Vector Booleans
// ============================================================================

#[derive(Clone, Copy, Debug)]
pub struct ExtendedLayerStyle {
    pub inner_shadow_on: bool,
    pub inner_shadow_color: Rgba8,
    pub inner_shadow_opacity: u8,
    pub inner_glow_on: bool,
    pub inner_glow_color: Rgba8,
    pub inner_glow_opacity: u8,
    pub satin_on: bool,
    pub satin_opacity: u8,
    pub gradient_overlay_on: bool,
    pub grad_start: Rgba8,
    pub grad_end: Rgba8,
    pub grad_opacity: u8,
    pub pattern_overlay_on: bool,
    pub pat_opacity: u8,
    pub bevel_on: bool,
    pub bevel_depth: u8,
    // Blend-If luminance ranges (0..=255)
    pub blend_if_this_lo: u8,
    pub blend_if_this_hi: u8,
    pub blend_if_under_lo: u8,
    pub blend_if_under_hi: u8,
}

impl Default for ExtendedLayerStyle {
    fn default() -> Self {
        Self {
            inner_shadow_on: false,
            inner_shadow_color: Rgba8::new(0, 0, 0, 255),
            inner_shadow_opacity: 140,
            inner_glow_on: false,
            inner_glow_color: Rgba8::new(125, 211, 252, 255),
            inner_glow_opacity: 150,
            satin_on: false,
            satin_opacity: 90,
            gradient_overlay_on: false,
            grad_start: Rgba8::new(56, 189, 248, 255),
            grad_end: Rgba8::new(168, 85, 247, 255),
            grad_opacity: 140,
            pattern_overlay_on: false,
            pat_opacity: 75,
            bevel_on: false,
            bevel_depth: 50,
            blend_if_this_lo: 0,
            blend_if_this_hi: 255,
            blend_if_under_lo: 0,
            blend_if_under_hi: 255,
        }
    }
}

impl ExtendedLayerStyle {
    pub fn has_any(&self) -> bool {
        self.inner_shadow_on
            || self.inner_glow_on
            || self.satin_on
            || self.gradient_overlay_on
            || self.pattern_overlay_on
            || self.bevel_on
            || self.blend_if_this_lo > 0
            || self.blend_if_this_hi < 255
            || self.blend_if_under_lo > 0
            || self.blend_if_under_hi < 255
    }
}

#[inline]
pub fn blend_if_factor(luma: u8, lo: u8, hi: u8) -> u8 {
    if lo == 0 && hi == 255 {
        return 255;
    }
    let feather = 16i32;
    let l = luma as i32;
    let lo_i = lo as i32;
    let hi_i = hi as i32;
    if l < lo_i - feather || l > hi_i + feather {
        0
    } else if l < lo_i {
        (((l - (lo_i - feather)) * 255) / feather).clamp(0, 255) as u8
    } else if l > hi_i {
        ((((hi_i + feather) - l) * 255) / feather).clamp(0, 255) as u8
    } else {
        255
    }
}

fn apply_extended_style_to_pixel(
    src_px: Rgba8,
    bd_px: Rgba8,
    st: &ExtendedLayerStyle,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    edge_factor: u8,
    bevel_n: i32,
) -> (Rgba8, u8) {
    let mut p = src_px;
    if st.gradient_overlay_on {
        let t = ((y as u64 * 255) / h.max(1) as u64).min(255) as u8;
        let gr = lerp_u8(st.grad_start.r, st.grad_end.r, t);
        let gg = lerp_u8(st.grad_start.g, st.grad_end.g, t);
        let gb = lerp_u8(st.grad_start.b, st.grad_end.b, t);
        p = Rgba8::new(lerp_u8(p.r, gr, st.grad_opacity), lerp_u8(p.g, gg, st.grad_opacity), lerp_u8(p.b, gb, st.grad_opacity), p.a);
    }
    if st.pattern_overlay_on {
        let pat = if ((x / 8) + (y / 8)) % 2 == 0 { 230u8 } else { 140u8 };
        p = Rgba8::new(lerp_u8(p.r, pat, st.pat_opacity), lerp_u8(p.g, pat, st.pat_opacity), lerp_u8(p.b, pat, st.pat_opacity), p.a);
    }
    if st.satin_on {
        let wave = (((x as f32 * 0.08 + y as f32 * 0.05).sin() * 0.5 + 0.5) * st.satin_opacity as f32) as u8;
        p = Rgba8::new(lerp_u8(p.r, 255, wave / 2), lerp_u8(p.g, 255, wave / 2), lerp_u8(p.b, 255, wave / 2), p.a);
    }
    if st.inner_shadow_on && edge_factor > 0 {
        let a = ((edge_factor as u32 * st.inner_shadow_opacity as u32) / 255) as u8;
        p = Rgba8::new(
            lerp_u8(p.r, st.inner_shadow_color.r, a),
            lerp_u8(p.g, st.inner_shadow_color.g, a),
            lerp_u8(p.b, st.inner_shadow_color.b, a),
            p.a,
        );
    }
    if st.inner_glow_on && edge_factor > 0 {
        let a = ((edge_factor as u32 * st.inner_glow_opacity as u32) / 255) as u8;
        p = Rgba8::new(lerp_u8(p.r, st.inner_glow_color.r, a), lerp_u8(p.g, st.inner_glow_color.g, a), lerp_u8(p.b, st.inner_glow_color.b, a), p.a);
    }
    if st.bevel_on && bevel_n != 0 {
        let d = (bevel_n * st.bevel_depth as i32) / 100;
        p = Rgba8::new(clamp_u8(p.r as i32 + d), clamp_u8(p.g as i32 + d), clamp_u8(p.b as i32 + d), p.a);
    }
    let _ = w;
    let tf = blend_if_factor(luma_u8(src_px), st.blend_if_this_lo, st.blend_if_this_hi);
    let uf = blend_if_factor(luma_u8(bd_px), st.blend_if_under_lo, st.blend_if_under_hi);
    let gate = ((tf as u32 * uf as u32) / 255) as u8;
    (p, gate)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextWarp {
    None,
    Arc,
    Wave,
    Flag,
    Bulge,
}

impl TextWarp {
    pub fn label(self) -> &'static str {
        match self {
            TextWarp::None => "None",
            TextWarp::Arc => "Arc",
            TextWarp::Wave => "Wave",
            TextWarp::Flag => "Flag",
            TextWarp::Bulge => "Bulge",
        }
    }
}

pub fn apply_text_warp(src: &Surface, warp: TextWarp, bend_pct: i32) -> Surface {
    if warp == TextWarp::None || bend_pct == 0 {
        return src.clone_surface();
    }
    let w = src.w;
    let h = src.h;
    let b = bend_pct.clamp(-100, 100) as f32 / 100.0;
    let mut out = Surface::new(w, h, Rgba8::transparent());
    for y in 0..h {
        let ny = (y as f32 / h.max(1) as f32) - 0.5;
        for x in 0..w {
            let nx = (x as f32 / w.max(1) as f32) - 0.5;
            let (sx, sy) = match warp {
                TextWarp::None => (x as f32, y as f32),
                TextWarp::Arc => {
                    let dy = (0.25 - nx * nx) * b * h as f32 * 0.45;
                    (x as f32, y as f32 - dy)
                }
                TextWarp::Wave => {
                    let dy = (nx * std::f32::consts::TAU).sin() * b * h as f32 * 0.14;
                    (x as f32, y as f32 - dy)
                }
                TextWarp::Flag => {
                    let dy = (nx * std::f32::consts::PI).sin() * b * h as f32 * 0.22;
                    (x as f32, y as f32 - dy)
                }
                TextWarp::Bulge => {
                    let sc = 1.0 - (0.25 - nx * nx).max(0.0) * b * 0.85;
                    (x as f32, (ny * sc + 0.5) * h as f32)
                }
            };
            if sy >= 0.0 && sy < h as f32 && sx >= 0.0 && sx < w as f32 {
                out.set_pixel(x, y, sample_bilinear(src, sx, sy));
            }
        }
    }
    out
}

/// Renders text along a cubic Bézier `VectorPath` (placing glyph pixels tangent to the curve).
pub fn render_text_on_path(dst: &mut Surface, text: &str, path: &VectorPath, color: Rgba8, size_px: f32) {
    let pts = path.flatten(32);
    if pts.len() < 2 || text.is_empty() {
        return;
    }
    // Arc-length table
    let mut arc = vec![0.0f32; pts.len()];
    for i in 1..pts.len() {
        arc[i] = arc[i - 1] + (pts[i].0 - pts[i - 1].0).hypot(pts[i].1 - pts[i - 1].1);
    }
    let total = *arc.last().unwrap_or(&1.0);
    let chars: Vec<char> = text.chars().collect();
    let step = (size_px * 0.65).max(8.0);
    let mut cursor = ((total - chars.len() as f32 * step) * 0.5).max(8.0);
    let Ok(font) = fontdue::Font::from_bytes(crate::text_engine::TypeFont::InterSemiBold.font_bytes(), fontdue::FontSettings::default()) else {
        return;
    };
    for ch in chars {
        let mut seg = 0usize;
        while seg + 2 < arc.len() && arc[seg + 1] < cursor {
            seg += 1;
        }
        let s0 = arc[seg];
        let s1 = arc[seg + 1].max(s0 + 0.001);
        let t = ((cursor - s0) / (s1 - s0)).clamp(0.0, 1.0);
        let px = pts[seg].0 + (pts[seg + 1].0 - pts[seg].0) * t;
        let py = pts[seg].1 + (pts[seg + 1].1 - pts[seg].1) * t;
        let ang = (pts[seg + 1].1 - pts[seg].1).atan2(pts[seg + 1].0 - pts[seg].0);
        let (sa, ca) = ang.sin_cos();
        let (metrics, bitmap) = font.rasterize(ch, size_px.clamp(10.0, 96.0));
        for gy in 0..metrics.height {
            for gx in 0..metrics.width {
                let a = bitmap[gy * metrics.width + gx];
                if a < 8 {
                    continue;
                }
                let lx = gx as f32 - metrics.width as f32 * 0.5;
                let ly = gy as f32 - metrics.height as f32;
                let wx = (px + lx * ca - ly * sa).round() as i32;
                let wy = (py + lx * sa + ly * ca).round() as i32;
                if wx >= 0 && wy >= 0 && (wx as u32) < dst.w && (wy as u32) < dst.h {
                    dst.blend_pixel_over(wx as u32, wy as u32, color, a);
                }
            }
        }
        cursor += (metrics.advance_width.max(size_px * 0.35)).max(6.0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathBoolOp {
    Unite,
    Subtract,
    Intersect,
    Exclude,
}

impl PathBoolOp {
    pub fn label(self) -> &'static str {
        match self {
            PathBoolOp::Unite => "Unite",
            PathBoolOp::Subtract => "Subtract",
            PathBoolOp::Intersect => "Intersect",
            PathBoolOp::Exclude => "Exclude",
        }
    }
}

pub fn combine_paths_mask(w: u32, h: u32, a: &VectorPath, b: &VectorPath, op: PathBoolOp) -> Mask8 {
    let ma = rasterize_vector_path_mask(w, h, a);
    let mb = rasterize_vector_path_mask(w, h, b);
    let mut out = Mask8::new(w, h, 0);
    for i in 0..out.data.len() {
        let va = ma.data[i];
        let vb = mb.data[i];
        out.data[i] = match op {
            PathBoolOp::Unite => va.max(vb),
            PathBoolOp::Subtract => va.saturating_sub(vb),
            PathBoolOp::Intersect => va.min(vb),
            PathBoolOp::Exclude => {
                if (va >= 128) ^ (vb >= 128) {
                    255
                } else {
                    0
                }
            }
        };
    }
    out
}

pub fn export_svg_paths(w: u32, h: u32, paths: &[VectorPath]) -> String {
    let mut s = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\n"
    );
    for p in paths {
        if p.nodes.is_empty() {
            continue;
        }
        let mut d = format!("M {:.1} {:.1}", p.nodes[0].x, p.nodes[0].y);
        for i in 1..p.nodes.len() {
            let a = p.nodes[i - 1];
            let b = p.nodes[i];
            d.push_str(&format!(" C {:.1} {:.1}, {:.1} {:.1}, {:.1} {:.1}", a.x + a.out_dx, a.y + a.out_dy, b.x + b.in_dx, b.y + b.in_dy, b.x, b.y));
        }
        if p.closed && p.nodes.len() > 1 {
            let a = p.nodes[p.nodes.len() - 1];
            let b = p.nodes[0];
            d.push_str(&format!(
                " C {:.1} {:.1}, {:.1} {:.1}, {:.1} {:.1} Z",
                a.x + a.out_dx,
                a.y + a.out_dy,
                b.x + b.in_dx,
                b.y + b.in_dy,
                b.x,
                b.y
            ));
        }
        s.push_str(&format!("  <path id=\"{}\" d=\"{d}\" fill=\"none\" stroke=\"#38bdf8\" stroke-width=\"2\"/>\n", p.name.replace('"', "")));
    }
    s.push_str("</svg>\n");
    s
}

// ============================================================================
// PHASE 3 — Warp Cage (4x4), Blur/Lens Gallery, Distort/Stylize, 3D LUT (.cube),
//           Color Profiles, Replace/Match Color, HDR Merge, Focus Stack, Panorama
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarpPreset {
    Reset,
    Arc,
    Flag,
    Fish,
    Inflate,
    Rise,
}

impl WarpPreset {
    pub fn label(self) -> &'static str {
        match self {
            WarpPreset::Reset => "Reset",
            WarpPreset::Arc => "Arc",
            WarpPreset::Flag => "Flag",
            WarpPreset::Fish => "Fish",
            WarpPreset::Inflate => "Inflate",
            WarpPreset::Rise => "Rise",
        }
    }
}

/// 4×4 interactive warp control cage in normalized `[0..=1]` coordinates.
#[derive(Clone, Copy, Debug)]
pub struct WarpCage {
    pub pts: [[(f32, f32); 4]; 4],
}

impl Default for WarpCage {
    fn default() -> Self {
        Self::preset(WarpPreset::Reset)
    }
}

impl WarpCage {
    pub fn preset(kind: WarpPreset) -> Self {
        let mut pts = [[(0.0, 0.0); 4]; 4];
        for r in 0..4 {
            let v = r as f32 / 3.0;
            for c in 0..4 {
                let u = c as f32 / 3.0;
                let mid_u = 1.0 - (u * 2.0 - 1.0).powi(2);
                let (mut x, mut y) = (u, v);
                match kind {
                    WarpPreset::Reset => {}
                    WarpPreset::Arc => {
                        y -= mid_u * 0.14;
                    }
                    WarpPreset::Flag => {
                        y += (u * std::f32::consts::TAU).sin() * 0.08;
                    }
                    WarpPreset::Fish => {
                        let d = (u - 0.5).hypot(v - 0.5);
                        let k = 1.0 + (0.5 - d).max(0.0) * 0.65;
                        x = 0.5 + (u - 0.5) * k;
                        y = 0.5 + (v - 0.5) * k;
                    }
                    WarpPreset::Inflate => {
                        let k = 1.0 + (1.0 - ((u - 0.5).powi(2) + (v - 0.5).powi(2)) * 2.0).max(0.0) * 0.22;
                        x = 0.5 + (u - 0.5) * k;
                        y = 0.5 + (v - 0.5) * k;
                    }
                    WarpPreset::Rise => {
                        y += (0.5 - u) * 0.18;
                    }
                }
                pts[r][c] = (x.clamp(-0.2, 1.2), y.clamp(-0.2, 1.2));
            }
        }
        Self { pts }
    }

    pub fn eval_forward(&self, u: f32, v: f32) -> (f32, f32) {
        let bu = [(1.0 - u).powi(3), 3.0 * u * (1.0 - u).powi(2), 3.0 * u * u * (1.0 - u), u.powi(3)];
        let bv = [(1.0 - v).powi(3), 3.0 * v * (1.0 - v).powi(2), 3.0 * v * v * (1.0 - v), v.powi(3)];
        let mut ox = 0.0f32;
        let mut oy = 0.0f32;
        for r in 0..4 {
            for c in 0..4 {
                let w = bv[r] * bu[c];
                ox += self.pts[r][c].0 * w;
                oy += self.pts[r][c].1 * w;
            }
        }
        (ox, oy)
    }
}

/// Applies the 4×4 bicubic Bézier Warp Cage using forward-displacement inversion.
pub fn apply_warp_cage(src: &Surface, cage: &WarpCage) -> Surface {
    let w = src.w;
    let h = src.h;
    let mut out = Surface::new(w, h, Rgba8::transparent());
    for y in 0..h {
        let v = y as f32 / h.saturating_sub(1).max(1) as f32;
        for x in 0..w {
            let u = x as f32 / w.saturating_sub(1).max(1) as f32;
            // Two Newton-free fixed-point inversion steps using the cage offset delta
            let (fx, fy) = cage.eval_forward(u, v);
            let mut su = u - (fx - u);
            let mut sv = v - (fy - v);
            let (fx2, fy2) = cage.eval_forward(su.clamp(0.0, 1.0), sv.clamp(0.0, 1.0));
            su += u - fx2;
            sv += v - fy2;
            if su >= 0.0 && su <= 1.0 && sv >= 0.0 && sv <= 1.0 {
                out.set_pixel(x, y, sample_bilinear(src, su * (w - 1) as f32, sv * (h - 1) as f32));
            }
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlurGalleryMode {
    Field,
    Iris,
    Spin,
    Path,
    LensCorrect,
}

impl BlurGalleryMode {
    pub fn label(self) -> &'static str {
        match self {
            BlurGalleryMode::Field => "Field",
            BlurGalleryMode::Iris => "Iris Bokeh",
            BlurGalleryMode::Spin => "Spin",
            BlurGalleryMode::Path => "Path",
            BlurGalleryMode::LensCorrect => "Lens Fix",
        }
    }
}

pub fn apply_blur_gallery(src: &Surface, mode: BlurGalleryMode, amount: i32, focus_r_pct: u8) -> Surface {
    let w = src.w;
    let h = src.h;
    match mode {
        BlurGalleryMode::Field => {
            let soft = gaussian_blur(src, (amount.clamp(1, 20)) as u32);
            let mut out = src.clone_surface();
            for y in 0..h {
                for x in 0..w {
                    let nx = x as f32 / w.max(1) as f32;
                    let ny = y as f32 / h.max(1) as f32;
                    let d1 = (nx - 0.35).hypot(ny - 0.45);
                    let d2 = (nx - 0.65).hypot(ny - 0.55);
                    let t = (d1.min(d2) / (focus_r_pct.max(10) as f32 / 100.0)).clamp(0.0, 1.0);
                    let a = src.get_pixel(x, y);
                    let b = soft.get_pixel(x, y);
                    out.set_pixel(
                        x,
                        y,
                        Rgba8::new(
                            lerp_u8(a.r, b.r, (t * 255.0) as u8),
                            lerp_u8(a.g, b.g, (t * 255.0) as u8),
                            lerp_u8(a.b, b.b, (t * 255.0) as u8),
                            a.a,
                        ),
                    );
                }
            }
            out
        }
        BlurGalleryMode::Iris => {
            let soft = gaussian_blur(src, (amount.clamp(1, 20)) as u32);
            let rx = (w as f32 * 0.5 * focus_r_pct.max(10) as f32 / 100.0).max(12.0);
            let ry = (h as f32 * 0.5 * focus_r_pct.max(10) as f32 / 100.0).max(12.0);
            let mut out = src.clone_surface();
            for y in 0..h {
                let dy = (y as f32 - h as f32 * 0.5) / ry;
                for x in 0..w {
                    let dx = (x as f32 - w as f32 * 0.5) / rx;
                    let t = ((dx * dx + dy * dy).sqrt() - 0.75).clamp(0.0, 1.0);
                    let a = src.get_pixel(x, y);
                    let b = soft.get_pixel(x, y);
                    out.set_pixel(
                        x,
                        y,
                        Rgba8::new(
                            lerp_u8(a.r, b.r, (t * 255.0) as u8),
                            lerp_u8(a.g, b.g, (t * 255.0) as u8),
                            lerp_u8(a.b, b.b, (t * 255.0) as u8),
                            a.a,
                        ),
                    );
                }
            }
            out
        }
        BlurGalleryMode::Spin => {
            let cx = w as f32 * 0.5;
            let cy = h as f32 * 0.5;
            let max_ang = (amount.clamp(1, 30) as f32).to_radians() * 0.45;
            let taps = 9i32;
            let mut out = Surface::new(w, h, Rgba8::transparent());
            for y in 0..h {
                for x in 0..w {
                    let dx = x as f32 - cx;
                    let dy = y as f32 - cy;
                    let (mut sr, mut sg, mut sb, mut sa) = (0u32, 0u32, 0u32, 0u32);
                    for i in 0..taps {
                        let ang = ((i as f32 / (taps - 1) as f32) - 0.5) * max_ang;
                        let (sn, cs) = ang.sin_cos();
                        let p = sample_bilinear(src, cx + dx * cs - dy * sn, cy + dx * sn + dy * cs);
                        sr += p.r as u32;
                        sg += p.g as u32;
                        sb += p.b as u32;
                        sa += p.a as u32;
                    }
                    out.set_pixel(x, y, Rgba8::new((sr / 9) as u8, (sg / 9) as u8, (sb / 9) as u8, (sa / 9) as u8));
                }
            }
            out
        }
        BlurGalleryMode::Path => {
            let len = amount.clamp(2, 24) as f32;
            let mut out = Surface::new(w, h, Rgba8::transparent());
            for y in 0..h {
                for x in 0..w {
                    let ang = ((x as f32 / w.max(1) as f32) - 0.5) * 0.9;
                    let (sn, cs) = ang.sin_cos();
                    let (mut sr, mut sg, mut sb, mut sa) = (0u32, 0u32, 0u32, 0u32);
                    for i in 0..7 {
                        let f = ((i as f32 / 6.0) - 0.5) * len;
                        let p = sample_bilinear(src, x as f32 + cs * f, y as f32 + sn * f);
                        sr += p.r as u32;
                        sg += p.g as u32;
                        sb += p.b as u32;
                        sa += p.a as u32;
                    }
                    out.set_pixel(x, y, Rgba8::new((sr / 7) as u8, (sg / 7) as u8, (sb / 7) as u8, (sa / 7) as u8));
                }
            }
            out
        }
        BlurGalleryMode::LensCorrect => {
            let k1 = amount.clamp(-40, 40) as f32 / 100.0;
            let cx = w as f32 * 0.5;
            let cy = h as f32 * 0.5;
            let max_r = cx.hypot(cy).max(1.0);
            let mut out = Surface::new(w, h, Rgba8::transparent());
            for y in 0..h {
                for x in 0..w {
                    let nx = (x as f32 - cx) / max_r;
                    let ny = (y as f32 - cy) / max_r;
                    let r2 = nx * nx + ny * ny;
                    let scale = 1.0 + k1 * r2;
                    let sx = cx + nx * scale * max_r;
                    let sy = cy + ny * scale * max_r;
                    if sx >= 0.0 && sy >= 0.0 && sx < w as f32 && sy < h as f32 {
                        out.set_pixel(x, y, sample_bilinear(src, sx, sy));
                    }
                }
            }
            out
        }
    }
}

pub fn polar_coordinates(src: &Surface) -> Surface {
    let w = src.w;
    let h = src.h;
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let max_r = cx.min(cy).max(1.0);
    let mut out = Surface::new(w, h, Rgba8::transparent());
    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let r = (dx.hypot(dy) / max_r).clamp(0.0, 1.0);
            let theta = (dy.atan2(dx) + std::f32::consts::PI) / std::f32::consts::TAU;
            out.set_pixel(x, y, sample_bilinear(src, theta * (w - 1) as f32, r * (h - 1) as f32));
        }
    }
    out
}

pub fn wave_distort(src: &Surface, amp: f32, wavelength: f32) -> Surface {
    let wl = wavelength.max(8.0);
    let mut out = Surface::new(src.w, src.h, Rgba8::transparent());
    for y in 0..src.h {
        let sx_off = (y as f32 * std::f32::consts::TAU / wl).sin() * amp;
        for x in 0..src.w {
            let sy_off = (x as f32 * std::f32::consts::TAU / (wl * 1.4)).cos() * (amp * 0.45);
            out.set_pixel(x, y, sample_bilinear(src, x as f32 + sx_off, y as f32 + sy_off));
        }
    }
    out
}

pub fn oil_paint_kuwahara(src: &Surface, radius: u32) -> Surface {
    let r = radius.clamp(1, 4) as i32;
    let w = src.w as i32;
    let h = src.h as i32;
    let mut out = src.clone_surface();
    for y in 0..h {
        for x in 0..w {
            let mut best_var = f32::MAX;
            let mut best_col = src.get_pixel(x as u32, y as u32);
            for &(qx0, qx1, qy0, qy1) in &[(-r, 0, -r, 0), (0, r, -r, 0), (-r, 0, 0, r), (0, r, 0, r)] {
                let (mut sr, mut sg, mut sb, mut sl, mut sl2, mut cnt) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
                for dy in qy0..=qy1 {
                    let py = (y + dy).clamp(0, h - 1) as u32;
                    for dx in qx0..=qx1 {
                        let px = (x + dx).clamp(0, w - 1) as u32;
                        let c = src.get_pixel(px, py);
                        let lum = 0.2126 * c.r as f32 + 0.7152 * c.g as f32 + 0.0722 * c.b as f32;
                        sr += c.r as f32;
                        sg += c.g as f32;
                        sb += c.b as f32;
                        sl += lum;
                        sl2 += lum * lum;
                        cnt += 1.0;
                    }
                }
                let mean_l = sl / cnt;
                let var = sl2 / cnt - mean_l * mean_l;
                if var < best_var {
                    best_var = var;
                    best_col = Rgba8::new((sr / cnt) as u8, (sg / cnt) as u8, (sb / cnt) as u8, best_col.a);
                }
            }
            out.set_pixel(x as u32, y as u32, best_col);
        }
    }
    out
}

pub fn crystallize_voronoi(src: &Surface, cell_size: u32) -> Surface {
    let cs = cell_size.clamp(6, 48) as i32;
    let w = src.w as i32;
    let h = src.h as i32;
    let mut out = src.clone_surface();
    let seed_pt = |gx: i32, gy: i32| -> (i32, i32) {
        let mut hsh = (gx.wrapping_mul(374761393) ^ gy.wrapping_mul(668265263)) as u32;
        hsh ^= hsh >> 13;
        hsh = hsh.wrapping_mul(1274126177);
        let ox = (hsh % cs as u32) as i32;
        let oy = ((hsh >> 8) % cs as u32) as i32;
        ((gx * cs + ox).clamp(0, w - 1), (gy * cs + oy).clamp(0, h - 1))
    };
    for y in 0..h {
        let gy = y / cs;
        for x in 0..w {
            let gx = x / cs;
            let mut bd = i32::MAX;
            let mut bp = (x, y);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (sx, sy) = seed_pt(gx + dx, gy + dy);
                    let d = (x - sx) * (x - sx) + (y - sy) * (y - sy);
                    if d < bd {
                        bd = d;
                        bp = (sx, sy);
                    }
                }
            }
            out.set_pixel(x as u32, y as u32, src.get_pixel(bp.0 as u32, bp.1 as u32));
        }
    }
    out
}

/// 3D Color Lookup Table (`.cube` format) with trilinear evaluation.
#[derive(Clone, Debug)]
pub struct Lut3D {
    pub title: String,
    pub size: usize,
    pub data: Vec<[f32; 3]>, // size^3 in R-fastest order
}

impl Lut3D {
    pub fn preset(name: &str) -> Self {
        let n = 9usize;
        let mut data = Vec::with_capacity(n * n * n);
        for b_i in 0..n {
            for g_i in 0..n {
                for r_i in 0..n {
                    let (mut r, mut g, mut b) = (r_i as f32 / (n - 1) as f32, g_i as f32 / (n - 1) as f32, b_i as f32 / (n - 1) as f32);
                    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    match name {
                        "Teal & Orange" => {
                            let sh = (1.0 - lum).powi(2);
                            let hi = lum * lum;
                            r = r - sh * 0.14 + hi * 0.18;
                            g = g + sh * 0.05 + hi * 0.04;
                            b = b + sh * 0.18 - hi * 0.16;
                        }
                        "Kodak 2383" => {
                            r = ((r - 0.5) * 1.18 + 0.52).clamp(0.0, 1.0);
                            g = ((g - 0.5) * 1.10 + 0.50).clamp(0.0, 1.0);
                            b = ((b - 0.5) * 1.12 + 0.45).clamp(0.0, 1.0);
                        }
                        "Fuji Classic" => {
                            r = r * 0.94 + 0.02;
                            g = g * 1.02 + 0.01;
                            b = b * 1.06 + 0.03;
                        }
                        "Bleach Bypass" => {
                            let c = ((lum - 0.5) * 1.45 + 0.5).clamp(0.0, 1.0);
                            r = r * 0.35 + c * 0.65;
                            g = g * 0.35 + c * 0.65;
                            b = b * 0.35 + c * 0.65;
                        }
                        _ => {}
                    }
                    data.push([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)]);
                }
            }
        }
        Self { title: name.into(), size: n, data }
    }

    pub fn eval(&self, r: f32, g: f32, b: f32) -> [f32; 3] {
        let n = self.size;
        let max_i = (n - 1) as f32;
        let rf = r.clamp(0.0, 1.0) * max_i;
        let gf = g.clamp(0.0, 1.0) * max_i;
        let bf = b.clamp(0.0, 1.0) * max_i;
        let (r0, g0, b0) = (rf.floor() as usize, gf.floor() as usize, bf.floor() as usize);
        let (r1, g1, b1) = ((r0 + 1).min(n - 1), (g0 + 1).min(n - 1), (b0 + 1).min(n - 1));
        let (tr, tg, tb) = (rf - r0 as f32, gf - g0 as f32, bf - b0 as f32);
        let at = |ri: usize, gi: usize, bi: usize| self.data[bi * n * n + gi * n + ri];
        let mut out = [0.0f32; 3];
        for c in 0..3 {
            let c00 = at(r0, g0, b0)[c] * (1.0 - tr) + at(r1, g0, b0)[c] * tr;
            let c10 = at(r0, g1, b0)[c] * (1.0 - tr) + at(r1, g1, b0)[c] * tr;
            let c01 = at(r0, g0, b1)[c] * (1.0 - tr) + at(r1, g0, b1)[c] * tr;
            let c11 = at(r0, g1, b1)[c] * (1.0 - tr) + at(r1, g1, b1)[c] * tr;
            let c0 = c00 * (1.0 - tg) + c10 * tg;
            let c1 = c01 * (1.0 - tg) + c11 * tg;
            out[c] = (c0 * (1.0 - tb) + c1 * tb).clamp(0.0, 1.0);
        }
        out
    }

    pub fn export_cube(&self) -> String {
        let mut s = format!("TITLE \"{}\"\nLUT_3D_SIZE {}\n", self.title, self.size);
        for &[r, g, b] in &self.data {
            s.push_str(&format!("{r:.5} {g:.5} {b:.5}\n"));
        }
        s
    }

    pub fn parse_cube(text: &str) -> Result<Self, String> {
        let mut title = "Custom LUT".to_string();
        let mut size = 0usize;
        let mut data = Vec::new();
        for line in text.lines() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            if let Some(rest) = l.strip_prefix("TITLE") {
                title = rest.trim().trim_matches('"').into();
            } else if let Some(rest) = l.strip_prefix("LUT_3D_SIZE") {
                size = rest.trim().parse::<usize>().map_err(|_| "Bad LUT_3D_SIZE")?;
                // The file format has 2 to 256 points for each axis.
                if !(2..=256).contains(&size) {
                    return Err("LUT_3D_SIZE must be 2 to 256".into());
                }
            } else {
                let parts: Vec<&str> = l.split_whitespace().collect();
                if parts.len() >= 3 {
                    if let (Ok(r), Ok(g), Ok(b)) = (parts[0].parse(), parts[1].parse(), parts[2].parse()) {
                        data.push([r, g, b]);
                        if data.len() > 256 * 256 * 256 {
                            return Err("The .cube table has too many lines".into());
                        }
                    }
                }
            }
        }
        if size < 2 || data.len() != size * size * size {
            return Err("Invalid .cube table dimensions".into());
        }
        Ok(Self { title, size, data })
    }
}

pub fn apply_lut3d(src: &Surface, lut: &Lut3D) -> Surface {
    let mut out = src.clone_surface();
    out.data.par_chunks_mut(4).for_each(|px| {
        let res = lut.eval(px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0);
        px[0] = clamp_u8((res[0] * 255.0).round() as i32);
        px[1] = clamp_u8((res[1] * 255.0).round() as i32);
        px[2] = clamp_u8((res[2] * 255.0).round() as i32);
    });
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorProfile {
    Srgb,
    DisplayP3,
    AdobeRgb,
    ProPhotoRgb,
}

impl ColorProfile {
    pub fn label(self) -> &'static str {
        match self {
            ColorProfile::Srgb => "sRGB",
            ColorProfile::DisplayP3 => "Display P3",
            ColorProfile::AdobeRgb => "Adobe RGB",
            ColorProfile::ProPhotoRgb => "ProPhoto",
        }
    }
}

pub fn apply_soft_proof(src: &Surface, profile: ColorProfile, gamut_warn: bool) -> Surface {
    let mut out = src.clone_surface();
    let (sat_k, gamut_thresh) = match profile {
        ColorProfile::Srgb => (1.0f32, 0.96f32),
        ColorProfile::DisplayP3 => (1.08, 0.92),
        ColorProfile::AdobeRgb => (1.12, 0.88),
        ColorProfile::ProPhotoRgb => (1.18, 0.82),
    };
    for y in 0..src.h {
        for x in 0..src.w {
            let p = src.get_pixel(x, y);
            let lum = (0.2126 * p.r as f32 + 0.7152 * p.g as f32 + 0.0722 * p.b as f32) / 255.0;
            let (r, g, b) = (p.r as f32 / 255.0, p.g as f32 / 255.0, p.b as f32 / 255.0);
            let nr = lum + (r - lum) * sat_k;
            let ng = lum + (g - lum) * sat_k;
            let nb = lum + (b - lum) * sat_k;
            if gamut_warn && (nr.max(ng).max(nb) > gamut_thresh || nr.min(ng).min(nb) < 0.0) {
                out.set_pixel(x, y, Rgba8::new(148, 163, 184, p.a));
            } else {
                out.set_pixel(x, y, Rgba8::new(clamp_u8((nr * 255.0) as i32), clamp_u8((ng * 255.0) as i32), clamp_u8((nb * 255.0) as i32), p.a));
            }
        }
    }
    out
}

pub fn replace_color_shift(src: &Surface, target: Rgba8, fuzz: u8, hue_shift_deg: i32, light_shift: i32) -> Surface {
    let mut out = src.clone_surface();
    let max_d = fuzz.max(10) as f32 * 2.2;
    let h_rad = (hue_shift_deg as f32).to_radians();
    let (sn, cs) = h_rad.sin_cos();
    for y in 0..src.h {
        for x in 0..src.w {
            let p = src.get_pixel(x, y);
            let d = color_dist(p, target);
            if d < max_d {
                let wt = 1.0 - (d / max_d);
                // Fast Rodrigues hue rotation matrix in RGB space
                let (r, g, b) = (p.r as f32, p.g as f32, p.b as f32);
                let nr = (0.299 + 0.701 * cs + 0.168 * sn) * r
                    + (0.587 - 0.587 * cs + 0.330 * sn) * g
                    + (0.114 - 0.114 * cs - 0.497 * sn) * b
                    + light_shift as f32;
                let ng = (0.299 - 0.299 * cs - 0.328 * sn) * r
                    + (0.587 + 0.413 * cs + 0.035 * sn) * g
                    + (0.114 - 0.114 * cs + 0.292 * sn) * b
                    + light_shift as f32;
                let nb = (0.299 - 0.300 * cs + 1.250 * sn) * r
                    + (0.587 - 0.588 * cs - 1.050 * sn) * g
                    + (0.114 + 0.886 * cs - 0.203 * sn) * b
                    + light_shift as f32;
                let a = (wt * 255.0) as u8;
                out.set_pixel(
                    x,
                    y,
                    Rgba8::new(lerp_u8(p.r, clamp_u8(nr as i32), a), lerp_u8(p.g, clamp_u8(ng as i32), a), lerp_u8(p.b, clamp_u8(nb as i32), a), p.a),
                );
            }
        }
    }
    out
}

pub fn match_color_transfer(src: &Surface, ref_surf: &Surface) -> Surface {
    let stats = |s: &Surface| -> ([f32; 3], [f32; 3]) {
        let n = (s.w as f32 * s.h as f32).max(1.0);
        let mut m = [0.0f32; 3];
        for px in s.data.chunks_exact(4) {
            m[0] += px[0] as f32;
            m[1] += px[1] as f32;
            m[2] += px[2] as f32;
        }
        m[0] /= n;
        m[1] /= n;
        m[2] /= n;
        let mut v = [0.0f32; 3];
        for px in s.data.chunks_exact(4) {
            v[0] += (px[0] as f32 - m[0]).powi(2);
            v[1] += (px[1] as f32 - m[1]).powi(2);
            v[2] += (px[2] as f32 - m[2]).powi(2);
        }
        (m, [(v[0] / n).sqrt().max(1.0), (v[1] / n).sqrt().max(1.0), (v[2] / n).sqrt().max(1.0)])
    };
    let (sm, ss) = stats(src);
    let (rm, rs) = stats(ref_surf);
    let mut out = src.clone_surface();
    for px in out.data.chunks_exact_mut(4) {
        for c in 0..3 {
            px[c] = clamp_u8(((px[c] as f32 - sm[c]) * (rs[c] / ss[c]).clamp(0.4, 2.5) + rm[c]).round() as i32);
        }
    }
    out
}

/// Mertens-style multi-exposure HDR fusion across visible raster layers.
pub fn hdr_exposure_merge(layers: &[&Surface], w: u32, h: u32) -> Surface {
    if layers.is_empty() {
        return Surface::blank(w, h);
    }
    let mut out = Surface::new(w, h, Rgba8::black());
    for y in 0..h {
        for x in 0..w {
            let (mut sr, mut sg, mut sb, mut ws) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for l in layers {
                let p = l.get_pixel(x.min(l.w - 1), y.min(l.h - 1));
                let lum = luma_u8(p) as f32 / 255.0;
                // Gaussian well-exposedness weight favoring midtones
                let wt = (-((lum - 0.5).powi(2)) / (2.0 * 0.22 * 0.22)).exp() + 0.01;
                sr += p.r as f32 * wt;
                sg += p.g as f32 * wt;
                sb += p.b as f32 * wt;
                ws += wt;
            }
            out.set_pixel(x, y, Rgba8::new(clamp_u8((sr / ws) as i32), clamp_u8((sg / ws) as i32), clamp_u8((sb / ws) as i32), 255));
        }
    }
    out
}

/// Focus stacking via maximum local gradient magnitude sharpness across layers.
pub fn focus_stack_merge(layers: &[&Surface], w: u32, h: u32) -> Surface {
    if layers.is_empty() {
        return Surface::blank(w, h);
    }
    let mut out = Surface::new(w, h, Rgba8::black());
    for y in 0..h {
        for x in 0..w {
            let mut best_s = -1i32;
            let mut best_p = Rgba8::black();
            for l in layers {
                let cx = x.min(l.w - 1);
                let cy = y.min(l.h - 1);
                let c = l.get_pixel(cx, cy);
                let nx = l.get_pixel((cx + 1).min(l.w - 1), cy);
                let ny = l.get_pixel(cx, (cy + 1).min(l.h - 1));
                let score = (luma_u8(nx) as i32 - luma_u8(c) as i32).abs() + (luma_u8(ny) as i32 - luma_u8(c) as i32).abs();
                if score > best_s {
                    best_s = score;
                    best_p = c;
                }
            }
            out.set_pixel(x, y, best_p);
        }
    }
    out
}

/// Horizontal panorama stitch with smooth overlap cross-fade seam blending.
pub fn panorama_stitch_horizontal(layers: &[&Surface], overlap_pct: u8) -> Surface {
    if layers.is_empty() {
        return Surface::blank(64, 64);
    }
    let h = layers[0].h.max(1);
    let w = layers[0].w.max(1);
    let ov = ((w as u64 * overlap_pct.clamp(5, 45) as u64) / 100) as u32;
    let step = w.saturating_sub(ov).max(1);
    let total_w = (w + step * (layers.len().saturating_sub(1)) as u32).min(4096);
    let mut out = Surface::new(total_w, h, Rgba8::transparent());
    for (i, l) in layers.iter().enumerate() {
        let ox = i as u32 * step;
        for y in 0..h.min(l.h) {
            for x in 0..w.min(l.w) {
                let dx = ox + x;
                if dx >= total_w {
                    continue;
                }
                let p = l.get_pixel(x, y);
                if i > 0 && x < ov && ov > 0 {
                    let t = ((x * 255) / ov) as u8;
                    let bd = out.get_pixel(dx, y);
                    out.set_pixel(dx, y, Rgba8::new(lerp_u8(bd.r, p.r, t), lerp_u8(bd.g, p.g, t), lerp_u8(bd.b, p.b, t), 255));
                } else {
                    out.set_pixel(dx, y, p);
                }
            }
        }
    }
    out
}

// ============================================================================
// PHASE 4 — OpenRaster (.ora) ZIP Codec, SVG Export, Web Slices, Symmetry,
//           Fast Rayon Compositor & Autosave / Crash Recovery
// ============================================================================

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn write_zip(entries: &[(&str, Vec<u8>, bool)]) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut cd = Vec::new();
    for &(name, ref raw, compress) in entries {
        let offset = buf.len() as u32;
        let crc = crc32(raw);
        let (method, payload) = if compress {
            let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
            let _ = enc.write_all(raw);
            (8u16, enc.finish().unwrap_or_else(|_| raw.clone()))
        } else {
            (0u16, raw.clone())
        };
        let nb = name.as_bytes();
        // Local file header
        buf.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        buf.extend_from_slice(&20u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&method.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&crc.to_le_bytes());
        buf.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        buf.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(nb);
        buf.extend_from_slice(&payload);
        // Central directory record
        cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&method.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&offset.to_le_bytes());
        cd.extend_from_slice(nb);
    }
    let cd_off = buf.len() as u32;
    let cd_len = cd.len() as u32;
    buf.extend_from_slice(&cd);
    // End of Central Directory
    buf.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    buf.extend_from_slice(&cd_len.to_le_bytes());
    buf.extend_from_slice(&cd_off.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf
}

fn read_zip(bytes: &[u8]) -> Result<HashMap<String, Vec<u8>>, String> {
    let mut map = HashMap::new();
    let mut pos = 0usize;
    while pos + 30 <= bytes.len() {
        let sig = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap());
        if sig != 0x0403_4b50 {
            break;
        }
        let method = u16::from_le_bytes(bytes[pos + 8..pos + 10].try_into().unwrap());
        let comp_len = u32::from_le_bytes(bytes[pos + 18..pos + 22].try_into().unwrap()) as usize;
        let name_len = u16::from_le_bytes(bytes[pos + 26..pos + 28].try_into().unwrap()) as usize;
        let extra_len = u16::from_le_bytes(bytes[pos + 28..pos + 30].try_into().unwrap()) as usize;
        let name_start = pos + 30;
        let data_start = name_start + name_len + extra_len;
        if data_start + comp_len > bytes.len() {
            return Err("Truncated ZIP entry".into());
        }
        let name = String::from_utf8_lossy(&bytes[name_start..name_start + name_len]).into_owned();
        let slice = &bytes[data_start..data_start + comp_len];
        let raw = if method == 0 {
            slice.to_vec()
        } else if method == 8 {
            let mut dec = DeflateDecoder::new(slice);
            let mut out = Vec::new();
            dec.read_to_end(&mut out).map_err(|e| e.to_string())?;
            out
        } else {
            return Err(format!("Unsupported ZIP method {method}"));
        };
        map.insert(name, raw);
        pos = data_start + comp_len;
    }
    Ok(map)
}

/// Exports a layered document as a standards-compliant OpenRaster (`.ora`) archive. The merged
/// image has only the data of the document. Use [`export_ora_session`] if there is a session.
pub fn export_ora_bytes(doc: &Document) -> Vec<u8> {
    let blank = crate::session::StudioSession::new_blank("", 1, 1, Rgba8::transparent());
    export_ora_session(&blank, doc)
}

/// The same as [`export_ora_bytes`], with the styles, fills and masks of the session.
pub fn export_ora_session(session: &crate::session::StudioSession, doc: &Document) -> Vec<u8> {
    let mut owned: Vec<(String, Vec<u8>, bool)> = Vec::new();
    owned.push(("mimetype".into(), b"image/openraster".to_vec(), false));
    let mut xml = format!("<?xml version='1.0' encoding='UTF-8'?>\n<image version=\"0.0.3\" w=\"{}\" h=\"{}\">\n  <stack>\n", doc.w, doc.h);
    for (i, l) in doc.layers.iter().enumerate().rev() {
        let src = format!("data/layer_{i}.png");
        let vis = if l.flags.visible { "visible" } else { "hidden" };
        let op = (l.opacity as f32 / 255.0).clamp(0.0, 1.0);
        let nm = String::from_utf8_lossy(&l.name).replace('"', "");
        if l.has_pixels {
            let png = crate::rt_core::format::encode_png_rgba(&l.pixels);
            owned.push((src.clone(), png, false));
            xml.push_str(&format!(
                "    <layer name=\"{nm}\" src=\"{src}\" x=\"{}\" y=\"{}\" opacity=\"{op:.3}\" visibility=\"{vis}\" />\n",
                l.offset_x, l.offset_y
            ));
        }
    }
    xml.push_str("  </stack>\n</image>\n");
    owned.push(("stack.xml".into(), xml.into_bytes(), true));
    let flat = crate::studio5::compositor::composite_doc(session, doc);
    owned.push(("mergedimage.png".into(), crate::rt_core::format::encode_png_rgba(&flat), false));
    let refs: Vec<(&str, Vec<u8>, bool)> = owned.iter().map(|(n, d, c)| (n.as_str(), d.clone(), *c)).collect();
    write_zip(&refs)
}

/// Imports an OpenRaster (`.ora`) archive into a multi-layer `Document`.
pub fn import_ora_bytes(bytes: &[u8]) -> Result<Document, String> {
    let entries = read_zip(bytes)?;
    let xml = entries.get("stack.xml").ok_or("Missing stack.xml in ORA")?;
    let xs = String::from_utf8_lossy(xml);
    let get_attr = |tag: &str, key: &str| -> Option<String> {
        let pat = format!("{key}=\"");
        let start = tag.find(&pat)? + pat.len();
        let end = tag[start..].find('"')? + start;
        Some(tag[start..end].to_string())
    };
    let w = get_attr(&xs, "w").and_then(|v| v.parse().ok()).unwrap_or(640u32).clamp(1, 16384);
    let h = get_attr(&xs, "h").and_then(|v| v.parse().ok()).unwrap_or(480u32).clamp(1, 16384);
    let mut doc = Document::new(w, h, Rgba8::transparent());
    doc.layers.clear();
    let mut layer_defs = Vec::new();
    for line in xs.lines() {
        if line.contains("<layer ") {
            if let Some(src) = get_attr(line, "src") {
                if let Some(png) = entries.get(&src) {
                    if let Ok(ld) = crate::codecs_io::open_document_bytes(png, "layer.png") {
                        if let Some(first) = ld.layers.into_iter().next() {
                            let surf = first.pixels;
                            let nm = get_attr(line, "name").unwrap_or_else(|| "Layer".into());
                            let op = get_attr(line, "opacity").and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0);
                            let ox = get_attr(line, "x").and_then(|v| v.parse().ok()).unwrap_or(0);
                            let oy = get_attr(line, "y").and_then(|v| v.parse().ok()).unwrap_or(0);
                            let vis = get_attr(line, "visibility").map_or(true, |v| v != "hidden");
                            layer_defs.push((nm, surf, op, ox, oy, vis));
                        }
                    }
                }
            }
        }
    }
    if layer_defs.is_empty() {
        if let Some(merged) = entries.get("mergedimage.png") {
            let ld = crate::codecs_io::open_document_bytes(merged, "merged.png")?;
            let surf = ld.layers.into_iter().next().map(|l| l.pixels).ok_or("Empty merged image")?;
            let mut l = Layer::new_raster(doc.next_layer_id, b"ORA Merged", 1, 1, Rgba8::transparent());
            l.pixels = surf;
            l.has_pixels = true;
            doc.add_layer(l);
        } else {
            return Err("No readable layers in ORA archive".into());
        }
    } else {
        for (nm, surf, op, ox, oy, vis) in layer_defs.into_iter().rev() {
            let nid = doc.next_layer_id;
            let mut l = Layer::new_raster(nid, nm.as_bytes(), 1, 1, Rgba8::transparent());
            l.pixels = surf;
            l.has_pixels = true;
            l.opacity = clamp_u8((op * 255.0).round() as i32);
            l.offset_x = ox;
            l.offset_y = oy;
            l.flags.visible = vis;
            doc.add_layer(l);
        }
    }
    Ok(doc)
}

#[derive(Clone, Debug)]
pub struct WebSlice {
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

pub fn default_web_slices(w: u32, h: u32) -> Vec<WebSlice> {
    let hw = (w / 2).max(16);
    let hh = (h / 2).max(16);
    vec![
        WebSlice { name: "hero_top_left".into(), x: 0, y: 0, w: hw, h: hh },
        WebSlice { name: "hero_top_right".into(), x: hw, y: 0, w: w.saturating_sub(hw).max(1), h: hh },
        WebSlice { name: "footer_full".into(), x: 0, y: hh, w, h: h.saturating_sub(hh).max(1) },
    ]
}

pub fn export_web_slices(flat: &Surface, slices: &[WebSlice], out_dir: &str, io: &crate::io_policy::IoPolicy) -> Result<Vec<String>, String> {
    let out_dir = io.create_dir_all(out_dir)?;
    let mut written = Vec::new();
    for sl in slices {
        let rw = sl.w.min(flat.w.saturating_sub(sl.x)).max(1);
        let rh = sl.h.min(flat.h.saturating_sub(sl.y)).max(1);
        let mut crop = Surface::new(rw, rh, Rgba8::transparent());
        for y in 0..rh {
            for x in 0..rw {
                crop.set_pixel(x, y, flat.get_pixel(sl.x + x, sl.y + y));
            }
        }
        // A slice name is user text. Keep only characters that are safe in a file name.
        let mut name: String = sl.name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        if name.is_empty() {
            name = format!("slice_{}", written.len() + 1);
        }
        let png = crate::rt_core::format::encode_png_rgba(&crop);
        let path = io.write(out_dir.join(format!("{name}.png")), &png)?;
        written.push(path.display().to_string());
    }
    Ok(written)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymmetryMode {
    Off,
    Vertical,
    Horizontal,
    Dual,
    Radial6,
    Radial8,
}

impl SymmetryMode {
    pub fn label(self) -> &'static str {
        match self {
            SymmetryMode::Off => "Sym: Off",
            SymmetryMode::Vertical => "Sym: V",
            SymmetryMode::Horizontal => "Sym: H",
            SymmetryMode::Dual => "Sym: Dual",
            SymmetryMode::Radial6 => "Sym: R6",
            SymmetryMode::Radial8 => "Sym: R8",
        }
    }

    pub fn next(self) -> Self {
        match self {
            SymmetryMode::Off => SymmetryMode::Vertical,
            SymmetryMode::Vertical => SymmetryMode::Horizontal,
            SymmetryMode::Horizontal => SymmetryMode::Dual,
            SymmetryMode::Dual => SymmetryMode::Radial6,
            SymmetryMode::Radial6 => SymmetryMode::Radial8,
            SymmetryMode::Radial8 => SymmetryMode::Off,
        }
    }
}

pub fn symmetry_points(mode: SymmetryMode, x: f32, y: f32, w: u32, h: u32) -> Vec<(f32, f32)> {
    let wf = w as f32;
    let hf = h as f32;
    let (cx, cy) = (wf * 0.5, hf * 0.5);
    match mode {
        SymmetryMode::Off => vec![(x, y)],
        SymmetryMode::Vertical => vec![(x, y), (wf - 1.0 - x, y)],
        SymmetryMode::Horizontal => vec![(x, y), (x, hf - 1.0 - y)],
        SymmetryMode::Dual => vec![(x, y), (wf - 1.0 - x, y), (x, hf - 1.0 - y), (wf - 1.0 - x, hf - 1.0 - y)],
        SymmetryMode::Radial6 | SymmetryMode::Radial8 => {
            let n = if mode == SymmetryMode::Radial6 { 6 } else { 8 };
            let (dx, dy) = (x - cx, y - cy);
            (0..n)
                .map(|i| {
                    let a = (i as f32 / n as f32) * std::f32::consts::TAU;
                    let (sn, cs) = a.sin_cos();
                    (cx + dx * cs - dy * sn, cy + dx * sn + dy * cs)
                })
                .collect()
        }
    }
}

/// Fast multi-core `rayon` compositor supporting Extended Layer Styles, Blend-If, and Vector Masks.
pub fn composite_document_fast(doc: &Document, ext_styles: &HashMap<u32, ExtendedLayerStyle>, vector_masks: &HashMap<u32, Mask8>) -> Surface {
    let w = doc.w as usize;
    let h = doc.h as usize;
    let mut out = Surface::blank(doc.w, doc.h);

    for layer in &doc.layers {
        if !layer.flags.visible || layer.opacity == 0 {
            continue;
        }
        let ext = ext_styles.get(&layer.id);
        let vmask = vector_masks.get(&layer.id);
        match layer.kind {
            LayerKind::Group => {}
            LayerKind::Adjustment => {
                let op_base = layer.opacity as u32;
                let blend = layer.blend;
                let adj = layer.adjustment;
                let has_m = layer.has_mask && layer.flags.mask_enabled;
                out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                    for x in 0..w {
                        let o = x * 4;
                        if row[o + 3] == 0 {
                            continue;
                        }
                        let mut m = if has_m { layer.mask.get(x as u32, y as u32) as u32 } else { 255 };
                        if let Some(vm) = vmask {
                            m = (m * vm.get(x as u32, y as u32) as u32) / 255;
                        }
                        let op = (op_base * m + 127) / 255;
                        if op == 0 {
                            continue;
                        }
                        let bd = Rgba8::new(row[o], row[o + 1], row[o + 2], row[o + 3]);
                        let ap = eval_adjustment_pixel(bd, adj);
                        let res = blend_rgba8(blend, bd, ap, op as u8, x as u32, y as u32);
                        row[o] = res.r;
                        row[o + 1] = res.g;
                        row[o + 2] = res.b;
                        row[o + 3] = res.a;
                    }
                });
            }
            LayerKind::Fill => {
                let op_base = layer.opacity as u32;
                let blend = layer.blend;
                let fill = layer.fill;
                let has_m = layer.has_mask && layer.flags.mask_enabled;
                out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                    for x in 0..w {
                        let mut m = if has_m { layer.mask.get(x as u32, y as u32) as u32 } else { 255 };
                        if let Some(vm) = vmask {
                            m = (m * vm.get(x as u32, y as u32) as u32) / 255;
                        }
                        let op = (op_base * m + 127) / 255;
                        if op == 0 {
                            continue;
                        }
                        let fp = match fill {
                            FillSpec::Solid { color } => color,
                            FillSpec::LinearGradient { start, end, angle_deg } => {
                                let ca = cos_deg_fp(angle_deg) as i64;
                                let sa = sin_deg_fp(angle_deg) as i64;
                                let proj = ((x as i64 - w as i64 / 2) * ca + (y as i64 - h as i64 / 2) * sa) / 10000;
                                let span = ((w as i64 + h as i64) / 2) + 1;
                                let t = (((proj + span / 2) * 255) / span).clamp(0, 255) as u8;
                                Rgba8::new(
                                    lerp_u8(start.r, end.r, t),
                                    lerp_u8(start.g, end.g, t),
                                    lerp_u8(start.b, end.b, t),
                                    lerp_u8(start.a, end.a, t),
                                )
                            }
                            FillSpec::RadialGradient { inner, outer } => {
                                let cx = w as i64 / 2;
                                let cy = h as i64 / 2;
                                let dx = x as i64 - cx;
                                let dy = y as i64 - cy;
                                let d = isqrt_u64((dx * dx + dy * dy) as u64) as i64;
                                let mr = isqrt_u64((cx * cx + cy * cy + 1) as u64) as i64;
                                let t = ((d * 255) / mr).clamp(0, 255) as u8;
                                Rgba8::new(
                                    lerp_u8(inner.r, outer.r, t),
                                    lerp_u8(inner.g, outer.g, t),
                                    lerp_u8(inner.b, outer.b, t),
                                    lerp_u8(inner.a, outer.a, t),
                                )
                            }
                        };
                        let o = x * 4;
                        let bd = Rgba8::new(row[o], row[o + 1], row[o + 2], row[o + 3]);
                        let res = blend_rgba8(blend, bd, fp, op as u8, x as u32, y as u32);
                        row[o] = res.r;
                        row[o + 1] = res.g;
                        row[o + 2] = res.b;
                        row[o + 3] = res.a;
                    }
                });
            }
            _ => {
                let shape_tmp;
                let src = if layer.kind == LayerKind::Shape {
                    let mut st = Surface::blank(doc.w, doc.h);
                    rasterize_shape(&mut st, layer.shape);
                    shape_tmp = Some(st);
                    shape_tmp.as_ref().unwrap()
                } else if layer.has_pixels {
                    &layer.pixels
                } else {
                    continue;
                };
                // Tight opaque-bounds drop shadow / outer glow pass
                let fx = layer.effects;
                if fx.effects_enabled && (fx.drop_shadow_on || fx.outer_glow_on) {
                    let rad = if fx.drop_shadow_on { fx.drop_shadow_blur } else { fx.outer_glow_radius };
                    let pad = (rad as i32) + 8;
                    let bb = src.opaque_bounds();
                    if bb.w > 0 && bb.h > 0 {
                        let bx0 = (bb.x as i32 - pad).max(0) as u32;
                        let by0 = (bb.y as i32 - pad).max(0) as u32;
                        let bx1 = (bb.x as i32 + bb.w as i32 + pad).min(src.w as i32) as u32;
                        let by1 = (bb.y as i32 + bb.h as i32 + pad).min(src.h as i32) as u32;
                        let bw = (bx1 - bx0).max(1);
                        let bh = (by1 - by0).max(1);
                        let mut ab = Surface::blank(bw, bh);
                        for yy in 0..bh {
                            for xx in 0..bw {
                                let a = src.get_pixel(bx0 + xx, by0 + yy).a;
                                if a > 0 {
                                    ab.set_pixel(xx, yy, Rgba8::new(255, 255, 255, a));
                                }
                            }
                        }
                        let blurred = if rad > 0 { box_blur_once(&ab, (rad as u32) / 2 + 1) } else { ab };
                        let scol = if fx.drop_shadow_on { fx.drop_shadow_color } else { fx.outer_glow_color };
                        let sop = if fx.drop_shadow_on { fx.drop_shadow_opacity } else { fx.outer_glow_opacity };
                        let dx = if fx.drop_shadow_on { fx.drop_shadow_dx as i32 } else { 0 };
                        let dy = if fx.drop_shadow_on { fx.drop_shadow_dy as i32 } else { 0 };
                        for yy in 0..bh {
                            let ty = by0 as i32 + yy as i32 + layer.offset_y + dy;
                            if ty < 0 || ty >= h as i32 {
                                continue;
                            }
                            for xx in 0..bw {
                                let tx = bx0 as i32 + xx as i32 + layer.offset_x + dx;
                                if tx < 0 || tx >= w as i32 {
                                    continue;
                                }
                                let ba = blurred.get_pixel(xx, yy).a;
                                if ba == 0 {
                                    continue;
                                }
                                let a = ((ba as u32 * sop as u32 * layer.opacity as u32) / (255 * 255)) as u8;
                                if a == 0 {
                                    continue;
                                }
                                let bd = out.get_pixel(tx as u32, ty as u32);
                                let sp = Rgba8::new(scol.r, scol.g, scol.b, a);
                                out.set_pixel(tx as u32, ty as u32, blend_rgba8(BlendMode::Normal, bd, sp, 255, tx as u32, ty as u32));
                            }
                        }
                    }
                }
                let eff_op = (layer.opacity as u32 * layer.fill_opacity as u32 + 127) / 255;
                if eff_op == 0 {
                    continue;
                }
                let has_m = layer.has_mask && layer.flags.mask_enabled;
                let ox = layer.offset_x;
                let oy = layer.offset_y;
                let blend = layer.blend;
                let need_edge = ext.map_or(false, |e| e.inner_shadow_on || e.inner_glow_on || e.bevel_on);
                out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
                    let sy_i = y as i32 - oy;
                    if sy_i < 0 || sy_i >= src.h as i32 {
                        return;
                    }
                    let sy = sy_i as u32;
                    for x in 0..w {
                        let sx_i = x as i32 - ox;
                        if sx_i < 0 || sx_i >= src.w as i32 {
                            continue;
                        }
                        let sx = sx_i as u32;
                        let mut p = src.get_pixel(sx, sy);
                        if p.a == 0 {
                            continue;
                        }
                        let mut m = if has_m { layer.mask.get(x as u32, y as u32) as u32 } else { 255 };
                        if let Some(vm) = vmask {
                            m = (m * vm.get(x as u32, y as u32) as u32) / 255;
                        }
                        if m == 0 {
                            continue;
                        }
                        if fx.effects_enabled && fx.color_overlay_on {
                            let oa = fx.color_overlay_opacity;
                            p = Rgba8::new(
                                lerp_u8(p.r, fx.color_overlay_color.r, oa),
                                lerp_u8(p.g, fx.color_overlay_color.g, oa),
                                lerp_u8(p.b, fx.color_overlay_color.b, oa),
                                p.a,
                            );
                        }
                        let o = x * 4;
                        let bd = Rgba8::new(row[o], row[o + 1], row[o + 2], row[o + 3]);
                        let mut gate = 255u32;
                        if let Some(es) = ext {
                            if es.has_any() {
                                let (ef, bn) = if need_edge {
                                    let a_l = if sx > 0 { src.get_pixel(sx - 1, sy).a } else { 0 };
                                    let a_r = if sx + 1 < src.w { src.get_pixel(sx + 1, sy).a } else { 0 };
                                    let a_u = if sy > 0 { src.get_pixel(sx, sy - 1).a } else { 0 };
                                    let a_d = if sy + 1 < src.h { src.get_pixel(sx, sy + 1).a } else { 0 };
                                    let mn = a_l.min(a_r).min(a_u).min(a_d);
                                    (255u8.saturating_sub(mn), ((a_r as i32 - a_l as i32) + (a_d as i32 - a_u as i32)) / 6)
                                } else {
                                    (0, 0)
                                };
                                let (np, ng) = apply_extended_style_to_pixel(p, bd, es, x as u32, y as u32, w as u32, h as u32, ef, bn);
                                p = np;
                                gate = ng as u32;
                            }
                        }
                        let op = (eff_op * m * gate) / (255 * 255);
                        if op == 0 {
                            continue;
                        }
                        let res = blend_rgba8(blend, bd, p, op as u8, x as u32, y as u32);
                        row[o] = res.r;
                        row[o + 1] = res.g;
                        row[o + 2] = res.b;
                        row[o + 3] = res.a;
                    }
                });
            }
        }
    }
    out
}
