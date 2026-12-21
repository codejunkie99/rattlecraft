//! Images with `f32` channels, and the functions that read them.

use rayon::prelude::*;

use super::hir::{Axis, Edge};
use super::vm::LANES;

#[derive(Default)]
pub struct FloatImage {
    pub w: usize,
    pub h: usize,
    /// Red, green, blue and alpha. The color is not multiplied by alpha.
    pub px: Vec<[f32; 4]>,
    pub opaque: bool,
}

impl FloatImage {
    pub fn from_rgba8(w: usize, h: usize, data: &[u8]) -> Self {
        let mut px = vec![[0.0; 4]; w * h];
        let opaque = px
            .par_chunks_mut(w.max(1) * 16)
            .zip(data.par_chunks(w.max(1) * 64))
            .map(|(out, src)| {
                let mut low = 255;
                for (o, s) in out.iter_mut().zip(src.as_chunks::<4>().0) {
                    *o = s.map(|v| v as f32 * (1.0 / 255.0));
                    low &= s[3];
                }
                low == 255
            })
            .reduce(|| true, |a, b| a & b);
        Self { w, h, px, opaque }
    }

    pub fn from_floats(w: usize, h: usize, px: Vec<[f32; 4]>) -> Self {
        let opaque = px.par_chunks(4096).all(|c| c.iter().all(|p| p[3] == 1.0));
        Self { w, h, px, opaque }
    }
}

/// The weights of a kernel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KernelData {
    pub w: usize,
    pub h: usize,
    pub weights: Vec<f32>,
    pub normalized: bool,
}

/// An image as one pass sees it.
pub struct View<'a> {
    pub image: &'a FloatImage,
    pub edge: Edge,
    /// Position in the image = position in the pass * scale + offset.
    pub scale: [f32; 2],
    pub offset: [f32; 2],
    /// Alpha is a number like the other channels.
    pub data: bool,
}

fn edge(i: i64, n: usize, edge: Edge) -> Option<usize> {
    let n = n as i64;
    if (0..n).contains(&i) {
        return Some(i as usize);
    }
    match edge {
        Edge::Clamp => Some(i.clamp(0, n - 1) as usize),
        Edge::Wrap => Some(i.rem_euclid(n) as usize),
        Edge::Mirror => {
            let m = i.rem_euclid(2 * n);
            Some(if m < n { m } else { 2 * n - 1 - m } as usize)
        }
        Edge::Transparent => None,
    }
}

