//! Noise reduction: estimate of the noise level, non-local means and wavelet shrinkage.
//!
//! Lightness and color work separately, because color noise needs a stronger filter and the eye
//! sees less color detail.

use rayon::prelude::*;

use super::img::{Plane, join_rgb, split_rgb};
use super::progress::Step;
use crate::rt_core::raster::Surface;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// Mean of similar patches in a window (Buades, Coll and Morel 2005).
    NonLocalMeans,
    /// Soft limit on the coefficients of an undecimated wavelet transform.
    Wavelet,
}

#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub method: Method,
    /// 1 removes the estimated noise. 0 keeps the channel.
    pub luminance: f32,
    pub color: f32,
    /// The part of the original details that returns, 0 to 1.
    pub detail: f32,
}

/// The standard deviation of the noise in lightness (Y) and color (Cb, Cr), on the 8-bit scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Noise {
    pub luminance: f32,
    pub color: f32,
}

fn to_ycc(rgb: &[Plane; 3]) -> [Plane; 3] {
    let y = rgb[0].zip(&rgb[1], |r, g| 0.299 * r + 0.587 * g).zip(&rgb[2], |a, b| a + 0.114 * b);
    let cb = rgb[2].zip(&y, |b, y| 0.564 * (b - y));
    let cr = rgb[0].zip(&y, |r, y| 0.713 * (r - y));
    [y, cb, cr]
}

fn to_rgb(ycc: &[Plane; 3]) -> [Plane; 3] {
    let r = ycc[0].zip(&ycc[2], |y, cr| y + cr / 0.713);
    let b = ycc[0].zip(&ycc[1], |y, cb| y + cb / 0.564);
    let g = ycc[0].zip(&r, |y, r| y - 0.299 * r).zip(&b, |a, b| (a - 0.114 * b) / 0.587);
    [r, g, b]
}

/// Estimates the noise of one plane. The method uses the median of the diagonal differences in
/// the calm half of the image, so that texture does not count as noise.
pub fn plane_noise(p: &Plane) -> f32 {
    let (w, h) = (p.w, p.h);
    if w < 4 || h < 4 {
        return 0.0;
    }
    // The mask [1 -2 1; -2 4 -2; 1 -2 1] removes linear ramps and edges along the axes.
    const BLOCK: usize = 16;
    let (bw, bh) = ((w - 2).div_ceil(BLOCK), (h - 2).div_ceil(BLOCK));
    let mut blocks: Vec<f32> = (0..bw * bh)
        .into_par_iter()
        .map(|b| {
            let (x0, y0) = (b % bw * BLOCK + 1, b / bw * BLOCK + 1);
            let mut v = Vec::with_capacity(BLOCK * BLOCK);
            for y in y0..(y0 + BLOCK).min(h - 1) {
                for x in x0..(x0 + BLOCK).min(w - 1) {
                    let at = |dx: usize, dy: usize| p.at(x + dx - 1, y + dy - 1);
                    v.push((at(0, 0) + at(2, 0) + at(0, 2) + at(2, 2) - 2.0 * (at(1, 0) + at(0, 1) + at(2, 1) + at(1, 2)) + 4.0 * at(1, 1)).abs());
                }
            }
            super::img::quantile(&mut v, 0.5)
        })
        .collect();
    // The median of |x| is 0.6745 sigma, and the mask has the norm 6.
    super::img::quantile(&mut blocks, 0.35) / (0.6745 * 6.0)
}

/// Estimates the noise of an image.
pub fn estimate(s: &Surface) -> Noise {
    let [y, cb, cr] = to_ycc(&split_rgb(s));
    Noise { luminance: plane_noise(&y), color: 0.5 * (plane_noise(&cb) + plane_noise(&cr)) }
}

