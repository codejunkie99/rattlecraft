//! Synthetic images with a known truth for the tests.

use super::img::{Plane, Rng, round_u8};
use crate::rt_core::raster::{Mask8, Surface};

/// Smooth random values from 0 to 1 with details of about `cell` pixels.
pub fn value_noise(x: f32, y: f32, cell: f32, seed: u64) -> f32 {
    let (x, y) = (x / cell, y / cell);
    let (x0, y0) = (x.floor(), y.floor());
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (ease(x - x0), ease(y - y0));
    let at = |i: f32, j: f32| Rng(seed ^ ((i as i64 as u64).wrapping_mul(0x9e37_79b1) ^ (j as i64 as u64).wrapping_mul(0x85eb_ca77_c2b2))).unit();
    let top = at(x0, y0) * (1.0 - fx) + at(x0 + 1.0, y0) * fx;
    let bottom = at(x0, y0 + 1.0) * (1.0 - fx) + at(x0 + 1.0, y0 + 1.0) * fx;
    top * (1.0 - fy) + bottom * fy
}

/// Several octaves of [`value_noise`].
pub fn clouds(x: f32, y: f32, cell: f32, seed: u64) -> f32 {
    (0..5).map(|i| value_noise(x, y, cell / (1 << i) as f32, seed + i) / (2 << i) as f32).sum::<f32>() / 0.97
}

/// Mixes a background and an object with the opacity `alpha`, and adds noise.
pub fn compose(
    w: usize,
    h: usize,
    bg: impl Fn(f32, f32) -> [f32; 3] + Sync,
    fg: impl Fn(f32, f32) -> [f32; 3] + Sync,
    alpha: &Plane,
    noise: f32,
    seed: u64,
) -> Surface {
    let mut s = Surface::blank(w as u32, h as u32);
    for y in 0..h {
        let mut rng = Rng(seed.wrapping_mul(0x5851_f42d) ^ (y as u64) << 32);
        for x in 0..w {
            let (b, f, a) = (bg(x as f32, y as f32), fg(x as f32, y as f32), alpha.at(x, y));
            let i = (y * w + x) * 4;
            for c in 0..3 {
                s.data[i + c] = round_u8(b[c] * (1.0 - a) + f[c] * a + noise * rng.normal());
            }
            s.data[i + 3] = 255;
        }
    }
    s
}

/// The coverage of a shape from its signed distance function (positive inside).
pub fn coverage(w: usize, h: usize, distance: impl Fn(f32, f32) -> f32 + Sync) -> Plane {
    Plane::from_fn(w, h, |x, y| (distance(x as f32 + 0.5, y as f32 + 0.5) + 0.5).clamp(0.0, 1.0))
}

/// A round shape with a wavy border: center, mean radius, wave height and number of waves.
pub fn blob(x: f32, y: f32, cx: f32, cy: f32, r: f32, wave: f32, n: f32) -> f32 {
    let (dx, dy) = (x - cx, y - cy);
    let a = dy.atan2(dx);
    let edge = r + wave * (n * a).sin();
    let slope = wave * n * (n * a).cos() / r;
    (edge - dx.hypot(dy)) / (1.0 + slope * slope).sqrt()
}

/// Intersection over union of a mask, at the limit 50 %, with the true opacity.
pub fn iou(mask: &Mask8, truth: &Plane) -> f32 {
    let (mut both, mut any) = (0u32, 0u32);
    for (m, t) in mask.data.iter().zip(&truth.data) {
        let (a, b) = (*m >= 128, *t >= 0.5);
        both += (a && b) as u32;
        any += (a || b) as u32;
    }
    both as f32 / any.max(1) as f32
}

/// The peak signal-to-noise ratio in dB of the color channels, for the pixels where `f` is true.
pub fn psnr_where(a: &Surface, b: &Surface, f: impl Fn(usize) -> bool) -> f32 {
    let (mut sum, mut n) = (0.0f64, 0u32);
    for i in (0..a.data.len() / 4).filter(|i| f(*i)) {
        for c in 0..3 {
            sum += (a.data[i * 4 + c] as f64 - b.data[i * 4 + c] as f64).powi(2);
            n += 1;
        }
    }
    (10.0 * (255.0 * 255.0 / (sum / n.max(1) as f64).max(1e-9)).log10()) as f32
}

pub fn psnr(a: &Surface, b: &Surface) -> f32 {
    psnr_where(a, b, |_| true)
}

/// The scene for the selection tests: a two-color object with a wavy border in front of a soft
/// background with details, and noise.
pub fn object_scene(w: usize, h: usize, noise: f32) -> (Surface, Plane) {
    let (cx, cy, r) = (w as f32 * 0.47, h as f32 * 0.52, w.min(h) as f32 * 0.26);
    let alpha = coverage(w, h, |x, y| blob(x, y, cx, cy, r, r * 0.14, 5.0));
    let k = w as f32 / 640.0;
    let bg = move |x: f32, y: f32| {
        let c = clouds(x, y, 90.0 * k, 5) * 60.0;
        let t = y / h as f32;
        [60.0 + c * 0.6 + 30.0 * t, 95.0 + c + 20.0 * t, 130.0 + c * 0.7 - 50.0 * t]
    };
    let fg = move |x: f32, y: f32| {
        let c = clouds(x, y, 30.0 * k, 9) * 30.0;
        if y < cy + 0.2 * r * (x / (20.0 * k)).sin() { [190.0 + c, 70.0 + c, 50.0] } else { [225.0, 180.0 + c, 90.0 + c] }
    };
    (compose(w, h, bg, fg, &alpha, noise, 17), alpha)
}
