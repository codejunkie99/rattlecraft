//! Points, affine matrices, boxes and cubic curves in double precision.

use std::ops::{Add, AddAssign, Mul, Neg, Sub};

use serde::{Deserialize, Serialize};

/// A point or a vector. The JSON form is `[x, y]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f64; 2]", into = "[f64; 2]")]
pub struct Pt {
    pub x: f64,
    pub y: f64,
}

pub const fn pt(x: f64, y: f64) -> Pt {
    Pt { x, y }
}

impl From<[f64; 2]> for Pt {
    fn from(v: [f64; 2]) -> Self {
        pt(v[0], v[1])
    }
}

impl From<Pt> for [f64; 2] {
    fn from(p: Pt) -> Self {
        [p.x, p.y]
    }
}

impl Add for Pt {
    type Output = Pt;
    fn add(self, o: Pt) -> Pt {
        pt(self.x + o.x, self.y + o.y)
    }
}

impl AddAssign for Pt {
    fn add_assign(&mut self, o: Pt) {
        *self = *self + o;
    }
}

impl Sub for Pt {
    type Output = Pt;
    fn sub(self, o: Pt) -> Pt {
        pt(self.x - o.x, self.y - o.y)
    }
}

impl Mul<f64> for Pt {
    type Output = Pt;
    fn mul(self, k: f64) -> Pt {
        pt(self.x * k, self.y * k)
    }
}

impl Neg for Pt {
    type Output = Pt;
    fn neg(self) -> Pt {
        pt(-self.x, -self.y)
    }
}

impl Pt {
    pub fn dot(self, o: Pt) -> f64 {
        self.x * o.x + self.y * o.y
    }

    pub fn cross(self, o: Pt) -> f64 {
        self.x * o.y - self.y * o.x
    }

    pub fn len(self) -> f64 {
        self.x.hypot(self.y)
    }

    pub fn dist(self, o: Pt) -> f64 {
        (self - o).len()
    }

    pub fn lerp(self, o: Pt, t: f64) -> Pt {
        self + (o - self) * t
    }

    /// The vector turned by 90 degrees: (x, y) becomes (-y, x).
    pub fn perp(self) -> Pt {
        pt(-self.y, self.x)
    }

    /// The unit vector, or `None` for a vector without a direction.
    pub fn unit(self) -> Option<Pt> {
        let l = self.len();
        (l > 1e-300 && l.is_finite()).then(|| self * (1.0 / l))
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }

    pub fn angle(self) -> f64 {
        self.y.atan2(self.x)
    }

    pub fn from_angle(a: f64) -> Pt {
        pt(a.cos(), a.sin())
    }
}

/// An affine matrix in the order of SVG: x' = a x + c y + e, y' = b x + d y + f.
/// The JSON form is `[a, b, c, d, e, f]`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "[f64; 6]", into = "[f64; 6]")]
pub struct Matrix {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Default for Matrix {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl From<[f64; 6]> for Matrix {
    fn from(m: [f64; 6]) -> Self {
        Self::new(m[0], m[1], m[2], m[3], m[4], m[5])
    }
}

impl From<Matrix> for [f64; 6] {
    fn from(m: Matrix) -> Self {
        [m.a, m.b, m.c, m.d, m.e, m.f]
    }
}

impl Matrix {
    pub const IDENTITY: Matrix = Matrix::new(1.0, 0.0, 0.0, 1.0, 0.0, 0.0);

    pub const fn new(a: f64, b: f64, c: f64, d: f64, e: f64, f: f64) -> Self {
        Self { a, b, c, d, e, f }
    }

    pub const fn translate(x: f64, y: f64) -> Self {
        Self::new(1.0, 0.0, 0.0, 1.0, x, y)
    }

    pub const fn scale(x: f64, y: f64) -> Self {
        Self::new(x, 0.0, 0.0, y, 0.0, 0.0)
    }

    /// A rotation from the x axis to the y axis. Multiples of 90 degrees are exact.
    pub fn rotate(degrees: f64) -> Self {
        let (s, c) = match degrees.rem_euclid(360.0) {
            0.0 => (0.0, 1.0),
            90.0 => (1.0, 0.0),
            180.0 => (0.0, -1.0),
            270.0 => (-1.0, 0.0),
            d => d.to_radians().sin_cos(),
        };
        Self::new(c, s, -s, c, 0.0, 0.0)
    }

