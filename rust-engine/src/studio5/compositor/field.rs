//! Neighborhood operations for layer effects: blur, exact distance and grow.
//!
//! All results depend only on the coverage values around a pixel, never on the size of the
//! computed rectangle. So a tile, a region and the full document give the same values. The
//! blur uses whole-number sums for this reason: a floating point sum that runs along a row
//! depends on the position where it starts.

use rayon::prelude::*;

use super::buffer::{MAGIC, Plane, Rect, u16_to_unit, unit_to_u16};

/// Columns that one task processes together in a vertical pass.
const COLS: usize = 64;
/// Rows that one task processes together in a horizontal pass.
const ROWS: usize = 16;

/// Three box filters. The sum of the three radii is `size`, so a hard edge becomes a soft
/// edge that ends `size` pixels away.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Box3 {
    r: usize,
    /// Weight of the two outer pixels, for radii that are not whole numbers.
    edge: u32,
}

impl Box3 {
    fn new(size: f32) -> Self {
        let r = (size / 3.0).max(0.0);
        let whole = r.floor();
        Self { r: whole as usize, edge: ((r - whole) * 256.0).round() as u32 }
    }

    fn is_identity(&self) -> bool {
        self.r == 0 && self.edge == 0
    }

    /// Pixels that one pass reads on each side.
    fn reach(&self) -> usize {
        self.r + 1
    }

    /// One pass along the first axis of `src`, which has rows of `cw` values. The function
    /// writes the rows from `y0` to `y1`.
    fn pass(&self, src: &[u16], dst: &mut [u16], cw: usize, y0: usize, y1: usize, sum: &mut [u32]) {
        let r = self.r;
        let total = (256 * (2 * r as u32 + 1) + 2 * self.edge) as f32;
        let (k, ke) = (256.0 / total, self.edge as f32 / total);
        let sum = &mut sum[..cw];
        sum.fill(0);
        let row = |y: usize| &src[y * cw..(y + 1) * cw];
        for y in y0 - r..=y0 + r {
            for (s, v) in sum.iter_mut().zip(row(y)) {
                *s += *v as u32;
            }
        }
        for y in y0..y1 {
            let (first, last) = (row(y - r), row(y + r + 1));
            let before = row(y - r - 1);
            let out = &mut dst[y * cw..(y + 1) * cw];
            for i in 0..cw {
                let ends = before[i] as i32 + last[i] as i32;
                let v = sum[i] as i32 as f32 * k + ends as f32 * ke;
                out[i] = (v + MAGIC).to_bits() as u16;
                sum[i] = sum[i] + last[i] as u32 - first[i] as u32;
            }
        }
    }

    /// Three passes. The valid rows of the result are `3 * reach` rows shorter on each side.
    fn run(&self, buf: &mut Vec<u16>, tmp: &mut Vec<u16>, cw: usize, rows: usize, sum: &mut [u32]) {
        tmp.resize(buf.len(), 0);
        let m = self.reach();
        for i in 1..=3 {
            self.pass(buf, tmp, cw, i * m, rows - i * m, sum);
            std::mem::swap(buf, tmp);
        }
    }
}

/// The size for [`blur`] that gives this standard deviation.
///
/// A box with the radius `n` and with the weight `e` for the two pixels outside it has the variance
/// `(n (n + 1) (2 n + 1) / 3 + 2 e (n + 1)^2) / (2 n + 1 + 2 e)`. Three boxes have three times this variance.
pub fn size_of_deviation(deviation: f32) -> f32 {
    let one = deviation.max(0.0).powi(2) / 3.0;
    // The largest box with a whole radius that is not too wide: ((2 n + 1)^2 - 1) / 12 is its variance.
    let n = (((12.0 * one + 1.0).sqrt() - 1.0) * 0.5).floor();
    let inner = n * (n + 1.0) * (2.0 * n + 1.0) / 3.0;
    let edge = (one * (2.0 * n + 1.0) - inner) / (2.0 * ((n + 1.0).powi(2) - one));
    3.0 * (n + edge.clamp(0.0, 1.0))
}

