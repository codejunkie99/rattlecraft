//! The visible form of a selection: outlines for the marching ants and overlay pixels.

use rayon::prelude::*;

use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Mask8;

/// A closed line in document coordinates. The last point connects to the first point.
pub type Contour = Vec<(f32, f32)>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutlineOptions {
    /// Largest distance in pixels between the outline and its simple form. 0 keeps all corners.
    pub tolerance: f32,
    /// `true` follows the borders between pixels. `false` uses the values of anti-aliased
    /// pixels to find the position of the edge inside a pixel.
    pub pixel_edges: bool,
    /// Contours that are smaller than this number of pixels in both directions are removed.
    pub min_size: f32,
}

impl Default for OutlineOptions {
    fn default() -> Self {
        Self { tolerance: 0.2, pixel_edges: false, min_size: 0.0 }
    }
}

/// The outline of the pixels that are at least 50 % selected.
///
/// Outer contours run clockwise on the screen, and holes run counterclockwise. The function
/// is fast enough to run for each change of the selection.
pub fn outline(m: &Mask8) -> Vec<Contour> {
    outline_with(m, OutlineOptions::default())
}

pub fn outline_with(m: &Mask8, o: OutlineOptions) -> Vec<Contour> {
    let (w, h) = (m.w as usize, m.h as usize);
    if m.data.len() < w * h || w == 0 {
        return Vec::new();
    }
    // The columns where a run of selected pixels starts. Each contour has such an edge.
    let starts: Vec<Vec<u32>> = m.data.par_chunks(w).map(run_starts).collect();
    let trace = Trace { w: w as i32, h: h as i32, data: &m.data, pixel_edges: o.pixel_edges };
    let mut seen = vec![0u64; (w * h).div_ceil(64)];
    let mut raw = Vec::new();
    for (y, list) in starts.iter().enumerate() {
        for &x in list {
            let i = y * w + x as usize;
            if seen[i / 64] >> (i % 64) & 1 == 0 {
                raw.push(trace.contour(x as i32, y as i32, &mut seen));
            }
        }
    }
    raw.into_par_iter()
        .filter(|c| o.min_size <= 0.0 || size(c) >= o.min_size)
        .map(|c| if o.tolerance > 0.0 { simplify(c, o.tolerance) } else { c })
        .filter(|c| c.len() >= 3)
        .collect()
}

fn size(c: &Contour) -> f32 {
    let mut b = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in c {
        b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
    }
    (b.2 - b.0).max(b.3 - b.1)
}

/// The start of each run of values of at least 128.
fn run_starts(row: &[u8]) -> Vec<u32> {
    let mut out = Vec::new();
    let mut inside = false;
    for (i, block) in row.chunks(64).enumerate() {
        // Most blocks are fully inside or fully outside.
        let (lo, hi) = block.iter().fold((255u8, 0u8), |(l, h), &v| (l.min(v), h.max(v)));
        if hi < 128 {
            inside = false;
            continue;
        }
        if lo >= 128 && inside {
            continue;
        }
        for (j, &v) in block.iter().enumerate() {
            if v >= 128 && !inside {
                out.push((i * 64 + j) as u32);
            }
            inside = v >= 128;
        }
    }
    out
}

struct Trace<'a> {
    w: i32,
    h: i32,
    data: &'a [u8],
    pixel_edges: bool,
}

/// Directions along the borders between pixels: up, right, down, left.
const STEP: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];

