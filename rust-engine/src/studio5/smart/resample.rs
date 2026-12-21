//! Image resampling for smart objects.
//!
//! [`Placed::draw`] puts a source image on the pixel grid of the document. The method depends
//! on the transform:
//! - A move by whole pixels copies the pixels.
//! - A scale along the axes, with or without flips and turns of 90 degrees, uses a separable
//!   convolution. When the image gets smaller, the kernel grows with it.
//! - Each other transform samples the source for each output pixel. Where the image gets
//!   larger, a cubic kernel interpolates 4 x 4 pixels. Where it gets smaller, an elliptical
//!   weighted average (EWA) covers the complete footprint of the output pixel.
//!
//! All methods work with premultiplied color, so a transparent pixel adds no color. The edge
//! of the object gets its alpha from the exact area that the shape covers in the pixel.

use std::sync::OnceLock;

use rayon::prelude::*;

use super::geom::{Homography, PixelRect, Point, Quad, WarpMesh, pixel_bounds};
use super::hash::surface_key;
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::outline::{FillRule, fill_polygons};

pub mod float;

/// The decoded pixels of a source with data that speeds up the work.
pub struct SourceImage {
    pub surface: Surface,
    /// Hash of the size and the pixels.
    pub key: u64,
    opaque: bool,
    /// Copies with 1/2, 1/4, 1/8 … of the size, for previews.
    mips: OnceLock<Vec<Surface>>,
    /// True when the content has no more precision than `surface`. The float path sets it.
    pub(super) only_8_bits: OnceLock<bool>,
}

impl SourceImage {
    pub fn new(surface: Surface) -> Self {
        let key = surface_key(&surface);
        let opaque = surface.data.par_chunks(1 << 20).all(|c| c.iter().skip(3).step_by(4).all(|&a| a == 255));
        Self { surface, key, opaque, mips: OnceLock::new(), only_8_bits: OnceLock::new() }
    }

    pub fn w(&self) -> u32 {
        self.surface.w
    }

    pub fn h(&self) -> u32 {
        self.surface.h
    }

    fn mips(&self) -> &[Surface] {
        crate::studio5::once::once(&self.mips, || {
            let mut out: Vec<Surface> = Vec::new();
            loop {
                let s = out.last().unwrap_or(&self.surface);
                if s.w <= 2 && s.h <= 2 {
                    return out;
                }
                let next = half(s);
                out.push(next);
            }
        })
    }
}

/// The method that computes a color between the source pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sampling {
    /// Hard edges. No filter, also when the image gets smaller.
    Nearest,
    Bilinear,
    /// Cubic, Catmull-Rom.
    #[default]
    Bicubic,
    /// Cubic, Mitchell-Netravali: softer, for large enlargements.
    BicubicSmoother,
    /// Cubic with more edge contrast, for reductions.
    BicubicSharper,
}

pub const SAMPLING_NAMES: &[&str] = &["nearest", "bilinear", "bicubic", "bicubicSmoother", "bicubicSharper"];

impl Sampling {
    const ALL: [Sampling; 5] =
        [Sampling::Nearest, Sampling::Bilinear, Sampling::Bicubic, Sampling::BicubicSmoother, Sampling::BicubicSharper];

    pub fn name(self) -> &'static str {
        SAMPLING_NAMES[self as usize]
    }

    pub fn from_name(s: &str) -> Option<Self> {
        SAMPLING_NAMES.iter().position(|n| n.eq_ignore_ascii_case(s)).map(|i| Self::ALL[i])
    }

    fn kernel(self) -> Kernel {
        match self {
            Sampling::Nearest | Sampling::Bilinear => Kernel::Triangle,
            Sampling::Bicubic => Kernel::Cubic { b: 0.0, c: 0.5 },
            Sampling::BicubicSmoother => Kernel::Cubic { b: 1.0 / 3.0, c: 1.0 / 3.0 },
            Sampling::BicubicSharper => Kernel::Cubic { b: 0.0, c: 0.75 },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    /// Full quality.
    Final,
    /// Trilinear samples from smaller copies of the source, for a transform that the user drags.
    Draft,
}

/// Pixels with their position in the document.
#[derive(Clone, Debug)]
pub struct Raster {
    pub pixels: Surface,
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy)]
enum Kernel {
    Triangle,
    /// The cubic family of Mitchell and Netravali.
    Cubic { b: f64, c: f64 },
}

impl Kernel {
    fn radius(self) -> f64 {
        match self {
            Kernel::Triangle => 1.0,
            Kernel::Cubic { .. } => 2.0,
        }
    }

    fn at(self, x: f64) -> f64 {
        let x = x.abs();
        match self {
            Kernel::Triangle => (1.0 - x).max(0.0),
            Kernel::Cubic { b, c } if x < 1.0 => {
                ((12.0 - 9.0 * b - 6.0 * c) * x * x * x + (-18.0 + 12.0 * b + 6.0 * c) * x * x + (6.0 - 2.0 * b)) / 6.0
            }
            Kernel::Cubic { b, c } if x < 2.0 => {
                ((-b - 6.0 * c) * x * x * x + (6.0 * b + 30.0 * c) * x * x + (-12.0 * b - 48.0 * c) * x + (8.0 * b + 24.0 * c)) / 6.0
            }
            Kernel::Cubic { .. } => 0.0,
        }
    }
}

/// A source rectangle with its place in the document.
pub struct Placed<'a> {
    w: f64,
    h: f64,
    /// From source coordinates to document coordinates.
    map: Homography,
    inverse: Homography,
    mesh: Option<(&'a WarpMesh, Grid)>,
    quad: Quad,
    /// The smallest pixel rectangle around the object.
    pub bounds: PixelRect,
}

