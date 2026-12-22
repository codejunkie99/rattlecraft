//! Resampling of images to a new size.
//!
//! One separable engine resizes byte images, floating point images and masks:
//! - The kernel becomes wider when the image becomes smaller. So fine patterns become gray and
//!   not moiré.
//! - The weights of each result pixel have the sum 1. So a constant image stays constant.
//! - Colors are multiplied by alpha before they are mixed. So the color of transparent pixels
//!   does not appear at the edges.
//! - The centre of the result agrees with the centre of the source. So an image does not move.

use std::sync::{Arc, OnceLock};

use rayon::prelude::*;

use super::upscale;
use crate::rt_core::color::PixelFormat;
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::deep::DeepBuffer;

/// The interpolation method.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Method {
    /// Bicubic sharper for a reduction, bicubic smoother for an enlargement, bicubic for a turn.
    #[default]
    Automatic,
    /// Copies the nearest pixel. Hard edges, no new colors.
    Nearest,
    Bilinear,
    /// Catmull-Rom cubic.
    Bicubic,
    /// Bicubic with a sharpening of the result. For reductions.
    BicubicSharper,
    /// A softer cubic without ringing. For enlargements.
    BicubicSmoother,
    /// The cubic of Mitchell and Netravali with B = C = 1/3.
    Mitchell,
    Lanczos3,
    /// The mean of the covered source area.
    Area,
    /// An enlargement that follows the edges. A reduction is the same as bicubic sharper.
    PreserveDetails,
}

impl Method {
    /// The names for parameters. The order agrees with [`Method::ALL`].
    pub const NAMES: &'static [&'static str] =
        &["automatic", "nearest", "bilinear", "bicubic", "bicubicSharper", "bicubicSmoother", "mitchell", "lanczos3", "area", "preserveDetails"];
    pub const ALL: [Method; 10] = [
        Method::Automatic,
        Method::Nearest,
        Method::Bilinear,
        Method::Bicubic,
        Method::BicubicSharper,
        Method::BicubicSmoother,
        Method::Mitchell,
        Method::Lanczos3,
        Method::Area,
        Method::PreserveDetails,
    ];

    pub fn name(self) -> &'static str {
        Self::NAMES[Self::ALL.iter().position(|m| *m == self).unwrap_or(0)]
    }

    pub fn parse(name: &str) -> Option<Method> {
        Self::NAMES.iter().position(|n| n.eq_ignore_ascii_case(name)).map(|i| Self::ALL[i])
    }

    /// Replaces [`Method::Automatic`] with the method for a scale factor.
    pub fn resolve(self, scale: f64) -> Method {
        match self {
            Method::Automatic if scale < 1.0 - 1e-6 => Method::BicubicSharper,
            Method::Automatic if scale > 1.0 + 1e-6 => Method::BicubicSmoother,
            Method::Automatic => Method::Bicubic,
            m => m,
        }
    }

    pub(super) fn kernel(self) -> Kernel {
        match self {
            Method::Nearest | Method::Area | Method::Bilinear => Kernel::Triangle,
            Method::Bicubic | Method::Automatic => Kernel::Cubic { b: 0.0, c: 0.5 },
            Method::BicubicSharper | Method::PreserveDetails => Kernel::Sharp,
            Method::BicubicSmoother => Kernel::Cubic { b: 2.0 / 3.0, c: 1.0 / 6.0 },
            Method::Mitchell => Kernel::Cubic { b: 1.0 / 3.0, c: 1.0 / 3.0 },
            Method::Lanczos3 => Kernel::Lanczos3,
        }
    }
}

/// How to compute new pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub method: Method,
    /// Mix the colors as light and not as encoded values. The function reads the values as sRGB.
    pub linear: bool,
    /// Noise reduction in percent before an enlargement with [`Method::PreserveDetails`].
    pub noise: f32,
}

impl Options {
    pub fn new(method: Method) -> Self {
        Self { method, linear: false, noise: 0.0 }
    }
}

impl Default for Options {
    fn default() -> Self {
        Self::new(Method::Automatic)
    }
}

/// The shape of a filter. All cubics here have B + 2C = 1, which keeps a linear ramp linear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kernel {
    Triangle,
    Cubic {
        b: f64,
        c: f64,
    },
    /// Catmull-Rom, and then a sharpening with the neighbours at a distance of one pixel.
    Sharp,
    Lanczos3,
}

/// The strength of the sharpening in [`Kernel::Sharp`].
const SHARPEN: f64 = 0.2;