impl Trace<'_> {
    #[inline]
    fn value(&self, x: i32, y: i32) -> u8 {
        if x < 0 || y < 0 || x >= self.w || y >= self.h { 0 } else { self.data[(y * self.w + x) as usize] }
    }

    /// Follows the border of the selected pixels, with the selected side on the right. The
    /// contour starts at the left side of the pixel `(x, y)`.
    fn contour(&self, x: i32, y: i32, seen: &mut [u64]) -> Contour {
        let mut out: Contour = Vec::new();
        let (sx, sy) = (x, y + 1);
        // The current corner between pixels, and the direction of the next border.
        let (mut vx, mut vy, mut dir) = (sx, sy, 0usize);
        loop {
            // The pixels to the right and to the left of the border.
            let (right, left) = match dir {
                0 => ((vx, vy - 1), (vx - 1, vy - 1)),
                1 => ((vx, vy), (vx, vy - 1)),
                2 => ((vx - 1, vy), (vx, vy)),
                _ => ((vx - 1, vy - 1), (vx - 1, vy)),
            };
            if dir == 0 {
                let i = (right.1 * self.w + right.0) as usize;
                seen[i / 64] |= 1 << (i % 64);
            }
            if !self.pixel_edges {
                push(&mut out, self.crossing(right, left));
            }
            vx += STEP[dir].0;
            vy += STEP[dir].1;
            let corner = [self.value(vx - 1, vy - 1), self.value(vx, vy - 1), self.value(vx, vy), self.value(vx - 1, vy)];
            // The two pixels in front of the corner.
            let (front_left, front_right) = (corner[dir], corner[(dir + 1) % 4]);
            let next = match (front_left >= 128, front_right >= 128) {
                (false, true) => dir,
                (true, true) => (dir + 3) % 4,
                (false, false) => (dir + 1) % 4,
                // Two selected pixels touch at a corner. The mean value tells whether they connect.
                (true, false) => {
                    if corner.iter().map(|&v| v as u32).sum::<u32>() > 510 {
                        (dir + 3) % 4
                    } else {
                        (dir + 1) % 4
                    }
                }
            };
            if next != dir && (self.pixel_edges || corner.iter().all(|&v| v == 0 || v == 255)) {
                push(&mut out, (vx as f32, vy as f32));
            }
            dir = next;
            if (vx, vy, dir) == (sx, sy, 0) {
                break;
            }
        }
        // The start is not a corner if the contour goes on in a straight line there.
        while out.len() > 3 && straight(out[out.len() - 2], out[out.len() - 1], out[0]) {
            out.pop();
        }
        while out.len() > 3 && straight(out[out.len() - 1], out[0], out[1]) {
            out.remove(0);
        }
        out
    }

    /// The point between the centers of a selected and an unselected pixel where the linear
    /// interpolation of the two values is 50 %.
    fn crossing(&self, inside: (i32, i32), outside: (i32, i32)) -> (f32, f32) {
        let (a, b) = (self.value(inside.0, inside.1) as f32, self.value(outside.0, outside.1) as f32);
        let canvas = outside.0 >= 0 && outside.1 >= 0 && outside.0 < self.w && outside.1 < self.h;
        let t = if canvas { (a - 127.5) / (a - b) } else { 0.5 };
        let (cx, cy) = (inside.0 as f32 + 0.5, inside.1 as f32 + 0.5);
        (cx + t * (outside.0 - inside.0) as f32, cy + t * (outside.1 - inside.1) as f32)
    }
}

/// True if the point `b` is on the straight line from `a` to `c`.
fn straight(a: (f32, f32), b: (f32, f32), c: (f32, f32)) -> bool {
    let (ux, uy, vx, vy) = (b.0 - a.0, b.1 - a.1, c.0 - b.0, c.1 - b.1);
    ux * vy - uy * vx == 0.0 && ux * vx + uy * vy >= 0.0
}

fn push(out: &mut Contour, p: (f32, f32)) {
    if out.last() == Some(&p) {
        return;
    }
    if let [.., a, b] = out[..] {
        if straight(a, b, p) {
            out.pop();
        }
    }
    out.push(p);
}