fn premul(p: [f32; 4]) -> [f32; 4] {
    [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
}

impl View<'_> {
    fn texel(&self, x: i64, y: i64) -> [f32; 4] {
        match (edge(x, self.image.w, self.edge), edge(y, self.image.h, self.edge)) {
            (Some(x), Some(y)) => self.image.px[y * self.image.w + x],
            _ => [0.0; 4],
        }
    }

    /// True if alpha has no effect on the color of a mixed pixel.
    fn plain(&self) -> bool {
        self.data || (self.image.opaque && self.edge != Edge::Transparent)
    }

    fn mix(&self, px: [[f32; 4]; 4], w: [f32; 4]) -> [f32; 4] {
        let sum = |c: usize| px[0][c] * w[0] + px[1][c] * w[1] + px[2][c] * w[2] + px[3][c] * w[3];
        if self.plain() {
            return [sum(0), sum(1), sum(2), if self.data { sum(3) } else { 1.0 }];
        }
        let wa: [f32; 4] = std::array::from_fn(|i| w[i] * px[i][3]);
        let a = wa[0] + wa[1] + wa[2] + wa[3];
        if a <= 0.0 {
            return [sum(0), sum(1), sum(2), 0.0];
        }
        let color = |c: usize| (px[0][c] * wa[0] + px[1][c] * wa[1] + px[2][c] * wa[2] + px[3][c] * wa[3]) / a;
        [color(0), color(1), color(2), a]
    }

    /// One pixel at a position in the image.
    fn at(&self, x: f32, y: f32, nearest: bool) -> [f32; 4] {
        if nearest {
            return self.texel(x.floor() as i64, y.floor() as i64);
        }
        let (x, y) = (x - 0.5, y - 0.5);
        let (fx, fy) = (x.floor(), y.floor());
        let (tx, ty) = (x - fx, y - fy);
        let (ix, iy) = ((fx as i64).clamp(-1 << 40, 1 << 40), (fy as i64).clamp(-1 << 40, 1 << 40));
        if tx == 0.0 && ty == 0.0 {
            return self.texel(ix, iy);
        }
        let px = [self.texel(ix, iy), self.texel(ix + 1, iy), self.texel(ix, iy + 1), self.texel(ix + 1, iy + 1)];
        self.mix(px, [(1.0 - tx) * (1.0 - ty), tx * (1.0 - ty), (1.0 - tx) * ty, tx * ty])
    }

    /// `n` pixels of a row from column `x`, as a part of the image or as a copy in `buf`.
    fn row<'b>(&'b self, x: i64, y: i64, n: usize, buf: &'b mut Vec<[f32; 4]>) -> &'b [[f32; 4]] {
        let w = self.image.w;
        if let (Some(y), true) = (edge(y, self.image.h, self.edge), x >= 0 && x + n as i64 <= w as i64) {
            return &self.image.px[y * w + x as usize..][..n];
        }
        buf.clear();
        buf.extend((0..n as i64).map(|k| self.texel(x + k, y)));
        buf
    }

    /// Reads a batch of `n` pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn read(
        &self,
        x: &[f32; LANES],
        y: &[f32; LANES],
        same_y: bool,
        n: usize,
        nearest: bool,
        kernel: Option<(&KernelData, Axis)>,
        line: &mut Vec<[f32; 4]>,
        out: [&mut [u32; LANES]; 4],
    ) {
        let n = n.clamp(1, LANES);
        let mut px = [[0.0f32; 4]; LANES];
        if self.image.w > 0 && self.image.h > 0 {
            let map = |x: f32, y: f32| (x * self.scale[0] + self.offset[0], y * self.scale[1] + self.offset[1]);
            let (x0, y0) = map(x[0], y[0]);
            // Neighbours in the batch are often neighbours in the image. The limit is the
            // rounding error of a position.
            let limit = (x0.abs() + 64.0) * 2.4e-7;
            let run = same_y
                && self.scale[0] == 1.0
                && x0.abs() < 1.0e6
                && y0.abs() < 1.0e9
                && x[..n].iter().enumerate().all(|(k, v)| (v - x[0] - k as f32).abs() <= limit);
            match kernel {
                Some((k, axis)) => self.convolve(k, axis, x, y, map, run.then_some((x0, y0)), n, line, &mut px),
                None if run => self.span(x0, y0, n, nearest, line, &mut px),
                None => {
                    for k in 0..n {
                        let (x, y) = map(x[k], y[k]);
                        px[k] = self.at(x, y, nearest);
                    }
                }
            }
        }
        let last = px[n - 1];
        px[n..].fill(last);
        for (c, out) in out.into_iter().enumerate() {
            for (o, p) in out.iter_mut().zip(&px) {
                *o = p[c].to_bits();
            }
        }
    }

    /// Reads neighbours in a row. All of them have the same weights.
    fn span(&self, x: f32, y: f32, n: usize, nearest: bool, line: &mut Vec<[f32; 4]>, px: &mut [[f32; 4]; LANES]) {
        if nearest {
            px[..n].copy_from_slice(self.row(x.floor() as i64, y.floor() as i64, n, line));
            return;
        }
        let (x, y) = (x - 0.5, y - 0.5);
        let (fx, fy) = (x.floor(), y.floor());
        let (tx, ty) = (x - fx, y - fy);
        let (ix, iy) = (fx as i64, fy as i64);
        if tx == 0.0 && ty == 0.0 {
            px[..n].copy_from_slice(self.row(ix, iy, n, line));
            return;
        }
        let w = [(1.0 - tx) * (1.0 - ty), tx * (1.0 - ty), (1.0 - tx) * ty, tx * ty];
        let mut other = Vec::new();
        let top = self.row(ix, iy, n + 1, line);
        let bottom = self.row(ix, iy + 1, n + 1, &mut other);
        if self.plain() {
            for (k, p) in px[..n].iter_mut().enumerate() {
                for c in 0..4 {
                    p[c] = top[k][c] * w[0] + top[k + 1][c] * w[1] + bottom[k][c] * w[2] + bottom[k + 1][c] * w[3];
                }
                if !self.data {
                    p[3] = 1.0;
                }
            }
            return;
        }
        for (k, p) in px[..n].iter_mut().enumerate() {
            *p = self.mix([top[k], top[k + 1], bottom[k], bottom[k + 1]], w);
        }
    }

    /// The result of a kernel from the weighted sum of the pixels with multiplied alpha.
    fn finish(&self, k: &KernelData, total: f32, sum: [f32; 4], center: [f32; 4]) -> [f32; 4] {
        if self.data {
            return sum;
        }
        if self.plain() {
            return [sum[0], sum[1], sum[2], 1.0];
        }
        if k.normalized {
            if sum[3] <= 0.0 {
                return [center[0], center[1], center[2], 0.0];
            }
            return [sum[0] / sum[3], sum[1] / sum[3], sum[2] / sum[3], sum[3]];
        }
        // A transparent neighbour has no color, so the color of the center takes its place.
        let rest = total - sum[3];
        [sum[0] + center[0] * rest, sum[1] + center[1] * rest, sum[2] + center[2] * rest, center[3]]
    }

    #[allow(clippy::too_many_arguments)]
    fn convolve(
        &self,
        k: &KernelData,
        axis: Axis,
        x: &[f32; LANES],
        y: &[f32; LANES],
        map: impl Fn(f32, f32) -> (f32, f32),
        run: Option<(f32, f32)>,
        n: usize,
        line: &mut Vec<[f32; 4]>,
        px: &mut [[f32; 4]; LANES],
    ) {
        let (kw, kh) = if axis == Axis::Y {
            (1, k.weights.len())
        } else if axis == Axis::X {
            (k.weights.len(), 1)
        } else {
            (k.w, k.h)
        };
        let (rx, ry) = ((kw / 2) as i64, (kh / 2) as i64);
        let total: f32 = k.weights.iter().sum();
        let plain = self.plain();
        let run = run.filter(|(x, y)| (x - 0.5).fract() == 0.0 && (y - 0.5).fract() == 0.0);
        if let Some((x0, y0)) = run {
            let (ix, iy) = ((x0 - 0.5) as i64, (y0 - 0.5) as i64);
            let mut sum = [[0.0f32; 4]; LANES];
            let mut buf = Vec::new();
            for (j, weights) in k.weights.chunks_exact(kw).enumerate() {
                let mut row = self.row(ix - rx, iy + j as i64 - ry, n + kw - 1, line);
                if !plain {
                    buf.clear();
                    buf.extend(row.iter().map(|p| premul(*p)));
                    row = &buf;
                }
                for (i, w) in weights.iter().enumerate() {
                    for (s, p) in sum[..n].iter_mut().zip(&row[i..]) {
                        for c in 0..4 {
                            s[c] += p[c] * w;
                        }
                    }
                }
            }
            for (i, p) in px[..n].iter_mut().enumerate() {
                *p = self.finish(k, total, sum[i], if plain { [0.0; 4] } else { self.texel(ix + i as i64, iy) });
            }
            return;
        }
        for i in 0..n {
            let mut sum = [0.0f32; 4];
            for (j, w) in k.weights.iter().enumerate() {
                let (dx, dy) = ((j % kw) as i64 - rx, (j / kw) as i64 - ry);
                let (u, v) = map(x[i] + dx as f32, y[i] + dy as f32);
                let mut p = self.at(u, v, false);
                if !plain {
                    p = premul(p);
                }
                for c in 0..4 {
                    sum[c] += p[c] * w;
                }
            }
            let (u, v) = map(x[i], y[i]);
            px[i] = self.finish(k, total, sum, self.at(u, v, false));
        }
    }
}
