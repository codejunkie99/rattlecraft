//! Thin safe-Rust adapter (`#![forbid(unsafe_code)]`) delegating color-mode math,
//! CIE D65 Lab, CMYK soft-proof, Indexed quantization, Floyd-Steinberg Bitmap dither,
//! Channel views, and HDR EV + ACES/Reinhard tonemapping to pure Rattle `rt_core::colormode`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::pro_tools::{TransformParams, apply_free_transform};
use crate::rt_core::algo::{
    add_noise, apply_adjustment_surface, emboss_filter, find_edges_filter, gaussian_blur, high_pass, pixelate_mosaic, twirl_filter, unsharp_mask,
    vignette_filter,
};
use crate::rt_core::color::{BitDepth, ColorMode, Rgba8};
use crate::rt_core::colormode as rt;
use crate::rt_core::doc::AdjustmentParams;
use crate::rt_core::raster::{Mask8, Surface};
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

pub fn rgb_to_cmyk(p: Rgba8) -> [f32; 4] {
    let (c, m, y, k) = rt::rgb_to_cmyk_bp(p);
    [c as f32 / 10000.0, m as f32 / 10000.0, y as f32 / 10000.0, k as f32 / 10000.0]
}

pub fn cmyk_to_rgb(c: f32, m: f32, y: f32, k: f32, a: u8) -> Rgba8 {
    rt::cmyk_to_rgb_bp(
        (c.clamp(0.0, 1.0) * 10000.0).round() as u32,
        (m.clamp(0.0, 1.0) * 10000.0).round() as u32,
        (y.clamp(0.0, 1.0) * 10000.0).round() as u32,
        (k.clamp(0.0, 1.0) * 10000.0).round() as u32,
        a,
    )
}

pub fn rgb_to_lab(p: Rgba8) -> [f32; 3] {
    let (l, a, b) = rt::rgb_to_lab_x100(p);
    [l as f32 / 100.0, a as f32 / 100.0, b as f32 / 100.0]
}

pub fn lab_to_rgb(l: f32, a_ch: f32, b_ch: f32, alpha: u8) -> Rgba8 {
    rt::lab_to_rgb_x100((l * 100.0).round() as i32, (a_ch * 100.0).round() as i32, (b_ch * 100.0).round() as i32, alpha)
}

pub fn quantize_indexed_palette(surf: &Surface, max_colors: usize) -> Vec<Rgba8> {
    rt::quantize_indexed_palette(surf, max_colors as u32)
}

pub fn convert_surface_mode(surf: &mut Surface, mode: ColorMode) -> Vec<Rgba8> {
    rt::convert_surface_mode(surf, mode)
}

pub fn apply_channel_view(surf: &mut Surface, mode: ColorMode, vis: [bool; 4], solo: Option<usize>) {
    rt::apply_channel_view(surf, mode, vis[0], vis[1], vis[2], vis[3], solo.is_some(), solo.unwrap_or(0));
}

pub fn surface_to_hdr(surf: &Surface) -> Vec<f32> {
    rt::surface_to_hdr_bp(surf).into_iter().map(|v| v as f32 / 10000.0).collect()
}

pub fn hdr_to_surface(hdr: &[f32], w: u32, h: u32, ev_stops: f32, aces: bool) -> Surface {
    let bp: Vec<i32> = hdr.iter().map(|&v| (v * 10000.0).round() as i32).collect();
    rt::hdr_to_surface_bp(&bp, w, h, (ev_stops * 100.0).round() as i32, aces)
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
            if !f.enabled {
                continue;
            }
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

/// One Data Set row mapping variable names -> text replacement or `"true"/"false"` visibility.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSet {
    pub name: String,
    pub values: BTreeMap<String, String>,
}
