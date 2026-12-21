//! A floating point image with the pixel code that many filters share: conversion, parallel
//! rows, sampling between pixels, and inverse mapping.
//!
//! Colors are premultiplied with alpha unless a name says "straight". Transparent pixels
//! then add nothing to an average, so a blur makes no dark or colored edges.

use rayon::prelude::*;

use super::super::registry::FilterContext;
use crate::rt_core::color::PixelFormat;
use crate::rt_core::raster::Surface;
use crate::studio5::deep::DeepBuffer;

/// One RGBA pixel. The range 0..1 is the range of an 8-bit channel.
pub type Px = [f32; 4];

/// An image with `N` channels for each pixel.
#[derive(Clone, Debug)]
pub struct Buf<const N: usize> {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[f32; N]>,
}

pub type Img = Buf<4>;
pub type Plane = Buf<1>;

/// The pixel outside the image that a filter reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    /// The nearest pixel at the edge.
    Repeat,
    /// The pixel from the opposite side.
    Wrap,
    /// A transparent pixel.
    Transparent,
    /// The reflection of the image.
    Mirror,
}

impl Edge {
    /// The index inside `0..n` for any index. `None` means a transparent pixel.
    #[inline]
    pub fn index(self, i: i64, n: usize) -> Option<usize> {
        let m = n as i64;
        if (0..m).contains(&i) {
            return Some(i as usize);
        }
        match self {
            Edge::Repeat => Some(i.clamp(0, m - 1) as usize),
            Edge::Wrap => Some(i.rem_euclid(m) as usize),
            Edge::Transparent => None,
            Edge::Mirror => {
                let k = i.rem_euclid(2 * m);
                Some(if k < m { k } else { 2 * m - 1 - k } as usize)
            }
        }
    }
}

impl<const N: usize> Buf<N> {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![[0.0; N]; w * h] }
    }

    #[inline]
    pub fn row(&self, y: usize) -> &[[f32; N]] {
        &self.px[y * self.w..(y + 1) * self.w]
    }

    /// The row with the nearest index inside the image.
    #[inline]
    pub fn row_clamped(&self, y: isize) -> &[[f32; N]] {
        self.row(y.clamp(0, self.h as isize - 1) as usize)
    }

    /// Builds an image with one call of `f` for each row. The rows run in parallel.
    pub fn from_rows(ctx: &FilterContext, w: usize, h: usize, f: impl Fn(usize, &mut [[f32; N]]) + Sync) -> Result<Self, String> {
        let mut out = Self::new(w, h);
        each_row(ctx, &mut out.px, w, f)?;
        Ok(out)
    }

    /// Changes each pixel without its neighbors.
    pub fn map<const M: usize>(&self, f: impl Fn([f32; N]) -> [f32; M] + Sync) -> Buf<M> {
        let mut out = Buf::<M>::new(self.w, self.h);
        out.px.par_chunks_mut(self.w).zip(self.px.par_chunks(self.w)).for_each(|(o, i)| {
            for (o, i) in o.iter_mut().zip(i) {
                *o = f(*i);
            }
        });
        out
    }
}

/// Runs `f(y, row)` for each row in parallel. After a cancel the remaining rows stay unchanged
/// and the function returns an error.
pub fn each_row<T: Send>(ctx: &FilterContext, data: &mut [T], w: usize, f: impl Fn(usize, &mut [T]) + Sync) -> Result<(), String> {
    data.par_chunks_mut(w.max(1)).enumerate().for_each(|(y, row)| {
        if !ctx.cancelled() {
            f(y, row);
        }
    });
    ctx.check()
}

/// Reads one straight 8-bit pixel as a premultiplied pixel.
#[inline(always)]
pub fn load(p: &[u8]) -> Px {
    let a = p[3] as f32 / 255.0;
    let m = a * (1.0 / 255.0);
    [p[0] as f32 * m, p[1] as f32 * m, p[2] as f32 * m, a]
}

/// Writes a premultiplied pixel as a straight 8-bit pixel. A pixel without alpha becomes
/// transparent black.
#[inline(always)]
pub fn store(p: Px, out: &mut [u8]) {
    let a = p[3];
    let a8 = (a * 255.0 + 0.5) as u8;
    if a8 == 0 {
        out.copy_from_slice(&[0; 4]);
        return;
    }
    let k = 255.0 / a;
    out[0] = (p[0] * k + 0.5) as u8;
    out[1] = (p[1] * k + 0.5) as u8;
    out[2] = (p[2] * k + 0.5) as u8;
    out[3] = a8;
}

