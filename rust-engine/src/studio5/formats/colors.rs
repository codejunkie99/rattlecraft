//! Colors of preset files in their own color space, with conversions to sRGB.
//!
//! Lab values use the white point D50, as Photoshop and ICC profiles do. The conversion to
//! sRGB uses the Bradford adaptation. CMYK values use the ink model of the engine, because a
//! preset file has no profile.

use serde::{Deserialize, Serialize};

use crate::color_modes;
use crate::rt_core::color::Rgba8;

/// A color with the values of its color space.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "space", content = "values", rename_all = "lowercase")]
pub enum SwatchColor {
    /// sRGB values from 0 to 1 with the sRGB transfer curve.
    Rgb([f32; 3]),
    /// Hue, saturation and brightness from 0 to 1.
    Hsb([f32; 3]),
    /// Ink from 0 (paper) to 1 (full ink).
    Cmyk([f32; 4]),
    /// Lightness 0 to 100, a and b from -128 to 127.
    Lab([f32; 3]),
    /// 0 is black and 1 is white.
    Gray(f32),
}

impl SwatchColor {
    pub fn from_rgb8(c: [u8; 3]) -> Self {
        Self::Rgb(c.map(|v| v as f32 / 255.0))
    }

    pub fn is_finite(&self) -> bool {
        match self {
            Self::Rgb(v) | Self::Hsb(v) | Self::Lab(v) => v.iter().all(|c| c.is_finite()),
            Self::Cmyk(v) => v.iter().all(|c| c.is_finite()),
            Self::Gray(v) => v.is_finite(),
        }
    }

    /// The color as sRGB values from 0 to 1. Colors outside sRGB are clipped.
    pub fn to_rgb(&self) -> [f32; 3] {
        let v = match *self {
            Self::Rgb(v) => v,
            Self::Hsb(v) => hsb_to_rgb(v),
            Self::Cmyk(v) => cmyk_to_rgb(v),
            Self::Lab(v) => lab_to_rgb(v),
            Self::Gray(v) => [v; 3],
        };
        v.map(|c| if c.is_finite() { c.clamp(0.0, 1.0) } else { 0.0 })
    }

    pub fn to_rgb8(&self) -> [u8; 3] {
        self.to_rgb().map(unit_to_u8)
    }

    /// A short text for the UI, for example `C 100 M 0 Y 0 K 10`.
    pub fn describe(&self) -> String {
        let pct = |v: f32| (v * 100.0).round();
        match self {
            Self::Rgb(_) => hex(self.to_rgb8()),
            Self::Hsb([h, s, b]) => format!("H {} S {} B {}", (h * 360.0).round(), pct(*s), pct(*b)),
            Self::Cmyk([c, m, y, k]) => format!("C {} M {} Y {} K {}", pct(*c), pct(*m), pct(*y), pct(*k)),
            Self::Lab([l, a, b]) => format!("L {} a {} b {}", l.round(), a.round(), b.round()),
            Self::Gray(v) => format!("Gray {}", pct(1.0 - v)),
        }
    }
}

pub fn unit_to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

