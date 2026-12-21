//! Makes the damaged input images: smaller, with noise, or soft.

use rayon::prelude::*;

use crate::rng::Rng;
use crate::scene::{Color, Image};

#[derive(Clone, Copy, Debug)]
pub enum Filter {
    /// Bicubic with a = -0.5, made two times wider. This is the usual test of super-resolution.
    Cubic,
    /// The mean of 2x2 pixels.
    Box,
    Lanczos,
}

impl Filter {
    /// The weights for a reduction by two. The first weight is for the pixel `2 * i - half + 1`.
    fn weights(self) -> Vec<f32> {
        let half = match self {
            Filter::Cubic => 4,
            Filter::Box => 1,
            Filter::Lanczos => 6,
        };
        let raw: Vec<f32> = (0..2 * half).map(|k| self.at((k as f32 - half as f32 + 0.5) / 2.0)).collect();
        let sum: f32 = raw.iter().sum();
        raw.iter().map(|v| v / sum).collect()
    }

    pub fn at(self, x: f32) -> f32 {
        let x = x.abs();
        match self {
            Filter::Cubic if x < 1.0 => (1.5 * x - 2.5) * x * x + 1.0,
            Filter::Cubic if x < 2.0 => ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0,
            Filter::Box if x < 0.5 => 1.0,
            Filter::Lanczos if x < 1e-6 => 1.0,
            Filter::Lanczos if x < 3.0 => {
                let p = std::f32::consts::PI * x;
                3.0 * p.sin() * (p / 3.0).sin() / (p * p)
            }
            _ => 0.0,
        }
    }
}

/// Applies weights along the rows, and makes the columns the rows of the result.
fn pass(img: &Image, out_w: usize, taps: impl Fn(usize) -> (i64, Vec<f32>)) -> Image {
    let mut out = Image::new(img.h, out_w, [0.0; 3]);
    for x in 0..out_w {
        let (first, weights) = taps(x);
        for y in 0..img.h {
            let row = &img.px[y * img.w..][..img.w];
            let mut sum = [0.0; 3];
            for (k, w) in weights.iter().enumerate() {
                let p = row[(first + k as i64).clamp(0, img.w as i64 - 1) as usize];
                (0..3).for_each(|c| sum[c] += p[c] * w);
            }
            out.px[x * img.h + y] = sum;
        }
    }
    out
}

pub fn halve(img: &Image, filter: Filter) -> Image {
    let w = filter.weights();
    let taps = |x: usize| (2 * x as i64 + 1 - w.len() as i64 / 2, w.clone());
    pass(&pass(img, img.w / 2, taps), img.h / 2, taps)
}

/// The classical enlargement by two with this filter.
pub fn double(img: &Image, filter: Filter) -> Image {
    let taps = |x: usize| {
        let center = (x as f32 + 0.5) / 2.0 - 0.5;
        let first = center.floor() as i64 - 2;
        let raw: Vec<f32> = (0..6).map(|k| filter.at(center - (first + k) as f32)).collect();
        let sum: f32 = raw.iter().sum();
        (first, raw.iter().map(|v| v / sum).collect())
    };
    pass(&pass(img, img.w * 2, taps), img.h * 2, taps)
}

pub fn blur(img: &Image, sigma: f32) -> Image {
    let raw: Vec<f32> = (-3..=3).map(|k| (-(k as f32 / sigma).powi(2) / 2.0).exp()).collect();
    let sum: f32 = raw.iter().sum();
    let taps = |x: usize| (x as i64 - 3, raw.iter().map(|v| v / sum).collect());
    pass(&pass(img, img.w, taps), img.h, taps)
}

/// Adds normal noise. `sigma` is in steps of an 8-bit image.
pub fn add_noise(img: &Image, sigma: f32, r: &mut Rng) -> Image {
    let mut out = img.clone();
    for v in out.px.iter_mut().flatten() {
        *v += r.normal() * sigma / 255.0;
    }
    out.quantize()
}

