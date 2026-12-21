// AUTO-GENERATED from crates/algo (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Pure Rattle L2 image algorithms crate:
/// - All 16 non-destructive adjustments (per-pixel integer fixed-point)
/// - Filters (Box/Gaussian/Motion blur, Sharpen, Unsharp Mask, High Pass, Emboss,
///   Find Edges, Solarize, Noise, Mosaic Pixelate, Twirl, Ripple, Vignette, Render Clouds)
/// - Selections (Rect, Ellipse, Polygon, Magic Wand, Feather, Expand/Contract, Invert)
/// - 256-bin Histogram & image statistics (mean, min, max, median).

use std::vec::Vec;
use crate::rt_core::color::{Hsl, Rgba8, clamp_u8_i32, clamp_u8_u32, coord_hash_u8, hsl_to_rgb, lerp_u8, luma_u8, rgb_to_hsl};
use crate::rt_core::doc::AdjustmentParams;
use crate::rt_core::geom::{Rect, abs_diff_u32, clamp_i32, clamp_u32, cos_deg_fp, isqrt_u64, sin_deg_fp};
use crate::rt_core::raster::{Mask8, Surface};

#[derive(Clone, Debug)]
pub struct Histogram {
    pub r: Vec<u32>,
    pub g: Vec<u32>,
    pub b: Vec<u32>,
    pub luma: Vec<u32>,
    pub total_pixels: u64,
    pub mean_luma: u8,
    pub median_luma: u8,
    pub min_luma: u8,
    pub max_luma: u8,
}

pub fn apply_brightness_contrast_ch(v: u8, brightness: i32, contrast: i32) -> u8
{
    let b = clamp_i32(brightness, -150, 150);
    let c = clamp_i32(contrast, -100, 100);
    let shifted = (v as i32) + b;
    // Scale slope in 1/100 units around midpoint 128
    let factor: i32 = 100 + c;
    let out = 128 + ((shifted - 128) * factor) / 100;
    clamp_u8_i32(out)
}

pub fn apply_levels_ch(v: u8, in_black: u8, in_white: u8, gamma_x100: u16, out_black: u8, out_white: u8) -> u8
{
    let ib = in_black as i32;
    let iw = if in_white <= in_black { ib + 1 } else { in_white as i32 };
    let t_lin: i32 = clamp_i32(((v as i32) - ib) * 1000 / (iw - ib), 0, 1000);
    // Fast monotonic gamma approximation using quadratic interpolation around 0.5
    let g = clamp_u32(gamma_x100 as u32, 10, 999) as i32;
    let t_gamma: i32 = if g == 100 {
        t_lin
    } else if g > 100 {
        let lift = ((g - 100) * 1000) / (g + 100);
        let u = t_lin;
        let curved = 1000 - ((1000 - u) * (1000 - u)) / 1000;
        u + ((curved - u) * lift) / 1000
    } else {
        let drop = ((100 - g) * 1000) / (100 + g);
        let u = t_lin;
        let curved = (u * u) / 1000;
        u - ((u - curved) * drop) / 1000
    };
    let ob = out_black as i32;
    let ow = out_white as i32;
    clamp_u8_i32(ob + ((ow - ob) * t_gamma) / 1000)
}

pub fn apply_posterize_ch(v: u8, levels: u8) -> u8
{
    let lv = if levels < 2 { 2u32 } else { levels as u32 };
    let step = ((v as u32) * lv) / 256u32;
    let q = (step * 255u32) / (lv - 1u32);
    clamp_u8_u32(q)
}

pub fn apply_threshold_pixel(p: Rgba8, level: u8) -> Rgba8 {
    let l = luma_u8(p.r, p.g, p.b);
    let v = if l >= level { 255u8 } else { 0u8 };
    Rgba8 { r: v, g: v, b: v, a: p.a }
}

pub fn apply_invert_pixel(p: Rgba8) -> Rgba8 {
    Rgba8 { r: 255u8 - p.r, g: 255u8 - p.g, b: 255u8 - p.b, a: p.a }
}

fn apply_curve_ch(v: u8, shadows: i16, midtones: i16, highlights: i16, black_pt: u8, white_pt: u8) -> u8 {
    let base = apply_levels_ch(v, black_pt, white_pt, 100, 0, 255) as i32;
    // Smooth quadratic basis weights across 0..255
    let inv = 255 - base;
    let ws = (inv * inv) / 255;
    let wm = (4 * base * inv) / 255;
    let wh = (base * base) / 255;
    let delta = (ws * (shadows as i32) + wm * (midtones as i32) + wh * (highlights as i32)) / 255;
    clamp_u8_i32(base + delta)
}

