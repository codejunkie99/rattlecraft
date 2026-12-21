//! Image planes in 32-bit floating point, and the operations that all methods share:
//! color conversion, resampling, blur, guided filter, distance transform and connected regions.
//!
//! Pixel values of a plane use the 8-bit scale (0 to 255) unless a function says otherwise.
//! All loops use fixed task sizes, so a result does not depend on the number of threads.

use std::sync::LazyLock;

use rayon::prelude::*;

use crate::rt_core::raster::{Mask8, Surface};

/// Rows in one parallel task.
pub const BAND: usize = 32;

/// One channel.
#[derive(Clone, Debug, PartialEq)]
pub struct Plane {
    pub w: usize,
    pub h: usize,
    pub data: Vec<f32>,
}

impl Plane {
    pub fn new(w: usize, h: usize, v: f32) -> Self {
        Self { w, h, data: vec![v; w * h] }
    }

    /// Computes each value from its position.
    pub fn from_fn(w: usize, h: usize, f: impl Fn(usize, usize) -> f32 + Sync) -> Self {
        let mut data = vec![0.0; w * h];
        if w > 0 {
            data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
                for (x, v) in row.iter_mut().enumerate() {
                    *v = f(x, y);
                }
            });
        }
        Self { w, h, data }
    }

    pub fn row(&self, y: usize) -> &[f32] {
        &self.data[y * self.w..(y + 1) * self.w]
    }

    pub fn at(&self, x: usize, y: usize) -> f32 {
        self.data[y * self.w + x]
    }

    /// The value at a position. A position outside gives the nearest border value.
    pub fn clamped(&self, x: isize, y: isize) -> f32 {
        let x = x.clamp(0, self.w as isize - 1) as usize;
        let y = y.clamp(0, self.h as isize - 1) as usize;
        self.data[y * self.w + x]
    }

    pub fn map(&self, f: impl Fn(f32) -> f32 + Sync) -> Plane {
        let mut out = vec![0.0; self.data.len()];
        out.par_chunks_mut(4096).zip(self.data.par_chunks(4096)).for_each(|(o, a)| {
            for (o, a) in o.iter_mut().zip(a) {
                *o = f(*a);
            }
        });
        Plane { w: self.w, h: self.h, data: out }
    }

    /// Combines two planes of the same size.
    pub fn zip(&self, other: &Plane, f: impl Fn(f32, f32) -> f32 + Sync) -> Plane {
        debug_assert_eq!((self.w, self.h), (other.w, other.h));
        let mut out = vec![0.0; self.data.len()];
        out.par_chunks_mut(4096).zip(self.data.par_chunks(4096)).zip(other.data.par_chunks(4096)).for_each(|((o, a), b)| {
            for ((o, a), b) in o.iter_mut().zip(a).zip(b) {
                *o = f(*a, *b);
            }
        });
        Plane { w: self.w, h: self.h, data: out }
    }

    /// The value at a fractional position in pixel centers, with bilinear interpolation.
    pub fn sample(&self, x: f32, y: f32) -> f32 {
        let x = x.clamp(0.0, (self.w - 1) as f32);
        let y = y.clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let top = self.at(x0, y0) * (1.0 - fx) + self.at(x1, y0) * fx;
        let bottom = self.at(x0, y1) * (1.0 - fx) + self.at(x1, y1) * fx;
        top * (1.0 - fy) + bottom * fy
    }

    pub fn transposed(&self) -> Plane {
        let (w, h) = (self.w, self.h);
        let mut data = vec![0.0; w * h];
        if h > 0 {
            // Blocks keep the reads and the writes in the cache.
            data.par_chunks_mut(h * BAND).enumerate().for_each(|(band, out)| {
                let x0 = band * BAND;
                let columns = out.len() / h;
                for by in (0..h).step_by(BAND) {
                    for c in 0..columns {
                        for y in by..(by + BAND).min(h) {
                            out[c * h + y] = self.data[y * w + x0 + c];
                        }
                    }
                }
            });
        }
        Plane { w: h, h: w, data }
    }

    /// The mean in a square window with radius `r`. The window is smaller at the image border.
    pub fn box_mean(&self, r: usize) -> Plane {
        if r == 0 || self.data.is_empty() {
            return self.clone();
        }
        let (w, h) = (self.w, self.h);
        let mut rows = vec![0.0f32; w * h];
        rows.par_chunks_mut(w).zip(self.data.par_chunks(w)).for_each(|(out, src)| {
            let mut sum = 0.0f64;
            for v in &src[..r.min(w)] {
                sum += *v as f64;
            }
            for x in 0..w {
                if x + r < w {
                    sum += src[x + r] as f64;
                }
                if x > r {
                    sum -= src[x - r - 1] as f64;
                }
                let n = (x + r).min(w - 1) + 1 - x.saturating_sub(r);
                out[x] = (sum / n as f64) as f32;
            }
        });
        // Each band of rows starts its own running sum. This keeps the rounding error small.
        let band = BAND.max(2 * r + 1);
        let mut data = vec![0.0f32; w * h];
        data.par_chunks_mut(w * band).enumerate().for_each(|(b, out)| {
            let y0 = b * band;
            let mut sum = vec![0.0f32; w];
            for y in y0.saturating_sub(r)..(y0 + r).min(h) {
                add_row(&mut sum, &rows[y * w..(y + 1) * w], 1.0);
            }
            for (i, row) in out.chunks_mut(w).enumerate() {
                let y = y0 + i;
                if y + r < h {
                    add_row(&mut sum, &rows[(y + r) * w..(y + r + 1) * w], 1.0);
                }
                if i > 0 && y > r {
                    add_row(&mut sum, &rows[(y - r - 1) * w..(y - r) * w], -1.0);
                }
                let n = 1.0 / ((y + r).min(h - 1) + 1 - y.saturating_sub(r)) as f32;
                for (o, s) in row.iter_mut().zip(&sum) {
                    *o = s * n;
                }
            }
        });
        Plane { w, h, data }
    }

    /// Gaussian blur. The border repeats the last pixel.
    pub fn gauss(&self, sigma: f32) -> Plane {
        if sigma < 0.05 || self.data.is_empty() {
            return self.clone();
        }
        let r = (sigma * 3.0).ceil() as usize;
        let mut k: Vec<f32> = (0..=2 * r).map(|i| (-((i as f32 - r as f32) / sigma).powi(2) * 0.5).exp()).collect();
        let sum: f32 = k.iter().sum();
        k.iter_mut().for_each(|v| *v /= sum);
        self.convolve_separable(&k, &k)
    }

    /// Convolution with a horizontal and a vertical kernel of odd length.
    pub fn convolve_separable(&self, kx: &[f32], ky: &[f32]) -> Plane {
        let (w, h) = (self.w, self.h);
        let rx = kx.len() / 2;
        let mut rows = vec![0.0f32; w * h];
        rows.par_chunks_mut(w).zip(self.data.par_chunks(w)).for_each_init(
            || vec![0.0f32; w + 2 * rx],
            |line, (out, src)| {
                line[..rx].fill(src[0]);
                line[rx..rx + w].copy_from_slice(src);
                line[rx + w..].fill(src[w - 1]);
                out.fill(0.0);
                for (i, k) in kx.iter().enumerate() {
                    for (o, v) in out.iter_mut().zip(&line[i..i + w]) {
                        *o += k * v;
                    }
                }
            },
        );
        let ry = ky.len() as isize / 2;
        let mut data = vec![0.0f32; w * h];
        data.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
            for (i, k) in ky.iter().enumerate() {
                let sy = (y as isize + i as isize - ry).clamp(0, h as isize - 1) as usize;
                add_row(out, &rows[sy * w..(sy + 1) * w], *k);
            }
        });
        Plane { w, h, data }
    }

    /// Resamples to a new size: the area average when the image gets smaller, and bilinear
    /// interpolation when it gets larger.
    pub fn resized(&self, nw: usize, nh: usize) -> Plane {
        if (nw, nh) == (self.w, self.h) {
            return self.clone();
        }
        let tx = Weights::new(self.w, nw);
        let ty = Weights::new(self.h, nh);
        let mut rows = vec![0.0f32; nw * self.h];
        rows.par_chunks_mut(nw).zip(self.data.par_chunks(self.w)).for_each(|(out, src)| {
            for (x, o) in out.iter_mut().enumerate() {
                let (start, k) = tx.get(x);
                *o = src[start..start + k.len()].iter().zip(k).map(|(v, k)| v * k).sum();
            }
        });
        let mut data = vec![0.0f32; nw * nh];
        data.par_chunks_mut(nw).enumerate().for_each(|(y, out)| {
            let (start, k) = ty.get(y);
            for (i, k) in k.iter().enumerate() {
                add_row(out, &rows[(start + i) * nw..(start + i + 1) * nw], *k);
            }
        });
        Plane { w: nw, h: nh, data }
    }

    /// Central differences in x and y.
    pub fn gradients(&self) -> (Plane, Plane) {
        let (w, h) = (self.w, self.h);
        let gx = Plane::from_fn(w, h, |x, y| (self.at((x + 1).min(w - 1), y) - self.at(x.saturating_sub(1), y)) * 0.5);
        let gy = Plane::from_fn(w, h, |x, y| (self.at(x, (y + 1).min(h - 1)) - self.at(x, y.saturating_sub(1))) * 0.5);
        (gx, gy)
    }

    pub fn mean(&self) -> f32 {
        let sum: f64 = self.data.par_chunks(4096).map(|c| c.iter().map(|v| *v as f64).sum::<f64>()).collect::<Vec<_>>().iter().sum();
        (sum / self.data.len().max(1) as f64) as f32
    }

    /// The value below which a part `q` (0 to 1) of all values lies.
    pub fn quantile(&self, q: f32) -> f32 {
        quantile(&mut self.data.clone(), q)
    }

    pub fn min_max(&self) -> (f32, f32) {
        self.data.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), v| (a.min(*v), b.max(*v)))
    }

    /// Rounds the plane, in the range 0 to 1, to an 8-bit mask.
    pub fn to_mask(&self) -> Mask8 {
        let mut m = Mask8::new(self.w as u32, self.h as u32, 0);
        m.data.par_iter_mut().zip(self.data.par_iter()).with_min_len(4096).for_each(|(o, v)| *o = unit_to_u8(*v));
        m
    }

    /// Reads a mask into the range 0 to 1.
    pub fn from_mask(m: &Mask8) -> Plane {
        Plane { w: m.w as usize, h: m.h as usize, data: m.data.iter().map(|v| *v as f32 / 255.0).collect() }
    }
}