/// Writes a color with values from 0 to 1 into the first three bytes.
#[inline(always)]
pub fn store_rgb(c: [f32; 3], out: &mut [u8]) {
    for (o, v) in out.iter_mut().zip(c) {
        *o = (v * 255.0 + 0.5) as u8;
    }
}

#[inline]
pub fn byte(v: f32) -> u8 {
    (v * 255.0 + 0.5) as u8
}

/// The straight color of a premultiplied pixel. A transparent pixel gives black.
#[inline(always)]
pub fn unpremul(p: Px) -> [f32; 3] {
    let k = if p[3] > 0.0 { 1.0 / p[3] } else { 0.0 };
    [p[0] * k, p[1] * k, p[2] * k]
}

/// The luminance of a color, with the weights of the engine (Rec. 601).
#[inline(always)]
pub fn luma(r: f32, g: f32, b: f32) -> f32 {
    0.299 * r + 0.587 * g + 0.114 * b
}

pub fn surface_from(w: usize, h: usize, data: Vec<u8>) -> Surface {
    debug_assert_eq!(data.len(), w * h * 4);
    Surface { w: w as u32, h: h as u32, fmt: PixelFormat::rgba8(), data }
}

/// Builds an 8-bit image with one call of `f` for each row. The rows run in parallel.
pub fn surface_rows(ctx: &FilterContext, w: usize, h: usize, f: impl Fn(usize, &mut [u8]) + Sync) -> Result<Surface, String> {
    let mut data = vec![0u8; w * h * 4];
    each_row(ctx, &mut data, w * 4, f)?;
    Ok(surface_from(w, h, data))
}

/// Changes the color of each pixel. The function gets the straight color as 0..1 and the
/// position. The alpha stays.
pub fn map_color(ctx: &FilterContext, s: &Surface, f: impl Fn([f32; 3], usize, usize) -> [f32; 3] + Sync) -> Result<Surface, String> {
    let w = s.w as usize;
    surface_rows(ctx, w, s.h as usize, |y, row| {
        for (x, (o, i)) in row.chunks_exact_mut(4).zip(s.data[y * w * 4..].chunks_exact(4)).enumerate() {
            let c = f([i[0] as f32 / 255.0, i[1] as f32 / 255.0, i[2] as f32 / 255.0], x, y);
            store_rgb(c, &mut o[..3]);
            o[3] = i[3];
        }
    })
}

impl Img {
    /// Reads an 8-bit image with straight alpha.
    pub fn premul(s: &Surface) -> Img {
        let (w, h) = (s.w as usize, s.h as usize);
        let mut out = Img::new(w, h);
        out.px.par_chunks_mut(w).zip(s.data.par_chunks(w * 4)).for_each(|(o, i)| {
            for (o, i) in o.iter_mut().zip(i.chunks_exact(4)) {
                *o = load(i);
            }
        });
        out
    }

    /// Reads an 8-bit image and keeps the straight color, also of transparent pixels.
    pub fn straight(s: &Surface) -> Img {
        let (w, h) = (s.w as usize, s.h as usize);
        let mut out = Img::new(w, h);
        out.px.par_chunks_mut(w).zip(s.data.par_chunks(w * 4)).for_each(|(o, i)| {
            for (o, i) in o.iter_mut().zip(i.chunks_exact(4)) {
                *o = [i[0], i[1], i[2], i[3]].map(|v| v as f32 / 255.0);
            }
        });
        out
    }

    /// Writes an 8-bit image with straight alpha.
    pub fn surface(&self) -> Surface {
        let mut data = vec![0u8; self.w * self.h * 4];
        data.par_chunks_mut(self.w * 4).zip(self.px.par_chunks(self.w)).for_each(|(o, i)| {
            for (o, i) in o.chunks_exact_mut(4).zip(i) {
                store(*i, o);
            }
        });
        surface_from(self.w, self.h, data)
    }

    pub fn from_deep(d: &DeepBuffer) -> Img {
        let (w, h) = (d.w as usize, d.h as usize);
        let mut out = Img::new(w, h);
        out.px.par_chunks_mut(w).zip(d.rgba.par_chunks(w * 4)).for_each(|(o, i)| {
            for (o, i) in o.iter_mut().zip(i.chunks_exact(4)) {
                let a = i[3];
                *o = [i[0] * a, i[1] * a, i[2] * a, a];
            }
        });
        out
    }

