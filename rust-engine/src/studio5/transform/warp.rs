//! Affine and projective transforms of images and masks.
//!
//! The function selects the best way for a matrix:
//! - A whole-pixel move, a quarter turn and a mirror copy the pixels without a change.
//! - A scale parallel to the axes uses the separable resampling.
//! - All other transforms use a filter with the footprint of the result pixel in the source. So
//!   a reduced or a strongly tilted image has no moiré. The image edges are anti-aliased.

use std::sync::Arc;

use rayon::prelude::*;

use super::matrix::{Mat3, Pt, bounds, clip_box, clip_half_plane, rect_quad};
use super::resample::{Axis, Bytes, Floats, Gray, Image, Kernel, Method, Options, Source, run, run_details, snap, surface};
use super::upscale::{self, Enlarged};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::deep::DeepBuffer;
use crate::studio5::outline::{FillRule, fill_polygons};

/// An image and the position of its top left pixel.
#[derive(Clone, Debug)]
pub struct Placed<T> {
    pub image: T,
    pub x: i32,
    pub y: i32,
}

/// A range of result pixels: `x0..x1` and `y0..y1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub x0: i64,
    pub y0: i64,
    pub x1: i64,
    pub y1: i64,
}

impl Window {
    /// The canvas of a document.
    pub fn canvas(w: u32, h: u32) -> Self {
        Self { x0: 0, y0: 0, x1: w as i64, y1: h as i64 }
    }

    /// The largest area that a layer can have around a canvas. Layers keep the pixels outside of
    /// the canvas, and one side of a layer has at most [`MAX_DIM`] pixels.
    pub fn around(w: u32, h: u32) -> Self {
        let (mx, my) = ((MAX_DIM - w.min(MAX_DIM)) as i64 / 2, (MAX_DIM - h.min(MAX_DIM)) as i64 / 2);
        Self { x0: -mx, y0: -my, x1: w as i64 + mx, y1: h as i64 + my }
    }

    fn as_box(&self) -> (f64, f64, f64, f64) {
        (self.x0 as f64, self.y0 as f64, self.x1 as f64, self.y1 as f64)
    }
}

/// Computed pixels and their position.
struct Block<E> {
    x: i64,
    y: i64,
    w: usize,
    h: usize,
    data: Vec<E>,
}

/// The linear part of a matrix that only moves, mirrors, turns by 90 degrees or scales along
/// the axes.
struct Straight {
    /// The result x comes from the source y.
    swap: bool,
    sx: f64,
    sy: f64,
}

fn straight(m: &Mat3) -> Option<Straight> {
    if !m.is_affine() {
        return None;
    }
    let ([a, c, _], [b, d, _]) = (m.0[0], m.0[1]);
    // An error of 1e-9 moves no pixel of the largest image by more than 0.00002 pixels.
    if b.abs() <= 1e-9 && c.abs() <= 1e-9 && a != 0.0 && d != 0.0 {
        Some(Straight { swap: false, sx: a, sy: d })
    } else if a.abs() <= 1e-9 && d.abs() <= 1e-9 && b != 0.0 && c != 0.0 {
        Some(Straight { swap: true, sx: c, sy: b })
    } else {
        None
    }
}

/// True if the matrix copies pixels without a change of their values.
pub fn is_exact(m: &Mat3) -> bool {
    let whole = |v: f64| (v - v.round()).abs() < 1e-6;
    straight(m).is_some_and(|s| (s.sx.abs() - 1.0).abs() <= 1e-9 && (s.sy.abs() - 1.0).abs() <= 1e-9) && whole(m.0[0][2]) && whole(m.0[1][2])
}

/// Turns and mirrors pixels: `swap` exchanges the axes first, then `fx` and `fy` mirror.
fn permute<E: Copy + Send + Sync + Default>(src: &[E], n: usize, w: usize, h: usize, swap: bool, fx: bool, fy: bool) -> Vec<E> {
    let (ow, oh) = if swap { (h, w) } else { (w, h) };
    let mut out = vec![E::default(); ow * oh * n];
    out.par_chunks_mut(ow * n).enumerate().for_each(|(y, row)| {
        let sy = if fy { oh - 1 - y } else { y };
        if !swap && !fx {
            row.copy_from_slice(&src[sy * w * n..][..w * n]);
            return;
        }
        for (x, px) in row.chunks_exact_mut(n).enumerate() {
            let sx = if fx { ow - 1 - x } else { x };
            let i = if swap { sx * w + sy } else { sy * w + sx };
            px.copy_from_slice(&src[i * n..][..n]);
        }
    });
    out
}

