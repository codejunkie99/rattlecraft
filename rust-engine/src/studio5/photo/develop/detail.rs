//! Noise reduction and sharpening of the Camera Raw filter.

use rayon::prelude::*;

use crate::studio5::photo::fastmath::smoothstep;
use crate::studio5::photo::plane::{Plane, box_mean, convolve, extreme, gaussian, shrink};

/// The B3 spline, the usual kernel of the undecimated wavelet transform.
const SPLINE: [f32; 3] = [6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];
/// Standard deviation of white noise with the value 1 in each wavelet level.
const LEVEL_NOISE: [f32; 6] = [0.8908, 0.2007, 0.0856, 0.0413, 0.0205, 0.0103];

/// The noise reduction sliders, 0 to 100.
#[derive(Clone, Copy, Debug)]
pub struct NoiseSettings {
    pub luminance: f32,
    pub detail: f32,
    pub contrast: f32,
    pub color: f32,
    pub color_detail: f32,
}

/// The noise of a plane from its quiet parts. `fine` is the first wavelet level and `level` is
/// the brightness, which excludes clipped areas.
pub fn estimate_noise(fine: &Plane, level: &Plane) -> f32 {
    const TILE: usize = 24;
    let (nx, ny) = (fine.w.div_ceil(TILE), fine.h.div_ceil(TILE));
    let mut v: Vec<f32> = (0..nx * ny)
        .into_par_iter()
        .filter_map(|i| {
            let (x0, y0) = (i % nx * TILE, i / nx * TILE);
            let (x1, y1) = ((x0 + TILE).min(fine.w), (y0 + TILE).min(fine.h));
            let (mut s, mut m, mut n) = (0.0f64, 0.0f64, 0u32);
            for y in y0..y1 {
                for x in x0..x1 {
                    s += (fine.at(x, y) as f64).powi(2);
                    m += level.at(x, y) as f64;
                    n += 1;
                }
            }
            let (rms, mean) = ((s / n as f64).sqrt(), m / n as f64);
            // Clipped tiles have no noise. They would hide the noise of the image.
            (n as usize >= TILE * TILE / 4 && mean > 0.03 && mean < 0.97).then_some(rms as f32)
        })
        .collect();
    if v.is_empty() {
        return 0.0;
    }
    v.sort_unstable_by(f32::total_cmp);
    v[v.len() / 5] / LEVEL_NOISE[0]
}

/// Shrinks one wavelet level in place. `t2` is the squared noise limit of this level. The local
/// energy decides, so a line keeps its contrast and flat areas become smooth.
fn shrink_level(d: &mut Plane, t2: f32, strength: Option<&Plane>) {
    let mut sq = Plane::new(d.w, d.h, 0.0);
    sq.rows_mut(|y, row| {
        for (o, v) in row.iter_mut().zip(d.row(y)) {
            *o = v * v;
        }
    });
    let energy = box_mean(&sq, 2);
    let w = d.w.max(1);
    d.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let e = energy.row(y);
        match strength {
            None => {
                for (v, e) in row.iter_mut().zip(e) {
                    *v *= (e - t2).max(0.0) / (e + 1e-20);
                }
            }
            Some(s) => {
                for ((v, e), s) in row.iter_mut().zip(e).zip(s.row(y)) {
                    *v *= (e - t2 * s * s).max(0.0) / (e + 1e-20);
                }
            }
        }
    });
}

/// Limit of the noise in units of its standard deviation. At 40 the filter removes most of the
/// noise. Larger values also remove weak texture.
fn limit(slider: f32) -> f32 {
    slider / 100.0 * 2.6
}

