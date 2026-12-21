//! Exact Euclidean distances from the edge of a selection.
//!
//! [`nearest`] finds the nearest seed pixel of each pixel exactly, with the two-pass
//! algorithm of Meijster, Roerdink and Hesselink (2000). The functions for anti-aliased edges
//! then find the position of the edge inside the seed pixel from its coverage, as in
//! Gustavson and Strand, "Anti-aliased Euclidean distance transform" (2011).

use rayon::prelude::*;

use super::mask;
use crate::rt_core::raster::Mask8;

/// No seed in reach.
pub const NONE: u32 = u32::MAX;

/// Larger than each possible distance in a column.
const FAR: u16 = 40_000;

#[inline(always)]
pub fn unpack(p: u32) -> (i32, i32) {
    ((p & 0xffff) as i32, (p >> 16) as i32)
}

/// The nearest pixel with a value above 0, for each pixel: `y << 16 | x`.
///
/// The result is [`NONE`] if no such pixel is nearer than `limit` pixels in the same
/// column of the candidate. Use a limit to save time when only near pixels are necessary.
pub fn nearest(w: usize, h: usize, seeds: &[u8], limit: u32) -> Vec<u32> {
    assert_eq!(seeds.len(), w * h);
    // First pass: the signed distance to the nearest seed in the same column. Rows are
    // processed one after the other. The compiler makes vector code from the inner loops.
    let mut up = vec![FAR; w * h];
    for y in 0..h {
        let (done, rest) = up.split_at_mut(y * w);
        let row = &mut rest[..w];
        let seed = &seeds[y * w..(y + 1) * w];
        if y == 0 {
            row.iter_mut().zip(seed).for_each(|(u, &s)| *u = if s > 0 { 0 } else { FAR });
        } else {
            let above = &done[(y - 1) * w..];
            row.iter_mut().zip(seed).zip(above).for_each(|((u, &s), &a)| *u = if s > 0 { 0 } else { a + 1 });
        }
    }
    let mut column = vec![0i16; w * h];
    let mut down = vec![FAR; w];
    for y in (0..h).rev() {
        let u = &up[y * w..(y + 1) * w];
        for (((c, d), &u), &s) in column[y * w..(y + 1) * w].iter_mut().zip(&mut down).zip(u).zip(&seeds[y * w..(y + 1) * w]) {
            *d = if s > 0 { 0 } else { *d + 1 };
            let near = u.min(*d);
            *c = if near >= FAR {
                i16::MIN
            } else if u <= *d {
                -(u as i16)
            } else {
                *d as i16
            };
        }
    }
    drop(up);
    // Second pass: the lower envelope of the parabolas of one row.
    let limit = limit.min(20_000) as i64;
    let mut out = vec![NONE; w * h];
    out.par_chunks_mut(w).enumerate().for_each_init(
        || (Vec::<i32>::with_capacity(w), Vec::<i32>::with_capacity(w)),
        |(vertex, start), (y, row)| {
            let column = &column[y * w..(y + 1) * w];
            vertex.clear();
            start.clear();
            let sq = |i: i32| {
                let g = column[i as usize] as i64;
                g * g
            };
            let cost = |x: i32, i: i32| (x - i) as i64 * (x - i) as i64 + sq(i);
            for (u, &g) in column.iter().enumerate() {
                if g == i16::MIN || (g as i64).abs() > limit {
                    continue;
                }
                let u = u as i32;
                while let (Some(&v), Some(&s)) = (vertex.last(), start.last()) {
                    if cost(s, v) > cost(s, u) {
                        vertex.pop();
                        start.pop();
                    } else {
                        break;
                    }
                }
                match vertex.last() {
                    None => {
                        vertex.push(u);
                        start.push(0);
                    }
                    Some(&v) => {
                        // The first column where the parabola of `u` is lower than that of `v`.
                        let num = (u as i64 * u as i64 - v as i64 * v as i64) + sq(u) - sq(v);
                        let from = 1 + num.div_euclid(2 * (u - v) as i64);
                        if from < w as i64 {
                            vertex.push(u);
                            start.push(from as i32);
                        }
                    }
                }
            }
            let mut end = w;
            while let (Some(v), Some(s)) = (vertex.pop(), start.pop()) {
                let at = ((y as i32 + column[v as usize] as i32) as u32) << 16 | v as u32;
                row[s as usize..end].fill(at);
                end = s as usize;
            }
        },
    );
    out
}

