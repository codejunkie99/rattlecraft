//! Shared vector outlines and one anti-aliased fill rasterizer.
//!
//! Type, shapes, vector masks and print marks use this code, so an outline has the same
//! edge pixels in each feature. The rasterizer computes the exact area that the polygons
//! cover in each pixel. It cuts a pixel row at each vertex and at each point where two edges
//! cross. Between two cuts the order of the edges does not change, so the covered area is a
//! list of trapezoids. Overlapping contours and shared edges give no seams.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

/// How one part of a compound outline changes the area of the parts before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartOp {
    #[default]
    Combine,
    Subtract,
    Intersect,
    Exclude,
}

impl PartOp {
    /// The result for one point: `area` is the result of the parts before, `part` tells if
    /// the point is inside this part.
    pub fn apply(self, area: bool, part: bool) -> bool {
        match self {
            PartOp::Combine => area || part,
            PartOp::Subtract => area && !part,
            PartOp::Intersect => area && part,
            PartOp::Exclude => area != part,
        }
    }
}

/// Closed polygons that belong together. The fill rule applies to all polygons of one part.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    pub polygons: Vec<Vec<(f64, f64)>>,
    pub op: PartOp,
}

/// A rectangle of pixels. Pixel (0, 0) of the result is the pixel (`x`, `y`) of the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outline {
    pub segs: Vec<Seg>,
}

/// Largest distance in pixels between a curve and its line segments.
const FLATNESS: f32 = 0.005;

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
                                cur.push((u * u * pen.0 + 2.0 * u * t * cx + t * t * x, u * u * pen.1 + 2.0 * u * t * cy + t * t * y));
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
                                cur.push((c0 * pen.0 + c1 * ax + c2 * bx + c3 * x, c0 * pen.1 + c1 * ay + c2 * by + c3 * y));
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

/// Fills closed polygons into a mask of `w` x `h` pixels. 255 is full coverage.
pub fn fill_polygons(polygons: &[Vec<(f32, f32)>], w: u32, h: u32, rule: FillRule) -> Mask8 {
    let polygons = polygons.iter().map(|p| p.iter().map(|&(x, y)| (x as f64, y as f64)).collect()).collect();
    let part = Part { polygons, op: PartOp::Combine };
    fill_parts(&[part], Window { x: 0, y: 0, w, h }, rule)
}

/// Fills a compound outline into a mask of the size of `window`.
pub fn fill_parts(parts: &[Part], window: Window, rule: FillRule) -> Mask8 {
    let mut mask = Mask8::new(window.w, window.h, 0);
    if window.w == 0 || window.h == 0 || mask.w != window.w || mask.h != window.h {
        return mask;
    }
    let width = window.w as usize;
    let table = EdgeTable::new(parts, window);
    mask.data.par_chunks_mut(width).enumerate().for_each_init(
        || (Scratch::new(width, parts.len()), vec![0.0f32; width]),
        |(scratch, row), (y, out)| {
            if table.row(y, parts, rule, scratch, row) {
                for (o, c) in out.iter_mut().zip(row.iter()) {
                    *o = (c * 255.0 + 0.5) as u8;
                }
            }
        },
    );
    mask
}

/// The part of each pixel that a compound outline covers, from 0 to 1, row by row. The
/// result is empty when the window is empty or larger than a pixel surface can be.
pub fn coverage(parts: &[Part], window: Window, rule: FillRule) -> Vec<f32> {
    let limit = crate::rt_core::geom::MAX_DIM;
    if window.w == 0 || window.h == 0 || window.w > limit || window.h > limit {
        return Vec::new();
    }
    let width = window.w as usize;
    let mut out = vec![0.0f32; width * window.h as usize];
    let table = EdgeTable::new(parts, window);
    out.par_chunks_mut(width).enumerate().for_each_init(
        || Scratch::new(width, parts.len()),
        |scratch, (y, row)| {
            table.row(y, parts, rule, scratch, row);
        },
    );
    out
}

/// One polygon edge in window coordinates. `y0` is above `y1`.
struct Edge {
    x0: f64,
    y0: f64,
    y1: f64,
    slope: f64,
    dir: i32,
    part: u32,
}

/// All edges, and the edges that cross each pixel row.
struct EdgeTable {
    edges: Vec<Edge>,
    /// `list[start[y]..start[y + 1]]` are the edges of row `y`.
    start: Vec<usize>,
    list: Vec<u32>,
}

