//! The displacement field: the common description of a free-form warp.
//!
//! A field gives for each output position `p` the source position `p + d(p)`. The values `d`
//! are stored on a grid. The nodes are at the centers of pixels, and the distance between
//! nodes is 1 pixel or more. Between the nodes the value is a bicubic interpolation, and
//! outside the grid it is the value of the nearest node.
//!
//! [`Field::to_bytes`] gives a compact form for project files, mesh files and smart filters.

use std::io::{Read, Write};
use std::sync::Arc;

use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use rayon::prelude::*;

use super::geom::{IRect, V2, v2};
use super::sampler::{Image, Texture, cubic_weights, pixel};

/// The automatic grid has at most this number of nodes (64 MB).
pub const AUTO_NODES: u64 = 8 << 20;
/// A file cannot have more nodes.
pub const MAX_NODES: u64 = 32 << 20;
/// The largest displacement in pixels.
pub const MAX_SHIFT: f32 = 1_000_000.0;
const MAX_STEP: u32 = 4096;

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    rect: IRect,
    step: u32,
    nx: usize,
    ny: usize,
    data: Arc<Vec<[f32; 2]>>,
    /// The sides of the image that do not move: a sum of the `PIN_...` values. The renderer
    /// keeps the source position inside these sides, so that a rounding error cannot make
    /// the edge of the image transparent.
    pub pins: u8,
}

pub const PIN_LEFT: u8 = 1;
pub const PIN_TOP: u8 = 2;
pub const PIN_RIGHT: u8 = 4;
pub const PIN_BOTTOM: u8 = 8;

fn node_count(pixels: u32, step: u32) -> usize {
    (pixels.max(1) - 1).div_ceil(step) as usize + 1
}

/// The smallest distance between nodes that keeps the grid inside [`AUTO_NODES`].
pub fn auto_step(rect: &IRect) -> u32 {
    let mut step = 1;
    while step < MAX_STEP && node_count(rect.w(), step) as u64 * node_count(rect.h(), step) as u64 > AUTO_NODES {
        step += 1;
    }
    step
}

impl Field {
    /// A field without displacement for the pixels in `rect`.
    pub fn identity(rect: IRect, step: u32) -> Result<Field, String> {
        if rect.is_empty() {
            return Err("The warp needs an area with at least one pixel".into());
        }
        if step == 0 || step > MAX_STEP {
            return Err(format!("The distance between mesh nodes must be between 1 and {MAX_STEP}"));
        }
        let (nx, ny) = (node_count(rect.w(), step), node_count(rect.h(), step));
        if nx as u64 * ny as u64 > MAX_NODES {
            return Err("The mesh has too many nodes".into());
        }
        Ok(Field { rect, step, nx, ny, data: Arc::new(vec![[0.0; 2]; nx * ny]), pins: 0 })
    }

    /// Makes a field from a function that gives the source position for an output position.
    /// A position that is not finite gives no displacement.
    pub fn from_map(rect: IRect, step: u32, f: impl Fn(V2) -> V2 + Sync) -> Result<Field, String> {
        let mut field = Field::identity(rect, step)?;
        let (nx, x0, y0, s) = (field.nx, rect.x0 as f64 + 0.5, rect.y0 as f64 + 0.5, step as f64);
        Arc::make_mut(&mut field.data).par_chunks_mut(nx).enumerate().for_each(|(j, row)| {
            for (i, d) in row.iter_mut().enumerate() {
                let p = v2(x0 + i as f64 * s, y0 + j as f64 * s);
                *d = shift(f(p) - p);
            }
        });
        Ok(field)
    }

    /// The pixels that the grid covers.
    pub fn rect(&self) -> IRect {
        self.rect
    }

    /// The distance between two nodes in pixels.
    pub fn step(&self) -> u32 {
        self.step
    }

    /// The number of nodes in one row and in one column.
    pub fn size(&self) -> (usize, usize) {
        (self.nx, self.ny)
    }

    pub fn nodes(&self) -> &[[f32; 2]] {
        &self.data
    }

    /// The nodes for a change. A field that shares its data gets its own copy first.
    pub fn nodes_mut(&mut self) -> &mut [[f32; 2]] {
        Arc::make_mut(&mut self.data).as_mut_slice()
    }

    pub fn is_identity(&self) -> bool {
        self.data.par_iter().all(|d| *d == [0.0; 2])
    }

    pub fn max_displacement(&self) -> f32 {
        self.data.par_iter().map(|d| d[0].hypot(d[1])).reduce(|| 0.0, f32::max)
    }

    /// The displacement at a document position.
    pub fn at(&self, p: V2) -> V2 {
        let s = 1.0 / self.step as f64;
        let d = self.at_grid(((p.x - 0.5 - self.rect.x0 as f64) * s) as f32, ((p.y - 0.5 - self.rect.y0 as f64) * s) as f32);
        v2(d[0] as f64, d[1] as f64)
    }

    /// The source position for an output position.
    pub fn source(&self, p: V2) -> V2 {
        p + self.at(p)
    }

    /// The displacement at a position in units of nodes.
    fn at_grid(&self, gx: f32, gy: f32) -> [f32; 2] {
        cubic_at(&self.data, self.nx, self.ny, gx, gy)
    }