fn add_row(sum: &mut [f32], row: &[f32], k: f32) {
    for (s, v) in sum.iter_mut().zip(row) {
        *s += k * v;
    }
}

/// Selects the value at the quantile `q`. The function changes the order of `v`.
pub fn quantile(v: &mut [f32], q: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let i = ((v.len() - 1) as f32 * q.clamp(0.0, 1.0)).round() as usize;
    *v.select_nth_unstable_by(i, f32::total_cmp).1
}

pub fn unit_to_u8(v: f32) -> u8 {
    (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

pub fn round_u8(v: f32) -> u8 {
    (v + 0.5).clamp(0.0, 255.0) as u8
}

/// The resampling weights of one axis.
struct Weights {
    start: Vec<usize>,
    from: Vec<usize>,
    k: Vec<f32>,
}

impl Weights {
    fn new(n: usize, m: usize) -> Self {
        let ratio = n as f64 / m as f64;
        let (mut start, mut from, mut k) = (Vec::with_capacity(m), vec![0], Vec::new());
        for i in 0..m {
            if ratio > 1.0 {
                let (a, b) = (i as f64 * ratio, ((i + 1) as f64 * ratio).min(n as f64));
                let (s, e) = (a.floor() as usize, (b.ceil() as usize).clamp(1, n));
                let s = s.min(e - 1);
                start.push(s);
                for j in s..e {
                    let cover = (b.min((j + 1) as f64) - a.max(j as f64)).max(0.0);
                    k.push((cover / (b - a).max(1e-9)) as f32);
                }
            } else {
                let c = ((i as f64 + 0.5) * ratio - 0.5).clamp(0.0, (n - 1) as f64);
                let s = (c.floor() as usize).min(n.saturating_sub(2));
                start.push(s);
                if n == 1 {
                    k.push(1.0);
                } else {
                    let f = (c - s as f64) as f32;
                    k.extend([1.0 - f, f]);
                }
            }
            from.push(k.len());
        }
        Self { start, from, k }
    }

    fn get(&self, i: usize) -> (usize, &[f32]) {
        (self.start[i], &self.k[self.from[i]..self.from[i + 1]])
    }
}

// ---------------------------------------------------------------------------------------------
// Color
// ---------------------------------------------------------------------------------------------

static TO_LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| std::array::from_fn(|i| srgb_decode(i as f32 / 255.0)));

/// The curve from linear light to CIE L*, in steps of 1/4096.
static LAB_F: LazyLock<Vec<f32>> = LazyLock::new(|| {
    (0..=4097)
        .map(|i| {
            let t = i as f32 / 4096.0;
            if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 }
        })
        .collect()
});