/// The margin that [`blur`] needs around the output rectangle.
pub fn blur_margin(size: f32) -> i32 {
    let b = Box3::new(size);
    if b.is_identity() { 0 } else { 3 * b.reach() as i32 }
}

/// Blurs `src`. The rectangle of `src` must contain `out` and the margin.
pub fn blur(src: &Plane, out: Rect, size: f32) -> Plane {
    let kernel = Box3::new(size);
    if kernel.is_identity() {
        return src.cut(out);
    }
    let m = blur_margin(size);
    let win = out.expand(m);
    let (ww, wh) = (win.w(), win.h());
    // Vertical passes on blocks of columns.
    let blocks: Vec<Vec<u16>> = (0..ww.div_ceil(COLS))
        .into_par_iter()
        .map_init(
            || (Vec::new(), vec![0u32; COLS]),
            |(tmp, sum), i| {
                let c0 = i * COLS;
                let cw = COLS.min(ww - c0);
                let mut buf = Vec::with_capacity(cw * wh);
                let x = (win.x0 - src.rect.x0) as usize + c0;
                for y in win.y0..win.y1 {
                    buf.extend_from_slice(&src.row(y)[x..x + cw]);
                }
                kernel.run(&mut buf, tmp, cw, wh, sum);
                buf
            },
        )
        .collect();
    // Horizontal passes on groups of rows. The group is transposed, so the same vector code
    // works for both directions.
    let mut res = Plane::new(out);
    let (ow, m) = (out.w(), m as usize);
    res.data.par_chunks_mut(ow * ROWS).enumerate().for_each_init(
        || (Vec::new(), Vec::new(), vec![0u32; ROWS]),
        |(buf, tmp, sum), (g, rows)| {
            let n = rows.len() / ow;
            buf.clear();
            buf.resize(ww * n, 0);
            for r in 0..n {
                let y = m + g * ROWS + r;
                for (b, block) in blocks.iter().enumerate() {
                    let cw = COLS.min(ww - b * COLS);
                    for (c, v) in block[y * cw..(y + 1) * cw].iter().enumerate() {
                        buf[(b * COLS + c) * n + r] = *v;
                    }
                }
            }
            kernel.run(buf, tmp, n, ww, sum);
            for (x, col) in buf[m * n..(m + ow) * n].chunks_exact(n).enumerate() {
                for (r, v) in col.iter().enumerate() {
                    rows[r * ow + x] = *v;
                }
            }
        },
    );
    res
}

/// The geometric coverage of a shape.
///
/// A pixel can have a low alpha for two reasons: it is on an edge, or the layer is
/// transparent there. The coverage relative to the largest alpha of the 3 x 3 neighbors
/// separates the two. A half transparent area has full coverage, and its edge pixels keep
/// their partial coverage. `strength` is the largest alpha.
pub struct Shape {
    pub cover: Plane,
    pub strength: Plane,
}

/// The rectangle of the result is 1 pixel smaller on each side.
pub fn shape(src: &Plane) -> Shape {
    let rect = Rect::new(src.rect.x0 + 1, src.rect.y0 + 1, src.rect.x1 - 1, src.rect.y1 - 1);
    let mut cover = Plane::new(rect);
    let mut strength = Plane::new(rect);
    let w = rect.w();
    if w == 0 || rect.h() == 0 {
        return Shape { cover, strength };
    }
    cover.data.par_chunks_mut(w).zip(strength.data.par_chunks_mut(w)).enumerate().for_each(|(i, (cov, top))| {
        let y = rect.y0 + i as i32;
        let (a, b, c) = (src.row(y - 1), src.row(y), src.row(y + 1));
        let col: Vec<u16> = (0..w + 2).map(|x| a[x].max(b[x]).max(c[x])).collect();
        for x in 0..w {
            top[x] = col[x].max(col[x + 1]).max(col[x + 2]);
            let v = b[x + 1];
            cov[x] = if v == top[x] { if v == 0 { 0 } else { u16::MAX } } else { ((v as u32 * 65535 + top[x] as u32 / 2) / top[x] as u32) as u16 };
        }
    });
    Shape { cover, strength }
}