/// A source after a turn or a mirror, for the scale step.
struct Turned<'a, S: Source> {
    base: &'a S,
    swap: bool,
    fx: bool,
    fy: bool,
}

impl<S: Source> Source for Turned<'_, S> {
    type Elem = S::Elem;
    const N: usize = S::N;
    const UNIT: f32 = S::UNIT;
    const LUMA: [f32; 4] = S::LUMA;

    fn size(&self) -> (usize, usize) {
        let (w, h) = self.base.size();
        if self.swap { (h, w) } else { (w, h) }
    }

    #[inline]
    fn at(&self, x: usize, y: usize) -> [f32; 4] {
        let (w, h) = self.size();
        let x = if self.fx { w - 1 - x } else { x };
        let y = if self.fy { h - 1 - y } else { y };
        if self.swap { self.base.at(y, x) } else { self.base.at(x, y) }
    }

    fn store(&self, p: &[f32; 4], out: &mut [S::Elem]) {
        self.base.store(p, out);
    }
}

/// Smaller copies of an image. Each level has half of the size of the level before it.
struct Levels(Vec<(usize, usize, Vec<[f32; 4]>)>);

impl Levels {
    fn new<S: Source>(src: &S, count: u32) -> Self {
        let mut list: Vec<(usize, usize, Vec<[f32; 4]>)> = Vec::new();
        for _ in 0..count {
            let (w, h) = list.last().map_or(src.size(), |l| (l.0, l.1));
            if w < 2 && h < 2 {
                break;
            }
            let (nw, nh) = (w.div_ceil(2), h.div_ceil(2));
            let mut px = vec![[0.0f32; 4]; nw * nh];
            {
                let last = list.last();
                let get = |x: usize, y: usize| {
                    let (x, y) = (x.min(w - 1), y.min(h - 1));
                    last.map_or_else(|| src.at(x, y), |l| l.2[y * w + x])
                };
                px.par_chunks_mut(nw).enumerate().for_each(|(y, row)| {
                    for (x, o) in row.iter_mut().enumerate() {
                        let p = [get(2 * x, 2 * y), get(2 * x + 1, 2 * y), get(2 * x, 2 * y + 1), get(2 * x + 1, 2 * y + 1)];
                        *o = std::array::from_fn(|i| (p[0][i] + p[1][i] + p[2][i] + p[3][i]) * 0.25);
                    }
                });
            }
            list.push((nw, nh, px));
        }
        Self(list)
    }
}

/// Kernel values for a fast lookup.
struct Table {
    values: Vec<f32>,
    support: f64,
}

const STEPS: f64 = 1024.0;

impl Table {
    fn new(k: Kernel) -> Self {
        let n = (k.support() * STEPS) as usize + 2;
        Self { values: (0..n).map(|i| k.eval(i as f64 / STEPS) as f32).collect(), support: k.support() }
    }

    #[inline]
    fn get(&self, x: f64) -> f32 {
        let p = x.abs() * STEPS;
        let i = p as usize;
        if i + 1 >= self.values.len() {
            return 0.0;
        }
        self.values[i] + (self.values[i + 1] - self.values[i]) * (p - i as f64) as f32
    }
}

/// The filter shape at one result pixel: the inverse of the footprint matrix, and its size.
struct Footprint {
    /// `[[a, b], [b, c]]` converts a distance in the source to a distance in the kernel.
    a: f64,
    b: f64,
    c: f64,
    /// Lengths of the long and the short axis in source pixels, at least 1.
    long: f64,
    short: f64,
    cos2: f64,
    sin2: f64,
}

