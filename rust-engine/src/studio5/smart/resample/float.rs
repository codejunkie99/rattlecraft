//! The float path of the resampler, for documents with 16 and 32 bits per channel.
//!
//! It uses the weights, the footprints and the edge coverage of the 8-bit path. Only the type
//! of the samples is different. An 8-bit document does not use this file.

use std::sync::Arc;

use rayon::prelude::*;

use super::*;
use crate::studio5::deep::DeepBuffer;

/// Straight float pixels.
struct Image<'a> {
    w: usize,
    h: usize,
    data: &'a [f32],
}

impl Image<'_> {
    /// The premultiplied color of the pixel at an index of the data.
    #[inline(always)]
    fn at(&self, i: usize) -> [f32; 4] {
        let p = &self.data[i..i + 4];
        [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]
    }
}

/// Writes a premultiplied color with an edge coverage as straight alpha. Values above 1 stay.
#[inline]
fn put(px: &mut [f32], c: [f32; 4], cover: f32) {
    let a = c[3].clamp(0.0, 1.0);
    if a * cover <= 1.0e-6 {
        return;
    }
    for (o, v) in px.iter_mut().zip(&c[..3]) {
        *o = (v / a).max(0.0);
    }
    px[3] = a * cover;
}

impl Placed<'_> {
    /// The same as [`Placed::draw`] in full quality, but with float samples. `fine` has the
    /// pixels of `img` with more precision. The result has its rectangle in the document.
    pub fn draw_float(
        &self,
        img: &SourceImage,
        fine: &DeepBuffer,
        sampling: Sampling,
        clip: Option<PixelRect>,
    ) -> Result<(DeepBuffer, PixelRect), String> {
        let src = Image { w: fine.w as usize, h: fine.h as usize, data: &fine.rgba };
        if (img.w() as f64, img.h() as f64) != (self.w, self.h) || (fine.w, fine.h) != (img.w(), img.h()) || src.data.len() != src.w * src.h * 4 {
            return Err("The source image has another size than the smart object".into());
        }
        let area = clip.map_or(self.bounds, |c| c.intersect(&self.bounds));
        if area.is_empty() {
            return Ok((DeepBuffer { w: 1, h: 1, rgba: Arc::new(vec![0.0; 4]) }, PixelRect::new(self.bounds.x, self.bounds.y, 1, 1)));
        }
        if area.w > MAX_DIM || area.h > MAX_DIM {
            return Err(format!("The result has {} x {} pixels. The limit is {MAX_DIM} x {MAX_DIM}.", area.w, area.h));
        }
        let axes = if self.mesh.is_none() { AxisMap::new(&self.map, self.w, self.h) } else { None };
        let data = match axes {
            Some(a) if a.is_copy() => copy(&src, a.x.shift as i64, a.y.shift as i64, area),
            Some(a) if sampling != Sampling::Nearest && a.transposed => {
                let turned = transposed(&src);
                scaled(&Image { w: src.h, h: src.w, data: &turned }, a.x, a.y, area, sampling.kernel())
            }
            Some(a) if sampling != Sampling::Nearest => scaled(&src, a.x, a.y, area, sampling.kernel()),
            _ => self.sampled(img, &src, sampling, area),
        };
        Ok((DeepBuffer { w: area.w, h: area.h, rgba: Arc::new(data) }, area))
    }

    /// Samples the source for each pixel, with or without a warp mesh.
    fn sampled(&self, img: &SourceImage, src: &Image, sampling: Sampling, area: PixelRect) -> Vec<f32> {
        let sampler = Sampler::new(img, sampling, Detail::Final);
        let hard = sampling == Sampling::Nearest;
        let (w, h) = (area.w as usize, area.h as usize);
        let warp = self.mesh.as_ref().map(|(mesh, grid)| (*mesh, grid, grid.rasterize(area)));
        let cover = match &self.mesh {
            Some((_, grid)) => coverage(&grid.outline(), area),
            None => coverage(&self.quad, area),
        };
        let mut out = vec![0.0f32; w * h * 4];
        out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let target = [area.x as f64 + x as f64 + 0.5, area.y as f64 + y as f64 + 0.5];
                let mut c = cover.data[y * w + x];
                let (u, v, j) = if let Some((mesh, grid, uv)) = &warp {
                    let direct = uv[y * w + x];
                    let outside = direct[0].is_nan();
                    if outside && (hard || c == 0) {
                        continue;
                    }
                    if c == 0 {
                        // The mesh folds over its own border.
                        c = 255;
                    }
                    let guess = if outside {
                        match neighbour(uv, w, h, x, y) {
                            Some(g) => g,
                            None => continue,
                        }
                    } else {
                        direct
                    };
                    let (u, v, j) = self.refine(mesh, grid, [guess[0] as f64, guess[1] as f64], target);
                    (u * self.w, v * self.h, [j[0] * self.w, j[1] * self.w, j[2] * self.h, j[3] * self.h])
                } else {
                    if c == 0 && !hard {
                        continue;
                    }
                    let Some([u, v]) = self.inverse.apply(target[0], target[1]) else { continue };
                    let Some(j) = self.inverse.jacobian(target[0], target[1]) else { continue };
                    (u, v, j)
                };
                if hard {
                    nearest(src, u, v, px);
                } else {
                    put(px, sample(&sampler, src, u, v, &sampler.footprint(j)), c as f32 / 255.0);
                }
            }
        });
        out
    }
}