/// Removes noise from an image in linear light. `scale` is the size of the image relative to the
/// original, for previews. `local` replaces the luminance slider with a value for each pixel.
pub fn reduce_noise(rgb: &mut [Plane; 3], s: &NoiseSettings, scale: f32, local: Option<&Plane>) {
    let (w, h) = (rgb[0].w, rgb[0].h);
    if w < 3 || h < 3 {
        return;
    }
    // The square root makes the photon noise of a sensor equal for dark and light areas.
    let [r, g, b] = rgb;
    let mut lum = Plane::new(w, h, 0.0);
    r.data.par_chunks_mut(w).zip(g.data.par_chunks_mut(w)).zip(b.data.par_chunks_mut(w)).zip(lum.data.par_chunks_mut(w)).for_each(
        |(((r, g), b), l)| {
            for (((r, g), b), l) in r.iter_mut().zip(g).zip(b).zip(l) {
                let (sr, sg, sb) = (r.max(0.0).sqrt(), g.max(0.0).sqrt(), b.max(0.0).sqrt());
                *l = (sr + 2.0 * sg + sb) * 0.25;
                // The red and blue planes now hold the color differences.
                *r = sr - sg;
                *b = sb - sg;
            }
        },
    );
    let luminance = s.luminance > 0.0 || local.is_some();
    if luminance {
        reduce_luminance(&mut lum, s, scale, local);
    }
    if s.color > 0.0 {
        rayon::join(|| reduce_color(r, &lum, s, scale), || reduce_color(b, &lum, s, scale));
    }
    r.data.par_chunks_mut(w).zip(g.data.par_chunks_mut(w)).zip(b.data.par_chunks_mut(w)).zip(lum.data.par_chunks(w)).for_each(
        |(((r, g), b), l)| {
            for (((r, g), b), l) in r.iter_mut().zip(g).zip(b).zip(l) {
                let sg = l - (*r + *b) * 0.25;
                let (sr, sb) = ((sg + *r).max(0.0), (sg + *b).max(0.0));
                let sg = sg.max(0.0);
                (*r, *g, *b) = (sr * sr, sg * sg, sb * sb);
            }
        },
    );
}

fn reduce_luminance(lum: &mut Plane, s: &NoiseSettings, scale: f32, local: Option<&Plane>) {
    // A preview has fewer pixels, so the noise has a smaller size in pixels.
    let levels = (5.0 + scale.max(0.05).log2()).round().clamp(1.0, 5.0) as usize;
    let mut cur = lum.clone();
    let mut noise = 0.0;
    let mut kept: Option<Plane> = None;
    for j in 0..levels {
        let next = convolve(&cur, &SPLINE, 1 << j);
        let mut d = cur;
        d.data.par_iter_mut().zip(&next.data).with_min_len(8192).for_each(|(a, b)| *a -= b);
        if j == 0 {
            // The lower limit makes the slider useful for images without measurable noise.
            noise = estimate_noise(&d, &next).max(0.0015);
        }
        // Detail protects the fine levels and contrast protects the coarse levels.
        let fine = if j < 2 { 1.35 - 0.7 * s.detail / 100.0 } else { 1.0 };
        let coarse = if j >= 2 { 1.0 - 0.85 * s.contrast / 100.0 } else { 1.0 };
        let t = noise * LEVEL_NOISE[j] * fine * coarse;
        match local {
            None => shrink_level(&mut d, (t * limit(s.luminance)).powi(2), None),
            Some(p) => shrink_level(&mut d, (t * limit(1.0)).powi(2), Some(p)),
        }
        match &mut kept {
            None => kept = Some(d),
            Some(k) => k.data.par_iter_mut().zip(&d.data).with_min_len(8192).for_each(|(a, b)| *a += b),
        }
        cur = next;
    }
    if let Some(k) = kept {
        cur.data.par_iter_mut().zip(&k.data).with_min_len(8192).for_each(|(a, b)| *a += b);
    }
    *lum = cur;
}

