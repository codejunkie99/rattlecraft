//! Color modes (RGB, Grayscale, CMYK, CIE Lab D65, Indexed 256-color, Bitmap dither),
//! 8/16/32-bit float HDR sidecar buffers with ACES/Reinhard tone-mapping,
//! Channel extraction/solo, Smart Objects + Smart Filters, and Variables / Data Sets.
//! Pure safe Rust (`#![forbid(unsafe_code)]`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::pro_tools::{TransformParams, apply_free_transform};
use crate::rt_core::algo::{
    add_noise, apply_adjustment_surface, emboss_filter, find_edges_filter, gaussian_blur,
    high_pass, pixelate_mosaic, twirl_filter, unsharp_mask, vignette_filter,
};
use crate::rt_core::doc::AdjustmentParams;
use crate::rt_core::raster::Mask8;
use crate::rt_core::color::{BitDepth, ColorMode, Rgba8, luma_u8};
use crate::rt_core::raster::Surface;
use crate::tools_ext::{median_filter_3x3, motion_blur_filter, radial_blur_filter, solarize_filter, spherize_or_pinch_filter};

pub fn color_mode_label(m: ColorMode) -> &'static str {
    match m {
        ColorMode::Rgb => "RGB",
        ColorMode::Gray => "Gray",
        ColorMode::Cmyk => "CMYK",
        ColorMode::Lab => "Lab",
        ColorMode::Indexed => "Indexed",
        ColorMode::Bitmap => "Bitmap",
    }
}

pub fn bit_depth_label(d: BitDepth) -> &'static str {
    match d {
        BitDepth::U8 => "8",
        BitDepth::U16 => "16",
        BitDepth::F16 => "16F",
        BitDepth::F32 => "32F",
    }
}

pub fn channel_names(m: ColorMode) -> &'static [&'static str] {
    match m {
        ColorMode::Rgb => &["Red", "Green", "Blue", "Alpha"],
        ColorMode::Gray | ColorMode::Bitmap => &["Gray", "Alpha"],
        ColorMode::Cmyk => &["Cyan", "Magenta", "Yellow", "Black"],
        ColorMode::Lab => &["Lightness", "a (Green-Red)", "b (Blue-Yellow)", "Alpha"],
        ColorMode::Indexed => &["Index", "Alpha"],
    }
}

/// Exact sRGB → CMYK `[0..1]`.
pub fn rgb_to_cmyk(p: Rgba8) -> [f32; 4] {
    let r = p.r as f32 / 255.0;
    let g = p.g as f32 / 255.0;
    let b = p.b as f32 / 255.0;
    let k = 1.0 - r.max(g).max(b);
    if k >= 0.9999 {
        return [0.0, 0.0, 0.0, 1.0];
    }
    [(1.0 - r - k) / (1.0 - k), (1.0 - g - k) / (1.0 - k), (1.0 - b - k) / (1.0 - k), k]
}

/// Exact CMYK `[0..1]` → sRGB.
pub fn cmyk_to_rgb(c: f32, m: f32, y: f32, k: f32, a: u8) -> Rgba8 {
    let r = ((1.0 - c) * (1.0 - k) * 255.0).round().clamp(0.0, 255.0) as u8;
    let g = ((1.0 - m) * (1.0 - k) * 255.0).round().clamp(0.0, 255.0) as u8;
    let b = ((1.0 - y) * (1.0 - k) * 255.0).round().clamp(0.0, 255.0) as u8;
    Rgba8::new(r, g, b, a)
}

