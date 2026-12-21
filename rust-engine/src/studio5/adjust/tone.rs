//! Color math for the adjustments, in 32-bit floating point.

use std::sync::LazyLock;

/// Weights of red, green and blue in the luminosity. The luminosity blend modes use the same
/// weights, so "preserve luminosity" and a layer in the Color blend mode agree.
pub const LUMA: [f32; 3] = [0.3, 0.59, 0.11];

/// The value of each byte in the range 0..1. The byte path and the deep buffers divide in the
/// same way, so both paths give an adjustment exactly the same input.
pub static UNIT: [f32; 256] = {
    let mut t = [0.0; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = i as f32 / 255.0;
        i += 1;
    }
    t
};

/// Rounds a value to a byte. Values outside 0..1 clip, and NaN gives 0.
#[inline(always)]
pub fn to_byte(v: f32) -> u8 {
    (v * 255.0 + 0.5) as u8
}

#[inline(always)]
pub fn luma(c: [f32; 3]) -> f32 {
    LUMA[0] * c[0] + LUMA[1] * c[1] + LUMA[2] * c[2]
}

#[inline(always)]
pub fn max3(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2])
}

#[inline(always)]
pub fn min3(c: [f32; 3]) -> f32 {
    c[0].min(c[1]).min(c[2])
}

#[inline(always)]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline(always)]
pub fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)]
}

/// 0 at `a`, 1 at `b`, with a slope of zero at both ends.
pub fn smoothstep(a: f32, b: f32, v: f32) -> f32 {
    let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Moves the channels toward the luminosity `l` until all channels are in 0..1. The hue and
/// the luminosity stay. `l` must be the luminosity of `c` and in the range 0..1.
#[inline(always)]
pub fn clip_color(c: [f32; 3], l: f32) -> [f32; 3] {
    let (mn, mx) = (min3(c), max3(c));
    let mut k = 1.0f32;
    if mn < 0.0 {
        k = l / (l - mn);
    }
    if mx > 1.0 {
        k = k.min((1.0 - l) / (mx - l));
    }
    if k < 1.0 { [l + (c[0] - l) * k, l + (c[1] - l) * k, l + (c[2] - l) * k] } else { c }
}

/// Gives a color the luminosity `l` (0..1) and keeps its hue.
#[inline(always)]
pub fn set_luma(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - luma(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d], l)
}

/// The hue of a color as a position from 0 to 6. `mx` and `d` are the largest channel and the
/// difference between the largest and the smallest channel. `d` must not be 0.
#[inline(always)]
pub fn hue6(c: [f32; 3], mx: f32, d: f32) -> f32 {
    let h = if mx == c[0] {
        (c[1] - c[2]) / d
    } else if mx == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    if h < 0.0 { h + 6.0 } else { h }
}

/// The color with the hue `h` (0..6), the smallest channel `mn` and the range `d`.
#[inline(always)]
pub fn from_hue6(h: f32, mn: f32, d: f32) -> [f32; 3] {
    let r = ((h - 3.0).abs() - 1.0).clamp(0.0, 1.0);
    let g = (2.0 - (h - 2.0).abs()).clamp(0.0, 1.0);
    let b = (2.0 - (h - 4.0).abs()).clamp(0.0, 1.0);
    [mn + d * r, mn + d * g, mn + d * b]
}

/// Converts hue (degrees), saturation and lightness (0..1) to RGB.
pub fn hsl_to_rgb(hue: f32, s: f32, l: f32) -> [f32; 3] {
    let d = s * (1.0 - (2.0 * l - 1.0).abs());
    from_hue6(hue.rem_euclid(360.0) / 60.0, l - d * 0.5, d)
}

