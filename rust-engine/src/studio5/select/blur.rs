//! Gaussian blur of one-channel images.
//!
//! A small radius uses the kernel directly. A large radius uses the recursive filter of
//! Deriche, "Recursively implementing the Gaussian and its derivatives" (1993), so the time
//! does not depend on the radius.

use rayon::prelude::*;

use crate::rt_core::raster::Mask8;

/// The value of the pixels outside of the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Border {
    /// The nearest edge pixel.
    Repeat,
    Zero,
}

/// The largest standard deviation that uses the direct kernel.
const DIRECT: f32 = 6.0;

/// Blurs a selection. `sigma` is the standard deviation in pixels.
pub fn gaussian_mask(m: &Mask8, sigma: f32, border: Border) -> Mask8 {
    if sigma < 0.05 {
        return m.clone_mask();
    }
    let src: Vec<f32> = m.data.par_iter().with_min_len(4096).map(|&v| v as f32).collect();
    let out = gaussian(&src, m.w as usize, m.h as usize, sigma, border);
    Mask8 { w: m.w, h: m.h, data: out.par_iter().with_min_len(4096).map(|&v| (v + 0.5).clamp(0.0, 255.0) as u8).collect() }
}

/// Blurs an image with `w` x `h` values. `sigma` is the standard deviation in pixels.
pub fn gaussian(src: &[f32], w: usize, h: usize, sigma: f32, border: Border) -> Vec<f32> {
    if w == 0 || h == 0 || !(sigma >= 0.05) {
        return src.to_vec();
    }
    let rows = |data: &[f32], n: usize| if sigma <= DIRECT { direct(data, n, sigma, border) } else { recursive(data, n, sigma, border) };
    let once = transpose(&rows(src, w), w, h);
    transpose(&rows(&once, h), h, w)
}

/// Exchanges rows and columns of an image with `w` x `h` values.
pub fn transpose<T: Copy + Send + Sync + Default>(src: &[T], w: usize, h: usize) -> Vec<T> {
    let mut out = vec![T::default(); w * h];
    const B: usize = 32;
    out.par_chunks_mut(h * B).enumerate().for_each(|(band, chunk)| {
        let x0 = band * B;
        let n = chunk.len() / h;
        for y0 in (0..h).step_by(B) {
            for x in 0..n {
                for y in y0..(y0 + B).min(h) {
                    chunk[x * h + y] = src[y * w + x0 + x];
                }
            }
        }
    });
    out
}

fn direct(src: &[f32], n: usize, sigma: f32, border: Border) -> Vec<f32> {
    let r = (sigma as f64 * 4.0).ceil().max(1.0) as usize;
    let mut kernel: Vec<f32> = (0..=2 * r)
        .map(|i| (-((i as f64 - r as f64).powi(2)) / (2.0 * (sigma as f64).powi(2))).exp() as f32)
        .collect();
    let sum: f32 = kernel.iter().sum();
    kernel.iter_mut().for_each(|k| *k /= sum);
    let mut out = vec![0.0f32; src.len()];
    out.par_chunks_mut(n).zip(src.par_chunks(n)).for_each_init(
        || vec![0.0f32; n + 2 * r],
        |wide, (dst, row)| {
            let (first, last) = if border == Border::Repeat { (row[0], row[n - 1]) } else { (0.0, 0.0) };
            wide[..r].fill(first);
            wide[r..r + n].copy_from_slice(row);
            wide[r + n..].fill(last);
            dst.fill(0.0);
            // One pass for each kernel value lets the compiler use vector instructions.
            for (i, &k) in kernel.iter().enumerate() {
                for (d, &s) in dst.iter_mut().zip(&wide[i..i + n]) {
                    *d += k * s;
                }
            }
        },
    );
    out
}

/// Coefficients of the fourth-order filter: causal and anticausal numerators, denominator.
struct Deriche {
    n: [f64; 4],
    m: [f64; 4],
    d: [f64; 4],
}

impl Deriche {
    fn new(sigma: f64) -> Self {
        // The Gaussian for x >= 0 is the sum of two damped oscillations
        // (a cos(w x / sigma) + b sin(w x / sigma)) exp(-c x / sigma).
        let pair = |a: f64, b: f64, c: f64, w: f64| {
            let (e, w) = ((-c / sigma).exp(), w / sigma);
            ([a, (b * w.sin() - a * w.cos()) * e], [-2.0 * w.cos() * e, e * e])
        };
        let (p, q) = pair(1.680, 3.735, 1.783, 0.6318);
        let (r, s) = pair(-0.6803, -0.2598, 1.723, 1.997);
        let mut n = [
            p[0] + r[0],
            p[1] + p[0] * s[0] + r[1] + r[0] * q[0],
            p[1] * s[0] + p[0] * s[1] + r[1] * q[0] + r[0] * q[1],
            p[1] * s[1] + r[1] * q[1],
        ];
        let d = [q[0] + s[0], q[1] + s[1] + q[0] * s[0], q[0] * s[1] + q[1] * s[0], q[1] * s[1]];
        // The anticausal part has the same response without the value at 0.
        let mut m = [n[1] - d[0] * n[0], n[2] - d[1] * n[0], n[3] - d[2] * n[0], -d[3] * n[0]];
        let den = 1.0 + d.iter().sum::<f64>();
        let gain = (n.iter().sum::<f64>() + m.iter().sum::<f64>()) / den;
        n.iter_mut().chain(&mut m).for_each(|v| *v /= gain);
        Self { n, m, d }
    }
}