impl Kernel {
    /// The distance from the centre at which the kernel becomes zero.
    pub fn support(self) -> f64 {
        match self {
            Kernel::Triangle => 1.0,
            Kernel::Cubic { .. } => 2.0,
            Kernel::Sharp | Kernel::Lanczos3 => 3.0,
        }
    }

    pub fn eval(self, x: f64) -> f64 {
        let x = x.abs();
        match self {
            Kernel::Triangle => (1.0 - x).max(0.0),
            Kernel::Cubic { b, c } => {
                if x < 1.0 {
                    (((12.0 - 9.0 * b - 6.0 * c) * x - 18.0 + 12.0 * b + 6.0 * c) * x * x + 6.0 - 2.0 * b) / 6.0
                } else if x < 2.0 {
                    (((-b - 6.0 * c) * x + 6.0 * b + 30.0 * c) * x * x - (12.0 * b + 48.0 * c) * x + 8.0 * b + 24.0 * c) / 6.0
                } else {
                    0.0
                }
            }
            Kernel::Sharp => {
                let k = Kernel::Cubic { b: 0.0, c: 0.5 };
                (1.0 + SHARPEN) * k.eval(x) - 0.5 * SHARPEN * (k.eval(x - 1.0) + k.eval(x + 1.0))
            }
            Kernel::Lanczos3 => {
                if x == 0.0 {
                    1.0
                } else if x < 3.0 {
                    let p = std::f64::consts::PI * x;
                    3.0 * p.sin() * (p / 3.0).sin() / (p * p)
                } else {
                    0.0
                }
            }
        }
    }
}

/// An image that the engine reads. All values are floating point numbers, and colors are
/// multiplied by alpha.
pub(super) trait Source: Sync {
    type Elem: Copy + Send + Sync + Default;
    /// Elements for each pixel in the result.
    const N: usize;
    /// The value of a full channel.
    const UNIT: f32;
    /// Factors that convert a pixel to one brightness value from 0 to 255, for edge decisions.
    const LUMA: [f32; 4];

    fn size(&self) -> (usize, usize);

    /// The color and the alpha of one pixel.
    fn at(&self, x: usize, y: usize) -> [f32; 4];

    fn row(&self, y: usize, out: &mut [[f32; 4]]) {
        for (x, o) in out.iter_mut().enumerate() {
            *o = self.at(x, y);
        }
    }

    /// Converts a computed pixel to the format of the result.
    fn store(&self, p: &[f32; 4], out: &mut [Self::Elem]);
}

/// A source with direct access to its elements, for exact copies.
pub(super) trait Image: Source {
    fn raw(&self) -> &[Self::Elem];

    /// The value of a pixel that has no source.
    fn blank(&self) -> Self::Elem {
        Self::Elem::default()
    }
}

/// Conversion between sRGB values and light, for bytes.
struct Curves {
    decode: [f32; 256],
    encode: Vec<u8>,
}

fn curves() -> &'static Curves {
    static CURVES: OnceLock<Curves> = OnceLock::new();
    CURVES.get_or_init(|| Curves {
        decode: std::array::from_fn(|i| (srgb_to_linear(i as f64 / 255.0) * 255.0) as f32),
        encode: (0..=65535u32).map(|i| (linear_to_srgb(i as f64 / 65535.0) * 255.0 + 0.5) as u8).collect(),
    })
}

fn srgb_to_linear(v: f64) -> f64 {
    let a = v.abs();
    let l = if a <= 0.040_45 { a / 12.92 } else { ((a + 0.055) / 1.055).powf(2.4) };
    l.copysign(v)
}

fn linear_to_srgb(v: f64) -> f64 {
    let a = v.abs();
    let e = if a <= 0.003_130_8 { a * 12.92 } else { 1.055 * a.powf(1.0 / 2.4) - 0.055 };
    e.copysign(v)
}

pub(super) struct Bytes<'a> {
    s: &'a Surface,
    curves: Option<&'static Curves>,
}

impl<'a> Bytes<'a> {
    pub fn new(s: &'a Surface, linear: bool) -> Result<Self, String> {
        if s.data.len() < s.w as usize * s.h as usize * 4 {
            return Err("The pixel data of the image is not complete".into());
        }
        Ok(Self { s, curves: linear.then(curves) })
    }
}