    pub fn skew(x_degrees: f64, y_degrees: f64) -> Self {
        Self::new(1.0, y_degrees.to_radians().tan(), x_degrees.to_radians().tan(), 1.0, 0.0, 0.0)
    }

    /// The matrix that applies `self` first and then `next`.
    pub fn then(self, next: Matrix) -> Matrix {
        let n = next;
        Matrix::new(
            n.a * self.a + n.c * self.b,
            n.b * self.a + n.d * self.b,
            n.a * self.c + n.c * self.d,
            n.b * self.c + n.d * self.d,
            n.a * self.e + n.c * self.f + n.e,
            n.b * self.e + n.d * self.f + n.f,
        )
    }

    /// The same change with `center` as the fixed point of the linear part.
    pub fn about(self, center: Pt) -> Matrix {
        Matrix::translate(-center.x, -center.y).then(self).then(Matrix::translate(center.x, center.y))
    }

    pub fn apply(self, p: Pt) -> Pt {
        pt(self.a * p.x + self.c * p.y + self.e, self.b * p.x + self.d * p.y + self.f)
    }

    /// Changes a direction. The translation has no effect.
    pub fn apply_vec(self, p: Pt) -> Pt {
        pt(self.a * p.x + self.c * p.y, self.b * p.x + self.d * p.y)
    }

    pub fn det(self) -> f64 {
        self.a * self.d - self.b * self.c
    }

    pub fn inverse(self) -> Option<Matrix> {
        let det = self.det();
        if !self.is_finite() || !det.is_finite() || det.abs() < 1e-24 {
            return None;
        }
        let k = 1.0 / det;
        let m = Matrix::new(
            self.d * k,
            -self.b * k,
            -self.c * k,
            self.a * k,
            (self.c * self.f - self.d * self.e) * k,
            (self.b * self.e - self.a * self.f) * k,
        );
        m.is_finite().then_some(m)
    }

    pub fn is_finite(self) -> bool {
        <[f64; 6]>::from(self).iter().all(|v| v.is_finite())
    }

    /// The scale factor of a square with the same change of area.
    pub fn mean_scale(self) -> f64 {
        self.det().abs().sqrt()
    }

    /// The largest factor by which a length can grow.
    pub fn max_scale(self) -> f64 {
        let (p, q) = (self.a * self.a + self.b * self.b + self.c * self.c + self.d * self.d, self.det());
        ((p + (p * p - 4.0 * q * q).max(0.0).sqrt()) * 0.5).sqrt()
    }

    /// The factors of a matrix that only scales with positive factors and moves.
    pub fn as_scale(self) -> Option<(f64, f64)> {
        (self.b == 0.0 && self.c == 0.0 && self.a > 0.0 && self.d > 0.0).then_some((self.a, self.d))
    }

    /// True for rotations, uniform scales, reflections and moves. They keep the form of a circle.
    pub fn keeps_circles(self) -> bool {
        let scale = self.max_scale().max(1e-300);
        let same = (self.a - self.d).abs() + (self.b + self.c).abs() < 1e-9 * scale;
        let mirrored = (self.a + self.d).abs() + (self.b - self.c).abs() < 1e-9 * scale;
        same || mirrored
    }
}

/// An axis-aligned box. An empty box has `x0 > x1`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl Bounds {
    pub const EMPTY: Bounds = Bounds { x0: f64::INFINITY, y0: f64::INFINITY, x1: f64::NEG_INFINITY, y1: f64::NEG_INFINITY };

    pub const fn new(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        Self { x0, y0, x1, y1 }
    }

    pub fn of(points: impl IntoIterator<Item = Pt>) -> Self {
        points.into_iter().fold(Self::EMPTY, |b, p| b.add(p))
    }

    pub fn add(self, p: Pt) -> Self {
        Self::new(self.x0.min(p.x), self.y0.min(p.y), self.x1.max(p.x), self.y1.max(p.y))
    }

    pub fn union(self, o: Bounds) -> Self {
        Self::new(self.x0.min(o.x0), self.y0.min(o.y0), self.x1.max(o.x1), self.y1.max(o.y1))
    }

    pub fn intersect(self, o: Bounds) -> Self {
        Self::new(self.x0.max(o.x0), self.y0.max(o.y0), self.x1.min(o.x1), self.y1.min(o.y1))
    }

    pub fn grow(self, d: f64) -> Self {
        Self::new(self.x0 - d, self.y0 - d, self.x1 + d, self.y1 + d)
    }