/// Removes points of a closed line with the algorithm of Douglas and Peucker.
pub fn simplify(points: Contour, tolerance: f32) -> Contour {
    let n = points.len();
    if n < 4 {
        return points;
    }
    let far = |from: usize| {
        let (x, y) = points[from];
        (0..n).max_by(|&i, &j| {
            let d = |k: usize| (points[k].0 - x).powi(2) + (points[k].1 - y).powi(2);
            d(i).total_cmp(&d(j))
        })
    };
    // Two points that are far from each other are always corners of the simple form.
    let a = far(0).unwrap_or(0);
    let b = far(a).unwrap_or(0);
    let (a, b) = (a.min(b), a.max(b));
    if a == b {
        return points;
    }
    let at = |i: usize| points[i % n];
    let mut keep = vec![false; n];
    keep[a] = true;
    keep[b] = true;
    let mut stack = vec![(a, b), (b, a + n)];
    let limit = tolerance * tolerance;
    while let Some((i, j)) = stack.pop() {
        if j <= i + 1 {
            continue;
        }
        let (p, q) = (at(i), at(j));
        let (dx, dy) = (q.0 - p.0, q.1 - p.1);
        let len2 = dx * dx + dy * dy;
        let (mut worst, mut index) = (limit, 0);
        for k in i + 1..j {
            let (ex, ey) = (at(k).0 - p.0, at(k).1 - p.1);
            let d = if len2 > 0.0 {
                // The distance to the segment, not to the infinite line.
                let t = ((ex * dx + ey * dy) / len2).clamp(0.0, 1.0);
                (ex - t * dx).powi(2) + (ey - t * dy).powi(2)
            } else {
                ex * ex + ey * ey
            };
            if d > worst {
                (worst, index) = (d, k);
            }
        }
        if index > 0 {
            keep[index % n] = true;
            stack.push((i, index));
            stack.push((index, j));
        }
    }
    points.into_iter().zip(keep).filter_map(|(p, k)| k.then_some(p)).collect()
}

/// The part of the image that an overlay covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cover {
    /// The pixels outside of the selection, as in the Quick Mask mode.
    Masked,
    Selected,
}

/// The pixels of a color overlay: straight-alpha RGBA in the size of the mask. The alpha of
/// `color` is the opacity of the overlay.
pub fn overlay_pixels(m: &Mask8, color: Rgba8, cover: Cover) -> Vec<u8> {
    let table = overlay_alpha(color.a, cover);
    let mut out = vec![0u8; m.data.len() * 4];
    out.par_chunks_mut(m.w.max(1) as usize * 4).zip(m.data.par_chunks(m.w.max(1) as usize)).for_each(|(row, mask)| {
        for (p, &v) in row.chunks_exact_mut(4).zip(mask) {
            p.copy_from_slice(&[color.r, color.g, color.b, table[v as usize]]);
        }
    });
    out
}

/// Blends a color overlay into RGBA pixels of the same size as the mask.
pub fn blend_overlay(rgba: &mut [u8], m: &Mask8, color: Rgba8, cover: Cover) {
    if rgba.len() != m.data.len() * 4 {
        return;
    }
    let table = overlay_alpha(color.a, cover);
    let w = m.w.max(1) as usize;
    rgba.par_chunks_mut(w * 4).zip(m.data.par_chunks(w)).for_each(|(row, mask)| {
        for (p, &v) in row.chunks_exact_mut(4).zip(mask) {
            let a = table[v as usize] as u32;
            if a == 0 {
                continue;
            }
            let under = p[3] as u32 * (255 - a);
            let sum = a * 255 + under;
            for (c, s) in p.iter_mut().zip([color.r, color.g, color.b]) {
                *c = ((s as u32 * a * 255 + *c as u32 * under + sum / 2) / sum) as u8;
            }
            p[3] = ((sum + 127) / 255) as u8;
        }
    });
}