impl<'a> Placed<'a> {
    pub fn new(w: u32, h: u32, quad: &Quad, mesh: Option<&'a WarpMesh>) -> Result<Self, String> {
        super::geom::check_quad(quad)?;
        let (wf, hf) = (w as f64, h as f64);
        let bad = "The corner points give a transform that is not valid";
        let map = Homography::from_rect(wf, hf, quad).ok_or(bad)?;
        let inverse = map.inverse().ok_or(bad)?;
        let mesh = match mesh.filter(|m| !m.is_identity(wf, hf)) {
            Some(m) => Some((m, Grid::new(m, &map)?)),
            None => None,
        };
        let bounds = match &mesh {
            Some((_, g)) => pixel_bounds(g.points.iter().copied()),
            None => pixel_bounds(*quad),
        }
        .ok_or(bad)?;
        Ok(Self { w: wf, h: hf, map, inverse, mesh, quad: *quad, bounds })
    }

    /// Draws the object. `clip` limits the output rectangle. The result covers `bounds`
    /// inside `clip`. An empty result is one transparent pixel.
    pub fn draw(&self, img: &SourceImage, sampling: Sampling, clip: Option<PixelRect>, detail: Detail) -> Result<Raster, String> {
        if img.w() as f64 != self.w || img.h() as f64 != self.h {
            return Err("The source image has another size than the smart object".into());
        }
        let area = clip.map_or(self.bounds, |c| c.intersect(&self.bounds));
        if area.is_empty() {
            return Ok(Raster { pixels: Surface::blank(1, 1), x: self.bounds.x, y: self.bounds.y });
        }
        if area.w > MAX_DIM || area.h > MAX_DIM {
            return Err(format!("The result has {} x {} pixels. The limit is {MAX_DIM} x {MAX_DIM}.", area.w, area.h));
        }
        let pixels = if let Some((mesh, grid)) = &self.mesh {
            self.draw_mesh(img, mesh, grid, sampling, area, detail)
        } else if let Some(axes) = AxisMap::new(&self.map, self.w, self.h) {
            if axes.is_copy() {
                copy_pixels(img, axes.x.shift as i64, axes.y.shift as i64, area)
            } else if sampling == Sampling::Nearest || detail == Detail::Draft {
                self.draw_flat(img, sampling, area, detail)
            } else if axes.transposed {
                scale(&transpose(&img.surface), img.opaque, axes.x, axes.y, area, sampling.kernel())
            } else {
                scale(&img.surface, img.opaque, axes.x, axes.y, area, sampling.kernel())
            }
        } else {
            self.draw_flat(img, sampling, area, detail)
        };
        Ok(Raster { pixels, x: area.x, y: area.y })
    }

    /// Samples the source for each pixel, for a transform without a warp mesh.
    fn draw_flat(&self, img: &SourceImage, sampling: Sampling, area: PixelRect, detail: Detail) -> Surface {
        let sampler = Sampler::new(img, sampling, detail);
        let mut out = Surface::blank(area.w, area.h);
        let row_len = area.w as usize * 4;
        if sampling == Sampling::Nearest {
            out.data.par_chunks_mut(row_len).enumerate().for_each(|(y, row)| {
                for (x, px) in row.chunks_exact_mut(4).enumerate() {
                    if let Some([u, v]) = self.inverse.apply(area.x as f64 + x as f64 + 0.5, area.y as f64 + y as f64 + 0.5) {
                        sampler.nearest(u, v, px);
                    }
                }
            });
            return out;
        }
        let cover = coverage(&self.quad, area);
        let fixed = self.inverse.is_affine(area.w as f64, area.h as f64);
        let first = self.inverse.jacobian(area.x as f64, area.y as f64).map(|j| sampler.footprint(j));
        out.data.par_chunks_mut(row_len).enumerate().for_each(|(y, row)| {
            let dy = area.y as f64 + y as f64 + 0.5;
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let c = cover.data[y * area.w as usize + x];
                if c == 0 {
                    continue;
                }
                let dx = area.x as f64 + x as f64 + 0.5;
                let Some([u, v]) = self.inverse.apply(dx, dy) else { continue };
                let foot = match first {
                    Some(f) if fixed => f,
                    _ => match self.inverse.jacobian(dx, dy) {
                        Some(j) => sampler.footprint(j),
                        None => continue,
                    },
                };
                store(px, sampler.sample(u, v, &foot), c as f32 / 255.0);
            }
        });
        out
    }

    /// Samples the source through the warp mesh.
    fn draw_mesh(&self, img: &SourceImage, mesh: &WarpMesh, grid: &Grid, sampling: Sampling, area: PixelRect, detail: Detail) -> Surface {
        let sampler = Sampler::new(img, sampling, detail);
        let uv = grid.rasterize(area);
        let hard = sampling == Sampling::Nearest;
        let cover = coverage(&grid.outline(), area);
        let mut out = Surface::blank(area.w, area.h);
        let (w, h) = (area.w as usize, area.h as usize);
        out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let direct = uv[y * w + x];
                let mut c = cover.data[y * w + x];
                if hard && direct[0].is_nan() || c == 0 && direct[0].is_nan() {
                    continue;
                }
                if c == 0 {
                    // The mesh folds over its own border, so this pixel is outside the outline.
                    c = 255;
                }
                let target = [area.x as f64 + x as f64 + 0.5, area.y as f64 + y as f64 + 0.5];
                let guess = if direct[0].is_nan() {
                    // The center of this edge pixel is outside. Use the nearest point inside.
                    match neighbour(&uv, w, h, x, y) {
                        Some(g) => g,
                        None => continue,
                    }
                } else {
                    direct
                };
                let (u, v, j) = self.refine(mesh, grid, [guess[0] as f64, guess[1] as f64], target);
                if hard {
                    sampler.nearest(u * self.w, v * self.h, px);
                } else {
                    let j = [j[0] * self.w, j[1] * self.w, j[2] * self.h, j[3] * self.h];
                    store(px, sampler.sample(u * self.w, v * self.h, &sampler.footprint(j)), c as f32 / 255.0);
                }
            }
        });
        out
    }

    /// Finds the mesh parameters of a document point with Newton steps from a close guess.
    /// Returns the parameters and their derivatives for the document coordinates.
    fn refine(&self, mesh: &WarpMesh, grid: &Grid, guess: Point, target: Point) -> (f64, f64, [f64; 4]) {
        let reach = [3.0 * grid.step[0], 3.0 * grid.step[1]];
        let mut at = guess;
        let mut inv = [0.0; 4];
        for round in 0..4 {
            let m = mesh.eval(at[0], at[1]);
            let (Some(p), Some(j)) = (self.map.apply(m.p[0], m.p[1]), self.map.jacobian(m.p[0], m.p[1])) else { break };
            let d = [
                j[0] * m.du[0] + j[1] * m.du[1],
                j[0] * m.dv[0] + j[1] * m.dv[1],
                j[2] * m.du[0] + j[3] * m.du[1],
                j[2] * m.dv[0] + j[3] * m.dv[1],
            ];
            let det = d[0] * d[3] - d[1] * d[2];
            if det.abs() < 1.0e-9 {
                break;
            }
            inv = [d[3] / det, -d[1] / det, -d[2] / det, d[0] / det];
            let r = [target[0] - p[0], target[1] - p[1]];
            if round == 3 || r[0].abs().max(r[1].abs()) < 1.0e-4 {
                break;
            }
            let next = [
                (at[0] + inv[0] * r[0] + inv[1] * r[1]).clamp(0.0, 1.0),
                (at[1] + inv[2] * r[0] + inv[3] * r[1]).clamp(0.0, 1.0),
            ];
            if (next[0] - guess[0]).abs() > reach[0] || (next[1] - guess[1]).abs() > reach[1] {
                // Another part of a folded mesh. The interpolated position is better.
                at = guess;
                break;
            }
            at = next;
        }
        (at[0], at[1], inv)
    }
}