fn nearest(src: &Image, u: f64, v: f64, px: &mut [f32]) {
    // A position on the border can be outside by a rounding error.
    let (u, v) = (if u < 0.0 && u > -1.0e-6 { 0.0 } else { u }, if v < 0.0 && v > -1.0e-6 { 0.0 } else { v });
    if u >= 0.0 && v >= 0.0 && u < src.w as f64 && v < src.h as f64 {
        let i = (v as usize * src.w + u as usize) * 4;
        px.copy_from_slice(&src.data[i..i + 4]);
    }
}

fn sample(s: &Sampler, src: &Image, u: f64, v: f64, f: &Footprint) -> [f32; 4] {
    if f.average >= 1.0 {
        return ellipse(s, src, u, v, f);
    }
    let near = interpolate(s, src, u, v);
    if f.average <= 0.0 {
        return near;
    }
    let far = ellipse(s, src, u, v, f);
    std::array::from_fn(|i| near[i] + (far[i] - near[i]) * f.average)
}

/// Interpolates between 4 x 4 pixels. The bilinear kernel gives the weight 0 to the outer ones.
fn interpolate(s: &Sampler, src: &Image, u: f64, v: f64) -> [f32; 4] {
    let axis = |t: f64, len: usize| {
        let t = t.clamp(0.0, len as f64) - 0.5;
        let i = t.floor();
        let f = t - i;
        let at: [usize; 4] = std::array::from_fn(|k| (i as i64 + k as i64 - 1).clamp(0, len as i64 - 1) as usize);
        let w = [s.kernel.at(1.0 + f), s.kernel.at(f), s.kernel.at(1.0 - f), s.kernel.at(2.0 - f)];
        (at, w.map(|v| v as f32))
    };
    let ((xs, wx), (ys, wy)) = (axis(u, src.w), axis(v, src.h));
    let mut acc = [0.0f32; 4];
    for (y, ky) in ys.iter().zip(wy) {
        for (x, kx) in xs.iter().zip(wx) {
            for (a, t) in acc.iter_mut().zip(src.at((y * src.w + x) * 4)) {
                *a += kx * ky * t;
            }
        }
    }
    acc
}

/// Averages all source pixels inside the ellipse of the footprint.
fn ellipse(s: &Sampler, src: &Image, u: f64, v: f64, f: &Footprint) -> [f32; 4] {
    let (w, h) = (src.w as i64, src.h as i64);
    let (u, v) = (u.clamp(0.0, w as f64), v.clamp(0.0, h as f64));
    let r2 = s.kernel.radius() * s.kernel.radius();
    let y0 = ((v - f.reach - 0.5).ceil() as i64).max(0);
    let y1 = ((v + f.reach - 0.5).floor() as i64).min(h - 1);
    let mut acc = [0.0f32; 4];
    let mut sum = 0.0f32;
    for y in y0..=y1 {
        let dv = y as f64 + 0.5 - v;
        let (half_b, rest) = (f.b * dv * 0.5, f.c * dv * dv - r2);
        let disc = half_b * half_b - f.a * rest;
        if disc <= 0.0 {
            continue;
        }
        let (mid, half) = (-half_b / f.a, disc.sqrt() / f.a);
        let x0 = ((u + mid - half - 0.5).ceil() as i64).max(0);
        let x1 = ((u + mid + half - 0.5).floor() as i64).min(w - 1);
        for x in x0..=x1 {
            let du = x as f64 + 0.5 - u;
            let q = (f.a * du * du + f.b * dv * du + f.c * dv * dv) * s.radial_scale;
            let k = s.radial.get(q.max(0.0) as usize).copied().unwrap_or(0.0);
            sum += k;
            for (a, t) in acc.iter_mut().zip(src.at((y * w + x) as usize * 4)) {
                *a += k * t;
            }
        }
    }
    if sum <= 1.0e-3 {
        return interpolate(s, src, u, v);
    }
    acc.map(|a| a / sum)
}

