//! Slow implementations of the layers for the tests.
//!
//! Each function follows the definition of the layer directly, in 64-bit arithmetic, with plain
//! n, c, h, w arrays and without code from the runtime. The tests compare the fast layers with
//! these functions.

use super::conv::{ConvSpec, ConvTransposeSpec};
use super::layers::{AttentionSpec, AttentionWeights, PoolKind, PoolSpec, ResizeMode};
use super::padding::PadMode;
use super::tensor::{Shape, Tensor};

/// Repeatable values without a random number crate (SplitMix64).
pub struct Values(pub u64);

impl Values {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A value from -1 to 1.
    pub fn signed(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 23) as f32 - 1.0
    }

    /// A whole number from `lo` to `hi`, both included.
    pub fn range(&mut self, lo: usize, hi: usize) -> usize {
        lo + (self.next_u64() % (hi - lo + 1) as u64) as usize
    }

    pub fn list(&mut self, n: usize) -> Vec<f32> {
        (0..n).map(|_| self.signed()).collect()
    }

    pub fn tensor(&mut self, shape: Shape) -> Tensor {
        let v = self.list(shape.count().unwrap());
        Tensor::from_nchw(shape, &v).unwrap()
    }
}

/// An array in the order n, c, h, w.
pub struct Array {
    pub shape: Shape,
    pub v: Vec<f64>,
}

impl Array {
    pub fn new(shape: Shape) -> Self {
        Self { shape, v: vec![0.0; shape.count().unwrap()] }
    }

    pub fn from(t: &Tensor) -> Self {
        Self { shape: t.shape(), v: t.to_nchw().iter().map(|&x| x as f64).collect() }
    }

    fn index(&self, n: usize, c: usize, y: usize, x: usize) -> usize {
        ((n * self.shape.c + c) * self.shape.h + y) * self.shape.w + x
    }

    pub fn get(&self, n: usize, c: usize, y: usize, x: usize) -> f64 {
        self.v[self.index(n, c, y, x)]
    }

    pub fn add(&mut self, n: usize, c: usize, y: usize, x: usize, value: f64) {
        let i = self.index(n, c, y, x);
        self.v[i] += value;
    }

    /// The value at a position that can be outside the image.
    pub fn padded(&self, n: usize, c: usize, y: i64, x: i64, mode: PadMode) -> f64 {
        let place = |p: i64, size: usize| -> Option<usize> {
            let s = size as i64;
            if (0..s).contains(&p) {
                return Some(p as usize);
            }
            match mode {
                PadMode::Zeros => None,
                PadMode::Replicate => Some(if p < 0 { 0 } else { size - 1 }),
                PadMode::Circular => Some(((p % s + s) % s) as usize),
                PadMode::Reflect => Some(if p < 0 { (-p) as usize } else { (s - 1 - (p - (s - 1))) as usize }),
            }
        };
        match (place(y, self.shape.h), place(x, self.shape.w)) {
            (Some(y), Some(x)) => self.get(n, c, y, x),
            _ => 0.0,
        }
    }
}

/// Compares a result with the reference, with a tolerance relative to the largest value.
#[track_caller]
pub fn assert_close(actual: &Tensor, expected: &Array, tolerance: f64, what: &str) {
    assert_eq!(actual.shape(), expected.shape, "{what}: shape");
    let scale = expected.v.iter().fold(1.0f64, |m, v| m.max(v.abs()));
    for (i, (a, e)) in actual.to_nchw().iter().zip(&expected.v).enumerate() {
        let d = (*a as f64 - e).abs();
        assert!(d <= tolerance * scale, "{what}: value {i} of {} is {a}, expected {e}", actual.shape());
    }
}

pub fn conv2d(input: &Tensor, weight: &[f32], bias: Option<&[f32]>, p: &ConvSpec, out: Shape) -> Array {
    let x = Array::from(input);
    let mut r = Array::new(out);
    let (ci, co) = (p.in_channels / p.groups, p.out_channels / p.groups);
    for n in 0..out.n {
        for c in 0..out.c {
            for oy in 0..out.h {
                for ox in 0..out.w {
                    let mut sum = bias.map_or(0.0, |b| b[c] as f64);
                    for i in 0..ci {
                        for ky in 0..p.kernel[0] {
                            for kx in 0..p.kernel[1] {
                                let w = weight[((c * ci + i) * p.kernel[0] + ky) * p.kernel[1] + kx] as f64;
                                let y = (oy * p.stride[0] + ky * p.dilation[0]) as i64 - p.padding[0] as i64;
                                let xx = (ox * p.stride[1] + kx * p.dilation[1]) as i64 - p.padding[1] as i64;
                                sum += w * x.padded(n, (c / co) * ci + i, y, xx, p.mode);
                            }
                        }
                    }
                    r.add(n, c, oy, ox, sum);
                }
            }
        }
    }
    r
}