fn overlay_alpha(opacity: u8, cover: Cover) -> [u8; 256] {
    std::array::from_fn(|v| {
        let part = if cover == Cover::Selected { v as u8 } else { 255 - v as u8 };
        super::mask::mul(opacity, part)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::outline::{FillRule, fill_polygons};
    use crate::studio5::select::shapes::{Frame, ellipse, rectangle};

    fn area(c: &Contour) -> f32 {
        (0..c.len()).map(|i| (c[i], c[(i + 1) % c.len()])).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum::<f32>() / 2.0
    }

    #[test]
    fn a_rectangle_has_four_corners() {
        let m = rectangle(30, 20, Frame { x0: 4.0, y0: 3.0, x1: 25.0, y1: 17.0 });
        for pixel_edges in [false, true] {
            let c = outline_with(&m, OutlineOptions { tolerance: 0.0, pixel_edges, min_size: 0.0 });
            assert_eq!(c.len(), 1);
            let mut p = c[0].clone();
            p.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            assert_eq!(p, [(4.0, 3.0), (4.0, 17.0), (25.0, 3.0), (25.0, 17.0)]);
            assert_eq!(area(&c[0]), 21.0 * 14.0);
        }
        // The complete canvas: the contour is the canvas edge.
        let c = outline(&Mask8::new(7, 5, 255));
        assert_eq!((c.len(), c[0].len(), area(&c[0])), (1, 4, 35.0));
        assert!(outline(&Mask8::new(7, 5, 127)).is_empty());
    }

    #[test]
    fn an_anti_aliased_edge_gives_its_position_inside_the_pixel() {
        let m = rectangle(30, 20, Frame { x0: 4.25, y0: 3.0, x1: 25.0, y1: 17.0 });
        let c = outline(&m);
        let left = c[0].iter().map(|p| p.0).fold(f32::MAX, f32::min);
        // Linear interpolation between the values 0, 191 and 255 gives 4.17.
        assert!((left - 4.17).abs() < 0.02, "{left}");
        let circle = ellipse(200, 200, Frame { x0: 40.3, y0: 40.0, x1: 160.3, y1: 160.0 });
        let c = outline(&circle);
        assert_eq!(c.len(), 1);
        for &(x, y) in &c[0] {
            let r = (x - 100.3).hypot(y - 100.0);
            assert!((r - 60.0).abs() < 0.12, "a point at radius {r}");
        }
        assert!(c[0].len() < 120, "{} points", c[0].len());
        assert!((area(&c[0]) - std::f32::consts::PI * 3600.0).abs() < 60.0);
    }

    #[test]
    fn holes_and_separate_parts_have_their_own_contour() {
        let mut m = rectangle(40, 40, Frame { x0: 5.0, y0: 5.0, x1: 30.0, y1: 30.0 });
        for y in 10..15 {
            for x in 12..20 {
                m.set(x, y, 0);
            }
        }
        m.set(35, 35, 255);
        let c = outline(&m);
        let mut areas: Vec<f32> = c.iter().map(area).collect();
        areas.sort_by(f32::total_cmp);
        assert_eq!(areas, [-40.0, 1.0, 625.0]);
        let large = outline_with(&m, OutlineOptions { min_size: 3.0, ..Default::default() });
        assert_eq!(large.len(), 2);
    }

    #[test]
    fn the_exact_outline_gives_the_same_mask_again() {
        // Pixels that touch only at a corner are the difficult case.
        let bits = crate::studio5::select::distance::test_noise(48 * 31, 5);
        let mut m = Mask8::new(48, 31, 0);
        m.data.iter_mut().zip(&bits).for_each(|(v, b)| *v = if b % 3 == 0 { 255 } else { 0 });
        for pixel_edges in [false, true] {
            let c = outline_with(&m, OutlineOptions { tolerance: 0.0, pixel_edges, min_size: 0.0 });
            assert_eq!(fill_polygons(&c, 48, 31, FillRule::EvenOdd).data, m.data);
        }
    }

    #[test]
    fn simplification_keeps_the_distance_limit() {
        let circle: Contour = (0..720)
            .map(|i| {
                let a = i as f32 * std::f32::consts::PI / 360.0;
                (100.0 * a.cos(), 100.0 * a.sin())
            })
            .collect();
        let s = simplify(circle.clone(), 0.5);
        assert!(s.len() < 64 && s.len() > 12, "{}", s.len());
        for p in &circle {
            let d = (0..s.len())
                .map(|i| {
                    let (a, b) = (s[i], s[(i + 1) % s.len()]);
                    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
                })
                .fold(f32::MAX, f32::min);
            assert!(d <= 0.501, "{d}");
        }
    }

    #[test]
    fn the_overlay_covers_the_masked_or_the_selected_pixels() {
        let m = Mask8 { w: 3, h: 1, data: vec![0, 128, 255] };
        let red = Rgba8::new(255, 0, 0, 128);
        let alpha = |c| overlay_pixels(&m, red, c).chunks(4).map(|p| p[3]).collect::<Vec<_>>();
        assert_eq!(alpha(Cover::Masked), [128, 64, 0]);
        assert_eq!(alpha(Cover::Selected), [0, 64, 128]);
        let mut image = [0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 0, 0];
        blend_overlay(&mut image, &m, red, Cover::Masked);
        assert_eq!(image, [128, 0, 127, 255, 64, 0, 191, 255, 0, 0, 0, 0]);
        blend_overlay(&mut [0; 5], &m, red, Cover::Masked);
    }
}
