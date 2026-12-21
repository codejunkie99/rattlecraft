//! Blur with a shape: each pixel becomes an image of the shape. Shape Blur and Lens Blur use it.

use rayon::prelude::*;

use super::super::registry::FilterContext;
use super::conv::{Tap, pad, taps};
use super::img::{Edge, Img, Sampler, each_row};
use crate::studio5::outline::{FillRule, fill_polygons};

/// A square of weights with `2 * r + 1` pixels on each side. The sum of the weights is 1.
#[derive(Clone, Debug)]
pub struct Kernel {
    pub r: usize,
    pub w: Vec<f32>,
}

impl Kernel {
    /// Draws a closed polygon with smooth edges. The points have the range -1 to 1, and
    /// `radius` is the size of 1 in pixels. The y axis points down.
    pub fn polygon(points: &[(f32, f32)], radius: f32) -> Kernel {
        // Draw at 4 times the size and take the average, for exact weights at the edge.
        const FINE: usize = 4;
        let extent = points.iter().fold(0.0f32, |m, p| m.max(p.0.abs()).max(p.1.abs()));
        let r = (extent * radius + 0.5).ceil().max(0.0) as usize;
        let size = 2 * r + 1;
        let c = size as f32 * 0.5;
        let big: Vec<(f32, f32)> = points.iter().map(|&(x, y)| ((c + x * radius) * FINE as f32, (c + y * radius) * FINE as f32)).collect();
        let m = fill_polygons(&[big], (size * FINE) as u32, (size * FINE) as u32, FillRule::NonZero);
        let mut w = vec![0.0f32; size * size];
        for (y, row) in m.data.chunks_exact(size * FINE).enumerate() {
            for (x, v) in row.iter().enumerate() {
                w[y / FINE * size + x / FINE] += *v as f32;
            }
        }
        // A full pixel must have exactly the same weight as the other full pixels.
        Self::normalized(r, w)
    }

    /// Makes the sum of the weights 1. An empty kernel becomes a single pixel.
    pub fn normalized(r: usize, mut w: Vec<f32>) -> Kernel {
        let sum: f64 = w.iter().map(|v| *v as f64).sum();
        if sum <= 0.0 {
            return Kernel { r: 0, w: vec![1.0] };
        }
        let k = (1.0 / sum) as f32;
        w.iter_mut().for_each(|v| *v *= k);
        Kernel { r, w }
    }

    fn at(&self, dx: i32, dy: i32) -> f32 {
        let (r, n) = (self.r as i32, 2 * self.r + 1);
        self.w[(dy + r) as usize * n + (dx + r) as usize]
    }

    /// All pixels with a weight. `out(x, y)` reads `src(x - dx, y - dy)`, so a bright point
    /// becomes the shape and not its mirror image.
    fn taps(&self) -> Vec<Tap> {
        let r = self.r as i32;
        (-r..=r)
            .flat_map(|dy| (-r..=r).map(move |dx| (dx, dy)))
            .filter_map(|(dx, dy)| Some(Tap { dx: -dx, dy: -dy, w: self.at(dx, dy) }).filter(|t| t.w > 0.0))
            .collect()
    }

    /// Splits the kernel into horizontal runs with the largest weight, and the other pixels.
    fn runs(&self) -> (Vec<Run>, Vec<Tap>) {
        let top = self.w.iter().copied().fold(0.0, f32::max);
        let (mut runs, mut rest) = (Vec::new(), Vec::new());
        let mut list = self.taps();
        list.sort_by_key(|t| (t.dy, t.dx));
        let mut i = 0;
        while i < list.len() {
            let t = list[i];
            let mut n = 1;
            if t.w == top {
                while i + n < list.len() && list[i + n].w == top && list[i + n].dy == t.dy && list[i + n].dx == t.dx + n as i32 {
                    n += 1;
                }
            }
            if n >= 3 {
                runs.push(Run { dy: t.dy, x0: t.dx, x1: t.dx + n as i32, w: top });
            } else {
                rest.extend_from_slice(&list[i..i + n]);
            }
            i += n;
        }
        (runs, rest)
    }
}