/// The part of each pixel inside the polygon, from 0 to 255.
fn coverage(polygon: &[Point], area: PixelRect) -> Mask8 {
    // The rasterizer uses 32-bit numbers. A polygon that is much larger than the area loses
    // precision, so this function first cuts off the parts far outside.
    const MARGIN: f64 = 4.0;
    let mut points: Vec<Point> = polygon.iter().map(|p| [p[0] - area.x as f64, p[1] - area.y as f64]).collect();
    for (axis, limit, sign) in [
        (0, -MARGIN, 1.0),
        (0, area.w as f64 + MARGIN, -1.0),
        (1, -MARGIN, 1.0),
        (1, area.h as f64 + MARGIN, -1.0),
    ] {
        points = cut(&points, axis, limit, sign);
    }
    let local = points.iter().map(|p| (p[0] as f32, p[1] as f32)).collect();
    fill_polygons(&[local], area.w, area.h, FillRule::NonZero)
}

/// Keeps the part of a polygon on one side of an axis-aligned line (Sutherland-Hodgman).
fn cut(points: &[Point], axis: usize, limit: f64, sign: f64) -> Vec<Point> {
    let inside = |p: &Point| (p[axis] - limit) * sign >= 0.0;
    let mut out = Vec::with_capacity(points.len() + 4);
    for (i, p) in points.iter().enumerate() {
        let q = &points[(i + 1) % points.len()];
        if inside(p) {
            out.push(*p);
        }
        if inside(p) != inside(q) {
            let t = (limit - p[axis]) / (q[axis] - p[axis]);
            let mut c = [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t];
            c[axis] = limit;
            out.push(c);
        }
    }
    out
}

/// Writes a premultiplied color with an edge coverage as straight alpha.
#[inline]
fn store(px: &mut [u8], c: [f32; 4], cover: f32) {
    let a = c[3].clamp(0.0, 255.0);
    let alpha = (a * cover + 0.5) as u8;
    if alpha == 0 {
        return;
    }
    let k = 255.0 / a;
    for (o, v) in px.iter_mut().zip(&c[..3]) {
        *o = ((v * k).clamp(0.0, 255.0) + 0.5) as u8;
    }
    px[3] = alpha;
}

/// Loads one pixel as premultiplied color from 0 to 255.
#[inline(always)]
fn texel(data: &[u8], i: usize, opaque: bool) -> [f32; 4] {
    let p = &data[i..i + 4];
    if opaque {
        return [p[0] as f32, p[1] as f32, p[2] as f32, 255.0];
    }
    let a = p[3] as f32;
    let k = a * (1.0 / 255.0);
    [p[0] as f32 * k, p[1] as f32 * k, p[2] as f32 * k, a]
}