#[inline]
fn srgb_to_lin(u: u8) -> f32 {
    let c = u as f32 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

#[inline]
fn lin_to_srgb(v: f32) -> u8 {
    let c = v.clamp(0.0, 1.0);
    let s = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

/// CIE D65 sRGB → `L* [0..100], a* [-128..127], b* [-128..127]`.
pub fn rgb_to_lab(p: Rgba8) -> [f32; 3] {
    let (r, g, b) = (srgb_to_lin(p.r), srgb_to_lin(p.g), srgb_to_lin(p.b));
    let x = (r * 0.4124564 + g * 0.3575761 + b * 0.1804375) / 0.95047;
    let y = r * 0.2126729 + g * 0.7151522 + b * 0.0721750;
    let z = (r * 0.0193339 + g * 0.1191920 + b * 0.9503041) / 1.08883;
    let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// CIE D65 `L*, a*, b*` → sRGB.
pub fn lab_to_rgb(l: f32, a_ch: f32, b_ch: f32, alpha: u8) -> Rgba8 {
    let fy = (l + 16.0) / 116.0;
    let fx = a_ch / 500.0 + fy;
    let fz = fy - b_ch / 200.0;
    let inv = |t: f32| if t * t * t > 0.008856 { t * t * t } else { (t - 16.0 / 116.0) / 7.787 };
    let x = inv(fx) * 0.95047;
    let y = inv(fy);
    let z = inv(fz) * 1.08883;
    let r = x * 3.2404542 - y * 1.5371385 - z * 0.4985314;
    let g = -x * 0.9692660 + y * 1.8760108 + z * 0.0415560;
    let b = x * 0.0556434 - y * 0.2040259 + z * 1.0572252;
    Rgba8::new(lin_to_srgb(r), lin_to_srgb(g), lin_to_srgb(b), alpha)
}

/// Quantizes `surf` into an adaptive ≤256-color palette (uniform 6×6×6 cube seeded by image popularity).
pub fn quantize_indexed_palette(surf: &Surface, max_colors: usize) -> Vec<Rgba8> {
    let cap = max_colors.clamp(2, 256);
    let mut bins: BTreeMap<(u8, u8, u8), (u64, u64, u64, u64)> = BTreeMap::new();
    let step = ((surf.w * surf.h) / 16_000).max(1) as usize;
    for (idx, chunk) in surf.data.chunks_exact(4).enumerate() {
        if idx % step != 0 || chunk[3] < 16 { continue; }
        let key = (chunk[0] >> 4, chunk[1] >> 4, chunk[2] >> 4);
        let e = bins.entry(key).or_insert((0, 0, 0, 0));
        e.0 += chunk[0] as u64;
        e.1 += chunk[1] as u64;
        e.2 += chunk[2] as u64;
        e.3 += 1;
    }
    let mut entries: Vec<(u64, Rgba8)> = bins
        .into_values()
        .map(|(sr, sg, sb, c)| (c, Rgba8::new((sr / c) as u8, (sg / c) as u8, (sb / c) as u8, 255)))
        .collect();
    entries.sort_by(|a, b| b.0.cmp(&a.0));
    let mut pal: Vec<Rgba8> = entries.into_iter().take(cap).map(|(_, col)| col).collect();
    if pal.is_empty() {
        pal.push(Rgba8::new(0, 0, 0, 255));
        pal.push(Rgba8::new(255, 255, 255, 255));
    }
    pal
}

fn nearest_palette(p: Rgba8, pal: &[Rgba8]) -> Rgba8 {
    let mut best = pal[0];
    let mut best_d = i32::MAX;
    for &c in pal {
        let dr = p.r as i32 - c.r as i32;
        let dg = p.g as i32 - c.g as i32;
        let db = p.b as i32 - c.b as i32;
        let d = dr * dr + dg * dg + db * db;
        if d < best_d {
            best_d = d;
            best = c;
        }
    }
    Rgba8::new(best.r, best.g, best.b, p.a)
}

/// Converts a surface according to the target `ColorMode` (returning the palette if `Indexed`).
pub fn convert_surface_mode(surf: &mut Surface, mode: ColorMode) -> Vec<Rgba8> {
    match mode {
        ColorMode::Rgb => Vec::new(),
        ColorMode::Gray => {
            for px in surf.data.chunks_exact_mut(4) {
                let l = luma_u8(px[0], px[1], px[2]);
                px[0] = l; px[1] = l; px[2] = l;
            }
            Vec::new()
        }
        ColorMode::Cmyk => {
            // Soft-proofed CMYK ink gamut roundtrip
            for px in surf.data.chunks_exact_mut(4) {
                let cmyk = rgb_to_cmyk(Rgba8::new(px[0], px[1], px[2], px[3]));
                let out = cmyk_to_rgb(cmyk[0] * 0.96, cmyk[1] * 0.96, cmyk[2] * 0.96, (cmyk[3] * 1.02).min(1.0), px[3]);
                px[0] = out.r; px[1] = out.g; px[2] = out.b;
            }
            Vec::new()
        }
        ColorMode::Lab => {
            for px in surf.data.chunks_exact_mut(4) {
                let lab = rgb_to_lab(Rgba8::new(px[0], px[1], px[2], px[3]));
                let out = lab_to_rgb(lab[0], lab[1], lab[2], px[3]);
                px[0] = out.r; px[1] = out.g; px[2] = out.b;
            }
            Vec::new()
        }
        ColorMode::Indexed => {
            let pal = quantize_indexed_palette(surf, 256);
            for px in surf.data.chunks_exact_mut(4) {
                let out = nearest_palette(Rgba8::new(px[0], px[1], px[2], px[3]), &pal);
                px[0] = out.r; px[1] = out.g; px[2] = out.b;
            }
            pal
        }
        ColorMode::Bitmap => {
            // Floyd-Steinberg 1-bit dithering
            let (w, h) = (surf.w as usize, surf.h as usize);
            let mut buf: Vec<f32> = surf
                .data
                .chunks_exact(4)
                .map(|px| luma_u8(px[0], px[1], px[2]) as f32)
                .collect();
            for y in 0..h {
                for x in 0..w {
                    let i = y * w + x;
                    let old = buf[i];
                    let new = if old >= 128.0 { 255.0 } else { 0.0 };
                    let err = old - new;
                    buf[i] = new;
                    if x + 1 < w { buf[i + 1] += err * 7.0 / 16.0; }
                    if y + 1 < h {
                        if x > 0 { buf[i + w - 1] += err * 3.0 / 16.0; }
                        buf[i + w] += err * 5.0 / 16.0;
                        if x + 1 < w { buf[i + w + 1] += err * 1.0 / 16.0; }
                    }
                }
            }
            for (i, px) in surf.data.chunks_exact_mut(4).enumerate() {
                let v = if buf[i] >= 128.0 { 255 } else { 0 };
                px[0] = v; px[1] = v; px[2] = v;
            }
            vec![Rgba8::new(0, 0, 0, 255), Rgba8::new(255, 255, 255, 255)]
        }
    }
}

/// Filters composite RGBA according to active channel visibility / solo channel inspection.
pub fn apply_channel_view(
    surf: &mut Surface,
    mode: ColorMode,
    vis: [bool; 4],
    solo: Option<usize>,
) {
    if solo.is_none() && vis == [true, true, true, true] {
        return;
    }
    let show = |idx: usize| -> bool { solo.map_or(vis[idx], |s| s == idx) };
    for px in surf.data.chunks_exact_mut(4) {
        let p = Rgba8::new(px[0], px[1], px[2], px[3]);
        if let Some(s) = solo {
            let v = match (mode, s) {
                (ColorMode::Cmyk, 0) => ((rgb_to_cmyk(p)[0]) * 255.0) as u8,
                (ColorMode::Cmyk, 1) => ((rgb_to_cmyk(p)[1]) * 255.0) as u8,
                (ColorMode::Cmyk, 2) => ((rgb_to_cmyk(p)[2]) * 255.0) as u8,
                (ColorMode::Cmyk, _) => ((rgb_to_cmyk(p)[3]) * 255.0) as u8,
                (ColorMode::Lab, 0) => (rgb_to_lab(p)[0] * 2.55).round().clamp(0.0, 255.0) as u8,
                (ColorMode::Lab, 1) => (rgb_to_lab(p)[1] + 128.0).round().clamp(0.0, 255.0) as u8,
                (ColorMode::Lab, 2) => (rgb_to_lab(p)[2] + 128.0).round().clamp(0.0, 255.0) as u8,
                (_, 0) => p.r,
                (_, 1) => p.g,
                (_, 2) => p.b,
                _ => p.a,
            };
            px[0] = v; px[1] = v; px[2] = v; px[3] = 255;
        } else {
            if !show(0) { px[0] = 0; }
            if !show(1) { px[1] = 0; }
            if !show(2) { px[2] = 0; }
            if !show(3) { px[3] = 255; }
        }
    }
}

/// Promotes 8-bit `Surface` to linear `f32` HDR buffer (4 floats per pixel).
pub fn surface_to_hdr(surf: &Surface) -> Vec<f32> {
    let mut out = Vec::with_capacity(surf.data.len());
    for px in surf.data.chunks_exact(4) {
        out.push(srgb_to_lin(px[0]));
        out.push(srgb_to_lin(px[1]));
        out.push(srgb_to_lin(px[2]));
        out.push(px[3] as f32 / 255.0);
    }
    out
}

/// Tone-maps linear `f32` HDR buffer back to 8-bit preview surface (`ev_stops`, optional ACES curve).
pub fn hdr_to_surface(hdr: &[f32], w: u32, h: u32, ev_stops: f32, aces: bool) -> Surface {
    let gain = 2.0f32.powf(ev_stops);
    let mut surf = Surface::new(w, h, Rgba8::transparent());
    let tonemap = |x: f32| -> f32 {
        let v = (x * gain).max(0.0);
        if aces {
            ((v * (2.51 * v + 0.03)) / (v * (2.43 * v + 0.59) + 0.14)).clamp(0.0, 1.0)
        } else {
            v / (1.0 + v)
        }
    };
    for (dst, src) in surf.data.chunks_exact_mut(4).zip(hdr.chunks_exact(4)) {
        dst[0] = lin_to_srgb(tonemap(src[0]));
        dst[1] = lin_to_srgb(tonemap(src[1]));
        dst[2] = lin_to_srgb(tonemap(src[2]));
        dst[3] = (src[3].clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    surf
}

/// Non-destructive Smart Filter stack entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartFilterEntry {
    pub id: String,
    pub label: String,
    pub param: i32,
    pub enabled: bool,
}

/// Lossless Smart Object backing data with original source pixels + transform + Smart Filter stack.
#[derive(Clone, Debug)]
pub struct SmartObjectData {
    pub original: Surface,
    pub transform: TransformParams,
    pub filters: Vec<SmartFilterEntry>,
}

impl SmartObjectData {
    pub fn from_surface(orig: Surface) -> Self {
        Self { original: orig, transform: TransformParams::default(), filters: Vec::new() }
    }

    pub fn render(&self) -> Surface {
        let mut s = if self.transform.is_identity() {
            self.original.clone_surface()
        } else {
            apply_free_transform(&self.original, self.original.w, self.original.h, self.transform)
        };
        for f in &self.filters {
            if !f.enabled { continue; }
            let p = f.param;
            let no_sel = Mask8::new(1, 1, 0);
            match f.id.as_str() {
                "gaussianBlur" => s = gaussian_blur(&s, p.max(1) as u32),
                "unsharpMask" => s = unsharp_mask(&s, 2, p.max(10) as u32, 0),
                "highPass" => s = high_pass(&s, p.max(1) as u32),
                "mosaic" => s = pixelate_mosaic(&s, p.max(2) as u32),
                "emboss" => s = emboss_filter(&s),
                "findEdges" => s = find_edges_filter(&s),
                "addNoise" => s = add_noise(&s, p.clamp(1, 255) as u8, false, 1337),
                "twirl" => s = twirl_filter(&s, p),
                "vignette" => s = vignette_filter(&s, p.clamp(5, 100) as u8),
                "motionBlur" => s = motion_blur_filter(&s, p.max(2) as u32, 0),
                "radialBlur" => s = radial_blur_filter(&s, p.max(2) as u32),
                "spherize" => s = spherize_or_pinch_filter(&s, p.clamp(-100, 100)),
                "solarize" => s = solarize_filter(&s, p.clamp(1, 254) as u8),
                "median" => s = median_filter_3x3(&s),
                "invert" => apply_adjustment_surface(&mut s, AdjustmentParams::Invert, false, &no_sel),
                "threshold" => apply_adjustment_surface(&mut s, AdjustmentParams::Threshold { level: p.clamp(1, 254) as u8 }, false, &no_sel),
                _ => {}
            }
        }
        s
    }
}

/// Template Variable binding for Photoshop-style Data Sets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateVar {
    pub layer_id: u32,
    pub var_name: String,
    pub is_visibility: bool,
}

/// One Data Set row mapping variable names → text replacement or `"true"/"false"` visibility.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSet {
    pub name: String,
    pub values: BTreeMap<String, String>,
}