/// The non-local means method: each pixel becomes the mean of pixels with a similar 5x5 area.
/// `h` is the strength in steps of an 8-bit image.
pub fn non_local_means(img: &Image, sigma: f32, h: f32) -> Image {
    const SEARCH: i64 = 7;
    const PATCH: i64 = 2;
    let (w, hh) = (img.w as i64, img.h as i64);
    let at = |x: i64, y: i64| img.px[(y.clamp(0, hh - 1) * w + x.clamp(0, w - 1)) as usize];
    let (noise, scale) = (2.0 * (sigma / 255.0).powi(2), 1.0 / (h / 255.0).powi(2).max(1e-9));
    let mut out = Image::new(img.w, img.h, [0.0; 3]);
    out.px.par_chunks_mut(img.w).enumerate().for_each(|(y, row)| {
        for (x, p) in row.iter_mut().enumerate() {
            let (x, y) = (x as i64, y as i64);
            let (mut sum, mut total): (Color, f32) = ([0.0; 3], 0.0);
            for sy in -SEARCH..=SEARCH {
                for sx in -SEARCH..=SEARCH {
                    let mut d = 0.0;
                    for py in -PATCH..=PATCH {
                        for px in -PATCH..=PATCH {
                            let (a, b) = (at(x + px, y + py), at(x + sx + px, y + sy + py));
                            d += (0..3).map(|c| (a[c] - b[c]).powi(2)).sum::<f32>();
                        }
                    }
                    let weight = (-(d / 75.0 - noise).max(0.0) * scale).exp();
                    let q = at(x + sx, y + sy);
                    (0..3).for_each(|c| sum[c] += q[c] * weight);
                    total += weight;
                }
            }
            *p = sum.map(|v| v / total);
        }
    });
    out
}

/// The peak signal-to-noise ratio in dB, without `border` pixels at each side.
pub fn psnr(a: &Image, b: &Image, border: usize) -> f64 {
    let mut sum = 0.0;
    let mut n = 0;
    for y in border..a.h - border {
        for x in border..a.w - border {
            let (p, q) = (a.px[y * a.w + x], b.px[y * b.w + x]);
            sum += (0..3).map(|c| ((p[c] - q[c]) as f64 * 255.0).powi(2)).sum::<f64>();
            n += 3;
        }
    }
    20.0 * 255f64.log10() - 10.0 * (sum / n as f64).max(1e-10).log10()
}

/// The structural similarity of the luma values (11x11 Gaussian window, sigma 1.5).
pub fn ssim(a: &Image, b: &Image, border: usize) -> f64 {
    let luma = |i: &Image| -> Vec<f64> {
        i.px.iter().map(|p| 255.0 * (0.299 * p[0] as f64 + 0.587 * p[1] as f64 + 0.114 * p[2] as f64)).collect()
    };
    let (x, y) = (luma(a), luma(b));
    let raw: Vec<f64> = (-5..=5).map(|k| (-(k as f64).powi(2) / 4.5).exp()).collect();
    let total: f64 = raw.iter().sum();
    let smooth = |v: Vec<f64>| -> Vec<f64> {
        let (w, h) = (a.w, a.h);
        let mut t = vec![0.0; w * h];
        for r in 0..h {
            for c in 5..w - 5 {
                t[r * w + c] = (0..11).map(|k| raw[k] * v[r * w + c + k - 5]).sum::<f64>() / total;
            }
        }
        let mut o = vec![0.0; w * h];
        for r in 5..h - 5 {
            for c in 5..w - 5 {
                o[r * w + c] = (0..11).map(|k| raw[k] * t[(r + k - 5) * w + c]).sum::<f64>() / total;
            }
        }
        o
    };
    let product = |p: &[f64], q: &[f64]| p.iter().zip(q).map(|(a, b)| a * b).collect::<Vec<_>>();
    let (xx, yy, xy) = (smooth(product(&x, &x)), smooth(product(&y, &y)), smooth(product(&x, &y)));
    let (mx, my) = (smooth(x), smooth(y));
    let (c1, c2) = ((0.01f64 * 255.0).powi(2), (0.03f64 * 255.0).powi(2));
    let edge = border.max(5);
    let (mut sum, mut n) = (0.0, 0);
    for r in edge..a.h - edge {
        for c in edge..a.w - edge {
            let i = r * a.w + c;
            let (vx, vy, cov) = (xx[i] - mx[i] * mx[i], yy[i] - my[i] * my[i], xy[i] - mx[i] * my[i]);
            sum += (2.0 * mx[i] * my[i] + c1) * (2.0 * cov + c2) / ((mx[i].powi(2) + my[i].powi(2) + c1) * (vx + vy + c2));
            n += 1;
        }
    }
    sum / n as f64
}