    pub fn deep(&self) -> DeepBuffer {
        let mut rgba = vec![0.0f32; self.w * self.h * 4];
        rgba.par_chunks_mut(self.w * 4).zip(self.px.par_chunks(self.w)).for_each(|(o, i)| {
            for (o, i) in o.chunks_exact_mut(4).zip(i) {
                let c = unpremul(*i);
                o.copy_from_slice(&[c[0], c[1], c[2], i[3]]);
            }
        });
        DeepBuffer { w: self.w as u32, h: self.h as u32, rgba: rgba.into() }
    }

    /// The luminance of the straight color, times alpha.
    pub fn luma_plane(&self) -> Plane {
        self.map(|p| [luma(p[0], p[1], p[2])])
    }
}

/// Reads pixels between the pixel centers. The center of the first pixel is at (0.5, 0.5).
#[derive(Clone, Copy)]
pub struct Sampler<'a> {
    pub img: &'a Img,
    pub edge: Edge,
}

/// The weights of the four pixels of a Catmull-Rom interpolation. `t` is 0..1.
#[inline(always)]
fn cubic_weights(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [0.5 * (2.0 * t2 - t - t3), 0.5 * (2.0 - 5.0 * t2 + 3.0 * t3), 0.5 * (t + 4.0 * t2 - 3.0 * t3), 0.5 * (t3 - t2)]
}

/// Integer and fraction of a coordinate. A very large coordinate or one that is not finite
/// gives a valid position too.
#[inline(always)]
fn split(v: f32) -> (i64, f32) {
    if v.abs() < 1e9 {
        let f = v.floor();
        (f as i64, v - f)
    } else {
        (v.clamp(-1e9, 1e9) as i64, 0.0)
    }
}

impl Sampler<'_> {
    #[inline]
    fn at(&self, x: i64, y: i64) -> Px {
        match (self.edge.index(x, self.img.w), self.edge.index(y, self.img.h)) {
            (Some(x), Some(y)) => self.img.px[y * self.img.w + x],
            _ => [0.0; 4],
        }
    }

    #[inline]
    pub fn bilinear(&self, x: f32, y: f32) -> Px {
        let ((ix, fx), (iy, fy)) = (split(x - 0.5), split(y - 0.5));
        let (w, h) = (self.img.w as i64, self.img.h as i64);
        let [a, b, c, d] = if ix >= 0 && iy >= 0 && ix + 1 < w && iy + 1 < h {
            let i = (iy * w + ix) as usize;
            let (top, bottom) = (&self.img.px[i..i + 2], &self.img.px[i + w as usize..i + w as usize + 2]);
            [top[0], top[1], bottom[0], bottom[1]]
        } else {
            [self.at(ix, iy), self.at(ix + 1, iy), self.at(ix, iy + 1), self.at(ix + 1, iy + 1)]
        };
        let (wa, wb, wc, wd) = ((1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy);
        let mut o = [0.0; 4];
        for i in 0..4 {
            o[i] = a[i] * wa + b[i] * wb + c[i] * wc + d[i] * wd;
        }
        o
    }

    /// Catmull-Rom interpolation. The result stays between the four nearest pixels, so sharp
    /// edges get no halos.
    #[inline]
    pub fn cubic(&self, x: f32, y: f32) -> Px {
        let ((ix, fx), (iy, fy)) = (split(x - 0.5), split(y - 0.5));
        if fx == 0.0 && fy == 0.0 {
            return self.at(ix, iy);
        }
        let (wx, wy) = (cubic_weights(fx), cubic_weights(fy));
        let (w, h) = (self.img.w as i64, self.img.h as i64);
        let mut g = [[[0.0f32; 4]; 4]; 4];
        if ix >= 1 && iy >= 1 && ix + 2 < w && iy + 2 < h {
            let mut i = ((iy - 1) * w + ix - 1) as usize;
            for r in &mut g {
                r.copy_from_slice(&self.img.px[i..i + 4]);
                i += w as usize;
            }
        } else {
            for (j, r) in g.iter_mut().enumerate() {
                for (i, p) in r.iter_mut().enumerate() {
                    *p = self.at(ix - 1 + i as i64, iy - 1 + j as i64);
                }
            }
        }
        let mut o = [0.0f32; 4];
        for (r, wy) in g.iter().zip(wy) {
            for c in 0..4 {
                o[c] += (r[0][c] * wx[0] + r[1][c] * wx[1] + r[2][c] * wx[2] + r[3][c] * wx[3]) * wy;
            }
        }
        for c in 0..4 {
            let (a, b, d, e) = (g[1][1][c], g[1][2][c], g[2][1][c], g[2][2][c]);
            o[c] = o[c].clamp(a.min(b).min(d.min(e)), a.max(b).max(d.max(e)));
        }
        o
    }
}