    /// The displacement for a row of pixels. The first pixel has the document column `x0`.
    fn row(&self, y: i32, x0: i32, out: &mut [[f32; 2]]) {
        let (nx, ny) = (self.nx as i64, self.ny as i64);
        let first = x0 as i64 - self.rect.x0 as i64;
        let dy = y as i64 - self.rect.y0 as i64;
        if self.step == 1 {
            let row = &self.data[dy.clamp(0, ny - 1) as usize * self.nx..][..self.nx];
            for (i, d) in out.iter_mut().enumerate() {
                *d = row[(first + i as i64).clamp(0, nx - 1) as usize];
            }
            return;
        }
        let s = self.step as i64;
        let (j, wy) = stencil(dy as f32 / s as f32, self.ny);
        // The last stencil of a row starts four nodes before the end.
        let lo = (first.div_euclid(s) - 3).min(nx - 4).max(0) as usize;
        let hi = ((first + out.len() as i64).div_euclid(s) + 4).clamp(0, nx - 1) as usize;
        let mut column = vec![[0.0f32; 2]; (hi - lo + 1).max(4)];
        for (r, w) in wy.iter().enumerate().take(self.ny) {
            let row = &self.data[(j + r) * self.nx..][lo..=hi];
            for (c, n) in column.iter_mut().zip(row) {
                c[0] += w * n[0];
                c[1] += w * n[1];
            }
        }
        let phases: Vec<[f32; 4]> = (0..s).map(|k| cubic_weights(k as f32 / s as f32)).collect();
        for (k, d) in out.iter_mut().enumerate() {
            let x = first + k as i64;
            let cell = x.div_euclid(s) - 1;
            let (i, w) = if cell >= 0 && cell + 4 <= nx {
                (cell as usize, phases[x.rem_euclid(s) as usize])
            } else {
                stencil(x as f32 / s as f32, self.nx)
            };
            if let Some(c) = column.get(i.saturating_sub(lo)..).and_then(|c| c.first_chunk::<4>()) {
                *d = std::array::from_fn(|a| w[0] * c[0][a] + w[1] * c[1][a] + w[2] * c[2][a] + w[3] * c[3][a]);
            }
        }
    }

    /// The warp that applies `self` first and then `next` to the result.
    pub fn then(&self, next: &Field) -> Result<Field, String> {
        let rect = self.rect.union(&next.rect);
        let mut out = Field::from_map(rect, self.step.min(next.step), |p| self.source(next.source(p)))?;
        out.pins = self.pins & next.pins;
        Ok(out)
    }

    /// Scales all displacements. The factor 0 removes the warp.
    pub fn scaled(&self, k: f32) -> Field {
        let mut f = self.clone();
        f.nodes_mut().par_iter_mut().for_each(|d| *d = [d[0] * k, d[1] * k]);
        f
    }

    /// The same warp for an image with another size, for a mesh from another document.
    pub fn fitted(&self, rect: IRect, step: u32) -> Result<Field, String> {
        if rect.is_empty() {
            return Err("The warp needs an area with at least one pixel".into());
        }
        let (kx, ky) = (rect.w() as f64 / self.rect.w() as f64, rect.h() as f64 / self.rect.h() as f64);
        let mut f = Field::from_map(rect, step, |p| {
            let q = v2((p.x - rect.x0 as f64) / kx + self.rect.x0 as f64, (p.y - rect.y0 as f64) / ky + self.rect.y0 as f64);
            let d = self.at(q);
            p + v2(d.x * kx, d.y * ky)
        })?;
        f.pins = self.pins;
        Ok(f)
    }

    /// The field that reverses this warp. Where the warp folds the image, no exact inverse
    /// exists and the result is one of the possible positions.
    pub fn inverse(&self) -> Field {
        let guess = self.inverse_guess();
        let (nx, s) = (self.nx, self.step as f32);
        let mut out = Field { data: Arc::new(guess), ..self.clone() };
        Arc::make_mut(&mut out.data).par_chunks_mut(nx).enumerate().for_each(|(j, row)| {
            for (i, g) in row.iter_mut().enumerate() {
                let q = [i as f32, j as f32];
                let start = if g[0].is_nan() {
                    let d = self.at_grid(q[0], q[1]);
                    [q[0] - d[0] / s, q[1] - d[1] / s]
                } else {
                    [q[0] + g[0] / s, q[1] + g[1] / s]
                };
                let p = self.solve(q, start);
                *g = [(p[0] - q[0]) * s, (p[1] - q[1]) * s];
            }
        });
        out
    }

    /// Finds the position `p` with the source position `q`. All values are in units of nodes.
    fn solve(&self, q: [f32; 2], start: [f32; 2]) -> [f32; 2] {
        let inv = 1.0 / self.step as f32;
        let error = |p: [f32; 2]| {
            let d = self.at_grid(p[0], p[1]);
            [p[0] + d[0] * inv - q[0], p[1] + d[1] * inv - q[1]]
        };
        let size = |e: [f32; 2]| e[0].hypot(e[1]);
        let (mut p, mut e) = (start, error(start));
        for _ in 0..24 {
            let old = size(e);
            if old < 1e-4 {
                break;
            }
            // Newton step with the derivative of the interpolated map.
            let h = 0.25;
            let (a, b) = (error([p[0] + h, p[1]]), error([p[0] - h, p[1]]));
            let (c, d) = (error([p[0], p[1] + h]), error([p[0], p[1] - h]));
            let k = 0.5 / h;
            let j = [(a[0] - b[0]) * k, (c[0] - d[0]) * k, (a[1] - b[1]) * k, (c[1] - d[1]) * k];
            let det = j[0] * j[3] - j[1] * j[2];
            let mut t = if det.abs() > 1e-4 {
                [(j[3] * e[0] - j[1] * e[1]) / det, (j[0] * e[1] - j[2] * e[0]) / det]
            } else {
                e
            };
            let mut better = false;
            for _ in 0..6 {
                let trial = [p[0] - t[0], p[1] - t[1]];
                let te = error(trial);
                if size(te) < old {
                    (p, e, better) = (trial, te, true);
                    break;
                }
                t = [t[0] * 0.5, t[1] * 0.5];
            }
            if !better {
                break;
            }
        }
        p
    }