/// An edge between two cuts of a pixel row: the x position at the top and at the bottom.
#[derive(Clone, Copy)]
struct Span {
    top: f64,
    bottom: f64,
    dir: i32,
    part: u32,
}

struct Scratch {
    cuts: Vec<f64>,
    starts: Vec<usize>,
    spans: Vec<Span>,
    piece: Vec<Span>,
    crossings: Vec<f64>,
    winding: Vec<i32>,
    /// Differences between neighbouring pixels. The running sum is the coverage.
    acc: Vec<f64>,
}

/// The exact method cuts a pixel row at each vertex and at each crossing. Its time grows with the third power of the number of
/// edges. The stroke of a text has thousands of small pieces, and one row needed minutes. So a row that needs more than
/// [`EXACT_WORK`] is cut into this number of strips with an equal height. The position of an edge in a strip is exact, and the
/// height of an end point has an error of at most half a strip. This is half a level of 8 bits.
const STRIPS: usize = 256;
/// The largest number of cuts multiplied by edges for the exact method.
const EXACT_WORK: usize = 60_000;
/// The largest number of edges and of crossings in one strip for the exact method.
const MAX_PAIRS: usize = 128;
const MAX_CROSSINGS: usize = 256;

impl Scratch {
    fn new(width: usize, parts: usize) -> Self {
        Self {
            cuts: Vec::new(),
            starts: Vec::new(),
            spans: Vec::new(),
            piece: Vec::new(),
            crossings: Vec::new(),
            winding: vec![0; parts],
            acc: vec![0.0; width + 1],
        }
    }
}

impl EdgeTable {
    fn new(parts: &[Part], window: Window) -> Self {
        let (ox, oy, h) = (window.x as f64, window.y as f64, window.h as f64);
        let mut edges: Vec<Edge> = Vec::new();
        for (index, part) in parts.iter().enumerate() {
            for poly in &part.polygons {
                for i in 0..poly.len() {
                    let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
                    if a.1 == b.1 || !(a.0.is_finite() && a.1.is_finite() && b.0.is_finite() && b.1.is_finite()) {
                        continue;
                    }
                    let (p, q, dir) = if a.1 < b.1 { (a, b, 1) } else { (b, a, -1) };
                    let (y0, y1) = (p.1 - oy, q.1 - oy);
                    if y1 <= 0.0 || y0 >= h {
                        continue;
                    }
                    edges.push(Edge { x0: p.0 - ox, y0, y1, slope: (q.0 - p.0) / (q.1 - p.1), dir, part: index as u32 });
                }
            }
        }
        let rows = window.h as usize;
        let range = |e: &Edge| ((e.y0.max(0.0) as usize).min(rows), (e.y1.min(h).ceil() as usize).min(rows));
        let mut start = vec![0usize; rows + 1];
        for e in &edges {
            let (first, last) = range(e);
            for count in &mut start[first..last] {
                *count += 1;
            }
        }
        let mut sum = 0;
        for s in &mut start {
            sum += std::mem::replace(s, sum);
        }
        let mut next = start.clone();
        let mut list = vec![0u32; sum];
        for (i, e) in edges.iter().enumerate() {
            let (first, last) = range(e);
            for n in &mut next[first..last] {
                list[*n] = i as u32;
                *n += 1;
            }
        }
        Self { edges, start, list }
    }