/// Builds an image by inverse mapping. `map(x, y)` gives the source position for an output
/// position. Both positions are in pixels of this image, and the center of the first pixel is
/// at (0.5, 0.5).
///
/// Where the mapping makes the image smaller, the function takes more samples for each output
/// pixel, so fine detail does not alias.
pub fn warp(ctx: &FilterContext, src: &Img, edge: Edge, map: impl Fn(f32, f32) -> (f32, f32) + Sync) -> Result<Surface, String> {
    warp_with(ctx, src, edge, &map, |p, _, _, _| p)
}

/// Like [`warp`]. `finish(pixel, source_x, source_y, output_index)` changes each result.
pub fn warp_with(
    ctx: &FilterContext,
    src: &Img,
    edge: Edge,
    map: impl Fn(f32, f32) -> (f32, f32) + Sync,
    finish: impl Fn(Px, f32, f32, usize) -> Px + Sync,
) -> Result<Surface, String> {
    const ROWS: usize = 8;
    let (w, h) = (src.w, src.h);
    let win = ctx.window_for(w, h);
    let sampler = Sampler { img: src, edge };
    let mut data = vec![0u8; w * h * 4];
    each_row(ctx, &mut data, w * 4 * ROWS, |chunk, out| {
        let y0 = chunk * ROWS;
        let n = out.len() / (w * 4);
        if y0 + n <= win.y0 || y0 >= win.y1 || win.x0 >= win.x1 {
            return;
        }
        // Source positions for the rows of this chunk and one more row on each side.
        let cols = win.x1 - win.x0 + 2;
        let pos_row = |y: isize| -> Vec<(f32, f32)> {
            (0..cols).map(|i| map(win.x0 as f32 + i as f32 - 0.5, y as f32 + 0.5)).collect()
        };
        let mut above = pos_row(y0 as isize - 1);
        let mut here = pos_row(y0 as isize);
        for (j, row) in out.chunks_exact_mut(w * 4).enumerate() {
            let y = y0 + j;
            let below = pos_row(y as isize + 1);
            if (win.y0..win.y1).contains(&y) {
                for x in win.x0..win.x1 {
                    let i = x - win.x0 + 1;
                    let (sx, sy) = here[i];
                    let nx = steps(here[i - 1], here[i], here[i + 1]);
                    let ny = steps(above[i], here[i], below[i]);
                    let p = if nx * ny == 1 {
                        sampler.cubic(sx, sy)
                    } else {
                        let mut sum = [0.0f32; 4];
                        for b in 0..ny {
                            for a in 0..nx {
                                let (u, v) = map(x as f32 + (a as f32 + 0.5) / nx as f32, y as f32 + (b as f32 + 0.5) / ny as f32);
                                let p = sampler.bilinear(u, v);
                                for c in 0..4 {
                                    sum[c] += p[c];
                                }
                            }
                        }
                        sum.map(|v| v / (nx * ny) as f32)
                    };
                    store(finish(p, sx, sy, y * w + x), &mut row[x * 4..x * 4 + 4]);
                }
            }
            above = here;
            here = below;
        }
    })?;
    Ok(surface_from(w, h, data))
}

/// The number of samples between two output pixels. The smaller one of the two neighbor
/// distances counts, so a jump of the mapping (the seam of polar coordinates) adds none.
#[inline]
fn steps(before: (f32, f32), here: (f32, f32), after: (f32, f32)) -> usize {
    let d = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs().max((a.1 - b.1).abs());
    let s = d(before, here).min(d(here, after));
    if s <= 1.3 { 1 } else { (s.ceil() as usize).min(6) }
}

/// Mixes two pixels. `t` = 0 gives `a`.
#[inline(always)]
pub fn lerp(a: Px, b: Px, t: f32) -> Px {
    let mut o = [0.0; 4];
    for i in 0..4 {
        o[i] = a[i] + (b[i] - a[i]) * t;
    }
    o
}

/// A smooth step from 0 at `a` to 1 at `b`.
#[inline]
pub fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = if b > a { ((x - a) / (b - a)).clamp(0.0, 1.0) } else { (x >= b) as u8 as f32 };
    t * t * (3.0 - 2.0 * t)
}