impl Source for Bytes<'_> {
    type Elem = u8;
    const N: usize = 4;
    const UNIT: f32 = 255.0;
    const LUMA: [f32; 4] = [0.299, 0.587, 0.114, 0.5];

    fn size(&self) -> (usize, usize) {
        (self.s.w as usize, self.s.h as usize)
    }

    #[inline]
    fn at(&self, x: usize, y: usize) -> [f32; 4] {
        let i = (y * self.s.w as usize + x) * 4;
        let p = &self.s.data[i..i + 4];
        let a = p[3] as f32;
        let k = a * (1.0 / 255.0);
        match self.curves {
            None => [p[0] as f32 * k, p[1] as f32 * k, p[2] as f32 * k, a],
            Some(c) => [c.decode[p[0] as usize] * k, c.decode[p[1] as usize] * k, c.decode[p[2] as usize] * k, a],
        }
    }

    fn row(&self, y: usize, out: &mut [[f32; 4]]) {
        let w = self.s.w as usize;
        let row = &self.s.data[y * w * 4..(y + 1) * w * 4];
        if self.curves.is_some() {
            for (x, o) in out.iter_mut().enumerate() {
                *o = self.at(x, y);
            }
            return;
        }
        for (o, p) in out.iter_mut().zip(row.chunks_exact(4)) {
            let v = [p[0] as f32, p[1] as f32, p[2] as f32, p[3] as f32];
            let k = v[3] * (1.0 / 255.0);
            *o = [v[0] * k, v[1] * k, v[2] * k, v[3]];
        }
    }

    #[inline]
    fn store(&self, p: &[f32; 4], out: &mut [u8]) {
        // The conversion to `u8` limits the value to 0..=255.
        let a = (p[3] + 0.5) as u8;
        if a == 0 {
            out.fill(0);
            return;
        }
        let k = 255.0 / p[3];
        match self.curves {
            None => {
                out[0] = (p[0] * k + 0.5) as u8;
                out[1] = (p[1] * k + 0.5) as u8;
                out[2] = (p[2] * k + 0.5) as u8;
            }
            Some(c) => {
                for i in 0..3 {
                    out[i] = c.encode[((p[i] * k * 257.0 + 0.5) as usize).min(65535)];
                }
            }
        }
        out[3] = a;
    }
}

impl Image for Bytes<'_> {
    fn raw(&self) -> &[u8] {
        &self.s.data
    }
}

pub(super) struct Floats<'a> {
    w: usize,
    h: usize,
    data: &'a [f32],
    linear: bool,
    /// The result stays in the range of the source, so ringing makes no new extreme values.
    lo: f32,
    hi: f32,
}

impl<'a> Floats<'a> {
    pub fn new(w: u32, h: u32, data: &'a [f32], linear: bool) -> Result<Self, String> {
        let (w, h) = (w as usize, h as usize);
        if w == 0 || h == 0 || data.len() < w * h * 4 {
            return Err("The pixel data of the image is not complete".into());
        }
        let (lo, hi) = data
            .par_chunks(1 << 16)
            .map(|c| c.iter().filter(|v| v.is_finite()).fold((0.0f32, 1.0f32), |r, v| (r.0.min(*v), r.1.max(*v))))
            .reduce(|| (0.0, 1.0), |a, b| (a.0.min(b.0), a.1.max(b.1)));
        Ok(Self { w, h, data, linear, lo, hi })
    }
}

impl Source for Floats<'_> {
    type Elem = f32;
    const N: usize = 4;
    const UNIT: f32 = 1.0;
    const LUMA: [f32; 4] = [0.299 * 255.0, 0.587 * 255.0, 0.114 * 255.0, 0.5 * 255.0];

    fn size(&self) -> (usize, usize) {
        (self.w, self.h)
    }

    #[inline]
    fn at(&self, x: usize, y: usize) -> [f32; 4] {
        let i = (y * self.w + x) * 4;
        let p = &self.data[i..i + 4];
        let read = |v: f32| if v.is_finite() { v } else { 0.0 };
        let a = read(p[3]).clamp(0.0, 1.0);
        let c = |v: f32| if self.linear { srgb_to_linear(read(v) as f64) as f32 } else { read(v) };
        [c(p[0]) * a, c(p[1]) * a, c(p[2]) * a, a]
    }

    #[inline]
    fn store(&self, p: &[f32; 4], out: &mut [f32]) {
        if p[3] <= 1e-6 {
            out.fill(0.0);
            return;
        }
        for i in 0..3 {
            let v = p[i] / p[3];
            let v = if self.linear { linear_to_srgb(v as f64) as f32 } else { v };
            out[i] = v.clamp(self.lo, self.hi);
        }
        out[3] = p[3].min(1.0);
    }
}

impl Image for Floats<'_> {
    fn raw(&self) -> &[f32] {
        self.data
    }
}