    pub fn is_empty(self) -> bool {
        !(self.x0 <= self.x1 && self.y0 <= self.y1)
    }

    pub fn w(self) -> f64 {
        (self.x1 - self.x0).max(0.0)
    }

    pub fn h(self) -> f64 {
        (self.y1 - self.y0).max(0.0)
    }

    pub fn center(self) -> Pt {
        pt((self.x0 + self.x1) * 0.5, (self.y0 + self.y1) * 0.5)
    }

    pub fn contains(self, p: Pt) -> bool {
        p.x >= self.x0 && p.x <= self.x1 && p.y >= self.y0 && p.y <= self.y1
    }

    pub fn overlaps(self, o: Bounds) -> bool {
        self.x0 <= o.x1 && o.x0 <= self.x1 && self.y0 <= o.y1 && o.y0 <= self.y1
    }

    pub fn corners(self) -> [Pt; 4] {
        [pt(self.x0, self.y0), pt(self.x1, self.y0), pt(self.x1, self.y1), pt(self.x0, self.y1)]
    }

    /// The box around the four corners after the change `m`.
    pub fn transform(self, m: Matrix) -> Self {
        if self.is_empty() { self } else { Self::of(self.corners().map(|p| m.apply(p))) }
    }
}

/// One cubic curve. A straight line is a cubic with its control points on the line.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cubic {
    pub p0: Pt,
    pub p1: Pt,
    pub p2: Pt,
    pub p3: Pt,
}

/// Nodes and weights for Gauss-Legendre integration with 8 points on -1..1.
const GAUSS: [(f64, f64); 4] = [
    (0.183_434_642_495_649_8, 0.362_683_783_378_362),
    (0.525_532_409_916_329, 0.313_706_645_877_887_3),
    (0.796_666_477_413_626_7, 0.222_381_034_453_374_5),
    (0.960_289_856_497_536_3, 0.101_228_536_290_376_26),
];

impl Cubic {
    pub const fn new(p0: Pt, p1: Pt, p2: Pt, p3: Pt) -> Self {
        Self { p0, p1, p2, p3 }
    }

    pub fn line(a: Pt, b: Pt) -> Self {
        Self::new(a, a.lerp(b, 1.0 / 3.0), a.lerp(b, 2.0 / 3.0), b)
    }

    pub fn from_quad(a: Pt, c: Pt, b: Pt) -> Self {
        Self::new(a, a.lerp(c, 2.0 / 3.0), b.lerp(c, 2.0 / 3.0), b)
    }

    pub fn points(&self) -> [Pt; 4] {
        [self.p0, self.p1, self.p2, self.p3]
    }

    pub fn map(&self, f: impl Fn(Pt) -> Pt) -> Self {
        Self::new(f(self.p0), f(self.p1), f(self.p2), f(self.p3))
    }

    pub fn is_finite(&self) -> bool {
        self.points().iter().all(|p| p.is_finite())
    }

    pub fn eval(&self, t: f64) -> Pt {
        if t == 0.0 {
            return self.p0;
        }
        if t == 1.0 {
            return self.p3;
        }
        let u = 1.0 - t;
        self.p0 * (u * u * u) + self.p1 * (3.0 * u * u * t) + self.p2 * (3.0 * u * t * t) + self.p3 * (t * t * t)
    }

    /// The first derivative.
    pub fn d1(&self, t: f64) -> Pt {
        let u = 1.0 - t;
        ((self.p1 - self.p0) * (u * u) + (self.p2 - self.p1) * (2.0 * u * t) + (self.p3 - self.p2) * (t * t)) * 3.0
    }

    /// The second derivative.
    pub fn d2(&self, t: f64) -> Pt {
        let (a, b) = (self.p2 - self.p1 * 2.0 + self.p0, self.p3 - self.p2 * 2.0 + self.p1);
        (a * (1.0 - t) + b * t) * 6.0
    }

    /// The size of the control polygon. Tolerances for one curve are relative to it.
    pub fn extent(&self) -> f64 {
        self.p0.dist(self.p1) + self.p1.dist(self.p2) + self.p2.dist(self.p3)
    }

    /// The unit direction at the start. Handles with zero length are skipped.
    pub fn start_dir(&self) -> Option<Pt> {
        let min = self.extent() * 1e-9;
        [self.p1, self.p2, self.p3].iter().map(|&p| p - self.p0).find(|d| d.len() > min)?.unit()
    }