/// Evaluates any of the 16 non-destructive adjustments on one pixel.
pub fn eval_adjustment_pixel(p: Rgba8, adj: AdjustmentParams) -> Rgba8 {
    match adj {
        AdjustmentParams::BrightnessContrast { brightness, contrast } => Rgba8 {
            r: apply_brightness_contrast_ch(p.r, brightness, contrast),
            g: apply_brightness_contrast_ch(p.g, brightness, contrast),
            b: apply_brightness_contrast_ch(p.b, brightness, contrast),
            a: p.a,
        },
        AdjustmentParams::Levels { in_black, in_white, gamma_x100, out_black, out_white } => Rgba8 {
            r: apply_levels_ch(p.r, in_black, in_white, gamma_x100, out_black, out_white),
            g: apply_levels_ch(p.g, in_black, in_white, gamma_x100, out_black, out_white),
            b: apply_levels_ch(p.b, in_black, in_white, gamma_x100, out_black, out_white),
            a: p.a,
        },
        AdjustmentParams::Curves { shadows, midtones, highlights, black_pt, white_pt } => Rgba8 {
            r: apply_curve_ch(p.r, shadows, midtones, highlights, black_pt, white_pt),
            g: apply_curve_ch(p.g, shadows, midtones, highlights, black_pt, white_pt),
            b: apply_curve_ch(p.b, shadows, midtones, highlights, black_pt, white_pt),
            a: p.a,
        },
        AdjustmentParams::Exposure { exposure_x100, offset_x1000, gamma_x100 } => {
            // Gain approximation: 100 + exposure_x100 clamped cleanly
            let gain = clamp_i32(100 + exposure_x100, 10, 400);
            let off = (offset_x1000 * 255) / 1000;
            let r0 = clamp_u8_i32(((p.r as i32) * gain) / 100 + off);
            let g0 = clamp_u8_i32(((p.g as i32) * gain) / 100 + off);
            let b0 = clamp_u8_i32(((p.b as i32) * gain) / 100 + off);
            Rgba8 {
                r: apply_levels_ch(r0, 0, 255, gamma_x100, 0, 255),
                g: apply_levels_ch(g0, 0, 255, gamma_x100, 0, 255),
                b: apply_levels_ch(b0, 0, 255, gamma_x100, 0, 255),
                a: p.a,
            }
        }
        AdjustmentParams::Vibrance { vibrance, saturation } => {
            let l = luma_u8(p.r, p.g, p.b) as i32;
            let mx = if p.r > p.g { if p.r > p.b { p.r } else { p.b } } else { if p.g > p.b { p.g } else { p.b } } as i32;
            let mn = if p.r < p.g { if p.r < p.b { p.r } else { p.b } } else { if p.g < p.b { p.g } else { p.b } } as i32;
            let sat_amt = mx - mn;
            let vib_boost = (vibrance * (255 - sat_amt)) / 255;
            let total = 100 + saturation + vib_boost;
            Rgba8 {
                r: clamp_u8_i32(l + (((p.r as i32) - l) * total) / 100),
                g: clamp_u8_i32(l + (((p.g as i32) - l) * total) / 100),
                b: clamp_u8_i32(l + (((p.b as i32) - l) * total) / 100),
                a: p.a,
            }
        }
        AdjustmentParams::HueSaturation { hue, saturation, lightness, colorize } => {
            let hsl = rgb_to_hsl(p.r, p.g, p.b);
            let mut nh = if colorize { hue % 360 } else { (hsl.h as i32) + hue };
            while nh < 0 { nh += 360; }
            nh = nh % 360;
            let ns = if colorize {
                clamp_i32(saturation * 5 + 500, 0, 1000)
            } else {
                clamp_i32((hsl.s as i32) + (saturation * 10), 0, 1000)
            };
            let nl = clamp_i32((hsl.l as i32) + (lightness * 5), 0, 1000);
            let (nr, ng, nb) = hsl_to_rgb(Hsl { h: nh as u16, s: ns as u16, l: nl as u16 });
            Rgba8 { r: nr, g: ng, b: nb, a: p.a }
        }
        AdjustmentParams::ColorBalance { shadows_r, shadows_g, shadows_b, mid_r, mid_g, mid_b, hi_r, hi_g, hi_b } => {
            let l = luma_u8(p.r, p.g, p.b) as i32;
            let inv = 255 - l;
            let ws = (inv * inv) / 255;
            let wm = (4 * l * inv) / 255;
            let wh = (l * l) / 255;
            let dr = (ws * (shadows_r as i32) + wm * (mid_r as i32) + wh * (hi_r as i32)) / 255;
            let dg = (ws * (shadows_g as i32) + wm * (mid_g as i32) + wh * (hi_g as i32)) / 255;
            let db = (ws * (shadows_b as i32) + wm * (mid_b as i32) + wh * (hi_b as i32)) / 255;
            Rgba8 {
                r: clamp_u8_i32((p.r as i32) + dr),
                g: clamp_u8_i32((p.g as i32) + dg),
                b: clamp_u8_i32((p.b as i32) + db),
                a: p.a,
            }
        }
        AdjustmentParams::BlackWhite { reds, yellows, greens, cyans, blues, magentas } => {
            let sum = (p.r as i32) * (reds as i32)
                + (p.g as i32) * (greens as i32)
                + (p.b as i32) * (blues as i32)
                + (((p.r as i32) + (p.g as i32)) / 2) * (yellows as i32)
                + (((p.g as i32) + (p.b as i32)) / 2) * (cyans as i32)
                + (((p.r as i32) + (p.b as i32)) / 2) * (magentas as i32);
            let w_sum = (reds as i32) + (greens as i32) + (blues as i32) + (yellows as i32) + (cyans as i32) + (magentas as i32);
            let g = if w_sum == 0 { luma_u8(p.r, p.g, p.b) } else { clamp_u8_i32(sum / w_sum) };
            Rgba8 { r: g, g, b: g, a: p.a }
        }
        AdjustmentParams::PhotoFilter { color, density } => Rgba8 {
            r: lerp_u8(p.r, color.r, density),
            g: lerp_u8(p.g, color.g, density),
            b: lerp_u8(p.b, color.b, density),
            a: p.a,
        },
        AdjustmentParams::ChannelMixer { r_pct, g_pct, b_pct, mono } => {
            if mono {
                let mix = ((p.r as i32) * (r_pct as i32) + (p.g as i32) * (g_pct as i32) + (p.b as i32) * (b_pct as i32)) / 100;
                let v = clamp_u8_i32(mix);
                Rgba8 { r: v, g: v, b: v, a: p.a }
            } else {
                Rgba8 {
                    r: clamp_u8_i32(((p.r as i32) * (r_pct as i32)) / 100),
                    g: clamp_u8_i32(((p.g as i32) * (g_pct as i32)) / 100),
                    b: clamp_u8_i32(((p.b as i32) * (b_pct as i32)) / 100),
                    a: p.a,
                }
            }
        }
        AdjustmentParams::Invert => apply_invert_pixel(p),
        AdjustmentParams::Posterize { levels } => Rgba8 {
            r: apply_posterize_ch(p.r, levels),
            g: apply_posterize_ch(p.g, levels),
            b: apply_posterize_ch(p.b, levels),
            a: p.a,
        },
        AdjustmentParams::Threshold { level } => apply_threshold_pixel(p, level),
        AdjustmentParams::GradientMap { dark, light } => {
            let l = luma_u8(p.r, p.g, p.b);
            Rgba8 {
                r: lerp_u8(dark.r, light.r, l),
                g: lerp_u8(dark.g, light.g, l),
                b: lerp_u8(dark.b, light.b, l),
                a: p.a,
            }
        }
        AdjustmentParams::SelectiveColor { cyan, magenta, yellow, black } => Rgba8 {
            r: clamp_u8_i32((p.r as i32) - (cyan as i32) - (black as i32)),
            g: clamp_u8_i32((p.g as i32) - (magenta as i32) - (black as i32)),
            b: clamp_u8_i32((p.b as i32) - (yellow as i32) - (black as i32)),
            a: p.a,
        },
        AdjustmentParams::ColorLookup { warmth, contrast, fade } => {
            let w_i = warmth as i32;
            let c_i = contrast as i32;
            let r0 = apply_brightness_contrast_ch(p.r, w_i / 2, c_i);
            let g0 = apply_brightness_contrast_ch(p.g, 0, c_i);
            let b0 = apply_brightness_contrast_ch(p.b, 0 - w_i / 2, c_i);
            let matte = fade / 3;
            Rgba8 {
                r: lerp_u8(r0, 128, matte),
                g: lerp_u8(g0, 128, matte),
                b: lerp_u8(b0, 138, matte),
                a: p.a,
            }
        }
    }
}