/// `j` is the change of the source position for one result pixel. An enlargement has a
/// footprint of one source pixel, which gives a normal interpolation.
fn footprint(j: &[[f64; 2]; 2]) -> Footprint {
    let a = j[0][0] * j[0][0] + j[0][1] * j[0][1];
    let b = j[0][0] * j[1][0] + j[0][1] * j[1][1];
    let c = j[1][0] * j[1][0] + j[1][1] * j[1][1];
    let (mean, half) = ((a + c) * 0.5, (a - c) * 0.5);
    let diff = half.hypot(b);
    let long = (mean + diff).max(0.0).sqrt().max(1.0);
    let short = (mean - diff).max(0.0).sqrt().max(1.0);
    let (cos2, sin2) = if diff > 1e-12 * mean { (half / diff, b / diff) } else { (1.0, 0.0) };
    let mut f = Footprint { a: 0.0, b: 0.0, c: 0.0, long, short, cos2, sin2 };
    f.set(long, short);
    f
}

impl Footprint {
    fn set(&mut self, long: f64, short: f64) {
        let (i, k) = (1.0 / long, 1.0 / short);
        self.a = 0.5 * ((i + k) + (i - k) * self.cos2);
        self.c = 0.5 * ((i + k) - (i - k) * self.cos2);
        self.b = 0.5 * (i - k) * self.sin2;
        (self.long, self.short) = (long, short);
    }
}

/// The filtered source value around `(u, v)`. Positions outside of the image use the nearest
/// border pixel.
fn sample(at: &impl Fn(usize, usize) -> [f32; 4], w: usize, h: usize, u: f64, v: f64, f: &Footprint, table: &Table) -> [f32; 4] {
    let r = table.support;
    let mut sum = [0.0f32; 4];
    let mut total = 0.0f32;
    let fix = |p: i64, n: usize| p.clamp(0, n as i64 - 1) as usize;
    if f.b.abs() < 1e-9 {
        // The filter is a product of a row and a column.
        let (rx, ry) = (r / f.a, r / f.c);
        let (x0, x1) = ((u - rx - 0.5).ceil() as i64, (u + rx - 0.5).floor() as i64);
        let (y0, y1) = ((v - ry - 0.5).ceil() as i64, (v + ry - 0.5).floor() as i64);
        for y in y0..=y1 {
            let wy = table.get((y as f64 + 0.5 - v) * f.c);
            let sy = fix(y, h);
            for x in x0..=x1 {
                let k = wy * table.get((x as f64 + 0.5 - u) * f.a);
                let p = at(fix(x, w), sy);
                for i in 0..4 {
                    sum[i] += k * p[i];
                }
                total += k;
            }
        }
    } else {
        // The height of the filter: the largest dy with |a dx + b dy| <= r and |b dx + c dy| <= r.
        let det = f.a * f.c - f.b * f.b;
        let ry = r * (f.a.abs() + f.b.abs()) / det;
        let (y0, y1) = ((v - ry - 0.5).ceil() as i64, (v + ry - 0.5).floor() as i64);
        for y in y0..=y1 {
            let dy = y as f64 + 0.5 - v;
            let (p, q) = ((-r - f.b * dy) / f.a, (r - f.b * dy) / f.a);
            let (s, t) = ((-r - f.c * dy) / f.b, (r - f.c * dy) / f.b);
            let (lo, hi) = (p.max(s.min(t)), q.min(s.max(t)));
            let (x0, x1) = ((u + lo - 0.5).ceil() as i64, (u + hi - 0.5).floor() as i64);
            let sy = fix(y, h);
            for x in x0..=x1 {
                let dx = x as f64 + 0.5 - u;
                let k = table.get(f.a * dx + f.b * dy) * table.get(f.b * dx + f.c * dy);
                let p = at(fix(x, w), sy);
                for i in 0..4 {
                    sum[i] += k * p[i];
                }
                total += k;
            }
        }
    }
    if total.abs() < 1e-4 {
        return at(fix(u.floor() as i64, w), fix(v.floor() as i64, h));
    }
    sum.map(|s| s / total)
}

/// The largest filter length in pixels of one level. It limits the time near the horizon.
const LONGEST: f64 = 48.0;