/// The distance from the center of a pixel to the edge of a half-plane that covers the part
/// `a` of the pixel. `(gx, gy)` is the direction across the edge. The sign is not important.
/// The result is positive if the center is outside.
#[inline]
pub fn edge_distance(gx: f32, gy: f32, a: f32) -> f32 {
    let (gx, gy) = octant(gx, gy);
    if gy < 1e-4 {
        return 0.5 - a;
    }
    let corner = 0.5 * gy / gx;
    if a < corner {
        0.5 * (gx + gy) - (2.0 * gx * gy * a).max(0.0).sqrt()
    } else if a <= 1.0 - corner {
        (0.5 - a) * gx
    } else {
        -0.5 * (gx + gy) + (2.0 * gx * gy * (1.0 - a)).max(0.0).sqrt()
    }
}

/// The part of a pixel that is inside a half-plane. The edge is `t` pixels from the pixel
/// center, and `t` is positive if the center is inside. This is the inverse of [`edge_distance`].
#[inline]
pub fn half_plane_area(gx: f32, gy: f32, t: f32) -> f32 {
    let (gx, gy) = octant(gx, gy);
    if gy < 1e-4 {
        return (0.5 + t).clamp(0.0, 1.0);
    }
    let (reach, flat) = (0.5 * (gx + gy), 0.5 * (gx - gy));
    if t <= -reach {
        0.0
    } else if t >= reach {
        1.0
    } else if t < -flat {
        (t + reach) * (t + reach) / (2.0 * gx * gy)
    } else if t <= flat {
        0.5 + t / gx
    } else {
        1.0 - (reach - t) * (reach - t) / (2.0 * gx * gy)
    }
}

/// The unit vector with the same angle to the nearest axis, with `x >= y >= 0`.
#[inline]
fn octant(gx: f32, gy: f32) -> (f32, f32) {
    let (a, b) = (gx.abs().max(gy.abs()), gx.abs().min(gy.abs()));
    if a <= 0.0 {
        return (1.0, 0.0);
    }
    let n = 1.0 / (a * a + b * b).sqrt();
    (a * n, b * n)
}

/// Read access to a mask with coordinates outside of the canvas. Such pixels repeat the edge.
struct Clamped<'a> {
    w: i32,
    h: i32,
    data: &'a [u8],
}

