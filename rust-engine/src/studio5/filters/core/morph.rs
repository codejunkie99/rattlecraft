//! The largest or the smallest value around each pixel.

use rayon::prelude::*;

use super::super::registry::FilterContext;
use super::img::surface_from;
use crate::rt_core::raster::Surface;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Square,
    Round,
}

/// The half width of the area in each row of the shape, from the center row to the last one.
fn widths(r: usize, shape: Shape) -> Vec<usize> {
    (0..=r)
        .map(|dy| match shape {
            Shape::Square => r,
            // A pixel belongs to the disc when its center is not farther than r + 0.25. The
            // disc with the radius 1 is then a plus sign, and larger ones have no single
            // pixels at their four ends.
            Shape::Round => (((r as f32 + 0.25).powi(2) - (dy * dy) as f32).max(0.0).sqrt()) as usize,
        })
        .collect()
}

/// Replaces each byte with the largest value of the same channel in the area.
///
/// `line[x]` holds the largest value of `2^k` pixels that start at `x`. Two of these runs cover
/// each row of the area, so the time for a pixel grows only with the number of rows.
fn largest(ctx: &FilterContext, src: &[u8], w: usize, h: usize, r: usize, shape: Shape) -> Result<Vec<u8>, String> {
    // Nothing outside the image counts, so a larger radius than the image has the same result.
    let widths: Vec<usize> = widths(r, shape).into_iter().map(|v| v.min(w - 1)).take(h).collect();
    let pad = widths[0];
    let stride = (w + 2 * pad) * 4;
    let mut line = vec![0u8; stride * h];
    line.par_chunks_mut(stride).zip(src.par_chunks(w * 4)).for_each(|(l, s)| l[pad * 4..(pad + w) * 4].copy_from_slice(s));
    let mut out = vec![0u8; src.len()];
    let mut size = 1usize;
    loop {
        let rows: Vec<(isize, usize)> = widths
            .iter()
            .enumerate()
            .filter(|(_, v)| (2 * **v + 1).ilog2() == size.ilog2())
            .flat_map(|(dy, v)| [(dy as isize, *v), (-(dy as isize), *v)].into_iter().take(if dy == 0 { 1 } else { 2 }))
            .collect();
        out.par_chunks_mut(w * 4).enumerate().for_each(|(y, o)| {
            for &(dy, half) in &rows {
                let sy = y as isize + dy;
                if sy < 0 || sy >= h as isize || ctx.cancelled() {
                    continue;
                }
                let l = &line[sy as usize * stride..(sy as usize + 1) * stride];
                let a = &l[(pad - half) * 4..][..w * 4];
                let b = &l[(pad + half + 1 - size) * 4..][..w * 4];
                for ((o, a), b) in o.iter_mut().zip(a).zip(b) {
                    *o = (*o).max(*a).max(*b);
                }
            }
        });
        ctx.check()?;
        if size * 2 > 2 * pad + 1 {
            return Ok(out);
        }
        line.par_chunks_mut(stride).for_each(|l| {
            // Each value reads only a value to its right that is not changed yet.
            for x in 0..stride - size * 4 {
                l[x] = l[x].max(l[x + size * 4]);
            }
        });
        size *= 2;
    }
}