    /// The unit direction at the end.
    pub fn end_dir(&self) -> Option<Pt> {
        let min = self.extent() * 1e-9;
        [self.p2, self.p1, self.p0].iter().map(|&p| self.p3 - p).find(|d| d.len() > min)?.unit()
    }

    /// The unit direction at `t`. It is also valid at the end of a curve with a retracted handle.
    pub fn dir(&self, t: f64) -> Option<Pt> {
        if t <= 0.0 {
            return self.start_dir();
        }
        if t >= 1.0 {
            return self.end_dir();
        }
        let d = self.d1(t);
        if d.len() > self.extent() * 1e-9 { d.unit() } else { self.d2(t).unit().or_else(|| (self.p3 - self.p0).unit()) }
    }

    /// Signed curvature. Positive values turn from the x axis to the y axis.
    pub fn curvature(&self, t: f64) -> f64 {
        let (a, b) = (self.d1(t), self.d2(t));
        let l = a.len();
        if l <= self.extent() * 1e-9 { 0.0 } else { a.cross(b) / (l * l * l) }
    }

    pub fn split(&self, t: f64) -> (Cubic, Cubic) {
        let (a, b, c) = (self.p0.lerp(self.p1, t), self.p1.lerp(self.p2, t), self.p2.lerp(self.p3, t));
        let (d, e) = (a.lerp(b, t), b.lerp(c, t));
        let m = d.lerp(e, t);
        (Cubic::new(self.p0, a, d, m), Cubic::new(m, e, c, self.p3))
    }

    /// The part between two parameters. `t0` can be larger than `t1`: then the part runs backwards.
    pub fn sub(&self, t0: f64, t1: f64) -> Cubic {
        if t0 == 0.0 && t1 == 1.0 {
            return *self;
        }
        if t0 == 1.0 && t1 == 0.0 {
            return self.reversed();
        }
        // The blossom of the curve gives the control points of each part directly.
        let blossom = |a: f64, b: f64, c: f64| {
            let l = |p: Pt, q: Pt, t: f64| p * (1.0 - t) + q * t;
            let (x, y, z) = (l(self.p0, self.p1, a), l(self.p1, self.p2, a), l(self.p2, self.p3, a));
            l(l(x, y, b), l(y, z, b), c)
        };
        Cubic::new(self.eval(t0), blossom(t0, t0, t1), blossom(t0, t1, t1), self.eval(t1))
    }

    pub fn reversed(&self) -> Cubic {
        Cubic::new(self.p3, self.p2, self.p1, self.p0)
    }

    /// True when the curve is a straight line that does not turn back.
    pub fn is_line(&self) -> bool {
        let d = self.p3 - self.p0;
        let l = d.len();
        if l == 0.0 {
            return self.p1 == self.p0 && self.p2 == self.p0;
        }
        let tolerance = 1e-9 * l;
        let u = d * (1.0 / l);
        let (a, b) = (self.p1 - self.p0, self.p2 - self.p0);
        let (s, e) = (a.dot(u), b.dot(u));
        a.cross(u).abs() <= tolerance && b.cross(u).abs() <= tolerance && s >= -tolerance && e >= s - tolerance && e <= l + tolerance
    }

    /// The box around the control points. It contains the curve.
    pub fn hull(&self) -> Bounds {
        Bounds::of(self.points())
    }

    /// The parameters where the curve is horizontal or vertical, in the open range 0..1.
    pub fn extrema(&self) -> Vec<f64> {
        let mut out = Vec::new();
        for f in [|p: Pt| p.x, |p: Pt| p.y] {
            let (a, b, c) = (f(self.p1) - f(self.p0), f(self.p2) - f(self.p1), f(self.p3) - f(self.p2));
            quadratic_roots(a - 2.0 * b + c, 2.0 * (b - a), a, &mut out);
        }
        out.retain(|t| *t > 0.0 && *t < 1.0);
        out
    }

    /// The parameters where the curvature changes its sign, in the open range 0..1.
    pub fn inflections(&self) -> Vec<f64> {
        let a = self.p1 - self.p0;
        let b = self.p2 - self.p1 * 2.0 + self.p0;
        let c = self.p3 - self.p2 * 3.0 + self.p1 * 3.0 - self.p0;
        let mut out = Vec::new();
        quadratic_roots(b.cross(c), a.cross(c), a.cross(b), &mut out);
        out.retain(|t| *t > 0.0 && *t < 1.0);
        out
    }

