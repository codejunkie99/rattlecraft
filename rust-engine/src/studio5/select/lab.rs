//! sRGB pixels in CIE L*a*b* (D65) as `f32`, where the distance follows the visible difference.

use std::sync::LazyLock;

use rayon::prelude::*;

use crate::rt_core::raster::Surface;

const STEPS: usize = 4096;
const MAX: f32 = 1.1;

struct Tables {
    linear: [f32; 256],
    /// The function of the L*a*b* definition, from 0 to [`MAX`].
    f: Vec<f32>,
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| Tables {
    linear: std::array::from_fn(|i| {
        let c = i as f64 / 255.0;
        (if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }) as f32
    }),
    f: (0..=STEPS + 1)
        .map(|i| {
            let t = i as f64 * MAX as f64 / STEPS as f64;
            (if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 }) as f32
        })
        .collect(),
});

/// Converts one color. L* is 0 to 100. a* and b* are about -128 to 127.
#[inline]
pub fn lab(r: u8, g: u8, b: u8) -> [f32; 3] {
    lab_with(&TABLES, r, g, b)
}

#[inline(always)]
fn lab_with(t: &Tables, r: u8, g: u8, b: u8) -> [f32; 3] {
    let (r, g, b) = (t.linear[r as usize], t.linear[g as usize], t.linear[b as usize]);
    let f = |v: f32| {
        let p = v.clamp(0.0, MAX) * (STEPS as f32 / MAX);
        let i = p as usize;
        t.f[i] + (t.f[i + 1] - t.f[i]) * (p - i as f32)
    };
    let x = f((0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / 0.950_47);
    let y = f(0.212_672_9 * r + 0.715_152_2 * g + 0.072_175 * b);
    let z = f((0.019_333_9 * r + 0.119_192 * g + 0.950_304_1 * b) / 1.088_83);
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

/// Converts all pixels. The alpha has no effect.
pub fn lab_image(s: &Surface) -> Vec<[f32; 3]> {
    let t = &*TABLES;
    s.data.par_chunks_exact(4).with_min_len(4096).map(|p| lab_with(t, p[0], p[1], p[2])).collect()
}

/// The square of the distance between two colors.
#[inline(always)]
pub fn distance2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_colors_have_the_published_values() {
        for (rgb, want) in [
            ([255, 255, 255], [100.0, 0.0, 0.0]),
            ([0, 0, 0], [0.0, 0.0, 0.0]),
            ([255, 0, 0], [53.24, 80.09, 67.20]),
            ([0, 255, 0], [87.73, -86.18, 83.18]),
            ([0, 0, 255], [32.30, 79.19, -107.86]),
            ([119, 119, 119], [50.03, 0.0, 0.0]),
        ] {
            let got = lab(rgb[0], rgb[1], rgb[2]);
            assert!(distance2(got, want).sqrt() < 0.05, "{rgb:?}: {got:?}");
        }
    }
}
