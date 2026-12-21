//! The connection between the complete models and the simplified values in `Layer.adjustment`.
//!
//! Older readers use only `Layer.adjustment`. [`to_simple`] gives them the nearest look, and
//! [`from_simple`] makes a complete model for a layer that has only simplified values.

use std::sync::Arc;

use super::fields::region_curve;
use super::lut::Lut;
use super::model::*;
use super::prepare::prepare;
use super::tone::{luma, unit3};
use crate::rt_core::algo::eval_adjustment_pixel;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::AdjustmentParams as Simple;

fn rgba([r, g, b]: [u8; 3]) -> Rgba8 {
    Rgba8::new(r, g, b, 255)
}

/// The nearest simplified values.
pub fn to_simple(a: &Adjustment) -> Simple {
    let p = prepare(a);
    match a {
        Adjustment::BrightnessContrast(b) => Simple::BrightnessContrast { brightness: b.brightness, contrast: b.contrast },
        Adjustment::Levels(l) => {
            let c = &l.channels[0];
            Simple::Levels {
                in_black: c.input_black.clamp(0, 254) as u8,
                in_white: c.input_white.clamp(1, 255) as u8,
                gamma_x100: (c.gamma * 100.0).round().clamp(10.0, 999.0) as u16,
                out_black: c.output_black.clamp(0, 255) as u8,
                out_white: c.output_white.clamp(0, 255) as u8,
            }
        }
        Adjustment::Curves(c) => {
            let [shadows, midtones, highlights] = fit_regions(&c.channels[0].sample(c.interpolation));
            Simple::Curves { shadows, midtones, highlights, black_pt: 0, white_pt: 255 }
        }
        Adjustment::Exposure(e) => Simple::Exposure {
            exposure_x100: (e.exposure * 100.0).round() as i32,
            offset_x1000: (e.offset * 1000.0).round() as i32,
            gamma_x100: (e.gamma * 100.0).round().clamp(10.0, 999.0) as u16,
        },
        Adjustment::Vibrance(v) => Simple::Vibrance { vibrance: v.vibrance, saturation: v.saturation },
        Adjustment::HueSaturation(h) if h.colorize => Simple::HueSaturation {
            hue: if h.colorize_hue > 180 { h.colorize_hue - 360 } else { h.colorize_hue },
            saturation: (h.colorize_saturation * 2 - 100).clamp(-100, 100),
            lightness: h.colorize_lightness,
            colorize: true,
        },
        Adjustment::HueSaturation(h) => Simple::HueSaturation { hue: h.hue, saturation: h.saturation, lightness: h.lightness, colorize: false },
        Adjustment::ColorBalance(c) => {
            let [s, m, h] = [c.shadows, c.midtones, c.highlights].map(|r| r.map(|v| v as i16));
            Simple::ColorBalance {
                shadows_r: s[0],
                shadows_g: s[1],
                shadows_b: s[2],
                mid_r: m[0],
                mid_g: m[1],
                mid_b: m[2],
                hi_r: h[0],
                hi_g: h[1],
                hi_b: h[2],
            }
        }
        Adjustment::BlackAndWhite(b) => {
            let [reds, yellows, greens, cyans, blues, magentas] = b.weights().map(|v| v as i16);
            Simple::BlackWhite { reds, yellows, greens, cyans, blues, magentas }
        }
        Adjustment::PhotoFilter(f) => Simple::PhotoFilter { color: rgba(f.color), density: ((f.density.clamp(0, 100) * 255 + 50) / 100) as u8 },
        Adjustment::ChannelMixer(m) => {
            let [r, g, b] = if m.monochrome { [m.gray[0], m.gray[1], m.gray[2]] } else { [m.red[0], m.green[1], m.blue[2]] };
            Simple::ChannelMixer { r_pct: r as i16, g_pct: g as i16, b_pct: b as i16, mono: m.monochrome }
        }
        Adjustment::ColorLookup(_) => {
            let at = |v: f32| p.apply([v; 3]);
            let middle = at(0.5);
            let slope = (luma(at(0.7)) - luma(at(0.3))) / 0.4;
            Simple::ColorLookup {
                warmth: ((middle[0] - middle[2]) * 255.0).round().clamp(-100.0, 100.0) as i16,
                contrast: ((slope - 1.0) * 100.0).round().clamp(-100.0, 100.0) as i16,
                fade: (luma(at(0.0)) * 3.0 * 255.0).round().clamp(0.0, 255.0) as u8,
            }
        }
        Adjustment::Invert => Simple::Invert,
        Adjustment::Posterize(q) => Simple::Posterize { levels: q.levels.clamp(2, 255) as u8 },
        Adjustment::Threshold(t) => Simple::Threshold { level: t.level.clamp(0, 255) as u8 },
        Adjustment::GradientMap(_) => {
            let c = |v: f32| rgba(p.apply([v; 3]).map(super::tone::to_byte));
            Simple::GradientMap { dark: c(0.0), light: c(1.0) }
        }
        Adjustment::SelectiveColor(s) => {
            let mean = |i: usize| (s.ranges.iter().map(|r| r[i]).sum::<i32>() / 9) as i16;
            Simple::SelectiveColor { cyan: mean(0), magenta: mean(1), yellow: mean(2), black: mean(3) }
        }
    }
}