/// A mask. The alpha channel holds the coverage, and `outside` fills the part without a source.
pub(super) struct Gray<'a> {
    m: &'a Mask8,
    outside: u8,
}

impl<'a> Gray<'a> {
    pub fn new(m: &'a Mask8, outside: u8) -> Result<Self, String> {
        if m.data.len() < m.w as usize * m.h as usize {
            return Err("The data of the mask is not complete".into());
        }
        Ok(Self { m, outside })
    }
}

impl Source for Gray<'_> {
    type Elem = u8;
    const N: usize = 1;
    const UNIT: f32 = 255.0;
    const LUMA: [f32; 4] = [1.0, 0.0, 0.0, 0.0];

    fn size(&self) -> (usize, usize) {
        (self.m.w as usize, self.m.h as usize)
    }

    #[inline]
    fn at(&self, x: usize, y: usize) -> [f32; 4] {
        [self.m.data[y * self.m.w as usize + x] as f32, 0.0, 0.0, 1.0]
    }

    #[inline]
    fn store(&self, p: &[f32; 4], out: &mut [u8]) {
        out[0] = (p[0] + self.outside as f32 * (1.0 - p[3]).max(0.0) + 0.5) as u8;
    }
}

impl Image for Gray<'_> {
    fn raw(&self) -> &[u8] {
        &self.m.data
    }

    fn blank(&self) -> u8 {
        self.outside
    }
}

/// The weights of one image axis.
pub(super) struct Axis {
    /// The position of the first result pixel.
    pub origin: i64,
    start: Vec<u32>,
    len: Vec<u32>,
    weights: Vec<f32>,
    /// The number of weights that each result pixel can have.
    stride: usize,
    /// The part of each result pixel that the image covers.
    cover: Vec<f32>,
}

/// Removes a rounding error from a position near a pixel border.
pub(super) fn snap(v: f64) -> f64 {
    if (v - v.round()).abs() < 1e-6 { v.round() } else { v }
}

impl Axis {
    pub fn len(&self) -> usize {
        self.start.len()
    }

    /// `n` source pixels fill the range `a..b` of the result. The result keeps only the pixels in
    /// `window`. `doublings` is the number of steps in which the source was enlarged before.
    /// `None` means that no pixel is in the window.
    pub fn new(n: usize, a: f64, b: f64, window: (i64, i64), method: Method, doublings: u32) -> Option<Axis> {
        let (a, b) = (snap(a), snap(b));
        if n == 0 || !(b > a) {
            return None;
        }
        let (first, last) = if method == Method::Nearest { (a.round(), b.round().max(a.round() + 1.0)) } else { (a.floor(), b.ceil()) };
        let (first, last) = ((first as i64).max(window.0), (last as i64).min(window.1));
        if first >= last {
            return None;
        }
        let count = (last - first) as usize;
        let per = n as f64 / (b - a);
        let cover = (first..last)
            .map(|o| if method == Method::Nearest { 1.0 } else { (b.min(o as f64 + 1.0) - a.max(o as f64)).clamp(0.0, 1.0) as f32 })
            .collect();
        let mut axis =
            Axis { origin: first, start: Vec::with_capacity(count), len: Vec::with_capacity(count), weights: Vec::new(), stride: 1, cover };
        let one = |c: f64, n: usize| (c.max(0.0) as usize).min(n - 1) as u32;
        if method == Method::Nearest || (per == 1.0 && a == a.round() && doublings == 0) {
            for o in first..last {
                axis.start.push(one((o as f64 + 0.5 - a) * per, n));
                axis.len.push(1);
                axis.weights.push(1.0);
            }
            return Some(axis);
        }
        if method == Method::Area {
            axis.stride = per.ceil() as usize + 2;
            axis.weights = vec![0.0; count * axis.stride];
            for (i, o) in (first..last).enumerate() {
                let lo = ((o as f64).max(a) - a) * per;
                let hi = ((o as f64 + 1.0).min(b) - a) * per;
                let s = one(lo, n) as usize;
                let e = (hi.ceil() as usize).clamp(s + 1, n).min(s + axis.stride);
                for p in s..e {
                    axis.weights[i * axis.stride + p - s] = (hi.min(p as f64 + 1.0) - lo.max(p as f64)).max(0.0) as f32;
                }
                axis.finish(i, s, e - s, lo, n);
            }
            return Some(axis);
        }
        // After `k` doublings the pixel `j` of the source is the pixel `j * 2^k`.
        let zoom = (1u64 << doublings) as f64;
        let n = n << doublings;
        let kernel = method.kernel();
        let filter = (per * zoom).max(1.0);
        let support = kernel.support() * filter;
        axis.stride = support.ceil() as usize * 2 + 1;
        axis.weights = vec![0.0; count * axis.stride];
        for (i, o) in (first..last).enumerate() {
            let c = (o as f64 + 0.5 - a) * per * zoom - (zoom - 1.0) * 0.5;
            let s = ((c - support + 0.5).max(0.0) as usize).min(n - 1);
            let e = ((c + support + 0.5).max(0.0) as usize).clamp(s + 1, n).min(s + axis.stride);
            for p in s..e {
                axis.weights[i * axis.stride + p - s] = kernel.eval((p as f64 + 0.5 - c) / filter) as f32;
            }
            axis.finish(i, s, e - s, c, n);
        }
        Some(axis)
    }