fn copy_pixels(img: &SourceImage, x: i64, y: i64, area: PixelRect) -> Surface {
    let mut out = Surface::blank(area.w, area.h);
    let (w, len) = (img.w() as usize, area.w as usize * 4);
    let sx = (area.x as i64 - x) as usize * 4;
    let sy = (area.y as i64 - y) as usize;
    out.data.par_chunks_mut(len).enumerate().for_each(|(row, line)| {
        let from = (sy + row) * w * 4 + sx;
        if let Some(src) = img.surface.data.get(from..from + len) {
            line.copy_from_slice(src);
        }
    });
    out
}

/// Exchanges the rows and the columns.
fn transpose(s: &Surface) -> Surface {
    const BLOCK: usize = 32;
    let mut out = Surface::blank(s.h, s.w);
    let (w, h) = (s.w as usize, s.h as usize);
    out.data.par_chunks_mut(h * 4 * BLOCK).enumerate().for_each(|(b, rows)| {
        let first = b * BLOCK;
        for x in 0..h {
            for (r, row) in rows.chunks_exact_mut(h * 4).enumerate() {
                let from = (x * w + first + r) * 4;
                row[x * 4..x * 4 + 4].copy_from_slice(&s.data[from..from + 4]);
            }
        }
    });
    out
}

/// One axis of a transform without rotation: `output = source * scale + shift`.
#[derive(Clone, Copy, Debug)]
struct Axis {
    scale: f64,
    shift: f64,
    len: f64,
}

impl Axis {
    /// Moves both ends to whole pixels when they are closer than 1/1000 pixel. This removes
    /// the rounding noise of a chain of transforms.
    fn new(scale: f64, shift: f64, len: f64) -> Self {
        let (a, b) = (shift, shift + scale * len);
        let snap = |v: f64| if (v - v.round()).abs() < 1.0e-3 { v.round() } else { v };
        let (a, b) = (snap(a), snap(b));
        Self { scale: (b - a) / len, shift: a, len }
    }
}

struct AxisMap {
    /// The output columns come from the source rows.
    transposed: bool,
    x: Axis,
    y: Axis,
}

impl AxisMap {
    /// `None` when the transform has a rotation, a skew or perspective.
    fn new(map: &Homography, w: f64, h: f64) -> Option<Self> {
        const NOISE: f64 = 1.0e-4;
        let [a, b, c, d, e, f, ..] = map.0;
        if !map.is_affine(w, h) {
            return None;
        }
        if (b * h).abs() < NOISE && (d * w).abs() < NOISE {
            Some(Self { transposed: false, x: Axis::new(a, c, w), y: Axis::new(e, f, h) })
        } else if (a * w).abs() < NOISE && (e * h).abs() < NOISE {
            Some(Self { transposed: true, x: Axis::new(b, c, h), y: Axis::new(d, f, w) })
        } else {
            None
        }
        .filter(|m| m.x.scale != 0.0 && m.y.scale != 0.0)
    }

    fn is_copy(&self) -> bool {
        !self.transposed && [self.x, self.y].iter().all(|a| a.scale == 1.0 && a.shift.fract() == 0.0)
    }
}

/// The weights of the source pixels for each output pixel of one axis.
struct Taps {
    count: usize,
    start: Vec<u32>,
    weights: Vec<f32>,
    /// The part of the output pixel that the object covers.
    cover: Vec<f32>,
}

impl Taps {
    fn new(axis: Axis, first: i32, len: usize, src: usize, kernel: Kernel) -> Self {
        // The kernel covers one output pixel, or one source pixel when that is larger.
        let stretch = (1.0 / axis.scale.abs()).clamp(1.0, src as f64);
        let radius = kernel.radius() * stretch;
        let count = ((2.0 * radius).ceil() as usize + 1).min(src);
        let (lo_edge, hi_edge) = {
            let (a, b) = (axis.shift, axis.shift + axis.scale * axis.len);
            (a.min(b), a.max(b))
        };
        let mut out = Self { count, start: Vec::with_capacity(len), weights: vec![0.0; count * len], cover: Vec::with_capacity(len) };
        let mut row = vec![0.0f64; count];
        for (i, slot) in out.weights.chunks_exact_mut(count).enumerate() {
            let pos = first as f64 + i as f64;
            out.cover.push(((pos + 1.0).min(hi_edge) - pos.max(lo_edge)).clamp(0.0, 1.0) as f32);
            // The center of an edge pixel can be outside the source.
            let center = ((pos + 0.5 - axis.shift) / axis.scale).clamp(0.0, src as f64);
            let lo = (center - radius - 0.5).ceil() as i64;
            let hi = (center + radius - 0.5).floor() as i64;
            let last = src as i64 - 1;
            let start = lo.clamp(0, last).min(src as i64 - count as i64);
            row.fill(0.0);
            for j in lo..=hi {
                // A sample outside the source repeats the edge pixel.
                let slot = (j.clamp(0, last) - start).clamp(0, count as i64 - 1) as usize;
                row[slot] += kernel.at((j as f64 + 0.5 - center) / stretch);
            }
            let sum: f64 = row.iter().sum();
            for (o, w) in slot.iter_mut().zip(&row) {
                *o = (w / sum) as f32;
            }
            out.start.push(start as u32);
        }
        out
    }
}