    /// Writes the coverage of row `y` to `out`. Returns false when no edge crosses the row.
    /// Then `out` does not change.
    fn row(&self, y: usize, parts: &[Part], rule: FillRule, s: &mut Scratch, out: &mut [f32]) -> bool {
        let list = &self.list[self.start[y]..self.start[y + 1]];
        if list.is_empty() {
            return false;
        }
        let (top, bottom) = (y as f64, y as f64 + 1.0);
        s.acc.fill(0.0);
        s.cuts.clear();
        s.cuts.push(top);
        s.cuts.push(bottom);
        for &i in list {
            let e = &self.edges[i as usize];
            for v in [e.y0, e.y1] {
                if v > top && v < bottom {
                    s.cuts.push(v);
                }
            }
        }
        if s.cuts.len() > 2 {
            s.cuts.sort_unstable_by(f64::total_cmp);
            s.cuts.dedup();
        }
        if s.cuts.len() > STRIPS && s.cuts.len() * list.len() > EXACT_WORK {
            self.strips(list, top, parts, rule, s);
            s.cuts.clear();
            s.cuts.push(top);
        }
        for c in 0..s.cuts.len() - 1 {
            let (ya, yb) = (s.cuts[c], s.cuts[c + 1]);
            s.spans.clear();
            for &i in list {
                let e = &self.edges[i as usize];
                if e.y0 <= ya && e.y1 >= yb {
                    let x = |y: f64| e.x0 + (y - e.y0) * e.slope;
                    s.spans.push(Span { top: x(ya), bottom: x(yb), dir: e.dir, part: e.part });
                }
            }
            s.spans.sort_unstable_by(|a, b| a.top.total_cmp(&b.top).then(a.bottom.total_cmp(&b.bottom)));
            if s.spans.windows(2).all(|w| w[0].bottom <= w[1].bottom) {
                emit(&s.spans, yb - ya, parts, rule, &mut s.winding, &mut s.acc);
                continue;
            }
            // Two edges changed their order, so they cross. Cut the strip at each crossing.
            s.crossings.clear();
            s.crossings.extend([0.0, 1.0]);
            let mut exact = s.spans.len() <= MAX_PAIRS;
            'pairs: for i in 0..if exact { s.spans.len() } else { 0 } {
                for j in i + 1..s.spans.len() {
                    let (d0, d1) = (s.spans[j].top - s.spans[i].top, s.spans[i].bottom - s.spans[j].bottom);
                    if d1 > 0.0 && d0 > 0.0 {
                        s.crossings.push(d0 / (d0 + d1));
                        if s.crossings.len() > MAX_CROSSINGS {
                            exact = false;
                            break 'pairs;
                        }
                    }
                }
            }
            if exact {
                s.crossings.sort_unstable_by(f64::total_cmp);
                s.crossings.dedup();
            } else {
                // Many crossings: low strips with the order that the edges have in the middle of each strip.
                let n = ((yb - ya) * STRIPS as f64).ceil().max(1.0) as usize;
                s.crossings.clear();
                s.crossings.extend((0..=n).map(|i| i as f64 / n as f64));
            }
            for k in 0..s.crossings.len() - 1 {
                let (t0, t1) = (s.crossings[k], s.crossings[k + 1]);
                s.piece.clear();
                s.piece.extend(s.spans.iter().map(|p| {
                    let d = p.bottom - p.top;
                    Span { top: p.top + d * t0, bottom: p.top + d * t1, ..*p }
                }));
                s.piece.sort_unstable_by(|a, b| (a.top + a.bottom).total_cmp(&(b.top + b.bottom)));
                emit(&s.piece, (yb - ya) * (t1 - t0), parts, rule, &mut s.winding, &mut s.acc);
            }
        }
        let mut run = 0.0f64;
        for (o, d) in out.iter_mut().zip(&s.acc) {
            run += d;
            *o = run.clamp(0.0, 1.0) as f32;
        }
        true
    }

    /// The area of a row with very many edges: [`STRIPS`] strips, each with the edges that cross its middle.
    fn strips(&self, list: &[u32], top: f64, parts: &[Part], rule: FillRule, s: &mut Scratch) {
        let n = STRIPS as f64;
        // The first strip with a middle at or below the height `y`.
        let strip = |y: f64| ((y - top) * n - 0.5).ceil().clamp(0.0, n) as usize;
        s.starts.clear();
        s.starts.resize(STRIPS + 1, 0);
        for &i in list {
            let e = &self.edges[i as usize];
            for count in &mut s.starts[strip(e.y0)..strip(e.y1)] {
                *count += 1;
            }
        }
        let mut sum = 0;
        for v in &mut s.starts {
            sum += std::mem::replace(v, sum);
        }
        s.spans.clear();
        s.spans.resize(sum, Span { top: 0.0, bottom: 0.0, dir: 0, part: 0 });
        for &i in list {
            let e = &self.edges[i as usize];
            let x = |y: f64| e.x0 + (y.clamp(e.y0, e.y1) - e.y0) * e.slope;
            for k in strip(e.y0)..strip(e.y1) {
                let ya = top + k as f64 / n;
                s.spans[s.starts[k]] = Span { top: x(ya), bottom: x(ya + 1.0 / n), dir: e.dir, part: e.part };
                s.starts[k] += 1;
            }
        }
        // `starts[k]` is now the end of strip `k`.
        let mut from = 0;
        for k in 0..STRIPS {
            let spans = &mut s.spans[from..s.starts[k]];
            from = s.starts[k];
            spans.sort_unstable_by(|a, b| (a.top + a.bottom).total_cmp(&(b.top + b.bottom)));
            emit(spans, 1.0 / n, parts, rule, &mut s.winding, &mut s.acc);
        }
    }
}