/// The three region values whose curve is nearest to the 256 output values.
fn fit_regions(curve: &[f32]) -> [i16; 3] {
    let (mut m, mut r) = ([[0.0f64; 3]; 3], [0.0f64; 3]);
    for (i, &y) in curve.iter().enumerate() {
        let v = i as f64 / 255.0;
        let w = [(1.0 - v).powi(2), 4.0 * v * (1.0 - v), v * v];
        for a in 0..3 {
            r[a] += w[a] * (y as f64 - i as f64);
            for b in 0..3 {
                m[a][b] += w[a] * w[b];
            }
        }
    }
    // Cramer's rule for the three normal equations.
    let det = |m: &[[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let d = det(&m);
    std::array::from_fn(|k| {
        let mut n = m;
        for a in 0..3 {
            n[a][k] = r[a];
        }
        (det(&n) / d).round().clamp(-100.0, 100.0) as i16
    })
}

/// A complete model with the look of the simplified values.
pub fn from_simple(s: Simple) -> Adjustment {
    let mut a = match s {
        Simple::BrightnessContrast { brightness, contrast } => Adjustment::BrightnessContrast(BrightnessContrast {
            brightness: brightness.clamp(-100, 100),
            contrast: contrast.clamp(-100, 100),
            use_legacy: true,
        }),
        Simple::Levels { in_black, in_white, gamma_x100, out_black, out_white } => {
            let black = (in_black as i32).min(253);
            let mut l = Levels::default();
            l.channels[0] = LevelsChannel {
                input_black: black,
                gamma: (gamma_x100 as f32 / 100.0).clamp(0.1, 9.99),
                input_white: (in_white as i32).max(black + 1).max(2),
                output_black: out_black as i32,
                output_white: out_white as i32,
            };
            Adjustment::Levels(l)
        }
        Simple::Curves { shadows, midtones, highlights, black_pt, white_pt } => {
            let mut c = Curves::default();
            if [shadows, midtones, highlights] != [0; 3] || black_pt != 0 || white_pt != 255 {
                c.channels[0] = region_curve([shadows as i32, midtones as i32, highlights as i32], black_pt as i32, white_pt as i32);
            }
            Adjustment::Curves(c)
        }
        Simple::Exposure { exposure_x100, offset_x1000, gamma_x100 } => Adjustment::Exposure(Exposure {
            exposure: (exposure_x100 as f32 / 100.0).clamp(-20.0, 20.0),
            offset: (offset_x1000 as f32 / 1000.0).clamp(-0.5, 0.5),
            gamma: (gamma_x100 as f32 / 100.0).clamp(0.01, 9.99),
        }),
        Simple::Vibrance { vibrance, saturation } => {
            Adjustment::Vibrance(Vibrance { vibrance: vibrance.clamp(-100, 100), saturation: saturation.clamp(-100, 100), ..Default::default() })
        }
        Simple::HueSaturation { hue, saturation, lightness, colorize } => {
            let (saturation, lightness) = (saturation.clamp(-100, 100), lightness.clamp(-100, 100));
            Adjustment::HueSaturation(match colorize {
                true => HueSaturation {
                    colorize,
                    colorize_hue: hue.rem_euclid(360),
                    colorize_saturation: (saturation + 100) / 2,
                    colorize_lightness: lightness,
                    ..Default::default()
                },
                false => HueSaturation { hue: hue.clamp(-180, 180), saturation, lightness, ..Default::default() },
            })
        }
        Simple::ColorBalance { shadows_r, shadows_g, shadows_b, mid_r, mid_g, mid_b, hi_r, hi_g, hi_b } => {
            let row = |v: [i16; 3]| v.map(|v| (v as i32).clamp(-100, 100));
            Adjustment::ColorBalance(ColorBalance {
                shadows: row([shadows_r, shadows_g, shadows_b]),
                midtones: row([mid_r, mid_g, mid_b]),
                highlights: row([hi_r, hi_g, hi_b]),
                preserve_luminosity: false,
            })
        }
        Simple::BlackWhite { reds, yellows, greens, cyans, blues, magentas } => Adjustment::BlackAndWhite(BlackAndWhite::from_weights(
            [reds, yellows, greens, cyans, blues, magentas].map(|v| (v as i32).clamp(-200, 300)),
        )),
        Simple::PhotoFilter { color, density } => Adjustment::PhotoFilter(PhotoFilter {
            filter: CUSTOM.into(),
            color: [color.r, color.g, color.b],
            density: ((density as i32 * 100 + 127) / 255).clamp(1, 100),
            preserve_luminosity: false,
        }),
        Simple::ChannelMixer { r_pct, g_pct, b_pct, mono } => {
            let [r, g, b] = [r_pct, g_pct, b_pct].map(|v| (v as i32).clamp(-200, 200));
            Adjustment::ChannelMixer(match mono {
                true => ChannelMixer { gray: [r, g, b, 0], monochrome: true, ..Default::default() },
                false => ChannelMixer { red: [r, 0, 0, 0], green: [0, g, 0, 0], blue: [0, 0, b, 0], ..Default::default() },
            })
        }
        Simple::Invert => Adjustment::Invert,
        Simple::Posterize { levels } => Adjustment::Posterize(Posterize { levels: (levels as i32).max(2) }),
        Simple::Threshold { level } => Adjustment::Threshold(Threshold { level: (level as i32).max(1) }),
        Simple::GradientMap { dark, light } => Adjustment::GradientMap(GradientMap {
            gradient: Gradient::two([dark.r, dark.g, dark.b], [light.r, light.g, light.b]),
            ..Default::default()
        }),
        Simple::SelectiveColor { cyan, magenta, yellow, black } => Adjustment::SelectiveColor(SelectiveColor {
            ranges: [[cyan, magenta, yellow, black].map(|v| (v as i32).clamp(-100, 100)); 9],
            method: InkMethod::Absolute,
        }),
        Simple::ColorLookup { warmth: 0, contrast: 0, fade: 0 } => Adjustment::ColorLookup(ColorLookup::default()),
        // The three values have no equal in the complete model, so a table keeps their look.
        Simple::ColorLookup { .. } => {
            let f = |c: [f32; 3]| {
                let [r, g, b] = c.map(super::tone::to_byte);
                let q = eval_adjustment_pixel(Rgba8::new(r, g, b, 255), s);
                unit3([q.r, q.g, q.b])
            };
            let table = Some(Arc::new(Lut::from_fn("Converted look", 17, f)));
            Adjustment::ColorLookup(ColorLookup { table, file: "Converted look".into(), ..Default::default() })
        }
    };
    // All values above are inside their ranges. The check also sorts lists.
    if a.validate().is_err() {
        a = Adjustment::new(a.key()).unwrap_or(Adjustment::Invert);
    }
    a
}