/// The part of the source rectangle that is in front of the horizon and inside of the window,
/// as a polygon of the result.
fn coverage_polygon(w: f64, h: f64, m: &Mat3, window: &Window) -> Vec<Pt> {
    let mut p: Vec<Pt> = rect_quad(0.0, 0.0, w, h).to_vec();
    if !m.is_affine() {
        let reach = p.iter().map(|q| m.w_at(q.0, q.1).abs()).fold(0.0, f64::max);
        p = clip_half_plane(&p, m.0[2][0], m.0[2][1], m.0[2][2], reach * 1e-6);
    }
    let p: Vec<Pt> = p.iter().map(|q| m.apply(q.0, q.1)).collect();
    if p.iter().all(|q| q.0.is_finite() && q.1.is_finite()) { clip_box(&p, window.as_box()) } else { Vec::new() }
}

/// The general transform with a footprint filter.
fn general<S: Source>(src: &S, m: &Mat3, window: &Window, method: Method) -> Result<Option<Block<S::Elem>>, String> {
    let inverse = m.inverse().ok_or("The transform makes the image flat")?;
    let (w, h) = src.size();
    let polygon = coverage_polygon(w as f64, h as f64, m, window);
    if polygon.len() < 3 {
        return Ok(None);
    }
    let b = bounds(&polygon);
    let (x0, y0) = (snap(b.0).floor() as i64, snap(b.1).floor() as i64);
    let (ow, oh) = ((snap(b.2).ceil() as i64 - x0) as usize, (snap(b.3).ceil() as i64 - y0) as usize);
    if ow == 0 || oh == 0 {
        return Ok(None);
    }
    let local: Vec<(f32, f32)> = polygon.iter().map(|p| ((p.0 - x0 as f64) as f32, (p.1 - y0 as f64) as f32)).collect();
    let hard = method == Method::Nearest;
    let cover = if hard { Mask8::new(1, 1, 0) } else { fill_polygons(&[local], ow as u32, oh as u32, FillRule::NonZero) };
    // The smallest footprint axis over the result decides how many smaller copies are useful.
    let most = (0..=16)
        .flat_map(|i| (0..=16).map(move |k| (i, k)))
        .map(|(i, k)| (b.0 + (b.2 - b.0) * i as f64 / 16.0, b.1 + (b.3 - b.1) * k as f64 / 16.0))
        .filter(|p| inverse.w_at(p.0, p.1) > 0.0)
        .map(|p| footprint(&inverse.jacobian(p.0, p.1)).short)
        .filter(|v| v.is_finite())
        .fold(1.0, f64::max);
    let level_of = |short: f64| if short < 4.0 { 0 } else { (short.log2().floor() as i32 - 1).clamp(0, 12) as usize };
    let levels = Levels::new(src, if hard { 0 } else { level_of(most) as u32 });
    let table = Table::new(method.kernel());
    let mut data = vec![S::Elem::default(); ow * oh * S::N];
    data.par_chunks_mut(ow * S::N).enumerate().for_each(|(y, row)| {
        let fixed = m.is_affine().then(|| footprint(&inverse.jacobian(0.0, 0.0)));
        for (x, out) in row.chunks_exact_mut(S::N).enumerate() {
            let (px, py) = ((x as i64 + x0) as f64 + 0.5, (y as i64 + y0) as f64 + 0.5);
            let part = if hard { 255 } else { cover.data[y * ow + x] };
            let front = inverse.w_at(px, py) > 0.0;
            let (u, v) = inverse.apply(px, py);
            if part == 0 || !front || !u.is_finite() || !v.is_finite() {
                // A pixel at the edge can have its centre behind the horizon. It stays empty.
                src.store(&[0.0; 4], out);
                continue;
            }
            if hard {
                let inside = u >= 0.0 && v >= 0.0 && u < w as f64 && v < h as f64;
                src.store(&if inside { src.at(u as usize, v as usize) } else { [0.0; 4] }, out);
                continue;
            }
            // A pixel at the edge has its centre outside of the image. Move it to the border.
            let (u, v) = (u.clamp(0.0, w as f64), v.clamp(0.0, h as f64));
            let p = if method == Method::Area {
                area(src, &inverse, px, py, w, h)
            } else {
                let varying;
                let f = match &fixed {
                    Some(f) => f,
                    None => {
                        varying = footprint(&inverse.jacobian(px, py));
                        &varying
                    }
                };
                let level = level_of(f.short).min(levels.0.len());
                if level == 0 && f.long <= LONGEST {
                    sample(&|x, y| src.at(x, y), w, h, u, v, f, &table)
                } else {
                    let zoom = (1u64 << level) as f64;
                    let mut g = Footprint { ..*f };
                    g.set((f.long / zoom).clamp(1.0, LONGEST), (f.short / zoom).clamp(1.0, LONGEST));
                    if level == 0 {
                        sample(&|x, y| src.at(x, y), w, h, u, v, &g, &table)
                    } else {
                        let (lw, lh, px) = &levels.0[level - 1];
                        sample(&|x, y| px[y * lw + x], *lw, *lh, u / zoom, v / zoom, &g, &table)
                    }
                }
            };
            let k = part as f32 / 255.0;
            src.store(&p.map(|c| c * k), out);
        }
    });
    Ok(Some(Block { x: x0, y: y0, w: ow, h: oh, data }))
}