/// Pixels from `x0` to `x1` (not included) in kernel row `dy` with the same weight.
struct Run {
    dy: i32,
    x0: i32,
    x1: i32,
    w: f32,
}

/// Blurs with a kernel. Large kernels use running sums for the inner part of the shape.
pub fn blur(ctx: &FilterContext, src: &Img, k: &Kernel) -> Result<Img, String> {
    let list = k.taps();
    let (runs, rest) = k.runs();
    if list.len() < 40 || runs.len() * 3 + rest.len() > list.len() {
        return taps(ctx, src, &list);
    }
    const ROWS: usize = 16;
    const COLS: usize = 48;
    let r = k.r;
    let big = pad(src, r, r);
    // Sums of the pixels to the left of each position.
    let sw = big.w + 1;
    let mut sums = vec![[0.0f32; 4]; sw * big.h];
    sums.par_chunks_mut(sw).zip(big.px.par_chunks(big.w)).for_each(|(o, i)| {
        let mut s = [0.0f32; 4];
        for (o, p) in o[1..].iter_mut().zip(i) {
            for c in 0..4 {
                s[c] += p[c];
            }
            *o = s;
        }
    });
    ctx.check()?;
    let at = |x: i32, y: i32, w: usize| (y + r as i32) as usize * w + (x + r as i32) as usize;
    let ends: Vec<(usize, usize, f32)> = runs.iter().map(|n| (at(n.x0, n.dy, sw), at(n.x1, n.dy, sw), n.w)).collect();
    let points: Vec<(usize, f32)> = rest.iter().map(|t| (at(t.dx, t.dy, big.w), t.w)).collect();
    let w = src.w;
    let mut out = Img::new(w, src.h);
    each_row(ctx, &mut out.px, w * ROWS, |chunk, rows| {
        for x0 in (0..w).step_by(COLS) {
            for (j, row) in rows.chunks_exact_mut(w).enumerate() {
                let y = chunk * ROWS + j;
                let acc = &mut row[x0..(x0 + COLS).min(w)];
                let n = acc.len();
                let acc = acc.as_flattened_mut();
                for &(a, b, k) in &ends {
                    let i = y * sw + x0;
                    let (a, b) = (sums[a + i..a + i + n].as_flattened(), sums[b + i..b + i + n].as_flattened());
                    for ((o, a), b) in acc.iter_mut().zip(a).zip(b) {
                        *o += (b - a) * k;
                    }
                }
                let i = y * big.w + x0;
                let mut pairs = points.chunks_exact(2);
                for p in &mut pairs {
                    let ((a, ka), (b, kb)) = (p[0], p[1]);
                    let (a, b) = (big.px[a + i..a + i + n].as_flattened(), big.px[b + i..b + i + n].as_flattened());
                    for ((o, a), b) in acc.iter_mut().zip(a).zip(b) {
                        *o += a * ka + b * kb;
                    }
                }
                for &(a, k) in pairs.remainder() {
                    for (o, a) in acc.iter_mut().zip(big.px[a + i..a + i + n].as_flattened()) {
                        *o += a * k;
                    }
                }
            }
        }
    })?;
    Ok(out)
}