    /// Draws the cells of the grid at their source positions. Each node inside a drawn cell
    /// gets its output position. Other nodes stay NaN.
    fn inverse_guess(&self) -> Vec<[f32; 2]> {
        let (nx, ny, inv) = (self.nx, self.ny, 1.0 / self.step as f32);
        let mut out = vec![[f32::NAN; 2]; nx * ny];
        // A field with noise can have cells of any size. The limit keeps the time linear.
        let mut budget = 32 * (nx * ny) as i64 + 1024;
        for j in 0..ny.saturating_sub(1) {
            for i in 0..nx - 1 {
                let at = |a: usize, b: usize| self.data[(j + b) * nx + i + a];
                let d = [at(0, 0), at(1, 0), at(1, 1), at(0, 1)];
                if d.iter().all(|d| *d == [0.0; 2]) {
                    for k in [j * nx + i, j * nx + i + 1, (j + 1) * nx + i, (j + 1) * nx + i + 1] {
                        out[k] = [0.0; 2];
                    }
                    continue;
                }
                let out_pos = [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].map(|c| [i as f32 + c[0], j as f32 + c[1]]);
                let src: [[f32; 2]; 4] = std::array::from_fn(|k| [out_pos[k][0] + d[k][0] * inv, out_pos[k][1] + d[k][1] * inv]);
                for t in [[0, 1, 2], [0, 2, 3]] {
                    let (a, b, c) = (src[t[0]], src[t[1]], src[t[2]]);
                    let det = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
                    if det.abs() < 1e-9 || !det.is_finite() {
                        continue;
                    }
                    let lo = |k: usize| a[k].min(b[k]).min(c[k]).ceil().max(0.0) as usize;
                    let hi = |k: usize, n: usize| a[k].max(b[k]).max(c[k]).floor().min(n as f32 - 1.0);
                    let (x1, y1) = (hi(0, nx), hi(1, ny));
                    if x1 < 0.0 || y1 < 0.0 {
                        continue;
                    }
                    for y in lo(1)..=y1 as usize {
                        budget -= (x1 as i64 - lo(0) as i64 + 1).max(0) + 1;
                        if budget < 0 {
                            return out;
                        }
                        for x in lo(0)..=x1 as usize {
                            let (px, py) = (x as f32 - a[0], y as f32 - a[1]);
                            let u = (px * (c[1] - a[1]) - py * (c[0] - a[0])) / det;
                            let v = (py * (b[0] - a[0]) - px * (b[1] - a[1])) / det;
                            if u >= -1e-4 && v >= -1e-4 && u + v <= 1.0001 {
                                let o = |k: usize| {
                                    let (oa, ob, oc) = (out_pos[t[0]][k], out_pos[t[1]][k], out_pos[t[2]][k]);
                                    oa + u * (ob - oa) + v * (oc - oa)
                                };
                                let s = self.step as f32;
                                out[y * nx + x] = [(o(0) - x as f32) * s, (o(1) - y as f32) * s];
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// The largest difference between the bicubic and the bilinear interpolation. It is the
    /// second difference of the nodes, divided by 8, for each axis.
    fn overshoot(&self) -> f32 {
        if self.step == 1 {
            return 0.0;
        }
        let (nx, ny) = (self.nx, self.ny);
        let bend = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| (0..2).map(|k| (a[k] - 2.0 * b[k] + c[k]).abs()).fold(0.0, f32::max);
        let most = (0..ny)
            .into_par_iter()
            .map(|j| {
                let row = &self.data[j * nx..][..nx];
                let along = row.windows(3).map(|w| bend(w[0], w[1], w[2])).fold(0.0, f32::max);
                let across = if j >= 1 && j + 1 < ny {
                    (0..nx).map(|i| bend(self.data[(j - 1) * nx + i], row[i], self.data[(j + 1) * nx + i])).fold(0.0, f32::max)
                } else {
                    0.0
                };
                (along, across)
            })
            .reduce(|| (0.0, 0.0), |a, b| (a.0.max(b.0), a.1.max(b.1)));
        // The first axis runs over values that the second axis already changed.
        (most.0 + most.1) * 0.125 * 1.25
    }

    /// The output pixels that can show a part of the source rectangle `src`. The result is
    /// inside the rectangle of the field.
    pub fn bounds(&self, src: &IRect) -> IRect {
        if src.is_empty() {
            return IRect::EMPTY;
        }
        // The filter reads up to two pixels around a position.
        let m = 2.0 + self.overshoot();
        let (sx0, sy0) = (src.x0 as f32 - self.rect.x0 as f32 - m, src.y0 as f32 - self.rect.y0 as f32 - m);
        let (sx1, sy1) = (src.x1 as f32 - self.rect.x0 as f32 + m, src.y1 as f32 - self.rect.y0 as f32 + m);
        let (nx, ny, s) = (self.nx, self.ny, self.step as usize);
        let row_span = |j: usize| -> (usize, usize) {
            let j1 = (j + 1).min(ny - 1);
            let (mut lo, mut hi) = (usize::MAX, 0);
            for i in 0..nx {
                let i1 = (i + 1).min(nx - 1);
                let (mut a, mut b) = ([f32::MAX; 2], [f32::MIN; 2]);
                for (gi, gj) in [(i, j), (i1, j), (i, j1), (i1, j1)] {
                    let d = self.data[gj * nx + gi];
                    let p = [(gi * s) as f32 + d[0], (gj * s) as f32 + d[1]];
                    for k in 0..2 {
                        a[k] = a[k].min(p[k]);
                        b[k] = b[k].max(p[k]);
                    }
                }
                if a[0] <= sx1 && b[0] >= sx0 && a[1] <= sy1 && b[1] >= sy0 {
                    lo = lo.min(i);
                    hi = hi.max(i);
                }
            }
            (lo, hi)
        };
        let all = (0..ny)
            .into_par_iter()
            .filter_map(|j| Some((row_span(j), j)).filter(|((lo, _), _)| *lo != usize::MAX).map(|((lo, hi), j)| (lo, hi, j, j)))
            .reduce_with(|a, b| (a.0.min(b.0), a.1.max(b.1), a.2.min(b.2), a.3.max(b.3)));
        let Some((x0, x1, y0, y1)) = all else { return IRect::EMPTY };
        let at = |base: i32, n: usize| base.saturating_add(n.min(i32::MAX as usize) as i32);
        IRect::new(at(self.rect.x0, x0 * s), at(self.rect.y0, y0 * s), at(self.rect.x0, (x1 + 1) * s), at(self.rect.y0, (y1 + 1) * s))
            .intersect(&self.rect)
    }

    /// Warps an image. The result covers `region`.
    pub fn render<T: Texture>(&self, tex: &T, region: IRect) -> Image<T::Px> {
        let mut out = Image::new(region);
        self.render_into(tex, &mut out, region);
        out
    }

    /// Warps an image and writes only the pixels inside `region`.
    pub fn render_into<T: Texture>(&self, tex: &T, out: &mut Image<T::Px>, region: IRect) {
        let region = region.intersect(&out.rect);
        if region.is_empty() {
            return;
        }
        const BLOCK: usize = 16;
        let width = out.rect.w() as usize;
        let n = region.w() as usize;
        let left = (region.x0 - out.rect.x0) as usize;
        let start = (region.y0 - out.rect.y0) as usize * width;
        let end = (region.y1 - out.rect.y0) as usize * width;
        let (ox, oy) = tex.origin();
        let (tw, th) = tex.size();
        let side = |pin: u8, at: f32, free: f32| if self.pins & pin != 0 { at } else { free };
        let held = Held {
            tex,
            lo: [side(PIN_LEFT, 0.0, f32::MIN), side(PIN_TOP, 0.0, f32::MIN)],
            hi: [side(PIN_RIGHT, tw as f32 - 1.0, f32::MAX), side(PIN_BOTTOM, th as f32 - 1.0, f32::MAX)],
        };
        out.px[start..end].par_chunks_mut(width * BLOCK).enumerate().for_each(|(block, rows)| {
            let mut cur = vec![[0.0f32; 2]; n + 1];
            let mut below = vec![[0.0f32; 2]; n + 1];
            let y0 = region.y0 + (block * BLOCK) as i32;
            self.row(y0, region.x0, &mut cur);
            for (r, line) in rows.chunks_mut(width).enumerate() {
                let y = y0 + r as i32;
                self.row(y + 1, region.x0, &mut below);
                let sy = y as i64 - oy as i64;
                let sx = region.x0 as i64 - ox as i64;
                for (k, px) in line[left..left + n].iter_mut().enumerate() {
                    let (d, right, down) = (cur[k], cur[k + 1], below[k]);
                    let (cx, cy) = (sx + k as i64, sy);
                    let mut p = [cx as f32 + d[0], cy as f32 + d[1]];
                    let jx = [1.0 + right[0] - d[0], right[1] - d[1]];
                    let jy = [down[0] - d[0], 1.0 + down[1] - d[1]];
                    if self.pins != 0 && cx >= 0 && cy >= 0 && cx < tw as i64 && cy < th as i64 {
                        p = held.limit(p[0], p[1]);
                        *px = pixel(&held, p, jx, jy);
                    } else {
                        *px = pixel(tex, p, jx, jy);
                    }
                }
                std::mem::swap(&mut cur, &mut below);
            }
        });
    }

    /// Lines that show how the warp moves a regular grid. `spacing` is the size of one cell
    /// of the grid in pixels. Each line is a list of document positions.
    pub fn mesh_lines(&self, spacing: u32) -> Vec<Vec<(f32, f32)>> {
        let spacing = spacing.clamp(2, 1 << 16);
        // The lines need no more precision than a quarter of a cell.
        let coarse = self.with_step((spacing / 4).max(self.step).min(MAX_STEP));
        let inv = coarse.inverse();
        let r = self.rect;
        let sub = (spacing as f64 / 4.0).max(1.0);
        let point = |x: f64, y: f64| {
            let p = inv.source(v2(x, y));
            (p.x as f32, p.y as f32)
        };
        let positions = |a: i32, b: i32, step: f64| {
            let n = ((b as f64 - a as f64) / step).ceil().max(1.0) as usize;
            (0..=n).map(move |i| (a as f64 + i as f64 * step).min(b as f64))
        };
        let mut out: Vec<Vec<(f32, f32)>> = Vec::new();
        for x in positions(r.x0, r.x1, spacing as f64) {
            out.push(positions(r.y0, r.y1, sub).map(|y| point(x, y)).collect());
        }
        for y in positions(r.y0, r.y1, spacing as f64) {
            out.push(positions(r.x0, r.x1, sub).map(|x| point(x, y)).collect());
        }
        out
    }

    /// The same warp with another distance between nodes.
    pub fn with_step(&self, step: u32) -> Field {
        if step == self.step {
            return self.clone();
        }
        match Field::from_map(self.rect, step, |p| self.source(p)) {
            Ok(f) => Field { pins: self.pins, ..f },
            Err(_) => self.clone(),
        }
    }

    /// The field with fewer nodes, if the error at all nodes is at most `max_error` pixels.
    fn thinned(&self, factor: usize, max_error: f32) -> Option<Field> {
        let step = self.step.checked_mul(factor as u32).filter(|s| *s <= MAX_STEP)?;
        let mut f = Field::identity(self.rect, step).ok()?;
        f.pins = self.pins;
        let (cnx, cny) = (f.nx, f.ny);
        let nodes = f.nodes_mut();
        for j in 0..cny {
            for i in 0..cnx {
                nodes[j * cnx + i] = self.data[(j * factor).min(self.ny - 1) * self.nx + (i * factor).min(self.nx - 1)];
            }
        }
        let data = &f.data;
        let ok = (0..self.ny).into_par_iter().all(|j| {
            (0..self.nx).all(|i| {
                let a = self.data[j * self.nx + i];
                let b = cubic_at(data, cnx, cny, i as f32 / factor as f32, j as f32 / factor as f32);
                (a[0] - b[0]).abs() <= max_error && (a[1] - b[1]).abs() <= max_error
            })
        });
        ok.then_some(f)
    }

    /// Writes the field in a compact form. The error of each value is at most `max_error`
    /// pixels, and never less than 1/512 pixel. A smooth field with a larger limit needs
    /// fewer nodes.
    pub fn to_bytes(&self, max_error: f32) -> Vec<u8> {
        let spare = max_error - 0.5 / UNITS;
        let small = [8, 4, 2].into_iter().filter(|_| spare > 0.0).find_map(|k| self.thinned(k, spare));
        let f = small.as_ref().unwrap_or(self);
        let mut plain = Vec::with_capacity(f.data.len() * 2);
        for c in 0..2 {
            let q = |i: usize, j: usize| (f.data[j * f.nx + i][c] * UNITS).round() as i32;
            for j in 0..f.ny {
                for i in 0..f.nx {
                    let left = if i > 0 { q(i - 1, j) } else { 0 };
                    let up = if j > 0 { q(i, j - 1) } else { 0 };
                    let corner = if i > 0 && j > 0 { q(i - 1, j - 1) } else { 0 };
                    let r = q(i, j).wrapping_sub(left.wrapping_add(up).wrapping_sub(corner));
                    let mut z = ((r << 1) ^ (r >> 31)) as u32;
                    while z >= 0x80 {
                        plain.push(z as u8 | 0x80);
                        z >>= 7;
                    }
                    plain.push(z as u8);
                }
            }
        }
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        out.push(self.pins);
        out.extend_from_slice(&(f.step as u16).to_le_bytes());
        out.extend_from_slice(&f.rect.x0.to_le_bytes());
        out.extend_from_slice(&f.rect.y0.to_le_bytes());
        out.extend_from_slice(&f.rect.w().to_le_bytes());
        out.extend_from_slice(&f.rect.h().to_le_bytes());
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        // A write to memory cannot fail.
        let packed = enc.write_all(&plain).and_then(|()| enc.finish()).unwrap_or_default();
        let mut crc = flate2::Crc::new();
        crc.update(&out);
        crc.update(&packed);
        out.extend_from_slice(&crc.sum().to_le_bytes());
        out.extend_from_slice(&packed);
        out
    }

    /// Reads the form that [`Field::to_bytes`] writes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Field, String> {
        let bad = |what: &str| format!("The mesh data is not valid: {what}");
        if bytes.len() < HEADER || &bytes[..4] != MAGIC {
            return Err(bad("the header is missing"));
        }
        if bytes[4] != VERSION {
            return Err(bad("the version is not supported"));
        }
        let u32_at = |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
        let mut crc = flate2::Crc::new();
        crc.update(&bytes[..HEADER - 4]);
        crc.update(&bytes[HEADER..]);
        if crc.sum() != u32_at(HEADER - 4) {
            return Err(bad("the checksum is wrong"));
        }
        let step = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let (w, h) = (u32_at(16), u32_at(20));
        if w > 1 << 24 || h > 1 << 24 {
            return Err(bad("the size is too large"));
        }
        let rect = IRect::from_size(u32_at(8) as i32, u32_at(12) as i32, w, h);
        let mut f = Field::identity(rect, step).map_err(|e| bad(&e))?;
        if bytes[5] > 15 {
            return Err(bad("the flags are not supported"));
        }
        f.pins = bytes[5];
        let count = f.data.len();
        let mut plain = Vec::new();
        // One value needs at most five bytes. One more byte shows that the data is too long.
        DeflateDecoder::new(&bytes[HEADER..])
            .take(count as u64 * 10 + 1)
            .read_to_end(&mut plain)
            .map_err(|_| bad("the compressed data is damaged"))?;
        let mut pos = 0;
        let mut next = || -> Option<i32> {
            let mut z = 0u32;
            for shift in (0..35).step_by(7) {
                let b = *plain.get(pos)?;
                pos += 1;
                z |= ((b & 0x7f) as u32) << shift;
                if b < 0x80 {
                    return Some((z >> 1) as i32 ^ -((z & 1) as i32));
                }
            }
            None
        };
        let nx = f.nx;
        let nodes = f.nodes_mut();
        let mut above = vec![0i32; nx];
        for c in 0..2 {
            above.fill(0);
            for row in nodes.chunks_mut(nx) {
                let (mut left, mut corner) = (0i32, 0i32);
                for (d, up) in row.iter_mut().zip(above.iter_mut()) {
                    let r = next().ok_or_else(|| bad("the data ends too early"))?;
                    let q = r.wrapping_add(left.wrapping_add(*up).wrapping_sub(corner));
                    let value = q as f32 / UNITS;
                    if value.abs() > MAX_SHIFT {
                        return Err(bad("a displacement is too large"));
                    }
                    d[c] = value;
                    (corner, left) = (*up, q);
                    *up = q;
                }
            }
        }
        if pos != plain.len() {
            return Err(bad("the data is too long"));
        }
        Ok(f)
    }
}

/// An image whose pinned sides continue without end. A pixel that covers a large area next to
/// a pinned side then does not become transparent.
struct Held<'a, T> {
    tex: &'a T,
    lo: [f32; 2],
    hi: [f32; 2],
}

impl<T> Held<'_, T> {
    #[inline]
    fn limit(&self, x: f32, y: f32) -> [f32; 2] {
        [x.max(self.lo[0]).min(self.hi[0]), y.max(self.lo[1]).min(self.hi[1])]
    }
}

impl<T: Texture> Texture for Held<'_, T> {
    type Px = T::Px;

    fn origin(&self) -> (i32, i32) {
        self.tex.origin()
    }

    fn size(&self) -> (i32, i32) {
        self.tex.size()
    }

    fn exact(&self, x: i32, y: i32) -> T::Px {
        self.tex.exact(x, y)
    }

    #[inline]
    fn cubic(&self, x: f32, y: f32) -> [f32; 4] {
        let p = self.limit(x, y);
        self.tex.cubic(p[0], p[1])
    }

    #[inline]
    fn encode(&self, v: [f32; 4]) -> T::Px {
        self.tex.encode(v)
    }
}

const MAGIC: &[u8; 4] = b"RCWF";
const VERSION: u8 = 1;
const HEADER: usize = 28;
/// The compact form stores displacements in units of 1/256 pixel.
const UNITS: f32 = 256.0;

fn shift(d: V2) -> [f32; 2] {
    let c = |v: f64| if v.is_finite() { (v as f32).clamp(-MAX_SHIFT, MAX_SHIFT) } else { 0.0 };
    [c(d.x), c(d.y)]
}

/// The first node and the weights of the four nodes for a position along one axis.
///
/// A position outside the grid gives the value at the nearest end. In the first and the last
/// cell one node is missing. There the line through the last two nodes gives its value, so
/// that a constant slope stays exact up to the edge.
#[inline]
fn stencil(g: f32, n: usize) -> (usize, [f32; 4]) {
    if n < 2 {
        return (0, [1.0, 0.0, 0.0, 0.0]);
    }
    // The comparison also catches NaN.
    let g = if g > 0.0 { g.min((n - 1) as f32) } else { 0.0 };
    let cell = (g as usize).min(n - 2);
    let w = cubic_weights(g - cell as f32);
    if cell >= 1 && cell + 3 <= n {
        return (cell - 1, w);
    }
    let start = cell.saturating_sub(1).min(n.saturating_sub(4));
    let mut out = [0.0f32; 4];
    let at = cell - start;
    // The two nodes of the cell, and the outer nodes when they exist.
    out[at] += w[1];
    out[at + 1] += w[2];
    if cell >= 1 {
        out[at - 1] += w[0];
    } else {
        out[at] += 2.0 * w[0];
        out[at + 1] -= w[0];
    }
    if cell + 2 < n {
        out[at + 2] += w[3];
    } else {
        out[at + 1] += 2.0 * w[3];
        out[at] -= w[3];
    }
    (start, out)
}

/// Bicubic interpolation between nodes. The position is in units of nodes.
#[inline]
pub fn cubic_at(data: &[[f32; 2]], nx: usize, ny: usize, gx: f32, gy: f32) -> [f32; 2] {
    let ((ix, wx), (iy, wy)) = (stencil(gx, nx), stencil(gy, ny));
    let mut acc = [0.0f32; 2];
    for (r, wy) in wy.iter().enumerate().take(ny) {
        let row = &data[(iy + r) * nx + ix..];
        if nx >= 4
            && let Some(n) = row.first_chunk::<4>()
        {
            for k in 0..2 {
                acc[k] += wy * (wx[0] * n[0][k] + wx[1] * n[1][k] + wx[2] * n[2][k] + wx[3] * n[3][k]);
            }
        } else {
            for (wx, n) in wx.iter().zip(row).take(nx) {
                acc[0] += wy * wx * n[0];
                acc[1] += wy * wx * n[1];
            }
        }
    }
    acc
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Binary data as text for JSON parameters.
pub fn to_base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let v = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            out.push(if k <= c.len() { BASE64[(v >> (18 - 6 * k)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

pub fn from_base64(text: &str) -> Result<Vec<u8>, String> {
    let body = text.trim_end_matches('=');
    if text.len() - body.len() > 2 || body.len() % 4 == 1 {
        return Err("The text is not valid base64 data".into());
    }
    let mut out = Vec::with_capacity(body.len() / 4 * 3 + 2);
    let (mut bits, mut n) = (0u32, 0);
    for b in body.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("The text is not valid base64 data".into()),
        };
        bits = bits << 6 | v as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::sampler::{Edge, Rgba8Texture};
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::raster::Surface;

    fn picture(w: u32, h: u32) -> Surface {
        let mut s = Surface::blank(w, h);
        for y in 0..h {
            for x in 0..w {
                let a = if (x / 9 + y / 7) % 4 == 0 { 120 } else { 255 };
                s.set_pixel(x, y, Rgba8::new((x * 5) as u8, (y * 3 + x) as u8, (x ^ y) as u8, a));
            }
        }
        s
    }

    fn swirl(rect: IRect, step: u32, angle: f64) -> Field {
        let c = v2((rect.x0 + rect.x1) as f64 * 0.5, (rect.y0 + rect.y1) as f64 * 0.5);
        let r = rect.w().min(rect.h()) as f64 * 0.45;
        Field::from_map(rect, step, |p| {
            let v = p - c;
            let t = (1.0 - (v.len() / r).powi(2)).max(0.0);
            c + v.cmul(V2::polar(-angle * t * t))
        })
        .unwrap()
    }

    #[test]
    fn an_identity_field_gives_identical_pixels_for_each_grid() {
        let s = picture(61, 47);
        let tex = Rgba8Texture::new(&s, 3, -5, Edge::Transparent);
        let rect = IRect::from_size(3, -5, 61, 47);
        for step in [1, 2, 3, 8, 100] {
            let f = Field::identity(rect, step).unwrap();
            assert!(f.is_identity());
            assert_eq!(f.render(&tex, rect).into_surface().data, s.data, "step {step}");
        }
    }

    #[test]
    fn a_constant_field_moves_the_image_by_whole_pixels_without_loss() {
        let s = picture(40, 30);
        let tex = Rgba8Texture::new(&s, 0, 0, Edge::Transparent);
        for step in [1, 4] {
            let f = Field::from_map(IRect::new(0, 0, 40, 30), step, |p| p - v2(7.0, -4.0)).unwrap();
            let out = f.render(&tex, IRect::new(-10, -10, 60, 50));
            for y in -10..50 {
                for x in -10..60 {
                    let (sx, sy) = (x - 7, y + 4);
                    let want = if (0..40).contains(&sx) && (0..30).contains(&sy) {
                        let p = s.get_pixel(sx as u32, sy as u32);
                        [p.r, p.g, p.b, p.a]
                    } else {
                        [0; 4]
                    };
                    assert_eq!(out.get(x, y), want, "step {step} at {x}, {y}");
                }
            }
            assert_eq!(f.bounds(&IRect::new(10, 10, 12, 12)).intersect(&IRect::new(17, 6, 19, 8)), IRect::new(17, 6, 19, 8));
        }
    }

    #[test]
    fn interpolation_between_nodes_follows_a_smooth_map() {
        let rect = IRect::new(0, 0, 200, 160);
        let wave = |p: V2| v2(p.x + 9.0 * (p.y / 23.0).sin(), p.y + 7.0 * (p.x / 19.0 + p.y / 31.0).cos());
        let exact = Field::from_map(rect, 1, wave).unwrap();
        let coarse = Field::from_map(rect, 5, wave).unwrap();
        let mut worst = 0.0f64;
        for j in 0..150 {
            for i in 0..190 {
                let p = v2(i as f64 + 3.3, j as f64 + 4.8);
                worst = worst.max((exact.at(p) - coarse.at(p)).len());
            }
        }
        assert!(worst < 0.05, "{worst}");
        // The fast row function gives the same values as single positions.
        for (step, w, h) in [(5, 200, 160), (7, 200, 160), (64, 200, 130), (90, 100, 40), (90, 50, 40), (3, 1, 9)] {
            let f = Field::from_map(IRect::new(0, 0, w, h), step, wave).unwrap();
            for x0 in [-40, -10, 3, w - 2, w + 30] {
                for y in [-3, 0, 1, 17, h / 2, h - 1, h + 11] {
                    let mut row = vec![[0.0f32; 2]; w as usize + 30];
                    f.row(y, x0, &mut row);
                    for (i, d) in row.iter().enumerate() {
                        let q = f.at(v2((x0 + i as i32) as f64 + 0.5, y as f64 + 0.5));
                        let e = (q.x as f32 - d[0]).abs().max((q.y as f32 - d[1]).abs());
                        assert!(e < 1e-3, "step {step}, size {w} x {h}, row {y}, column {}", x0 + i as i32);
                    }
                }
            }
        }
    }

    #[test]
    fn composition_applies_the_first_warp_first() {
        let rect = IRect::new(0, 0, 120, 100);
        let a = swirl(rect, 1, 0.8);
        let b = Field::from_map(rect, 1, |p| v2(p.x * 0.9 + 3.0, p.y - 5.0)).unwrap();
        let ab = a.then(&b).unwrap();
        for p in [v2(30.0, 40.0), v2(60.5, 50.5), v2(80.0, 20.0)] {
            assert!((ab.source(p) - a.source(b.source(p))).len() < 1e-3);
            assert!((ab.source(p) - b.source(a.source(p))).len() > 0.5, "the order matters");
        }
        let id = Field::identity(rect, 1).unwrap();
        let same = a.then(&id).unwrap();
        assert!(same.nodes().iter().zip(a.nodes()).all(|(x, y)| (x[0] - y[0]).abs() < 1e-5 && (x[1] - y[1]).abs() < 1e-5));
    }

    #[test]
    fn the_inverse_reverses_the_warp() {
        let rect = IRect::new(-20, 10, 160, 150);
        for step in [1, 3] {
            let f = swirl(rect, step, 1.4);
            let g = f.inverse();
            let mut worst = 0.0f64;
            for j in 0..120 {
                for i in 0..160 {
                    let q = v2(-10.0 + i as f64, 20.0 + j as f64);
                    worst = worst.max((f.source(g.source(q)) - q).len());
                }
            }
            assert!(worst < 0.03, "step {step}: {worst}");
        }
        // The inverse of a move also exists for positions that have no cell of the grid.
        let m = Field::from_map(rect, 1, |p| p - v2(30.0, 12.0)).unwrap();
        for p in [v2(-19.0, 11.0), v2(100.0, 100.0)] {
            assert!((m.inverse().source(p) - (p + v2(30.0, 12.0))).len() < 1e-3);
        }
    }

    #[test]
    fn a_field_with_noise_has_an_inverse_without_panic() {
        let rect = IRect::new(0, 0, 40, 40);
        let f = Field::from_map(rect, 1, |p| v2((p.x * 7919.0).sin() * 500.0, (p.y * 104729.0 + p.x).cos() * 1e5)).unwrap();
        assert!(f.inverse().nodes().iter().all(|d| d[0].is_finite() && d[1].is_finite()));
        let nan = Field::from_map(rect, 1, |_| v2(f64::NAN, f64::INFINITY)).unwrap();
        assert!(nan.is_identity());
        assert!(Field::identity(IRect::EMPTY, 1).is_err());
        assert!(Field::identity(rect, 0).is_err());
        assert!(Field::identity(IRect::new(0, 0, i32::MAX, i32::MAX), 1).is_err());
    }

    #[test]
    fn the_compact_form_keeps_the_values_and_is_small() {
        let rect = IRect::new(-7, 5, 600, 400);
        let mut f = swirl(rect, 1, 1.2);
        f.pins = PIN_LEFT | PIN_BOTTOM;
        let exact = f.to_bytes(0.0);
        let back = Field::from_bytes(&exact).unwrap();
        assert_eq!((back.rect(), back.step(), back.pins), (rect, 1, PIN_LEFT | PIN_BOTTOM));
        let worst = |g: &Field| {
            let mut w = 0.0f64;
            for j in 0..rect.h() {
                for i in 0..rect.w() {
                    let p = v2(rect.x0 as f64 + i as f64 + 0.5, rect.y0 as f64 + j as f64 + 0.5);
                    w = w.max((g.at(p) - f.at(p)).x.abs()).max((g.at(p) - f.at(p)).y.abs());
                }
            }
            w
        };
        assert!(worst(&back) <= 1.0 / 512.0 + 1e-6, "{}", worst(&back));
        let small = f.to_bytes(1.0 / 16.0);
        let back = Field::from_bytes(&small).unwrap();
        assert!(back.step() > 1 && worst(&back) <= 1.0 / 16.0 + 1e-6, "step {} error {}", back.step(), worst(&back));
        assert!(small.len() * 4 < exact.len(), "{} and {} bytes", small.len(), exact.len());
        // A field without displacement needs almost no space.
        assert!(Field::identity(rect, 1).unwrap().to_bytes(0.0).len() < 700);
    }

    #[test]
    fn damaged_data_gives_an_error() {
        let bytes = swirl(IRect::new(0, 0, 24, 20), 2, 0.7).to_bytes(0.0);
        assert!(Field::from_bytes(&bytes).is_ok());
        for n in 0..bytes.len() {
            assert!(Field::from_bytes(&bytes[..n]).is_err(), "prefix {n}");
        }
        for i in 0..bytes.len() {
            for bit in 0..8 {
                let mut b = bytes.clone();
                b[i] ^= 1 << bit;
                assert!(Field::from_bytes(&b).is_err(), "byte {i} bit {bit}");
            }
        }
        // A correct checksum with false sizes.
        for (at, value) in [(6usize, 0u32), (16, 0), (16, 1 << 23), (20, u32::MAX), (16, 500)] {
            let mut b = bytes.clone();
            b[at..at + if at == 6 { 2 } else { 4 }].copy_from_slice(&value.to_le_bytes()[..if at == 6 { 2 } else { 4 }]);
            let mut crc = flate2::Crc::new();
            crc.update(&b[..HEADER - 4]);
            crc.update(&b[HEADER..]);
            b[HEADER - 4..HEADER].copy_from_slice(&crc.sum().to_le_bytes());
            assert!(Field::from_bytes(&b).is_err(), "{at} {value}");
        }
    }

    #[test]
    fn base64_has_the_standard_form() {
        for (plain, text) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(to_base64(plain.as_bytes()), text);
            assert_eq!(from_base64(text).unwrap(), plain.as_bytes());
        }
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(from_base64(&to_base64(&all)).unwrap(), all);
        for bad in ["A", "Zg===", "Zm9 ", "Zé==", "Zm=v"] {
            assert!(from_base64(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn mesh_lines_follow_the_image() {
        let rect = IRect::new(0, 0, 100, 60);
        let lines = Field::identity(rect, 1).unwrap().mesh_lines(20);
        assert_eq!(lines.len(), 6 + 4);
        assert!(lines[1].iter().all(|p| (p.0 - 20.0).abs() < 0.01));
        // A warp that moves the image to the right moves the lines to the right.
        let moved = Field::from_map(rect, 1, |p| p - v2(5.0, 0.0)).unwrap().mesh_lines(20);
        assert!(moved[1].iter().all(|p| (p.0 - 25.0).abs() < 0.01), "{:?}", moved[1]);
    }

    #[test]
    fn a_mesh_fits_an_image_with_another_size() {
        let f = swirl(IRect::new(0, 0, 100, 80), 1, 0.9);
        let big = f.fitted(IRect::new(10, 20, 210, 180), 1).unwrap();
        for p in [v2(40.0, 30.0), v2(55.5, 44.0)] {
            let want = f.source(p) * 2.0 + v2(10.0, 20.0);
            assert!((big.source(p * 2.0 + v2(10.0, 20.0)) - want).len() < 0.05);
        }
    }
}