/// The value of [`Field::dist`] for pixels that are too far away.
pub const FAR: f32 = f32::INFINITY;

/// The distance from each pixel to a region.
///
/// `clamp(d - dist)` is the coverage of the pixel after the region grows by `d` pixels. For
/// `d` = 0 this is the original coverage, so the value is negative inside the region.
pub struct Field {
    pub rect: Rect,
    pub dist: Vec<f32>,
    /// The strength of the shape at the nearest pixel of the region.
    pub strength: Vec<u16>,
}

impl Field {
    pub fn row(&self, y: i32) -> (&[f32], &[u16]) {
        let w = self.rect.w();
        let o = (y - self.rect.y0) as usize * w;
        (&self.dist[o..o + w], &self.strength[o..o + w])
    }
}

/// The margin that [`distance`] needs around the output rectangle.
pub fn distance_margin(limit: f32) -> i32 {
    limit.ceil() as i32 + 3
}

const NONE: i16 = i16::MAX;

/// Computes the distance to the region inside the shape, or outside it if `outside` is true.
///
/// The function finds the nearest pixel with a coverage of 50 % or more and then uses the
/// partial coverage of its neighbors. Distances above `limit` become [`FAR`]. The first
/// phase works on columns and the second phase finds the lower envelope of each row, so the
/// time does not depend on the distance. All comparisons use whole numbers, and equal
/// distances select the upper left pixel. This makes the result independent of the window.
pub fn distance(shape: &Shape, outside: bool, out: Rect, limit: f32) -> Field {
    let win = out.expand(distance_margin(limit));
    let src = &shape.cover;
    let (ww, wh) = (win.w(), win.h());
    let reach = (limit.ceil() as i32 + 2).min(i16::MAX as i32 / 2) as i16;
    let flip = if outside { u16::MAX } else { 0 };
    let off = (win.x0 - src.rect.x0) as usize;
    // The signed distance to the nearest pixel of the region in the same column.
    let blocks: Vec<Vec<i16>> = (0..ww.div_ceil(COLS))
        .into_par_iter()
        .map(|i| {
            let c0 = i * COLS;
            let cw = COLS.min(ww - c0);
            let mut near = vec![NONE; cw * wh];
            let mut run = vec![reach + 1; cw];
            for y in 0..wh {
                let s = &src.row(win.y0 + y as i32)[off + c0..off + c0 + cw];
                for c in 0..cw {
                    run[c] = if s[c] ^ flip >= 0x8000 { 0 } else { (run[c] + 1).min(reach + 1) };
                }
                for (n, r) in near[y * cw..(y + 1) * cw].iter_mut().zip(&run) {
                    *n = if *r > reach { NONE } else { -*r };
                }
            }
            run.fill(reach + 1);
            for y in (0..wh).rev() {
                let s = &src.row(win.y0 + y as i32)[off + c0..off + c0 + cw];
                for c in 0..cw {
                    run[c] = if s[c] ^ flip >= 0x8000 { 0 } else { (run[c] + 1).min(reach + 1) };
                }
                for (n, r) in near[y * cw..(y + 1) * cw].iter_mut().zip(&run) {
                    let up = if *n == NONE { reach + 1 } else { -*n };
                    if *r < up {
                        *n = *r;
                    }
                }
            }
            near
        })
        .collect();
    let mut res = Field { rect: out, dist: vec![FAR; out.area()], strength: vec![0; out.area()] };
    let ow = out.w();
    if ow == 0 {
        return res;
    }
    res.dist.par_chunks_mut(ow).zip(res.strength.par_chunks_mut(ow)).enumerate().for_each_init(
        || (vec![NONE; ww], Vec::<(i32, i32)>::new()),
        |(dy, stack), (i, (dist, strength))| {
            let y = out.y0 + i as i32;
            let wy = (y - win.y0) as usize;
            for (b, block) in blocks.iter().enumerate() {
                let cw = COLS.min(ww - b * COLS);
                dy[b * COLS..b * COLS + cw].copy_from_slice(&block[wy * cw..(wy + 1) * cw]);
            }
            envelope(dy, stack);
            let cover = |x: i32, y: i32| u16_to_unit(src.row(y)[(x - src.rect.x0) as usize] ^ flip);
            let x0 = (out.x0 - win.x0) as i32;
            let mut k = 0;
            for x in 0..ow {
                let wx = x0 + x as i32;
                let own = cover(win.x0 + wx, y);
                if own >= 1.0 {
                    dist[x] = -1.0;
                    strength[x] = shape.strength.row(y)[(out.x0 - src.rect.x0) as usize + x];
                    continue;
                }
                let mut best = if own > 0.0 { -own } else { FAR };
                let mut at = (win.x0 + wx, y);
                while k + 1 < stack.len() && stack[k + 1].1 <= wx {
                    k += 1;
                }
                if let Some(&(sx, _)) = stack.get(k) {
                    let (dx, dy) = (wx - sx, -(dy[sx as usize] as i32));
                    // `dx` and `dy` point from the region to this pixel. The neighbors in
                    // this direction can have partial coverage.
                    let (ux, uy) = (dx.signum(), dy.signum());
                    for (cx, cy) in [(0, 0), (ux, 0), (0, uy), (ux, uy)] {
                        let (rx, ry) = (dx - cx, dy - cy);
                        if (rx, ry) == (0, 0) {
                            continue;
                        }
                        let q = (win.x0 + wx - rx, y - ry);
                        let c = cover(q.0, q.1);
                        if c > 0.0 {
                            let d = square_distance(rx, ry) + 0.5 - c;
                            if d < best {
                                best = d;
                                at = q;
                            }
                        }
                    }
                }
                if best <= limit {
                    dist[x] = best;
                    strength[x] = shape.strength.row(at.1)[(at.0 - src.rect.x0) as usize];
                }
            }
        },
    );
    res
}