/// Blurs with a kernel of any radius. `make` draws the kernel for a radius. Above `limit`
/// pixels, the function works on a smaller image, because the result is smooth.
pub fn blur_scaled(ctx: &FilterContext, src: &Img, radius: f32, limit: f32, make: impl Fn(f32) -> Kernel) -> Result<Img, String> {
    let f = (radius / limit).ceil().max(1.0) as usize;
    if f == 1 {
        return blur(ctx, src, &make(radius));
    }
    // The small image also has the repeated edge pixels, so that the edges stay exact.
    let margin = (radius * 1.5 / f as f32).ceil() as usize + 1;
    let small = blur(ctx, &shrink(src, f, margin), &make(radius / f as f32))?;
    ctx.check()?;
    let s = Sampler { img: &small, edge: Edge::Repeat };
    let (k, m) = (1.0 / f as f32, margin as f32);
    Img::from_rows(ctx, src.w, src.h, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            *o = s.bilinear((x as f32 + 0.5) * k + m, (y as f32 + 0.5) * k + m);
        }
    })
}

/// Averages blocks of `f` x `f` pixels. The result has `margin` more blocks on each side,
/// with the repeated edge pixels.
pub fn shrink(src: &Img, f: usize, margin: usize) -> Img {
    let (w, h) = (src.w.div_ceil(f) + 2 * margin, src.h.div_ceil(f) + 2 * margin);
    let k = 1.0 / (f * f) as f32;
    let mut out = Img::new(w, h);
    out.px.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for j in 0..f {
            let line = src.row_clamped((y * f + j) as isize - (margin * f) as isize);
            for (x, o) in row.iter_mut().enumerate() {
                for i in 0..f {
                    let p = line[(x * f + i).saturating_sub(margin * f).min(src.w - 1)];
                    for c in 0..4 {
                        o[c] += p[c] * k;
                    }
                }
            }
        }
    });
    out
}

/// A regular polygon or star. The first corner points up.
pub fn ring(corners: usize, inner: Option<f32>) -> Vec<(f32, f32)> {
    let n = corners * if inner.is_some() { 2 } else { 1 };
    (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            let r = inner.filter(|_| i % 2 == 1).unwrap_or(1.0);
            (a.sin() * r, -a.cos() * r)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::conv::tests::{difference, noise};
    use super::*;

    #[test]
    fn running_sums_agree_with_the_direct_sum() {
        let ctx = FilterContext::default();
        let img = noise::<4>(90, 61);
        for (shape, r) in [(ring(64, None), 9.0), (ring(5, Some(0.4)), 14.0), (ring(3, None), 6.5), (ring(4, None), 1.0)] {
            let k = Kernel::polygon(&shape, r);
            assert!((k.w.iter().sum::<f32>() - 1.0).abs() < 1e-5);
            let slow = taps(&ctx, &img, &k.taps()).unwrap();
            assert!(difference(&blur(&ctx, &img, &k).unwrap(), &slow) < 2e-5, "{r}");
        }
    }

    #[test]
    fn a_point_becomes_the_shape_and_not_its_mirror_image() {
        let ctx = FilterContext::default();
        let mut dot = Img::new(41, 41);
        dot.px[20 * 41 + 20] = [1.0; 4];
        // The triangle points up, so the row above the center is shorter than the row below.
        let out = blur(&ctx, &dot, &Kernel::polygon(&ring(3, None), 12.0)).unwrap();
        let width = |y: usize| out.row(y).iter().filter(|p| p[0] > 1e-4).count();
        assert!(width(12) < width(16) && width(16) < width(24), "{} {} {}", width(12), width(16), width(24));
        assert_eq!(width(32), 0);
    }

    #[test]
    fn a_large_radius_uses_a_smaller_image_with_a_similar_result() {
        let ctx = FilterContext::default();
        let mut img = noise::<4>(240, 200);
        for (i, p) in img.px.iter_mut().enumerate() {
            let x = (i % 240) as f32 / 240.0;
            p[0] = p[0] * 0.2 + if x > 0.4 { 0.7 } else { 0.1 };
        }
        let make = |r: f32| Kernel::polygon(&ring(64, None), r);
        let full = blur(&ctx, &img, &make(40.0)).unwrap();
        let small = blur_scaled(&ctx, &img, 40.0, 14.0, make).unwrap();
        assert!(difference(&full, &small) < 0.01);
    }
}