impl Clamped<'_> {
    #[inline(always)]
    fn at(&self, x: i32, y: i32) -> f32 {
        let (x, y) = (x.clamp(0, self.w - 1), y.clamp(0, self.h - 1));
        self.data[y as usize * self.w as usize + x as usize] as f32 / 255.0
    }

    /// The direction in which the coverage increases, from the 3 x 3 pixels around a pixel.
    fn gradient(&self, x: i32, y: i32) -> (f32, f32) {
        const D: f32 = std::f32::consts::SQRT_2;
        let v = |i: i32, j: i32| self.at(x + i, y + j);
        let (nw, ne, sw, se) = (v(-1, -1), v(1, -1), v(-1, 1), v(1, 1));
        (ne + se - nw - sw + D * (v(1, 0) - v(-1, 0)), sw + se - nw - ne + D * (v(0, 1) - v(0, -1)))
    }

    /// The nearest point of the selected part of the pixel `(qx, qy)`, relative to `(x, y)`.
    ///
    /// The coverage and the gradient of the pixel give the line that cuts the pixel.
    fn nearest_point(&self, x: i32, y: i32, qx: i32, qy: i32, a: u8) -> (f32, f32) {
        let (dx, dy) = ((qx - x) as f32, (qy - y) as f32);
        if a == 255 {
            // The nearest point of the square of the pixel.
            return (dx - dx.clamp(-0.5, 0.5), dy - dy.clamp(-0.5, 0.5));
        }
        let (gx, gy) = self.gradient(qx, qy);
        let g = (gx * gx + gy * gy).sqrt();
        if g < 0.1 {
            // A thin line or a single pixel has no direction. The edge is across the line of sight.
            let d = (dx * dx + dy * dy).sqrt();
            let k = 1.0 + edge_distance(dx, dy, a as f32 / 255.0) / d;
            return (dx * k, dy * k);
        }
        let (nx, ny) = (gx / g, gy / g);
        let d = edge_distance(gx, gy, a as f32 / 255.0);
        // The part of the line `n · p = d` inside of the pixel, as a range along (-ny, nx).
        let (mut lo, mut hi) = (-1.0f32, 1.0f32);
        for (c, t) in [(d * nx, -ny), (d * ny, nx)] {
            if t.abs() > 1e-6 {
                let (u, v) = ((-0.5 - c) / t, (0.5 - c) / t);
                lo = lo.max(u.min(v));
                hi = hi.min(u.max(v));
            }
        }
        let s = if lo <= hi { (dx * ny - dy * nx).clamp(lo, hi) } else { 0.0 };
        (dx + d * nx - s * ny, dy + d * ny + s * nx)
    }

    /// The distance from the center of a pixel without coverage to the edge, and the direction
    /// to the edge. `seed` is the nearest pixel with coverage.
    ///
    /// The seed is not always the pixel with the nearest part of the edge, because the edge can
    /// be on the near side or on the far side of a pixel. So the function goes along the edge,
    /// from pixel to pixel, as long as the distance gets smaller.
    fn refine(&self, x: i32, y: i32, seed: u32) -> (f32, f32, f32) {
        let (mut sx, mut sy) = unpack(seed);
        let mut best = (f32::INFINITY, 1.0f32, 0.0f32);
        for _ in 0..256 {
            let (cx, cy) = (sx, sy);
            for qy in (cy - 1).max(0)..=(cy + 1).min(self.h - 1) {
                for qx in (cx - 1).max(0)..=(cx + 1).min(self.w - 1) {
                    let a = self.data[qy as usize * self.w as usize + qx as usize];
                    if a == 0 {
                        continue;
                    }
                    let (dx, dy) = self.nearest_point(x, y, qx, qy, a);
                    let d = (dx * dx + dy * dy).sqrt();
                    if d < best.0 {
                        best = (d, dx, dy);
                        (sx, sy) = (qx, qy);
                    }
                }
            }
            if (sx, sy) == (cx, cy) {
                break;
            }
        }
        best
    }
}

/// Calls `f` with the distance to the edge and the direction for each pixel that is not fully
/// selected and not farther than `reach`. The value of the other pixels does not change.
pub fn outside(m: &Mask8, reach: f32, f: impl Fn(f32, f32, f32) -> u8 + Sync) -> Mask8 {
    let (w, h) = (m.w as usize, m.h as usize);
    let near = nearest(w, h, &m.data, (reach + 2.0).ceil().clamp(1.0, 20_000.0) as u32);
    let src = Clamped { w: m.w as i32, h: m.h as i32, data: &m.data };
    let mut out = m.clone_mask();
    out.data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let near = &near[y * w..(y + 1) * w];
        for (x, v) in row.iter_mut().enumerate() {
            if *v == 255 || near[x] == NONE {
                continue;
            }
            let (xi, yi) = (x as i32, y as i32);
            let (d, gx, gy) = if *v > 0 {
                let (gx, gy) = src.gradient(xi, yi);
                (edge_distance(gx, gy, *v as f32 / 255.0), gx, gy)
            } else {
                let (sx, sy) = unpack(near[x]);
                let (dx, dy) = ((sx - xi) as f32, (sy - yi) as f32);
                // The edge is at most 0.71 pixels from the center of the seed.
                if (dx * dx + dy * dy).sqrt() > reach + 1.5 {
                    continue;
                }
                src.refine(xi, yi, near[x])
            };
            *v = f(d, gx, gy);
        }
    });
    out
}