    /// Gives the weights of the result pixel `i` the sum 1.
    fn finish(&mut self, i: usize, start: usize, len: usize, centre: f64, n: usize) {
        let w = &mut self.weights[i * self.stride..][..len];
        let sum: f64 = w.iter().map(|v| *v as f64).sum();
        if sum.abs() > 1e-4 {
            w.iter_mut().for_each(|v| *v = (*v as f64 / sum) as f32);
        } else {
            // The centre is outside of the image and the weights cancel. Use the nearest pixel.
            let nearest = (centre.max(0.0) as usize).min(n - 1).clamp(start, start + len - 1);
            w.fill(0.0);
            w[nearest - start] = 1.0;
        }
        self.start.push(start as u32);
        self.len.push(len as u32);
    }

    /// The first source pixel and the weights of the result pixel `i`.
    fn at(&self, i: usize) -> (usize, &[f32]) {
        (self.start[i] as usize, &self.weights[i * self.stride..][..self.len[i] as usize])
    }

    /// The source pixels that the result pixels `first..last` use.
    fn used(&self, first: usize, last: usize) -> (usize, usize) {
        let end = self.start[last - 1] as usize + self.len[last - 1] as usize;
        (self.start[first] as usize, end)
    }

    fn filter_row(&self, line: &[[f32; 4]], out: &mut [[f32; 4]]) {
        for (i, o) in out.iter_mut().enumerate() {
            let (s, weights) = self.at(i);
            let mut sum = [0.0f32; 4];
            for (p, &w) in line[s..s + weights.len()].iter().zip(weights) {
                for c in 0..4 {
                    sum[c] += w * p[c];
                }
            }
            *o = sum.map(|v| v * self.cover[i]);
        }
    }
}

/// Computes the result rows from `first` on into `out`.
fn run_band<S: Source>(src: &S, x: &Axis, y: &Axis, first: usize, out: &mut [S::Elem]) {
    let width = x.len();
    let mut line = vec![[0.0f32; 4]; src.size().0];
    // The ring keeps the source rows that the current result row needs, with the new width.
    let slots = y.stride;
    let mut ring = vec![[0.0f32; 4]; slots * width];
    let mut sum = vec![[0.0f32; 4]; width];
    let mut next = 0usize;
    for (r, out_row) in out.chunks_mut(width * S::N).enumerate() {
        let (start, weights) = y.at(first + r);
        next = next.max(start);
        while next < start + weights.len() {
            src.row(next, &mut line);
            x.filter_row(&line, &mut ring[next % slots * width..][..width]);
            next += 1;
        }
        sum.fill([0.0; 4]);
        for (k, &w) in weights.iter().enumerate() {
            let w = w * y.cover[first + r];
            for (s, p) in sum.iter_mut().zip(&ring[(start + k) % slots * width..][..width]) {
                for c in 0..4 {
                    s[c] += w * p[c];
                }
            }
        }
        for (p, o) in sum.iter().zip(out_row.chunks_exact_mut(S::N)) {
            src.store(p, o);
        }
    }
}

/// Resizes `src` to the pixels of the two axes.
pub(super) fn run<S: Source>(src: &S, x: &Axis, y: &Axis) -> Vec<S::Elem> {
    let row = x.len() * S::N;
    let mut out = vec![S::Elem::default(); row * y.len()];
    // Each row depends only on the source, so the size of the bands does not change the result.
    let band = (y.len() / (rayon::current_num_threads() * 4)).clamp(4, 64);
    out.par_chunks_mut(row * band).enumerate().for_each(|(b, rows)| run_band(src, x, y, b * band, rows));
    out
}