/// Scales the source along the axes with a separable convolution.
fn scale(src: &Surface, opaque: bool, ax: Axis, ay: Axis, area: PixelRect, kernel: Kernel) -> Surface {
    /// Output rows that one task computes.
    const BAND: usize = 32;
    let (w, h) = (area.w as usize, area.h as usize);
    let tx = Taps::new(ax, area.x, w, src.w as usize, kernel);
    let ty = Taps::new(ay, area.y, h, src.h as usize, kernel);
    // Only this range of source columns is necessary.
    let first = tx.start.iter().copied().min().unwrap_or(0) as usize;
    let last = tx.start.iter().copied().max().unwrap_or(0) as usize + tx.count;
    let mut out = Surface::blank(area.w, area.h);
    out.data.par_chunks_mut(w * 4 * BAND).enumerate().for_each(|(b, band)| {
        let rows = band.len() / (w * 4);
        let starts = &ty.start[b * BAND..b * BAND + rows];
        let top = starts.iter().copied().min().unwrap_or(0) as usize;
        let bottom = starts.iter().copied().max().unwrap_or(0) as usize + ty.count;
        // Horizontal pass for all source rows of this band.
        let mut wide = vec![0.0f32; (bottom - top) * w * 4];
        let mut line = vec![0.0f32; (last - first) * 4];
        for (sy, dst) in (top..bottom).zip(wide.chunks_exact_mut(w * 4)) {
            let from = (sy * src.w as usize + first) * 4;
            let data = &src.data[from..from + line.len()];
            for (o, i) in line.chunks_exact_mut(4).zip((0..data.len()).step_by(4)) {
                o.copy_from_slice(&texel(data, i, opaque));
            }
            for (x, px) in dst.chunks_exact_mut(4).enumerate() {
                let at = (tx.start[x] as usize - first) * 4;
                let mut acc = [0.0f32; 4];
                for (k, p) in tx.weights[x * tx.count..(x + 1) * tx.count].iter().zip(line[at..].chunks_exact(4)) {
                    for (a, v) in acc.iter_mut().zip(p) {
                        *a += k * v;
                    }
                }
                px.copy_from_slice(&acc);
            }
        }
        // Vertical pass.
        let mut acc = vec![0.0f32; w * 4];
        for (r, row) in band.chunks_exact_mut(w * 4).enumerate() {
            let y = b * BAND + r;
            acc.fill(0.0);
            let from = ty.start[y] as usize - top;
            for (k, src_row) in ty.weights[y * ty.count..(y + 1) * ty.count].iter().zip(wide.chunks_exact(w * 4).skip(from)) {
                if *k != 0.0 {
                    for (a, v) in acc.iter_mut().zip(src_row) {
                        *a += k * v;
                    }
                }
            }
            for ((px, c), cx) in row.chunks_exact_mut(4).zip(acc.chunks_exact(4)).zip(&tx.cover) {
                store(px, [c[0], c[1], c[2], c[3]], cx * ty.cover[y]);
            }
        }
    });
    out
}

/// The shape of one output pixel in the source, ready for the samplers.
#[derive(Clone, Copy, Debug)]
struct Footprint {
    /// Weight of the average over the ellipse. 0 uses only the interpolation.
    average: f32,
    /// `a * u² + b * u * v + c * v²` is the squared distance from the center in kernel units.
    a: f64,
    b: f64,
    c: f64,
    /// Half height of the ellipse in source rows.
    reach: f64,
    /// Mip level for a draft.
    level: f32,
}

struct Sampler<'a> {
    img: &'a SourceImage,
    mips: Option<&'a [Surface]>,
    kernel: Kernel,
    cubic: bool,
    /// The kernel over the squared distance.
    radial: Vec<f32>,
    radial_scale: f64,
}

/// Entries in the table of the radial kernel.
const RADIAL: usize = 4096;

impl<'a> Sampler<'a> {
    fn new(img: &'a SourceImage, sampling: Sampling, detail: Detail) -> Self {
        let kernel = sampling.kernel();
        let r2 = kernel.radius() * kernel.radius();
        let radial = (0..RADIAL).map(|i| kernel.at(((i as f64 + 0.5) / RADIAL as f64 * r2).sqrt()) as f32).collect();
        Self {
            img,
            mips: (detail == Detail::Draft).then(|| img.mips()),
            kernel,
            cubic: matches!(kernel, Kernel::Cubic { .. }),
            radial,
            radial_scale: RADIAL as f64 / r2,
        }
    }

    /// Reads the derivatives `[du/dx, du/dy, dv/dx, dv/dy]` of the source position.
    fn footprint(&self, j: [f64; 4]) -> Footprint {
        // The squared half axes are the eigenvalues of J * transpose(J).
        let (p, q, r) = (j[0] * j[0] + j[1] * j[1], j[0] * j[2] + j[1] * j[3], j[2] * j[2] + j[3] * j[3]);
        let (mid, half) = ((p + r) / 2.0, (((p - r) / 2.0).powi(2) + q * q).sqrt());
        let (major2, minor2) = (mid + half, (mid - half).max(0.0));
        let level = (0.25 * (major2.max(1.0e-12) * minor2.max(1.0e-12)).log2()).clamp(0.0, 30.0) as f32;
        let average = (major2.sqrt() - 1.0) / 0.25;
        if !average.is_finite() || average <= 1.0e-3 || self.mips.is_some() {
            return Footprint { average: 0.0, a: 1.0, b: 0.0, c: 1.0, reach: 0.0, level };
        }
        // The kernel never gets smaller than one source pixel.
        let limit = (self.img.w().max(self.img.h()) as f64).powi(2);
        let (big, small) = (major2.clamp(1.0, limit), minor2.clamp(1.0, limit));
        // Direction of the major axis.
        let (ex, ey) = if q.abs() > 1.0e-12 * mid {
            let (x, y) = if p >= r { (major2 - r, q) } else { (q, major2 - p) };
            let n = x.hypot(y);
            (x / n, y / n)
        } else if p >= r {
            (1.0, 0.0)
        } else {
            (0.0, 1.0)
        };
        Footprint {
            average: average.min(1.0) as f32,
            a: ex * ex / big + ey * ey / small,
            b: 2.0 * ex * ey * (1.0 / big - 1.0 / small),
            c: ey * ey / big + ex * ex / small,
            reach: self.kernel.radius() * (big * ey * ey + small * ex * ex).sqrt(),
            level,
        }
    }