/// Applies an adjustment directly to a `Surface`, respecting optional selection mask.
pub fn apply_adjustment_surface(surf: &mut Surface, adj: AdjustmentParams, has_sel: bool, sel: &Mask8) {
    let mut y: u32 = 0;
    while y < surf.h {
        let mut x: u32 = 0;
        while x < surf.w {
            let weight = if has_sel { sel.get(x, y) } else { 255 };
            if weight > 0 {
                let src = surf.get_pixel(x, y);
                let dst = eval_adjustment_pixel(src, adj);
                if weight == 255 {
                    surf.set_pixel(x, y, dst);
                } else {
                    surf.set_pixel(x, y, Rgba8 {
                        r: lerp_u8(src.r, dst.r, weight),
                        g: lerp_u8(src.g, dst.g, weight),
                        b: lerp_u8(src.b, dst.b, weight),
                        a: src.a,
                    });
                }
            }
            x += 1;
        }
        y += 1;
    }
}

/// Separable horizontal + vertical box blur pass (O(W*H) running sum independent of radius!).
pub fn box_blur_once(src: &Surface, raw_radius: u32) -> Surface {
    let r = clamp_u32(raw_radius, 0, 200);
    if r == 0 || src.w == 0 || src.h == 0 {
        return src.clone_surface();
    }
    let mut tmp = Surface::blank(src.w, src.h);
    let diam = (2 * r + 1) as u64;
    // Horizontal pass
    let mut y: u32 = 0;
    while y < src.h {
        let mut sr: u64 = 0;
        let mut sg: u64 = 0;
        let mut sb: u64 = 0;
        let mut sa: u64 = 0;
        let mut k: i32 = 0 - (r as i32);
        while k <= (r as i32) {
            let sx = clamp_i32(k, 0, (src.w as i32) - 1) as u32;
            let p = src.get_pixel(sx, y);
            sr += p.r as u64;
            sg += p.g as u64;
            sb += p.b as u64;
            sa += p.a as u64;
            k += 1;
        }
        let mut x: u32 = 0;
        while x < src.w {
            tmp.set_pixel(x, y, Rgba8 {
                r: (sr / diam) as u8,
                g: (sg / diam) as u8,
                b: (sb / diam) as u8,
                a: (sa / diam) as u8,
            });
            let rem_x = clamp_i32((x as i32) - (r as i32), 0, (src.w as i32) - 1) as u32;
            let add_x = clamp_i32((x as i32) + (r as i32) + 1, 0, (src.w as i32) - 1) as u32;
            let pr = src.get_pixel(rem_x, y);
            let pa = src.get_pixel(add_x, y);
            sr = sr + (pa.r as u64) - (pr.r as u64);
            sg = sg + (pa.g as u64) - (pr.g as u64);
            sb = sb + (pa.b as u64) - (pr.b as u64);
            sa = sa + (pa.a as u64) - (pr.a as u64);
            x += 1;
        }
        y += 1;
    }
    // Vertical pass
    let mut out = Surface::blank(src.w, src.h);
    let mut x: u32 = 0;
    while x < src.w {
        let mut sr: u64 = 0;
        let mut sg: u64 = 0;
        let mut sb: u64 = 0;
        let mut sa: u64 = 0;
        let mut k: i32 = 0 - (r as i32);
        while k <= (r as i32) {
            let sy = clamp_i32(k, 0, (src.h as i32) - 1) as u32;
            let p = tmp.get_pixel(x, sy);
            sr += p.r as u64;
            sg += p.g as u64;
            sb += p.b as u64;
            sa += p.a as u64;
            k += 1;
        }
        let mut vy: u32 = 0;
        while vy < src.h {
            out.set_pixel(x, vy, Rgba8 {
                r: (sr / diam) as u8,
                g: (sg / diam) as u8,
                b: (sb / diam) as u8,
                a: (sa / diam) as u8,
            });
            let rem_y = clamp_i32((vy as i32) - (r as i32), 0, (src.h as i32) - 1) as u32;
            let add_y = clamp_i32((vy as i32) + (r as i32) + 1, 0, (src.h as i32) - 1) as u32;
            let pr = tmp.get_pixel(x, rem_y);
            let pa = tmp.get_pixel(x, add_y);
            sr = sr + (pa.r as u64) - (pr.r as u64);
            sg = sg + (pa.g as u64) - (pr.g as u64);
            sb = sb + (pa.b as u64) - (pr.b as u64);
            sa = sa + (pa.a as u64) - (pr.a as u64);
            vy += 1;
        }
        x += 1;
    }
    out
}