/// Each input value adds one scaled kernel to the result.
pub fn conv_transpose2d(input: &Tensor, weight: &[f32], bias: Option<&[f32]>, p: &ConvTransposeSpec, out: Shape) -> Array {
    let x = Array::from(input);
    let mut r = Array::new(out);
    let (ci, co) = (p.in_channels / p.groups, p.out_channels / p.groups);
    for n in 0..out.n {
        for c in 0..p.in_channels {
            for y in 0..x.shape.h {
                for xx in 0..x.shape.w {
                    for o in 0..co {
                        for ky in 0..p.kernel[0] {
                            for kx in 0..p.kernel[1] {
                                let oy = (y * p.stride[0] + ky * p.dilation[0]) as i64 - p.padding[0] as i64;
                                let ox = (xx * p.stride[1] + kx * p.dilation[1]) as i64 - p.padding[1] as i64;
                                if oy < 0 || ox < 0 || oy >= out.h as i64 || ox >= out.w as i64 {
                                    continue;
                                }
                                let w = weight[((c * co + o) * p.kernel[0] + ky) * p.kernel[1] + kx] as f64;
                                r.add(n, (c / ci) * co + o, oy as usize, ox as usize, w * x.get(n, c, y, xx));
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(b) = bias {
        for n in 0..out.n {
            for c in 0..out.c {
                for y in 0..out.h {
                    for x in 0..out.w {
                        r.add(n, c, y, x, b[c] as f64);
                    }
                }
            }
        }
    }
    r
}

/// Visits all positions of a shape.
fn positions(s: Shape) -> impl Iterator<Item = (usize, usize, usize, usize)> {
    (0..s.n * s.c * s.h * s.w).map(move |i| (i / (s.c * s.h * s.w), i / (s.h * s.w) % s.c, i / s.w % s.h, i % s.w))
}

pub fn pixel_shuffle(input: &Tensor, r: usize) -> Array {
    let x = Array::from(input);
    let s = x.shape;
    let mut out = Array::new(Shape::new(s.n, s.c / (r * r), s.h * r, s.w * r));
    for (n, c, y, xx) in positions(s) {
        let place = c % (r * r);
        out.add(n, c / (r * r), y * r + place / r, xx * r + place % r, x.get(n, c, y, xx));
    }
    out
}

pub fn layer_norm(input: &Tensor, eps: f64, w: &[f32], b: &[f32]) -> Array {
    let x = Array::from(input);
    let mut out = Array::new(x.shape);
    for (n, c, y, xx) in positions(x.shape) {
        let values: Vec<f64> = (0..x.shape.c).map(|i| x.get(n, i, y, xx)).collect();
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        let variance = values.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / values.len() as f64;
        out.add(n, c, y, xx, (values[c] - mean) / (variance + eps).sqrt() * w[c] as f64 + b[c] as f64);
    }
    out
}

pub fn group_norm(input: &Tensor, groups: usize, eps: f64, w: &[f32], b: &[f32]) -> Array {
    let x = Array::from(input);
    let s = x.shape;
    let size = s.c / groups;
    let mut out = Array::new(s);
    for n in 0..s.n {
        for g in 0..groups {
            let members: Vec<_> = positions(s).filter(|p| p.0 == n && p.1 / size == g).collect();
            let k = members.len() as f64;
            let mean = members.iter().map(|p| x.get(p.0, p.1, p.2, p.3)).sum::<f64>() / k;
            let variance = members.iter().map(|p| (x.get(p.0, p.1, p.2, p.3) - mean).powi(2)).sum::<f64>() / k;
            for p in members {
                let v = (x.get(p.0, p.1, p.2, p.3) - mean) / (variance + eps).sqrt();
                out.add(p.0, p.1, p.2, p.3, v * w[p.1] as f64 + b[p.1] as f64);
            }
        }
    }
    out
}

pub fn pool(input: &Tensor, p: &PoolSpec, shape: Shape) -> Array {
    let x = Array::from(input);
    let mut out = Array::new(shape);
    for (n, c, y, xx) in positions(shape) {
        let mut values = Vec::new();
        for ky in 0..p.kernel[0] {
            for kx in 0..p.kernel[1] {
                let sy = (y * p.stride[0] + ky) as i64 - p.padding[0] as i64;
                let sx = (xx * p.stride[1] + kx) as i64 - p.padding[1] as i64;
                if sy >= 0 && sx >= 0 && sy < x.shape.h as i64 && sx < x.shape.w as i64 {
                    values.push(x.get(n, c, sy as usize, sx as usize));
                }
            }
        }
        let v = match p.kind {
            PoolKind::Max => values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            PoolKind::Average { count_padding: true } => values.iter().sum::<f64>() / (p.kernel[0] * p.kernel[1]) as f64,
            PoolKind::Average { count_padding: false } => values.iter().sum::<f64>() / values.len() as f64,
        };
        out.v[((n * shape.c + c) * shape.h + y) * shape.w + xx] = v;
    }
    out
}

/// Two-dimensional sampling from the definition of the kernels.
pub fn resize(input: &Tensor, mode: ResizeMode, sy: f64, sx: f64, shape: Shape) -> Array {
    let x = Array::from(input);
    let kernel = |d: f64| match mode {
        ResizeMode::Nearest => 0.0,
        ResizeMode::Bilinear => (1.0 - d.abs()).max(0.0),
        ResizeMode::Bicubic { a } => {
            let (a, d) = (a as f64, d.abs());
            if d <= 1.0 {
                (a + 2.0) * d.powi(3) - (a + 3.0) * d.powi(2) + 1.0
            } else if d < 2.0 {
                a * d.powi(3) - 5.0 * a * d.powi(2) + 8.0 * a * d - 4.0 * a
            } else {
                0.0
            }
        }
    };
    let mut out = Array::new(shape);
    for (n, c, y, xx) in positions(shape) {
        if mode == ResizeMode::Nearest {
            let (py, px) = ((y as f64 / sy + 1e-9).floor() as usize, (xx as f64 / sx + 1e-9).floor() as usize);
            out.add(n, c, y, xx, x.get(n, c, py, px));
            continue;
        }
        let py = (y as f64 + 0.5) / sy - 0.5;
        let px = (xx as f64 + 0.5) / sx - 0.5;
        for iy in py.floor() as i64 - 2..=py.floor() as i64 + 3 {
            for ix in px.floor() as i64 - 2..=px.floor() as i64 + 3 {
                let w = kernel(py - iy as f64) * kernel(px - ix as f64);
                out.add(n, c, y, xx, w * x.padded(n, c, iy, ix, PadMode::Replicate));
            }
        }
    }
    out
}

/// Attention between all pixels that are in the same window.
pub fn attention(input: &Tensor, spec: &AttentionSpec, w: &AttentionWeights) -> Array {
    let x = Array::from(input);
    let s = x.shape;
    let (window, dim) = (spec.window as i64, s.c / spec.heads);
    let cell = |p: usize| (p as i64 - spec.shift as i64).div_euclid(window);
    let project = |m: &[f32], b: Option<&[f32]>, v: &[f64], row: usize| -> f64 {
        b.map_or(0.0, |b| b[row] as f64) + v.iter().enumerate().map(|(i, v)| m[row * s.c + i] as f64 * v).sum::<f64>()
    };
    let token = |y: usize, xx: usize| -> Vec<f64> { (0..s.c).map(|c| x.get(0, c, y, xx)).collect() };
    let mut out = Array::new(s);
    for y in 0..s.h {
        for xx in 0..s.w {
            let me = token(y, xx);
            let mut mixed = vec![0.0; s.c];
            for head in 0..spec.heads {
                let mut scores = Vec::new();
                for oy in 0..s.h {
                    for ox in 0..s.w {
                        if cell(oy) != cell(y) || cell(ox) != cell(xx) {
                            continue;
                        }
                        let other = token(oy, ox);
                        let mut score = 0.0;
                        for d in 0..dim {
                            let q = project(w.qkv, w.qkv_bias, &me, head * dim + d);
                            let k = project(w.qkv, w.qkv_bias, &other, s.c + head * dim + d);
                            score += q * k / (dim as f64).sqrt();
                        }
                        if let Some(table) = w.relative_position {
                            let dy = y as i64 - oy as i64 + window - 1;
                            let dx = xx as i64 - ox as i64 + window - 1;
                            score += table[(dy * (2 * window - 1) + dx) as usize * spec.heads + head] as f64;
                        }
                        scores.push((score, other));
                    }
                }
                let sum: f64 = scores.iter().map(|(v, _)| v.exp()).sum();
                for (score, other) in &scores {
                    for d in 0..dim {
                        let v = project(w.qkv, w.qkv_bias, other, 2 * s.c + head * dim + d);
                        mixed[head * dim + d] += score.exp() / sum * v;
                    }
                }
            }
            for c in 0..s.c {
                let v = project(w.proj, w.proj_bias, &mixed, c);
                out.add(0, c, y, xx, v);
            }
        }
    }
    out
}