/// The mean of the source area below one result pixel, from a grid of samples.
fn area<S: Source>(src: &S, inverse: &Mat3, px: f64, py: f64, w: usize, h: usize) -> [f32; 4] {
    let f = footprint(&inverse.jacobian(px, py));
    let n = (f.long * 2.0).ceil().clamp(4.0, 32.0) as usize;
    let mut sum = [0.0f32; 4];
    for i in 0..n * n {
        let (dx, dy) = (((i % n) as f64 + 0.5) / n as f64 - 0.5, ((i / n) as f64 + 0.5) / n as f64 - 0.5);
        let (u, v) = inverse.apply(px + dx, py + dy);
        let p = src.at((u.max(0.0) as usize).min(w - 1), (v.max(0.0) as usize).min(h - 1));
        for c in 0..4 {
            sum[c] += p[c];
        }
    }
    sum.map(|v| v / (n * n) as f32)
}

fn transform<S: Image>(src: &S, m: &Mat3, window: &Window, o: &Options) -> Result<Option<Block<S::Elem>>, String> {
    if !m.is_finite() {
        return Err("The transform has values that are not finite numbers".into());
    }
    let (w, h) = src.size();
    if let Some(s) = straight(m) {
        let (tw, th) = if s.swap { (h, w) } else { (w, h) };
        let (fx, fy) = (s.sx < 0.0, s.sy < 0.0);
        let range = |t: f64, k: f64, n: usize| if k < 0.0 { (t + k * n as f64, t) } else { (t, t + k * n as f64) };
        let (ax, bx) = range(m.0[0][2], s.sx, tw);
        let (ay, by) = range(m.0[1][2], s.sy, th);
        let inside = |a: f64, b: f64, lo: i64, hi: i64| a >= lo as f64 - 1e-6 && b <= hi as f64 + 1e-6;
        if is_exact(m) && inside(ax, bx, window.x0, window.x1) && inside(ay, by, window.y0, window.y1) {
            let data = permute(src.raw(), S::N, w, h, s.swap, fx, fy);
            return Ok(Some(Block { x: ax.round() as i64, y: ay.round() as i64, w: tw, h: th, data }));
        }
        let method = o.method.resolve((s.sx * s.sy).abs().sqrt());
        let k = if method == Method::PreserveDetails { upscale::doublings(s.sx.abs().min(s.sy.abs())) } else { 0 };
        let x = Axis::new(tw, ax, bx, (window.x0, window.x1), method, k);
        let y = Axis::new(th, ay, by, (window.y0, window.y1), method, k);
        let (Some(x), Some(y)) = (x, y) else { return Ok(None) };
        let size = (x.origin, y.origin, x.len(), y.len());
        let data = if s.swap || fx || fy {
            let turned = Turned { base: src, swap: s.swap, fx, fy };
            if k > 0 { run_details(&turned, &x, &y, k, o.noise) } else { run(&turned, &x, &y) }
        } else if k > 0 {
            run_details(src, &x, &y, k, o.noise)
        } else {
            run(src, &x, &y)
        };
        return Ok(Some(Block { x: size.0, y: size.1, w: size.2, h: size.3, data }));
    }
    let centre = (w as f64 / 2.0, h as f64 / 2.0);
    let scale = m.mean_scale_at(centre.0, centre.1);
    // A turn without a scale has a small rounding error in its scale.
    let method = o.method.resolve(if (scale - 1.0).abs() < 1e-3 { 1.0 } else { scale });
    if method == Method::PreserveDetails && scale > 1.01 {
        // The enlarged copy needs 16 bytes for each pixel. Limit it to 320 MB.
        let room = (20_000_000.0 / (w * h) as f64).log2() / 2.0;
        let k = upscale::doublings(scale).min(room.max(0.0) as u32);
        if k > 0 {
            let large = Enlarged::full(src, k, o.noise);
            let zoom = (1u64 << k) as f64;
            // The pixel `j` of the source is the pixel `j * zoom` of the copy.
            let back = Mat3::translate((zoom - 1.0) / 2.0, (zoom - 1.0) / 2.0).then(&Mat3::scale(1.0 / zoom, 1.0 / zoom));
            return general(&large, &back.then(m), window, Method::Bicubic);
        }
    }
    general(src, m, window, method)
}

