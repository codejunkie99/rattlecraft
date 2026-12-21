//! Paths: flattening of curves, and the outline of a stroke.
//!
//! A path is a list of polylines. The outline of a stroke is a list of convex pieces that all
//! turn in the same direction. The rasterizer fills with the non-zero rule, so the pieces can
//! overlap and the result has no seams.

pub(crate) type Point = [f32; 2];

/// The largest distance in pixels between a curve and the lines that replace it. A larger value
/// makes the round caps of thin icon lines visibly too small.
const TOLERANCE: f32 = 0.01;

#[derive(Clone, Debug, Default)]
pub(crate) struct Polyline {
    pub points: Vec<Point>,
    pub closed: bool,
}

/// Collects polylines. All coordinates are multiplied by `scale` and then moved by `offset`.
pub(crate) struct PathBuilder {
    pub lines: Vec<Polyline>,
    scale: [f32; 2],
    offset: Point,
    current: Polyline,
    start: Point,
    at: Point,
}

impl PathBuilder {
    pub fn new(scale: [f32; 2], offset: Point) -> Self {
        Self { lines: Vec::new(), scale, offset, current: Polyline::default(), start: [0.0; 2], at: [0.0; 2] }
    }

    fn map(&self, p: Point) -> Point {
        [p[0] * self.scale[0] + self.offset[0], p[1] * self.scale[1] + self.offset[1]]
    }

    pub fn position(&self) -> Point {
        self.at
    }

    pub fn move_to(&mut self, p: Point) {
        self.end();
        self.start = p;
        self.at = p;
        let mapped = self.map(p);
        self.current.points.push(mapped);
    }

    pub fn line_to(&mut self, p: Point) {
        if self.current.points.is_empty() {
            // A command after `Z` continues at the start of the closed part.
            let start = self.map(self.at);
            self.current.points.push(start);
        }
        self.at = p;
        let mapped = self.map(p);
        self.current.points.push(mapped);
    }

    pub fn quad_to(&mut self, c: Point, p: Point) {
        let a = self.at;
        let c1 = [a[0] + (c[0] - a[0]) * 2.0 / 3.0, a[1] + (c[1] - a[1]) * 2.0 / 3.0];
        let c2 = [p[0] + (c[0] - p[0]) * 2.0 / 3.0, p[1] + (c[1] - p[1]) * 2.0 / 3.0];
        self.cubic_to(c1, c2, p);
    }

