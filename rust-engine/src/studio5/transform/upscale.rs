//! An enlargement that follows the edges, for the method "Preserve Details".
//!
//! Each step makes the image two times larger with directional cubic convolution: a new pixel
//! uses the four pixels along the direction with the smallest change. So a slanted edge stays a
//! line, where a separable kernel makes steps. A limited sharpening follows each step. A normal
//! resampling makes the final size.
//!
//! A soft texture has no edges to follow: there a direction is only noise, and it costs quality.
//! So the local contrast decides. Areas with a small contrast use the normal bicubic
//! interpolation without sharpening, and a smooth change connects the two results.

use rayon::prelude::*;

use super::resample::Source;

/// Source rows around a band that can have an influence on it.
const MARGIN: usize = 8;

/// The number of doublings for a scale factor.
pub(super) fn doublings(scale: f64) -> u32 {
    if scale <= 1.01 || !scale.is_finite() { 0 } else { ((scale.log2() - 0.03).ceil() as u32).clamp(1, 4) }
}

/// Rows of an image that is `2^k` times larger than its source. The source pixel `(x, y)` is
/// the pixel `(x * 2^k, y * 2^k)`.
pub(super) struct Enlarged<'a, S: Source> {
    base: &'a S,
    w: usize,
    h: usize,
    /// The first row in `px`.
    first: usize,
    px: Vec<[f32; 4]>,
}

impl<'a, S: Source> Enlarged<'a, S> {
    /// Computes the rows `start..end` of the enlarged image.
    pub fn new(src: &'a S, start: usize, end: usize, k: u32, noise: f32) -> Self {
        let (sw, sh) = src.size();
        let zoom = 1usize << k;
        let r0 = (start / zoom).saturating_sub(MARGIN);
        let r1 = (end.div_ceil(zoom) + MARGIN).min(sh);
        let (mut w, mut h) = (sw, r1 - r0);
        let mut px = vec![[0.0f32; 4]; w * h];
        for (y, row) in px.chunks_mut(w).enumerate() {
            src.row(r0 + y, row);
        }
        if noise > 0.0 {
            px = reduce_noise(&px, w, h, noise / 100.0 * 30.0 / 255.0 * S::UNIT);
        }
        for _ in 0..k {
            px = double(&px, w, h, &S::LUMA);
            (w, h) = (w * 2, h * 2);
            px = sharpen(&px, w, h, 255.0 / S::UNIT);
        }
        let skip = start - r0 * zoom;
        px.drain(..skip * w);
        px.truncate((end - start) * w);
        Self { base: src, w, h: sh * zoom, first: start, px }
    }

    /// Computes the complete enlarged image.
    pub fn full(src: &'a S, k: u32, noise: f32) -> Self {
        let (sw, sh) = src.size();
        let zoom = 1usize << k;
        let bands: Vec<Vec<[f32; 4]>> = (0..sh.div_ceil(64))
            .into_par_iter()
            .map(|b| Self::new(src, b * 64 * zoom, ((b + 1) * 64).min(sh) * zoom, k, noise).px)
            .collect();
        Self { base: src, w: sw * zoom, h: sh * zoom, first: 0, px: bands.concat() }
    }
}

impl<S: Source> Source for Enlarged<'_, S> {
    type Elem = S::Elem;
    const N: usize = S::N;
    const UNIT: f32 = S::UNIT;
    const LUMA: [f32; 4] = S::LUMA;

    fn size(&self) -> (usize, usize) {
        (self.w, self.h)
    }

    #[inline]
    fn at(&self, x: usize, y: usize) -> [f32; 4] {
        self.px[(y - self.first) * self.w + x]
    }

    fn row(&self, y: usize, out: &mut [[f32; 4]]) {
        out.copy_from_slice(&self.px[(y - self.first) * self.w..][..self.w]);
    }

    fn store(&self, p: &[f32; 4], out: &mut [S::Elem]) {
        self.base.store(p, out);
    }
}

