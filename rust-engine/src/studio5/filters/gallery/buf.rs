//! Float images, and the blur and resampling that the gallery filters share.
//!
//! A filter works on an [`Img`]: straight RGB from 0 to 1, with the alpha in the fourth value.
//! Each function fills its result row by row in parallel. A pixel depends only on the input,
//! so the result does not depend on the number of threads.

use std::sync::LazyLock;

use rayon::prelude::*;

use crate::rt_core::color::PixelFormat;
use crate::rt_core::raster::Surface;

/// A value that a blur or a resampling step can average.
pub trait Px: Copy + Default + Send + Sync {
    fn add(self, b: Self) -> Self;
    fn mul(self, k: f32) -> Self;
}

impl Px for f32 {
    #[inline(always)]
    fn add(self, b: f32) -> f32 {
        self + b
    }

    #[inline(always)]
    fn mul(self, k: f32) -> f32 {
        self * k
    }
}

impl Px for [f32; 4] {
    #[inline(always)]
    fn add(self, b: Self) -> Self {
        [self[0] + b[0], self[1] + b[1], self[2] + b[2], self[3] + b[3]]
    }

    #[inline(always)]
    fn mul(self, k: f32) -> Self {
        [self[0] * k, self[1] * k, self[2] * k, self[3] * k]
    }
}

/// A two-dimensional buffer. `w` and `h` are at least 1.
#[derive(Clone, Debug, PartialEq)]
pub struct Buf<T> {
    pub w: usize,
    pub h: usize,
    pub v: Vec<T>,
}

pub type Plane = Buf<f32>;
pub type Img = Buf<[f32; 4]>;

impl<T: Copy + Default + Send + Sync> Buf<T> {
    pub fn from_fn(w: usize, h: usize, f: impl Fn(usize, usize) -> T + Sync) -> Self {
        let mut v = vec![T::default(); w * h];
        v.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, p) in row.iter_mut().enumerate() {
                *p = f(x, y);
            }
        });
        Buf { w, h, v }
    }

    #[inline(always)]
    pub fn row(&self, y: usize) -> &[T] {
        &self.v[y * self.w..(y + 1) * self.w]
    }

    #[inline(always)]
    pub fn get(&self, x: usize, y: usize) -> T {
        self.v[y * self.w + x]
    }

    /// The pixel at `(x, y)`. A position outside the image gives the nearest edge pixel.
    #[inline(always)]
    pub fn at(&self, x: i32, y: i32) -> T {
        let x = x.clamp(0, self.w as i32 - 1) as usize;
        let y = y.clamp(0, self.h as i32 - 1) as usize;
        self.v[y * self.w + x]
    }

    pub fn map<U: Copy + Default + Send + Sync>(&self, f: impl Fn(T) -> U + Sync) -> Buf<U> {
        let mut v = vec![U::default(); self.v.len()];
        v.par_chunks_mut(self.w).zip(self.v.par_chunks(self.w)).for_each(|(o, a)| {
            for (o, a) in o.iter_mut().zip(a) {
                *o = f(*a);
            }
        });
        Buf { w: self.w, h: self.h, v }
    }

    /// Combines two buffers of the same size.
    pub fn zip<U, R>(&self, b: &Buf<U>, f: impl Fn(T, U) -> R + Sync) -> Buf<R>
    where
        U: Copy + Send + Sync,
        R: Copy + Default + Send + Sync,
    {
        let mut v = vec![R::default(); self.v.len()];
        v.par_chunks_mut(self.w).zip(self.v.par_chunks(self.w)).zip(b.v.par_chunks(self.w)).for_each(|((o, a), b)| {
            for ((o, a), b) in o.iter_mut().zip(a).zip(b) {
                *o = f(*a, *b);
            }
        });
        Buf { w: self.w, h: self.h, v }
    }

    /// Changes each pixel in place. `f` gets the position and the old value.
    pub fn update(&mut self, f: impl Fn(usize, usize, T) -> T + Sync) {
        self.v.par_chunks_mut(self.w).enumerate().for_each(|(y, row)| {
            for (x, p) in row.iter_mut().enumerate() {
                *p = f(x, y, *p);
            }
        });
    }
}