/// 3-pass separable box blur approximating a true Gaussian kernel.
pub fn gaussian_blur(src: &Surface, radius: u32) -> Surface {
    let r = clamp_u32(radius, 0, 120);
    if r == 0 {
        return src.clone_surface();
    }
    let pass1 = box_blur_once(src, r);
    let pass2 = box_blur_once(&pass1, r);
    box_blur_once(&pass2, r)
}

/// Unsharp Mask filter (`amount_pct: 0..=500`, `radius: 1..=60`, `threshold: 0..=255`).
pub fn unsharp_mask(src: &Surface, radius: u32, amount_pct: u32, threshold: u8) -> Surface {
    let blurred = gaussian_blur(src, radius);
    let mut out = Surface::blank(src.w, src.h);
    let amt = amount_pct as i32;
    let thr = threshold as i32;
    let mut y: u32 = 0;
    while y < src.h {
        let mut x: u32 = 0;
        while x < src.w {
            let p = src.get_pixel(x, y);
            let b = blurred.get_pixel(x, y);
            let dr = (p.r as i32) - (b.r as i32);
            let dg = (p.g as i32) - (b.g as i32);
            let db = (p.b as i32) - (b.b as i32);
            let nr = if dr > thr || dr < (0 - thr) { clamp_u8_i32((p.r as i32) + (dr * amt) / 100) } else { p.r };
            let ng = if dg > thr || dg < (0 - thr) { clamp_u8_i32((p.g as i32) + (dg * amt) / 100) } else { p.g };
            let nb = if db > thr || db < (0 - thr) { clamp_u8_i32((p.b as i32) + (db * amt) / 100) } else { p.b };
            out.set_pixel(x, y, Rgba8 { r: nr, g: ng, b: nb, a: p.a });
            x += 1;
        }
        y += 1;
    }
    out
}