/// Removes noise. The result has the alpha channel of the input.
pub fn denoise(s: &Surface, set: &Settings, step: &Step) -> Result<(Surface, Noise), String> {
    let ycc = to_ycc(&split_rgb(s));
    let noise = Noise { luminance: plane_noise(&ycc[0]), color: 0.5 * (plane_noise(&ycc[1]) + plane_noise(&ycc[2])) };
    // A channel without measurable noise gets a small value, so a user can still smooth it.
    let sigma = [noise.luminance.max(0.7) * set.luminance, noise.color.max(0.5) * set.color];
    let out: [Plane; 3] = match set.method {
        Method::NonLocalMeans => {
            let y = if sigma[0] > 0.0 { nlm(&[&ycc[0]], &ycc[0], sigma[0], 7, &step.part(0.0, 0.55))?.remove(0) } else { ycc[0].clone() };
            let mut c =
                if sigma[1] > 0.0 { nlm(&[&ycc[1], &ycc[2]], &y, sigma[1], 9, &step.part(0.55, 1.0))? } else { vec![ycc[1].clone(), ycc[2].clone()] };
            let cr = c.remove(1);
            [y, c.remove(0), cr]
        }
        Method::Wavelet => {
            let mut out = Vec::new();
            for (k, p) in ycc.iter().enumerate() {
                step.set(k as f32 / 3.0)?;
                out.push(wavelet(p, sigma[k.min(1)]));
            }
            let [y, cb, cr]: [Plane; 3] = out.try_into().map_err(|_| "Internal error in the wavelet filter".to_string())?;
            [y, cb, cr]
        }
    };
    let y = out[0].zip(&ycc[0], |n, o| n + (o - n) * set.detail);
    let rgb = to_rgb(&[y, out[1].clone(), out[2].clone()]);
    step.set(1.0)?;
    Ok((join_rgb(&rgb, s), noise))
}

/// Non-local means for planes that share their weights. The loop runs over the offsets, so the
/// patch distance is a box mean and its cost does not depend on the patch size. `guide` takes
/// part in the distance: color follows the edges of the filtered lightness.
fn nlm(planes: &[&Plane], guide: &Plane, sigma: f32, reach: isize, step: &Step) -> Result<Vec<Plane>, String> {
    let (w, h) = (planes[0].w, planes[0].h);
    let shared = planes.len() > 1;
    // Noise in the difference of two patches has the variance 2 sigma^2. It does not count.
    let base = 2.0 * sigma * sigma;
    let limit = 1.0 / (0.35 * base).max(1e-6);
    let offsets: Vec<(isize, isize)> =
        (0..=reach).flat_map(|dy| (-reach..=reach).map(move |dx| (dx, dy))).filter(|(dx, dy)| *dy > 0 || *dx > 0).collect();
    let mut sum: Vec<Vec<f32>> = vec![vec![0.0; w * h]; planes.len()];
    let mut weight = vec![0.0f32; w * h];
    let mut top = vec![0.0f32; w * h];
    let half = if shared { 2 } else { 3 };
    for (n, (dx, dy)) in offsets.iter().enumerate() {
        if n % 8 == 0 {
            step.set(n as f32 / offsets.len() as f32)?;
        }
        let d = Plane::from_fn(w, h, |x, y| {
            let (qx, qy) = (x as isize + dx, y as isize + dy);
            let mut e = 0.0;
            for p in planes {
                e += (p.at(x, y) - p.clamped(qx, qy)).powi(2);
            }
            e /= planes.len() as f32;
            if shared {
                e += 0.15 * (guide.at(x, y) - guide.clamped(qx, qy)).powi(2);
            }
            e
        })
        .box_mean(half);
        let k = d.map(|d| (-(d - base).max(0.0) * limit).exp());
        // Each pair of pixels helps both pixels.
        let shift = |x: usize, y: usize, s: isize| {
            let (qx, qy) = (x as isize + dx * s, y as isize + dy * s);
            (qx >= 0 && qy >= 0 && qx < w as isize && qy < h as isize).then(|| qy as usize * w + qx as usize)
        };
        weight.par_chunks_mut(w).zip(top.par_chunks_mut(w)).enumerate().for_each(|(y, (row, top))| {
            for x in 0..w {
                let a = if shift(x, y, 1).is_some() { k.at(x, y) } else { 0.0 };
                let b = shift(x, y, -1).map_or(0.0, |j| k.data[j]);
                row[x] += a + b;
                top[x] = top[x].max(a).max(b);
            }
        });
        for (sum, p) in sum.iter_mut().zip(planes) {
            sum.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, o) in row.iter_mut().enumerate() {
                    if let Some(j) = shift(x, y, 1) {
                        *o += k.at(x, y) * p.data[j];
                    }
                    if let Some(j) = shift(x, y, -1) {
                        *o += k.data[j] * p.data[j];
                    }
                }
            });
        }
    }
    Ok(sum
        .into_iter()
        .zip(planes)
        .map(|(s, p)| {
            // The pixel itself gets the weight of its best match.
            let data = (0..w * h)
                .into_par_iter()
                .with_min_len(4096)
                .map(|i| (s[i] + top[i].max(1e-3) * p.data[i]) / (weight[i] + top[i].max(1e-3)))
                .collect();
            Plane { w, h, data }
        })
        .collect())
}