pub fn srgb_decode(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

pub fn srgb_encode(v: f32) -> f32 {
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// Linear light, 0 to 1, of an 8-bit sRGB value.
pub fn to_linear(v: u8) -> f32 {
    TO_LINEAR[v as usize]
}

/// The 8-bit sRGB value of linear light.
pub fn from_linear(v: f32) -> u8 {
    unit_to_u8(srgb_encode(v.clamp(0.0, 1.0)))
}

fn lab_f(t: f32) -> f32 {
    let p = t.clamp(0.0, 1.0) * 4096.0;
    let i = p as usize;
    let f = p - i as f32;
    LAB_F[i] + (LAB_F[i + 1] - LAB_F[i]) * f
}

/// CIE L*a*b* (D65) of an sRGB color. L* is 0 to 100.
pub fn lab(c: [u8; 3]) -> [f32; 3] {
    let (r, g, b) = (to_linear(c[0]), to_linear(c[1]), to_linear(c[2]));
    lab_from_linear([r, g, b])
}

/// CIE L*a*b* (D65) of linear sRGB values, 0 to 1.
pub fn lab_from_linear([r, g, b]: [f32; 3]) -> [f32; 3] {
    let fx = lab_f((0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / 0.950_47);
    let fy = lab_f(0.212_672_9 * r + 0.715_152_2 * g + 0.072_175 * b);
    let fz = lab_f((0.019_333_9 * r + 0.119_192 * g + 0.950_304_1 * b) / 1.088_83);
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// Linear sRGB values of a CIE L*a*b* color. Colors outside sRGB give values outside 0 to 1.
pub fn lab_to_linear([l, a, b]: [f32; 3]) -> [f32; 3] {
    let fy = (l + 16.0) / 116.0;
    let inv = |f: f32| if f > 6.0 / 29.0 { f * f * f } else { (116.0 * f - 16.0) * 27.0 / 24389.0 };
    let x = inv(fy + a / 500.0) * 0.950_47;
    let y = inv(fy);
    let z = inv(fy - b / 200.0) * 1.088_83;
    [
        3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z,
        -0.969_266 * x + 1.876_010_8 * y + 0.041_556 * z,
        0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z,
    ]
}

pub fn lab_to_srgb8(c: [f32; 3]) -> [u8; 3] {
    lab_to_linear(c).map(from_linear)
}

/// The three color channels of an image.
pub fn split_rgb(s: &Surface) -> [Plane; 3] {
    let (w, h) = (s.w as usize, s.h as usize);
    std::array::from_fn(|c| Plane::from_fn(w, h, |x, y| s.data[(y * w + x) * 4 + c] as f32))
}

/// Writes three color channels into a copy of `like`, which gives the alpha channel.
pub fn join_rgb(rgb: &[Plane; 3], like: &Surface) -> Surface {
    let w = rgb[0].w;
    let mut out = like.clone_surface();
    out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            for c in 0..3 {
                row[x * 4 + c] = round_u8(rgb[c].data[y * w + x]);
            }
        }
    });
    out
}

/// Rec. 709 luma of the gamma-encoded channels.
pub fn luma(s: &Surface) -> Plane {
    let w = s.w as usize;
    Plane::from_fn(w, s.h as usize, |x, y| {
        let p = &s.data[(y * w + x) * 4..];
        0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32
    })
}

/// The Lab color of each pixel. Transparent parts are mixed with neutral gray.
pub fn lab_pixels(s: &Surface) -> Vec<[f32; 3]> {
    let mut out = vec![[0.0; 3]; (s.w as usize) * (s.h as usize)];
    out.par_chunks_mut(4096).zip(s.data.par_chunks(4096 * 4)).for_each(|(o, p)| {
        for (o, p) in o.iter_mut().zip(p.chunks_exact(4)) {
            *o = lab(over_gray(p));
        }
    });
    out
}

/// The color of a pixel in front of neutral gray.
pub fn over_gray(p: &[u8]) -> [u8; 3] {
    match p[3] {
        255 => [p[0], p[1], p[2]],
        a => {
            let mix = |v: u8| ((v as u32 * a as u32 + 128 * (255 - a as u32) + 127) / 255) as u8;
            [mix(p[0]), mix(p[1]), mix(p[2])]
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Resampling of 8-bit images
// ---------------------------------------------------------------------------------------------

/// Half the size, with the mean of 2 x 2 pixels. Colors are weighted with alpha.
pub fn half(s: &Surface) -> Surface {
    let (w, h) = (s.w as usize, s.h as usize);
    let (nw, nh) = (w.div_ceil(2), h.div_ceil(2));
    let mut out = Surface::blank(nw as u32, nh as u32);
    out.data.par_chunks_mut(nw * 4).enumerate().for_each(|(y, row)| {
        let a = &s.data[y * 2 * w * 4..(y * 2 + 1) * w * 4];
        let y1 = (y * 2 + 1).min(h - 1);
        let b = &s.data[y1 * w * 4..(y1 + 1) * w * 4];
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let (x0, x1) = (x * 2 * 4, (x * 2 + 1).min(w - 1) * 4);
            let p = [&a[x0..x0 + 4], &a[x1..x1 + 4], &b[x0..x0 + 4], &b[x1..x1 + 4]];
            let alpha: u32 = p.iter().map(|p| p[3] as u32).sum();
            if alpha == 1020 {
                for c in 0..3 {
                    o[c] = ((p[0][c] as u32 + p[1][c] as u32 + p[2][c] as u32 + p[3][c] as u32 + 2) / 4) as u8;
                }
                o[3] = 255;
            } else if alpha > 0 {
                for c in 0..3 {
                    let sum: u32 = p.iter().map(|p| p[c] as u32 * p[3] as u32).sum();
                    o[c] = ((sum + alpha / 2) / alpha) as u8;
                }
                o[3] = ((alpha + 2) / 4) as u8;
            }
        }
    });
    out
}

/// Resamples an image with alpha: area average or bilinear interpolation.
pub fn resize_surface(s: &Surface, nw: usize, nh: usize) -> Surface {
    let (nw, nh) = (nw.max(1), nh.max(1));
    if (nw, nh) == (s.w as usize, s.h as usize) {
        return s.clone_surface();
    }
    let (w, h) = (s.w as usize, s.h as usize);
    let alpha = Plane::from_fn(w, h, |x, y| s.data[(y * w + x) * 4 + 3] as f32);
    let opaque = alpha.data.iter().all(|a| *a == 255.0);
    let color: [Plane; 3] = std::array::from_fn(|c| {
        Plane::from_fn(w, h, |x, y| {
            let i = (y * w + x) * 4;
            if opaque { s.data[i + c] as f32 } else { s.data[i + c] as f32 * alpha.at(x, y) / 255.0 }
        })
        .resized(nw, nh)
    });
    let alpha = alpha.resized(nw, nh);
    let mut out = Surface::blank(nw as u32, nh as u32);
    out.data.par_chunks_mut(nw * 4).enumerate().for_each(|(y, row)| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let a = if opaque { 255.0 } else { alpha.at(x, y) };
            if a > 0.0 {
                for c in 0..3 {
                    o[c] = round_u8(color[c].at(x, y) * 255.0 / a);
                }
                o[3] = round_u8(a);
            }
        }
    });
    out
}

/// The size that fits into a square of `max` pixels. The function never makes an image larger.
pub fn fit(w: usize, h: usize, max: usize) -> (usize, usize) {
    let long = w.max(h).max(1);
    if long <= max {
        return (w, h);
    }
    let side = |v: usize| ((v as f64 * max as f64 / long as f64).round() as usize).max(1);
    (side(w), side(h))
}

// ---------------------------------------------------------------------------------------------
// Guided filter (He, Sun and Tang 2010)
// ---------------------------------------------------------------------------------------------

/// Smooths `p` and keeps the edges of the gray guide. `eps` is a variance in the units of the guide.
pub fn guided_filter(guide: &Plane, p: &Plane, r: usize, eps: f32) -> Plane {
    let mi = guide.box_mean(r);
    let mp = p.box_mean(r);
    let cov = guide.zip(p, |a, b| a * b).box_mean(r);
    let var = guide.zip(guide, |a, b| a * b).box_mean(r);
    let mut a = vec![0.0f32; guide.data.len()];
    let mut b = vec![0.0f32; guide.data.len()];
    a.par_iter_mut().zip(b.par_iter_mut()).enumerate().with_min_len(4096).for_each(|(i, (a, b))| {
        let v = (var.data[i] - mi.data[i] * mi.data[i]).max(0.0);
        *a = (cov.data[i] - mi.data[i] * mp.data[i]) / (v + eps);
        *b = mp.data[i] - *a * mi.data[i];
    });
    let a = Plane { w: guide.w, h: guide.h, data: a }.box_mean(r);
    let b = Plane { w: guide.w, h: guide.h, data: b }.box_mean(r);
    let mut out = vec![0.0f32; guide.data.len()];
    out.par_iter_mut().enumerate().with_min_len(4096).for_each(|(i, o)| *o = a.data[i] * guide.data[i] + b.data[i]);
    Plane { w: guide.w, h: guide.h, data: out }
}

/// Smooths `p` and keeps the edges of the color guide.
pub fn guided_filter_rgb(guide: &[Plane; 3], p: &Plane, r: usize, eps: f32) -> Plane {
    let n = p.data.len();
    let m: [Plane; 3] = std::array::from_fn(|c| guide[c].box_mean(r));
    let mp = p.box_mean(r);
    let mip: [Plane; 3] = std::array::from_fn(|c| guide[c].zip(p, |a, b| a * b).box_mean(r));
    let pairs = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];
    let mii: [Plane; 6] = std::array::from_fn(|k| guide[pairs[k].0].zip(&guide[pairs[k].1], |a, b| a * b).box_mean(r));
    let mut coef = vec![[0.0f32; 4]; n];
    coef.par_iter_mut().enumerate().with_min_len(1024).for_each(|(i, o)| {
        let mean = [m[0].data[i], m[1].data[i], m[2].data[i]];
        let s: [f32; 6] = std::array::from_fn(|k| {
            let (a, b) = pairs[k];
            mii[k].data[i] - mean[a] * mean[b] + if a == b { eps } else { 0.0 }
        });
        let c: [f32; 3] = std::array::from_fn(|k| mip[k].data[i] - mean[k] * mp.data[i]);
        let a = mul_sym(&invert_sym(&s), c);
        *o = [a[0], a[1], a[2], mp.data[i] - dot(a, mean)];
    });
    let q: [Plane; 4] = std::array::from_fn(|k| Plane { w: p.w, h: p.h, data: coef.iter().map(|c| c[k]).collect() }.box_mean(r));
    let mut out = vec![0.0f32; n];
    out.par_iter_mut().enumerate().with_min_len(4096).for_each(|(i, o)| {
        *o = q[0].data[i] * guide[0].data[i] + q[1].data[i] * guide[1].data[i] + q[2].data[i] * guide[2].data[i] + q[3].data[i];
    });
    Plane { w: p.w, h: p.h, data: out }
}