    /// The exact box around the curve.
    pub fn bounds(&self) -> Bounds {
        let ends = Bounds::of([self.p0, self.p3]);
        if ends.contains(self.p1) && ends.contains(self.p2) {
            return ends;
        }
        self.extrema().into_iter().fold(ends, |b, t| b.add(self.eval(t)))
    }

    /// The contribution of the curve to a signed area: the integral of (x dy - y dx) / 2.
    pub fn area(&self) -> f64 {
        let (a, b, c, d) = (self.p0, self.p1, self.p2, self.p3);
        (a.cross(b) * 6.0 + a.cross(c) * 3.0 + a.cross(d) + b.cross(c) * 3.0 + b.cross(d) * 3.0 + c.cross(d) * 6.0) / 20.0
    }

    pub fn len(&self) -> f64 {
        self.len_between(0.0, 1.0)
    }

    /// The arc length between two parameters.
    pub fn len_between(&self, t0: f64, t1: f64) -> f64 {
        fn gauss(c: &Cubic, a: f64, b: f64) -> f64 {
            let (m, h) = ((a + b) * 0.5, (b - a) * 0.5);
            GAUSS.iter().map(|&(x, w)| w * (c.d1(m + h * x).len() + c.d1(m - h * x).len())).sum::<f64>() * h
        }
        fn refine(c: &Cubic, a: f64, b: f64, whole: f64, tolerance: f64, depth: u32) -> f64 {
            let m = (a + b) * 0.5;
            let (l, r) = (gauss(c, a, m), gauss(c, m, b));
            if depth == 0 || (l + r - whole).abs() <= tolerance {
                return l + r;
            }
            refine(c, a, m, l, tolerance * 0.5, depth - 1) + refine(c, m, b, r, tolerance * 0.5, depth - 1)
        }
        if self.is_line() && t0 == 0.0 && t1 == 1.0 {
            return self.p0.dist(self.p3);
        }
        refine(self, t0, t1, gauss(self, t0, t1), self.extent() * 1e-9, 16)
    }

    /// The parameter at a distance along the curve.
    pub fn t_at_len(&self, distance: f64) -> f64 {
        let total = self.len();
        if distance <= 0.0 || total <= 0.0 {
            return 0.0;
        }
        if distance >= total {
            return 1.0;
        }
        let (mut lo, mut hi, mut t) = (0.0f64, 1.0f64, distance / total);
        // Newton steps on the length, with a bracket for curves with a slow start or end.
        let mut at = self.len_between(0.0, t);
        for _ in 0..40 {
            let error = at - distance;
            if error.abs() <= total * 1e-10 {
                break;
            }
            if error > 0.0 {
                hi = t
            } else {
                lo = t
            }
            let speed = self.d1(t).len();
            let mut next = t - error / speed;
            if !(next > lo && next < hi) {
                next = (lo + hi) * 0.5;
            }
            at += if next > t { self.len_between(t, next) } else { -self.len_between(next, t) };
            t = next;
        }
        t
    }

    /// The nearest point on the curve: parameter and distance.
    pub fn nearest(&self, p: Pt) -> (f64, f64) {
        let (d0, d1) = (self.p0.dist(p), self.p3.dist(p));
        let mut best = if d1 < d0 { (1.0, d1) } else { (0.0, d0) };
        // The vector to the curve is perpendicular to the curve at each local minimum. The
        // product of both polynomials has degree 5.
        let q = self.points().map(|c| c - p);
        let d = [self.p1 - self.p0, self.p2 - self.p1, self.p3 - self.p2];
        const B3: [f64; 4] = [1.0, 3.0, 3.0, 1.0];
        const B2: [f64; 3] = [1.0, 2.0, 1.0];
        const B5: [f64; 6] = [1.0, 5.0, 10.0, 10.0, 5.0, 1.0];
        let mut c = [0.0f64; 6];
        for i in 0..4 {
            for j in 0..3 {
                c[i + j] += B3[i] * B2[j] * q[i].dot(d[j]);
            }
        }
        for (c, b) in c.iter_mut().zip(B5) {
            *c /= b;
        }
        for t in bernstein_roots(&c) {
            let dist = self.eval(t).dist(p);
            if dist < best.1 {
                best = (t, dist);
            }
        }
        best
    }