/// High Pass filter centered around mid-gray (128).
pub fn high_pass(src: &Surface, radius: u32) -> Surface {
    let blurred = gaussian_blur(src, radius);
    let mut out = Surface::blank(src.w, src.h);
    let mut y: u32 = 0;
    while y < src.h {
        let mut x: u32 = 0;
        while x < src.w {
            let p = src.get_pixel(x, y);
            let b = blurred.get_pixel(x, y);
            out.set_pixel(x, y, Rgba8 {
                r: clamp_u8_i32(128 + (p.r as i32) - (b.r as i32)),
                g: clamp_u8_i32(128 + (p.g as i32) - (b.g as i32)),
                b: clamp_u8_i32(128 + (p.b as i32) - (b.b as i32)),
                a: p.a,
            });
            x += 1;
        }
        y += 1;
    }
    out
}

/// Mosaic Pixelate filter with block size `cell >= 1`.
pub fn pixelate_mosaic(src: &Surface, raw_cell: u32) -> Surface {
    let cell = clamp_u32(raw_cell, 1, 256);
    let mut out = Surface::blank(src.w, src.h);
    let mut by: u32 = 0;
    while by < src.h {
        let y_end = crate::rt_core::geom::min_u32(by + cell, src.h);
        let mut bx: u32 = 0;
        while bx < src.w {
            let x_end = crate::rt_core::geom::min_u32(bx + cell, src.w);
            let mut sr: u64 = 0;
            let mut sg: u64 = 0;
            let mut sb: u64 = 0;
            let mut sa: u64 = 0;
            let mut cnt: u64 = 0;
            let mut y = by;
            while y < y_end {
                let mut x = bx;
                while x < x_end {
                    let p = src.get_pixel(x, y);
                    sr += p.r as u64;
                    sg += p.g as u64;
                    sb += p.b as u64;
                    sa += p.a as u64;
                    cnt += 1;
                    x += 1;
                }
                y += 1;
            }
            if cnt > 0 {
                let avg = Rgba8 { r: (sr / cnt) as u8, g: (sg / cnt) as u8, b: (sb / cnt) as u8, a: (sa / cnt) as u8 };
                out.fill_rect(Rect::new(bx, by, x_end - bx, y_end - by), avg);
            }
            bx += cell;
        }
        by += cell;
    }
    out
}

/// Emboss relief filter.
pub fn emboss_filter(src: &Surface) -> Surface {
    let mut out = Surface::blank(src.w, src.h);
    let mut y: u32 = 0;
    while y < src.h {
        let y0 = if y > 0 { y - 1 } else { 0 };
        let y1 = if y + 1 < src.h { y + 1 } else { src.h - 1 };
        let mut x: u32 = 0;
        while x < src.w {
            let x0 = if x > 0 { x - 1 } else { 0 };
            let x1 = if x + 1 < src.w { x + 1 } else { src.w - 1 };
            let a = src.get_pixel(x0, y0);
            let b = src.get_pixel(x1, y1);
            let c = src.get_pixel(x, y);
            out.set_pixel(x, y, Rgba8 {
                r: clamp_u8_i32(128 + (b.r as i32) - (a.r as i32)),
                g: clamp_u8_i32(128 + (b.g as i32) - (a.g as i32)),
                b: clamp_u8_i32(128 + (b.b as i32) - (a.b as i32)),
                a: c.a,
            });
            x += 1;
        }
        y += 1;
    }
    out
}