/// The weight of direction 1, from the change of the image along the directions 1 and 2.
#[inline]
fn direction(d1: f32, d2: f32) -> f32 {
    if 1.0 + d1 > 1.15 * (1.0 + d2) {
        0.0
    } else if 1.0 + d2 > 1.15 * (1.0 + d1) {
        1.0
    } else {
        // The limit prevents an overflow for very bright floating point pixels.
        let (a, b) = (1.0 + d1.min(1e6).powi(5), 1.0 + d2.min(1e6).powi(5));
        b / (a + b)
    }
}

/// The part of the edge-directed result for a local contrast in levels of 255: 0 up to the first
/// limit, 1 from the second limit, and a smooth curve between them.
#[inline]
fn gate(contrast: f32, limits: (f32, f32)) -> f32 {
    let t = ((contrast - limits.0) / (limits.1 - limits.0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The pixel `a` for `t` = 0 and the pixel `b` for `t` = 1.
#[inline]
fn mix(a: &[f32; 4], b: &[f32; 4], t: f32) -> [f32; 4] {
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

/// The limits of the local contrast for the directional interpolation.
const DIRECTED: (f32, f32) = (8.0, 32.0);

/// Doubles both sides of an image. `luma` converts a pixel to one value for the edge decisions.
fn double(src: &[[f32; 4]], w: usize, h: usize, luma: &[f32; 4]) -> Vec<[f32; 4]> {
    // Copies of the border pixels around the image remove all border cases from the loops.
    const PAD: usize = 4;
    let (pw, ph) = (w + 2 * PAD, h + 2 * PAD);
    let (dw, dh) = (pw * 2, ph * 2);
    let mut d = vec![[0.0f32; 4]; dw * dh];
    let mut l = vec![0.0f32; dw * dh];
    let bright = |p: &[f32; 4]| p[0] * luma[0] + p[1] * luma[1] + p[2] * luma[2] + p[3] * luma[3];
    for y in 0..ph {
        let row = &src[y.saturating_sub(PAD).min(h - 1) * w..][..w];
        for x in 0..pw {
            let p = row[x.saturating_sub(PAD).min(w - 1)];
            d[y * 2 * dw + x * 2] = p;
            l[y * 2 * dw + x * 2] = bright(&p);
        }
    }
    let cubic = |d: &[[f32; 4]], i: usize, step: usize| -> [f32; 4] {
        let (a, b, c, e) = (d[i - 3 * step], d[i - step], d[i + step], d[i + 3 * step]);
        std::array::from_fn(|k| (9.0 * (b[k] + c[k]) - a[k] - e[k]) * (1.0 / 16.0))
    };
    let directed = |d: &[[f32; 4]], i: usize, t: f32, s1: usize, s2: usize| -> [f32; 4] {
        if t >= 1.0 {
            cubic(d, i, s1)
        } else if t <= 0.0 {
            cubic(d, i, s2)
        } else {
            mix(&cubic(d, i, s2), &cubic(d, i, s1), t)
        }
    };
    // The bicubic interpolation in the middle of four source pixels.
    let middle = |d: &[[f32; 4]], i: usize| -> [f32; 4] {
        let k = [-1.0f32 / 16.0, 9.0 / 16.0, 9.0 / 16.0, -1.0 / 16.0];
        let mut sum = [0.0f32; 4];
        for (r, kr) in k.iter().enumerate() {
            for (c, kc) in k.iter().enumerate() {
                let p = &d[i + 2 * r * dw + 2 * c - 3 * dw - 3];
                (0..4).for_each(|n| sum[n] += p[n] * kr * kc);
            }
        }
        sum
    };
    // The pixels between four source pixels: direction 1 goes up to the right, direction 2
    // goes down to the right.
    for y in (3..dh - 3).step_by(2) {
        for x in (3..dw - 3).step_by(2) {
            let i = y * dw + x;
            let p = |r: usize, c: usize| l[i + 2 * r * dw + 2 * c - 3 * dw - 3];
            let near = [p(1, 1), p(1, 2), p(2, 1), p(2, 2)];
            let (lo, hi) = near.iter().fold((near[0], near[0]), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
            let g = gate(hi - lo, DIRECTED);
            let mut v = if g < 1.0 { middle(&d, i) } else { [0.0; 4] };
            if g > 0.0 {
                let (mut d1, mut d2) = (0.0, 0.0);
                for r in 0..3 {
                    for c in 0..3 {
                        d1 += (p(r, c + 1) - p(r + 1, c)).abs();
                        d2 += (p(r, c) - p(r + 1, c + 1)).abs();
                    }
                }
                let e = directed(&d, i, direction(d1, d2), dw - 1, dw + 1);
                v = if g < 1.0 { mix(&v, &e, g) } else { e };
            }
            d[i] = v;
            l[i] = bright(&v);
        }
    }
    // The other pixels: direction 1 is horizontal, direction 2 is vertical.
    for y in 6..dh - 6 {
        for x in (6 + (y + 1) % 2..dw - 6).step_by(2) {
            let i = y * dw + x;
            // An even row has source pixels on the left and on the right, an odd row has them
            // above and below.
            let step = if y % 2 == 0 { 1 } else { dw };
            let plain = cubic(&d, i, step);
            let g = gate((l[i + step] - l[i - step]).abs(), DIRECTED);
            if g <= 0.0 {
                d[i] = plain;
                l[i] = bright(&plain);
                continue;
            }
            let (u2, u1, m, n1, n2) = (i - 2 * dw, i - dw, i, i + dw, i + 2 * dw);
            let h = |a: usize| (l[a + 1] - l[a - 1]).abs();
            let d1 = h(u2) + h(u1 + 1) + h(u1 - 1) + h(m + 2) + h(m) + h(m - 2) + h(n1 + 1) + h(n1 - 1) + h(n2);
            let v = |a: usize| (l[a + dw] - l[a - dw]).abs();
            let d2 = v(m - 2) + v(u1 - 1) + v(n1 - 1) + v(u2) + v(m) + v(n2) + v(u1 + 1) + v(n1 + 1) + v(m + 2);
            let e = mix(&plain, &directed(&d, i, direction(d1, d2), 1, dw), g);
            d[i] = e;
            l[i] = bright(&e);
        }
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h * 2 {
        out.extend_from_slice(&d[(y + 2 * PAD) * dw + 2 * PAD..][..w * 2]);
    }
    out
}

/// The limits of the local contrast for the sharpening.
const SHARPENED: (f32, f32) = (16.0, 48.0);

/// Makes edges steeper. The result stays between the smallest and the largest value of the 3 x 3
/// pixels around it, so an edge gets no halo. Soft areas and weak noise have a small contrast
/// and almost do not change. `levels` converts a value to levels of 255.
fn sharpen(src: &[[f32; 4]], w: usize, h: usize, levels: f32) -> Vec<[f32; 4]> {
    let mut out = Vec::with_capacity(src.len());
    for y in 0..h {
        for x in 0..w {
            let c = src[y * w + x];
            let (mut lo, mut hi, mut sum) = (c, c, [0.0f32; 4]);
            for dy in 0..3usize {
                let row = (y + dy).saturating_sub(1).min(h - 1) * w;
                for dx in 0..3usize {
                    let q = src[row + (x + dx).saturating_sub(1).min(w - 1)];
                    let k = [1.0, 2.0, 1.0][dy] * [1.0, 2.0, 1.0][dx] / 16.0;
                    for i in 0..4 {
                        lo[i] = lo[i].min(q[i]);
                        hi[i] = hi[i].max(q[i]);
                        sum[i] += q[i] * k;
                    }
                }
            }
            let gain = gate((0..4).fold(0.0f32, |m, i| m.max(hi[i] - lo[i])) * levels, SHARPENED);
            out.push(std::array::from_fn(|i| (c[i] + gain * (c[i] - sum[i])).max(lo[i]).min(hi[i])));
        }
    }
    out
}

/// A bilateral filter: the mean of the near pixels that have almost the same color. `range` is
/// the standard deviation of the color difference.
fn reduce_noise(src: &[[f32; 4]], w: usize, h: usize, range: f32) -> Vec<[f32; 4]> {
    let k = -0.5 / (range * range).max(1e-12);
    let near: [f32; 3] = std::array::from_fn(|d| (-((d * d) as f32) / (2.0 * 1.2 * 1.2)).exp());
    let mut out = Vec::with_capacity(src.len());
    for y in 0..h {
        for x in 0..w {
            let c = src[y * w + x];
            let (mut sum, mut total) = ([0.0f32; 4], 0.0f32);
            for dy in 0..5usize {
                let row = (y + dy).saturating_sub(2).min(h - 1) * w;
                for dx in 0..5usize {
                    let q = src[row + (x + dx).saturating_sub(2).min(w - 1)];
                    let diff: f32 = (0..4).map(|i| (q[i] - c[i]) * (q[i] - c[i])).sum();
                    let weight = near[dy.abs_diff(2)] * near[dx.abs_diff(2)] * (diff * k).exp();
                    for i in 0..4 {
                        sum[i] += q[i] * weight;
                    }
                    total += weight;
                }
            }
            out.push(sum.map(|v| v / total));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::resample::{Method, Options, resize_surface};
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::raster::Surface;

    /// A test picture with slanted edges, a circle and a fine line. `n` is the size in pixels.
    /// Each pixel is the mean of 8 x 8 samples.
    fn picture(n: u32) -> Surface {
        let mut s = Surface::new(n, n, Rgba8::black());
        let shade = |x: f32, y: f32| -> f32 {
            let mut v = 0.15 + 0.2 * x;
            if y > 0.3 * x + 0.55 {
                v = 0.9;
            }
            if (x - 0.35).hypot(y - 0.3) < 0.17 {
                v = 0.75;
            }
            if (0.9 * x + 0.43 * y - 0.72).abs() < 0.012 {
                v = 0.05;
            }
            v
        };
        for y in 0..n {
            for x in 0..n {
                let mut sum = 0.0;
                for i in 0..64 {
                    let (sx, sy) = ((i % 8) as f32 + 0.5, (i / 8) as f32 + 0.5);
                    sum += shade((x as f32 + sx / 8.0) / n as f32, (y as f32 + sy / 8.0) / n as f32);
                }
                let v = (sum / 64.0 * 255.0 + 0.5) as u8;
                s.set_pixel(x, y, Rgba8::new(v, v, v, 255));
            }
        }
        s
    }

    fn psnr(a: &Surface, b: &Surface) -> f64 {
        let sum: f64 = a.data.iter().zip(&b.data).map(|(a, b)| (*a as f64 - *b as f64).powi(2)).sum();
        10.0 * (255.0 * 255.0 / (sum / a.data.len() as f64)).log10()
    }

    #[test]
    fn edges_are_closer_to_the_original_than_with_other_methods() {
        let small = picture(80);
        for zoom in [2, 3, 4] {
            let truth = picture(80 * zoom);
            let score = |m| psnr(&resize_surface(&small, 80 * zoom, 80 * zoom, &Options::new(m)).unwrap(), &truth);
            let ours = score(Method::PreserveDetails);
            let list: Vec<(Method, f64)> =
                [Method::Bilinear, Method::Bicubic, Method::BicubicSmoother, Method::Lanczos3].map(|m| (m, score(m))).to_vec();
            println!("zoom {zoom}: preserve details {ours:.2} dB, {list:.2?}");
            for (m, v) in list {
                assert!(ours > v, "zoom {zoom}: {ours} dB and {m:?} {v} dB");
            }
        }
    }

    /// A soft texture in which the contrast of each octave is half of the octave before it.
    fn texture(n: u32) -> Surface {
        let hash = |x: i32, y: i32, o: u32| {
            let mut h = (x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263) ^ o.wrapping_mul(2_147_483_647);
            h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
            ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
        };
        let mut s = Surface::new(n, n, Rgba8::black());
        for y in 0..n {
            for x in 0..n {
                let (mut v, mut gain) = (0.0, 0.5);
                for o in 0..8 {
                    let f = (4 << o) as f32 / n as f32;
                    let (fx, fy) = (x as f32 * f, y as f32 * f);
                    let (ix, iy) = (fx.floor() as i32, fy.floor() as i32);
                    let e = |t: f32| t * t * (3.0 - 2.0 * t);
                    let (tx, ty) = (e(fx - ix as f32), e(fy - iy as f32));
                    let a = hash(ix, iy, o) * (1.0 - tx) + hash(ix + 1, iy, o) * tx;
                    let b = hash(ix, iy + 1, o) * (1.0 - tx) + hash(ix + 1, iy + 1, o) * tx;
                    v += gain * (a * (1.0 - ty) + b * ty);
                    gain *= 0.5;
                }
                let v = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                s.set_pixel(x, y, Rgba8::new(v, v, v, 255));
            }
        }
        s
    }

    #[test]
    fn soft_textures_do_not_lose_quality() {
        for zoom in [2u32, 3, 4] {
            let truth = texture(480);
            let small = resize_surface(&truth, 480 / zoom, 480 / zoom, &Options::new(Method::Area)).unwrap();
            let score = |m| psnr(&resize_surface(&small, 480, 480, &Options::new(m)).unwrap(), &truth);
            let (ours, bicubic) = (score(Method::PreserveDetails), score(Method::Bicubic));
            println!("texture, zoom {zoom}: preserve details {ours:.2} dB, bicubic {bicubic:.2} dB");
            assert!(ours > bicubic - 0.5, "zoom {zoom}: {ours} dB and {bicubic} dB");
        }
    }

    #[test]
    fn noise_reduction_removes_noise_and_keeps_edges() {
        let mut noisy = picture(64);
        let clean = resize_surface(&noisy, 128, 128, &Options::new(Method::PreserveDetails)).unwrap();
        let mut seed = 1u32;
        for p in noisy.data.chunks_mut(4) {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let n = (seed >> 24) as i32 % 17 - 8;
            for c in &mut p[..3] {
                *c = (*c as i32 + n).clamp(0, 255) as u8;
            }
        }
        let score = |noise| {
            let o = Options { method: Method::PreserveDetails, linear: false, noise };
            psnr(&resize_surface(&noisy, 128, 128, &o).unwrap(), &clean)
        };
        let (without, with) = (score(0.0), score(60.0));
        println!("noise reduction: {without:.2} dB without, {with:.2} dB with");
        assert!(with > without + 3.0, "{without} dB and {with} dB");
    }

    #[test]
    fn bands_and_the_complete_image_are_equal() {
        let s = picture(90);
        let src = super::super::resample::Bytes::new(&s, false).unwrap();
        let full = Enlarged::full(&src, 2, 30.0);
        let part = Enlarged::new(&src, 101, 215, 2, 30.0);
        assert_eq!(full.size(), (360, 360));
        for y in 101..215 {
            for x in 0..360 {
                assert_eq!(full.at(x, y), part.at(x, y));
            }
        }
    }

    #[test]
    fn the_number_of_doublings_reaches_the_scale() {
        assert_eq!([0.5, 1.0, 1.3, 2.0, 2.01, 3.0, 4.0, 5.0, 900.0].map(doublings), [0, 0, 1, 1, 1, 2, 2, 3, 4]);
        assert_eq!(doublings(f64::NAN), 0);
    }
}
