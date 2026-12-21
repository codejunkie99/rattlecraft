//! Moves, scales and turns the pixels of a layer for one frame, and scales a finished frame.
//!
//! All filters work with premultiplied color, so the color of a transparent pixel never shows.

use rayon::prelude::*;

use crate::rt_core::color::{PixelFormat, Rgba8};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};

/// An affine map: `x' = a x + c y + e` and `y' = b x + d y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Affine {
    pub const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    pub fn translate(x: f64, y: f64) -> Affine {
        Affine { e: x, f: y, ..Self::IDENTITY }
    }

    /// Scales by the factors (`sx`, `sy`), then turns clockwise. The point (`x`, `y`) stays.
    pub fn about(x: f64, y: f64, sx: f64, sy: f64, degrees: f64) -> Affine {
        let (sin, cos) = sin_cos(degrees);
        let linear = Affine { a: cos * sx, b: sin * sx, c: -sin * sy, d: cos * sy, e: 0.0, f: 0.0 };
        Affine::translate(x, y).after(linear).after(Affine::translate(-x, -y))
    }

    /// The map that applies `first` and then `self`.
    pub fn after(self, first: Affine) -> Affine {
        let (x, y) = self.apply(first.e, first.f);
        Affine {
            a: self.a * first.a + self.c * first.b,
            b: self.b * first.a + self.d * first.b,
            c: self.a * first.c + self.c * first.d,
            d: self.b * first.c + self.d * first.d,
            e: x,
            f: y,
        }
    }

    pub fn apply(self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }

    /// `None` when the map has no area, for example with the scale 0.
    pub fn inverse(self) -> Option<Affine> {
        let det = self.a * self.d - self.b * self.c;
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let (a, b, c, d) = (self.d / det, -self.b / det, -self.c / det, self.a / det);
        Some(Affine { a, b, c, d, e: -(a * self.e + c * self.f), f: -(b * self.e + d * self.f) })
    }

    /// The distance in whole pixels, when the map only moves the picture by whole pixels.
    pub fn whole_translation(self) -> Option<(i32, i32)> {
        let near = |v: f64, w: f64| (v - w).abs() < 1e-9;
        let whole = |v: f64| (v.abs() < 2.0e9 && (v - v.round()).abs() < 1e-6).then(|| v.round() as i32);
        if near(self.a, 1.0) && near(self.d, 1.0) && near(self.b, 0.0) && near(self.c, 0.0) {
            Some((whole(self.e)?, whole(self.f)?))
        } else {
            None
        }
    }

    /// The smallest box around the image of a rectangle: left, top, right, bottom.
    pub fn bounds(self, [x0, y0, x1, y1]: [f64; 4]) -> [f64; 4] {
        let p = [self.apply(x0, y0), self.apply(x1, y0), self.apply(x0, y1), self.apply(x1, y1)];
        let min = |f: fn(&(f64, f64)) -> f64| p.iter().map(f).fold(f64::INFINITY, f64::min);
        let max = |f: fn(&(f64, f64)) -> f64| p.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
        [min(|q| q.0), min(|q| q.1), max(|q| q.0), max(|q| q.1)]
    }
}

/// Exact values for quarter turns, so that a turn by 90 degrees only moves pixels.
fn sin_cos(degrees: f64) -> (f64, f64) {
    let d = degrees.rem_euclid(360.0);
    match d {
        0.0 => (0.0, 1.0),
        90.0 => (1.0, 0.0),
        180.0 => (0.0, -1.0),
        270.0 => (-1.0, 0.0),
        _ => d.to_radians().sin_cos(),
    }
}

/// The largest number of samples in each direction of one target pixel.
const MAX_SAMPLES: f64 = 64.0;

/// The number of samples for one target pixel. A smaller picture needs more samples, because
/// each target pixel covers more than one source pixel.
fn samples(inv: &Affine) -> (u32, u32) {
    let n = |x: f64, y: f64| (x.hypot(y) - 1e-6).ceil().clamp(1.0, MAX_SAMPLES) as u32;
    (n(inv.a, inv.b), n(inv.c, inv.d))
}