/// Find Edges Sobel gradient magnitude filter.
pub fn find_edges_filter(src: &Surface) -> Surface {
    let mut out = Surface::blank(src.w, src.h);
    let mut y: u32 = 0;
    while y < src.h {
        let y0 = if y > 0 { y - 1 } else { 0 };
        let y1 = if y + 1 < src.h { y + 1 } else { src.h - 1 };
        let mut x: u32 = 0;
        while x < src.w {
            let x0 = if x > 0 { x - 1 } else { 0 };
            let x1 = if x + 1 < src.w { x + 1 } else { src.w - 1 };
            let l00 = luma_u8(src.get_pixel(x0, y0).r, src.get_pixel(x0, y0).g, src.get_pixel(x0, y0).b) as i32;
            let l10 = luma_u8(src.get_pixel(x, y0).r, src.get_pixel(x, y0).g, src.get_pixel(x, y0).b) as i32;
            let l20 = luma_u8(src.get_pixel(x1, y0).r, src.get_pixel(x1, y0).g, src.get_pixel(x1, y0).b) as i32;
            let l02 = luma_u8(src.get_pixel(x0, y1).r, src.get_pixel(x0, y1).g, src.get_pixel(x0, y1).b) as i32;
            let l12 = luma_u8(src.get_pixel(x, y1).r, src.get_pixel(x, y1).g, src.get_pixel(x, y1).b) as i32;
            let l22 = luma_u8(src.get_pixel(x1, y1).r, src.get_pixel(x1, y1).g, src.get_pixel(x1, y1).b) as i32;
            let l01 = luma_u8(src.get_pixel(x0, y).r, src.get_pixel(x0, y).g, src.get_pixel(x0, y).b) as i32;
            let l21 = luma_u8(src.get_pixel(x1, y).r, src.get_pixel(x1, y).g, src.get_pixel(x1, y).b) as i32;
            let gx = (l20 + 2 * l21 + l22) - (l00 + 2 * l01 + l02);
            let gy = (l02 + 2 * l12 + l22) - (l00 + 2 * l10 + l20);
            let mag = isqrt_u64((gx * gx + gy * gy) as u64) as i32;
            let v = clamp_u8_i32(255 - mag);
            out.set_pixel(x, y, Rgba8 { r: v, g: v, b: v, a: src.get_pixel(x, y).a });
            x += 1;
        }
        y += 1;
    }
    out
}

/// Deterministic coordinate-hashed Add Noise filter (`amount: 0..=100`, `mono: bool`).
pub fn add_noise(src: &Surface, amount: u8, mono: bool, seed: u32) -> Surface {
    let mut out = Surface::blank(src.w, src.h);
    let amp = clamp_u32(amount as u32, 0, 100) as i32;
    let mut y: u32 = 0;
    while y < src.h {
        let mut x: u32 = 0;
        while x < src.w {
            let p = src.get_pixel(x, y);
            let nr = ((coord_hash_u8(x, y, seed) as i32) - 128) * amp / 100;
            if mono {
                out.set_pixel(x, y, Rgba8 {
                    r: clamp_u8_i32((p.r as i32) + nr),
                    g: clamp_u8_i32((p.g as i32) + nr),
                    b: clamp_u8_i32((p.b as i32) + nr),
                    a: p.a,
                });
            } else {
                let ng = ((coord_hash_u8(x, y, seed.wrapping_add(17u32)) as i32) - 128) * amp / 100;
                let nb = ((coord_hash_u8(x, y, seed.wrapping_add(53u32)) as i32) - 128) * amp / 100;
                out.set_pixel(x, y, Rgba8 {
                    r: clamp_u8_i32((p.r as i32) + nr),
                    g: clamp_u8_i32((p.g as i32) + ng),
                    b: clamp_u8_i32((p.b as i32) + nb),
                    a: p.a,
                });
            }
            x += 1;
        }
        y += 1;
    }
    out
}

/// Twirl distortion filter around canvas center (`angle_deg: -999..=999`).
pub fn twirl_filter(src: &Surface, angle_deg: i32) -> Surface {
    let mut out = Surface::blank(src.w, src.h);
    let cx = (src.w / 2) as i32;
    let cy = (src.h / 2) as i32;
    let rad = (if cx < cy { cx } else { cy }) as u64;
    if rad == 0 {
        return src.clone_surface();
    }
    let mut y: u32 = 0;
    while y < src.h {
        let dy = (y as i32) - cy;
        let mut x: u32 = 0;
        while x < src.w {
            let dx = (x as i32) - cx;
            let dist = isqrt_u64(((dx as i64) * (dx as i64) + (dy as i64) * (dy as i64)) as u64);
            if dist < rad {
                let twist = ((rad - dist) as i64 * (angle_deg as i64) / (rad as i64)) as i32;
                let c = cos_deg_fp(twist) as i64;
                let s = sin_deg_fp(twist) as i64;
                let sx = cx + (((dx as i64) * c - (dy as i64) * s) / 10000i64) as i32;
                let sy = cy + (((dx as i64) * s + (dy as i64) * c) / 10000i64) as i32;
                let csx = clamp_i32(sx, 0, (src.w as i32) - 1) as u32;
                let csy = clamp_i32(sy, 0, (src.h as i32) - 1) as u32;
                out.set_pixel(x, y, src.get_pixel(csx, csy));
            } else {
                out.set_pixel(x, y, src.get_pixel(x, y));
            }
            x += 1;
        }
        y += 1;
    }
    out
}