fn recursive(src: &[f32], n: usize, sigma: f32, border: Border) -> Vec<f32> {
    let k = Deriche::new(sigma as f64);
    let den = 1.0 + k.d.iter().sum::<f64>();
    // The output for a constant input of 1.
    let (steady_n, steady_m) = (k.n.iter().sum::<f64>() / den, k.m.iter().sum::<f64>() / den);
    let mut out = vec![0.0f32; src.len()];
    out.par_chunks_mut(n).zip(src.par_chunks(n)).for_each_init(
        || vec![0.0f64; n],
        |sum, (dst, row)| {
            let edge = |v: f32| if border == Border::Repeat { v as f64 } else { 0.0 };
            let first = edge(row[0]);
            let (mut x1, mut x2, mut x3) = (first, first, first);
            let y = first * steady_n;
            let (mut y1, mut y2, mut y3, mut y4) = (y, y, y, y);
            for (o, &v) in sum.iter_mut().zip(row) {
                let x0 = v as f64;
                let y0 = k.n[0] * x0 + k.n[1] * x1 + k.n[2] * x2 + k.n[3] * x3
                    - (k.d[0] * y1 + k.d[1] * y2 + k.d[2] * y3 + k.d[3] * y4);
                *o = y0;
                (x3, x2, x1) = (x2, x1, x0);
                (y4, y3, y2, y1) = (y3, y2, y1, y0);
            }
            let last = edge(row[n - 1]);
            let (mut x1, mut x2, mut x3, mut x4) = (last, last, last, last);
            let y = last * steady_m;
            let (mut y1, mut y2, mut y3, mut y4) = (y, y, y, y);
            for ((o, &v), &s) in dst.iter_mut().zip(row).zip(sum.iter()).rev() {
                let y0 = k.m[0] * x1 + k.m[1] * x2 + k.m[2] * x3 + k.m[3] * x4
                    - (k.d[0] * y1 + k.d[1] * y2 + k.d[2] * y3 + k.d[3] * y4);
                *o = (s + y0) as f32;
                (x4, x3, x2, x1) = (x3, x2, x1, v as f64);
                (y4, y3, y2, y1) = (y3, y2, y1, y0);
            }
        },
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The definition: a sum with a normalized kernel, with a repeated edge or zeros outside.
    fn reference(src: &[f32], sigma: f64, border: Border) -> Vec<f64> {
        let n = src.len() as i64;
        let r = (sigma * 6.0).ceil() as i64;
        let k: Vec<f64> = (-r..=r).map(|i| (-(i * i) as f64 / (2.0 * sigma * sigma)).exp()).collect();
        let sum: f64 = k.iter().sum();
        (0..n)
            .map(|x| {
                (-r..=r)
                    .map(|i| {
                        let p = x + i;
                        let v = match border {
                            Border::Zero if p < 0 || p >= n => 0.0,
                            _ => src[p.clamp(0, n - 1) as usize] as f64,
                        };
                        v * k[(i + r) as usize]
                    })
                    .sum::<f64>()
                    / sum
            })
            .collect()
    }

    #[test]
    fn both_filters_match_the_definition() {
        let mut row = vec![0.0f32; 400];
        row[90..200].fill(255.0);
        row[350..].fill(255.0);
        row[20] = 255.0;
        for border in [Border::Repeat, Border::Zero] {
            for sigma in [0.6f32, 2.0, 5.9, 6.1, 12.0, 35.0, 120.0] {
                let got = if sigma <= DIRECT { direct(&row, 400, sigma, border) } else { recursive(&row, 400, sigma, border) };
                let want = reference(&row, sigma as f64, border);
                let worst = got.iter().zip(&want).map(|(&a, &b)| (a as f64 - b).abs()).fold(0.0, f64::max);
                assert!(worst < 0.4, "sigma {sigma} {border:?}: largest error {worst} of 255");
            }
        }
    }

    #[test]
    fn a_blur_keeps_constant_values_and_the_sum() {
        let (w, h) = (90, 70);
        for sigma in [1.5f32, 9.0, 60.0] {
            let flat = gaussian(&vec![200.0; w * h], w, h, sigma, Border::Repeat);
            assert!(flat.iter().all(|v| (v - 200.0).abs() < 0.02), "sigma {sigma}");
        }
        let mut dot = vec![0.0f32; w * h];
        dot[35 * w + 45] = 1000.0;
        for sigma in [2.0f32, 7.0] {
            let out = gaussian(&dot, w, h, sigma, Border::Zero);
            let sum: f32 = out.iter().sum();
            assert!((sum - 1000.0).abs() < 3.0, "sigma {sigma}: {sum}");
            assert!((out[35 * w + 50] - out[40 * w + 45]).abs() < 1e-3, "the result is symmetric");
        }
    }

    #[test]
    fn transpose_exchanges_rows_and_columns() {
        let (w, h) = (70, 41);
        let src: Vec<u32> = (0..(w * h) as u32).collect();
        let t = transpose(&src, w, h);
        for y in 0..h {
            for x in 0..w {
                assert_eq!(t[x * h + y], src[y * w + x]);
            }
        }
        assert_eq!(transpose(&t, h, w), src);
    }
}