impl<T: Px> Buf<T> {
    /// Bilinear sample. A whole number is the center of a pixel. The edge pixels repeat.
    #[inline(always)]
    pub fn sample(&self, x: f32, y: f32) -> T {
        let x = x.clamp(0.0, (self.w - 1) as f32);
        let y = y.clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let x1 = (x0 + 1).min(self.w - 1);
        let y1 = (y0 + 1).min(self.h - 1);
        let (r0, r1) = (y0 * self.w, y1 * self.w);
        let top = self.v[r0 + x0].mul(1.0 - fx).add(self.v[r0 + x1].mul(fx));
        let bottom = self.v[r1 + x0].mul(1.0 - fx).add(self.v[r1 + x1].mul(fx));
        top.mul(1.0 - fy).add(bottom.mul(fy))
    }
}

// ---------------------------------------------------------------------------
// Surface to float image and back
// ---------------------------------------------------------------------------

/// Reads a surface. Transparent pixels get the color of the nearest visible pixels, so that
/// their hidden color cannot reach the result of a blur or of a displacement.
pub fn load(s: &Surface) -> Img {
    let (w, h) = (s.w as usize, s.h as usize);
    let mut img = Img { w, h, v: vec![[0.0; 4]; w * h] };
    let k = 1.0 / 255.0;
    img.v.par_chunks_mut(w).zip(s.data.par_chunks(w * 4)).for_each(|(o, i)| {
        for (o, p) in o.iter_mut().zip(i.chunks_exact(4)) {
            *o = [p[0] as f32 * k, p[1] as f32 * k, p[2] as f32 * k, p[3] as f32 * k];
        }
    });
    if s.data.par_chunks(w * 4).any(|r| r.chunks_exact(4).any(|p| (p[3] as f32) * k * SOLID < 1.0)) {
        fill_transparent(&mut img);
    }
    img
}

/// A pixel with an alpha of `1 / SOLID` or more keeps its own color completely.
const SOLID: f32 = 8.0;

/// Fills from a pyramid: each level has half the size, and the fourth value is the confidence
/// of the color. The way back up replaces the unknown part with the color of the coarser level.
fn fill_transparent(img: &mut Img) {
    let mut levels = vec![img.map(|p| {
        let k = (p[3] * SOLID).min(1.0);
        [p[0] * k, p[1] * k, p[2] * k, k]
    })];
    while let Some(last) = levels.last().filter(|l| l.w > 1 || l.h > 1) {
        let next = shrink(last, 2).map(|p| if p[3] > 0.0 { p.mul((p[3] * 4.0).min(1.0) / p[3]) } else { [0.0; 4] });
        levels.push(next);
    }
    let Some(top) = levels.pop() else { return };
    if top.v[0][3] <= 0.0 {
        return;
    }
    let mut full = top.map(|p| p.mul(1.0 / p[3].max(1e-9)));
    while let Some(fine) = levels.pop() {
        full = Img::from_fn(fine.w, fine.h, |x, y| {
            let p = fine.get(x, y);
            if p[3] >= 1.0 {
                return p;
            }
            p.add(full.sample(x as f32 * 0.5 - 0.25, y as f32 * 0.5 - 0.25).mul(1.0 - p[3]))
        });
    }
    img.v.par_iter_mut().zip(full.v.par_iter()).for_each(|(p, f)| *p = [f[0], f[1], f[2], p[3]]);
}

#[inline(always)]
fn byte(v: f32) -> u8 {
    // The cast saturates: negative values and NaN give 0, large values give 255.
    (v * 255.0 + 0.5) as u8
}

/// Writes the colors with the alpha of `src`. A pixel with alpha 0 keeps all its bytes.
pub fn store(img: &Img, src: &Surface) -> Surface {
    let mut data = vec![0u8; src.data.len()];
    data.par_chunks_mut(img.w * 4).zip(img.v.par_chunks(img.w)).zip(src.data.par_chunks(img.w * 4)).for_each(|((o, i), s)| {
        for ((o, p), s) in o.chunks_exact_mut(4).zip(i).zip(s.chunks_exact(4)) {
            if s[3] == 0 {
                o.copy_from_slice(s);
            } else {
                o.copy_from_slice(&[byte(p[0]), byte(p[1]), byte(p[2]), s[3]]);
            }
        }
    });
    Surface { w: src.w, h: src.h, fmt: PixelFormat::rgba8(), data }
}