pub fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = sub(a, b);
    dot(d, d)
}

/// The inverse of a symmetric 3 x 3 matrix in the order xx, xy, xz, yy, yz, zz.
pub fn invert_sym(s: &[f32; 6]) -> [f32; 6] {
    let [a, b, c, d, e, f] = s.map(|v| v as f64);
    let (m0, m1, m2) = (d * f - e * e, c * e - b * f, b * e - c * d);
    let det = a * m0 + b * m1 + c * m2;
    let k = if det.abs() < 1e-30 { 0.0 } else { 1.0 / det };
    [m0 * k, m1 * k, m2 * k, (a * f - c * c) * k, (b * c - a * e) * k, (a * d - b * b) * k].map(|v| v as f32)
}

pub fn det_sym(s: &[f32; 6]) -> f64 {
    let [a, b, c, d, e, f] = s.map(|v| v as f64);
    a * (d * f - e * e) + b * (c * e - b * f) + c * (b * e - c * d)
}

pub fn mul_sym(s: &[f32; 6], v: [f32; 3]) -> [f32; 3] {
    [
        s[0] * v[0] + s[1] * v[1] + s[2] * v[2],
        s[1] * v[0] + s[3] * v[1] + s[4] * v[2],
        s[2] * v[0] + s[4] * v[1] + s[5] * v[2],
    ]
}