/// The target pixels of row `y` whose source position is inside a box. `inv` maps the target
/// to the source.
fn row_span(inv: &Affine, y: f64, range: (i64, i64), size: (f64, f64)) -> (i64, i64) {
    let (mut lo, mut hi) = (range.0 as f64, range.1 as f64);
    // A target pixel can touch the source when its center is not farther away than this.
    let reach = |p: f64, q: f64| (p.abs() + q.abs()) / 2.0 + 1.0;
    for (k, base, r, limit) in [
        (inv.a, inv.c * y + inv.e, reach(inv.a, inv.c), size.0),
        (inv.b, inv.d * y + inv.f, reach(inv.b, inv.d), size.1),
    ] {
        // -r <= k (x + 0.5) + base <= limit + r
        if k.abs() < 1e-12 {
            if base < -r || base > limit + r {
                return (range.0, range.0);
            }
            continue;
        }
        let (p, q) = ((-r - base) / k - 0.5, (limit + r - base) / k - 0.5);
        lo = lo.max(p.min(q).floor());
        hi = hi.min(p.max(q).ceil() + 1.0);
    }
    if hi <= lo { (range.0, range.0) } else { (lo as i64, hi as i64) }
}

/// Draws `src` through the map `m` with bilinear samples and soft edges.
///
/// `clip` is the part of the target that can show: left, top, right, bottom. The result is the
/// picture and its position, or `None` when nothing is inside `clip`.
pub fn warp_surface(src: &Surface, m: Affine, clip: [i64; 4]) -> Option<(Surface, i32, i32)> {
    let inv = m.inverse()?;
    let b = m.bounds([0.0, 0.0, src.w as f64, src.h as f64]);
    let x0 = (b[0].floor() as i64 - 1).max(clip[0]);
    let y0 = (b[1].floor() as i64 - 1).max(clip[1]);
    let x1 = (b[2].ceil() as i64 + 1).min(clip[2]).min(x0.saturating_add(MAX_DIM as i64));
    let y1 = (b[3].ceil() as i64 + 1).min(clip[3]).min(y0.saturating_add(MAX_DIM as i64));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let mut data = vec![0u8; w * h * 4];
    let (nx, ny) = samples(&inv);
    let (sw, sh) = (src.w as i64, src.h as i64);
    let stride = src.w as usize * 4;
    let scale = 1.0 / (nx * ny) as f32;
    data.par_chunks_mut(w * 4).enumerate().for_each(|(row, out)| {
        let y = (y0 + row as i64) as f64;
        let (from, to) = row_span(&inv, y + 0.5, (x0, x1), (sw as f64, sh as f64));
        for x in from..to {
            let mut sum = [0.0f32; 4];
            for j in 0..ny {
                let ty = y + (j as f64 + 0.5) / ny as f64;
                for i in 0..nx {
                    let (u, v) = inv.apply(x as f64 + (i as f64 + 0.5) / nx as f64, ty);
                    let (u, v) = (u - 0.5, v - 0.5);
                    let (fu, fv) = (u.floor(), v.floor());
                    let (iu, iv) = (fu as i64, fv as i64);
                    if iu < -1 || iv < -1 || iu >= sw || iv >= sh {
                        continue;
                    }
                    let (wu, wv) = ((u - fu) as f32, (v - fv) as f32);
                    for (dy, ky) in [(0, 1.0 - wv), (1, wv)] {
                        let py = iv + dy;
                        if ky == 0.0 || py < 0 || py >= sh {
                            continue;
                        }
                        let line = &src.data[py as usize * stride..][..stride];
                        for (dx, kx) in [(0, 1.0 - wu), (1, wu)] {
                            let px = iu + dx;
                            if kx == 0.0 || px < 0 || px >= sw {
                                continue;
                            }
                            let p = &line[px as usize * 4..][..4];
                            let k = kx * ky * p[3] as f32;
                            sum[0] += k * p[0] as f32;
                            sum[1] += k * p[1] as f32;
                            sum[2] += k * p[2] as f32;
                            sum[3] += k;
                        }
                    }
                }
            }
            put(&mut out[(x - x0) as usize * 4..][..4], sum, scale);
        }
    });
    Some((Surface { w: w as u32, h: h as u32, fmt: PixelFormat::rgba8(), data }, x0 as i32, y0 as i32))
}