fn position<E>(b: &Block<E>) -> Result<(i32, i32), String> {
    let far = || "The transform moves the layer too far".to_string();
    Ok((i32::try_from(b.x).map_err(|_| far())?, i32::try_from(b.y).map_err(|_| far())?))
}

/// Transforms an image. `m` converts positions of the image to positions of the result, and the
/// result keeps the pixels in `window`. An image outside of the window gives one empty pixel.
pub fn transform_surface(src: &Surface, m: &Mat3, window: &Window, o: &Options) -> Result<Placed<Surface>, String> {
    Ok(match transform(&Bytes::new(src, o.linear)?, m, window, o)? {
        Some(b) => {
            let (x, y) = position(&b)?;
            Placed { image: surface(b.w, b.h, b.data), x, y }
        }
        None => Placed { image: Surface::blank(1, 1), x: 0, y: 0 },
    })
}

/// Transforms an image with floating point channels. See [`transform_surface`].
pub fn transform_deep(src: &DeepBuffer, m: &Mat3, window: &Window, o: &Options) -> Result<Placed<DeepBuffer>, String> {
    Ok(match transform(&Floats::new(src.w, src.h, &src.rgba, o.linear)?, m, window, o)? {
        Some(b) => {
            let (x, y) = position(&b)?;
            Placed { image: DeepBuffer { w: b.w as u32, h: b.h as u32, rgba: Arc::new(b.data) }, x, y }
        }
        None => Placed { image: DeepBuffer { w: 1, h: 1, rgba: Arc::new(vec![0.0; 4]) }, x: 0, y: 0 },
    })
}