/// Puts a straight color over a premultiplied pixel. `a` is the opacity.
#[inline]
pub fn over(p: Px, c: [f32; 3], a: f32) -> Px {
    let k = 1.0 - a;
    [p[0] * k + c[0] * a, p[1] * k + c[1] * a, p[2] * k + c[2] * a, p[3] * k + a]
}

pub fn rgb_f(c: [u8; 3]) -> [f32; 3] {
    c.map(|v| v as f32 / 255.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn noise(w: u32, h: u32) -> Surface {
        let mut s = Surface::blank(w, h);
        let mut n = 7u32;
        for v in s.data.iter_mut() {
            n = n.wrapping_mul(1664525).wrapping_add(1013904223);
            *v = (n >> 24) as u8;
        }
        s
    }

    #[test]
    fn eight_bit_pixels_survive_the_float_image() {
        let mut s = Surface::blank(256, 256);
        for a in 0..256u32 {
            for v in 0..256u32 {
                s.set_pixel(v, a, Rgba8::new(v as u8, 255 - v as u8, (v / 2) as u8, a as u8));
            }
        }
        let back = Img::premul(&s).surface();
        for a in 1..256u32 {
            for v in 0..256u32 {
                assert_eq!(back.get_pixel(v, a), s.get_pixel(v, a));
            }
        }
        assert_eq!(back.get_pixel(9, 0), Rgba8::transparent());
        let deep = DeepBuffer::from_surface(&s);
        let d = Img::from_deep(&deep).deep();
        assert!(d.rgba.iter().zip(deep.rgba.iter()).skip(256 * 4).all(|(a, b)| (a - b).abs() < 1e-6));
    }

    #[test]
    fn an_edge_gives_a_valid_index_for_each_position() {
        let at = |e: Edge| (-7..=9).map(|i| e.index(i, 3).map_or(-1, |v| v as i32)).collect::<Vec<_>>();
        assert_eq!(at(Edge::Repeat), [0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 2, 2, 2, 2, 2, 2, 2]);
        assert_eq!(at(Edge::Wrap), [2, 0, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2, 0, 1, 2, 0]);
        assert_eq!(at(Edge::Mirror), [0, 0, 1, 2, 2, 1, 0, 0, 1, 2, 2, 1, 0, 0, 1, 2, 2]);
        assert_eq!(at(Edge::Transparent), [-1, -1, -1, -1, -1, -1, -1, 0, 1, 2, -1, -1, -1, -1, -1, -1, -1]);
    }

    #[test]
    fn the_identity_mapping_and_whole_pixel_shifts_are_exact() {
        let mut s = noise(23, 17);
        for p in s.data.chunks_exact_mut(4) {
            p[3] |= 1;
        }
        let img = Img::premul(&s);
        let ctx = FilterContext::default();
        assert_eq!(warp(&ctx, &img, Edge::Repeat, |x, y| (x, y)).unwrap().data, s.data);
        let moved = warp(&ctx, &img, Edge::Wrap, |x, y| (x - 5.0, y + 3.0)).unwrap();
        for y in 0..17 {
            for x in 0..23 {
                assert_eq!(moved.get_pixel(x, y), s.get_pixel((x + 18) % 23, (y + 3) % 17));
            }
        }
    }

    #[test]
    fn a_smaller_image_is_an_average_and_does_not_alias() {
        // One-pixel stripes at 1/4 of the size: an even gray, not a moiré pattern.
        let mut s = Surface::blank(128, 128);
        for y in 0..128 {
            for x in 0..128 {
                let v = if x % 2 == 0 { 0 } else { 255 };
                s.set_pixel(x, y, Rgba8::new(v, v, v, 255));
            }
        }
        let out = warp(&FilterContext::default(), &Img::premul(&s), Edge::Repeat, |x, y| (x * 4.0, y * 4.0)).unwrap();
        for x in 2..30 {
            let v = out.get_pixel(x, 10).r;
            assert!((96..=160).contains(&v), "{x}: {v}");
        }
    }

    #[test]
    fn positions_that_are_not_finite_do_not_panic() {
        let img = Img::premul(&noise(5, 4));
        for e in [Edge::Repeat, Edge::Wrap, Edge::Transparent, Edge::Mirror] {
            let s = Sampler { img: &img, edge: e };
            for v in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 1e30, -1e30, 2.5] {
                s.bilinear(v, 1.0);
                s.cubic(1.0, v);
            }
        }
    }
}