    /// The premultiplied color at a source position.
    fn sample(&self, u: f64, v: f64, f: &Footprint) -> [f32; 4] {
        if let Some(mips) = self.mips {
            return self.trilinear(mips, u, v, f.level);
        }
        if f.average >= 1.0 {
            return self.ellipse(u, v, f);
        }
        let near = self.interpolate(u, v);
        if f.average <= 0.0 {
            return near;
        }
        // Mix the two methods at a scale from 100 % to 80 %. This prevents a visible border
        // in an image with perspective.
        let far = self.ellipse(u, v, f);
        std::array::from_fn(|i| near[i] + (far[i] - near[i]) * f.average)
    }

    fn nearest(&self, u: f64, v: f64, px: &mut [u8]) {
        let s = &self.img.surface;
        // A position on the border can be outside by a rounding error.
        let (u, v) = (if u < 0.0 && u > -1.0e-6 { 0.0 } else { u }, if v < 0.0 && v > -1.0e-6 { 0.0 } else { v });
        if u >= 0.0 && v >= 0.0 && u < s.w as f64 && v < s.h as f64 {
            let i = (v as usize * s.w as usize + u as usize) * 4;
            px.copy_from_slice(&s.data[i..i + 4]);
        }
    }

    /// Interpolates between 2 x 2 or 4 x 4 pixels. A sample outside repeats the edge pixel.
    #[inline]
    fn interpolate(&self, u: f64, v: f64) -> [f32; 4] {
        let s = &self.img.surface;
        if !self.cubic {
            return bilinear(s, self.img.opaque, u, v);
        }
        let axis = |t: f64, len: u32| {
            let t = t.clamp(0.0, len as f64) - 0.5;
            let i = t.floor();
            let f = t - i;
            let at: [usize; 4] = std::array::from_fn(|k| (i as i64 + k as i64 - 1).clamp(0, len as i64 - 1) as usize);
            let w = [self.kernel.at(1.0 + f), self.kernel.at(f), self.kernel.at(1.0 - f), self.kernel.at(2.0 - f)];
            (at, w.map(|v| v as f32))
        };
        let ((xs, wx), (ys, wy)) = (axis(u, s.w), axis(v, s.h));
        let mut acc = [0.0f32; 4];
        for (y, ky) in ys.iter().zip(wy) {
            let row = y * s.w as usize;
            for (x, kx) in xs.iter().zip(wx) {
                let k = kx * ky;
                for (a, t) in acc.iter_mut().zip(texel(&s.data, (row + x) * 4, self.img.opaque)) {
                    *a += k * t;
                }
            }
        }
        acc
    }

    /// Averages all source pixels inside the ellipse of the footprint.
    fn ellipse(&self, u: f64, v: f64, f: &Footprint) -> [f32; 4] {
        let s = &self.img.surface;
        let (w, h) = (s.w as i64, s.h as i64);
        let (u, v) = (u.clamp(0.0, w as f64), v.clamp(0.0, h as f64));
        let r2 = self.kernel.radius() * self.kernel.radius();
        let y0 = ((v - f.reach - 0.5).ceil() as i64).max(0);
        let y1 = ((v + f.reach - 0.5).floor() as i64).min(h - 1);
        let mut acc = [0.0f32; 4];
        let mut sum = 0.0f32;
        for y in y0..=y1 {
            let dv = y as f64 + 0.5 - v;
            // The part of this row inside the ellipse: a * du² + b * dv * du + c * dv² < r².
            let (half_b, rest) = (f.b * dv * 0.5, f.c * dv * dv - r2);
            let disc = half_b * half_b - f.a * rest;
            if disc <= 0.0 {
                continue;
            }
            let (mid, half) = (-half_b / f.a, disc.sqrt() / f.a);
            let x0 = ((u + mid - half - 0.5).ceil() as i64).max(0);
            let x1 = ((u + mid + half - 0.5).floor() as i64).min(w - 1);
            if x1 < x0 {
                continue;
            }
            // The distance is quadratic in x, so two additions give the next value.
            let du = x0 as f64 + 0.5 - u;
            let mut q = (f.a * du * du + f.b * dv * du + f.c * dv * dv) * self.radial_scale;
            let mut dq = (f.a * (2.0 * du + 1.0) + f.b * dv) * self.radial_scale;
            let ddq = 2.0 * f.a * self.radial_scale;
            let from = (y * w + x0) as usize * 4;
            let row = &s.data[from..from + (x1 - x0 + 1) as usize * 4];
            for i in (0..row.len()).step_by(4) {
                let k = self.radial.get(q.max(0.0) as usize).copied().unwrap_or(0.0);
                q += dq;
                dq += ddq;
                sum += k;
                for (a, t) in acc.iter_mut().zip(texel(row, i, self.img.opaque)) {
                    *a += k * t;
                }
            }
        }
        if sum <= 1.0e-3 {
            return self.interpolate(u, v);
        }
        acc.map(|a| a / sum)
    }