/// Writes a premultiplied sum as a straight-alpha pixel. The alpha in `sum` has the range 0..255.
fn put(out: &mut [u8], sum: [f32; 4], scale: f32) {
    let a = (sum[3] * scale + 0.5) as u8;
    if a > 0 {
        let k = 1.0 / sum[3];
        out[0] = (sum[0] * k + 0.5) as u8;
        out[1] = (sum[1] * k + 0.5) as u8;
        out[2] = (sum[2] * k + 0.5) as u8;
        out[3] = a;
    }
}

/// Draws a mask through the map `m`. The result has the size `w` x `h`. Outside the old mask
/// the values of its border continue, so a mask that moves does not get a hard edge.
pub fn warp_mask(src: &Mask8, m: Affine, w: u32, h: u32) -> Mask8 {
    let mut out = Mask8::new(w, h, 0);
    let (sw, sh) = (src.w as i64, src.h as i64);
    if src.data.len() != (sw * sh) as usize || sw == 0 || sh == 0 {
        return out;
    }
    let at = |x: i64, y: i64| src.data[(y.clamp(0, sh - 1) * sw + x.clamp(0, sw - 1)) as usize];
    let row = out.w as usize;
    if let Some((dx, dy)) = m.whole_translation() {
        out.data.par_chunks_mut(row).enumerate().for_each(|(y, line)| {
            for (x, v) in line.iter_mut().enumerate() {
                *v = at(x as i64 - dx as i64, y as i64 - dy as i64);
            }
        });
        return out;
    }
    let Some(inv) = m.inverse() else { return out };
    let (nx, ny) = samples(&inv);
    out.data.par_chunks_mut(row).enumerate().for_each(|(y, line)| {
        for (x, v) in line.iter_mut().enumerate() {
            let mut sum = 0.0f64;
            for j in 0..ny {
                for i in 0..nx {
                    let (u, t) = inv.apply(x as f64 + (i as f64 + 0.5) / nx as f64, y as f64 + (j as f64 + 0.5) / ny as f64);
                    let (u, t) = ((u - 0.5).clamp(-1.0e9, 1.0e9), (t - 0.5).clamp(-1.0e9, 1.0e9));
                    let (iu, it) = (u.floor(), t.floor());
                    let (wu, wt) = (u - iu, t - it);
                    let (iu, it) = (iu as i64, it as i64);
                    let line = |y: i64| at(iu, y) as f64 * (1.0 - wu) + at(iu + 1, y) as f64 * wu;
                    sum += line(it) * (1.0 - wt) + line(it + 1) * wt;
                }
            }
            *v = (sum / (nx * ny) as f64).round() as u8;
        }
    });
    out
}

/// The parts of the source line that each target pixel covers: first pixel and weights.
fn coverage(from: u32, to: u32) -> Vec<(usize, Vec<f32>)> {
    let (n, m) = (from as u64, to as u64);
    (0..m)
        .map(|i| {
            // The target pixel covers i*n .. (i+1)*n, and each source pixel has the length m.
            let (lo, hi) = (i * n, (i + 1) * n);
            let first = lo / m;
            let last = (hi - 1) / m;
            let weights = (first..=last).map(|k| (hi.min((k + 1) * m) - lo.max(k * m)) as f32 / n as f32).collect();
            (first as usize, weights)
        })
        .collect()
}