/// Writes the colors with the alpha of the image, for a filter that moves pixels.
pub fn store_moved(img: &Img) -> Surface {
    let mut data = vec![0u8; img.v.len() * 4];
    data.par_chunks_mut(img.w * 4).zip(img.v.par_chunks(img.w)).for_each(|(o, i)| {
        for (o, p) in o.chunks_exact_mut(4).zip(i) {
            let a = byte(p[3]);
            if a > 0 {
                o.copy_from_slice(&[byte(p[0]), byte(p[1]), byte(p[2]), a]);
            }
        }
    });
    Surface { w: img.w as u32, h: img.h as u32, fmt: PixelFormat::rgba8(), data }
}

// ---------------------------------------------------------------------------
// Color helpers
// ---------------------------------------------------------------------------

#[inline(always)]
pub fn lum(p: [f32; 4]) -> f32 {
    p[0] * 0.299 + p[1] * 0.587 + p[2] * 0.114
}

pub fn luma(img: &Img) -> Plane {
    img.map(lum)
}

#[inline(always)]
pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Mixes the colors of two pixels and keeps the alpha of `a`.
#[inline(always)]
pub fn mix3(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t), a[3]]
}

/// Applies `f` to red, green and blue.
#[inline(always)]
pub fn rgb(p: [f32; 4], f: impl Fn(f32) -> f32) -> [f32; 4] {
    [f(p[0]), f(p[1]), f(p[2]), p[3]]
}

/// Changes the saturation around the luminance. `k` = 1 keeps the color.
#[inline(always)]
pub fn saturate(p: [f32; 4], k: f32) -> [f32; 4] {
    let l = lum(p);
    rgb(p, |c| l + (c - l) * k)
}

#[inline(always)]
pub fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// An S-curve around `mid`. `k` = 0 keeps the value, a larger value adds contrast.
#[inline(always)]
pub fn contrast(x: f32, mid: f32, k: f32) -> f32 {
    ((x - mid) * (1.0 + k) + mid).clamp(0.0, 1.0)
}

const LUT: usize = 1024;

static TO_LINEAR: LazyLock<[f32; LUT + 2]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let c = i as f32 / LUT as f32;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    })
});

/// The table index is the square root of the value, because the curve is steep near black.
static TO_SRGB: LazyLock<[f32; LUT + 2]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let c = (i as f32 / LUT as f32).powi(2);
        if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
    })
});

#[inline(always)]
fn lookup(t: &[f32; LUT + 2], x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0) * LUT as f32;
    let i = (x as usize).min(LUT);
    t[i] + (t[i + 1] - t[i]) * (x - i as f32)
}

/// sRGB to linear light, for effects that add light.
pub fn to_linear(img: &Img) -> Img {
    let t = &*TO_LINEAR;
    img.map(|p| rgb(p, |c| lookup(t, c)))
}

pub fn to_srgb(img: &Img) -> Img {
    let t = &*TO_SRGB;
    img.map(|p| rgb(p, |c| lookup(t, c.max(0.0).sqrt())))
}