/// Removes noise from a color difference. The coarse levels use an image with half the size,
/// because color noise of a sensor has large spots.
fn reduce_color(c: &mut Plane, lum: &Plane, s: &NoiseSettings, scale: f32) {
    let half = shrink(c, 2);
    let up = half.resized(c.w, c.h);
    let mut fine = c.zip(&up, |a, b| a - b);
    let k = limit(s.color) * 1.5;
    let sigma = estimate_noise(&fine, lum).max(0.0015);
    let detail = 1.6 - s.color_detail / 100.0;
    shrink_level(&mut fine, (sigma * LEVEL_NOISE[0] * k * detail).powi(2), None);
    let levels = (4.0 + scale.max(0.05).log2()).round().clamp(1.0, 4.0) as usize;
    let mut cur = half;
    let mut kept = Plane::new(cur.w, cur.h, 0.0);
    let mut noise = 0.0;
    for (j, level) in LEVEL_NOISE.iter().enumerate().take(levels) {
        let next = convolve(&cur, &SPLINE, 1 << j);
        let mut d = cur;
        d.data.par_iter_mut().zip(&next.data).with_min_len(8192).for_each(|(a, b)| *a -= b);
        if j == 0 {
            let small = shrink(lum, 2);
            noise = estimate_noise(&d, &small).max(0.0008);
        }
        shrink_level(&mut d, (noise * level * k).powi(2), None);
        kept.data.par_iter_mut().zip(&d.data).with_min_len(8192).for_each(|(a, b)| *a += b);
        cur = next;
    }
    cur.data.par_iter_mut().zip(&kept.data).with_min_len(8192).for_each(|(a, b)| *a += b);
    let base = cur.resized(c.w, c.h);
    c.rows_mut(|y, row| {
        for ((o, b), f) in row.iter_mut().zip(base.row(y)).zip(fine.row(y)) {
            *o = b + f;
        }
    });
}

/// The sharpening sliders. `radius` is in pixels of the image that the filter gets.
#[derive(Clone, Copy, Debug)]
pub struct SharpenSettings {
    pub radius: f32,
    pub detail: f32,
    pub masking: f32,
}

/// Largest change of one sharpening step in a range of 3x3 pixels around a pixel.
struct Halo {
    low: Plane,
    high: Plane,
}

/// The sharpening signal of an encoded luminance plane. `amount` is the strength for each pixel:
/// 1 is a normal unsharp mask and negative values blur.
pub fn sharpen_signal(y: &Plane, s: &SharpenSettings, amount: impl Fn(usize, usize) -> f32 + Sync) -> Plane {
    let radius = s.radius.max(0.2);
    let blur = gaussian(y, radius);
    let first = y.zip(&blur, |a, b| a - b);
    // The second step of an iterative deconvolution. It raises fine detail more than edges.
    let second = first.zip(&gaussian(&first, radius), |a, b| a - b);
    let detail = s.detail / 100.0;
    let halo = Halo { low: extreme(y, 1, false), high: extreme(y, 1, true) };
    // Without this limit, strong edges get visible light and dark lines.
    let room = 0.02 + 0.25 * detail * detail;
    let mask = (s.masking > 0.0).then(|| edge_mask(y, s.masking / 100.0));
    let mut out = Plane::new(y.w, y.h, 0.0);
    out.rows_mut(|r, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let k = amount(x, r);
            let v = y.at(x, r);
            let d = if k > 0.0 {
                let m = mask.as_ref().map_or(1.0, |m| m.at(x, r));
                let raw = v + k * m * (first.at(x, r) + detail * second.at(x, r));
                raw.clamp(halo.low.at(x, r) - room, halo.high.at(x, r) + room) - v
            } else {
                k.max(-1.0) * first.at(x, r)
            };
            *o = d;
        }
    });
    out
}

/// 1 at edges and 0 in flat areas. A larger `masking` keeps only strong edges.
pub fn edge_mask(y: &Plane, masking: f32) -> Plane {
    let g = gradient(&gaussian(y, 1.2));
    let e = gaussian(&extreme(&g, 1, true), 1.5);
    let hi = 0.004 + 0.12 * masking * masking;
    let lo = hi * 0.3;
    e.map(|v| {
        let m = smoothstep(lo, hi, v);
        // A small masking value still sharpens the flat areas a little.
        m + (1.0 - m) * (1.0 - masking).powi(3)
    })
}