/// Scales a finished picture. A smaller picture is the exact average of the pixels that each
/// target pixel covers. A larger picture uses bilinear interpolation.
pub fn resize(src: &Surface, w: u32, h: u32) -> Surface {
    let (w, h) = (w.clamp(1, MAX_DIM), h.clamp(1, MAX_DIM));
    if (w, h) == (src.w, src.h) {
        return src.clone();
    }
    if w > src.w || h > src.h {
        let m = Affine { a: w as f64 / src.w as f64, d: h as f64 / src.h as f64, ..Affine::IDENTITY };
        return enlarge(src, m, w, h);
    }
    let (columns, rows) = (coverage(src.w, w), coverage(src.h, h));
    let stride = src.w as usize * 4;
    let mut out = Surface::new(w, h, Rgba8::transparent());
    out.data.par_chunks_mut(w as usize * 4).zip(rows.par_iter()).for_each(|(line, (y0, wy))| {
        // Adds the source rows first. So one row buffer is sufficient.
        let mut acc = vec![0.0f32; stride];
        for (k, ky) in wy.iter().enumerate() {
            let s = &src.data[(y0 + k) * stride..][..stride];
            for (a, p) in acc.chunks_exact_mut(4).zip(s.chunks_exact(4)) {
                let alpha = ky * p[3] as f32;
                a[0] += alpha * p[0] as f32;
                a[1] += alpha * p[1] as f32;
                a[2] += alpha * p[2] as f32;
                a[3] += alpha;
            }
        }
        for (o, (x0, wx)) in line.chunks_exact_mut(4).zip(&columns) {
            let mut sum = [0.0f32; 4];
            for (k, kx) in wx.iter().enumerate() {
                let a = &acc[(x0 + k) * 4..][..4];
                (0..4).for_each(|c| sum[c] += kx * a[c]);
            }
            put(o, sum, 1.0);
        }
    });
    out
}

/// Bilinear enlargement. The border pixels continue outside, so the edge stays opaque.
fn enlarge(src: &Surface, m: Affine, w: u32, h: u32) -> Surface {
    let mut out = Surface::new(w, h, Rgba8::transparent());
    let (sw, sh) = (src.w as i64, src.h as i64);
    out.data.par_chunks_mut(w as usize * 4).enumerate().for_each(|(y, line)| {
        let v = (y as f64 + 0.5) / m.d - 0.5;
        let (iv, wv) = (v.floor() as i64, (v - v.floor()) as f32);
        for (x, o) in line.chunks_exact_mut(4).enumerate() {
            let u = (x as f64 + 0.5) / m.a - 0.5;
            let (iu, wu) = (u.floor() as i64, (u - u.floor()) as f32);
            let mut sum = [0.0f32; 4];
            for (py, ky) in [(iv, 1.0 - wv), (iv + 1, wv)] {
                for (px, kx) in [(iu, 1.0 - wu), (iu + 1, wu)] {
                    let i = (py.clamp(0, sh - 1) * sw + px.clamp(0, sw - 1)) as usize * 4;
                    let p = &src.data[i..][..4];
                    let k = kx * ky * p[3] as f32;
                    sum[0] += k * p[0] as f32;
                    sum[1] += k * p[1] as f32;
                    sum[2] += k * p[2] as f32;
                    sum[3] += k;
                }
            }
            put(o, sum, 1.0);
        }
    });
    out
}