    /// The number of equal parameter steps that keep the lines within `tolerance` of the curve.
    pub fn flat_steps(&self, tolerance: f64) -> usize {
        let a = (self.p0 - self.p1 * 2.0 + self.p2).len();
        let b = (self.p1 - self.p2 * 2.0 + self.p3).len();
        let n = (a.max(b) * 0.75 / tolerance).sqrt().ceil();
        if n.is_finite() { (n as usize).clamp(1, 1024) } else { 1 }
    }

    /// Adds points on the curve to `out`, without the start point.
    pub fn flatten(&self, tolerance: f64, out: &mut Vec<Pt>) {
        if self.is_line() {
            out.push(self.p3);
            return;
        }
        let n = self.flat_steps(tolerance);
        out.extend((1..n).map(|i| self.eval(i as f64 / n as f64)));
        out.push(self.p3);
    }

    /// The largest distance of the control points from the line through the ends.
    pub fn flatness(&self) -> f64 {
        match (self.p3 - self.p0).unit() {
            Some(u) => (self.p1 - self.p0).cross(u).abs().max((self.p2 - self.p0).cross(u).abs()),
            None => self.p1.dist(self.p0).max(self.p2.dist(self.p0)),
        }
    }
}

/// Adds the real roots of a t² + b t + c to `out`.
pub fn quadratic_roots(a: f64, b: f64, c: f64, out: &mut Vec<f64>) {
    let size = a.abs().max(b.abs()).max(c.abs());
    if size == 0.0 || !size.is_finite() {
        return;
    }
    if a.abs() <= size * 1e-14 {
        if b != 0.0 {
            out.push(-c / b);
        }
        return;
    }
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return;
    }
    let q = -0.5 * (b + b.signum() * disc.sqrt());
    if q == 0.0 {
        out.push(0.0);
        return;
    }
    out.push(q / a);
    if disc > 0.0 {
        out.push(c / q);
    }
}

/// The roots in 0..1 of a polynomial in the Bernstein basis. The degree is at most 9. A root
/// with even multiplicity gives one or more values near the root, or none.
pub fn bernstein_roots(coefficients: &[f64]) -> Vec<f64> {
    const MAX: usize = 10;
    let n = coefficients.len();
    let mut out = Vec::new();
    if n < 2 || n > MAX || !coefficients.iter().all(|c| c.is_finite()) || coefficients.iter().all(|&c| c == 0.0) {
        return out;
    }
    let eval = |c: &[f64], t: f64| {
        let mut w = [0.0; MAX];
        w[..n].copy_from_slice(c);
        for k in (1..n).rev() {
            for i in 0..k {
                w[i] += (w[i + 1] - w[i]) * t;
            }
        }
        w[0]
    };
    let mut first = [0.0; MAX];
    first[..n].copy_from_slice(coefficients);
    let mut stack = vec![(first, 0.0f64, 1.0f64)];
    while let Some((c, t0, t1)) = stack.pop() {
        let mut changes = 0;
        let mut last = 0.0;
        for &v in &c[..n] {
            if v != 0.0 {
                if last != 0.0 && (v > 0.0) != (last > 0.0) {
                    changes += 1;
                }
                last = v;
            }
        }
        if c[0] == 0.0 {
            out.push(t0);
        }
        if changes == 0 {
            continue;
        }
        if t1 - t0 < 1e-13 {
            out.push((t0 + t1) * 0.5);
            continue;
        }
        if changes == 1 && c[0] != 0.0 && c[n - 1] != 0.0 {
            // One change of the sign means exactly one root. The Illinois method keeps it
            // between `a` and `b`.
            let (mut a, mut b, mut fa, mut fb) = (0.0f64, 1.0f64, c[0], c[n - 1]);
            for _ in 0..80 {
                if b - a < 1e-15 {
                    break;
                }
                let mut m = (a * fb - b * fa) / (fb - fa);
                if !(m > a && m < b) {
                    m = (a + b) * 0.5;
                }
                let fm = eval(&c[..n], m);
                if fm == 0.0 {
                    (a, b) = (m, m);
                } else if (fm > 0.0) == (fb > 0.0) {
                    (b, fb) = (m, fm);
                    fa *= 0.5;
                } else {
                    (a, fa) = (m, fm);
                    fb *= 0.5;
                }
            }
            out.push(t0 + (t1 - t0) * (a + b) * 0.5);
            continue;
        }
        let (mut l, mut r) = ([0.0; MAX], c);
        for k in 0..n {
            l[k] = r[0];
            for i in 0..n - 1 - k {
                r[i] = (r[i] + r[i + 1]) * 0.5;
            }
        }
        let m = (t0 + t1) * 0.5;
        stack.push((r, m, t1));
        stack.push((l, t0, m));
        if stack.len() > 256 {
            break;
        }
    }
    if coefficients[n - 1] == 0.0 {
        out.push(1.0);
    }
    out
}