/// The distance from the center of one pixel to the square of another pixel.
#[inline(always)]
fn square_distance(dx: i32, dy: i32) -> f32 {
    let f = |d: i32| (d.abs() as f32 - 0.5).max(0.0);
    let (x, y) = (f(dx), f(dy));
    if x == 0.0 {
        y
    } else if y == 0.0 {
        x
    } else {
        (x * x + y * y).sqrt()
    }
}

/// Four times the squared distance along one axis: 0, 1, 9, 25...
#[inline(always)]
fn axis(d: i64) -> i64 {
    if d == 0 { 0 } else { (2 * d.abs() - 1) * (2 * d.abs() - 1) }
}

/// Finds the nearest column for each position. The result is a list of columns with the
/// first position where each column is the nearest one.
fn envelope(dy: &[i16], stack: &mut Vec<(i32, i32)>) {
    stack.clear();
    for (x, d) in dy.iter().enumerate() {
        if *d == NONE {
            continue;
        }
        let x = x as i32;
        let h = axis(*d as i64);
        let mut start = 0;
        while let Some(&(u, z)) = stack.last() {
            let hu = axis(dy[u as usize] as i64);
            start = last_nearest(u as i64, x as i64, h - hu) + 1;
            if start > z as i64 {
                break;
            }
            stack.pop();
            start = 0;
        }
        if start < dy.len() as i64 {
            stack.push((x, start as i32));
        }
    }
}