/// Undecimated wavelet shrinkage: differences between B-spline blurs with growing distance. The
/// limit of each coefficient follows the local signal variance (BayesShrink).
fn wavelet(p: &Plane, sigma: f32) -> Plane {
    if sigma <= 0.0 {
        return p.clone();
    }
    // The standard deviation of white noise in the first detail layers of this transform.
    const GAIN: [f32; 5] = [0.8908, 0.2007, 0.0856, 0.0413, 0.0205];
    let (w, h) = (p.w, p.h);
    let mut low = p.clone();
    let mut out = Plane::new(w, h, 0.0);
    for (level, gain) in GAIN.iter().enumerate() {
        let s = 1isize << level;
        if s as usize * 2 >= w.min(h) {
            break;
        }
        const K: [f32; 5] = [0.0625, 0.25, 0.375, 0.25, 0.0625];
        let rows =
            Plane::from_fn(w, h, |x, y| K.iter().enumerate().map(|(i, k)| k * low.clamped(x as isize + (i as isize - 2) * s, y as isize)).sum());
        let next =
            Plane::from_fn(w, h, |x, y| K.iter().enumerate().map(|(i, k)| k * rows.clamped(x as isize, y as isize + (i as isize - 2) * s)).sum());
        let detail = low.zip(&next, |a, b| a - b);
        let noise = (sigma * gain).powi(2);
        let energy = detail.map(|d| d * d).box_mean(2 + s as usize);
        let kept = detail.zip(&energy, |d, e| {
            let signal = (e - noise).max(0.0).sqrt();
            let t = if signal > 0.0 { (noise / signal).min(3.5 * noise.sqrt()) } else { f32::INFINITY };
            d.signum() * (d.abs() - t).max(0.0)
        });
        out = out.zip(&kept, |a, b| a + b);
        low = next;
    }
    out.zip(&low, |a, b| a + b)
}

#[cfg(test)]
mod tests {
    use super::super::progress::Progress;
    use super::super::testimg::{clouds, compose, coverage, psnr};
    use super::*;

    fn scene(noise: f32) -> Surface {
        let (w, h) = (200, 150);
        let disc = coverage(w, h, |x, y| 40.0 - (x - 90.0).hypot(y - 70.0));
        compose(
            w,
            h,
            |x, y| [90.0 + 80.0 * clouds(x, y, 60.0, 2), 120.0, 70.0 + y * 0.6],
            |x, _| if (x as i32 / 8) % 2 == 0 { [210.0, 80.0, 60.0] } else { [230.0, 200.0, 90.0] },
            &disc,
            noise,
            11,
        )
    }

    #[test]
    fn the_noise_level_is_estimated() {
        for sigma in [0.0f32, 5.0, 12.0, 25.0] {
            let n = estimate(&scene(sigma));
            // Equal noise in R, G and B gives 0.669 sigma in Y.
            assert!((n.luminance - 0.669 * sigma).abs() < 0.12 * sigma + 0.4, "sigma {sigma}: {n:?}");
        }
    }

    #[test]
    fn both_methods_are_better_than_a_blur() {
        let clean = scene(0.0);
        let noisy = scene(15.0);
        let blur = {
            let v = [0.6f32, 0.9, 1.2, 1.6].map(|s| psnr(&join_rgb(&split_rgb(&noisy).map(|p| p.gauss(s)), &noisy), &clean));
            v.into_iter().fold(0.0, f32::max)
        };
        for (method, gain) in [(Method::NonLocalMeans, 2.0), (Method::Wavelet, 0.5)] {
            let set = Settings { method, luminance: 1.0, color: 1.0, detail: 0.0 };
            let (out, _) = denoise(&noisy, &set, &Progress::default().whole()).unwrap();
            let v = psnr(&out, &clean);
            assert!(v > blur + gain, "{method:?}: {v} dB, best blur {blur} dB, input {} dB", psnr(&noisy, &clean));
        }
    }

    #[test]
    fn zero_strength_and_small_images_work() {
        let s = scene(10.0);
        let set = Settings { method: Method::NonLocalMeans, luminance: 0.0, color: 0.0, detail: 0.0 };
        let (out, _) = denoise(&s, &set, &Progress::default().whole()).unwrap();
        assert!(out.data.iter().zip(&s.data).all(|(a, b)| a.abs_diff(*b) <= 1));
        for method in [Method::NonLocalMeans, Method::Wavelet] {
            for (w, h) in [(1, 1), (3, 1), (5, 40)] {
                let set = Settings { method, luminance: 1.0, color: 1.0, detail: 0.2 };
                let (out, _) = denoise(&Surface::blank(w, h), &set, &Progress::default().whole()).unwrap();
                assert_eq!((out.w, out.h), (w, h));
            }
        }
    }
}