/// Transforms a mask. The result fills `window`. `outside` is the value where the mask has no
/// pixels.
pub fn transform_mask(src: &Mask8, m: &Mat3, window: &Window, outside: u8, o: &Options) -> Result<Mask8, String> {
    let (w, h) = ((window.x1 - window.x0).max(1) as usize, (window.y1 - window.y0).max(1) as usize);
    let source = Gray::new(src, outside)?;
    let mut data = vec![source.blank(); w * h];
    if let Some(b) = transform(&source, m, window, o)? {
        let (x, y) = ((b.x - window.x0) as usize, (b.y - window.y0) as usize);
        for (r, row) in b.data.chunks(b.w).enumerate() {
            data[(y + r) * w + x..][..b.w].copy_from_slice(row);
        }
    }
    Ok(Mask8 { w: w as u32, h: h as u32, data })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    const WIDE: Window = Window { x0: -4000, y0: -4000, x1: 4000, y1: 4000 };

    fn picture(w: u32, h: u32) -> Surface {
        let mut s = Surface::new(w, h, Rgba8::black());
        for y in 0..h {
            for x in 0..w {
                let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
                let v = |f: f32| (127.5 + 100.0 * (f * 9.0).sin()) as u8;
                s.set_pixel(x, y, Rgba8::new(v(fx), v(fy + 1.0), v(fx + fy), 255));
            }
        }
        s
    }

    #[test]
    fn four_quarter_turns_give_the_same_bytes() {
        let src = picture(37, 20);
        let mut p = Placed { image: src.clone(), x: 5, y: -3 };
        for _ in 0..4 {
            let m = Mat3::translate(p.x as f64, p.y as f64).then(&Mat3::rotate_deg(90.0));
            assert!(is_exact(&m));
            p = transform_surface(&p.image, &m, &WIDE, &Options::default()).unwrap();
        }
        assert_eq!((p.x, p.y, p.image.w, p.image.h), (5, -3, 37, 20));
        assert_eq!(p.image.data, src.data);
        // One turn agrees with the base function.
        let one = transform_surface(&src, &Mat3::rotate_deg(90.0), &WIDE, &Options::default()).unwrap();
        assert_eq!((one.x, one.y), (-20, 0));
        assert_eq!(one.image.data, src.rotate_90_cw().data);
    }

    #[test]
    fn a_mirror_and_a_whole_pixel_move_copy_the_pixels() {
        let src = picture(11, 6);
        let m = Mat3::scale(-1.0, 1.0).then(&Mat3::translate(100.0, 7.0));
        let out = transform_surface(&src, &m, &WIDE, &Options::new(Method::Lanczos3)).unwrap();
        assert_eq!((out.x, out.y), (89, 7));
        assert!((0..11).all(|x| out.image.get_pixel(x, 3) == src.get_pixel(10 - x, 3)));
        // A window cuts the copy.
        let cut = transform_surface(&src, &Mat3::translate(-4.0, 2.0), &Window::canvas(5, 5), &Options::default()).unwrap();
        assert_eq!((cut.x, cut.y, cut.image.w, cut.image.h), (0, 2, 5, 3));
        assert_eq!(cut.image.get_pixel(1, 1), src.get_pixel(5, 1));
    }

    #[test]
    fn a_turn_and_the_opposite_turn_return_to_the_image() {
        let src = picture(120, 90);
        let m = Mat3::rotate_deg(17.0).about(60.0, 45.0);
        for method in [Method::Bicubic, Method::Lanczos3, Method::BicubicSharper] {
            let a = transform_surface(&src, &m, &WIDE, &Options::new(method)).unwrap();
            let back = Mat3::translate(a.x as f64, a.y as f64).then(&m.inverse().unwrap());
            let b = transform_surface(&a.image, &back, &WIDE, &Options::new(method)).unwrap();
            let (mut sum, mut n) = (0.0, 0);
            for y in 4..86 {
                for x in 4..116 {
                    let (p, q) = (src.get_pixel(x, y), b.image.get_pixel((x as i32 - b.x) as u32, (y as i32 - b.y) as u32));
                    assert_eq!(q.a, 255, "{method:?} at {x}, {y}");
                    sum += (p.r as f64 - q.r as f64).powi(2) + (p.g as f64 - q.g as f64).powi(2);
                    n += 2;
                }
            }
            let psnr = 10.0 * (65025.0 / (sum / n as f64)).log10();
            assert!(psnr > 45.0, "{method:?}: {psnr} dB");
        }
    }

    #[test]
    fn a_constant_image_stays_constant_in_all_transforms() {
        let c = Rgba8::new(200, 40, 90, 255);
        let src = Surface::new(50, 40, c);
        let quad = Mat3::quad_to_quad(&rect_quad(0.0, 0.0, 50.0, 40.0), &[(10.0, 5.0), (150.0, 40.0), (120.0, 90.0), (0.0, 60.0)]).unwrap();
        for m in [Mat3::rotate_deg(33.0), Mat3::scale(0.13, 0.4).then(&Mat3::rotate_deg(70.0)), Mat3::skew_deg(30.0, 0.0), quad] {
            for method in Method::ALL {
                let out = transform_surface(&src, &m, &WIDE, &Options::new(method)).unwrap();
                assert!(out.image.data.chunks(4).all(|p| p[3] == 0 || p[..3] == [c.r, c.g, c.b]), "{method:?} {m:?}");
                assert!(out.image.data.chunks(4).any(|p| p[3] == 255));
            }
        }
    }

    #[test]
    fn the_edges_of_a_turned_image_have_the_correct_area() {
        let src = Surface::new(40, 30, Rgba8::white());
        for deg in [10.0, 45.0, 81.0] {
            let out = transform_surface(&src, &Mat3::rotate_deg(deg), &WIDE, &Options::default()).unwrap();
            let sum: f64 = out.image.data.chunks(4).map(|p| p[3] as f64 / 255.0).sum();
            assert!((sum - 1200.0).abs() < 2.0, "{deg}: {sum}");
            assert!(out.image.data.chunks(4).any(|p| p[3] > 0 && p[3] < 255));
        }
    }

    #[test]
    fn a_reduced_and_turned_checkerboard_is_gray() {
        let mut src = Surface::new(600, 600, Rgba8::black());
        for y in 0..600 {
            for x in 0..600 {
                if (x + y) % 2 == 0 {
                    src.set_pixel(x, y, Rgba8::white());
                }
            }
        }
        let tilt = Mat3::quad_to_quad(&rect_quad(0.0, 0.0, 600.0, 600.0), &[(150.0, 0.0), (180.0, 0.0), (200.0, 120.0), (0.0, 120.0)]).unwrap();
        for m in [Mat3::scale(0.3, 0.3).then(&Mat3::rotate_deg(30.0)), Mat3::scale(0.07, 0.07).then(&Mat3::rotate_deg(12.0)), tilt] {
            for method in [Method::Automatic, Method::Bicubic, Method::Lanczos3, Method::Bilinear] {
                let out = transform_surface(&src, &m, &WIDE, &Options::new(method)).unwrap();
                for p in out.image.data.chunks(4).filter(|p| p[3] == 255) {
                    assert!((110..=145).contains(&p[0]), "{method:?}: {}", p[0]);
                }
            }
        }
    }

    #[test]
    fn a_scale_agrees_with_the_general_filter() {
        // The general filter with an axis-parallel matrix is the same as the separable filter.
        let src = picture(90, 70);
        let m = Mat3::scale(0.4, 0.55);
        let source = Bytes::new(&src, false).unwrap();
        let a = transform_surface(&src, &m, &WIDE, &Options::new(Method::Bicubic)).unwrap();
        let b = general(&source, &m, &WIDE, Method::Bicubic).unwrap().unwrap();
        assert_eq!((a.image.w as usize, a.image.h as usize), (b.w, b.h));
        for y in 6..b.h - 6 {
            for x in 6..b.w - 6 {
                let i = (y * b.w + x) * 4;
                assert!((a.image.data[i] as i32 - b.data[i] as i32).abs() <= 1);
            }
        }
    }

    #[test]
    fn masks_fill_the_window_and_use_the_outside_value() {
        let m = Mask8::new(10, 10, 255);
        let out = transform_mask(&m, &Mat3::translate(5.0, 0.0), &Window::canvas(20, 12), 0, &Options::default()).unwrap();
        assert_eq!((out.w, out.h), (20, 12));
        assert_eq!([out.get(4, 3), out.get(5, 3), out.get(14, 9), out.get(15, 3), out.get(7, 10)], [0, 255, 255, 0, 0]);
        let show = transform_mask(&Mask8::new(10, 10, 0), &Mat3::rotate_deg(45.0), &Window::canvas(9, 9), 255, &Options::default()).unwrap();
        assert!(show.data.contains(&0) && show.data.contains(&255));
    }

    #[test]
    fn invalid_and_extreme_transforms_give_no_panic() {
        let src = picture(30, 30);
        let o = Options::default();
        assert!(transform_surface(&src, &Mat3::scale(f64::NAN, 1.0), &WIDE, &o).is_err());
        assert!(transform_surface(&src, &Mat3([[1.0, 1.0, 0.0], [1.0, 1.0, 0.0], [0.0, 0.0, 1.0]]), &WIDE, &o).is_err());
        let far = transform_surface(&src, &Mat3::translate(1e12, 0.0), &WIDE, &o).unwrap();
        assert_eq!((far.image.w, far.image.h, far.image.get_pixel(0, 0).a), (1, 1, 0));
        let tiny = transform_surface(&src, &Mat3::scale(1e-3, 1e-3), &WIDE, &o).unwrap();
        assert_eq!((tiny.image.w, tiny.image.h), (1, 1));
        let huge = transform_surface(&src, &Mat3::scale(1e6, 1e6), &Window::canvas(64, 64), &o).unwrap();
        assert_eq!((huge.image.w, huge.image.h), (64, 64));
        // A horizon that crosses the image.
        let horizon = Mat3([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.05, 0.0, 1.0]]);
        let out = transform_surface(&src, &horizon, &Window::canvas(500, 500), &o).unwrap();
        assert!(out.image.w <= 500 && out.image.h <= 500 && out.image.data.chunks(4).any(|p| p[3] == 255));
    }
}