/// Resizes `src` and follows the edges. `x` and `y` read an image that is `2^doublings` times
/// larger. Each band enlarges only the source rows that it needs.
pub(super) fn run_details<S: Source>(src: &S, x: &Axis, y: &Axis, doublings: u32, noise: f32) -> Vec<S::Elem> {
    let row = x.len() * S::N;
    let mut out = vec![S::Elem::default(); row * y.len()];
    let band = (y.len() / (rayon::current_num_threads() * 2)).clamp(16, 256);
    out.par_chunks_mut(row * band).enumerate().for_each(|(b, rows)| {
        let first = b * band;
        let (s, e) = y.used(first, first + rows.len() / row);
        let large = upscale::Enlarged::new(src, s, e, doublings, noise);
        run_band(&large, x, y, first, rows);
    });
    out
}

/// Checks the size of a new image.
pub fn check_size(w: u32, h: u32) -> Result<(), String> {
    if (1..=MAX_DIM).contains(&w) && (1..=MAX_DIM).contains(&h) {
        Ok(())
    } else {
        Err(format!("The size {w} x {h} is not possible. Each side must have 1 to {MAX_DIM} pixels"))
    }
}

/// Resizes the complete source to `w` x `h` pixels.
fn resize<S: Source>(src: &S, w: u32, h: u32, o: &Options) -> Result<Vec<S::Elem>, String> {
    check_size(w, h)?;
    let (sw, sh) = src.size();
    let (fx, fy) = (w as f64 / sw as f64, h as f64 / sh as f64);
    let method = o.method.resolve((fx * fy).sqrt());
    let k = if method == Method::PreserveDetails { upscale::doublings(fx.min(fy)) } else { 0 };
    let axis = |n: usize, out: u32| Axis::new(n, 0.0, out as f64, (0, out as i64), method, k).ok_or_else(|| "The image has no pixels".to_string());
    let (x, y) = (axis(sw, w)?, axis(sh, h)?);
    Ok(if k > 0 { run_details(src, &x, &y, k, o.noise) } else { run(src, &x, &y) })
}

/// Makes a surface from data with the correct length.
pub(super) fn surface(w: usize, h: usize, data: Vec<u8>) -> Surface {
    Surface { w: w as u32, h: h as u32, fmt: PixelFormat::rgba8(), data }
}

/// Resizes an image with 8 bits for each channel.
pub fn resize_surface(src: &Surface, w: u32, h: u32, o: &Options) -> Result<Surface, String> {
    Ok(surface(w as usize, h as usize, resize(&Bytes::new(src, o.linear)?, w, h, o)?))
}

/// Resizes an image with floating point channels. Set `linear` only for encoded values, because
/// a 32-bit document already stores light.
pub fn resize_deep(src: &DeepBuffer, w: u32, h: u32, o: &Options) -> Result<DeepBuffer, String> {
    let rgba = resize(&Floats::new(src.w, src.h, &src.rgba, o.linear)?, w, h, o)?;
    Ok(DeepBuffer { w, h, rgba: Arc::new(rgba) })
}