/// A move by whole pixels keeps each bit.
fn copy(src: &Image, x: i64, y: i64, area: PixelRect) -> Vec<f32> {
    let len = area.w as usize * 4;
    let mut out = vec![0.0f32; len * area.h as usize];
    let (sx, sy) = ((area.x as i64 - x) as usize * 4, (area.y as i64 - y) as usize);
    out.par_chunks_mut(len).enumerate().for_each(|(row, line)| {
        let from = (sy + row) * src.w * 4 + sx;
        if let Some(data) = src.data.get(from..from + len) {
            line.copy_from_slice(data);
        }
    });
    out
}

/// Exchanges the rows and the columns.
fn transposed(src: &Image) -> Vec<f32> {
    let mut out = vec![0.0f32; src.data.len()];
    out.par_chunks_mut(src.h * 4).enumerate().for_each(|(x, row)| {
        for (y, px) in row.chunks_exact_mut(4).enumerate() {
            let from = (y * src.w + x) * 4;
            px.copy_from_slice(&src.data[from..from + 4]);
        }
    });
    out
}

/// Scales the source along the axes with a separable convolution.
fn scaled(src: &Image, ax: Axis, ay: Axis, area: PixelRect, kernel: Kernel) -> Vec<f32> {
    const BAND: usize = 32;
    let (w, h) = (area.w as usize, area.h as usize);
    let tx = Taps::new(ax, area.x, w, src.w, kernel);
    let ty = Taps::new(ay, area.y, h, src.h, kernel);
    let mut out = vec![0.0f32; w * h * 4];
    out.par_chunks_mut(w * 4 * BAND).enumerate().for_each(|(b, band)| {
        let rows = band.len() / (w * 4);
        let starts = &ty.start[b * BAND..b * BAND + rows];
        let top = starts.iter().copied().min().unwrap_or(0) as usize;
        let bottom = starts.iter().copied().max().unwrap_or(0) as usize + ty.count;
        // Horizontal pass for all source rows of this band.
        let mut wide = vec![0.0f32; (bottom - top) * w * 4];
        for (sy, line) in (top..bottom).zip(wide.chunks_exact_mut(w * 4)) {
            for (x, px) in line.chunks_exact_mut(4).enumerate() {
                let first = sy * src.w + tx.start[x] as usize;
                for (i, k) in tx.weights[x * tx.count..(x + 1) * tx.count].iter().enumerate() {
                    if *k != 0.0 {
                        for (a, v) in px.iter_mut().zip(src.at((first + i) * 4)) {
                            *a += k * v;
                        }
                    }
                }
            }
        }
        // Vertical pass.
        let mut acc = vec![0.0f32; w * 4];
        for (r, row) in band.chunks_exact_mut(w * 4).enumerate() {
            let y = b * BAND + r;
            acc.fill(0.0);
            let from = ty.start[y] as usize - top;
            for (k, line) in ty.weights[y * ty.count..(y + 1) * ty.count].iter().zip(wide.chunks_exact(w * 4).skip(from)) {
                if *k != 0.0 {
                    for (a, v) in acc.iter_mut().zip(line) {
                        *a += k * v;
                    }
                }
            }
            for ((px, c), cx) in row.chunks_exact_mut(4).zip(acc.chunks_exact(4)).zip(&tx.cover) {
                put(px, [c[0], c[1], c[2], c[3]], cx * ty.cover[y]);
            }
        }
    });
    out
}

/// Puts the pixels of the rectangle `from` into a transparent image that covers `outer`.
pub fn embed(b: DeepBuffer, from: PixelRect, outer: PixelRect) -> DeepBuffer {
    if from == outer {
        return b;
    }
    let (w, ow) = (from.w as usize, outer.w as usize);
    let (dx, dy) = (from.x as i64 - outer.x as i64, from.y as i64 - outer.y as i64);
    let mut out = vec![0.0f32; ow * outer.h as usize * 4];
    let first = (-dx).clamp(0, w as i64) as usize;
    let last = (ow as i64 - dx).clamp(0, w as i64) as usize;
    if first < last {
        for (y, line) in b.rgba.chunks_exact(w * 4).enumerate() {
            let ty = y as i64 + dy;
            if (0..outer.h as i64).contains(&ty) {
                let to = (ty as usize * ow + (first as i64 + dx) as usize) * 4;
                out[to..to + (last - first) * 4].copy_from_slice(&line[first * 4..last * 4]);
            }
        }
    }
    DeepBuffer { w: outer.w, h: outer.h, rgba: Arc::new(out) }
}