/// Length of the gradient with central differences.
pub fn gradient(p: &Plane) -> Plane {
    let mut out = Plane::new(p.w, p.h, 0.0);
    if p.data.is_empty() {
        return out;
    }
    out.rows_mut(|y, row| {
        let (up, mid, down) = (p.row(y.saturating_sub(1)), p.row(y), p.row((y + 1).min(p.h - 1)));
        for (x, o) in row.iter_mut().enumerate() {
            let dx = mid[(x + 1).min(p.w - 1)] - mid[x.saturating_sub(1)];
            let dy = down[x] - up[x];
            *o = (dx * dx + dy * dy).sqrt() * 0.5;
        }
    });
    out
}

/// Strength of the edges near each pixel, 0..1, for the defringe function.
pub fn fringe_edges(y: &Plane, scale: f32) -> Plane {
    let g = gradient(&gaussian(y, 0.8));
    let r = (4.0 * scale).round().max(1.0) as usize;
    let e = box_mean(&extreme(&g, r, true), (r / 2).max(1));
    e.map(|v| smoothstep(0.02, 0.09, v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::photo::linalg::Rng;

    /// A gradient with a strong edge and fine lines, plus Gaussian noise in the square root domain.
    fn scene(w: usize, h: usize, sigma: f32, seed: u64) -> ([Plane; 3], [Plane; 3]) {
        let base = |x: usize, y: usize| {
            let mut v = 0.35 + 0.2 * (x as f32 / w as f32);
            if y > h / 2 {
                v += 0.25;
            }
            if y > h * 3 / 4 && x % 16 < 4 {
                v -= 0.2;
            }
            v
        };
        let clean = [0.9f32, 1.0, 1.1].map(|k| Plane::from_fn(w, h, |x, y| (base(x, y) * k).powi(2)));
        let mut rng = Rng::new(seed);
        let noisy = clean.clone().map(|p| Plane { w, h, data: p.data.iter().map(|v| (v.sqrt() + rng.normal() as f32 * sigma).max(0.0).powi(2)).collect() });
        (clean, noisy)
    }

    fn rms(a: &[Plane; 3], b: &[Plane; 3], f: impl Fn(f32, f32, f32) -> f32) -> f32 {
        let n = a[0].data.len();
        let e: f64 = (0..n)
            .map(|i| {
                let v = |p: &[Plane; 3]| f(p[0].data[i].max(0.0).sqrt(), p[1].data[i].max(0.0).sqrt(), p[2].data[i].max(0.0).sqrt());
                ((v(a) - v(b)) as f64).powi(2)
            })
            .sum();
        (e / n as f64).sqrt() as f32
    }

    const ON: NoiseSettings = NoiseSettings { luminance: 50.0, detail: 50.0, contrast: 0.0, color: 50.0, color_detail: 50.0 };

    #[test]
    fn the_noise_estimate_agrees_with_the_real_noise() {
        for sigma in [0.01f32, 0.04] {
            let mut r = Rng::new(5);
            let p = Plane { w: 200, h: 160, data: (0..32000).map(|i| 0.5 + (i % 200) as f32 * 1e-3 + r.normal() as f32 * sigma).collect() };
            let next = convolve(&p, &SPLINE, 1);
            let d = p.zip(&next, |a, b| a - b);
            let s = estimate_noise(&d, &next);
            assert!((s / sigma - 1.0).abs() < 0.1, "{sigma}: {s}");
        }
        assert_eq!(estimate_noise(&Plane::new(50, 50, 0.0), &Plane::new(50, 50, 0.0)), 0.0);
    }

    #[test]
    fn noise_reduction_moves_the_image_to_the_clean_image() {
        let (clean, noisy) = scene(320, 240, 0.03, 11);
        let mut out = noisy.clone();
        reduce_noise(&mut out, &ON, 1.0, None);
        let luma = |r: f32, g: f32, b: f32| (r + 2.0 * g + b) / 4.0;
        let (before, after) = (rms(&noisy, &clean, luma), rms(&out, &clean, luma));
        assert!(after < before * 0.45, "luminance {before} -> {after}");
        let chroma = |r: f32, g: f32, _b: f32| r - g;
        let (before, after) = (rms(&noisy, &clean, chroma), rms(&out, &clean, chroma));
        assert!(after < before * 0.2, "color {before} -> {after}");
    }

    #[test]
    fn zero_sliders_keep_the_image_and_fine_lines_survive() {
        let (_, noisy) = scene(120, 90, 0.02, 3);
        let mut out = noisy.clone();
        reduce_noise(&mut out, &NoiseSettings { luminance: 0.0, color: 0.0, ..ON }, 1.0, None);
        assert!(rms(&out, &noisy, |r, _, _| r) < 1e-6);
        let (clean, _) = scene(320, 240, 0.0, 3);
        let mut out = clean.clone();
        reduce_noise(&mut out, &ON, 1.0, None);
        assert!(rms(&out, &clean, |_, g, _| g) < 2e-3, "{}", rms(&out, &clean, |_, g, _| g));
    }

    #[test]
    fn a_local_strength_changes_only_its_part() {
        let (_, noisy) = scene(200, 100, 0.03, 8);
        let mut out = noisy.clone();
        let left = Plane::from_fn(200, 100, |x, _| if x < 100 { 60.0 } else { 0.0 });
        reduce_noise(&mut out, &NoiseSettings { luminance: 0.0, color: 0.0, ..ON }, 1.0, Some(&left));
        let change = |x0: usize| -> f32 {
            (0..100).flat_map(|y| (x0..x0 + 60).map(move |x| (x, y))).map(|(x, y)| (out[1].at(x, y) - noisy[1].at(x, y)).abs()).sum()
        };
        assert!(change(10) > 50.0 * change(130).max(1e-3), "{} {}", change(10), change(130));
    }

    #[test]
    fn sharpening_raises_an_edge_without_strong_halos() {
        let y = gaussian(&Plane::from_fn(80, 40, |x, _| if x < 40 { 0.3 } else { 0.7 }), 1.2);
        let s = SharpenSettings { radius: 1.2, detail: 0.0, masking: 0.0 };
        let d = sharpen_signal(&y, &s, |_, _| 2.0);
        let out = y.zip(&d, |a, b| a + b);
        let slope = |p: &Plane| (0..79).map(|x| p.at(x + 1, 20) - p.at(x, 20)).fold(0.0, f32::max);
        assert!(slope(&out) > slope(&y) * 1.4, "{} {}", slope(&out), slope(&y));
        let hi = out.data.iter().fold(0.0f32, |m, v| m.max(*v));
        assert!(hi < 0.7 + 0.03, "{hi}");
        assert!(d.at(5, 5).abs() < 1e-6);
        // A strength of -1 gives the blurred image.
        let d = sharpen_signal(&y, &s, |_, _| -1.0);
        assert!((y.at(41, 9) + d.at(41, 9) - gaussian(&y, 1.2).at(41, 9)).abs() < 1e-6);
    }

    #[test]
    fn masking_protects_flat_areas() {
        let mut r = Rng::new(4);
        let n: Vec<f32> = (0..100 * 60).map(|_| r.normal() as f32 * 0.004).collect();
        let y = Plane::from_fn(100, 60, |x, y| if x < 50 { 0.2 } else { 0.8 } + n[y * 100 + x]);
        let on = |masking: f32| sharpen_signal(&y, &SharpenSettings { radius: 1.0, detail: 25.0, masking }, |_, _| 1.0);
        let energy = |p: &Plane, x0: usize| (0..60).flat_map(|y| (x0..x0 + 10).map(move |x| (x, y))).map(|(x, y)| p.at(x, y).abs()).sum::<f32>();
        let (off, full) = (on(0.0), on(80.0));
        assert!(energy(&full, 10) < 0.1 * energy(&off, 10));
        assert!(energy(&full, 45) > 0.8 * energy(&off, 45));
    }
}