// ---------------------------------------------------------------------------------------------
// Regions
// ---------------------------------------------------------------------------------------------

/// The Euclidean distance of each pixel to the nearest pixel where `inside` is true
/// (Felzenszwalb and Huttenlocher 2012). A true pixel has the distance 0. If no pixel is true,
/// the distance is larger than the image.
pub fn distance_to(inside: &[bool], w: usize, h: usize) -> Plane {
    let far = (w + h) as f32 * 2.0;
    let mut dx = vec![0.0f32; w * h];
    dx.par_chunks_mut(w.max(1)).zip(inside.par_chunks(w.max(1))).for_each(|(out, src)| {
        let mut d = far;
        for (o, s) in out.iter_mut().zip(src) {
            d = if *s { 0.0 } else { (d + 1.0).min(far) };
            *o = d;
        }
        d = far;
        for (o, s) in out.iter_mut().zip(src).rev() {
            d = if *s { 0.0 } else { (d + 1.0).min(far) };
            *o = o.min(d);
        }
        out.iter_mut().for_each(|v| *v *= *v);
    });
    let mut t = Plane { w, h, data: dx }.transposed();
    t.data.par_chunks_mut(h.max(1)).for_each_init(
        || (vec![0.0f32; h], vec![0usize; h], vec![0.0f32; h + 1]),
        |(f, v, z), line| {
            f.copy_from_slice(line);
            let mut k = 0;
            v[0] = 0;
            z[0] = f32::NEG_INFINITY;
            z[1] = f32::INFINITY;
            // The position where the parabolas of two samples cross.
            let cross = |q: usize, p: usize| ((f[q] - f[p]) / (q - p) as f32 + (q + p) as f32) * 0.5;
            for q in 1..f.len() {
                let mut s = cross(q, v[k]);
                while s <= z[k] {
                    k -= 1;
                    s = cross(q, v[k]);
                }
                k += 1;
                v[k] = q;
                z[k] = s;
                z[k + 1] = f32::INFINITY;
            }
            k = 0;
            for (q, o) in line.iter_mut().enumerate() {
                while z[k + 1] < q as f32 {
                    k += 1;
                }
                let d = q as f32 - v[k] as f32;
                *o = (d * d + f[v[k]]).sqrt();
            }
        },
    );
    t.transposed()
}