/// The part of an ellipse as cubic curves. Angles are in radians. `sweep` can be negative.
pub fn arc_cubics(center: Pt, rx: f64, ry: f64, rotation: f64, start: f64, sweep: f64) -> Vec<Cubic> {
    if !(sweep.is_finite() && sweep != 0.0) {
        return Vec::new();
    }
    let n = ((sweep.abs() / std::f64::consts::FRAC_PI_2) - 1e-9).ceil().clamp(1.0, 64.0) as usize;
    let step = sweep / n as f64;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let (sin, cos) = rotation.sin_cos();
    let place = |p: Pt| pt(center.x + p.x * rx * cos - p.y * ry * sin, center.y + p.x * rx * sin + p.y * ry * cos);
    (0..n)
        .map(|i| {
            let (a, b) = (Pt::from_angle(start + step * i as f64), Pt::from_angle(start + step * (i + 1) as f64));
            Cubic::new(place(a), place(a + a.perp() * k), place(b - b.perp() * k), place(b))
        })
        .collect()
}

#[cfg(test)]
pub mod testing {
    /// A small generator with a fixed seed, so that each run tests the same shapes.
    pub struct Rng(pub u64);

    impl Rng {
        pub fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }

        pub fn range(&mut self, a: f64, b: f64) -> f64 {
            a + (b - a) * self.next()
        }