/// sRGB to OKLab. Distances in this space agree with the visible color difference.
#[inline]
pub fn oklab(p: [f32; 4]) -> [f32; 3] {
    let t = &*TO_LINEAR;
    let (r, g, b) = (lookup(t, p[0]), lookup(t, p[1]), lookup(t, p[2]));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

// ---------------------------------------------------------------------------
// Blur and scale
// ---------------------------------------------------------------------------

/// Gaussian blur with constant time for each pixel. A large `sigma` runs on a reduced image.
/// The enlargement uses cubic B-splines, so the result has no visible grid even in a relief.
pub fn blur<T: Px>(src: &Buf<T>, sigma: f32) -> Buf<T> {
    if !(sigma > 0.15) {
        return src.clone();
    }
    let f = blur_factor(sigma);
    if f == 1 {
        return convolve(src, &kernel(sigma));
    }
    enlarge(&convolve(&reduce(src, f), &kernel(reduced_sigma(sigma, f))), src.w, src.h, f)
}

/// The reduction for a blur. The reduced image still has a sigma of more than 2 pixels.
pub fn blur_factor(sigma: f32) -> usize {
    let mut f = 1;
    while sigma / f as f32 > 4.0 && f < 64 {
        f *= 2;
    }
    f
}

/// The remaining sigma on the reduced image. The tent filter of the reduction has the variance
/// `f^2 / 6`, and the cubic B-spline of the enlargement has the variance `f^2 / 3`.
pub fn reduced_sigma(sigma: f32, f: usize) -> f32 {
    ((sigma / f as f32).powi(2) - 0.5).max(0.05).sqrt()
}

/// Reduces the size by a whole factor with a tent filter that is `2 * f` pixels wide. In
/// contrast to the mean of a block, this filter keeps the position of small details.
fn reduce<T: Px>(src: &Buf<T>, f: usize) -> Buf<T> {
    let (w, h) = (src.w.div_ceil(f), src.h.div_ceil(f));
    // The offsets run from the first pixel below the tent. The center lies between two pixels.
    let tent: Vec<f32> = (0..2 * f).map(|i| (1.0 - (i as f32 + 0.5 - f as f32).abs() / f as f32) / f as f32).collect();
    let first = |i: usize| (i * f) as isize - (f / 2) as isize;
    let mut mid = vec![T::default(); w * src.h];
    mid.par_chunks_mut(w).zip(src.v.par_chunks(src.w)).for_each(|(out, row)| {
        for (i, o) in out.iter_mut().enumerate() {
            let x = first(i);
            *o = if x >= 0 && x as usize + 2 * f <= src.w {
                tent.iter().zip(&row[x as usize..]).fold(T::default(), |s, (k, p)| s.add(p.mul(*k)))
            } else {
                tent.iter().enumerate().fold(T::default(), |s, (j, k)| s.add(row[(x + j as isize).clamp(0, src.w as isize - 1) as usize].mul(*k)))
            };
        }
    });
    let mut v = vec![T::default(); w * h];
    v.par_chunks_mut(w).enumerate().for_each(|(i, out)| {
        for (j, k) in tent.iter().enumerate() {
            let y = (first(i) + j as isize).clamp(0, src.h as isize - 1) as usize;
            for (o, p) in out.iter_mut().zip(&mid[y * w..(y + 1) * w]) {
                *o = o.add(p.mul(*k));
            }
        }
    });
    Buf { w, h, v }
}

/// One half of a symmetric Gaussian kernel: the center weight and then one side.
pub fn kernel(sigma: f32) -> Vec<f32> {
    // A caller can scale a radius by a preview factor. The limit keeps the kernel small.
    let sigma = sigma.clamp(0.05, 64.0);
    let r = (sigma * 3.0).ceil() as usize;
    let mut k: Vec<f32> = (0..=r).map(|i| (-0.5 * (i as f32 / sigma).powi(2)).exp()).collect();
    let sum = k[0] + 2.0 * k[1..].iter().sum::<f32>();
    k.iter_mut().for_each(|v| *v /= sum);
    k
}

/// Separable convolution with a symmetric kernel. The edge pixels repeat.
pub fn convolve<T: Px>(src: &Buf<T>, k: &[f32]) -> Buf<T> {
    let (w, h, r) = (src.w, src.h, k.len() - 1);
    let mut mid = vec![T::default(); w * h];
    if w == 1 {
        mid.copy_from_slice(&src.v);
    } else {
        mid.par_chunks_mut(w).zip(src.v.par_chunks(w)).for_each_init(Vec::new, |pad: &mut Vec<T>, (out, row)| {
            pad.clear();
            pad.resize(r, row[0]);
            pad.extend_from_slice(row);
            pad.resize(w + 2 * r, row[w - 1]);
            for (o, p) in out.iter_mut().zip(&pad[r..]) {
                *o = p.mul(k[0]);
            }
            for i in 1..=r {
                for ((o, a), b) in out.iter_mut().zip(&pad[r - i..]).zip(&pad[r + i..]) {
                    *o = o.add(a.add(*b).mul(k[i]));
                }
            }
        });
    }
    if h == 1 {
        return Buf { w, h, v: mid };
    }
    let mut v = vec![T::default(); w * h];
    v.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
        let line = |i: isize| {
            let y = (y as isize + i).clamp(0, h as isize - 1) as usize;
            &mid[y * w..(y + 1) * w]
        };
        for (o, p) in out.iter_mut().zip(line(0)) {
            *o = p.mul(k[0]);
        }
        for i in 1..=r {
            for ((o, a), b) in out.iter_mut().zip(line(-(i as isize))).zip(line(i as isize)) {
                *o = o.add(a.add(*b).mul(k[i]));
            }
        }
    });
    Buf { w, h, v }
}