/// Vignette darkening / lightening filter (`strength: 0..=100`).
pub fn vignette_filter(src: &Surface, strength: u8) -> Surface {
    let mut out = Surface::blank(src.w, src.h);
    let cx = (src.w / 2) as i64;
    let cy = (src.h / 2) as i64;
    let max_d2 = cx * cx + cy * cy + 1;
    let st = clamp_u32(strength as u32, 0, 100) as i64;
    let mut y: u32 = 0;
    while y < src.h {
        let dy = (y as i64) - cy;
        let mut x: u32 = 0;
        while x < src.w {
            let dx = (x as i64) - cx;
            let d2 = dx * dx + dy * dy;
            let falloff = (d2 * st) / max_d2;
            let scale = 100 - clamp_i32(falloff as i32, 0, 100) as i64;
            let p = src.get_pixel(x, y);
            out.set_pixel(x, y, Rgba8 {
                r: ((p.r as i64) * scale / 100) as u8,
                g: ((p.g as i64) * scale / 100) as u8,
                b: ((p.b as i64) * scale / 100) as u8,
                a: p.a,
            });
            x += 1;
        }
        y += 1;
    }
    out
}

/// Procedural Clouds renderer (multi-octave deterministic value noise).
pub fn render_clouds(w: u32, h: u32, fg: Rgba8, bg: Rgba8, seed: u32) -> Surface {
    let mut out = Surface::blank(w, h);
    let mut y: u32 = 0;
    while y < h {
        let mut x: u32 = 0;
        while x < w {
            let mut acc: u32 = 0;
            let mut step: u32 = 64;
            let mut weight: u32 = 128;
            let mut oct: u32 = 0;
            while oct < 4 {
                let gx = x / step;
                let gy = y / step;
                let fx = ((x % step) * 255) / step;
                let fy = ((y % step) * 255) / step;
                let v00 = coord_hash_u8(gx, gy, seed.wrapping_add(oct * 31u32)) as i32;
                let v10 = coord_hash_u8(gx + 1, gy, seed.wrapping_add(oct * 31u32)) as i32;
                let v01 = coord_hash_u8(gx, gy + 1, seed.wrapping_add(oct * 31u32)) as i32;
                let v11 = coord_hash_u8(gx + 1, gy + 1, seed.wrapping_add(oct * 31u32)) as i32;
                let top = v00 + ((v10 - v00) * (fx as i32)) / 255;
                let bot = v01 + ((v11 - v01) * (fx as i32)) / 255;
                let val = clamp_i32(top + ((bot - top) * (fy as i32)) / 255, 0, 255) as u32;
                acc += (val * weight) / 240;
                step = if step > 4 { step / 2 } else { 4 };
                weight /= 2;
                oct += 1;
            }
            let t = clamp_u8_u32(acc);
            out.set_pixel(x, y, Rgba8 {
                r: lerp_u8(bg.r, fg.r, t),
                g: lerp_u8(bg.g, fg.g, t),
                b: lerp_u8(bg.b, fg.b, t),
                a: 255,
            });
            x += 1;
        }
        y += 1;
    }
    out
}

/// Computes full 256-bin R/G/B/Luminance histogram and summary stats.
pub fn compute_histogram(surf: &Surface) -> Histogram {
    let mut r_bins = Vec::new();
    let mut g_bins = Vec::new();
    let mut b_bins = Vec::new();
    let mut l_bins = Vec::new();
    let mut k: usize = 0;
    while k < 256 {
        r_bins.push(0u32);
        g_bins.push(0u32);
        b_bins.push(0u32);
        l_bins.push(0u32);
        k += 1;
    }
    let mut total: u64 = 0;
    let mut sum_luma: u64 = 0;
    let mut min_l: u8 = 255;
    let mut max_l: u8 = 0;
    let mut y: u32 = 0;
    while y < surf.h {
        let mut x: u32 = 0;
        while x < surf.w {
            let p = surf.get_pixel(x, y);
            if p.a > 0 {
                let l = luma_u8(p.r, p.g, p.b);
                r_bins[p.r as usize] += 1;
                g_bins[p.g as usize] += 1;
                b_bins[p.b as usize] += 1;
                l_bins[l as usize] += 1;
                sum_luma += l as u64;
                if l < min_l { min_l = l; }
                if l > max_l { max_l = l; }
                total += 1;
            }
            x += 1;
        }
        y += 1;
    }
    let mean_luma = if total == 0 { 0 } else { (sum_luma / total) as u8 };
    let mut median_luma: u8 = 0;
    if total > 0 {
        let half = total / 2;
        let mut acc: u64 = 0;
        let mut i: usize = 0;
        while i < 256 {
            acc += l_bins[i] as u64;
            if acc >= half {
                median_luma = i as u8;
                break;
            }
            i += 1;
        }
    } else {
        min_l = 0;
    }
    Histogram {
        r: r_bins,
        g: g_bins,
        b: b_bins,
        luma: l_bins,
        total_pixels: total,
        mean_luma,
        median_luma,
        min_luma: min_l,
        max_luma: max_l,
    }
}