/// Moves the edge of an anti-aliased selection outward by `r` pixels.
pub fn expand_edge(m: &Mask8, r: f32) -> Mask8 {
    if r <= 0.0 {
        return m.clone_mask();
    }
    let grown = outside(m, r, |d, gx, gy| {
        if d + 0.7072 <= r { 255 } else { (half_plane_area(gx, gy, r - d) * 255.0 + 0.5) as u8 }
    });
    // Two edges in one pixel can give a smaller value. A selection never gets smaller.
    mask::zip_map(&grown, m, u8::max)
}

/// Tells whether the edges of a selection are at most about one pixel wide.
///
/// The distance functions need such edges. In a feathered selection, most pixels with a
/// partial value have no fully selected and no empty neighbour.
pub fn has_sharp_edges(m: &Mask8) -> bool {
    let (w, h) = (m.w as usize, m.h as usize);
    let (partial, wide) = m
        .data
        .par_chunks(w)
        .enumerate()
        .map(|(y, row)| {
            let (mut partial, mut wide) = (0u64, 0u64);
            for (x, &v) in row.iter().enumerate() {
                if v == 0 || v == 255 {
                    continue;
                }
                partial += 1;
                let (mut lo, mut hi) = (255u8, 0u8);
                for j in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                    for &n in &m.data[j * w + x.saturating_sub(1)..=j * w + (x + 1).min(w - 1)] {
                        lo = lo.min(n);
                        hi = hi.max(n);
                    }
                }
                wide += (lo > 5 || hi < 250) as u64;
            }
            (partial, wide)
        })
        .reduce(|| (0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    // A sharp shape has some such pixels at its corners and where it touches the canvas edge.
    wide * 3 <= partial
}

/// A sequence of numbers that looks random and is always equal.
#[cfg(test)]
pub fn test_noise(n: usize, seed: u64) -> Vec<u64> {
    let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s >> 11
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::select::shapes::{Frame, ellipse, polygon, rectangle};
    use crate::studio5::outline::FillRule;

    #[test]
    fn the_transform_is_equal_to_a_direct_search() {
        for (w, h, one_in, seed) in [(23usize, 17usize, 9u64, 1u64), (1, 40, 7, 2), (40, 1, 7, 3), (31, 31, 200, 4), (64, 9, 2, 5), (1, 1, 1, 6)] {
            let seeds: Vec<u8> = test_noise(w * h, seed).iter().map(|v| (v % one_in == 0) as u8).collect();
            let got = nearest(w, h, &seeds, u32::MAX);
            for y in 0..h {
                for x in 0..w {
                    let sq = |sx: i64, sy: i64| (sx - x as i64).pow(2) + (sy - y as i64).pow(2);
                    let best = (0..w * h).filter(|&i| seeds[i] > 0).map(|i| sq((i % w) as i64, (i / w) as i64)).min();
                    let p = got[y * w + x];
                    match best {
                        None => assert_eq!(p, NONE),
                        Some(b) => {
                            let (sx, sy) = unpack(p);
                            assert!(seeds[sy as usize * w + sx as usize] > 0, "the result is a seed");
                            assert_eq!(sq(sx as i64, sy as i64), b, "{w}x{h} at {x},{y}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_limit_keeps_the_near_pixels_exact() {
        let (w, h) = (90, 70);
        let seeds: Vec<u8> = test_noise(w * h, 11).iter().map(|v| (v % 900 == 0) as u8).collect();
        let (full, part) = (nearest(w, h, &seeds, u32::MAX), nearest(w, h, &seeds, 8));
        for (i, (&a, &b)) in full.iter().zip(&part).enumerate() {
            let d2 = |p: u32| {
                let (x, y) = unpack(p);
                (x - (i % w) as i32).pow(2) + (y - (i / w) as i32).pow(2)
            };
            if d2(a) <= 64 {
                assert_eq!(d2(a), d2(b));
            }
        }
    }

    #[test]
    fn area_and_distance_are_inverse_functions() {
        for (gx, gy) in [(1.0f32, 0.0f32), (0.0, -1.0), (1.0, 1.0), (-0.3, 0.9), (0.99, 0.01), (0.0, 0.0)] {
            for i in 0..=50 {
                let a = i as f32 / 50.0;
                let d = edge_distance(gx, gy, a);
                assert!((half_plane_area(gx, gy, -d) - a).abs() < 1e-3, "{gx},{gy} {a}: {d}");
            }
        }
        // 45 degrees: a line through the center gives one half, a corner cut is a triangle.
        assert!((half_plane_area(1.0, 1.0, 0.0) - 0.5).abs() < 1e-6);
        let t = -std::f32::consts::FRAC_1_SQRT_2 + 0.1;
        assert!((half_plane_area(1.0, 1.0, t) - 0.01).abs() < 1e-4);
    }

    #[test]
    fn an_expanded_circle_is_the_larger_circle() {
        let circle = |r: f64| ellipse(200, 200, Frame { x0: 100.4 - r, y0: 99.7 - r, x1: 100.4 + r, y1: 99.7 + r });
        for (r, grow) in [(30.0, 5.0f32), (30.0, 40.0), (12.5, 1.0), (8.0, 0.5), (3.0, 20.0)] {
            let got = expand_edge(&circle(r), grow);
            let want = circle(r + grow as f64);
            let worst = got.data.iter().zip(&want.data).map(|(&a, &b)| a.abs_diff(b)).max().unwrap_or(0);
            assert!(worst <= 16, "radius {r} + {grow}: largest difference {worst} of 255");
            let area = |m: &Mask8| m.data.iter().map(|&v| v as f64 / 255.0).sum::<f64>();
            assert!((area(&got) - area(&want)).abs() / area(&want) < 0.004, "radius {r} + {grow}");
        }
    }

    #[test]
    fn an_expanded_square_has_round_corners() {
        // The distance to a square with hard edges is known: the result is a rounded rectangle.
        let m = rectangle(80, 80, Frame { x0: 30.0, y0: 30.0, x1: 50.0, y1: 50.0 });
        let got = expand_edge(&m, 10.0);
        for y in 0..80u32 {
            for x in 0..80u32 {
                let n = 24;
                let mut inside = 0;
                for j in 0..n {
                    for i in 0..n {
                        let px = x as f64 + (i as f64 + 0.5) / n as f64;
                        let py = y as f64 + (j as f64 + 0.5) / n as f64;
                        let (dx, dy) = ((30.0 - px).max(px - 50.0).max(0.0), (30.0 - py).max(py - 50.0).max(0.0));
                        inside += (dx.hypot(dy) <= 10.0) as u32;
                    }
                }
                let want = inside as f64 / (n * n) as f64 * 255.0;
                assert!((got.get(x, y) as f64 - want).abs() <= 8.0, "{x},{y}: {} and {want}", got.get(x, y));
            }
        }
    }

    #[test]
    fn a_slanted_edge_moves_by_the_exact_distance() {
        // A half-plane with a slope of 1:3, moved by 7.25 pixels.
        let n = (1.0f32 / 10f32.sqrt(), 3.0 / 10f32.sqrt());
        let plane = |c: f32| {
            let at = |x: f32| (c - x * n.0) / n.1;
            polygon(120, 120, &[vec![(-200.0, -500.0), (300.0, -500.0), (300.0, at(300.0)), (-200.0, at(-200.0))]], FillRule::NonZero)
        };
        let got = expand_edge(&plane(60.3), 7.25);
        let want = plane(67.55);
        // Near the sides of the canvas, the nearest part of the edge is outside of the canvas.
        let worst = (0..120 * 120).filter(|i| (8..112).contains(&(i % 120))).map(|i| got.data[i].abs_diff(want.data[i])).max().unwrap_or(0);
        assert!(worst <= 14, "largest difference {worst} of 255");
    }

    #[test]
    fn sharp_and_soft_edges_are_different() {
        let circle = ellipse(100, 100, Frame { x0: 20.3, y0: 20.0, x1: 70.0, y1: 71.0 });
        assert!(has_sharp_edges(&circle));
        assert!(has_sharp_edges(&Mask8::new(10, 10, 255)));
        let mut ramp = Mask8::new(64, 8, 0);
        for y in 0..8 {
            for x in 0..64 {
                ramp.set(x, y, (x * 4) as u8);
            }
        }
        assert!(!has_sharp_edges(&ramp));
    }
}
