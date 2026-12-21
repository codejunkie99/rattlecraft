//! Shared vector outlines and one anti-aliased fill rasterizer.
//!
//! Type, shapes, vector masks and print marks use this code, so an outline has the same
//! edge pixels in each feature. The rasterizer samples each pixel row on several
//! sub-scanlines and computes the exact horizontal coverage on each of them.

use rayon::prelude::*;

use crate::rt_core::raster::Mask8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seg {
    Move(f32, f32),
    Line(f32, f32),
    /// Quadratic curve: control point, end point.
    Quad(f32, f32, f32, f32),
    /// Cubic curve: two control points, end point.
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillRule {
    NonZero,
    EvenOdd,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outline {
    pub segs: Vec<Seg>,
}

/// Sub-scanlines for each pixel row.
const SUB: usize = 16;
/// Largest distance in pixels between a curve and its line segments.
const FLATNESS: f32 = 0.01;

impl Outline {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn move_to(&mut self, x: f32, y: f32) {
        self.segs.push(Seg::Move(x, y));
    }

    pub fn line_to(&mut self, x: f32, y: f32) {
        self.segs.push(Seg::Line(x, y));
    }

    pub fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.segs.push(Seg::Quad(cx, cy, x, y));
    }

    pub fn cubic_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.segs.push(Seg::Cubic(ax, ay, bx, by, x, y));
    }

    pub fn close(&mut self) {
        self.segs.push(Seg::Close);
    }

    pub fn is_empty(&self) -> bool {
        self.segs.is_empty()
    }

    /// Changes each point with `f`. Use it for affine transforms.
    pub fn map(&self, mut f: impl FnMut(f32, f32) -> (f32, f32)) -> Outline {
        let segs = self
            .segs
            .iter()
            .map(|s| match *s {
                Seg::Move(x, y) => {
                    let p = f(x, y);
                    Seg::Move(p.0, p.1)
                }
                Seg::Line(x, y) => {
                    let p = f(x, y);
                    Seg::Line(p.0, p.1)
                }
                Seg::Quad(cx, cy, x, y) => {
                    let (c, p) = (f(cx, cy), f(x, y));
                    Seg::Quad(c.0, c.1, p.0, p.1)
                }
                Seg::Cubic(ax, ay, bx, by, x, y) => {
                    let (a, b, p) = (f(ax, ay), f(bx, by), f(x, y));
                    Seg::Cubic(a.0, a.1, b.0, b.1, p.0, p.1)
                }
                Seg::Close => Seg::Close,
            })
            .collect();
        Outline { segs }
    }

    pub fn append(&mut self, other: &Outline) {
        self.segs.extend_from_slice(&other.segs);
    }

    /// Converts the outline to closed polygons. Points that are not finite are removed.
    pub fn flatten(&self) -> Vec<Vec<(f32, f32)>> {
        self.polylines().into_iter().map(|(points, _)| points).filter(|p| p.len() >= 3).collect()
    }

    /// Converts the outline to polylines. The flag is true for a closed contour.
    pub fn polylines(&self) -> Vec<(Vec<(f32, f32)>, bool)> {
        let mut out: Vec<(Vec<(f32, f32)>, bool)> = Vec::new();
        let mut cur: Vec<(f32, f32)> = Vec::new();
        let mut start = (0.0f32, 0.0f32);
        let mut pen = (0.0f32, 0.0f32);
        let finite = |v: &[f32]| v.iter().all(|c| c.is_finite());
        for seg in &self.segs {
            match *seg {
                Seg::Move(x, y) => {
                    if cur.len() > 1 {
                        out.push((std::mem::take(&mut cur), false));
                    }
                    cur.clear();
                    if finite(&[x, y]) {
                        cur.push((x, y));
                        start = (x, y);
                        pen = start;
                    }
                }
                Seg::Close => {
                    if cur.len() > 1 {
                        out.push((std::mem::take(&mut cur), true));
                    }
                    cur.clear();
                    pen = start;
                }
                Seg::Line(..) | Seg::Quad(..) | Seg::Cubic(..) => {
                    if cur.is_empty() {
                        cur.push(pen);
                    }
                    match *seg {
                        Seg::Line(x, y) if finite(&[x, y]) => {
                            cur.push((x, y));
                            pen = (x, y);
                        }
                        Seg::Quad(cx, cy, x, y) if finite(&[cx, cy, x, y]) => {
                            // Second difference of the curve gives the number of segments.
                            let d = ((pen.0 - 2.0 * cx + x).hypot(pen.1 - 2.0 * cy + y)) * 0.25;
                            let n = steps(d);
                            for i in 1..=n {
                                let t = i as f32 / n as f32;
                                let u = 1.0 - t;
                                cur.push((
                                    u * u * pen.0 + 2.0 * u * t * cx + t * t * x,
                                    u * u * pen.1 + 2.0 * u * t * cy + t * t * y,
                                ));
                            }
                            pen = (x, y);
                        }
                        Seg::Cubic(ax, ay, bx, by, x, y) if finite(&[ax, ay, bx, by, x, y]) => {
                            let d1 = (pen.0 - 2.0 * ax + bx).hypot(pen.1 - 2.0 * ay + by);
                            let d2 = (ax - 2.0 * bx + x).hypot(ay - 2.0 * by + y);
                            let n = steps(d1.max(d2) * 0.75);
                            for i in 1..=n {
                                let t = i as f32 / n as f32;
                                let u = 1.0 - t;
                                let (c0, c1, c2, c3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                                cur.push((
                                    c0 * pen.0 + c1 * ax + c2 * bx + c3 * x,
                                    c0 * pen.1 + c1 * ay + c2 * by + c3 * y,
                                ));
                            }
                            pen = (x, y);
                        }
                        _ => {}
                    }
                }
            }
        }
        if cur.len() > 1 {
            out.push((cur, false));
        }
        out
    }

    /// The box around all points of the flattened outline: `(min_x, min_y, max_x, max_y)`.
    pub fn bounds(&self) -> Option<(f32, f32, f32, f32)> {
        let mut b: Option<(f32, f32, f32, f32)> = None;
        for (points, _) in self.polylines() {
            for (x, y) in points {
                b = Some(match b {
                    None => (x, y, x, y),
                    Some(b) => (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y)),
                });
            }
        }
        b
    }

    /// Fills the outline into a mask of `w` x `h` pixels. 255 is full coverage.
    pub fn fill(&self, w: u32, h: u32, rule: FillRule) -> Mask8 {
        fill_polygons(&self.flatten(), w, h, rule)
    }
}