/// Generates a rectangular selection mask (`0` or `255`).
pub fn select_rect(w: u32, h: u32, r: Rect) -> Mask8 {
    let mut m = Mask8::new(w, h, 0);
    let cr = crate::rt_core::geom::clamp_rect(w, h, r);
    let mut y = cr.y;
    while y < cr.y + cr.h {
        let mut x = cr.x;
        while x < cr.x + cr.w {
            m.set(x, y, 255);
            x += 1;
        }
        y += 1;
    }
    m
}

/// Generates an elliptical selection mask inscribed in `r`.
pub fn select_ellipse(w: u32, h: u32, r: Rect) -> Mask8 {
    let mut m = Mask8::new(w, h, 0);
    let cr = crate::rt_core::geom::clamp_rect(w, h, r);
    if cr.w == 0 || cr.h == 0 {
        return m;
    }
    let rx2 = (cr.w as i64) * (cr.w as i64);
    let ry2 = (cr.h as i64) * (cr.h as i64);
    let cx2 = (cr.x as i64) * 2 + (cr.w as i64);
    let cy2 = (cr.y as i64) * 2 + (cr.h as i64);
    let mut y = cr.y;
    while y < cr.y + cr.h {
        let dy = (y as i64) * 2 + 1 - cy2;
        let dy_term = dy * dy * rx2;
        let mut x = cr.x;
        while x < cr.x + cr.w {
            let dx = (x as i64) * 2 + 1 - cx2;
            if dx * dx * ry2 + dy_term <= rx2 * ry2 {
                m.set(x, y, 255);
            }
            x += 1;
        }
        y += 1;
    }
    m
}

fn color_within_tol(a: Rgba8, b: Rgba8, tol: u8) -> bool {
    let t = tol as u32;
    abs_diff_u32(a.r as u32, b.r as u32) <= t
        && abs_diff_u32(a.g as u32, b.g as u32) <= t
        && abs_diff_u32(a.b as u32, b.b as u32) <= t
        && abs_diff_u32(a.a as u32, b.a as u32) <= t
}

/// Magic Wand selection (`contiguous` BFS stack or global color match).
pub fn select_magic_wand(surf: &Surface, sx: u32, sy: u32, tolerance: u8, contiguous: bool) -> Mask8 {
    let mut m = Mask8::new(surf.w, surf.h, 0);
    if sx >= surf.w || sy >= surf.h {
        return m;
    }
    let target = surf.get_pixel(sx, sy);
    if !contiguous {
        let mut y: u32 = 0;
        while y < surf.h {
            let mut x: u32 = 0;
            while x < surf.w {
                if color_within_tol(surf.get_pixel(x, y), target, tolerance) {
                    m.set(x, y, 255);
                }
                x += 1;
            }
            y += 1;
        }
        return m;
    }
    let mut stack_x = Vec::new();
    let mut stack_y = Vec::new();
    m.set(sx, sy, 255);
    stack_x.push(sx);
    stack_y.push(sy);
    while stack_x.len() > 0 {
        let cx = match stack_x.pop() {
            Some(v) => v,
            None => break,
        };
        let cy = match stack_y.pop() {
            Some(v) => v,
            None => break,
        };
        if cx > 0 && m.get(cx - 1, cy) == 0 && color_within_tol(surf.get_pixel(cx - 1, cy), target, tolerance) {
            m.set(cx - 1, cy, 255);
            stack_x.push(cx - 1);
            stack_y.push(cy);
        }
        if cx + 1 < surf.w && m.get(cx + 1, cy) == 0 && color_within_tol(surf.get_pixel(cx + 1, cy), target, tolerance) {
            m.set(cx + 1, cy, 255);
            stack_x.push(cx + 1);
            stack_y.push(cy);
        }
        if cy > 0 && m.get(cx, cy - 1) == 0 && color_within_tol(surf.get_pixel(cx, cy - 1), target, tolerance) {
            m.set(cx, cy - 1, 255);
            stack_x.push(cx);
            stack_y.push(cy - 1);
        }
        if cy + 1 < surf.h && m.get(cx, cy + 1) == 0 && color_within_tol(surf.get_pixel(cx, cy + 1), target, tolerance) {
            m.set(cx, cy + 1, 255);
            stack_x.push(cx);
            stack_y.push(cy + 1);
        }
    }
    m
}