/// The distance to the border of a region: positive inside and negative outside. The border lies
/// between two pixels, so the smallest absolute value is 0.5.
pub fn signed_distance(inside: &[bool], w: usize, h: usize) -> Plane {
    let outside: Vec<bool> = inside.iter().map(|v| !v).collect();
    let (to_out, to_in) = rayon::join(|| distance_to(&outside, w, h), || distance_to(inside, w, h));
    to_out.zip(&to_in, |a, b| if a > 0.0 { a - 0.5 } else { 0.5 - b })
}

/// Connected regions of equal value. `labels` gives the region of each pixel.
pub struct Regions {
    pub labels: Vec<u32>,
    /// The number of pixels of each region.
    pub sizes: Vec<u32>,
    /// The first pixel of each region in reading order.
    pub first: Vec<u32>,
}

/// Finds the regions of 4-connected pixels that have the same value.
pub fn regions<T: PartialEq + Sync>(v: &[T], w: usize, h: usize) -> Regions {
    let mut parent: Vec<u32> = (0..v.len() as u32).collect();
    fn root(p: &mut [u32], mut i: u32) -> u32 {
        while p[i as usize] != i {
            p[i as usize] = p[p[i as usize] as usize];
            i = p[i as usize];
        }
        i
    }
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if x > 0 && v[i] == v[i - 1] {
                let r = root(&mut parent, i as u32 - 1);
                parent[i] = r;
            }
            if y > 0 && v[i] == v[i - w] {
                let (a, b) = (root(&mut parent, i as u32), root(&mut parent, (i - w) as u32));
                // The smaller index is the root, so the labels follow the reading order.
                parent[a.max(b) as usize] = a.min(b);
            }
        }
    }
    let mut labels = vec![0u32; v.len()];
    let (mut sizes, mut first) = (Vec::new(), Vec::new());
    for i in 0..v.len() {
        let r = root(&mut parent, i as u32) as usize;
        if r == i {
            labels[i] = sizes.len() as u32;
            sizes.push(0);
            first.push(i as u32);
        } else {
            labels[i] = labels[r];
        }
        sizes[labels[i] as usize] += 1;
    }
    Regions { labels, sizes, first }
}

