//! Draws flat colored areas that share their borders, with exact anti-aliasing.
//!
//! The image is a map: each border line has one color on its left side and one on its right
//! side. A row starts with no color. Each line that crosses the row adds the difference of
//! its two colors, in proportion to the covered area of the pixel. The running sum along the
//! row is then the color of the map. Areas that share a line have no gap between them.

use rayon::prelude::*;

use super::buf::Img;

/// A border line in pixel units. `(0, 0)` is the top left corner of the image. `step` is the
/// color to the right of the line minus the color to the left.
#[derive(Clone, Copy, Debug)]
pub struct Border {
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub step: [f32; 3],
}

const BAND: usize = 32;

/// Fills the map that `borders` describe. The outside of the map has the color 0.
pub fn fill_map(w: usize, h: usize, borders: &[Border]) -> Img {
    let mut bands = vec![Vec::new(); h.div_ceil(BAND)];
    for (i, l) in borders.iter().enumerate() {
        let (top, bottom) = (l.a[1].min(l.b[1]), l.a[1].max(l.b[1]));
        if !(bottom > 0.0 && top < h as f32 && bottom > top) {
            continue;
        }
        let first = top.max(0.0) as usize / BAND;
        let last = (bottom.min(h as f32 - 0.5) as usize / BAND).min(bands.len() - 1);
        for band in &mut bands[first..=last] {
            band.push(i as u32);
        }
    }
    let mut v = vec![[0.0f32, 0.0, 0.0, 1.0]; w * h];
    v.par_chunks_mut(w * BAND).zip(bands.par_iter()).enumerate().for_each(|(n, (rows, list))| {
        let y0 = n * BAND;
        let count = rows.len() / w;
        // One extra cell on the right takes the part of a line that lies beyond the last pixel.
        let mut acc = vec![[0.0f32; 3]; (w + 2) * count];
        for i in list {
            add_line(&mut acc, w, y0, count, &borders[*i as usize]);
        }
        for (row, acc) in rows.chunks_mut(w).zip(acc.chunks(w + 2)) {
            let mut sum = [0.0f32; 3];
            for (p, a) in row.iter_mut().zip(acc) {
                for i in 0..3 {
                    sum[i] += a[i];
                    p[i] = sum[i];
                }
            }
        }
    });
    Img { w, h, v }
}

fn add_line(acc: &mut [[f32; 3]], w: usize, y0: usize, rows: usize, l: &Border) {
    let (p, q) = if l.a[1] <= l.b[1] { (l.a, l.b) } else { (l.b, l.a) };
    let slope = (q[0] - p[0]) / (q[1] - p[1]);
    let x_at = |y: f32| (p[0] + (y - p[1]) * slope).clamp(p[0].min(q[0]), p[0].max(q[0]));
    let first = (p[1].max(y0 as f32) as usize).max(y0);
    for y in first..y0 + rows {
        let (top, bottom) = (p[1].max(y as f32), q[1].min(y as f32 + 1.0));
        if bottom <= top {
            break;
        }
        let row = &mut acc[(y - y0) * (w + 2)..(y - y0 + 1) * (w + 2)];
        let limit = w as f32;
        let (a, b) = (x_at(top).clamp(0.0, limit), x_at(bottom).clamp(0.0, limit));
        let (left, right) = (a.min(b), a.max(b));
        let high = bottom - top;
        let mut add = |i: usize, k: f32| {
            for (c, s) in row[i].iter_mut().zip(&l.step) {
                *c += s * k * high;
            }
        };
        let (li, ri) = (left.floor() as usize, right.floor() as usize);
        if li == ri {
            // The part of this pixel to the right of the line, and the rest for all later pixels.
            let mid = (left + right) * 0.5 - li as f32;
            add(li, 1.0 - mid);
            add(li + 1, mid);
            continue;
        }
        // `covered(x)` is the area to the right of the line, summed over all pixels before `x`.
        let inv = 1.0 / (right - left);
        let covered = |x: f32| {
            let t = (x.min(right) - left).max(0.0);
            t * t * 0.5 * inv + (x - right).max(0.0)
        };
        let (mut before, mut last) = (0.0, 0.0);
        for i in li..=ri + 1 {
            let upto = covered(i as f32 + 1.0);
            let part = upto - before;
            add(i.min(w + 1), part - last);
            last = part;
            before = upto;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn polygon(points: &[[f32; 2]], c: [f32; 3]) -> Vec<Border> {
        let n = points.len();
        (0..n)
            .map(|i| {
                let (a, b) = (points[i], points[(i + 1) % n]);
                // With y down and a clockwise outline, a line that goes up has the area on its right.
                let s = if b[1] < a[1] { 1.0 } else { -1.0 };
                Border { a, b, step: c.map(|v| v * s) }
            })
            .collect()
    }

    #[test]
    fn a_rectangle_covers_its_exact_area() {
        let m = fill_map(8, 6, &polygon(&[[1.25, 1.5], [6.75, 1.5], [6.75, 4.25], [1.25, 4.25]], [1.0, 0.5, 0.0]));
        let sum: f32 = m.v.iter().map(|p| p[0]).sum();
        assert!((sum - 5.5 * 2.75).abs() < 1e-4, "{sum}");
        assert!((m.get(1, 2)[0] - 0.75).abs() < 1e-5 && (m.get(1, 1)[0] - 0.375).abs() < 1e-5);
        assert!((m.get(3, 3)[1] - 0.5).abs() < 1e-5 && m.get(7, 3)[0].abs() < 1e-5);
    }

    #[test]
    fn slanted_shapes_have_the_exact_area_and_stay_in_range() {
        let points = [[3.2, 0.7], [27.9, 11.1], [14.4, 38.6]];
        let area =
            0.5 * ((points[1][0] - points[0][0]) * (points[2][1] - points[0][1]) - (points[2][0] - points[0][0]) * (points[1][1] - points[0][1]));
        let m = fill_map(32, 40, &polygon(&points, [1.0; 3]));
        let sum: f32 = m.v.iter().map(|p| p[0]).sum();
        assert!((sum - area).abs() < 1e-2, "{sum} {area}");
        assert!(m.v.iter().all(|p| (-1e-4..=1.0001).contains(&p[0])));
    }

    #[test]
    fn a_shape_that_leaves_the_image_is_cut() {
        let m = fill_map(10, 10, &polygon(&[[-20.0, -9.0], [40.0, -9.0], [40.0, 30.0], [-20.0, 30.0]], [0.3, 0.6, 0.9]));
        assert!(m.v.iter().all(|p| (p[0] - 0.3).abs() < 1e-5 && (p[2] - 0.9).abs() < 1e-5));
        let m = fill_map(1, 1, &polygon(&[[-5.0, -5.0], [0.5, -5.0], [0.5, 7.0], [-5.0, 7.0]], [1.0; 3]));
        assert!((m.v[0][0] - 0.5).abs() < 1e-5);
    }
}