/// Converts RGB to hue (degrees), saturation and lightness (0..1).
pub fn rgb_to_hsl(c: [f32; 3]) -> [f32; 3] {
    let (mx, mn) = (max3(c), min3(c));
    let (d, l) = (mx - mn, (mx + mn) * 0.5);
    if d <= 0.0 {
        return [0.0, 0.0, l];
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
    [hue6(c, mx, d) * 60.0, s.min(1.0), l]
}

/// Bytes to 0..1.
pub fn unit3(c: [u8; 3]) -> [f32; 3] {
    [UNIT[c[0] as usize], UNIT[c[1] as usize], UNIT[c[2] as usize]]
}

// --- Fast smooth functions -------------------------------------------------------------

/// A smooth function on `[2^-octaves, 1)` as straight segments. All segments of one octave have
/// the same width, so the relative error is the same for dark and for bright values. The
/// segment number is the exponent and the first bits of the mantissa of the input.
pub struct SegmentTable {
    first: u32,
    shift: u32,
    seg: Vec<[f32; 2]>,
}

impl SegmentTable {
    pub fn new(octaves: u32, bits: u32, f: impl Fn(f64) -> f64) -> Self {
        let shift = 23 - bits;
        let first = (127 - octaves) << bits;
        let at = |i: u32| f(f32::from_bits((first + i) << shift) as f64);
        let seg = (0..octaves << bits)
            .map(|i| {
                let (a, b) = (at(i), at(i + 1));
                [a as f32, ((b - a) / (1u32 << shift) as f64) as f32]
            })
            .collect();
        Self { first, shift, seg }
    }

    /// `v` must be in the range of the table.
    #[inline(always)]
    pub fn eval(&self, v: f32) -> f32 {
        let bits = v.to_bits();
        let s = self.seg[((bits >> self.shift) - self.first) as usize];
        s[0] + s[1] * (bits & ((1 << self.shift) - 1)) as f32
    }
}

/// `v^exponent` for values from 0 to 1. The relative error is less than 0.000005.
pub struct Power {
    exponent: f32,
    low: f32,
    table: SegmentTable,
}

impl Power {
    pub fn new(exponent: f32) -> Self {
        let a = exponent.clamp(0.01, 100.0) as f64;
        // The error of a straight segment of relative width w is w² |a (a - 1)| / 8.
        let bits = (0.5 * ((a * (a - 1.0)).abs() / 2.4e-5).max(1.0).log2()).ceil().clamp(4.0, 13.0) as u32;
        // Below the table the function calls `powf`. This occurs only for values near black.
        let octaves = (20.0 / a).ceil().clamp(1.0, 17.0) as u32;
        Self { exponent: a as f32, low: (-(octaves as f32)).exp2(), table: SegmentTable::new(octaves, bits, |v| v.powf(a)) }
    }

    #[inline(always)]
    pub fn eval(&self, v: f32) -> f32 {
        if v >= self.low && v < 1.0 {
            self.table.eval(v)
        } else if v > 0.0 {
            v.powf(self.exponent)
        } else {
            0.0
        }
    }
}

/// The sRGB transfer curve. The adjustments use it as the transfer curve of all documents with
/// 8 and 16 bits per channel.
pub struct Transfer {
    decode: SegmentTable,
    encode: SegmentTable,
}

static TRANSFER: LazyLock<Transfer> = LazyLock::new(|| Transfer {
    decode: SegmentTable::new(5, 8, |v| ((v + 0.055) / 1.055).powf(2.4)),
    encode: SegmentTable::new(9, 7, |v| 1.055 * v.powf(1.0 / 2.4) - 0.055),
});

pub fn transfer() -> &'static Transfer {
    &TRANSFER
}

