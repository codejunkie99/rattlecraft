//! The editable path: subpaths of cubic curves between anchor points.
//!
//! Handles are absolute positions. A handle on its anchor means that there is no handle. Two
//! anchors without handles between them give a straight line.
//!
//! A subpath with an operation starts a new component. A subpath without an operation belongs
//! to the component of the subpath before it, for example the hole of a letter. The fill rule
//! applies in each component. The operations combine the components from first to last.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::fit;
use super::geom::{Bounds, Cubic, Matrix, Pt, arc_cubics, pt};
pub use crate::studio5::outline::{FillRule, PartOp as PathOp};
use crate::studio5::outline::{Outline, Part, Seg, Window};

/// Largest distance in pixels between a curve and the lines that fill it.
pub const FLATNESS: f64 = 0.004;

/// Limit for the anchors of one path. Larger input gives an error, not a long wait.
pub const MAX_ANCHORS: usize = 2_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AnchorKind {
    /// The handles move separately.
    #[default]
    Corner,
    /// Both handles stay on one line through the anchor.
    Smooth,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Anchor {
    pub p: Pt,
    pub h_in: Pt,
    pub h_out: Pt,
    #[serde(default)]
    pub kind: AnchorKind,
}

impl Anchor {
    pub fn corner(p: Pt) -> Self {
        Self { p, h_in: p, h_out: p, kind: AnchorKind::Corner }
    }

    /// A smooth anchor. The incoming handle is the reflection of the outgoing handle.
    pub fn smooth(p: Pt, h_out: Pt) -> Self {
        Self { p, h_in: p * 2.0 - h_out, h_out, kind: AnchorKind::Smooth }
    }

    pub fn with_handles(p: Pt, h_in: Pt, h_out: Pt) -> Self {
        let mut a = Self { p, h_in, h_out, kind: AnchorKind::Corner };
        a.kind = a.natural_kind();
        a
    }

    /// `Smooth` when both handles exist and are on one line through the anchor.
    pub fn natural_kind(&self) -> AnchorKind {
        let (a, b) = (self.p - self.h_in, self.h_out - self.p);
        match (a.unit(), b.unit()) {
            (Some(a), Some(b)) if a.dot(b) > 0.0 && a.cross(b).abs() < 2e-3 => AnchorKind::Smooth,
            _ => AnchorKind::Corner,
        }
    }

    pub fn has_in(&self) -> bool {
        self.h_in != self.p
    }

    pub fn has_out(&self) -> bool {
        self.h_out != self.p
    }

    pub fn map(&self, f: impl Fn(Pt) -> Pt) -> Self {
        Self { p: f(self.p), h_in: f(self.h_in), h_out: f(self.h_out), kind: self.kind }
    }

    fn reversed(&self) -> Self {
        Self { h_in: self.h_out, h_out: self.h_in, ..*self }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Subpath {
    pub anchors: Vec<Anchor>,
    pub closed: bool,
    /// `None`: this subpath belongs to the component of the previous subpath.
    #[serde(default)]
    pub op: Option<PathOp>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Path {
    pub subpaths: Vec<Subpath>,
    #[serde(default)]
    pub rule: FillRule,
}

/// A position on a path.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct PathPoint {
    pub subpath: usize,
    pub segment: usize,
    pub t: f64,
    pub point: Pt,
    /// Unit direction of the path.
    pub direction: Pt,
    /// Distance from the start of the path for [`Path::point_at`], or from the given point for
    /// [`Path::nearest`].
    pub distance: f64,
}

/// One end of an open subpath.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Start,
    Finish,
}

impl Subpath {
    pub fn new(anchors: Vec<Anchor>, closed: bool) -> Self {
        Self { anchors, closed, op: None }
    }

    /// Straight lines between points.
    pub fn polygon(points: impl IntoIterator<Item = Pt>, closed: bool) -> Self {
        Self::new(points.into_iter().map(Anchor::corner).collect(), closed)
    }

    /// Builds a subpath from curves that follow each other. A closed subpath ends at its start.
    pub fn from_curves(curves: &[Cubic], closed: bool) -> Self {
        let Some(first) = curves.first() else { return Self::default() };
        let mut anchors: Vec<Anchor> = Vec::with_capacity(curves.len() + 1);
        anchors.push(Anchor::corner(first.p0));
        for c in curves {
            let line = c.is_line();
            if let Some(a) = anchors.last_mut() {
                a.h_out = if line { a.p } else { c.p1 };
            }
            let h_in = if line { c.p3 } else { c.p2 };
            anchors.push(Anchor { p: c.p3, h_in, h_out: c.p3, kind: AnchorKind::Corner });
        }
        if closed && anchors.len() > 1 {
            let last = anchors.pop().unwrap_or_default();
            // The handle moves with its anchor when rounding made a small gap.
            anchors[0].h_in = last.h_in + (anchors[0].p - last.p);
        }
        for a in &mut anchors {
            a.kind = a.natural_kind();
        }
        Self::new(anchors, closed)
    }

    pub fn segment_count(&self) -> usize {
        match self.anchors.len() {
            0 => 0,
            1 => usize::from(self.closed && (self.anchors[0].has_in() || self.anchors[0].has_out())),
            n if self.closed => n,
            n => n - 1,
        }
    }

    /// The curve after anchor `i`.
    pub fn segment(&self, i: usize) -> Cubic {
        let n = self.anchors.len();
        let (a, b) = (&self.anchors[i % n], &self.anchors[(i + 1) % n]);
        if !a.has_out() && !b.has_in() {
            Cubic::line(a.p, b.p)
        } else {
            Cubic::new(a.p, a.h_out, b.h_in, b.p)
        }
    }

    pub fn curves(&self) -> Vec<Cubic> {
        (0..self.segment_count()).map(|i| self.segment(i)).collect()
    }

    /// The curves of the filled area. An open subpath gets a straight line to its start.
    pub fn closed_curves(&self) -> Vec<Cubic> {
        let mut c = self.curves();
        if let (false, Some(a), Some(b)) = (self.closed, self.anchors.first(), self.anchors.last()) {
            if a.p != b.p {
                c.push(Cubic::line(b.p, a.p));
            }
        }
        c
    }

    pub fn map(&self, f: impl Fn(Pt) -> Pt) -> Self {
        Self { anchors: self.anchors.iter().map(|a| a.map(&f)).collect(), closed: self.closed, op: self.op }
    }

    pub fn transform(&self, m: Matrix) -> Self {
        self.map(|p| m.apply(p))
    }

    pub fn bounds(&self) -> Bounds {
        let points = Bounds::of(self.anchors.iter().map(|a| a.p));
        (0..self.segment_count()).fold(points, |b, i| b.union(self.segment(i).bounds()))
    }

    pub fn len(&self) -> f64 {
        (0..self.segment_count()).map(|i| self.segment(i).len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.anchors.is_empty()
    }

    /// The signed area. It is positive when the path turns from the x axis to the y axis,
    /// which is clockwise on the screen.
    pub fn area(&self) -> f64 {
        self.closed_curves().iter().map(Cubic::area).sum()
    }

    pub fn reverse(&mut self) {
        self.anchors.reverse();
        for a in &mut self.anchors {
            *a = a.reversed();
        }
        if self.closed && !self.anchors.is_empty() {
            // The start point stays the same.
            self.anchors.rotate_right(1);
        }
    }

    /// Adds an anchor on segment `segment` at parameter `t`. The shape does not change.
    /// Returns the index of the new anchor.
    pub fn insert(&mut self, segment: usize, t: f64) -> Option<usize> {
        if segment >= self.segment_count() || !(0.0..=1.0).contains(&t) {
            return None;
        }
        let n = self.anchors.len();
        let c = self.segment(segment);
        let at = segment + 1;
        if c.is_line() && !self.anchors[segment].has_out() && !self.anchors[(segment + 1) % n].has_in() {
            // A line between anchors without handles stays a line without handles.
            self.anchors.insert(at, Anchor::corner(c.p0.lerp(c.p3, t)));
            return Some(at);
        }
        let (l, r) = c.split(t);
        self.anchors[segment].h_out = l.p1;
        self.anchors[(segment + 1) % n].h_in = r.p2;
        self.anchors.insert(at, Anchor::with_handles(l.p3, l.p2, r.p1));
        Some(at)
    }

    /// Lines that are within `tolerance` of the curves, without a repeated end point.
    pub fn flatten(&self, tolerance: f64) -> Vec<Pt> {
        let mut out = Vec::new();
        let Some(first) = self.anchors.first() else { return out };
        out.push(first.p);
        for i in 0..self.segment_count() {
            self.segment(i).flatten(tolerance, &mut out);
        }
        if self.closed && out.len() > 1 && out.first() == out.last() {
            out.pop();
        }
        out
    }

    /// Removes anchors. The result is within `tolerance` of the original. Anchors where the
    /// direction changes by more than `corner_deg` degrees stay corners.
    pub fn simplify(&self, tolerance: f64, corner_deg: f64) -> Subpath {
        let n = self.anchors.len();
        let count = self.segment_count();
        if n < 3 || count < 2 {
            return self.clone();
        }
        let curves = self.curves();
        let is_corner = |i: usize| {
            if !self.closed && (i == 0 || i == n - 1) {
                return true;
            }
            let (a, b) = (curves[(i + count - 1) % count].end_dir(), curves[i % count].start_dir());
            match (a, b) {
                (Some(a), Some(b)) => a.cross(b).atan2(a.dot(b)).abs().to_degrees() > corner_deg,
                _ => false,
            }
        };
        let corners: Vec<usize> = (0..n).filter(|&i| is_corner(i)).collect();
        let sample = |from: usize, segments: usize| {
            let mut points = vec![curves[from % count].p0];
            for k in 0..segments {
                let c = &curves[(from + k) % count];
                // Sample lines too, because the fit measures the distance at the samples.
                let steps = c.flat_steps(tolerance * 0.1).max((c.len() / tolerance.max(1e-9)).sqrt().ceil() as usize).clamp(4, 128);
                points.extend((1..=steps).map(|s| c.eval(s as f64 / steps as f64)));
            }
            points
        };
        let mut out: Vec<Cubic> = Vec::new();
        let mut run = |from: usize, segments: usize, smooth_loop: bool| {
            let points = sample(from, segments);
            let (a, b) = (points[0], points[points.len() - 1]);
            let straight = (b - a).unit().is_some_and(|u| {
                points.iter().all(|&p| {
                    let s = (p - a).dot(u);
                    (p - a).cross(u).abs() <= tolerance && s >= -tolerance && s <= a.dist(b) + tolerance
                })
            });
            if straight && !smooth_loop {
                out.push(Cubic::line(a, b));
                return;
            }
            let fitted = if smooth_loop {
                fit::fit_closed(&points[..points.len() - 1], tolerance)
            } else {
                let (first, last) = (&curves[from % count], &curves[(from + segments - 1) % count]);
                fit::fit_open(&points, tolerance, first.start_dir(), last.end_dir().map(|d| -d))
            };
            if !fitted.is_empty() && fitted.len() < segments {
                out.extend(fitted);
            } else {
                out.extend((0..segments).map(|k| curves[(from + k) % count]));
            }
        };
        if corners.is_empty() {
            run(0, count, true);
        } else if self.closed {
            for (i, &a) in corners.iter().enumerate() {
                let b = corners[(i + 1) % corners.len()];
                run(a, if b > a { b - a } else { b + n - a }, false);
            }
        } else {
            for w in corners.windows(2) {
                run(w[0], w[1] - w[0], false);
            }
        }
        let mut result = Subpath::from_curves(&out, self.closed);
        result.op = self.op;
        result
    }
}

impl From<Subpath> for Path {
    fn from(s: Subpath) -> Self {
        Self { subpaths: vec![s], rule: FillRule::NonZero }
    }
}

impl Path {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn rect(x: f64, y: f64, w: f64, h: f64) -> Self {
        Subpath::polygon([pt(x, y), pt(x + w, y), pt(x + w, y + h), pt(x, y + h)], true).into()
    }

    pub fn ellipse(center: Pt, rx: f64, ry: f64) -> Self {
        // The first anchor is at the top, as in the shape tools.
        let top = -std::f64::consts::FRAC_PI_2;
        Subpath::from_curves(&arc_cubics(center, rx, ry, 0.0, top, std::f64::consts::TAU), true).into()
    }

    pub fn is_empty(&self) -> bool {
        self.subpaths.iter().all(|s| s.anchors.is_empty())
    }

    pub fn anchor_count(&self) -> usize {
        self.subpaths.iter().map(|s| s.anchors.len()).sum()
    }

    pub fn is_finite(&self) -> bool {
        self.subpaths.iter().flat_map(|s| &s.anchors).all(|a| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite())
    }

    /// Checks a path from a file or a command.
    pub fn check(&self) -> Result<(), String> {
        if !self.is_finite() {
            return Err("The path has a coordinate that is not a number".into());
        }
        if self.anchor_count() > MAX_ANCHORS {
            return Err(format!("The path has more than {MAX_ANCHORS} anchor points"));
        }
        let largest = self
            .subpaths
            .iter()
            .flat_map(|s| &s.anchors)
            .flat_map(|a| [a.p, a.h_in, a.h_out])
            .fold(0.0f64, |m, p| m.max(p.x.abs()).max(p.y.abs()));
        if largest > 1e9 { Err("The path has a coordinate that is too large".into()) } else { Ok(()) }
    }

    pub fn map(&self, f: impl Fn(Pt) -> Pt) -> Path {
        Path { subpaths: self.subpaths.iter().map(|s| s.map(&f)).collect(), rule: self.rule }
    }

    pub fn transform(&self, m: Matrix) -> Path {
        self.map(|p| m.apply(p))
    }

    /// The exact box around all curves. `None` for an empty path.
    pub fn bounds(&self) -> Option<Bounds> {
        let b = self.subpaths.iter().fold(Bounds::EMPTY, |b, s| b.union(s.bounds()));
        (!b.is_empty()).then_some(b)
    }

    pub fn len(&self) -> f64 {
        self.subpaths.iter().map(Subpath::len).sum()
    }

    /// Adds the subpaths of `other` as new components with the operation `op`.
    pub fn append(&mut self, other: &Path, op: PathOp) {
        for (i, s) in other.subpaths.iter().enumerate() {
            let mut s = s.clone();
            if i == 0 || s.op.is_some() {
                s.op = Some(match s.op {
                    Some(own) if i > 0 => own,
                    _ => op,
                });
            }
            self.subpaths.push(s);
        }
    }

    /// The components as index ranges, each with its operation. The first component combines
    /// with nothing, unless it subtracts or intersects: then the result is empty.
    pub fn components(&self) -> Vec<(PathOp, Range<usize>)> {
        let mut out: Vec<(PathOp, Range<usize>)> = Vec::new();
        for (i, s) in self.subpaths.iter().enumerate() {
            match (s.op, out.last_mut()) {
                (None, Some(last)) => last.1.end = i + 1,
                (op, _) => out.push((op.unwrap_or_default(), i..i + 1)),
            }
        }
        out
    }

    /// The filled area as polygons for the rasterizer.
    pub fn parts(&self, m: Matrix, tolerance: f64) -> Vec<Part> {
        self.components()
            .into_iter()
            .map(|(op, range)| Part {
                polygons: self.subpaths[range]
                    .iter()
                    .map(|s| s.transform(m).flatten(tolerance).into_iter().map(|p| (p.x, p.y)).collect())
                    .collect(),
                op,
            })
            .collect()
    }

    /// The part of each pixel that the filled path covers.
    pub fn coverage(&self, m: Matrix, window: Window) -> Vec<f32> {
        crate::studio5::outline::coverage(&self.parts(m, FLATNESS), window, self.rule)
    }

    /// The filled path as a mask of `w` x `h` pixels.
    pub fn mask(&self, w: u32, h: u32) -> crate::rt_core::raster::Mask8 {
        crate::studio5::outline::fill_parts(&self.parts(Matrix::IDENTITY, FLATNESS), Window { x: 0, y: 0, w, h }, self.rule)
    }

    /// True when the filled area contains the point.
    pub fn contains(&self, p: Pt) -> bool {
        self.components().into_iter().fold(false, |area, (op, range)| {
            let winding: i32 = self.subpaths[range].iter().map(|s| winding(&s.flatten(0.01), p)).sum();
            op.apply(area, if self.rule == FillRule::NonZero { winding != 0 } else { winding & 1 != 0 })
        })
    }

    /// The point at a distance from the start. The distance runs through all subpaths. Values
    /// outside the length give the start or the end.
    pub fn point_at(&self, distance: f64) -> Option<PathPoint> {
        let mut rest = distance.max(0.0);
        let mut last = None;
        for (si, s) in self.subpaths.iter().enumerate() {
            for i in 0..s.segment_count() {
                let c = s.segment(i);
                let l = c.len();
                if l <= 0.0 {
                    continue;
                }
                let done = rest <= l;
                let t = if done { c.t_at_len(rest) } else { 1.0 };
                last = Some(PathPoint {
                    subpath: si,
                    segment: i,
                    t,
                    point: c.eval(t),
                    direction: c.dir(t).unwrap_or_default(),
                    distance,
                });
                if done {
                    return last;
                }
                rest -= l;
            }
        }
        last
    }

    /// The nearest point on the path.
    pub fn nearest(&self, p: Pt) -> Option<PathPoint> {
        let mut best: Option<PathPoint> = None;
        for (si, s) in self.subpaths.iter().enumerate() {
            for i in 0..s.segment_count() {
                let c = s.segment(i);
                let limit = best.map_or(f64::INFINITY, |b| b.distance);
                let h = c.hull();
                let gap = pt((h.x0 - p.x).max(p.x - h.x1).max(0.0), (h.y0 - p.y).max(p.y - h.y1).max(0.0));
                if gap.len() > limit {
                    continue;
                }
                let (t, d) = c.nearest(p);
                if d < limit {
                    best = Some(PathPoint {
                        subpath: si,
                        segment: i,
                        t,
                        point: c.eval(t),
                        direction: c.dir(t).unwrap_or_default(),
                        distance: d,
                    });
                }
            }
        }
        best
    }

    pub fn reverse(&mut self) {
        for s in &mut self.subpaths {
            s.reverse();
        }
    }

    /// Cuts a subpath at a position. A closed subpath opens there. An open subpath becomes two.
    pub fn cut(&mut self, subpath: usize, segment: usize, t: f64) -> Result<(), String> {
        let s = self.subpaths.get_mut(subpath).ok_or("The path has no such subpath")?;
        let n = s.anchors.len();
        let index = if t <= 0.0 && segment < n {
            segment
        } else if t >= 1.0 && segment < s.segment_count() {
            (segment + 1) % n
        } else {
            s.insert(segment, t).ok_or("The subpath has no such segment")?
        };
        let at = s.anchors[index];
        let end = Anchor { h_out: at.p, kind: AnchorKind::Corner, ..at };
        let start = Anchor { h_in: at.p, kind: AnchorKind::Corner, ..at };
        if s.closed {
            s.anchors.rotate_left(index);
            s.anchors[0] = start;
            s.anchors.push(end);
            s.closed = false;
            return Ok(());
        }
        if index == 0 || index + 1 == s.anchors.len() {
            return Err("The position is the end of an open subpath".into());
        }
        let mut tail = s.anchors.split_off(index);
        tail[0] = start;
        s.anchors.push(end);
        self.subpaths.insert(subpath + 1, Subpath::new(tail, false));
        Ok(())
    }

    /// Joins two ends with a straight line, or in one anchor when they have the same position.
    /// Both ends can belong to one subpath: then the subpath closes.
    pub fn join(&mut self, a: (usize, End), b: (usize, End)) -> Result<(), String> {
        let valid = |i: usize| self.subpaths.get(i).is_some_and(|s| !s.closed && !s.anchors.is_empty());
        if !valid(a.0) || !valid(b.0) {
            return Err("Only the ends of open subpaths can be joined".into());
        }
        const SAME: f64 = 1e-6;
        if a.0 == b.0 {
            if a.1 == b.1 {
                return Err("Two different ends are necessary".into());
            }
            self.subpaths[a.0].close(SAME);
            return Ok(());
        }
        let mut second = self.subpaths[b.0].clone();
        let first = &mut self.subpaths[a.0];
        if a.1 == End::Start {
            first.reverse();
        }
        if b.1 == End::Finish {
            second.reverse();
        }
        let mut anchors = second.anchors.into_iter();
        if let (Some(end), Some(start)) = (first.anchors.last_mut(), anchors.as_slice().first().copied()) {
            if end.p.dist(start.p) <= SAME {
                end.h_out = start.h_out + (end.p - start.p);
                end.kind = end.natural_kind();
                anchors.next();
            }
        }
        first.anchors.extend(anchors);
        let op = self.subpaths[b.0].op;
        self.subpaths.remove(b.0);
        if let (Some(op), Some(next)) = (op, self.subpaths.get_mut(b.0)) {
            // The rest of a compound component keeps its operation.
            next.op.get_or_insert(op);
        }
        if let Some(s) = self.subpaths.first_mut() {
            s.op.get_or_insert_default();
        }
        Ok(())
    }

    pub fn simplify(&self, tolerance: f64, corner_deg: f64) -> Path {
        Path { subpaths: self.subpaths.iter().map(|s| s.simplify(tolerance, corner_deg)).collect(), rule: self.rule }
    }

    /// The path in single precision for other modules.
    pub fn to_outline(&self) -> Outline {
        let mut o = Outline::new();
        for s in &self.subpaths {
            let Some(first) = s.anchors.first() else { continue };
            o.move_to(first.p.x as f32, first.p.y as f32);
            for c in s.curves() {
                if c.is_line() {
                    o.line_to(c.p3.x as f32, c.p3.y as f32);
                } else {
                    let v = |p: Pt| (p.x as f32, p.y as f32);
                    let (a, b, e) = (v(c.p1), v(c.p2), v(c.p3));
                    o.cubic_to(a.0, a.1, b.0, b.1, e.0, e.1);
                }
            }
            if s.closed {
                o.close();
            }
        }
        o
    }

    pub fn from_outline(o: &Outline, rule: FillRule) -> Path {
        let mut b = Builder::new();
        let p = |x: f32, y: f32| pt(x as f64, y as f64);
        for s in &o.segs {
            match *s {
                Seg::Move(x, y) => b.move_to(p(x, y)),
                Seg::Line(x, y) => b.line_to(p(x, y)),
                Seg::Quad(cx, cy, x, y) => b.quad_to(p(cx, cy), p(x, y)),
                Seg::Cubic(ax, ay, bx, by, x, y) => b.cubic_to(p(ax, ay), p(bx, by), p(x, y)),
                Seg::Close => b.close(),
            }
        }
        b.finish(rule)
    }
}

impl Subpath {
    /// Closes the subpath. Ends with the same position become one anchor.
    pub fn close(&mut self, same: f64) {
        let n = self.anchors.len();
        if self.closed || n == 0 {
            return;
        }
        if n > 1 && self.anchors[0].p.dist(self.anchors[n - 1].p) <= same {
            let last = self.anchors.pop().unwrap_or_default();
            let first = &mut self.anchors[0];
            first.h_in = last.h_in + (first.p - last.p);
            first.kind = first.natural_kind();
        }
        self.closed = true;
    }
}

/// The winding number of a closed polygon around a point.
pub fn winding(polygon: &[Pt], p: Pt) -> i32 {
    let mut w = 0;
    for i in 0..polygon.len() {
        let (a, b) = (polygon[i], polygon[(i + 1) % polygon.len()]);
        if (a.y <= p.y) != (b.y <= p.y) && a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) > p.x {
            w += if a.y <= p.y { 1 } else { -1 };
        }
    }
    w
}

/// Builds a path from drawing commands.
#[derive(Default)]
pub struct Builder {
    subpaths: Vec<Subpath>,
    anchors: Vec<Anchor>,
    start: Pt,
    /// True after `move_to`: the point becomes a subpath only when something follows.
    pending: bool,
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn move_to(&mut self, p: Pt) {
        self.flush(false);
        self.start = p;
        self.pending = true;
        self.anchors.push(Anchor::corner(p));
    }

    fn begin(&mut self) {
        if self.anchors.is_empty() {
            self.anchors.push(Anchor::corner(self.start));
        }
        self.pending = false;
    }

    pub fn line_to(&mut self, p: Pt) {
        self.begin();
        self.anchors.push(Anchor::corner(p));
    }

    pub fn cubic_to(&mut self, a: Pt, b: Pt, p: Pt) {
        self.begin();
        if let Some(last) = self.anchors.last_mut() {
            last.h_out = a;
        }
        self.anchors.push(Anchor { p, h_in: b, h_out: p, kind: AnchorKind::Corner });
    }

    pub fn quad_to(&mut self, c: Pt, p: Pt) {
        let from = self.current();
        self.cubic_to(from.lerp(c, 2.0 / 3.0), p.lerp(c, 2.0 / 3.0), p);
    }

    pub fn current(&self) -> Pt {
        self.anchors.last().map_or(self.start, |a| a.p)
    }

    pub fn close(&mut self) {
        if !self.anchors.is_empty() {
            self.pending = false;
        }
        self.flush(true);
    }

    fn flush(&mut self, closed: bool) {
        let anchors = std::mem::take(&mut self.anchors);
        if self.pending || anchors.is_empty() {
            self.pending = false;
            return;
        }
        let mut s = Subpath::new(anchors, false);
        if closed {
            s.close(1e-9);
        }
        for a in &mut s.anchors {
            a.kind = a.natural_kind();
        }
        self.subpaths.push(s);
    }

    pub fn finish(mut self, rule: FillRule) -> Path {
        self.flush(false);
        if let Some(first) = self.subpaths.first_mut() {
            first.op = Some(PathOp::Combine);
        }
        Path { subpaths: self.subpaths, rule }
    }
}

#[cfg(test)]
mod tests {
    use super::super::geom::testing::Rng;
    use super::*;

    fn curve() -> Path {
        Path::from_svg("M10 50 C10 10 60 10 60 50 S110 90 110 50 L130 20").unwrap()
    }

    #[test]
    fn length_and_point_at_distance() {
        let p = Path::rect(10.0, 20.0, 30.0, 40.0);
        assert_eq!(p.len(), 140.0);
        assert_eq!(p.point_at(35.0).unwrap().point, pt(40.0, 25.0));
        assert_eq!(p.point_at(35.0).unwrap().direction, pt(0.0, 1.0));
        assert_eq!(p.point_at(-5.0).unwrap().point, pt(10.0, 20.0));
        assert_eq!(p.point_at(1e9).unwrap().point, pt(10.0, 20.0), "a closed path ends at its start");
        assert_eq!(p.bounds().unwrap(), Bounds::new(10.0, 20.0, 40.0, 60.0));
        assert!(Path::new().bounds().is_none() && Path::new().point_at(1.0).is_none() && Path::new().nearest(pt(0.0, 0.0)).is_none());
        let e = Path::ellipse(pt(0.0, 0.0), 50.0, 50.0);
        assert!((e.len() - std::f64::consts::TAU * 50.0).abs() < 0.1);
        assert!((e.subpaths[0].area() - std::f64::consts::PI * 2500.0).abs() < 3.0);
    }

    #[test]
    fn inserting_an_anchor_does_not_change_the_shape() {
        let p = curve();
        let mut q = p.clone();
        assert_eq!(q.subpaths[0].insert(1, 0.3), Some(2));
        assert_eq!(q.subpaths[0].insert(3, 0.5), Some(4));
        assert_eq!(q.subpaths[0].anchors[4], Anchor::corner(pt(120.0, 35.0)), "a line stays a line");
        assert_eq!(q.subpaths[0].insert(9, 0.5), None);
        assert!((p.len() - q.len()).abs() < 1e-9);
        for i in 0..=100 {
            let d = p.len() * i as f64 / 100.0;
            assert!(p.point_at(d).unwrap().point.dist(q.point_at(d).unwrap().point) < 1e-6);
        }
    }

    #[test]
    fn reverse_two_times_gives_the_same_path() {
        for text in ["M10 50 C10 10 60 10 60 50 S110 90 110 50 L130 20", "M0 0 L10 0 C20 0 20 10 10 10 Z"] {
            let p = Path::from_svg(text).unwrap();
            let mut q = p.clone();
            q.reverse();
            assert!((p.subpaths[0].area() + q.subpaths[0].area()).abs() < 1e-9);
            if p.subpaths[0].closed {
                assert_eq!(p.subpaths[0].anchors[0].p, q.subpaths[0].anchors[0].p);
            }
            q.reverse();
            assert_eq!(p, q);
        }
    }

    #[test]
    fn cut_and_join_are_opposite_operations() {
        let mut p = Path::ellipse(pt(50.0, 50.0), 40.0, 30.0);
        let original = p.clone();
        p.cut(0, 2, 0.0).unwrap();
        assert!(!p.subpaths[0].closed);
        assert_eq!(p.subpaths[0].anchors.len(), 5);
        assert!((p.len() - original.len()).abs() < 1e-9);
        p.join((0, End::Start), (0, End::Finish)).unwrap();
        assert!(p.subpaths[0].closed && p.subpaths[0].anchors.len() == 4);
        assert!(p.subpaths[0].anchors.iter().all(|a| a.kind == AnchorKind::Smooth));

        let mut p = curve();
        let length = p.len();
        p.cut(0, 1, 0.5).unwrap();
        assert_eq!(p.subpaths.len(), 2);
        assert!(p.cut(1, 9, 0.5).is_err() && p.cut(5, 0, 0.5).is_err() && p.cut(0, 0, 0.0).is_err());
        p.join((1, End::Start), (0, End::Finish)).unwrap();
        assert_eq!(p.subpaths.len(), 1);
        assert_eq!(p.subpaths[0].anchors.len(), 5);
        assert!((p.len() - length).abs() < 1e-9);
        assert!(Path::rect(0.0, 0.0, 1.0, 1.0).join((0, End::Start), (0, End::Finish)).is_err(), "a closed path has no ends");
    }

    #[test]
    fn nearest_finds_the_segment() {
        let p = Path::rect(0.0, 0.0, 100.0, 50.0);
        let n = p.nearest(pt(30.0, 60.0)).unwrap();
        assert_eq!((n.segment, n.point, n.distance), (2, pt(30.0, 50.0), 10.0));
        assert!((n.t - 0.7).abs() < 1e-12);
    }

    #[test]
    fn components_apply_their_operations() {
        let mut p = Path::rect(0.0, 0.0, 10.0, 10.0);
        p.append(&Path::rect(5.0, 0.0, 10.0, 10.0), PathOp::Subtract);
        p.append(&Path::rect(0.0, 8.0, 20.0, 4.0), PathOp::Exclude);
        assert_eq!(p.components().len(), 3);
        for (x, y, inside) in [(2.0, 2.0, true), (7.0, 2.0, false), (2.0, 9.0, false), (7.0, 9.0, true), (2.0, 11.0, true)] {
            assert_eq!(p.contains(pt(x, y)), inside, "{x},{y}");
            assert_eq!(p.mask(24, 16).get(x as u32, y as u32), if inside { 255 } else { 0 }, "{x},{y}");
        }
        // A hole is a subpath in the same component.
        let ring = Path::from_svg("M0 0H20V20H0Z M5 5V15H15V5Z").unwrap();
        assert_eq!(ring.components().len(), 1);
        assert!(ring.contains(pt(2.0, 2.0)) && !ring.contains(pt(10.0, 10.0)));
    }

    #[test]
    fn simplify_keeps_the_shape_and_removes_anchors() {
        let mut p = Path::ellipse(pt(100.0, 100.0), 80.0, 50.0);
        for k in 0..40 {
            let s = &mut p.subpaths[0];
            let segment = (k * 7) % s.anchors.len();
            s.insert(segment, 0.4);
        }
        assert_eq!(p.anchor_count(), 44);
        let q = p.simplify(0.2, 15.0);
        assert!(q.anchor_count() <= 8, "{} anchors", q.anchor_count());
        for pt in p.subpaths[0].flatten(0.05) {
            assert!(q.nearest(pt).unwrap().distance < 0.25);
        }
        // Points on straight lines disappear, corners stay.
        let mut r = Path::rect(0.0, 0.0, 90.0, 30.0);
        r.subpaths[0].insert(0, 0.5);
        r.subpaths[0].insert(0, 0.5);
        assert_eq!(r.simplify(0.1, 15.0).subpaths[0].anchors.len(), 4);
        assert_eq!(r.simplify(0.1, 15.0).bounds(), r.bounds());
    }

    #[test]
    fn outlines_convert_in_both_directions() {
        let p = curve();
        let q = Path::from_outline(&p.to_outline(), FillRule::NonZero);
        assert_eq!(p.anchor_count(), q.anchor_count());
        for (a, b) in p.subpaths[0].anchors.iter().zip(&q.subpaths[0].anchors) {
            assert!(a.p.dist(b.p) < 1e-4 && a.h_in.dist(b.h_in) < 1e-4 && a.h_out.dist(b.h_out) < 1e-4);
        }
    }

    #[test]
    fn unusual_paths_give_no_panic() {
        let one = Path::from(Subpath::polygon([pt(1.0, 1.0)], true));
        assert_eq!(one.subpaths[0].segment_count(), 0);
        let _ = (one.mask(4, 4), one.len(), one.simplify(1.0, 10.0), one.parts(Matrix::IDENTITY, 0.1));
        // One closed anchor with handles is a loop.
        let a = Anchor { p: pt(5.0, 5.0), h_in: pt(0.0, 0.0), h_out: pt(10.0, 0.0), kind: AnchorKind::Corner };
        let droplet = Path::from(Subpath::new(vec![a], true));
        assert_eq!(droplet.subpaths[0].segment_count(), 1);
        assert!(droplet.subpaths[0].area().abs() > 1.0);
        let mut r = Rng(5);
        for n in 0..6 {
            let anchors = (0..n).map(|_| Anchor::with_handles(pt(r.next(), r.next()), pt(r.next(), 1.0), pt(2.0, r.next()))).collect();
            let mut p = Path::from(Subpath::new(anchors, n % 2 == 0));
            p.reverse();
            let _ = (p.simplify(0.01, 5.0), p.bounds(), p.area_check());
        }
        assert!(Path::rect(f64::NAN, 0.0, 1.0, 1.0).check().is_err());
        assert!(Path::rect(1e12, 0.0, 1.0, 1.0).check().is_err());
    }

    impl Path {
        fn area_check(&self) -> f64 {
            self.subpaths.iter().map(Subpath::area).sum()
        }
    }
}