    /// Mixes bilinear samples from two mip levels.
    fn trilinear(&self, mips: &[Surface], u: f64, v: f64, level: f32) -> [f32; 4] {
        let level = level.min(mips.len() as f32);
        let base = level as usize;
        let pick = |l: usize| {
            let s = if l == 0 { &self.img.surface } else { &mips[l - 1] };
            let (kx, ky) = (s.w as f64 / self.img.w() as f64, s.h as f64 / self.img.h() as f64);
            bilinear(s, self.img.opaque, u * kx, v * ky)
        };
        let near = pick(base);
        let t = level - base as f32;
        if t < 0.01 || base >= mips.len() {
            return near;
        }
        let far = pick(base + 1);
        std::array::from_fn(|i| near[i] + (far[i] - near[i]) * t)
    }
}

#[inline]
fn bilinear(s: &Surface, opaque: bool, u: f64, v: f64) -> [f32; 4] {
    let axis = |t: f64, len: u32| {
        let t = t.clamp(0.0, len as f64) - 0.5;
        let i = t.floor();
        let last = len as i64 - 1;
        ((i as i64).clamp(0, last) as usize, (i as i64 + 1).clamp(0, last) as usize, (t - i) as f32)
    };
    let ((x0, x1, fx), (y0, y1, fy)) = (axis(u, s.w), axis(v, s.h));
    let w = s.w as usize;
    let (a, b) = (texel(&s.data, (y0 * w + x0) * 4, opaque), texel(&s.data, (y0 * w + x1) * 4, opaque));
    let (c, d) = (texel(&s.data, (y1 * w + x0) * 4, opaque), texel(&s.data, (y1 * w + x1) * 4, opaque));
    std::array::from_fn(|i| {
        let (t, u) = (a[i] + (b[i] - a[i]) * fx, c[i] + (d[i] - c[i]) * fx);
        t + (u - t) * fy
    })
}

/// Half the size: each pixel is the average of 2 x 2 pixels.
fn half(s: &Surface) -> Surface {
    let mut out = Surface::blank(s.w.div_ceil(2), s.h.div_ceil(2));
    let (w, sw, sh) = (out.w as usize, s.w as usize, s.h as usize);
    out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        let (y0, y1) = (2 * y, (2 * y + 1).min(sh - 1));
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let (x0, x1) = (2 * x, (2 * x + 1).min(sw - 1));
            let mut acc = [0u32; 4];
            for i in [y0 * sw + x0, y0 * sw + x1, y1 * sw + x0, y1 * sw + x1] {
                let p = &s.data[i * 4..i * 4 + 4];
                let a = p[3] as u32;
                for k in 0..3 {
                    acc[k] += p[k] as u32 * a;
                }
                acc[3] += a;
            }
            if acc[3] > 0 {
                for k in 0..3 {
                    px[k] = ((acc[k] + acc[3] / 2) / acc[3]) as u8;
                }
                px[3] = ((acc[3] + 2) / 4) as u8;
            }
        }
    });
    out
}

/// The warp mesh as a net of small cells in document coordinates.
struct Grid {
    /// Mesh parameters of the grid lines.
    us: Vec<f64>,
    vs: Vec<f64>,
    /// Largest distance of two grid lines in mesh parameters.
    step: [f64; 2],
    /// Grid points in document coordinates, row by row.
    points: Vec<Point>,
}

impl Grid {
    /// Size of a cell in document pixels. The Newton steps correct the rest of the curve.
    const CELL: f64 = 6.0;
    const MAX_LINES: usize = 2048;

    fn new(mesh: &WarpMesh, map: &Homography) -> Result<Self, String> {
        let stride = 3 * mesh.columns() + 1;
        let placed: Option<Vec<Point>> = mesh.points.iter().map(|p| map.apply(p[0], p[1])).collect();
        let placed = placed.ok_or("The warp mesh and the perspective do not fit together")?;
        let dist = |a: Point, b: Point| (a[0] - b[0]).hypot(a[1] - b[1]);
        // The longest control polygon gives the number of cells for each column and each row.
        let longest = |patches: usize, across: usize, at: &dyn Fn(usize, usize) -> usize| -> Vec<f64> {
            (0..patches)
                .map(|p| {
                    (0..across)
                        .map(|k| (0..3).map(|i| dist(placed[at(3 * p + i, k)], placed[at(3 * p + i + 1, k)])).sum::<f64>())
                        .fold(0.0, f64::max)
                })
                .collect()
        };
        let cols = longest(mesh.columns(), 3 * mesh.rows() + 1, &|i, k| k * stride + i);
        let rows = longest(mesh.rows(), stride, &|i, k| i * stride + k);
        let us = grid_lines(&mesh.x_stops, &cols, Self::CELL, Self::MAX_LINES);
        let vs = grid_lines(&mesh.y_stops, &rows, Self::CELL, Self::MAX_LINES);
        let points: Option<Vec<Point>> = vs
            .par_iter()
            .flat_map_iter(|v| {
                us.iter().map(|u| {
                    let p = mesh.eval(*u, *v).p;
                    map.apply(p[0], p[1])
                })
            })
            .collect();
        let points = points.ok_or("The warp mesh and the perspective do not fit together")?;
        let widest = |l: &[f64]| l.windows(2).map(|w| w[1] - w[0]).fold(0.0, f64::max);
        Ok(Self { step: [widest(&us), widest(&vs)], us, vs, points })
    }

    /// The border of the mesh as a polygon.
    fn outline(&self) -> Vec<Point> {
        let (w, h) = (self.us.len(), self.vs.len());
        let at = |x: usize, y: usize| self.points[y * w + x];
        let mut out: Vec<Point> = (0..w).map(|x| at(x, 0)).collect();
        out.extend((1..h).map(|y| at(w - 1, y)));
        out.extend((0..w - 1).rev().map(|x| at(x, h - 1)));
        out.extend((1..h - 1).rev().map(|y| at(0, y)));
        out
    }