/// Changes the value of each region that is smaller than `min_size`: small islands disappear and
/// small holes close. `keep` can protect a pixel, and then its region stays.
pub fn remove_small(mask: &mut [bool], w: usize, h: usize, min_size: u32, keep: impl Fn(usize) -> bool) {
    let r = regions(mask, w, h);
    let mut small: Vec<bool> = r.sizes.iter().map(|s| *s < min_size).collect();
    for (i, l) in r.labels.iter().enumerate() {
        if small[*l as usize] && keep(i) {
            small[*l as usize] = false;
        }
    }
    if small.iter().any(|s| *s) {
        for (m, l) in mask.iter_mut().zip(&r.labels) {
            *m ^= small[*l as usize];
        }
    }
}

/// A rectangle of pixels: `x0..x1` and `y0..y1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area2 {
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
}

impl Area2 {
    pub fn w(&self) -> usize {
        self.x1 - self.x0
    }

    pub fn h(&self) -> usize {
        self.y1 - self.y0
    }

    /// The rectangle with a margin on all sides, inside an image of `w` x `h` pixels.
    pub fn grown(&self, by: usize, w: usize, h: usize) -> Area2 {
        Area2 { x0: self.x0.saturating_sub(by), y0: self.y0.saturating_sub(by), x1: (self.x1 + by).min(w), y1: (self.y1 + by).min(h) }
    }

    pub fn union(&self, o: &Area2) -> Area2 {
        Area2 { x0: self.x0.min(o.x0), y0: self.y0.min(o.y0), x1: self.x1.max(o.x1), y1: self.y1.max(o.y1) }
    }
}

/// The smallest rectangle that contains all pixels where `f` is true.
pub fn bounds(w: usize, h: usize, f: impl Fn(usize) -> bool + Sync) -> Option<Area2> {
    let rows: Vec<Option<(usize, usize)>> = (0..h)
        .into_par_iter()
        .map(|y| {
            let a = (0..w).find(|x| f(y * w + x))?;
            let b = (0..w).rev().find(|x| f(y * w + x))?;
            Some((a, b + 1))
        })
        .collect();
    let y0 = rows.iter().position(Option::is_some)?;
    let y1 = rows.iter().rposition(Option::is_some)? + 1;
    let (x0, x1) = rows.iter().flatten().fold((usize::MAX, 0), |(a, b), r| (a.min(r.0), b.max(r.1)));
    Some(Area2 { x0, y0, x1, y1 })
}