/// The largest (`max`) or the smallest value of each color channel. A radius with a fraction is
/// between the results of the two whole numbers.
///
/// Transparent pixels have no color. The smallest value makes the visible area grow, and the
/// largest value makes it shrink: transparency behaves like white paper.
pub fn extreme(ctx: &FilterContext, s: &Surface, radius: f32, shape: Shape, max: bool) -> Result<Surface, String> {
    let (w, h) = (s.w as usize, s.h as usize);
    let (low, part) = (radius.max(0.0).floor(), radius.max(0.0).fract());
    // The smallest value is the largest value of the inverted color.
    let flip = if max { 0 } else { 255 };
    let src: Vec<u8> = s
        .data
        .par_chunks_exact(4)
        .flat_map_iter(|p| {
            let c = |v: u8| if p[3] == 0 { 0 } else { v ^ flip };
            [c(p[0]), c(p[1]), c(p[2]), if max { 255 - p[3] } else { p[3] }]
        })
        .collect();
    let at = |r: f32| if r < 1.0 { Ok(src.clone()) } else { largest(ctx, &src, w, h, r as usize, shape) };
    let mut out = at(low)?;
    if part > 0.001 {
        let next = at(low + 1.0)?;
        out.par_iter_mut().zip(&next).for_each(|(a, b)| *a = (*a as f32 + (*b as f32 - *a as f32) * part + 0.5) as u8);
    }
    out.par_chunks_exact_mut(4).for_each(|p| {
        let a = if max { 255 - p[3] } else { p[3] };
        p.copy_from_slice(&[p[0] ^ flip, p[1] ^ flip, p[2] ^ flip, a]);
        if a == 0 {
            p.fill(0);
        }
    });
    Ok(surface_from(w, h, out))
}

#[cfg(test)]
mod tests {
    use super::super::random::hash;
    use super::*;

    fn picture(w: usize, h: usize) -> Surface {
        surface_from(w, h, (0..w * h).flat_map(|i| [0, 1, 2].map(|c| (hash(&[i as i32, c]) >> 24) as u8).into_iter().chain([255])).collect())
    }

    #[test]
    fn the_result_is_the_same_as_a_search_of_the_area() {
        let ctx = FilterContext::default();
        for (w, h) in [(23, 17), (1, 9), (9, 1), (1, 1)] {
            let s = picture(w, h);
            for (r, shape) in [(1, Shape::Square), (3, Shape::Square), (1, Shape::Round), (2, Shape::Round), (6, Shape::Round), (40, Shape::Round)] {
                for max in [true, false] {
                    let out = extreme(&ctx, &s, r as f32, shape, max).unwrap();
                    for (x, y) in (0..h as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))) {
                        let area = (0..h as i32).flat_map(|j| (0..w as i32).map(move |i| (i, j))).filter(|(i, j)| {
                            let (dx, dy) = (i - x, j - y);
                            match shape {
                                Shape::Square => dx.abs() <= r && dy.abs() <= r,
                                Shape::Round => ((dx * dx + dy * dy) as f32) <= (r as f32 + 0.25).powi(2),
                            }
                        });
                        let v = area.map(|(i, j)| s.data[((j * w as i32 + i) * 4) as usize]);
                        let want = if max { v.max() } else { v.min() }.unwrap();
                        assert_eq!(out.data[((y * w as i32 + x) * 4) as usize], want, "{w}x{h} r{r} {x},{y}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_fraction_is_between_two_whole_radii() {
        let ctx = FilterContext::default();
        let s = picture(30, 30);
        let at = |r: f32| extreme(&ctx, &s, r, Shape::Square, true).unwrap();
        let (a, m, b) = (at(1.0), at(1.5), at(2.0));
        for ((a, m), b) in a.data.iter().zip(&m.data).zip(&b.data) {
            assert!((*m as f32 - (*a as f32 + *b as f32) / 2.0).abs() <= 0.5);
        }
        assert_eq!(at(0.0).data, s.data);
    }

    #[test]
    fn the_smallest_value_makes_a_shape_grow_without_a_dark_edge() {
        let ctx = FilterContext::default();
        let mut s = Surface::blank(11, 11);
        for (x, y) in (4..7).flat_map(|y| (4..7).map(move |x| (x, y))) {
            s.set_pixel(x, y, crate::rt_core::color::Rgba8::new(200, 90, 10, 255));
        }
        let count = |s: &Surface| s.data.chunks(4).filter(|p| *p == [200, 90, 10, 255]).count();
        let empty = |s: &Surface| s.data.chunks(4).filter(|p| p[3] == 0).count();
        let grown = extreme(&ctx, &s, 1.0, Shape::Square, false).unwrap();
        assert_eq!((count(&grown), empty(&grown)), (25, 121 - 25));
        let small = extreme(&ctx, &s, 1.0, Shape::Square, true).unwrap();
        assert_eq!((count(&small), empty(&small)), (1, 120));
    }
}