        pub fn index(&mut self, n: usize) -> usize {
            ((self.next() * n as f64) as usize).min(n - 1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::Rng;
    use super::*;

    fn random(r: &mut Rng) -> Cubic {
        let mut p = || pt(r.range(-50.0, 50.0), r.range(-50.0, 50.0));
        Cubic::new(p(), p(), p(), p())
    }

    #[test]
    fn matrices_compose_and_invert() {
        let m = Matrix::scale(2.0, 3.0).then(Matrix::rotate(30.0)).then(Matrix::translate(5.0, -7.0));
        let p = pt(3.0, 4.0);
        let q = Matrix::translate(5.0, -7.0).apply(Matrix::rotate(30.0).apply(Matrix::scale(2.0, 3.0).apply(p)));
        assert!(m.apply(p).dist(q) < 1e-12);
        assert!(m.inverse().unwrap().apply(q).dist(p) < 1e-12);
        assert!(Matrix::scale(0.0, 1.0).inverse().is_none());
        assert!((m.max_scale() - 3.0).abs() < 1e-12 && (m.mean_scale() - 6f64.sqrt()).abs() < 1e-12);
        assert_eq!(Matrix::rotate(90.0).apply(pt(1.0, 0.0)), pt(0.0, 1.0));
        assert!(Matrix::rotate(33.0).keeps_circles() && !m.keeps_circles());
        assert!(Matrix::new(0.0, 1.0, 1.0, 0.0, 0.0, 0.0).keeps_circles(), "a reflection keeps circles");
        assert_eq!(Matrix::rotate(90.0).about(pt(5.0, 5.0)).apply(pt(5.0, 5.0)), pt(5.0, 5.0));
    }

    #[test]
    fn parts_of_a_curve_stay_on_the_curve() {
        let mut r = Rng(11);
        for _ in 0..200 {
            let c = random(&mut r);
            let (a, b) = (r.next(), r.next());
            let s = c.sub(a, b);
            for i in 0..=4 {
                let t = i as f64 / 4.0;
                assert!(s.eval(t).dist(c.eval(a + (b - a) * t)) < 1e-11);
            }
            let (l, h) = c.split(a);
            assert!(l.eval(0.5).dist(c.eval(a * 0.5)) < 1e-11 && h.p0 == l.p3);
        }
    }

    #[test]
    fn bounds_are_exact() {
        let mut r = Rng(12);
        for _ in 0..200 {
            let c = random(&mut r);
            let b = c.bounds();
            let s = Bounds::of((0..=2000).map(|i| c.eval(i as f64 / 2000.0)));
            assert!(b.x0 <= s.x0 + 1e-12 && b.y0 <= s.y0 + 1e-12 && b.x1 >= s.x1 - 1e-12 && b.y1 >= s.y1 - 1e-12);
            assert!((b.w() - s.w()).abs() < 1e-3 && (b.h() - s.h()).abs() < 1e-3);
        }
    }

    #[test]
    fn length_area_and_distance_are_correct() {
        // Four arcs approximate a circle within 0.03 percent.
        let arcs = arc_cubics(pt(3.0, 4.0), 10.0, 10.0, 0.3, 0.7, std::f64::consts::TAU);
        assert_eq!(arcs.len(), 4);
        let length: f64 = arcs.iter().map(Cubic::len).sum();
        assert!((length - std::f64::consts::TAU * 10.0).abs() < 0.02, "{length}");
        let area: f64 = arcs.iter().map(Cubic::area).sum();
        assert!((area - std::f64::consts::PI * 100.0).abs() < 0.1, "{area}");
        let mut r = Rng(13);
        for _ in 0..100 {
            let c = random(&mut r);
            let lines: f64 = (0..4000).map(|i| c.eval(i as f64 / 4000.0).dist(c.eval((i + 1) as f64 / 4000.0))).sum();
            assert!((c.len() - lines).abs() < 1e-3 * lines.max(1.0));
            let s = r.next() * c.len();
            assert!((c.len_between(0.0, c.t_at_len(s)) - s).abs() < 1e-6);
        }
        assert_eq!(Cubic::line(pt(0.0, 0.0), pt(3.0, 4.0)).len(), 5.0);
    }

    #[test]
    fn the_nearest_point_is_the_nearest_of_many_samples() {
        let mut r = Rng(14);
        for _ in 0..300 {
            let c = random(&mut r);
            let p = pt(r.range(-60.0, 60.0), r.range(-60.0, 60.0));
            let (t, d) = c.nearest(p);
            let best = (0..=2000).map(|i| c.eval(i as f64 / 2000.0).dist(p)).fold(f64::MAX, f64::min);
            assert!((c.eval(t).dist(p) - d).abs() < 1e-12);
            assert!(d <= best + 1e-9 && d > best - 0.1, "{d} {best}");
        }
    }

    #[test]
    fn bernstein_roots_finds_all_simple_roots() {
        // (t - 0.2)(t - 0.5)(t - 0.9) in the Bernstein basis of degree 3.
        let f = |t: f64| (t - 0.2) * (t - 0.5) * (t - 0.9);
        let d = 0.2 * 0.5 + 0.2 * 0.9 + 0.5 * 0.9;
        let c = [f(0.0), f(0.0) + d / 3.0, f(1.0) - (0.8 * 0.5 + 0.8 * 0.1 + 0.5 * 0.1) / 3.0, f(1.0)];
        let mut roots = bernstein_roots(&c);
        roots.sort_by(f64::total_cmp);
        assert_eq!(roots.len(), 3, "{roots:?}");
        for (a, b) in roots.iter().zip([0.2, 0.5, 0.9]) {
            assert!((a - b).abs() < 1e-12, "{roots:?}");
        }
        assert!(bernstein_roots(&[1.0, 2.0, 1.0]).is_empty());
        assert!(bernstein_roots(&[f64::NAN, 1.0]).is_empty() && bernstein_roots(&[0.0, 0.0, 0.0]).is_empty());
        assert_eq!(bernstein_roots(&[0.0, 1.0]), vec![0.0]);
    }

    #[test]
    fn lines_and_directions_of_special_curves() {
        let line = Cubic::line(pt(1.0, 1.0), pt(9.0, 5.0));
        assert!(line.is_line());
        // Retracted handles make a straight line with an uneven speed.
        assert!(Cubic::new(pt(0.0, 0.0), pt(0.0, 0.0), pt(9.0, 0.0), pt(9.0, 0.0)).is_line());
        // Control points behind the ends make the curve turn back.
        assert!(!Cubic::new(pt(0.0, 0.0), pt(-5.0, 0.0), pt(12.0, 0.0), pt(9.0, 0.0)).is_line());
        let c = Cubic::new(pt(0.0, 0.0), pt(0.0, 0.0), pt(0.0, 9.0), pt(9.0, 9.0));
        assert_eq!(c.start_dir(), Some(pt(0.0, 1.0)));
        assert_eq!(c.end_dir(), Some(pt(1.0, 0.0)));
        assert_eq!(Cubic::default().start_dir(), None);
    }
}