fn steps(deviation: f32) -> usize {
    ((deviation / FLATNESS).sqrt().ceil() as usize).clamp(1, 256)
}

struct Edge {
    x0: f32,
    y0: f32,
    y1: f32,
    slope: f32,
    dir: i32,
}

/// Fills closed polygons into a mask of `w` x `h` pixels. 255 is full coverage.
pub fn fill_polygons(polygons: &[Vec<(f32, f32)>], w: u32, h: u32, rule: FillRule) -> Mask8 {
    let mut mask = Mask8::new(w, h, 0);
    if w == 0 || h == 0 {
        return mask;
    }
    // Each row keeps a list of the edges that cross it.
    let mut edges: Vec<Edge> = Vec::new();
    for poly in polygons {
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            if a.1 == b.1 || !(a.0.is_finite() && a.1.is_finite() && b.0.is_finite() && b.1.is_finite()) {
                continue;
            }
            let (p, q, dir) = if a.1 < b.1 { (a, b, 1) } else { (b, a, -1) };
            if q.1 <= 0.0 || p.1 >= h as f32 {
                continue;
            }
            edges.push(Edge { x0: p.0, y0: p.1, y1: q.1, slope: (q.0 - p.0) / (q.1 - p.1), dir });
        }
    }
    let mut rows: Vec<Vec<u32>> = vec![Vec::new(); h as usize];
    for (i, e) in edges.iter().enumerate() {
        let first = e.y0.max(0.0) as usize;
        let last = (e.y1.ceil() as usize).min(h as usize);
        for row in &mut rows[first.min(h as usize)..last] {
            row.push(i as u32);
        }
    }
    let width = w as usize;
    mask.data.par_chunks_mut(width).zip(rows.par_iter()).enumerate().for_each(|(y, (out, list))| {
        if list.is_empty() {
            return;
        }
        // `cover[x]` is the part of the pixel that is inside, in units of one sub-scanline.
        let mut cover = vec![0.0f32; width + 1];
        let mut delta = vec![0.0f32; width + 1];
        let mut hits: Vec<(f32, i32)> = Vec::with_capacity(list.len());
        for s in 0..SUB {
            let sy = y as f32 + (s as f32 + 0.5) / SUB as f32;
            hits.clear();
            for &i in list {
                let e = &edges[i as usize];
                if sy >= e.y0 && sy < e.y1 {
                    hits.push((e.x0 + (sy - e.y0) * e.slope, e.dir));
                }
            }
            hits.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut winding = 0;
            for pair in 0..hits.len().saturating_sub(1) {
                winding += hits[pair].1;
                let inside = match rule {
                    FillRule::NonZero => winding != 0,
                    FillRule::EvenOdd => pair % 2 == 0,
                };
                if inside {
                    add_span(&mut cover, &mut delta, hits[pair].0, hits[pair + 1].0, width);
                }
            }
        }
        let mut run = 0.0f32;
        for x in 0..width {
            run += delta[x];
            out[x] = (((run + cover[x]) / SUB as f32).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    });
    mask
}

/// Adds the span from `x0` to `x1`. Full pixels go to the difference array `delta`.
fn add_span(cover: &mut [f32], delta: &mut [f32], x0: f32, x1: f32, width: usize) {
    let a = x0.clamp(0.0, width as f32);
    let b = x1.clamp(0.0, width as f32);
    if b <= a {
        return;
    }
    let (ia, ib) = (a as usize, b as usize);
    if ia == ib {
        cover[ia] += b - a;
        return;
    }
    cover[ia] += (ia + 1) as f32 - a;
    cover[ib] += b - ib as f32;
    delta[ia + 1] += 1.0;
    delta[ib] -= 1.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Outline {
        let mut o = Outline::new();
        o.move_to(x0, y0);
        o.line_to(x1, y0);
        o.line_to(x1, y1);
        o.line_to(x0, y1);
        o.close();
        o
    }

    #[test]
    fn a_rectangle_has_exact_edge_coverage() {
        let m = rect(1.25, 1.5, 4.5, 3.0).fill(6, 5, FillRule::NonZero);
        assert_eq!(m.get(2, 2), 255);
        assert_eq!(m.get(1, 2), 191);
        assert_eq!(m.get(4, 2), 128);
        assert_eq!(m.get(2, 1), 128);
        assert_eq!((m.get(0, 2), m.get(5, 2), m.get(2, 3), m.get(2, 0)), (0, 0, 0, 0));
    }

    #[test]
    fn the_fill_rules_differ_for_nested_contours() {
        let mut o = rect(0.0, 0.0, 10.0, 10.0);
        o.append(&rect(3.0, 3.0, 7.0, 7.0));
        assert_eq!(o.fill(10, 10, FillRule::NonZero).get(5, 5), 255);
        assert_eq!(o.fill(10, 10, FillRule::EvenOdd).get(5, 5), 0);
        assert_eq!(o.fill(10, 10, FillRule::EvenOdd).get(1, 1), 255);
    }

    #[test]
    fn a_circle_has_the_correct_area() {
        let (c, r, k) = (32.0f32, 24.0f32, 0.552_284_8f32 * 24.0);
        let mut o = Outline::new();
        o.move_to(c + r, c);
        o.cubic_to(c + r, c + k, c + k, c + r, c, c + r);
        o.cubic_to(c - k, c + r, c - r, c + k, c - r, c);
        o.cubic_to(c - r, c - k, c - k, c - r, c, c - r);
        o.cubic_to(c + k, c - r, c + r, c - k, c + r, c);
        o.close();
        let m = o.fill(64, 64, FillRule::NonZero);
        let area: f64 = m.data.iter().map(|&v| v as f64 / 255.0).sum();
        let expected = std::f64::consts::PI * (r * r) as f64;
        assert!((area - expected).abs() / expected < 0.001, "area {area}, expected {expected}");
    }

    #[test]
    fn invalid_and_outside_geometry_gives_no_panic() {
        let mut o = Outline::new();
        o.line_to(5.0, 5.0);
        o.quad_to(f32::NAN, 0.0, 3.0, 3.0);
        o.cubic_to(1e30, -1e30, 1e30, 1e30, 2.0, 9.0);
        o.close();
        o.close();
        let _ = o.fill(8, 8, FillRule::NonZero);
        assert_eq!(rect(-50.0, -50.0, -10.0, -10.0).fill(4, 4, FillRule::NonZero).data, vec![0; 16]);
        assert_eq!(rect(-50.0, -50.0, 50.0, 50.0).fill(4, 4, FillRule::NonZero).data, vec![255; 16]);
        // `Mask8` has a minimum size of 1 x 1 pixel.
        assert_eq!(rect(0.0, 0.0, 1.0, 1.0).fill(0, 0, FillRule::NonZero).data, vec![0]);
    }
}
