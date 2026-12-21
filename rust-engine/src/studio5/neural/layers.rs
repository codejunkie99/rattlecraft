//! All layers except the convolutions.

use rayon::prelude::*;

use super::padding::{PadMode, Padding, padded_shape};
use super::parallel::for_lines;
use super::tensor::{Shape, Tensor};

/// A function that a layer applies to each value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Activation {
    Relu,
    LeakyRelu {
        slope: f32,
    },
    /// The exact form with the error function.
    Gelu,
    /// The approximation with the hyperbolic tangent.
    GeluTanh,
    Sigmoid,
    /// Also known as Swish.
    Silu,
    Tanh,
    Clip {
        min: f32,
        max: f32,
    },
    /// `value * factor + offset`.
    Scale {
        factor: f32,
        offset: f32,
    },
}

/// The error function. The absolute error is less than 1.3e-7 (Chebyshev fit from "Numerical
/// Recipes", section 6.2).
pub fn erf(x: f64) -> f64 {
    const C: [f64; 10] = [
        -1.265_512_23,
        1.000_023_68,
        0.374_091_96,
        0.096_784_18,
        -0.186_288_06,
        0.278_868_07,
        -1.135_203_98,
        1.488_515_87,
        -0.822_152_23,
        0.170_872_77,
    ];
    let t = 1.0 / (1.0 + 0.5 * x.abs());
    let p = C.iter().rev().fold(0.0, |p, c| p * t + c);
    let tail = t * (p - x * x).exp();
    if x >= 0.0 { 1.0 - tail } else { tail - 1.0 }
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

/// Applies `f` to each value. `work` is the approximate cost of one call.
fn map(mut t: Tensor, work: usize, f: impl Fn(f32) -> f32 + Sync) -> Tensor {
    let line = t.line_len();
    for_lines(t.data_mut(), line, line * work, |_, row| row.iter_mut().for_each(|v| *v = f(*v)));
    t
}

pub fn activate(t: Tensor, a: Activation) -> Tensor {
    use std::f32::consts::FRAC_2_PI;
    match a {
        Activation::Relu => map(t, 1, |v| v.max(0.0)),
        Activation::LeakyRelu { slope } => map(t, 1, |v| if v > 0.0 { v } else { v * slope }),
        Activation::Gelu => map(t, 40, |v| (v as f64 * 0.5 * (1.0 + erf(v as f64 * std::f64::consts::FRAC_1_SQRT_2))) as f32),
        Activation::GeluTanh => map(t, 40, |v| 0.5 * v * (1.0 + (FRAC_2_PI.sqrt() * (v + 0.044_715 * v * v * v)).tanh())),
        Activation::Sigmoid => map(t, 20, sigmoid),
        Activation::Silu => map(t, 20, |v| v * sigmoid(v)),
        Activation::Tanh => map(t, 20, f32::tanh),
        Activation::Clip { min, max } => map(t, 1, |v| v.max(min).min(max)),
        Activation::Scale { factor, offset } => map(t, 1, |v| v * factor + offset),
    }
}

/// `slopes` has one value, or one value for each channel.
pub fn prelu(mut t: Tensor, slopes: &[f32]) -> Tensor {
    let (line, w) = (t.line_len(), t.shape().w);
    for_lines(t.data_mut(), line, line, |_, dst| {
        for (c, row) in dst.chunks_exact_mut(w).enumerate() {
            let slope = if slopes.len() == 1 { slopes[0] } else { slopes[c] };
            row.iter_mut().for_each(|v| *v = if *v > 0.0 { *v } else { *v * slope });
        }
    });
    t
}

/// `value * factor[channel] + offset[channel]`.
pub fn channel_affine(mut t: Tensor, factor: &[f32], offset: &[f32]) -> Tensor {
    let (line, w) = (t.line_len(), t.shape().w);
    for_lines(t.data_mut(), line, line, |_, dst| {
        for (row, (f, o)) in dst.chunks_exact_mut(w).zip(factor.iter().zip(offset)) {
            row.iter_mut().for_each(|v| *v = *v * f + o);
        }
    });
    t
}

/// Softmax over the channels of each pixel.
pub fn softmax(mut t: Tensor) -> Tensor {
    let (line, w) = (t.line_len(), t.shape().w);
    for_lines(t.data_mut(), line, line * 20, |_, dst| {
        let mut top = vec![f32::NEG_INFINITY; w];
        for row in dst.chunks_exact(w) {
            top.iter_mut().zip(row).for_each(|(m, v)| *m = m.max(*v));
        }
        let mut sum = vec![0.0f32; w];
        for row in dst.chunks_exact_mut(w) {
            for ((v, m), s) in row.iter_mut().zip(&top).zip(&mut sum) {
                *v = (*v - m).exp();
                *s += *v;
            }
        }
        for row in dst.chunks_exact_mut(w) {
            row.iter_mut().zip(&sum).for_each(|(v, s)| *v /= s);
        }
    });
    t
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binary {
    Add,
    Sub,
    Mul,
}

/// Each dimension of the two inputs must be equal, or 1 in one input.
pub fn broadcast_shape(a: Shape, b: Shape) -> Result<Shape, String> {
    let mut d = [0; 4];
    for (i, (x, y)) in a.dims().into_iter().zip(b.dims()).enumerate() {
        d[i] = match (x, y) {
            _ if x == y => x,
            (1, _) => y,
            (_, 1) => x,
            _ => return Err(format!("The shapes {a} and {b} do not match")),
        };
    }
    Ok(Shape::new(d[0], d[1], d[2], d[3]))
}

pub fn binary(a: &Tensor, b: &Tensor, op: Binary) -> Result<Tensor, String> {
    let (sa, sb) = (a.shape(), b.shape());
    let shape = broadcast_shape(sa, sb)?;
    let mut out = Tensor::zeros(shape)?;
    let line = out.line_len();
    let place = |s: Shape, n: usize, c: usize, y: usize| (n % s.n, c % s.c, y % s.h);
    for_lines(out.data_mut(), line, line, |i, dst| {
        let (n, y) = (i / shape.h, i % shape.h);
        for (c, row) in dst.chunks_exact_mut(shape.w).enumerate() {
            let (na, ca, ya) = place(sa, n, c, y);
            let (nb, cb, yb) = place(sb, n, c, y);
            let ra = a.row(na, ca, ya);
            let rb = b.row(nb, cb, yb);
            if ra.len() == 1 {
                row.fill(ra[0])
            } else {
                row.copy_from_slice(ra)
            }
            combine(row, rb, op);
        }
    });
    Ok(out)
}

/// The operation without a new tensor. `b` must not have a larger dimension than `a`.
pub fn binary_in_place(mut a: Tensor, b: &Tensor, op: Binary) -> Result<Tensor, String> {
    let (sa, sb) = (a.shape(), b.shape());
    if broadcast_shape(sa, sb)? != sa {
        return binary(&a, b, op);
    }
    let line = a.line_len();
    for_lines(a.data_mut(), line, line, |i, dst| {
        let (n, y) = (i / sa.h, i % sa.h);
        for (c, row) in dst.chunks_exact_mut(sa.w).enumerate() {
            combine(row, b.row(n % sb.n, c % sb.c, y % sb.h), op);
        }
    });
    Ok(a)
}

fn combine(row: &mut [f32], other: &[f32], op: Binary) {
    fn each(row: &mut [f32], other: &[f32], f: impl Fn(f32, f32) -> f32) {
        if let [one] = *other {
            row.iter_mut().for_each(|v| *v = f(*v, one));
        } else {
            row.iter_mut().zip(other).for_each(|(v, o)| *v = f(*v, *o));
        }
    }
    match op {
        Binary::Add => each(row, other, |x, y| x + y),
        Binary::Sub => each(row, other, |x, y| x - y),
        Binary::Mul => each(row, other, |x, y| x * y),
    }
}

pub fn concat_shape(shapes: &[Shape]) -> Result<Shape, String> {
    let first = *shapes.first().ok_or("The layer needs an input")?;
    let mut c = 0usize;
    for s in shapes {
        if (Shape { c: first.c, ..*s }) != first {
            return Err(format!("The shapes {first} and {s} differ in more than the channels"));
        }
        c = c.checked_add(s.c).ok_or("Too many channels")?;
    }
    let shape = Shape { c, ..first };
    shape.count()?;
    Ok(shape)
}

/// Puts the channels of all inputs into one tensor.
pub fn concat(inputs: &[&Tensor]) -> Result<Tensor, String> {
    let shape = concat_shape(&inputs.iter().map(|t| t.shape()).collect::<Vec<_>>())?;
    let mut out = Tensor::zeros(shape)?;
    let line = out.line_len();
    for_lines(out.data_mut(), line, line, |i, dst| {
        let mut rest = dst;
        for t in inputs {
            let n = t.line_len();
            let (part, tail) = rest.split_at_mut(n);
            part.copy_from_slice(&t.data()[i * n..(i + 1) * n]);
            rest = tail;
        }
    });
    Ok(out)
}

pub fn slice_channels_shape(input: Shape, start: usize, count: usize) -> Result<Shape, String> {
    if count == 0 || start.checked_add(count).is_none_or(|end| end > input.c) {
        return Err(format!("The input {input} does not have the channels {start}..{}", start.saturating_add(count)));
    }
    Ok(Shape { c: count, ..input })
}

pub fn slice_channels(t: &Tensor, start: usize, count: usize) -> Result<Tensor, String> {
    let shape = slice_channels_shape(t.shape(), start, count)?;
    let mut data = Vec::with_capacity(shape.count()?);
    for line in t.data().chunks_exact(t.line_len()) {
        data.extend_from_slice(&line[start * shape.w..(start + count) * shape.w]);
    }
    Tensor::from_rows(shape, data)
}

/// One channel for each value: n, c * h * w, 1, 1. The order of the values is c, h, w.
pub fn flatten(t: &Tensor) -> Result<Tensor, String> {
    let s = t.shape();
    Tensor::from_rows(Shape::new(s.n, s.c * s.h * s.w, 1, 1), t.to_nchw())
}

pub fn pixel_shuffle_shape(input: Shape, factor: usize) -> Result<Shape, String> {
    let square = factor.checked_mul(factor).filter(|&v| v > 0).ok_or("The factor must be 1 or more")?;
    if input.c % square != 0 || input.c == 0 {
        return Err(format!("{} channels are not a multiple of {square}", input.c));
    }
    let grow = |v: usize| v.checked_mul(factor).ok_or("The result is too large");
    let shape = Shape::new(input.n, input.c / square, grow(input.h)?, grow(input.w)?);
    shape.count()?;
    Ok(shape)
}

/// Moves groups of `factor * factor` channels into the space between the pixels.
pub fn pixel_shuffle(t: &Tensor, factor: usize) -> Result<Tensor, String> {
    let shape = pixel_shuffle_shape(t.shape(), factor)?;
    let mut out = Tensor::zeros(shape)?;
    let line = out.line_len();
    for_lines(out.data_mut(), line, line, |i, dst| {
        let (n, y) = (i / shape.h, i % shape.h);
        for (c, row) in dst.chunks_exact_mut(shape.w).enumerate() {
            for dx in 0..factor {
                let src = t.row(n, (c * factor + y % factor) * factor + dx, y / factor);
                row.iter_mut().skip(dx).step_by(factor).zip(src).for_each(|(d, v)| *d = *v);
            }
        }
    });
    Ok(out)
}

pub fn pixel_unshuffle_shape(input: Shape, factor: usize) -> Result<Shape, String> {
    let square = factor.checked_mul(factor).filter(|&v| v > 0).ok_or("The factor must be 1 or more")?;
    if input.h % factor != 0 || input.w % factor != 0 {
        return Err(format!("The size {}x{} is not a multiple of {factor}", input.w, input.h));
    }
    let c = input.c.checked_mul(square).ok_or("Too many channels")?;
    Ok(Shape::new(input.n, c, input.h / factor, input.w / factor))
}

/// The inverse of [`pixel_shuffle`].
pub fn pixel_unshuffle(t: &Tensor, factor: usize) -> Result<Tensor, String> {
    let shape = pixel_unshuffle_shape(t.shape(), factor)?;
    let mut out = Tensor::zeros(shape)?;
    let line = out.line_len();
    for_lines(out.data_mut(), line, line, |i, dst| {
        let (n, y) = (i / shape.h, i % shape.h);
        for (c, row) in dst.chunks_exact_mut(shape.w).enumerate() {
            let (channel, place) = (c / (factor * factor), c % (factor * factor));
            let src = t.row(n, channel, y * factor + place / factor);
            row.iter_mut().zip(src.iter().skip(place % factor).step_by(factor)).for_each(|(d, v)| *d = *v);
        }
    });
    Ok(out)
}

/// Normalizes the channels of each pixel to mean 0 and variance 1.
pub fn layer_norm(mut t: Tensor, eps: f32, weight: Option<&[f32]>, bias: Option<&[f32]>) -> Tensor {
    let (line, s) = (t.line_len(), t.shape());
    for_lines(t.data_mut(), line, line * 4, |_, dst| {
        let mut mean = vec![0.0f32; s.w];
        let mut variance = vec![0.0f32; s.w];
        for row in dst.chunks_exact(s.w) {
            mean.iter_mut().zip(row).for_each(|(m, v)| *m += v);
        }
        mean.iter_mut().for_each(|m| *m /= s.c as f32);
        for row in dst.chunks_exact(s.w) {
            for ((q, m), v) in variance.iter_mut().zip(&mean).zip(row) {
                *q += (v - m) * (v - m);
            }
        }
        variance.iter_mut().for_each(|q| *q = 1.0 / (*q / s.c as f32 + eps).sqrt());
        for (c, row) in dst.chunks_exact_mut(s.w).enumerate() {
            let (w, b) = (weight.map_or(1.0, |w| w[c]), bias.map_or(0.0, |b| b[c]));
            for ((v, m), q) in row.iter_mut().zip(&mean).zip(&variance) {
                *v = (*v - m) * q * w + b;
            }
        }
    });
    t
}

/// Normalizes each group of channels over the complete image.
pub fn group_norm(t: Tensor, groups: usize, eps: f32, weight: Option<&[f32]>, bias: Option<&[f32]>) -> Result<Tensor, String> {
    let s = t.shape();
    if groups == 0 || s.c % groups != 0 {
        return Err(format!("{groups} groups do not divide {} channels", s.c));
    }
    let per_group = s.c / groups;
    let count = (per_group * s.h * s.w) as f64;
    // Sums of single rows, added in a fixed order, do not depend on the number of threads.
    let sums = |f: &(dyn Fn(usize, f32) -> f64 + Sync)| -> Vec<f64> {
        let rows: Vec<Vec<f64>> = t
            .data()
            .par_chunks_exact(t.line_len())
            .enumerate()
            .map(|(i, line)| {
                let n = i / s.h;
                let mut out = vec![0.0; groups];
                for (c, row) in line.chunks_exact(s.w).enumerate() {
                    let g = c / per_group;
                    out[g] += row.iter().map(|v| f(n * groups + g, *v)).sum::<f64>();
                }
                out
            })
            .collect();
        let mut total = vec![0.0; s.n * groups];
        for (i, row) in rows.iter().enumerate() {
            for (g, v) in row.iter().enumerate() {
                total[i / s.h * groups + g] += v;
            }
        }
        total
    };
    let mean: Vec<f64> = sums(&|_, v| v as f64).iter().map(|v| v / count).collect();
    let variance: Vec<f64> = sums(&|g, v| (v as f64 - mean[g]).powi(2)).iter().map(|v| v / count).collect();
    let mut t = t;
    let line = t.line_len();
    for_lines(t.data_mut(), line, line, |i, dst| {
        for (c, row) in dst.chunks_exact_mut(s.w).enumerate() {
            let g = i / s.h * groups + c / per_group;
            let (w, b) = (weight.map_or(1.0, |w| w[c]), bias.map_or(0.0, |b| b[c]));
            let factor = (1.0 / (variance[g] + eps as f64).sqrt()) as f32;
            let m = mean[g] as f32;
            row.iter_mut().for_each(|v| *v = (*v - m) * factor * w + b);
        }
    });
    Ok(t)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolKind {
    Max,
    /// `count_padding` divides by the complete window size also at the edges.
    Average {
        count_padding: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolSpec {
    pub kind: PoolKind,
    pub kernel: [usize; 2],
    pub stride: [usize; 2],
    pub padding: Padding,
}

impl PoolSpec {
    pub fn output_shape(&self, input: Shape) -> Result<Shape, String> {
        let max = super::conv::MAX_WINDOW;
        for axis in 0..2 {
            let (k, s) = (self.kernel[axis], self.stride[axis]);
            if k == 0 || s == 0 || k > max || s > max {
                return Err(format!("The window {:?} and the stride {:?} must be between 1 and {max}", self.kernel, self.stride));
            }
            if self.padding[axis] > k / 2 || self.padding[axis + 2] > k / 2 {
                return Err(format!("The padding {:?} is larger than half of the window", self.padding));
            }
        }
        let p = padded_shape(input, self.padding, PadMode::Zeros)?;
        let size = |total: usize, axis: usize| {
            total
                .checked_sub(self.kernel[axis])
                .map(|r| r / self.stride[axis] + 1)
                .ok_or_else(|| format!("The window {:?} is larger than the padded input {p}", self.kernel))
        };
        Ok(Shape { h: size(p.h, 0)?, w: size(p.w, 1)?, ..input })
    }
}

pub fn pool(t: &Tensor, spec: &PoolSpec) -> Result<Tensor, String> {
    let s = t.shape();
    let shape = spec.output_shape(s)?;
    let mut out = Tensor::zeros(shape)?;
    let line = out.line_len();
    let [kh, kw] = spec.kernel;
    // The part of the window that is inside the image.
    let inside = |o: usize, axis: usize, size: usize| {
        let first = o * spec.stride[axis];
        let before = spec.padding[axis];
        first.saturating_sub(before)..(first + spec.kernel[axis]).saturating_sub(before).min(size)
    };
    for_lines(out.data_mut(), line, line * kh * kw, |i, dst| {
        let (n, y) = (i / shape.h, i % shape.h);
        let rows = inside(y, 0, s.h);
        for (c, row) in dst.chunks_exact_mut(shape.w).enumerate() {
            for (x, v) in row.iter_mut().enumerate() {
                let columns = inside(x, 1, s.w);
                let values = rows.clone().flat_map(|sy| t.row(n, c, sy)[columns.clone()].iter().copied());
                *v = match spec.kind {
                    PoolKind::Max => values.fold(f32::NEG_INFINITY, f32::max),
                    PoolKind::Average { count_padding } => {
                        let count = if count_padding { kh * kw } else { rows.len() * columns.len() };
                        values.sum::<f32>() / count.max(1) as f32
                    }
                };
            }
        }
    });
    Ok(out)
}

/// One value for each channel: the average or the largest value of the image.
pub fn global_pool(t: &Tensor, average: bool) -> Result<Tensor, String> {
    let s = t.shape();
    let mut out = Tensor::zeros(Shape { h: 1, w: 1, ..s })?;
    for n in 0..s.n {
        for c in 0..s.c {
            let rows = (0..s.h).map(|y| t.row(n, c, y));
            out.row_mut(n, c, 0)[0] = if average {
                let sum: f64 = rows.map(|r| r.iter().map(|&v| v as f64).sum::<f64>()).sum();
                (sum / (s.h * s.w) as f64) as f32
            } else {
                rows.flatten().copied().fold(f32::NEG_INFINITY, f32::max)
            };
        }
    }
    Ok(out)
}

/// Output size divided by input size, as a fraction. Fractions make the sampling positions
/// exact, so a tile gives the same result as the complete image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ratio {
    pub num: usize,
    pub den: usize,
}

impl Ratio {
    pub const ONE: Self = Self { num: 1, den: 1 };

    /// Finds the fraction for a number such as 2, 0.5 or 1.5.
    pub fn from_f64(v: f64) -> Option<Self> {
        if !(v > 0.0 && v <= 64.0) {
            return None;
        }
        (1..=64).find_map(|den| {
            let num = v * den as f64;
            ((num - num.round()).abs() < 1e-9 && num.round() >= 1.0).then(|| Self { num: num.round() as usize, den }.reduced())
        })
    }

    pub fn reduced(self) -> Self {
        let g = gcd(self.num, self.den).max(1);
        Self { num: self.num / g, den: self.den / g }
    }

    pub fn as_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }

    pub fn apply(self, size: usize) -> Option<usize> {
        size.checked_mul(self.num).map(|v| v / self.den)
    }
}

pub fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ResizeMode {
    Nearest,
    Bilinear,
    /// Cubic convolution. `a` is -0.5 in most image programs and -0.75 in PyTorch.
    Bicubic {
        a: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResizeSpec {
    pub mode: ResizeMode,
    pub scale: [Ratio; 2],
}

/// The source position and the weights of one output position.
type Tap = (i64, [f32; 4]);

impl ResizeSpec {
    pub fn output_shape(&self, input: Shape) -> Result<Shape, String> {
        let size =
            |r: Ratio, n: usize| r.apply(n).filter(|&v| v > 0).ok_or_else(|| format!("The tensor {input} cannot have the scale {}", r.as_f64()));
        let shape = Shape { h: size(self.scale[0], input.h)?, w: size(self.scale[1], input.w)?, ..input };
        shape.count()?;
        Ok(shape)
    }

    /// Pixel centers are at half positions, as in PyTorch without `align_corners`.
    fn taps(&self, axis: usize, count: usize) -> Vec<Tap> {
        let Ratio { num, den } = self.scale[axis];
        let (num, den) = (num as i64, den as i64);
        (0..count as i64)
            .map(|i| {
                let position = (2 * i + 1) * den - num;
                let (first, rest) = (position.div_euclid(2 * num), position.rem_euclid(2 * num));
                let f = rest as f64 / (2 * num) as f64;
                match self.mode {
                    ResizeMode::Nearest => (i * den / num, [1.0, 0.0, 0.0, 0.0]),
                    ResizeMode::Bilinear => (first, [(1.0 - f) as f32, f as f32, 0.0, 0.0]),
                    ResizeMode::Bicubic { a } => {
                        let a = a as f64;
                        let near = |t: f64| ((a + 2.0) * t - (a + 3.0)) * t * t + 1.0;
                        let far = |t: f64| ((a * t - 5.0 * a) * t + 8.0 * a) * t - 4.0 * a;
                        (first - 1, [far(1.0 + f) as f32, near(f) as f32, near(1.0 - f) as f32, far(2.0 - f) as f32])
                    }
                }
            })
            .collect()
    }

    fn tap_count(&self) -> usize {
        match self.mode {
            ResizeMode::Nearest => 1,
            ResizeMode::Bilinear => 2,
            ResizeMode::Bicubic { .. } => 4,
        }
    }

    pub fn scratch_bytes(&self, input: Shape) -> Result<usize, String> {
        Shape { w: self.output_shape(input)?.w, ..input }.bytes()
    }
}

pub fn resize(t: &Tensor, spec: &ResizeSpec) -> Result<Tensor, String> {
    let s = t.shape();
    let shape = spec.output_shape(s)?;
    let k = spec.tap_count();
    let inside = |p: i64, size: usize| p.clamp(0, size as i64 - 1) as usize;
    let columns = spec.taps(1, shape.w);
    let rows = spec.taps(0, shape.h);

    let mut wide = Tensor::zeros(Shape { w: shape.w, ..s })?;
    let line = wide.line_len();
    for_lines(wide.data_mut(), line, line * k, |i, dst| {
        for (c, row) in dst.chunks_exact_mut(shape.w).enumerate() {
            let src = t.row(i / s.h, c, i % s.h);
            for (v, (first, w)) in row.iter_mut().zip(&columns) {
                *v = w[..k].iter().enumerate().map(|(j, w)| src[inside(first + j as i64, s.w)] * w).sum();
            }
        }
    });

    let mut out = Tensor::zeros(shape)?;
    let line = out.line_len();
    for_lines(out.data_mut(), line, line * k, |i, dst| {
        let (n, (first, w)) = (i / shape.h, rows[i % shape.h]);
        for (j, w) in w[..k].iter().enumerate() {
            let y = n * s.h + inside(first + j as i64, s.h);
            let src = &wide.data()[y * line..(y + 1) * line];
            dst.iter_mut().zip(src).for_each(|(d, v)| *d += v * w);
        }
    });
    Ok(out)
}

/// Multi-head self-attention inside square windows, as in the Swin Transformer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AttentionSpec {
    /// Width and height of a window in pixels.
    pub window: usize,
    /// Moves the window grid to the right and down. Windows at the image edge are smaller.
    pub shift: usize,
    pub heads: usize,
}

/// The weights of an attention layer. Matrices have the order: output, input.
#[derive(Clone, Copy)]
pub struct AttentionWeights<'a> {
    /// Query, key and value for all heads: `3 * channels` rows.
    pub qkv: &'a [f32],
    pub qkv_bias: Option<&'a [f32]>,
    pub proj: &'a [f32],
    pub proj_bias: Option<&'a [f32]>,
    /// `(2 * window - 1)^2` rows with one value for each head.
    pub relative_position: Option<&'a [f32]>,
}

/// The largest window. The memory of one window grows with the fourth power of its size.
pub const MAX_ATTENTION_WINDOW: usize = 32;

impl AttentionSpec {
    pub fn check(&self, channels: usize) -> Result<(), String> {
        if self.window == 0 || self.window > MAX_ATTENTION_WINDOW {
            return Err(format!("The attention window must be between 1 and {MAX_ATTENTION_WINDOW}"));
        }
        if self.shift >= self.window {
            return Err("The shift must be smaller than the attention window".into());
        }
        if self.heads == 0 || channels % self.heads != 0 {
            return Err(format!("{} heads do not divide {channels} channels", self.heads));
        }
        Ok(())
    }

    /// The parts of one axis that the windows cover.
    fn spans(&self, size: usize) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut a = 0;
        let mut b = if self.shift == 0 { self.window } else { self.shift };
        while a < size {
            out.push((a, b.min(size)));
            a = b;
            b += self.window;
        }
        out
    }
}

/// `m` times `x` plus `bias`, for a matrix with one row for each output.
fn matrix_vector(m: &[f32], bias: Option<&[f32]>, x: &[f32], out: &mut [f32]) {
    for (i, (o, row)) in out.iter_mut().zip(m.chunks_exact(x.len())).enumerate() {
        *o = bias.map_or(0.0, |b| b[i]) + row.iter().zip(x).map(|(a, b)| a * b).sum::<f32>();
    }
}

pub fn window_attention(t: &Tensor, spec: &AttentionSpec, w: &AttentionWeights) -> Result<Tensor, String> {
    let s = t.shape();
    spec.check(s.c)?;
    let mut out = Tensor::zeros(s)?;
    let (line, columns, spans) = (out.line_len(), spec.spans(s.w), spec.spans(s.h));
    let mut jobs = Vec::new();
    let mut rest = out.data_mut();
    for n in 0..s.n {
        for &(y0, y1) in &spans {
            let (part, tail) = rest.split_at_mut((y1 - y0) * line);
            jobs.push((n, y0, y1, part));
            rest = tail;
        }
    }
    jobs.into_par_iter().for_each(|(n, y0, y1, part)| {
        for &(x0, x1) in &columns {
            attend(t, spec, w, n, (y0, y1), (x0, x1), part);
        }
    });
    Ok(out)
}

fn attend(t: &Tensor, spec: &AttentionSpec, w: &AttentionWeights, n: usize, (y0, y1): (usize, usize), (x0, x1): (usize, usize), out: &mut [f32]) {
    let s = t.shape();
    let (channels, heads, dim) = (s.c, spec.heads, s.c / spec.heads);
    let (rows, columns) = (y1 - y0, x1 - x0);
    let tokens = rows * columns;
    let mut qkv = vec![0.0f32; tokens * 3 * channels];
    let mut token = vec![0.0f32; channels];
    for (i, q) in qkv.chunks_exact_mut(3 * channels).enumerate() {
        for (c, v) in token.iter_mut().enumerate() {
            *v = t.row(n, c, y0 + i / columns)[x0 + i % columns];
        }
        matrix_vector(w.qkv, w.qkv_bias, &token, q);
    }
    let part = |kind: usize, i: usize, head: usize| {
        let start = i * 3 * channels + kind * channels + head * dim;
        &qkv[start..start + dim]
    };
    let factor = 1.0 / (dim as f32).sqrt();
    let side = 2 * spec.window - 1;
    let mut scores = vec![0.0f32; tokens];
    let mut mixed = vec![0.0f32; channels];
    for i in 0..tokens {
        mixed.fill(0.0);
        for head in 0..heads {
            let q = part(0, i, head);
            for (j, score) in scores.iter_mut().enumerate() {
                *score = factor * q.iter().zip(part(1, j, head)).map(|(a, b)| a * b).sum::<f32>();
                if let Some(table) = w.relative_position {
                    let dy = i / columns + spec.window - 1 - j / columns;
                    let dx = i % columns + spec.window - 1 - j % columns;
                    *score += table[(dy * side + dx) * heads + head];
                }
            }
            let top = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            scores.iter_mut().for_each(|v| *v = (*v - top).exp());
            let sum: f32 = scores.iter().sum();
            for (j, score) in scores.iter().enumerate() {
                let weight = score / sum;
                let target = &mut mixed[head * dim..(head + 1) * dim];
                target.iter_mut().zip(part(2, j, head)).for_each(|(m, v)| *m += weight * v);
            }
        }
        matrix_vector(w.proj, w.proj_bias, &mixed, &mut token);
        for (c, v) in token.iter().enumerate() {
            out[((i / columns) * channels + c) * s.w + x0 + i % columns] = *v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::reference::{self, Array, Values, assert_close};
    use super::*;

    fn t(shape: [usize; 4], v: &[f32]) -> Tensor {
        Tensor::from_nchw(Shape::new(shape[0], shape[1], shape[2], shape[3]), v).unwrap()
    }

    fn near(a: f32, b: f64, tolerance: f64) {
        assert!((a as f64 - b).abs() <= tolerance, "{a} is not {b}");
    }

    #[test]
    fn activations_give_the_known_values() {
        let run = |a, x: f32| activate(t([1, 1, 1, 1], &[x]), a).data()[0];
        assert_eq!(run(Activation::Relu, -2.0), 0.0);
        assert_eq!(run(Activation::Relu, 3.0), 3.0);
        assert_eq!(run(Activation::LeakyRelu { slope: 0.5 }, -2.0), -1.0);
        assert_eq!(run(Activation::Clip { min: -1.0, max: 1.0 }, 4.0), 1.0);
        assert_eq!(run(Activation::Scale { factor: 2.0, offset: 1.0 }, 4.0), 9.0);
        // Values from Python: math.erf, math.exp and math.tanh.
        near(run(Activation::Gelu, 1.0), 0.841_344_746_068_542_9, 2e-7);
        near(run(Activation::Gelu, -0.5), -0.154_268_769_362_993_44, 2e-7);
        near(run(Activation::GeluTanh, 1.0), 0.841_191_990_608_276_8, 2e-7);
        near(run(Activation::Sigmoid, 0.3), 0.574_442_516_811_659, 1e-7);
        near(run(Activation::Silu, -1.2), -0.277_770_259_801_178_8, 1e-7);
        near(run(Activation::Tanh, 0.7), 0.604_367_777_117_163_5, 1e-7);
        for (x, e) in [(0.0, 0.0), (0.1, 0.112_462_916_018_284_9), (0.5, 0.520_499_877_813_046_5), (2.0, 0.995_322_265_018_952_7)] {
            assert!((erf(x) - e).abs() < 1.3e-7 && (erf(-x) + e).abs() < 1.3e-7, "{x}");
        }
        assert_eq!((erf(30.0), erf(-30.0)), (1.0, -1.0));
    }

    #[test]
    fn prelu_has_one_slope_or_one_for_each_channel() {
        let x = t([1, 2, 1, 2], &[-1.0, 2.0, -3.0, 4.0]);
        assert_eq!(prelu(x.clone(), &[0.5]).to_nchw(), [-0.5, 2.0, -1.5, 4.0]);
        assert_eq!(prelu(x, &[0.5, 0.1]).to_nchw(), [-0.5, 2.0, -0.3, 4.0]);
    }

    #[test]
    fn softmax_gives_the_known_values_also_for_large_inputs() {
        let x = t([1, 3, 1, 2], &[1.0, 1000.0, 2.0, 1000.0, 3.0, -1000.0]);
        let y = softmax(x).to_nchw();
        for (a, e) in y.iter().zip([0.090_030_573, 0.5, 0.244_728_471, 0.5, 0.665_240_956, 0.0]) {
            near(*a, e, 1e-7);
        }
    }

    #[test]
    fn binary_layers_repeat_dimensions_of_size_one() {
        let a = t([1, 2, 2, 2], &[1., 2., 3., 4., 5., 6., 7., 8.]);
        let per_channel = t([1, 2, 1, 1], &[10.0, 100.0]);
        let per_pixel = t([1, 1, 2, 2], &[0.0, 1.0, 2.0, 3.0]);
        let sum = binary(&a, &per_channel, Binary::Add).unwrap();
        assert_eq!(sum.to_nchw(), [11., 12., 13., 14., 105., 106., 107., 108.]);
        assert_eq!(binary(&per_channel, &a, Binary::Add).unwrap(), sum);
        assert_eq!(binary_in_place(a.clone(), &per_channel, Binary::Add).unwrap(), sum);
        let product = binary(&a, &per_pixel, Binary::Mul).unwrap();
        assert_eq!(product.to_nchw(), [0., 2., 6., 12., 0., 6., 14., 24.]);
        let d = binary(&per_pixel, &a, Binary::Sub).unwrap();
        assert_eq!(d.to_nchw(), [-1., -1., -1., -1., -5., -5., -5., -5.]);
        assert_eq!(binary_in_place(per_pixel, &a, Binary::Sub).unwrap(), d);
        assert!(binary(&a, &t([1, 3, 2, 2], &[0.0; 12]), Binary::Add).is_err());
    }

    #[test]
    fn channels_can_be_joined_cut_and_moved_into_space() {
        let a = t([1, 1, 2, 2], &[1., 2., 3., 4.]);
        let b = t([1, 2, 2, 2], &[5., 6., 7., 8., 9., 10., 11., 12.]);
        let c = concat(&[&a, &b]).unwrap();
        assert_eq!(c.to_nchw(), (1..=12).map(|v| v as f32).collect::<Vec<_>>());
        assert_eq!(slice_channels(&c, 1, 2).unwrap(), b);
        assert!(slice_channels(&c, 2, 2).is_err());
        assert!(slice_channels(&c, usize::MAX, 2).is_err());
        assert!(concat(&[&a, &t([1, 1, 2, 1], &[0.0; 2])]).is_err());
        assert!(concat(&[]).is_err());

        let x = t([1, 4, 1, 2], &[1., 2., 3., 4., 5., 6., 7., 8.]);
        let y = pixel_shuffle(&x, 2).unwrap();
        assert_eq!(y.shape(), Shape::new(1, 1, 2, 4));
        assert_eq!(y.to_nchw(), [1., 3., 2., 4., 5., 7., 6., 8.]);
        assert_eq!(pixel_unshuffle(&y, 2).unwrap(), x);
        assert!(pixel_shuffle(&x, 3).is_err());
        assert!(pixel_shuffle(&x, 0).is_err());
        assert!(pixel_unshuffle(&a, 3).is_err());
        let mut r = Values(5);
        let x = r.tensor(Shape::new(2, 18, 3, 5));
        let y = pixel_shuffle(&x, 3).unwrap();
        assert_close(&y, &reference::pixel_shuffle(&x, 3), 0.0, "pixel shuffle");
        assert_eq!(pixel_unshuffle(&y, 3).unwrap(), x);
        assert_eq!(flatten(&x).unwrap().to_nchw(), x.to_nchw());
    }

    #[test]
    fn normalization_layers_equal_the_reference() {
        let mut r = Values(6);
        for shape in [Shape::new(1, 6, 5, 7), Shape::new(2, 12, 4, 40)] {
            let x = r.tensor(shape);
            let (w, b) = (r.list(shape.c), r.list(shape.c));
            let y = layer_norm(x.clone(), 1e-5, Some(&w), Some(&b));
            assert_close(&y, &reference::layer_norm(&x, 1e-5, &w, &b), 1e-5, "layer norm");
            for groups in [1, 2, 3, shape.c] {
                let y = group_norm(x.clone(), groups, 1e-5, Some(&w), Some(&b)).unwrap();
                assert_close(&y, &reference::group_norm(&x, groups, 1e-5, &w, &b), 1e-5, "group norm");
            }
            assert!(group_norm(x.clone(), 5, 1e-5, None, None).is_err());
            let y = channel_affine(x.clone(), &w, &b);
            let mut e = Array::from(&x);
            for (i, v) in e.v.iter_mut().enumerate() {
                let c = i / (shape.h * shape.w) % shape.c;
                *v = *v * w[c] as f64 + b[c] as f64;
            }
            assert_close(&y, &e, 1e-6, "channel affine");
        }
        // Mean 0 and variance 1: the values -1 and 1 do not change, except for eps.
        let y = layer_norm(t([1, 2, 1, 1], &[3.0, 7.0]), 0.0, None, None);
        assert_eq!(y.to_nchw(), [-1.0, 1.0]);
    }

    #[test]
    fn pooling_gives_the_known_values() {
        let x = t([1, 1, 3, 3], &[1., 2., 3., 4., 5., 6., 7., 8., 9.]);
        let spec = PoolSpec { kind: PoolKind::Max, kernel: [2, 2], stride: [1, 1], padding: [0; 4] };
        assert_eq!(pool(&x, &spec).unwrap().to_nchw(), [5., 6., 8., 9.]);
        let average = PoolSpec { kind: PoolKind::Average { count_padding: false }, stride: [2, 2], padding: [1; 4], ..spec };
        assert_eq!(pool(&x, &average).unwrap().to_nchw(), [1.0, 2.5, 5.5, 7.0]);
        let with_padding = PoolSpec { kind: PoolKind::Average { count_padding: true }, ..average };
        assert_eq!(pool(&x, &with_padding).unwrap().to_nchw(), [0.25, 1.25, 2.75, 7.0]);
        assert_eq!(global_pool(&x, true).unwrap().to_nchw(), [5.0]);
        assert_eq!(global_pool(&x, false).unwrap().to_nchw(), [9.0]);
        for bad in [
            PoolSpec { kernel: [0, 2], ..spec },
            PoolSpec { stride: [1, 0], ..spec },
            PoolSpec { padding: [2, 0, 0, 0], ..spec },
            PoolSpec { kernel: [4, 4], ..spec },
        ] {
            assert!(pool(&x, &bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn random_pooling_equals_the_reference() {
        let mut r = Values(7);
        for _ in 0..200 {
            let kernel = [r.range(1, 5), r.range(1, 5)];
            let mut p = || r.range(0, 2);
            let padding = [p().min(kernel[0] / 2), p().min(kernel[1] / 2), p().min(kernel[0] / 2), p().min(kernel[1] / 2)];
            let kind = [PoolKind::Max, PoolKind::Average { count_padding: true }, PoolKind::Average { count_padding: false }][p()];
            let spec = PoolSpec { kind, kernel, stride: [r.range(1, 3), r.range(1, 3)], padding };
            let size = Shape::new(1, 2, r.range(1, 9), r.range(1, 9));
            let x = r.tensor(size);
            if let Ok(shape) = spec.output_shape(size) {
                assert_close(&pool(&x, &spec).unwrap(), &reference::pool(&x, &spec, shape), 1e-6, &format!("{spec:?}"));
            }
        }
    }

    #[test]
    fn resizing_gives_the_known_values() {
        let x = t([1, 1, 1, 2], &[0.0, 4.0]);
        let run = |mode, scale| resize(&x, &ResizeSpec { mode, scale: [Ratio::ONE, Ratio::from_f64(scale).unwrap()] }).unwrap().to_nchw();
        assert_eq!(run(ResizeMode::Nearest, 2.0), [0., 0., 4., 4.]);
        assert_eq!(run(ResizeMode::Bilinear, 2.0), [0., 1., 3., 4.]);
        assert_eq!(run(ResizeMode::Bilinear, 0.5), [2.0]);
        // Keys cubic with a = -0.5 at the phases 0.75 and 0.25.
        let y = run(ResizeMode::Bicubic { a: -0.5 }, 2.0);
        for (v, e) in y.iter().zip([-0.281_25, 0.812_5, 3.187_5, 4.281_25]) {
            near(*v, e, 1e-6);
        }
        assert_eq!(Ratio::from_f64(1.5), Some(Ratio { num: 3, den: 2 }));
        assert_eq!(Ratio::from_f64(0.25), Some(Ratio { num: 1, den: 4 }));
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e9, 0.123_456_7] {
            assert_eq!(Ratio::from_f64(bad), None, "{bad}");
        }
    }

    #[test]
    fn resizing_equals_the_reference() {
        let mut r = Values(8);
        for mode in [ResizeMode::Nearest, ResizeMode::Bilinear, ResizeMode::Bicubic { a: -0.75 }] {
            for (sy, sx) in [(2.0, 2.0), (3.0, 1.5), (0.5, 0.75), (1.0, 4.0)] {
                let x = r.tensor(Shape::new(2, 2, 6, 9));
                let spec = ResizeSpec { mode, scale: [Ratio::from_f64(sy).unwrap(), Ratio::from_f64(sx).unwrap()] };
                let y = resize(&x, &spec).unwrap();
                assert_close(&y, &reference::resize(&x, mode, sy, sx, y.shape()), 1e-6, &format!("{spec:?}"));
            }
        }
    }

    #[test]
    fn attention_equals_the_reference() {
        let mut r = Values(9);
        for (window, shift, heads, h, w) in [(4, 0, 1, 8, 8), (4, 2, 2, 9, 7), (3, 1, 4, 5, 10), (2, 0, 2, 1, 1)] {
            let c = 8;
            let spec = AttentionSpec { window, shift, heads };
            let x = r.tensor(Shape::new(1, c, h, w));
            let (qkv, qkv_bias, proj, proj_bias) = (r.list(3 * c * c), r.list(3 * c), r.list(c * c), r.list(c));
            let table = r.list((2 * window - 1) * (2 * window - 1) * heads);
            let weights =
                AttentionWeights { qkv: &qkv, qkv_bias: Some(&qkv_bias), proj: &proj, proj_bias: Some(&proj_bias), relative_position: Some(&table) };
            let y = window_attention(&x, &spec, &weights).unwrap();
            assert_close(&y, &reference::attention(&x, &spec, &weights), 1e-5, &format!("{spec:?}"));
        }
        assert!(AttentionSpec { window: 4, shift: 4, heads: 1 }.check(8).is_err());
        assert!(AttentionSpec { window: 64, shift: 0, heads: 1 }.check(8).is_err());
        assert!(AttentionSpec { window: 4, shift: 0, heads: 3 }.check(8).is_err());
    }

    #[test]
    fn equal_keys_give_the_average_of_the_window() {
        // With zero queries all scores are equal, so each output is the mean of the values.
        let x = t([1, 1, 2, 2], &[1., 2., 3., 6.]);
        let w = AttentionWeights { qkv: &[0.0, 0.0, 1.0], qkv_bias: None, proj: &[1.0], proj_bias: None, relative_position: None };
        let y = window_attention(&x, &AttentionSpec { window: 2, shift: 0, heads: 1 }, &w).unwrap();
        assert_eq!(y.to_nchw(), [3.0; 4]);
    }
}
