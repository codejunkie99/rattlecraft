//! Image matting: the exact opacity of the pixels in a band along the edge of a selection.
//!
//! Three steps give the result:
//! 1. For each pixel of the band, rays in all directions find colors of the foreground and
//!    the background. The best pair of colors gives a first opacity and a confidence
//!    (Gastal and Oliveira, "Shared sampling for real-time alpha matting", 2010).
//! 2. The closed-form matting equation of Levin, Lischinski and Weiss (2008) finds the
//!    opacity that agrees with the colors in each window of 3 x 3 pixels and with step 1. The
//!    function solves it with conjugate gradients, only for the pixels of the band.
//! 3. [`foreground`] finds the color of the foreground without the background (Germer and
//!    others, "Fast multi-level foreground estimation", 2020).

use rayon::prelude::*;

use crate::rt_core::raster::Surface;

/// Values of the map that tells which pixels are known.
pub const BACKGROUND: u8 = 0;
pub const UNKNOWN: u8 = 128;
pub const FOREGROUND: u8 = 255;

type Rgb = [f32; 3];

/// Regularization of the window colors. Smaller values follow finer structures.
const EPSILON: f32 = 1e-5;
const MAX_STEPS: usize = 160;
/// Number of values in one part of a sum. The parts have a fixed size, so the sum does not
/// change with the number of threads.
const PART: usize = 4096;