    pub fn cubic_to(&mut self, c1: Point, c2: Point, p: Point) {
        let a = self.at;
        let (ma, m1, m2, mp) = (self.map(a), self.map(c1), self.map(c2), self.map(p));
        // The second differences of the control points limit the error of a uniform division.
        let d = |i: usize| {
            let u = (ma[i] - 2.0 * m1[i] + m2[i]).abs();
            let v = (m1[i] - 2.0 * m2[i] + mp[i]).abs();
            u.max(v)
        };
        let bend = d(0).hypot(d(1));
        let n = ((0.75 * bend / TOLERANCE).sqrt().ceil() as usize).clamp(1, 64);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let s = 1.0 - t;
            let (k0, k1, k2, k3) = (s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t);
            self.line_to([
                k0 * a[0] + k1 * c1[0] + k2 * c2[0] + k3 * p[0],
                k0 * a[1] + k1 * c1[1] + k2 * c2[1] + k3 * p[1],
            ]);
        }
        self.at = p;
    }

    /// An arc of an ellipse with the parameters of the SVG command `A`.
    pub fn arc_to(&mut self, radii: [f32; 2], rotation_deg: f32, large: bool, sweep: bool, to: Point) {
        let from = self.at;
        let (mut rx, mut ry) = (radii[0].abs(), radii[1].abs());
        if rx < 1e-6 || ry < 1e-6 || (from[0] - to[0]).hypot(from[1] - to[1]) < 1e-6 {
            self.line_to(to);
            return;
        }
        // SVG 1.1, appendix F.6.5: from the end points to the center.
        let (sin, cos) = rotation_deg.to_radians().sin_cos();
        let (hx, hy) = ((from[0] - to[0]) * 0.5, (from[1] - to[1]) * 0.5);
        let (x1, y1) = (cos * hx + sin * hy, -sin * hx + cos * hy);
        let lambda = (x1 / rx).powi(2) + (y1 / ry).powi(2);
        if lambda > 1.0 {
            rx *= lambda.sqrt();
            ry *= lambda.sqrt();
        }
        let (rx2, ry2) = (rx * rx, ry * ry);
        let num = (rx2 * ry2 - rx2 * y1 * y1 - ry2 * x1 * x1).max(0.0);
        let den = rx2 * y1 * y1 + ry2 * x1 * x1;
        let k = (num / den).sqrt() * if large == sweep { -1.0 } else { 1.0 };
        let (cx1, cy1) = (k * rx * y1 / ry, -k * ry * x1 / rx);
        let cx = cos * cx1 - sin * cy1 + (from[0] + to[0]) * 0.5;
        let cy = sin * cx1 + cos * cy1 + (from[1] + to[1]) * 0.5;
        let start = ((y1 - cy1) / ry).atan2((x1 - cx1) / rx);
        let end = ((-y1 - cy1) / ry).atan2((-x1 - cx1) / rx);
        let mut delta = end - start;
        if sweep && delta < 0.0 {
            delta += std::f32::consts::TAU;
        } else if !sweep && delta > 0.0 {
            delta -= std::f32::consts::TAU;
        }
        let device_radius = rx * self.scale[0].abs().max(self.scale[1].abs());
        let n = arc_segments(device_radius, delta);
        for i in 1..n {
            let (s, c) = (start + delta * i as f32 / n as f32).sin_cos();
            self.line_to([cx + rx * c * cos - ry * s * sin, cy + rx * c * sin + ry * s * cos]);
        }
        self.line_to(to);
    }

    pub fn close(&mut self) {
        if !self.current.points.is_empty() {
            self.current.closed = true;
            self.end();
        }
        self.at = self.start;
    }

    fn end(&mut self) {
        let line = std::mem::take(&mut self.current);
        if line.points.len() > 1 || line.closed {
            self.lines.push(line);
        }
    }

    pub fn finish(mut self) -> Vec<Polyline> {
        self.end();
        self.lines
    }
}