/// The size of a picture after a scale. Each side has at least one pixel.
pub fn scaled_size(w: u32, h: u32, scale: f64) -> (u32, u32) {
    let side = |n: u32| (n as f64 * scale).round().clamp(1.0, MAX_DIM as f64) as u32;
    (side(w), side(h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32) -> Surface {
        let mut s = Surface::new(w, h, Rgba8::transparent());
        for y in 0..h {
            for x in 0..w {
                s.set_pixel(x, y, Rgba8::new((x * 31 % 256) as u8, (y * 57 % 256) as u8, ((x + y) * 13 % 256) as u8, 255));
            }
        }
        s
    }

    const ALL: [i64; 4] = [-1000, -1000, 1000, 1000];

    fn at(r: &(Surface, i32, i32), x: i32, y: i32) -> Rgba8 {
        let (px, py) = (x - r.1, y - r.2);
        if px < 0 || py < 0 { Rgba8::transparent() } else { r.0.get_pixel(px as u32, py as u32) }
    }

    #[test]
    fn maps_combine_and_invert() {
        let m = Affine::translate(5.0, -3.0).after(Affine::about(10.0, 20.0, 2.0, 0.5, 30.0));
        let (x, y) = m.apply(10.0, 20.0);
        assert!((x - 15.0).abs() < 1e-12 && (y - 17.0).abs() < 1e-12, "the anchor only moves");
        let i = m.inverse().unwrap().after(m);
        for (p, q) in [(i.a, 1.0), (i.b, 0.0), (i.c, 0.0), (i.d, 1.0), (i.e, 0.0), (i.f, 0.0)] {
            assert!((p - q).abs() < 1e-12);
        }
        assert_eq!(Affine::about(0.0, 0.0, 1.0, 1.0, 90.0).apply(1.0, 0.0), (0.0, 1.0), "clockwise on the screen");
        assert!(Affine::about(0.0, 0.0, 0.0, 1.0, 0.0).inverse().is_none());
        assert_eq!(Affine::translate(3.0, -4.0).whole_translation(), Some((3, -4)));
        assert_eq!(Affine::translate(3.5, 0.0).whole_translation(), None);
        assert_eq!(Affine::about(0.0, 0.0, 1.0, 1.0, 360.0).whole_translation(), Some((0, 0)));
    }

    #[test]
    fn whole_moves_and_quarter_turns_keep_every_pixel() {
        let s = picture(7, 5);
        let moved = warp_surface(&s, Affine::translate(3.0, 2.0), ALL).unwrap();
        let turned = warp_surface(&s, Affine::about(3.5, 2.5, 1.0, 1.0, 90.0).after(Affine::IDENTITY), ALL).unwrap();
        let flipped = warp_surface(&s, Affine::about(3.5, 2.5, -1.0, 1.0, 0.0), ALL).unwrap();
        for y in 0..5 {
            for x in 0..7 {
                let p = s.get_pixel(x, y);
                let (x, y) = (x as i32, y as i32);
                assert_eq!(at(&moved, x + 3, y + 2), p);
                // The center (3.5, 2.5) stays: (x, y) goes to (5 - y, x - 1).
                assert_eq!(at(&turned, 5 - y, x - 1), p, "{x} {y}");
                assert_eq!(at(&flipped, 6 - x, y), p);
            }
        }
    }

    #[test]
    fn a_smaller_picture_is_the_average() {
        // A fine checkerboard gives an even gray at half size and at a tenth of the size.
        let mut s = Surface::new(80, 80, Rgba8::black());
        for y in 0..80 {
            for x in 0..80 {
                if (x + y) % 2 == 0 {
                    s.set_pixel(x, y, Rgba8::white());
                }
            }
        }
        for scale in [0.5, 0.1, 0.33] {
            let r = warp_surface(&s, Affine::about(0.0, 0.0, scale, scale, 0.0), ALL).unwrap();
            let c = at(&r, (40.0 * scale) as i32, (40.0 * scale) as i32);
            assert!((c.r as i32 - 128).abs() <= 12 && c.a == 255, "scale {scale}: {c:?}");
        }
        let half = resize(&s, 40, 40);
        assert!(half.data.chunks_exact(4).all(|p| p == [128, 128, 128, 255]));
    }

    #[test]
    fn edges_are_soft_and_transparent_colors_do_not_show() {
        let s = Surface::new(10, 10, Rgba8::new(200, 100, 50, 255));
        let r = warp_surface(&s, Affine::translate(0.5, 0.0), ALL).unwrap();
        assert_eq!(at(&r, 0, 5), Rgba8::new(200, 100, 50, 128));
        assert_eq!(at(&r, 10, 5), Rgba8::new(200, 100, 50, 128));
        assert_eq!(at(&r, 5, 5), Rgba8::new(200, 100, 50, 255));
        assert_eq!(at(&r, 11, 5).a, 0);
        // The area stays the same for each angle.
        for deg in [10.0, 33.0, 45.0, 77.7] {
            let r = warp_surface(&s, Affine::about(5.0, 5.0, 1.0, 1.0, deg), ALL).unwrap();
            let area: f64 = r.0.data.chunks_exact(4).map(|p| p[3] as f64 / 255.0).sum();
            assert!((area - 100.0).abs() < 1.0, "{deg}: {area}");
            assert!(r.0.data.chunks_exact(4).all(|p| p[3] == 0 || (p[0].abs_diff(200) <= 1 && p[1].abs_diff(100) <= 1)));
        }
    }

    #[test]
    fn the_clip_limits_the_result() {
        let s = picture(20, 20);
        let all = warp_surface(&s, Affine::about(10.0, 10.0, 3.0, 3.0, 20.0), ALL).unwrap();
        let part = warp_surface(&s, Affine::about(10.0, 10.0, 3.0, 3.0, 20.0), [0, 5, 16, 9]).unwrap();
        assert!(part.1 >= 0 && part.2 >= 5 && part.0.w <= 16 && part.0.h <= 4);
        for y in 5..9 {
            for x in 0..16 {
                assert_eq!(at(&part, x, y), at(&all, x, y));
            }
        }
        assert!(warp_surface(&s, Affine::translate(500.0, 0.0), [0, 0, 100, 100]).is_none());
        assert!(warp_surface(&s, Affine::about(0.0, 0.0, 0.0, 0.0, 0.0), ALL).is_none());
        // A very large scale does not allocate more than the clip.
        let big = warp_surface(&s, Affine::about(10.0, 10.0, 1000.0, 1000.0, 5.0), [0, 0, 50, 40]).unwrap();
        assert_eq!((big.0.w, big.0.h), (50, 40));
    }

    #[test]
    fn a_mask_continues_at_its_border() {
        let mut m = Mask8::new(8, 4, 0);
        for y in 0..4 {
            for x in 4..8 {
                m.set(x, y, 200);
            }
        }
        let moved = warp_mask(&m, Affine::translate(-3.0, 0.0), 8, 4);
        assert_eq!(&moved.data[..8], &[0, 200, 200, 200, 200, 200, 200, 200]);
        let half = warp_mask(&m, Affine::translate(0.5, 0.0), 8, 4);
        assert_eq!(&half.data[..8], &[0, 0, 0, 0, 100, 200, 200, 200]);
        assert_eq!(warp_mask(&m, Affine::about(4.0, 2.0, 1.0, 1.0, 360.0), 8, 4).data, m.data);
    }

    #[test]
    fn resize_has_exact_sizes_and_averages() {
        let s = picture(9, 6);
        let r = resize(&s, 3, 2);
        let mean = |c: usize| {
            let v: u32 = (0..3).flat_map(|y| (0..3).map(move |x| (x, y))).map(|(x, y)| s.data[(y * 9 + x) * 4 + c] as u32).sum();
            (v as f32 / 9.0).round() as u8
        };
        assert_eq!(&r.data[..3], &[mean(0), mean(1), mean(2)]);
        assert_eq!(resize(&s, 9, 6).data, s.data);
        let up = resize(&s, 27, 18);
        assert_eq!((up.w, up.h, up.get_pixel(0, 0), up.get_pixel(13, 7)), (27, 18, s.get_pixel(0, 0), s.get_pixel(4, 2)));
        assert_eq!((resize(&s, 0, 0).w, scaled_size(1, 1000, 0.1), scaled_size(3, 3, 0.5)), (1, (1, 100), (2, 2)));
        // One side smaller and one side larger.
        assert_eq!(resize(&s, 4, 12).data.len(), 4 * 12 * 4);
        let clear = Surface::new(4, 4, Rgba8::new(255, 0, 0, 0));
        assert!(resize(&clear, 2, 2).data.iter().all(|v| *v == 0));
    }
}