    /// The mesh parameters at the center of each pixel. NaN marks a pixel outside the mesh.
    /// Where the mesh folds, the last cell is on top.
    fn rasterize(&self, area: PixelRect) -> Vec<[f32; 2]> {
        const BAND: usize = 32;
        let (w, h) = (area.w as usize, area.h as usize);
        let (nx, ny) = (self.us.len() - 1, self.vs.len() - 1);
        let corners = |c: usize| {
            let (x, y) = (c % nx, c / nx);
            let i = y * (nx + 1) + x;
            [self.points[i], self.points[i + 1], self.points[i + nx + 2], self.points[i + nx + 1]]
        };
        let mut bins: Vec<Vec<u32>> = vec![Vec::new(); h.div_ceil(BAND)];
        for c in 0..nx * ny {
            let q = corners(c);
            let lo = q.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min) - area.y as f64;
            let hi = q.iter().map(|p| p[1]).fold(f64::NEG_INFINITY, f64::max) - area.y as f64;
            if hi < 0.0 || lo > h as f64 {
                continue;
            }
            let (b0, b1) = (lo.max(0.0) as usize / BAND, (hi as usize / BAND).min(bins.len() - 1));
            for bin in &mut bins[b0..=b1] {
                bin.push(c as u32);
            }
        }
        let mut out = vec![[f32::NAN; 2]; w * h];
        out.par_chunks_mut(w * BAND).zip(&bins).enumerate().for_each(|(b, (band, bin))| {
            let first = b * BAND;
            let rows = band.len() / w;
            for &c in bin {
                let q = corners(c as usize).map(|p| [p[0] - area.x as f64, p[1] - (area.y as f64 + first as f64)]);
                let (x, y) = (c as usize % nx, c as usize / nx);
                let (u0, u1, v0, v1) = (self.us[x], self.us[x + 1], self.vs[y], self.vs[y + 1]);
                let uv = [[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
                for t in [[0, 1, 2], [0, 2, 3]] {
                    fill_triangle(band, w, rows, t.map(|i| q[i]), t.map(|i| uv[i]));
                }
            }
        });
        out
    }
}

/// Divides each patch into cells of about `cell` pixels. The number of lines has a limit.
fn grid_lines(stops: &[f64], lengths: &[f64], cell: f64, max: usize) -> Vec<f64> {
    let wanted: f64 = lengths.iter().map(|l| (l / cell).ceil().max(2.0)).sum();
    let shrink = (max as f64 / wanted).min(1.0);
    let mut out = vec![0.0];
    for (p, len) in stops.windows(2).zip(lengths) {
        let n = (((len / cell).ceil().max(2.0) * shrink) as usize).max(1);
        out.extend((1..=n).map(|i| if i == n { p[1] } else { p[0] + (p[1] - p[0]) * i as f64 / n as f64 }));
    }
    out
}

fn fill_triangle(band: &mut [[f32; 2]], w: usize, rows: usize, p: [Point; 3], uv: [Point; 3]) {
    let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
    if area.abs() < 1.0e-12 {
        return;
    }
    let min = |k: usize| p[0][k].min(p[1][k]).min(p[2][k]);
    let max = |k: usize| p[0][k].max(p[1][k]).max(p[2][k]);
    let (x0, x1) = ((min(0) - 0.5).ceil().max(0.0), (max(0) - 0.5).floor().min(w as f64 - 1.0));
    let (y0, y1) = ((min(1) - 0.5).ceil().max(0.0), (max(1) - 0.5).floor().min(rows as f64 - 1.0));
    if x1 < x0 || y1 < y0 {
        return;
    }
    // Two triangles share each edge. The small tolerance leaves no hole between them.
    const EDGE: f64 = -1.0e-9;
    for y in y0 as usize..=y1 as usize {
        let py = y as f64 + 0.5;
        for x in x0 as usize..=x1 as usize {
            let px = x as f64 + 0.5;
            let b = ((px - p[0][0]) * (p[2][1] - p[0][1]) - (p[2][0] - p[0][0]) * (py - p[0][1])) / area;
            let c = ((p[1][0] - p[0][0]) * (py - p[0][1]) - (px - p[0][0]) * (p[1][1] - p[0][1])) / area;
            let a = 1.0 - b - c;
            if a >= EDGE && b >= EDGE && c >= EDGE {
                band[y * w + x] = std::array::from_fn(|k| (uv[0][k] * a + uv[1][k] * b + uv[2][k] * c) as f32);
            }
        }
    }
}

/// The mean of the known parameters around a pixel, first at a distance of 1, then 2.
fn neighbour(uv: &[[f32; 2]], w: usize, h: usize, x: usize, y: usize) -> Option<[f32; 2]> {
    for r in 1..=2usize {
        let mut best: Option<(usize, [f32; 2])> = None;
        for ny in y.saturating_sub(r)..=(y + r).min(h - 1) {
            for nx in x.saturating_sub(r)..=(x + r).min(w - 1) {
                let v = uv[ny * w + nx];
                let d = nx.abs_diff(x).pow(2) + ny.abs_diff(y).pow(2);
                if !v[0].is_nan() && best.is_none_or(|b| d < b.0) {
                    best = Some((d, v));
                }
            }
        }
        if let Some((_, v)) = best {
            return Some(v);
        }
    }
    None
}

#[cfg(test)]
mod tests;