/// The last position where the column `u` is not farther than the column `v` > `u`. `k` is
/// the difference of the vertical parts, `v` minus `u`.
///
/// The difference of the two distances does not decrease with the position, so there is one
/// such position. The three cases are: right of `v`, between the columns, and left of `u`.
fn last_nearest(u: i64, v: i64, k: i64) -> i64 {
    let w = v - u;
    let full = (2 * w - 1) * (2 * w - 1);
    if k >= full {
        v.max((k.div_euclid(4 * w) + u + v + 1).div_euclid(2))
    } else if k >= -full {
        if w == 1 { u } else { (k.div_euclid(4 * (w - 1)) + u + v).div_euclid(2).clamp(u, v - 1) }
    } else {
        ((k.div_euclid(4 * w) + u + v - 1).div_euclid(2)).min(u - 1)
    }
}

/// The coverage after the region of the field grows by `d` pixels.
#[inline(always)]
pub fn grown(dist: f32, d: f32) -> f32 {
    (d - dist).clamp(0.0, 1.0)
}

/// Makes a plane from a function of the position. The rows run in parallel.
pub fn plane_from(rect: Rect, f: impl Fn(i32, &mut [u16]) + Sync) -> Plane {
    let mut p = Plane::new(rect);
    let w = rect.w();
    if w > 0 {
        p.data.par_chunks_mut(w).enumerate().for_each(|(i, row)| f(rect.y0 + i as i32, row));
    }
    p
}

/// Grows a shape and keeps the strength of transparent areas.
pub fn grow(src: &Plane, shape: &Shape, out: Rect, d: f32) -> Plane {
    let f = distance(shape, false, out, d);
    plane_from(out, |y, row| {
        let (dist, strength) = f.row(y);
        let s = &src.row(y)[(out.x0 - src.rect.x0) as usize..];
        for x in 0..row.len() {
            row[x] = s[x].max(unit_to_u16(grown(dist[x], d) * u16_to_unit(strength[x])));
        }
    })
}