/// A number generator with a fixed sequence for each seed (SplitMix64).
#[derive(Clone, Debug)]
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number from 0 up to and without 1.
    pub fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    /// A whole number below `n`.
    pub fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 32) * n as u64 >> 32) as usize
    }

    /// A number with the normal distribution.
    pub fn normal(&mut self) -> f32 {
        let u = 1.0 - self.unit();
        (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * self.unit()).cos()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_mean_equals_the_direct_sum() {
        let mut rng = Rng(7);
        let p = Plane { w: 37, h: 91, data: (0..37 * 91).map(|_| rng.unit() * 255.0).collect() };
        for r in [1, 3, 20, 60] {
            let fast = p.box_mean(r);
            for (x, y) in [(0, 0), (36, 90), (5, 33), (18, 64), (30, 1)] {
                let (mut s, mut n) = (0.0f64, 0);
                for yy in y.max(r) - r..=(y + r).min(90) {
                    for xx in x.max(r) - r..=(x + r).min(36) {
                        s += p.at(xx, yy) as f64;
                        n += 1;
                    }
                }
                assert!((fast.at(x, y) as f64 - s / n as f64).abs() < 0.01, "r {r} at {x},{y}");
            }
        }
    }

    #[test]
    fn the_distance_transform_is_exact() {
        let (w, h) = (41, 29);
        let mut rng = Rng(3);
        let inside: Vec<bool> = (0..w * h).map(|_| rng.unit() < 0.02).collect();
        let d = distance_to(&inside, w, h);
        for y in 0..h {
            for x in 0..w {
                let mut best = f32::INFINITY;
                for i in (0..w * h).filter(|i| inside[*i]) {
                    best = best.min(((i % w) as f32 - x as f32).hypot((i / w) as f32 - y as f32));
                }
                assert!((d.at(x, y) - best).abs() < 1e-3, "{x},{y}: {} and {best}", d.at(x, y));
            }
        }
        assert!(distance_to(&vec![false; 12], 4, 3).data.iter().all(|v| *v > 7.0));
        let s = signed_distance(&[false, false, true, true, true], 5, 1);
        assert_eq!(s.data, [-1.5, -0.5, 0.5, 1.5, 2.5]);
    }

    #[test]
    fn resampling_keeps_the_mean_and_a_linear_ramp() {
        let ramp = Plane::from_fn(64, 48, |x, y| x as f32 * 2.0 + y as f32);
        let small = ramp.resized(16, 12);
        assert!((small.mean() - ramp.mean()).abs() < 1e-3);
        assert!((small.at(3, 5) - ((3.0 * 4.0 + 1.5) * 2.0 + 5.0 * 4.0 + 1.5)).abs() < 1e-3);
        let large = ramp.resized(128, 96);
        assert!((large.at(65, 40) - ((65.5 / 2.0 - 0.5) * 2.0 + 40.5 / 2.0 - 0.5)).abs() < 1e-3);
        assert_eq!(Plane::new(1, 1, 5.0).resized(3, 2).data, [5.0; 6]);
        assert!((ramp.resized(23, 17).mean() - ramp.mean()).abs() < 0.02);
    }

    #[test]
    fn lab_conversion_has_known_values_and_an_inverse() {
        let red = lab([255, 0, 0]);
        for (v, want) in red.iter().zip([53.24, 80.09, 67.20]) {
            assert!((v - want).abs() < 0.15, "{red:?}");
        }
        assert!(dist2(lab([255, 255, 255]), [100.0, 0.0, 0.0]) < 0.01);
        for c in [[0, 0, 0], [12, 200, 90], [255, 255, 255], [90, 90, 91], [3, 1, 250]] {
            let back = lab_to_srgb8(lab(c));
            assert!((0..3).all(|i| back[i].abs_diff(c[i]) <= 1), "{c:?} {back:?}");
        }
    }

    #[test]
    fn regions_and_small_islands() {
        let art = ["##..#", "#...#", "..#..", "#...#"];
        let mut m: Vec<bool> = art.iter().flat_map(|r| r.bytes().map(|b| b == b'#')).collect();
        let r = regions(&m, 5, 4);
        let sizes = |v: bool| {
            let mut s: Vec<u32> = r.first.iter().zip(&r.sizes).filter(|(i, _)| m[**i as usize] == v).map(|(_, s)| *s).collect();
            s.sort();
            s
        };
        assert_eq!(sizes(true), [1, 1, 1, 2, 3]);
        remove_small(&mut m, 5, 4, 3, |i| i == 4);
        assert_eq!(m.iter().filter(|v| **v).count(), 5, "the protected region with the corner stays");
        assert_eq!(bounds(5, 4, |i| m[i]), Some(Area2 { x0: 0, y0: 0, x1: 5, y1: 2 }));
        assert_eq!(bounds(5, 4, |_| false), None);
    }

    #[test]
    fn the_guided_filter_keeps_an_edge_and_removes_noise() {
        let mut rng = Rng(1);
        let clean = Plane::from_fn(64, 64, |x, _| if x < 32 { 60.0 } else { 180.0 });
        let noisy = Plane { w: 64, h: 64, data: clean.data.iter().map(|v| v + rng.normal() * 8.0).collect() };
        let out = guided_filter(&noisy, &noisy, 5, 400.0);
        let err = |p: &Plane| (p.zip(&clean, |a, b| (a - b) * (a - b)).mean()).sqrt();
        assert!(err(&out) < 0.5 * err(&noisy), "{} {}", err(&out), err(&noisy));
        let rgb = [noisy.clone(), noisy.clone(), noisy.clone()];
        let out = guided_filter_rgb(&rgb, &noisy, 5, 400.0);
        assert!(err(&out) < 0.5 * err(&noisy));
    }

    #[test]
    fn symmetric_inverse() {
        let s = [4.0, 1.0, 0.5, 3.0, -0.2, 2.0];
        let v = mul_sym(&s, mul_sym(&invert_sym(&s), [1.0, 2.0, 3.0]));
        assert!(dist2(v, [1.0, 2.0, 3.0]) < 1e-8);
        assert_eq!(invert_sym(&[0.0; 6]), [0.0; 6]);
    }

    #[test]
    fn half_size_weights_colors_with_alpha() {
        let mut s = Surface::blank(3, 2);
        s.set_pixel(0, 0, crate::rt_core::color::Rgba8::new(200, 100, 50, 255));
        s.set_pixel(2, 0, crate::rt_core::color::Rgba8::new(10, 20, 30, 255));
        s.set_pixel(2, 1, crate::rt_core::color::Rgba8::new(30, 40, 50, 255));
        let h = half(&s);
        assert_eq!((h.w, h.h), (2, 1));
        let p = h.get_pixel(0, 0);
        assert_eq!((p.r, p.g, p.b, p.a), (200, 100, 50, 64));
        assert_eq!(h.get_pixel(1, 0).r, 20);
        let r = resize_surface(&s, 1, 1).get_pixel(0, 0);
        assert!(r.a > 100 && r.r > 60);
    }
}