/// Resizes a mask or a channel.
pub fn resize_mask(src: &Mask8, w: u32, h: u32, o: &Options) -> Result<Mask8, String> {
    Ok(Mask8 { w, h, data: resize(&Gray::new(src, 0)?, w, h, o)? })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    /// Pseudo-random bytes that are the same in each run.
    pub(crate) fn noise(n: usize, mut seed: u32) -> Vec<u8> {
        (0..n)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                (seed >> 11) as u8
            })
            .collect()
    }

    fn deep(w: u32, h: u32, f: impl Fn(u32, u32) -> [f32; 4]) -> DeepBuffer {
        let rgba = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).collect();
        DeepBuffer { w, h, rgba: Arc::new(rgba) }
    }

    #[test]
    fn a_constant_image_stays_constant_for_all_methods_and_scales() {
        for c in [Rgba8::new(37, 180, 90, 255), Rgba8::new(255, 1, 128, 77), Rgba8::white()] {
            let src = Surface::new(23, 17, c);
            for method in Method::ALL {
                for (w, h) in [(1, 1), (5, 40), (23, 17), (24, 16), (61, 3), (100, 90)] {
                    for linear in [false, true] {
                        let o = Options { method, linear, noise: 50.0 };
                        let out = resize_surface(&src, w, h, &o).unwrap();
                        assert_eq!((out.w, out.h, out.data.len()), (w, h, (w * h * 4) as usize));
                        assert!(out.data.chunks(4).all(|p| p == [c.r, c.g, c.b, c.a]), "{method:?} {w}x{h} linear {linear}");
                    }
                }
            }
            let mask = resize_mask(&Mask8::new(9, 9, c.r), 31, 4, &Options::new(Method::Lanczos3)).unwrap();
            assert!(mask.data.iter().all(|v| *v == c.r));
        }
    }

    #[test]
    fn a_linear_ramp_stays_linear() {
        // The value at the position `x` is `x / 64`.
        let src = deep(64, 8, |x, _| [(x as f32 + 0.5) / 64.0, 0.5, 0.0, 1.0]);
        for method in Method::ALL.into_iter().filter(|m| !matches!(m, Method::Nearest | Method::Area)) {
            for w in [128u32, 200, 16, 32, 45] {
                let out = resize_deep(&src, w, 8, &Options::new(method)).unwrap();
                let border = (w / 5).max(3);
                for x in border..w - border {
                    let want = (x as f32 + 0.5) / w as f32;
                    let got = out.rgba[(4 * w * 4 + x * 4) as usize];
                    // A cubic is exact for an enlargement. Lanczos 3 has an error of 2 % of one pixel
                    // step, and a reduction samples the kernel, which gives an error too.
                    let limit = if w < 64 {
                        0.06 / 64.0
                    } else if method == Method::Lanczos3 {
                        0.025 / 64.0
                    } else {
                        1e-5
                    };
                    assert!((got - want).abs() < limit, "{method:?} {w}: {got} and not {want} at {x}");
                }
            }
        }
    }

    #[test]
    fn a_fine_checkerboard_becomes_gray_without_moire() {
        let mut src = Surface::new(512, 512, Rgba8::black());
        for y in 0..512 {
            for x in 0..512 {
                if (x + y) % 2 == 0 {
                    src.set_pixel(x, y, Rgba8::white());
                }
            }
        }
        for method in Method::ALL.into_iter().filter(|m| *m != Method::Nearest) {
            for size in [100u32, 171, 200, 37] {
                let out = resize_surface(&src, size, size, &Options::new(method)).unwrap();
                let (lo, hi) = out.data.chunks(4).fold((255, 0), |r, p| (r.0.min(p[0]), r.1.max(p[0])));
                // The mean of 3 x 3 squares of a checkerboard is 4/9 or 5/9, and not 1/2.
                let limit = if method == Method::Area { 15 } else { 7 };
                assert!(lo >= 128 - limit && hi <= 127 + limit, "{method:?} {size}: {lo} to {hi}");
            }
        }
        // The old resampling has no footprint. It shows a strong pattern.
        let old = src.resample_bilinear(171, 171);
        assert!(old.data.chunks(4).any(|p| p[0] > 200) && old.data.chunks(4).any(|p| p[0] < 50));
    }

    #[test]
    fn bicubic_gives_the_known_weights() {
        // An impulse that is enlarged 2 times shows the kernel at the phases 0.25 and 0.75.
        let src = deep(9, 1, |x, _| if x == 4 { [1.0, 1.0, 1.0, 1.0] } else { [0.0, 0.0, 0.0, 1.0] });
        let floats = Floats { w: 9, h: 1, data: &src.rgba, linear: false, lo: -1.0, hi: 2.0 };
        let out = resize(&floats, 18, 1, &Options::new(Method::Bicubic)).unwrap();
        let got: Vec<f32> = (4..14).map(|x| out[x * 4]).collect();
        let want = [0.0, -0.0234375, -0.0703125, 0.2265625, 0.8671875, 0.8671875, 0.2265625, -0.0703125, -0.0234375, 0.0];
        for (g, w) in got.iter().zip(&want) {
            assert!((g - w).abs() < 1e-6, "{got:?}");
        }
        // The value between two pixels is (-1, 9, 9, -1) / 16.
        let k = Method::Bicubic.kernel();
        assert_eq!([1.5, 0.5, -0.5, -1.5].map(|x| k.eval(x) * 16.0), [-1.0, 9.0, 9.0, -1.0]);
    }

    #[test]
    fn a_reduction_by_a_whole_factor_with_area_is_the_mean() {
        let src = surface(12, 8, noise(12 * 8 * 4, 7).chunks(4).flat_map(|p| [p[0], p[1], p[2], 255]).collect());
        let out = resize_surface(&src, 3, 2, &Options::new(Method::Area)).unwrap();
        for y in 0..2 {
            for x in 0..3 {
                let sum: u32 = (0..16).map(|i| src.get_pixel(x * 4 + i % 4, y * 4 + i / 4).r as u32).sum();
                assert!((out.get_pixel(x, y).r as f32 - sum as f32 / 16.0).abs() <= 0.501);
            }
        }
    }

    #[test]
    fn hidden_colors_do_not_appear_at_transparent_edges() {
        let mut src = Surface::new(40, 40, Rgba8::new(255, 0, 0, 0));
        for y in 10..30 {
            for x in 10..30 {
                src.set_pixel(x, y, Rgba8::new(0, 0, 255, 255));
            }
        }
        for method in Method::ALL {
            for size in [13, 40, 97] {
                let out = resize_surface(&src, size, size, &Options::new(method)).unwrap();
                assert!(out.data.chunks(4).all(|p| p[3] == 0 || (p[0] == 0 && p[2] == 255)), "{method:?} {size}");
                assert!(out.data.chunks(4).any(|p| p[3] == 255) && out.data.chunks(4).any(|p| p[3] == 0));
            }
        }
    }

    #[test]
    fn linear_light_keeps_the_brightness_of_a_fine_pattern() {
        let mut src = Surface::new(64, 64, Rgba8::black());
        for i in 0..64 * 64 {
            if (i / 64 + i % 64) % 2 == 0 {
                src.set_pixel(i % 64, i / 64, Rgba8::white());
            }
        }
        let gray = |linear| resize_surface(&src, 8, 8, &Options { method: Method::Area, linear, noise: 0.0 }).unwrap().get_pixel(4, 4).r;
        // 50 % light is the sRGB value 188.
        assert_eq!((gray(false), gray(true)), (128, 188));
    }

    #[test]
    fn the_same_size_gives_the_same_pixels() {
        let src = surface(31, 19, noise(31 * 19 * 4, 3));
        for method in Method::ALL {
            let out = resize_surface(&src, 31, 19, &Options::new(method)).unwrap();
            for (a, b) in src.data.chunks(4).zip(out.data.chunks(4)) {
                assert!(a == b || a[3] == 0 && b[3] == 0, "{method:?}: {a:?} and {b:?}");
            }
        }
    }

    #[test]
    fn floating_point_pixels_keep_values_above_one() {
        let src = deep(16, 16, |x, y| if x == 8 && y == 8 { [50.0, 0.25, -0.5, 1.0] } else { [0.1, 0.25, 0.0, 1.0] });
        let out = resize_deep(&src, 32, 32, &Options::new(Method::Lanczos3)).unwrap();
        let max = out.rgba.iter().fold(0.0f32, |m, v| m.max(*v));
        let min = out.rgba.iter().fold(0.0f32, |m, v| m.min(*v));
        assert!(max > 20.0 && max <= 50.0 && min >= -0.5, "{min} to {max}");
        let bad = deep(4, 4, |x, _| [f32::NAN, f32::INFINITY, x as f32, 1.0]);
        assert!(resize_deep(&bad, 9, 9, &Options::new(Method::Bicubic)).unwrap().rgba.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn invalid_sizes_give_an_error() {
        let src = Surface::new(4, 4, Rgba8::white());
        for (w, h) in [(0, 4), (4, 0), (16385, 4), (u32::MAX, u32::MAX)] {
            assert!(resize_surface(&src, w, h, &Options::default()).is_err());
        }
        let broken = Surface { data: vec![0; 10], ..src.clone() };
        assert!(resize_surface(&broken, 2, 2, &Options::default()).is_err());
        // Extreme but valid proportions.
        let long = resize_surface(&src, 16384, 1, &Options::new(Method::Lanczos3)).unwrap();
        assert!(long.data.iter().all(|v| *v == 255));
        assert!(resize_surface(&long, 1, 5, &Options::new(Method::PreserveDetails)).unwrap().data.iter().all(|v| *v == 255));
    }

    #[test]
    fn the_result_does_not_depend_on_the_number_of_threads() {
        let src = surface(210, 170, noise(210 * 170 * 4, 11));
        let run = |threads: usize, method, w, h| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            pool.install(|| resize_surface(&src, w, h, &Options { method, linear: false, noise: 20.0 }).unwrap().data)
        };
        for (method, w, h) in [(Method::Lanczos3, 77, 60), (Method::PreserveDetails, 500, 431)] {
            assert_eq!(run(1, method, w, h), run(5, method, w, h));
        }
    }

    #[test]
    fn method_names_are_complete() {
        for m in Method::ALL {
            assert_eq!(Method::parse(m.name()), Some(m));
        }
        assert_eq!(Method::parse("LANCZOS3"), Some(Method::Lanczos3));
        assert_eq!(Method::parse("x"), None);
    }
}