/// The inverse of a shape after the outside grows into it by `d` pixels.
pub fn grow_outside(src: &Plane, shape: &Shape, out: Rect, d: f32) -> Plane {
    let f = distance(shape, true, out, d);
    plane_from(out, |y, row| {
        let (dist, _) = f.row(y);
        let s = &src.row(y)[(out.x0 - src.rect.x0) as usize..];
        for x in 0..row.len() {
            row[x] = (u16::MAX - s[x]).max(unit_to_u16(grown(dist[x], d)));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plane(rect: Rect, f: impl Fn(i32, i32) -> f32) -> Plane {
        let mut p = Plane::new(rect);
        let w = rect.w();
        for (i, v) in p.data.iter_mut().enumerate() {
            *v = unit_to_u16(f(rect.x0 + (i % w) as i32, rect.y0 + (i / w) as i32));
        }
        p
    }

    /// Pseudo-random coverage with empty, partial and full pixels.
    fn noise(x: i32, y: i32) -> f32 {
        let h = crate::rt_core::color::coord_hash_u8((x + 500) as u32, (y + 500) as u32, 3);
        match h {
            0..=235 => 0.0,
            236..=245 => (h - 235) as f32 / 11.0,
            _ => 1.0,
        }
    }

    #[test]
    fn blur_matches_a_direct_sum() {
        for size in [1.0f32, 2.5, 6.0, 9.0, 14.3] {
            let out = Rect::new(-3, 2, 40, 31);
            let src = plane(out.expand(blur_margin(size)), noise);
            let got = blur(&src, out, size);
            // The reference applies the three passes in each direction with real numbers.
            let b = Box3::new(size);
            let (r, e) = (b.r as i32, b.edge as f64 / 256.0);
            let mut k = vec![1.0f64];
            let one: Vec<f64> = (-r - 1..=r + 1).map(|i| if i.abs() <= r { 1.0 } else { e }).collect();
            let sum: f64 = one.iter().sum();
            for _ in 0..3 {
                let mut n = vec![0.0; k.len() + one.len() - 1];
                for (i, a) in k.iter().enumerate() {
                    for (j, b) in one.iter().enumerate() {
                        n[i + j] += a * b / sum;
                    }
                }
                k = n;
            }
            let c = (k.len() / 2) as i32;
            for y in out.y0..out.y1 {
                for x in out.x0..out.x1 {
                    let mut s = 0.0;
                    for (j, kj) in k.iter().enumerate() {
                        let row = src.row(y + j as i32 - c);
                        for (i, ki) in k.iter().enumerate() {
                            s += kj * ki * row[(x + i as i32 - c - src.rect.x0) as usize] as f64;
                        }
                    }
                    let v = got.row(y)[(x - out.x0) as usize] as f64;
                    assert!((v - s).abs() < 4.0, "size {size} at {x},{y}: {v} and {s}");
                }
            }
        }
    }

    #[test]
    fn a_blur_has_the_standard_deviation_that_the_caller_wants() {
        for want in [0.4f32, 1.0, 1.44, 3.6, 7.0, 16.0] {
            let size = size_of_deviation(want);
            let out = Rect { x0: 0, y0: 0, x1: 121, y1: 1 };
            let line = plane(out.expand(blur_margin(size)), |x, y| if x == 60 && (-60..60).contains(&y) { 1.0 } else { 0.0 });
            let p = blur(&line, out, size);
            let (mut sum, mut square) = (0.0f64, 0.0f64);
            for (x, v) in p.data.iter().enumerate() {
                sum += *v as f64;
                square += *v as f64 * (x as f64 - 60.0).powi(2);
            }
            let got = (square / sum).sqrt();
            assert!((got - want as f64).abs() < 0.02 * want as f64 + 0.01, "{want}: {got}");
        }
        assert_eq!(size_of_deviation(0.0), 0.0);
    }

    #[test]
    fn blur_keeps_constant_areas_and_the_reach() {
        let out = Rect::new(0, 0, 50, 1);
        for size in [3.0f32, 7.0, 30.0, 100.0] {
            let full = plane(out.expand(blur_margin(size)), |_, _| 1.0);
            assert!(blur(&full, out, size).data.iter().all(|v| *v == u16::MAX), "{size}");
        }
        // An edge at x = 20 with size 9 ends at x = 29.
        let edge = plane(out.expand(blur_margin(9.0)), |x, _| if x < 20 { 1.0 } else { 0.0 });
        let b = blur(&edge, out, 9.0);
        assert_eq!(b.data[10], u16::MAX);
        assert!(b.data[11] < u16::MAX);
        assert!(b.data[28] > 0);
        assert_eq!(b.data[29], 0);
        assert!((b.data[19] as i32 + b.data[20] as i32 - 65535).abs() <= 2, "the edge is symmetric");
    }

    /// The exact definition: the smallest value over all pixels of the region and their
    /// partial neighbors.
    fn slow_distance(s: &Shape, outside: bool, x: i32, y: i32) -> f32 {
        let flip = if outside { u16::MAX } else { 0 };
        let r = s.cover.rect;
        let at = |x: i32, y: i32| u16_to_unit(s.cover.row(y)[(x - r.x0) as usize] ^ flip);
        let own = at(x, y);
        if own >= 1.0 {
            return -1.0;
        }
        let mut best = if own > 0.0 { -own } else { FAR };
        for qy in r.y0..r.y1 {
            for qx in r.x0..r.x1 {
                let c = at(qx, qy);
                if c > 0.0 && (qx, qy) != (x, y) {
                    best = best.min(square_distance(x - qx, y - qy) + 0.5 - c);
                }
            }
        }
        best
    }

    #[test]
    fn distance_of_opaque_pixels_is_exact() {
        // Only empty and full pixels: the fast result must be equal to the definition.
        let limit = 9.0;
        let out = Rect::new(0, 0, 70, 40);
        let sparse = |x: i32, y: i32| if noise(x, y) >= 1.0 && noise(y, x) > 0.0 { 1.0 } else { 0.0 };
        let src = plane(out.expand(distance_margin(limit) + 1), sparse);
        let s = shape(&src);
        for outside in [false, true] {
            let f = distance(&s, outside, out, limit);
            for y in out.y0..out.y1 {
                for x in out.x0..out.x1 {
                    let slow = slow_distance(&s, outside, x, y);
                    let slow = if slow > limit { FAR } else { slow };
                    let fast = f.row(y).0[x as usize];
                    assert!(fast == slow || (fast - slow).abs() < 1e-5, "{outside} {x},{y}: {fast} and {slow}");
                }
            }
        }
    }

    #[test]
    fn grow_moves_a_partial_edge_by_the_exact_distance() {
        // The edge is at x = 10.3: pixel 10 has a coverage of 0.3.
        let edge = |x: i32, _| {
            if x < 10 {
                1.0
            } else if x == 10 {
                0.3
            } else {
                0.0
            }
        };
        let out = Rect::new(0, 0, 30, 3);
        for d in [0.5f32, 1.0, 3.0, 7.25] {
            let src = plane(out.expand(distance_margin(d) + 1), edge);
            let s = shape(&src);
            let g = grow(&src, &s, out, d);
            for x in 0..30 {
                let expect = (10.3 + d - x as f32).clamp(0.0, 1.0);
                let got = u16_to_unit(g.row(1)[x as usize]);
                assert!((got - expect).abs() < 1e-3, "d {d} x {x}: {got} and {expect}");
            }
            let o = grow_outside(&src, &s, out, d);
            for x in 0..30 {
                let expect = (x as f32 + 1.0 - (10.3 - d)).clamp(0.0, 1.0);
                let got = u16_to_unit(o.row(1)[x as usize]);
                assert!((got - expect).abs() < 1e-3, "outside: d {d} x {x}: {got} and {expect}");
            }
        }
    }

    #[test]
    fn a_transparent_area_has_full_coverage_and_partial_edges() {
        let out = Rect::new(0, 0, 20, 5);
        let src = plane(out.expand(6), |x, _| {
            if x < 10 {
                0.5
            } else if x == 10 {
                0.2
            } else {
                0.0
            }
        });
        let s = shape(&src);
        let row = s.cover.row(2);
        let at = |x: i32| u16_to_unit(row[(x - s.cover.rect.x0) as usize]);
        assert_eq!(at(5), 1.0);
        assert!((at(10) - 0.4).abs() < 1e-3);
        assert_eq!(at(11), 0.0);
        let g = grow(&src, &s, out, 2.0);
        assert!((u16_to_unit(g.row(2)[11]) - 0.5).abs() < 1e-3, "the grown part keeps the strength");
        assert!((u16_to_unit(g.row(2)[5]) - 0.5).abs() < 1e-3);
    }

    #[test]
    fn the_window_does_not_change_the_result() {
        let limit = 12.5;
        let big = Rect::new(-10, -10, 90, 60);
        let small = Rect::new(23, 11, 51, 37);
        let m = distance_margin(limit) + 1;
        let a = shape(&plane(big.expand(m), noise));
        let b = shape(&plane(small.expand(m), noise));
        for outside in [false, true] {
            let (fa, fb) = (distance(&a, outside, big, limit), distance(&b, outside, small, limit));
            for y in small.y0..small.y1 {
                let o = (small.x0 - big.x0) as usize;
                assert_eq!(fa.row(y).0[o..o + small.w()], *fb.row(y).0);
                assert_eq!(fa.row(y).1[o..o + small.w()], *fb.row(y).1);
            }
        }
        for size in [5.0, 17.7] {
            let pa = plane(big.expand(blur_margin(size)), noise);
            let pb = plane(small.expand(blur_margin(size)), noise);
            assert_eq!(blur(&pa, big, size).cut(small), blur(&pb, small, size));
        }
    }
}