fn dot(a: &Rgb, b: &Rgb) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: &Rgb, b: &Rgb) -> Rgb {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// The statistics of a window of 3 x 3 pixels.
#[derive(Clone, Copy)]
struct Window {
    /// Index of the center.
    at: u32,
    mean: Rgb,
    /// The inverse of the covariance: xx, xy, xz, yy, yz, zz.
    inverse: [f32; 6],
}

impl Window {
    fn times(&self, v: &Rgb) -> Rgb {
        let m = &self.inverse;
        [m[0] * v[0] + m[1] * v[1] + m[2] * v[2], m[1] * v[0] + m[3] * v[1] + m[4] * v[2], m[2] * v[0] + m[4] * v[1] + m[5] * v[2]]
    }
}

/// Calculates the opacity of all unknown pixels. `map` has one of the three constants for
/// each pixel. The result has values from 0 to 1.
pub fn solve(img: &Surface, map: &[u8]) -> Vec<f32> {
    let (w, h) = (img.w as usize, img.h as usize);
    let mut alpha: Vec<f32> = map.iter().map(|&m| m as f32 / 255.0).collect();
    let band: Vec<u32> = (0..map.len() as u32).filter(|&i| map[i as usize] != FOREGROUND && map[i as usize] != BACKGROUND).collect();
    if band.is_empty() {
        return alpha;
    }
    let color: Vec<Rgb> =
        img.data.par_chunks_exact(4).with_min_len(PART).map(|p| [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]).collect();
    let first = sample(&color, map, &band, w, h);
    band.iter().zip(&first).for_each(|(&i, s)| alpha[i as usize] = s.0);
    if w < 3 || h < 3 {
        return alpha;
    }
    let windows = windows(&color, &band, w, h);
    let mut slot = vec![u32::MAX; w * h];
    windows.iter().enumerate().for_each(|(k, v)| slot[v.at as usize] = k as u32);
    // The windows around a pixel.
    let around = |i: usize| {
        let (x, y) = (i % w, i / w);
        let slot = &slot;
        (y.saturating_sub(1)..=(y + 1).min(h - 1))
            .flat_map(move |j| (x.saturating_sub(1)..=(x + 1).min(w - 1)).map(move |i| slot[j * w + i]))
            .filter(|&k| k != u32::MAX)
            .map(|k| k as usize)
    };
    let weight: Vec<f32> = first.iter().map(|s| 0.1 * s.1).collect();
    let laplacian = |p: &[f32]| -> Vec<f32> {
        // A linear function of the color for each window, as in a guided filter.
        let lines: Vec<(Rgb, f32)> = windows
            .par_iter()
            .with_min_len(512)
            .map(|v| {
                let at = v.at as usize;
                let (mut mean, mut both) = (0.0f32, [0.0f32; 3]);
                for row in [at - w, at, at + w] {
                    for i in row - 1..=row + 1 {
                        mean += p[i];
                        let c = sub(&color[i], &v.mean);
                        both.iter_mut().zip(c).for_each(|(b, c)| *b += c * p[i]);
                    }
                }
                let a = v.times(&both.map(|b| b / 9.0));
                (a, mean / 9.0 - dot(&a, &v.mean))
            })
            .collect();
        band.par_iter()
            .with_min_len(512)
            .map(|&i| {
                let i = i as usize;
                let (mut a, mut b, mut n) = ([0.0f32; 3], 0.0f32, 0.0f32);
                for k in around(i) {
                    a.iter_mut().zip(lines[k].0).for_each(|(a, v)| *a += v);
                    b += lines[k].1;
                    n += 1.0;
                }
                n * p[i] - dot(&a, &color[i]) - b
            })
            .collect()
    };
    let diagonal: Vec<f32> = band
        .par_iter()
        .zip(&weight)
        .with_min_len(512)
        .map(|(&i, d)| {
            let i = i as usize;
            let own: f32 = around(i)
                .map(|k| {
                    let c = sub(&color[i], &windows[k].mean);
                    1.0 - (1.0 + dot(&c, &windows[k].times(&c))) / 9.0
                })
                .sum();
            (own + d).max(1e-4)
        })
        .collect();
    let sum = |a: &[f32], b: &[f32]| -> f64 {
        let parts: Vec<f64> =
            a.par_chunks(PART).zip(b.par_chunks(PART)).map(|(a, b)| a.iter().zip(b).map(|(a, b)| *a as f64 * *b as f64).sum()).collect();
        parts.iter().sum()
    };
    // Conjugate gradients with the diagonal as preconditioner. The known pixels are in
    // `alpha`, so the residual contains their effect.
    let mut r = laplacian(&alpha);
    r.iter_mut().for_each(|v| *v = -*v);
    let mut z: Vec<f32> = r.iter().zip(&diagonal).map(|(r, d)| r / d).collect();
    let mut p = vec![0.0f32; w * h];
    band.iter().zip(&z).for_each(|(&i, z)| p[i as usize] = *z);
    let mut rz = sum(&r, &z);
    let stop = rz * 1e-7;
    let mut inner = vec![0.0f32; band.len()];
    for _ in 0..MAX_STEPS {
        if rz <= stop.max(1e-12) {
            break;
        }
        inner.iter_mut().zip(&band).for_each(|(v, &i)| *v = p[i as usize]);
        let mut q = laplacian(&p);
        q.iter_mut().zip(&inner).zip(&weight).for_each(|((q, p), d)| *q += p * d);
        let pq = sum(&inner, &q);
        if pq <= 0.0 || !pq.is_finite() {
            break;
        }
        let t = (rz / pq) as f32;
        band.iter().zip(&inner).for_each(|(&i, p)| alpha[i as usize] += t * p);
        r.iter_mut().zip(&q).for_each(|(r, q)| *r -= t * q);
        z.iter_mut().zip(&r).zip(&diagonal).for_each(|((z, r), d)| *z = r / d);
        let next = sum(&r, &z);
        let beta = (next / rz) as f32;
        rz = next;
        band.iter().zip(&z).for_each(|(&i, z)| p[i as usize] = z + beta * p[i as usize]);
    }
    band.iter().for_each(|&i| alpha[i as usize] = alpha[i as usize].clamp(0.0, 1.0));
    alpha
}

/// The statistics of all windows that contain a pixel of the band.
fn windows(color: &[Rgb], band: &[u32], w: usize, h: usize) -> Vec<Window> {
    let mut used = vec![false; w * h];
    for &i in band {
        let (x, y) = (i as usize % w, i as usize / w);
        for j in y.saturating_sub(1).max(1)..=(y + 1).min(h - 2) {
            for i in x.saturating_sub(1).max(1)..=(x + 1).min(w - 2) {
                used[j * w + i] = true;
            }
        }
    }
    let centers: Vec<u32> = (0..used.len() as u32).filter(|&i| used[i as usize]).collect();
    centers
        .par_iter()
        .with_min_len(512)
        .map(|&at| {
            let c = at as usize;
            let all = [c - w - 1, c - w, c - w + 1, c - 1, c, c + 1, c + w - 1, c + w, c + w + 1];
            let mut mean = [0.0f32; 3];
            all.iter().for_each(|&i| mean.iter_mut().zip(color[i]).for_each(|(m, v)| *m += v / 9.0));
            let mut m = [0.0f64; 6];
            for i in all {
                let d = sub(&color[i], &mean).map(|v| v as f64);
                for (m, v) in m.iter_mut().zip([d[0] * d[0], d[0] * d[1], d[0] * d[2], d[1] * d[1], d[1] * d[2], d[2] * d[2]]) {
                    *m += v / 9.0;
                }
            }
            let e = EPSILON as f64 / 9.0;
            let [a, b, c, d, f, g] = [m[0] + e, m[1], m[2], m[3] + e, m[4], m[5] + e];
            let (p, q, r) = (d * g - f * f, c * f - b * g, b * f - c * d);
            let det = a * p + b * q + c * r;
            let k = if det > 0.0 { 1.0 / det } else { 0.0 };
            let inverse = [p, q, r, a * g - c * c, b * c - a * f, a * d - b * b].map(|v| (v * k) as f32);
            Window { at, mean, inverse }
        })
        .collect()
}

/// A first opacity and its confidence for each pixel of the band.
fn sample(color: &[Rgb], map: &[u8], band: &[u32], w: usize, h: usize) -> Vec<(f32, f32)> {
    const RAYS: usize = 16;
    let directions: Vec<(f32, f32)> = (0..RAYS).map(|k| (k as f32 * std::f32::consts::TAU / RAYS as f32).sin_cos()).map(|(s, c)| (c, s)).collect();
    band.par_iter()
        .with_min_len(256)
        .map(|&i| {
            let (x, y) = ((i as usize % w) as f32, (i as usize / w) as f32);
            let mut inside: Vec<(Rgb, f32)> = Vec::with_capacity(RAYS);
            let mut outside: Vec<(Rgb, f32)> = Vec::with_capacity(RAYS);
            for (dx, dy) in &directions {
                let (mut f, mut b) = (false, false);
                let mut t = 1.0f32;
                while t < 600.0 && !(f && b) {
                    let (px, py) = ((x + dx * t).round(), (y + dy * t).round());
                    if px < 0.0 || py < 0.0 || px >= w as f32 || py >= h as f32 {
                        break;
                    }
                    let n = py as usize * w + px as usize;
                    if map[n] == FOREGROUND && !f {
                        f = true;
                        inside.push((color[n], t));
                    } else if map[n] == BACKGROUND && !b {
                        b = true;
                        outside.push((color[n], t));
                    }
                    // Far samples are less important, so the steps can be larger.
                    t += (t * 0.05).max(1.0);
                }
            }
            let c = &color[i as usize];
            let mut best = (f32::MAX, 0.5f32, 0.0f32);
            let near = |l: &[(Rgb, f32)]| l.iter().map(|s| s.1).fold(f32::MAX, f32::min);
            let (nf, nb) = (near(&inside), near(&outside));
            for (f, tf) in &inside {
                for (b, tb) in &outside {
                    let d = sub(f, b);
                    let len = dot(&d, &d);
                    let a = if len > 1e-6 { (dot(&sub(c, b), &d) / len).clamp(0.0, 1.0) } else { 0.5 };
                    let e = [0, 1, 2].map(|k| c[k] - a * f[k] - (1.0 - a) * b[k]);
                    let error = dot(&e, &e);
                    // Near samples are better than far samples with the same error.
                    let cost = error * 400.0 + 0.02 * (tf / nf + tb / nb) + 0.002 / (len + 0.01);
                    if cost < best.0 {
                        best = (cost, a, (-error * 800.0).exp() * (len * 20.0).min(1.0));
                    }
                }
            }
            match (inside.is_empty(), outside.is_empty()) {
                (true, false) => (0.0, 0.05),
                (false, true) => (1.0, 0.05),
                _ => (best.1, best.2),
            }
        })
        .collect()
}

/// The colors of the foreground without the background, for each pixel.
///
/// The function finds a foreground and a background that give the image together with the
/// opacity, and that change slowly. It starts with a very small image and doubles the size.
pub fn foreground(img: &Surface, alpha: &[f32]) -> Vec<Rgb> {
    let (w, h) = (img.w as usize, img.h as usize);
    let at = |v: usize, from: usize, to: usize| (v * to / from).min(to - 1);
    let mut size = (1usize, 1usize);
    let mean = |k: usize| img.data.iter().skip(k).step_by(4).map(|&v| v as u64).sum::<u64>() as f32 / (w * h) as f32 / 255.0;
    let start = [mean(0), mean(1), mean(2)];
    let mut state: Vec<(Rgb, Rgb)> = vec![(start, start)];
    loop {
        let (sw, sh) = size;
        let level: Vec<(Rgb, f32)> = (0..sw * sh)
            .into_par_iter()
            .with_min_len(PART)
            .map(|i| {
                let n = at(i / sw, sh, h) * w + at(i % sw, sw, w);
                (std::array::from_fn(|k| img.data[n * 4 + k] as f32 / 255.0), alpha[n])
            })
            .collect();
        for _ in 0..if sw.max(sh) <= 32 { 10 } else { 3 } {
            let old = &state;
            let level = &level;
            state = (0..sw * sh)
                .into_par_iter()
                .with_min_len(PART)
                .map(|i| {
                    let (x, y) = (i % sw, i / sw);
                    let (c, a0) = &level[i];
                    let (a0, a1) = (*a0, 1.0 - *a0);
                    let (mut a00, mut a11) = (a0 * a0, a1 * a1);
                    let a01 = a0 * a1;
                    let mut bf = c.map(|v| a0 * v);
                    let mut bb = c.map(|v| a1 * v);
                    for (nx, ny) in [(x.saturating_sub(1), y), ((x + 1).min(sw - 1), y), (x, y.saturating_sub(1)), (x, (y + 1).min(sh - 1))] {
                        let n = ny * sw + nx;
                        // A change of the opacity lets the colors change more freely.
                        let d = 1e-5 + (a0 - level[n].1).abs() * 0.1;
                        a00 += d;
                        a11 += d;
                        for k in 0..3 {
                            bf[k] += d * old[n].0[k];
                            bb[k] += d * old[n].1[k];
                        }
                    }
                    let det = (a00 * a11 - a01 * a01).max(1e-12);
                    let f = std::array::from_fn(|k| ((a11 * bf[k] - a01 * bb[k]) / det).clamp(0.0, 1.0));
                    let b = std::array::from_fn(|k| ((a00 * bb[k] - a01 * bf[k]) / det).clamp(0.0, 1.0));
                    (f, b)
                })
                .collect();
        }
        if size == (w, h) {
            return state.into_iter().map(|v| v.0).collect();
        }
        let next = ((sw * 2).min(w), (sh * 2).min(h));
        state = (0..next.0 * next.1)
            .into_par_iter()
            .with_min_len(PART)
            .map(|i| state[at(i / next.0, next.1, sh) * sw + at(i % next.0, next.0, sw)])
            .collect();
        size = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    /// An image that is a mix of two smooth pictures with a known opacity.
    fn scene(w: usize, h: usize) -> (Surface, Vec<f32>, Vec<Rgb>, Vec<u8>) {
        let mut img = Surface::blank(w as u32, h as u32);
        let (mut alpha, mut front) = (Vec::new(), Vec::new());
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
                // Soft hairs: a circle with an edge that has waves.
                let (dx, dy) = (x as f32 - w as f32 / 2.0, y as f32 - h as f32 / 2.0);
                let angle = dy.atan2(dx);
                let r = w as f32 * 0.3 + 5.0 * (angle * 24.0).sin();
                let a = ((r - dx.hypot(dy)) / 6.0 + 0.5).clamp(0.0, 1.0);
                let f = [0.75 + 0.1 * fx, 0.45 + 0.1 * fy, 0.2];
                let b = [0.1 + 0.1 * fy, 0.3, 0.55 + 0.2 * fx];
                let c = [0, 1, 2].map(|k| ((a * f[k] + (1.0 - a) * b[k]) * 255.0 + 0.5) as u8);
                img.set_pixel(x as u32, y as u32, Rgba8::new(c[0], c[1], c[2], 255));
                alpha.push(a);
                front.push(f);
            }
        }
        let map = (0..w * h)
            .map(|i| {
                let d = ((i % w) as f32 - w as f32 / 2.0).hypot((i / w) as f32 - h as f32 / 2.0) - w as f32 * 0.3;
                if d < -14.0 {
                    FOREGROUND
                } else if d > 14.0 {
                    BACKGROUND
                } else {
                    UNKNOWN
                }
            })
            .collect();
        (img, alpha, front, map)
    }

    #[test]
    fn matting_finds_a_known_opacity() {
        let (img, want, front, map) = scene(200, 160);
        let got = solve(&img, &map);
        let band: Vec<usize> = (0..map.len()).filter(|&i| map[i] == UNKNOWN).collect();
        let mean = band.iter().map(|&i| (got[i] - want[i]).abs() as f64).sum::<f64>() / band.len() as f64;
        println!("matting: mean absolute error {mean:.4} in the band of {} pixels", band.len());
        assert!(mean < 0.02, "mean absolute error {mean}");
        assert!((0..map.len()).all(|i| map[i] == UNKNOWN || got[i] == want[i]));
        let color = foreground(&img, &want);
        let mixed: Vec<usize> = (0..want.len()).filter(|&i| want[i] > 0.1 && want[i] < 0.9).collect();
        let error = |f: &dyn Fn(usize) -> Rgb| {
            mixed.iter().map(|&i| sub(&f(i), &front[i]).iter().map(|v| v.abs() as f64).sum::<f64>() / 3.0).sum::<f64>() / mixed.len() as f64
        };
        let before = error(&|i| [0, 1, 2].map(|k| img.data[i * 4 + k] as f32 / 255.0));
        let after = error(&|i| color[i]);
        println!("foreground: error {before:.4} before and {after:.4} after");
        assert!(after < before / 5.0 && after < 0.03, "{before} and {after}");
    }

    #[test]
    fn small_images_and_maps_without_a_side_work() {
        for (w, h) in [(1u32, 1u32), (2, 5), (3, 3), (9, 1)] {
            let img = Surface::new(w, h, Rgba8::new(9, 90, 200, 255));
            let n = (w * h) as usize;
            for v in [BACKGROUND, UNKNOWN, FOREGROUND] {
                let a = solve(&img, &vec![v; n]);
                assert!(a.iter().all(|v| (0.0..=1.0).contains(v)));
                assert_eq!(foreground(&img, &a).len(), n);
            }
        }
    }
}