/// Reduces the size by a whole factor. Each result pixel is the mean of `f` x `f` pixels.
pub fn shrink<T: Px>(src: &Buf<T>, f: usize) -> Buf<T> {
    if f <= 1 {
        return src.clone();
    }
    let (w, h) = (src.w.div_ceil(f), src.h.div_ceil(f));
    let k = 1.0 / (f * f) as f32;
    let mut v = vec![T::default(); w * h];
    v.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
        for j in 0..f {
            let row = src.row((y * f + j).min(src.h - 1));
            for (o, cells) in out.iter_mut().zip(row.chunks(f)) {
                let mut s = cells.iter().fold(T::default(), |s, p| s.add(*p));
                // The last cell can be partly outside the image. The edge pixel fills it.
                if cells.len() < f {
                    s = s.add(row[src.w - 1].mul((f - cells.len()) as f32));
                }
                *o = o.add(s);
            }
        }
        out.iter_mut().for_each(|o| *o = o.mul(k));
    });
    Buf { w, h, v }
}

/// For each target pixel: the index of the first of four source pixels, and the weights of a
/// cubic B-spline.
fn spline_taps(n: usize, f: usize) -> Vec<(isize, [f32; 4])> {
    (0..n)
        .map(|x| {
            let u = (x as f32 + 0.5) / f as f32 - 0.5;
            let i = u.floor();
            let t = u - i;
            let s = 1.0 - t;
            let w = [
                s * s * s / 6.0,
                (3.0 * t * t * t - 6.0 * t * t + 4.0) / 6.0,
                (3.0 * s * s * s - 6.0 * s * s + 4.0) / 6.0,
                t * t * t / 6.0,
            ];
            (i as isize - 1, w)
        })
        .collect()
}

/// Enlarges an image that [`shrink`] reduced by `f` to `w` x `h`, with cubic B-splines.
pub fn enlarge<T: Px>(src: &Buf<T>, w: usize, h: usize, f: usize) -> Buf<T> {
    let (tx, ty) = (spline_taps(w, f), spline_taps(h, f));
    let clamp = |i: isize, n: usize| i.clamp(0, n as isize - 1) as usize;
    let mut wide = vec![T::default(); w * src.h];
    wide.par_chunks_mut(w).zip(src.v.par_chunks(src.w)).for_each(|(out, row)| {
        for (o, (i, k)) in out.iter_mut().zip(&tx) {
            *o = (0..4).fold(T::default(), |s, j| s.add(row[clamp(i + j as isize, src.w)].mul(k[j])));
        }
    });
    let mut v = vec![T::default(); w * h];
    v.par_chunks_mut(w).zip(ty.par_iter()).for_each(|(out, (i, k))| {
        let r: [&[T]; 4] = std::array::from_fn(|j| {
            let y = clamp(i + j as isize, src.h);
            &wide[y * w..(y + 1) * w]
        });
        for (x, o) in out.iter_mut().enumerate() {
            *o = r[0][x].mul(k[0]).add(r[1][x].mul(k[1])).add(r[2][x].mul(k[2]).add(r[3][x].mul(k[3])));
        }
    });
    Buf { w, h, v }
}