/// Adds the covered area between edges that do not cross. `spans` is in order from left to right.
fn emit(spans: &[Span], height: f64, parts: &[Part], rule: FillRule, winding: &mut [i32], acc: &mut [f64]) {
    winding.fill(0);
    let in_part = |w: i32| match rule {
        FillRule::NonZero => w != 0,
        FillRule::EvenOdd => w & 1 != 0,
    };
    let mut inside = false;
    for s in spans {
        winding[s.part as usize] += s.dir;
        let now = if parts.len() == 1 {
            // The first part has nothing to change, so only `Combine` and `Exclude` give an area.
            parts[0].op.apply(false, in_part(winding[0]))
        } else {
            parts.iter().zip(winding.iter()).fold(false, |area, (p, &w)| p.op.apply(area, in_part(w)))
        };
        if now != inside {
            add_area(acc, s.top, s.bottom, if now { height } else { -height });
            inside = now;
        }
    }
}

/// Adds the area to the right of a line that goes from `x0` to `x1` over a part of the pixel
/// row with the given height. A negative height removes the area.
fn add_area(acc: &mut [f64], x0: f64, x1: f64, height: f64) {
    let width = (acc.len() - 1) as f64;
    let (mut a, mut b) = if x0 < x1 { (x0, x1) } else { (x1, x0) };
    if b <= 0.0 {
        acc[0] += height;
        return;
    }
    if a >= width {
        return;
    }
    let mut h = height;
    if a < 0.0 || b > width {
        let per_x = height / (b - a);
        if a < 0.0 {
            acc[0] += -a * per_x;
            a = 0.0;
        }
        b = b.min(width);
        h = (b - a) * per_x;
    }
    let first = a as usize;
    let last = (b as usize).min(acc.len() - 2);
    if first >= last {
        let first = first.min(acc.len() - 2);
        let mid = (a + b) * 0.5 - first as f64;
        acc[first] += h * (1.0 - mid);
        acc[first + 1] += h * mid;
        return;
    }
    let per_x = h / (b - a);
    for x in first..=last {
        let (l, r) = (a.max(x as f64), b.min(x as f64 + 1.0));
        let part = (r - l) * per_x;
        let mid = (l + r) * 0.5 - x as f64;
        acc[x] += part * (1.0 - mid);
        acc[x + 1] += part * mid;
    }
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

    /// A small generator with a fixed seed, so that each run tests the same shapes.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    fn winding(poly: &[(f64, f64)], x: f64, y: f64) -> i32 {
        let mut w = 0;
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            if (a.1 <= y) != (b.1 <= y) && a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0) > x {
                w += if a.1 <= y { 1 } else { -1 };
            }
        }
        w
    }

    #[test]
    fn a_slanted_edge_has_exact_coverage() {
        // The edge goes from (0, 0) to (4, 1), so the area below it in pixel x is (2x + 1) / 8.
        let mut o = Outline::new();
        o.move_to(0.0, 0.0);
        o.line_to(4.0, 1.0);
        o.line_to(0.0, 1.0);
        o.close();
        let m = o.fill(4, 1, FillRule::NonZero);
        assert_eq!(m.data, vec![223, 159, 96, 32]);
        // A horizontal edge has the exact position too, not a multiple of a sample distance.
        assert_eq!(rect(0.0, 0.3, 1.0, 1.0).fill(1, 1, FillRule::NonZero).get(0, 0), 179);
    }

    #[test]
    fn coverage_is_equal_to_many_samples_for_random_polygons_and_operations() {
        const N: usize = 24;
        const S: usize = 40;
        let mut r = Rng(0x9E37_79B9_7F4A_7C15);
        let ops = [PartOp::Combine, PartOp::Subtract, PartOp::Intersect, PartOp::Exclude];
        for round in 0..24 {
            let rule = if round % 2 == 0 { FillRule::NonZero } else { FillRule::EvenOdd };
            let parts: Vec<Part> = (0..1 + round % 4)
                .map(|k| Part {
                    polygons: (0..1 + round % 2)
                        .map(|_| (0..3 + round % 5).map(|_| (r.next() * 30.0 - 3.0, r.next() * 30.0 - 3.0)).collect())
                        .collect(),
                    op: if k == 0 { PartOp::Combine } else { ops[(round + k) % 4] },
                })
                .collect();
            let window = Window { x: -2, y: 1, w: N as u32, h: N as u32 };
            let got = coverage(&parts, window, rule);
            for y in 0..N {
                for x in 0..N {
                    let mut hits = 0;
                    for s in 0..S * S {
                        let px = window.x as f64 + x as f64 + ((s % S) as f64 + 0.5) / S as f64;
                        let py = window.y as f64 + y as f64 + ((s / S) as f64 + 0.5) / S as f64;
                        let area = parts.iter().fold(false, |area, p| {
                            let w: i32 = p.polygons.iter().map(|q| winding(q, px, py)).sum();
                            p.op.apply(area, if rule == FillRule::NonZero { w != 0 } else { w & 1 != 0 })
                        });
                        hits += area as usize;
                    }
                    let expected = hits as f64 / (S * S) as f64;
                    let g = got[y * N + x] as f64;
                    assert!((g - expected).abs() < 0.05, "round {round}, pixel {x},{y}: {g} instead of {expected}");
                }
            }
        }
    }

    #[test]
    fn thousands_of_overlapping_pieces_have_the_coverage_of_the_complete_shape() {
        // A ring as one shape, and the same ring from 6000 pieces that overlap. With the exact method for all pairs, this test
        // would run for hours.
        let (c, r0, r1) = (20.0, 12.3, 17.9);
        let at = |r: f64, i: f64, n: f64| {
            let (sin, cos) = (i / n * std::f64::consts::TAU).sin_cos();
            (c + r * cos, c + r * sin)
        };
        let circle = |r: f64, turn: f64| -> Vec<(f64, f64)> { (0..6000).map(|i| at(r, i as f64 * turn, 6000.0)).collect() };
        let ring = [Part { polygons: vec![circle(r1, 1.0), circle(r0, -1.0)], op: PartOp::Combine }];
        let piece = |i: usize| {
            let (a, b) = (i as f64 - 1.0, i as f64 + 2.0);
            vec![at(r1, a, 6000.0), at(r1, b, 6000.0), at(r0, b, 6000.0), at(r0, a, 6000.0)]
        };
        let pieces = [Part { polygons: (0..6000).map(piece).collect(), op: PartOp::Combine }];
        let window = Window { x: 0, y: 0, w: 40, h: 40 };
        let (a, b) = (coverage(&ring, window, FillRule::NonZero), coverage(&pieces, window, FillRule::NonZero));
        let area = |v: &[f32]| v.iter().map(|v| *v as f64).sum::<f64>();
        let exact = std::f64::consts::PI * (r1 * r1 - r0 * r0);
        assert!((area(&a) - exact).abs() < 0.05 && (area(&b) - exact).abs() < 0.05, "{} {} {exact}", area(&a), area(&b));
        let largest = a.iter().zip(&b).map(|(p, q)| (p - q).abs()).fold(0.0, f32::max);
        assert!(largest < 0.006, "{largest}");
    }

    #[test]
    fn shapes_that_share_an_edge_have_no_seam() {
        let slanted = |x0: f64, x1: f64| vec![(x0, 0.0), (x1, 0.0), (x1 + 3.3, 9.0), (x0 + 3.3, 9.0)];
        let parts: Vec<Part> = [(1.2, 4.7), (4.7, 9.1)].iter().map(|&(a, b)| Part { polygons: vec![slanted(a, b)], op: PartOp::Combine }).collect();
        let whole = Part { polygons: vec![slanted(1.2, 9.1)], op: PartOp::Combine };
        let window = Window { x: 0, y: 0, w: 14, h: 9 };
        let (a, b) = (coverage(&parts, window, FillRule::NonZero), coverage(&[whole], window, FillRule::NonZero));
        assert!(a.iter().zip(&b).all(|(p, q)| (p - q).abs() < 1e-6));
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