pub fn decode_srgb(v: f64) -> f64 {
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

pub fn encode_srgb(v: f64) -> f64 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// The D50 white point of ICC profiles.
const WHITE: [f64; 3] = [0.964_22, 1.0, 0.825_21];
const EPSILON: f64 = 216.0 / 24389.0;
const KAPPA: f64 = 24389.0 / 27.0;

/// Converts D50 Lab to sRGB values. The result can be outside 0..1.
pub fn lab_to_rgb([l, a, b]: [f32; 3]) -> [f32; 3] {
    let fy = (l as f64 + 16.0) / 116.0;
    let f = [fy + a as f64 / 500.0, fy, fy - b as f64 / 200.0];
    let inv = |t: f64| if t * t * t > EPSILON { t * t * t } else { (116.0 * t - 16.0) / KAPPA };
    let y = if l as f64 > KAPPA * EPSILON { fy * fy * fy } else { l as f64 / KAPPA };
    let (x, y, z) = (inv(f[0]) * WHITE[0], y * WHITE[1], inv(f[2]) * WHITE[2]);
    [
        3.133_856_1 * x - 1.616_866_7 * y - 0.490_614_6 * z,
        -0.978_768_4 * x + 1.916_141_5 * y + 0.033_454_0 * z,
        0.071_945_3 * x - 0.228_991_4 * y + 1.405_242_7 * z,
    ]
    .map(|v| encode_srgb(v) as f32)
}

/// Converts sRGB values to D50 Lab.
pub fn rgb_to_lab(rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb.map(|v| decode_srgb(v as f64));
    let xyz = [
        0.436_074_7 * r + 0.385_064_9 * g + 0.143_080_4 * b,
        0.222_504_5 * r + 0.716_878_6 * g + 0.060_616_9 * b,
        0.013_932_2 * r + 0.097_104_5 * g + 0.714_173_3 * b,
    ];
    let f: [f64; 3] = std::array::from_fn(|i| {
        let t = xyz[i] / WHITE[i];
        if t > EPSILON { t.cbrt() } else { (KAPPA * t + 16.0) / 116.0 }
    });
    [(116.0 * f[1] - 16.0) as f32, (500.0 * (f[0] - f[1])) as f32, (200.0 * (f[1] - f[2])) as f32]
}

pub fn hsb_to_rgb([h, s, v]: [f32; 3]) -> [f32; 3] {
    let h = h.rem_euclid(1.0) * 6.0;
    let i = h.floor();
    let f = h - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i as i32 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

pub fn rgb_to_hsb([r, g, b]: [f32; 3]) -> [f32; 3] {
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    let h = if d <= 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h / 6.0, if max > 0.0 { d / max } else { 0.0 }, max]
}

/// Converts ink values to sRGB with the ink model of the engine.
pub fn cmyk_to_rgb([c, m, y, k]: [f32; 4]) -> [f32; 3] {
    let p = color_modes::cmyk_to_rgb(c, m, y, k, 255);
    [p.r, p.g, p.b].map(|v| v as f32 / 255.0)
}

pub fn rgb_to_cmyk(c: [u8; 3]) -> [f32; 4] {
    color_modes::rgb_to_cmyk(Rgba8::new(c[0], c[1], c[2], 255))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lab_has_the_known_values_for_the_primaries() {
        // The values that Photoshop shows for sRGB colors.
        for (rgb, lab) in [
            ([1.0, 0.0, 0.0], [54.29, 80.81, 69.89]),
            ([0.0, 1.0, 0.0], [87.82, -79.29, 80.99]),
            ([0.0, 0.0, 1.0], [29.57, 68.30, -112.03]),
            ([1.0, 1.0, 1.0], [100.0, 0.0, 0.0]),
            ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
        ] {
            let got = rgb_to_lab(rgb);
            for i in 0..3 {
                assert!((got[i] - lab[i]).abs() < 0.05, "{rgb:?}: {got:?}");
            }
        }
        for i in 0..=1000u32 {
            let c = [i * 7919 % 256, i * 104_729 % 256, i * 1_299_709 % 256].map(|v| v as u8);
            assert_eq!(SwatchColor::Lab(rgb_to_lab(c.map(|v| v as f32 / 255.0))).to_rgb8(), c);
            assert_eq!(SwatchColor::Hsb(rgb_to_hsb(c.map(|v| v as f32 / 255.0))).to_rgb8(), c);
            let ink = SwatchColor::Cmyk(rgb_to_cmyk(c)).to_rgb8();
            assert!(ink.iter().zip(&c).all(|(a, b)| a.abs_diff(*b) <= 1), "{c:?} {ink:?}");
        }
    }

    #[test]
    fn extreme_values_are_clipped() {
        assert_eq!(SwatchColor::Rgb([f32::NAN, f32::INFINITY, -5.0]).to_rgb8(), [0, 0, 0]);
        assert_eq!(SwatchColor::Lab([1e30, -1e30, 1e30]).to_rgb8().len(), 3);
        assert_eq!(SwatchColor::Gray(1.0).to_rgb8(), [255; 3]);
        assert_eq!(SwatchColor::Hsb([-0.5, 1.0, 1.0]).to_rgb8(), [0, 255, 255]);
        assert!(!SwatchColor::Lab([0.0, f32::NAN, 0.0]).is_finite());
        assert_eq!(SwatchColor::Cmyk([1.0, 0.0, 0.0, 0.1]).describe(), "C 100 M 0 Y 0 K 10");
    }
}