/// Averages along a straight line of `2 * half` pixels in the direction `dir` (image
/// coordinates, unit length). `soft` = 0 gives all samples the same weight, `soft` = 1 fades
/// the weight to zero at the ends.
pub fn smear<T: Px>(src: &Buf<T>, dir: (f32, f32), half: f32, soft: f32) -> Buf<T> {
    let steep = dir.1.abs() > dir.0.abs();
    let (major, minor) = if steep { (dir.1, dir.0) } else { (dir.0, dir.1) };
    // The line moves one pixel along its long axis for each step, so a sample needs only two
    // pixels. The limit stops a very long line from a scaled parameter.
    let n = (half.clamp(0.0, 512.0) * major.abs()).round() as isize;
    if n == 0 {
        return src.clone();
    }
    let slope = minor / major;
    let taps: Vec<(isize, isize, f32, f32)> = (-n..=n)
        .map(|i| {
            let t = i as f32 / (n as f32 + 0.5);
            let k = mix(1.0, 0.5 + 0.5 * (std::f32::consts::PI * t).cos(), soft);
            let m = i as f32 * slope;
            (i, m.floor() as isize, m - m.floor(), k)
        })
        .collect();
    let total: f32 = taps.iter().map(|t| t.3).sum();
    let (w, h) = (src.w, src.h);
    let mut v = vec![T::default(); w * h];
    v.par_chunks_mut(w).enumerate().for_each(|(y, out)| {
        let mut add = |dx: isize, dy: isize, k: f32| {
            let row = src.row((y as isize + dy).clamp(0, h as isize - 1) as usize);
            // The columns `lo..hi` read inside the image. The others repeat an edge pixel.
            let lo = (-dx).clamp(0, w as isize) as usize;
            let hi = (w as isize - dx).clamp(0, w as isize) as usize;
            if lo < hi {
                for (o, p) in out[lo..hi].iter_mut().zip(&row[(lo as isize + dx) as usize..]) {
                    *o = o.add(p.mul(k));
                }
            }
            for o in &mut out[..lo] {
                *o = o.add(row[0].mul(k));
            }
            for o in &mut out[hi..] {
                *o = o.add(row[w - 1].mul(k));
            }
        };
        for &(a, b, f, k) in &taps {
            let k = k / total;
            for (b, k) in [(b, k * (1.0 - f)), (b + 1, k * f)] {
                if k > 0.0 {
                    if steep { add(b, a, k) } else { add(a, b, k) }
                }
            }
        }
    });
    Buf { w, h, v }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn impulse(n: usize) -> Plane {
        Plane::from_fn(n, n, |x, y| if x == n / 2 && y == n / 2 { 1.0 } else { 0.0 })
    }

    /// Mean and variance along x of a non-negative plane.
    fn spread(p: &Plane) -> (f32, f32, f32) {
        let sum: f32 = p.v.iter().sum();
        let mean = (0..p.v.len()).map(|i| (i % p.w) as f32 * p.v[i]).sum::<f32>() / sum;
        let var = (0..p.v.len()).map(|i| ((i % p.w) as f32 - mean).powi(2) * p.v[i]).sum::<f32>() / sum;
        (sum, mean, var)
    }

    #[test]
    fn the_blur_has_the_requested_width_at_all_scales() {
        for sigma in [0.8f32, 2.0, 3.9, 6.0, 11.0, 24.0] {
            let n = 257;
            let (sum, mean, var) = spread(&blur(&impulse(n), sigma));
            assert!((sum - 1.0).abs() < 0.01, "sigma {sigma}: sum {sum}");
            assert!((mean - (n / 2) as f32).abs() < 0.6, "sigma {sigma}: mean {mean}");
            assert!((var.sqrt() / sigma - 1.0).abs() < 0.05, "sigma {sigma}: measured {}", var.sqrt());
        }
    }

    #[test]
    fn a_flat_image_stays_flat() {
        let p = Plane { w: 37, h: 5, v: vec![0.25; 185] };
        for out in [blur(&p, 1.0), blur(&p, 9.0), smear(&p, (0.6, 0.8), 7.0, 1.0), enlarge(&shrink(&p, 4), 37, 5, 4)] {
            assert!(out.v.iter().all(|v| (v - 0.25).abs() < 1e-5));
        }
    }

    #[test]
    fn a_smear_moves_energy_only_along_its_line() {
        let out = smear(&impulse(41), (std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2), 10.0, 0.0);
        assert!((out.v.iter().sum::<f32>() - 1.0).abs() < 1e-4);
        for y in 0..41i32 {
            for x in 0..41i32 {
                assert!(out.at(x, y) == 0.0 || (x - 20) == -(y - 20), "{x} {y}");
            }
        }
        assert!(out.at(26, 14) > 0.0 && out.at(29, 11) == 0.0);
    }

    #[test]
    fn hidden_colors_do_not_enter_the_image() {
        let mut s = Surface::new(16, 16, Rgba8::new(255, 0, 255, 0));
        for y in 0..16 {
            for x in 0..6 {
                s.set_pixel(x, y, Rgba8::new(10, 200, 30, 255));
            }
        }
        let img = load(&s);
        for p in &img.v {
            assert!((p[0] * 255.0 - 10.0).abs() < 0.5 && (p[1] * 255.0 - 200.0).abs() < 0.5, "{p:?}");
        }
        assert_eq!(store(&img, &s).data, s.data, "the original bytes come back");
    }

    #[test]
    fn linear_light_and_srgb_are_inverse() {
        let img = Img::from_fn(256, 1, |x, _| [x as f32 / 255.0; 4]);
        for (a, b) in img.v.iter().zip(&to_srgb(&to_linear(&img)).v) {
            assert!((a[0] - b[0]).abs() < 0.0008, "{a:?} {b:?}");
        }
        let white = oklab([1.0; 4]);
        assert!((white[0] - 1.0).abs() < 1e-3 && white[1].abs() < 1e-3 && white[2].abs() < 1e-3);
    }
}