impl Transfer {
    /// Encoded value to linear light. Values above 1 continue the curve.
    #[inline(always)]
    pub fn decode(&self, v: f32) -> f32 {
        if v <= 0.04045 {
            v / 12.92
        } else if v < 1.0 {
            self.decode.eval(v)
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    }

    /// Linear light to encoded value. Values above 1 continue the curve.
    #[inline(always)]
    pub fn encode(&self, v: f32) -> f32 {
        if v <= 0.0031308 {
            v * 12.92
        } else if v < 1.0 {
            self.encode.eval(v)
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        }
    }

    #[inline(always)]
    pub fn decode3(&self, c: [f32; 3]) -> [f32; 3] {
        [self.decode(c[0]), self.decode(c[1]), self.decode(c[2])]
    }

    #[inline(always)]
    pub fn encode3(&self, c: [f32; 3]) -> [f32; 3] {
        [self.encode(c[0]), self.encode(c[1]), self.encode(c[2])]
    }
}

// --- Oklab -------------------------------------------------------------------------------

/// Linear sRGB to Oklab: lightness, green-red, blue-yellow.
pub fn linear_to_oklab(c: [f32; 3]) -> [f32; 3] {
    let l = (0.412_221_47 * c[0] + 0.536_332_54 * c[1] + 0.051_445_995 * c[2]).cbrt();
    let m = (0.211_903_5 * c[0] + 0.680_699_55 * c[1] + 0.107_396_96 * c[2]).cbrt();
    let s = (0.088_302_46 * c[0] + 0.281_718_84 * c[1] + 0.629_978_7 * c[2]).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// Oklab to linear sRGB. Colors outside the sRGB gamut give values outside 0..1.
pub fn oklab_to_linear(c: [f32; 3]) -> [f32; 3] {
    let l = c[0] + 0.396_337_78 * c[1] + 0.215_803_76 * c[2];
    let m = c[0] - 0.105_561_346 * c[1] - 0.063_854_17 * c[2];
    let s = c[0] - 0.089_484_18 * c[1] - 1.291_485_5 * c[2];
    let (l, m, s) = (l * l * l, m * m * m, s * s * s);
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
}

// --- Dither ------------------------------------------------------------------------------

/// Noise from 0 to 1 for one channel of the pixel at (x, y). The pattern is a two-dimensional
/// low-discrepancy sequence, so it has no visible clusters and is the same in each run.
#[inline(always)]
pub fn dither_noise(x: u32, y: u32, channel: u32) -> f32 {
    let n = x
        .wrapping_mul(0xC13F_A9A9)
        .wrapping_add(y.wrapping_mul(0x91E1_0DA5))
        .wrapping_add(channel.wrapping_mul(0x5555_5555));
    (n >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// Rounds a value to one of its two neighbor bytes. The average over many pixels is the value.
/// A value that is a whole byte does not change.
#[inline(always)]
pub fn to_byte_dithered(v: f32, noise: f32) -> u8 {
    (v * 255.0 + 0.001 + noise * 0.998) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_round_trip_and_clip() {
        for i in 0..=255u8 {
            assert_eq!(to_byte(UNIT[i as usize]), i);
            for (x, y) in [(0, 0), (5, 9), (4000, 3), (u32::MAX, u32::MAX)] {
                assert_eq!(to_byte_dithered(UNIT[i as usize], dither_noise(x, y, 1)), i);
            }
        }
        assert_eq!((to_byte(-3.0), to_byte(7.0), to_byte(f32::NAN)), (0, 255, 0));
    }

    #[test]
    fn dither_keeps_the_average() {
        let v = 100.25 / 255.0;
        let sum: u32 = (0..64).flat_map(|y| (0..64).map(move |x| to_byte_dithered(v, dither_noise(x, y, 0)) as u32)).sum();
        assert!((sum as f32 / 4096.0 - 100.25).abs() < 0.02, "{}", sum as f32 / 4096.0);
    }

    #[test]
    fn the_transfer_curve_is_exact_enough_for_16_bits() {
        let t = transfer();
        for i in 0..=65535u32 {
            let v = i as f64 / 65535.0;
            let linear = if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            let encoded = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
            assert!((t.decode(v as f32) as f64 - linear).abs() < 3e-6, "decode {v}");
            assert!((t.encode(v as f32) as f64 - encoded).abs() < 3e-6, "encode {v}");
        }
        assert_eq!(t.decode(1.0), 1.0);
        assert!((t.encode(t.decode(3.5)) - 3.5).abs() < 1e-5);
        assert!(t.decode(f32::NAN).is_nan() && t.encode(f32::INFINITY).is_infinite());
    }

    #[test]
    fn powers_are_exact_enough_for_16_bits() {
        for exponent in [0.1, 0.4545, 0.9, 1.0, 1.3, 2.2, 5.0, 10.0, 100.0] {
            let p = Power::new(exponent);
            for i in 0..=65535u32 {
                let v = i as f32 / 65535.0;
                let want = (v as f64).powf(exponent as f64);
                assert!((p.eval(v) as f64 - want).abs() < 7e-6, "{v}^{exponent}: {} and {want}", p.eval(v));
            }
            assert_eq!((p.eval(0.0), p.eval(1.0), p.eval(-1.0), p.eval(f32::NAN)), (0.0, 1.0, 0.0, 0.0));
        }
    }

    #[test]
    fn hue_and_luminosity_helpers() {
        // Orange: hue 30°, full saturation.
        let o = hsl_to_rgb(30.0, 1.0, 0.5);
        assert!((o[0] - 1.0).abs() < 1e-6 && (o[1] - 0.5).abs() < 1e-6 && o[2].abs() < 1e-6);
        for c in [[0.2, 0.7, 0.4], [0.9, 0.1, 0.3], [0.1, 0.2, 0.95], [0.5, 0.5, 0.5], [1.0, 0.0, 1.0]] {
            let [h, s, l] = rgb_to_hsl(c);
            let back = hsl_to_rgb(h, s, l);
            assert!((0..3).all(|i| (back[i] - c[i]).abs() < 1e-5), "{c:?} {back:?}");
        }
        // Red has the luminosity 0.3. The same hue with the luminosity 0.5 is a lighter red.
        let r = set_luma([1.0, 0.0, 0.0], 0.5);
        assert!((luma(r) - 0.5).abs() < 1e-6 && r[0] == 1.0 && (r[1] - r[2]).abs() < 1e-6, "{r:?}");
        assert_eq!(set_luma([0.9, 0.1, 0.4], 0.0), [0.0; 3]);
        let w = set_luma([0.9, 0.1, 0.4], 1.0);
        assert!(w.iter().all(|v| (v - 1.0).abs() < 1e-6), "{w:?}");
    }

    #[test]
    fn oklab_round_trip_and_neutral_axis() {
        for c in [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.8, 0.1, 0.3], [0.02, 0.6, 0.9]] {
            let back = oklab_to_linear(linear_to_oklab(c));
            assert!((0..3).all(|i| (back[i] - c[i]).abs() < 2e-5), "{c:?} {back:?}");
        }
        let g = linear_to_oklab([0.2, 0.2, 0.2]);
        assert!(g[1].abs() < 1e-4 && g[2].abs() < 1e-4, "gray has no chroma: {g:?}");
    }
}