/// The number of lines that replace an arc with this radius in pixels.
fn arc_segments(radius: f32, angle: f32) -> usize {
    let step = 2.0 * (1.0 - (TOLERANCE / radius.max(TOLERANCE * 2.0)).min(1.0)).acos();
    ((angle.abs() / step).ceil() as usize).clamp(2, 256)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cap {
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Join {
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct StrokeStyle {
    pub width: f32,
    pub cap: Cap,
    pub join: Join,
}

/// Two parts of a curve meet at a small angle. A miter join there is always smooth.
const SMOOTH_COS: f32 = 0.95;
/// The SVG default for `stroke-miterlimit`.
const MITER_LIMIT: f32 = 4.0;

/// The outline of a stroke as convex pieces.
pub(crate) fn stroke(line: &Polyline, style: StrokeStyle, out: &mut Vec<Vec<Point>>) {
    let half = style.width * 0.5;
    if half <= 0.0 {
        return;
    }
    let mut points: Vec<Point> = Vec::with_capacity(line.points.len());
    for &p in &line.points {
        if points.last().is_none_or(|q: &Point| (q[0] - p[0]).hypot(q[1] - p[1]) > 1e-4) {
            points.push(p);
        }
    }
    let mut closed = line.closed;
    if closed && points.len() > 1 {
        let (a, b) = (points[0], points[points.len() - 1]);
        if (a[0] - b[0]).hypot(a[1] - b[1]) <= 1e-4 {
            points.pop();
        }
    }
    if points.is_empty() {
        return;
    }
    if points.len() == 1 {
        // A line without a length shows only its caps.
        let [x, y] = points[0];
        match style.cap {
            Cap::Butt => {}
            Cap::Round => out.push(circle([x, y], half)),
            Cap::Square => push_piece(out, vec![[x - half, y - half], [x + half, y - half], [x + half, y + half], [x - half, y + half]]),
        }
        return;
    }
    if points.len() == 2 {
        closed = false;
    }

    let n = points.len();
    let segments = if closed { n } else { n - 1 };
    let direction = |i: usize| -> Point {
        let (a, b) = (points[i], points[(i + 1) % n]);
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        [(b[0] - a[0]) / len, (b[1] - a[1]) / len]
    };
    for i in 0..segments {
        let (mut a, mut b) = (points[i], points[(i + 1) % n]);
        let d = direction(i);
        if style.cap == Cap::Square && !closed {
            if i == 0 {
                a = [a[0] - d[0] * half, a[1] - d[1] * half];
            }
            if i == segments - 1 {
                b = [b[0] + d[0] * half, b[1] + d[1] * half];
            }
        }
        let v = [-d[1] * half, d[0] * half];
        push_piece(
            out,
            vec![[a[0] + v[0], a[1] + v[1]], [b[0] + v[0], b[1] + v[1]], [b[0] - v[0], b[1] - v[1]], [a[0] - v[0], a[1] - v[1]]],
        );
    }
    let joins = if closed { 0..n } else { 1..n - 1 };
    for i in joins {
        let before = direction((i + n - 1) % n);
        let after = direction(i);
        join(points[i], before, after, half, style.join, out);
    }
    if style.cap == Cap::Round && !closed {
        out.push(circle(points[0], half));
        out.push(circle(points[n - 1], half));
    }
}

fn join(p: Point, before: Point, after: Point, half: f32, kind: Join, out: &mut Vec<Vec<Point>>) {
    let cos = before[0] * after[0] + before[1] * after[1];
    let cross = before[0] * after[1] - before[1] * after[0];
    if cross.abs() < 1e-5 && cos > 0.0 {
        return;
    }
    let smooth = cos > SMOOTH_COS;
    if kind == Join::Round && !smooth {
        out.push(circle(p, half));
        return;
    }
    // The outer side of the corner is on the right of a left turn.
    let side = if cross > 0.0 { -1.0 } else { 1.0 };
    let a = [p[0] - before[1] * half * side, p[1] + before[0] * half * side];
    let b = [p[0] - after[1] * half * side, p[1] + after[0] * half * side];
    // The length of the miter divided by the width of the line is 1 / cos(turn / 2).
    let half_turn_cos = ((1.0 + cos) * 0.5).max(0.0).sqrt();
    if (kind == Join::Miter || smooth) && half_turn_cos * MITER_LIMIT >= 1.0 {
        let m = [a[0] + b[0] - 2.0 * p[0], a[1] + b[1] - 2.0 * p[1]];
        let len = m[0].hypot(m[1]).max(1e-6);
        let reach = half / half_turn_cos;
        let tip = [p[0] + m[0] / len * reach, p[1] + m[1] / len * reach];
        push_piece(out, vec![p, a, tip, b]);
    } else {
        push_piece(out, vec![p, a, b]);
    }
}

fn circle(center: Point, radius: f32) -> Vec<Point> {
    let n = arc_segments(radius, std::f32::consts::TAU).max(8);
    (0..n)
        .map(|i| {
            let (s, c) = (std::f32::consts::TAU * i as f32 / n as f32).sin_cos();
            [center[0] + radius * c, center[1] + radius * s]
        })
        .collect()
}

/// Adds a piece with a positive area, so that all pieces have the same winding number.
fn push_piece(out: &mut Vec<Vec<Point>>, mut piece: Vec<Point>) {
    let area: f32 = (0..piece.len())
        .map(|i| {
            let (a, b) = (piece[i], piece[(i + 1) % piece.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum();
    if area < 0.0 {
        piece.reverse();
    }
    out.push(piece);
}

/// Divides a polyline into dashes.
pub(crate) fn dash(line: &Polyline, pattern: &[f32]) -> Vec<Polyline> {
    let total: f32 = pattern.iter().sum();
    if pattern.is_empty() || total <= 1e-3 || line.points.len() < 2 {
        return vec![line.clone()];
    }
    let mut points = line.points.clone();
    if line.closed {
        points.push(points[0]);
    }
    let mut out = Vec::new();
    let (mut index, mut left, mut on) = (0usize, pattern[0], true);
    let mut current = vec![points[0]];
    for pair in points.windows(2) {
        let (mut a, b) = (pair[0], pair[1]);
        let mut len = (b[0] - a[0]).hypot(b[1] - a[1]);
        while len > left {
            let t = left / len;
            a = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            len -= left;
            if on {
                current.push(a);
                out.push(Polyline { points: std::mem::take(&mut current), closed: false });
            }
            on = !on;
            index += 1;
            left = pattern[index % pattern.len()];
            current = vec![a];
        }
        left -= len;
        if on {
            current.push(b);
        }
    }
    if on && current.len() > 1 {
        out.push(Polyline { points: current, closed: false });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(lines: &[Polyline]) -> [f32; 4] {
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for p in lines.iter().flat_map(|l| &l.points) {
            b = [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])];
        }
        b
    }

    #[test]
    fn two_half_arcs_make_a_circle() {
        let mut p = PathBuilder::new([2.0, 2.0], [10.0, 0.0]);
        p.move_to([-3.0, 0.0]);
        p.arc_to([3.0, 3.0], 0.0, true, true, [3.0, 0.0]);
        p.arc_to([3.0, 3.0], 0.0, true, true, [-3.0, 0.0]);
        p.close();
        let lines = p.finish();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].closed);
        for q in &lines[0].points {
            assert!(((q[0] - 10.0).hypot(q[1]) - 6.0).abs() < 1e-3, "{q:?}");
        }
        let b = bounds(&lines);
        assert!((b[1] + 6.0).abs() < 0.06 && (b[3] - 6.0).abs() < 0.06, "{b:?}");
    }

    #[test]
    fn an_arc_with_small_radii_grows_to_reach_the_end_point() {
        // SVG 1.1, F.6.6: the radii are too small, so the arc is a half circle with the radius 5.
        let mut p = PathBuilder::new([1.0, 1.0], [0.0, 0.0]);
        p.move_to([0.0, 0.0]);
        p.arc_to([1.0, 1.0], 0.0, false, true, [10.0, 0.0]);
        let b = bounds(&p.finish());
        assert!((b[1] + 5.0).abs() < 0.06, "{b:?}");
    }

    #[test]
    fn dashes_have_the_lengths_of_the_pattern() {
        let line = Polyline { points: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 4.0]], closed: false };
        let parts = dash(&line, &[3.0, 2.0]);
        let len = |l: &Polyline| -> f32 { l.points.windows(2).map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1])).sum() };
        let lengths: Vec<f32> = parts.iter().map(len).collect();
        assert_eq!(lengths.len(), 3, "{lengths:?}");
        for l in lengths {
            assert!((l - 3.0).abs() < 1e-4);
        }
        assert_eq!(parts[2].points[0], [10.0, 0.0]);
    }

    #[test]
    fn all_pieces_of_a_stroke_turn_in_the_same_direction() {
        let line = Polyline { points: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [5.0, 3.0]], closed: false };
        for join in [Join::Miter, Join::Round, Join::Bevel] {
            let mut pieces = Vec::new();
            stroke(&line, StrokeStyle { width: 4.0, cap: Cap::Round, join }, &mut pieces);
            for piece in &pieces {
                let area: f32 = (0..piece.len())
                    .map(|i| {
                        let (a, b) = (piece[i], piece[(i + 1) % piece.len()]);
                        a[0] * b[1] - b[0] * a[1]
                    })
                    .sum();
                assert!(area > 0.0, "{join:?} {piece:?}");
            }
        }
    }
}
