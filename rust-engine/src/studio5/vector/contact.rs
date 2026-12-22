//! Common points of two curve pieces.
//!
//! A piece only rises or only falls, and it has no inflection. In a frame that is turned by 45
//! degrees such a piece is a function v(u) with a slope between -1 and 1. This makes the search
//! stable for all directions, also for vertical tangents and cusps:
//! - Two pieces of the same type are two functions of u. Their difference has a sign, and the
//!   convex form of the pieces gives limits for the difference in each interval.
//! - A rising and a falling piece have at most one common point.

use super::geom::{Cubic, Pt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slope {
    Rising,
    Falling,
    /// A horizontal or vertical line. It is a function in both frames.
    Axis,
}

impl Slope {
    pub fn of(c: &Cubic) -> Slope {
        let d = c.p3 - c.p0;
        if c.is_line() && (d.x == 0.0 || d.y == 0.0) {
            Slope::Axis
        } else if (d.x >= 0.0) == (d.y >= 0.0) {
            Slope::Rising
        } else {
            Slope::Falling
        }
    }

    fn frame(self) -> f64 {
        if self == Slope::Falling { -1.0 } else { 1.0 }
    }
}

/// A piece as the function v(u). The parameter `t` of a graph runs in the direction of u.
pub struct Graph {
    u: [f64; 4],
    v: [f64; 4],
    frame: f64,
    line: bool,
    flipped: bool,
    /// Positive for a convex function, negative for a concave function.
    bend: f64,
}

fn eval(c: &[f64; 4], t: f64) -> f64 {
    let s = 1.0 - t;
    c[0] * (s * s * s) + 3.0 * t * s * (c[1] * s + c[2] * t) + c[3] * (t * t * t)
}

/// The first derivative divided by 3.
fn slope(c: &[f64; 4], t: f64) -> f64 {
    let s = 1.0 - t;
    (c[1] - c[0]) * (s * s) + (c[2] - c[1]) * (2.0 * s * t) + (c[3] - c[2]) * (t * t)
}

/// Solves c(t) = value for a function that crosses the value one time between its ends.
pub fn solve_monotone(c: &[f64; 4], value: f64) -> f64 {
    let up = c[3] >= c[0];
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    let mut t = ((value - c[0]) / (c[3] - c[0])).clamp(0.0, 1.0);
    if t.is_nan() {
        return 0.5;
    }
    for _ in 0..80 {
        let f = eval(c, t) - value;
        if f == 0.0 {
            break;
        }
        if (f > 0.0) == up {
            hi = t
        } else {
            lo = t
        }
        let mut next = t - f / (3.0 * slope(c, t));
        if !(next > lo && next < hi) {
            next = (lo + hi) * 0.5;
        }
        let step = (next - t).abs();
        t = next;
        if step <= 2.5e-16 || hi - lo <= 2.5e-16 {
            break;
        }
    }
    t
}

impl Graph {
    /// `swapped` gives the function u(v) for a piece of the other type.
    fn with_frame(c: &Cubic, line: bool, frame: f64, swapped: bool) -> Graph {
        let mut p = c.points().map(|p| {
            let (u, v) = (p.x + frame * p.y, p.y - frame * p.x);
            if swapped { (v, u) } else { (u, v) }
        });
        let flipped = p[3].0 < p[0].0;
        if flipped {
            p.reverse();
        }
        let mut g = Graph { u: p.map(|q| q.0), v: p.map(|q| q.1), frame, line, flipped, bend: 0.0 };
        if !line {
            let (u, v) = (eval(&g.u, 0.5), eval(&g.v, 0.5));
            let chord = g.v[0] + (g.v[3] - g.v[0]) * (u - g.u[0]) / (g.u[3] - g.u[0]);
            g.bend = if v < chord { 1.0 } else { -1.0 };
        }
        g
    }

    pub fn new(c: &Cubic, line: bool, slope: Slope) -> Graph {
        Self::with_frame(c, line, slope.frame(), false)
    }

    /// The parameter on the piece for a parameter on the graph.
    fn own(&self, t: f64) -> f64 {
        if self.flipped { 1.0 - t } else { t }
    }

    fn t_at(&self, u: f64) -> f64 {
        if u <= self.u[0] {
            0.0
        } else if u >= self.u[3] {
            1.0
        } else if self.line {
            (u - self.u[0]) / (self.u[3] - self.u[0])
        } else {
            solve_monotone(&self.u, u)
        }
    }

    /// The value and the slope at `t`.
    fn at(&self, t: f64) -> (f64, f64) {
        if self.line {
            let k = (self.v[3] - self.v[0]) / (self.u[3] - self.u[0]);
            return (self.v[0] + (self.v[3] - self.v[0]) * t, if k.is_finite() { k.clamp(-1.0, 1.0) } else { 0.0 });
        }
        let (mut du, mut dv) = (slope(&self.u, t), slope(&self.v, t));
        let size = self.u[3] - self.u[0];
        if du.abs() <= size * 1e-9 {
            // The speed is zero at a cusp or at a handle without length. The second derivative
            // has the direction there.
            let second = |c: &[f64; 4]| (c[2] - 2.0 * c[1] + c[0]) * (1.0 - t) + (c[3] - 2.0 * c[2] + c[1]) * t;
            (du, dv) = (second(&self.u), second(&self.v));
            if du.abs() <= size * 1e-9 {
                (du, dv) = (size, self.v[3] - self.v[0]);
            }
        }
        let k = dv / du;
        (eval(&self.v, t), if k.is_finite() { k.clamp(-1.0, 1.0) } else { 0.0 })
    }

    /// The parameter on the piece where it passes the point `p` at a distance of at most
    /// `tolerance`. The ends of the piece do not count.
    pub fn passes(&self, p: Pt, tolerance: f64) -> Option<f64> {
        let (u, v) = (p.x + self.frame * p.y, p.y - self.frame * p.x);
        if u <= self.u[0] || u >= self.u[3] {
            return None;
        }
        let t = self.t_at(u);
        let gap = eval(&self.v, t) - v;
        (gap.abs() <= tolerance * std::f64::consts::SQRT_2).then(|| self.own(t))
    }
}

#[derive(Debug, PartialEq)]
pub enum Contact {
    /// The parameters of each common point on both pieces.
    Points(Vec<(f64, f64)>),
    /// The pieces are the same curve, within the tolerance, wherever both exist.
    Same,
}

struct Sample {
    u: f64,
    ta: f64,
    tb: f64,
    /// Value and slope of both functions.
    a: (f64, f64),
    b: (f64, f64),
}

impl Sample {
    fn gap(&self) -> f64 {
        self.a.0 - self.b.0
    }
}

/// Finds the points where two pieces cross. `tolerance` is the distance below which pieces are
/// the same. `noise` is the size of the rounding errors.
pub fn contact(a: (&Cubic, bool, Slope), b: (&Cubic, bool, Slope), tolerance: f64, noise: f64) -> Contact {
    let kind = if a.2 == Slope::Axis { b.2 } else { a.2 };
    if b.2 != Slope::Axis && kind != b.2 {
        return Contact::Points(opposite(a, b).into_iter().collect());
    }
    let (a, b) = (Graph::new(a.0, a.1, kind), Graph::new(b.0, b.1, kind));
    let (lo, hi) = (a.u[0].max(b.u[0]), a.u[3].min(b.u[3]));
    if hi - lo <= noise {
        return Contact::Points(Vec::new());
    }
    let sample = |u: f64| {
        let (ta, tb) = (a.t_at(u), b.t_at(u));
        Sample { u, ta, tb, a: a.at(ta), b: b.at(tb) }
    };
    // Two different cubics have at most nine common points. Ten samples without a gap mean
    // that the pieces are the same.
    if (0..10).all(|k| {
        let s = sample(lo + (hi - lo) * k as f64 / 9.0);
        s.gap().abs() <= tolerance * 0.5
    }) {
        return Contact::Same;
    }
    let mut found: Vec<(f64, f64)> = Vec::new();
    // The last known sign of the gap, with its position. A sign inside the noise is not known.
    let mut last: Option<(bool, f64)> = None;
    let sign = |g: f64| {
        if g > noise {
            Some(true)
        } else if g < -noise {
            Some(false)
        } else {
            None
        }
    };
    let mut stack = vec![(sample(lo), sample(hi))];
    let mut budget = 20_000;
    while let Some((p, q)) = stack.pop() {
        let w = q.u - p.u;
        let (gp, gq) = (p.gap(), q.gap());
        // The largest distance between a function and its chord, from the slopes at the ends.
        let sag = |v0: (f64, f64), v1: (f64, f64), bend: f64| {
            let chord = (v1.0 - v0.0) / w;
            let turn = v1.1 - v0.1;
            if bend == 0.0 || turn.abs() < 1e-15 {
                return 0.0;
            }
            -bend * ((chord - v0.1) * (v1.1 - chord) / turn.abs() * w).abs().min(turn.abs() * w)
        };
        let (sa, sb) = (sag(p.a, q.a, a.bend), sag(p.b, q.b, b.bend));
        let low = gp.min(gq) + sa.min(0.0) - sb.max(0.0);
        let high = gp.max(gq) + sa.max(0.0) - sb.min(0.0);
        let mut mark = |s: bool, from: f64, to: f64| {
            if let Some((l, at)) = last {
                if l != s {
                    let m = sample((at + from) * 0.5);
                    found.push((a.own(m.ta), b.own(m.tb)));
                }
            }
            last = Some((s, to));
        };
        if low > noise {
            mark(true, p.u, q.u);
            continue;
        }
        if high < -noise {
            mark(false, p.u, q.u);
            continue;
        }
        if low >= -noise && high <= noise {
            continue;
        }
        let one_direction = {
            let (a0, a1) = (p.a.1.min(q.a.1), p.a.1.max(q.a.1));
            let (b0, b1) = (p.b.1.min(q.b.1), p.b.1.max(q.b.1));
            a0 > b1 || b0 > a1
        };
        budget -= 1;
        if one_direction || w <= noise || budget <= 0 {
            match (sign(gp), sign(gq)) {
                (Some(x), Some(y)) if x != y => {
                    mark(x, p.u, p.u);
                    let m = refine(&p, &q, &sample);
                    found.push((a.own(m.ta), b.own(m.tb)));
                    last = Some((y, q.u));
                }
                (Some(x), Some(_)) => mark(x, p.u, q.u),
                (Some(x), None) => mark(x, p.u, p.u),
                (None, Some(y)) => mark(y, p.u, q.u),
                (None, None) => {}
            }
            continue;
        }
        let m = sample(p.u + w * 0.5);
        let m2 = Sample { ..m };
        stack.push((m, q));
        stack.push((p, m2));
    }
    Contact::Points(found)
}

/// The point where the gap is zero, between two samples with different signs.
fn refine(p: &Sample, q: &Sample, sample: &dyn Fn(f64) -> Sample) -> Sample {
    let (mut lo, mut hi) = (p.u, q.u);
    let up = q.gap() > p.gap();
    let (gp, gq) = (p.gap(), q.gap());
    let mut u = lo + (hi - lo) * (gp / (gp - gq)).clamp(0.0, 1.0);
    let mut s = sample(u);
    for _ in 0..80 {
        let g = s.gap();
        if g == 0.0 {
            break;
        }
        if (g > 0.0) == up {
            hi = u
        } else {
            lo = u
        }
        let mut next = u - g / (s.a.1 - s.b.1);
        if !(next > lo && next < hi) {
            next = (lo + hi) * 0.5;
        }
        let step = (next - u).abs();
        u = next;
        s = sample(u);
        if step <= (lo.abs() + hi.abs()) * 1e-16 {
            break;
        }
    }
    s
}

/// The common point of a rising and a falling piece.
fn opposite(a: (&Cubic, bool, Slope), b: (&Cubic, bool, Slope)) -> Option<(f64, f64)> {
    let frame = a.2.frame();
    // In the frame of `a`: v = a(u) and u = b(v). The function u - b(a(u)) never decreases.
    let (ga, gb) = (Graph::with_frame(a.0, a.1, frame, false), Graph::with_frame(b.0, b.1, frame, true));
    let least = gb.v.iter().copied().fold(f64::INFINITY, f64::min);
    let most = gb.v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let (mut lo, mut hi) = (ga.u[0].max(least), ga.u[3].min(most));
    if lo > hi {
        return None;
    }
    let value = |u: f64| {
        let ta = ga.t_at(u);
        let (v, sa) = ga.at(ta);
        let tb = gb.t_at(v);
        let (w, sb) = gb.at(tb);
        (u - w, 1.0 - sa * sb, ta, tb, v)
    };
    if value(lo).0 > 0.0 || value(hi).0 < 0.0 {
        return None;
    }
    let mut u = (lo + hi) * 0.5;
    let mut s = value(u);
    for _ in 0..90 {
        if s.0 == 0.0 {
            break;
        }
        if s.0 > 0.0 {
            hi = u
        } else {
            lo = u
        }
        let mut next = u - s.0 / s.1;
        if !(next > lo && next < hi) {
            next = (lo + hi) * 0.5;
        }
        let step = (next - u).abs();
        u = next;
        s = value(u);
        if step <= (lo.abs() + hi.abs()) * 1e-16 {
            break;
        }
    }
    let inside = s.4 >= gb.u[0] && s.4 <= gb.u[3];
    inside.then(|| (ga.own(s.2), gb.own(s.3)))
}

#[cfg(test)]
mod tests {
    use super::super::geom::{pt, testing::Rng};
    use super::*;

    fn points(a: &Cubic, b: &Cubic) -> Vec<(f64, f64)> {
        match contact((a, a.is_line(), Slope::of(a)), (b, b.is_line(), Slope::of(b)), 1e-7, 1e-12) {
            Contact::Points(p) => p,
            Contact::Same => panic!("the pieces are the same"),
        }
    }

    #[test]
    fn lines_in_all_directions_cross_at_the_correct_point() {
        let c = pt(3.0, 4.0);
        for i in 0..12 {
            for j in 0..12 {
                if i == j {
                    continue;
                }
                let (d, e) = (Pt::from_angle(i as f64 * 0.2618), Pt::from_angle(j as f64 * 0.2618));
                let (d, e) = if i == 0 { (pt(1.0, 0.0), e) } else { (d, e) };
                let a = Cubic::line(c - d * 2.0, c + d * 3.0);
                let b = Cubic::line(c + e * 5.0, c - e);
                let p = points(&a, &b);
                assert_eq!(p.len(), 1, "{i} {j}");
                assert!(a.eval(p[0].0).dist(c) < 1e-12 && b.eval(p[0].1).dist(c) < 1e-12);
            }
        }
        // Parallel lines have no common point. The same line on another range is the same.
        assert!(points(&Cubic::line(pt(0.0, 0.0), pt(9.0, 3.0)), &Cubic::line(pt(0.0, 1.0), pt(9.0, 4.0))).is_empty());
        let (a, b) = (Cubic::line(pt(0.0, 0.0), pt(9.0, 3.0)), Cubic::line(pt(12.0, 4.0), pt(3.0, 1.0)));
        assert_eq!(contact((&a, true, Slope::of(&a)), (&b, true, Slope::of(&b)), 1e-7, 1e-12), Contact::Same);
    }

    /// Cuts a random curve into pieces that this module accepts.
    fn pieces(c: &Cubic) -> Vec<Cubic> {
        let mut t: Vec<f64> = c.extrema().into_iter().chain(c.inflections()).collect();
        t.extend([0.0, 1.0]);
        t.sort_by(f64::total_cmp);
        t.windows(2).filter(|w| w[1] - w[0] > 1e-9).map(|w| c.sub(w[0], w[1])).collect()
    }

    #[test]
    fn crossings_agree_with_dense_polylines() {
        let mut r = Rng(1234);
        let mut total = 0;
        for _ in 0..400 {
            let mut q = || pt(r.range(0.0, 100.0), r.range(0.0, 100.0));
            let (a, b) = (Cubic::new(q(), q(), q(), q()), Cubic::new(q(), q(), q(), q()));
            let mut found = Vec::new();
            for x in pieces(&a) {
                for y in pieces(&b) {
                    for (s, t) in points(&x, &y) {
                        assert!(x.eval(s).dist(y.eval(t)) < 1e-10);
                        found.push(x.eval(s));
                    }
                }
            }
            // Count the crossings of two polylines with 600 lines each.
            const N: usize = 600;
            let poly = |c: &Cubic| (0..=N).map(|i| c.eval(i as f64 / N as f64)).collect::<Vec<_>>();
            let (pa, pb) = (poly(&a), poly(&b));
            let mut count = 0;
            for i in 0..N {
                let (p, d) = (pa[i], pa[i + 1] - pa[i]);
                for j in 0..N {
                    let (q, e) = (pb[j], pb[j + 1] - pb[j]);
                    let k = d.cross(e);
                    if k.abs() < 1e-12 {
                        continue;
                    }
                    let (s, t) = ((q - p).cross(e) / k, (q - p).cross(d) / k);
                    if (0.0..1.0).contains(&s) && (0.0..1.0).contains(&t) {
                        count += 1;
                        let x = p + d * s;
                        assert!(found.iter().any(|f| f.dist(x) < 0.4), "a crossing at {x:?} is missing");
                    }
                }
            }
            assert!(found.len() >= count, "{} < {count}", found.len());
            assert!(found.len() <= count + 2, "{} > {count}", found.len());
            total += count;
        }
        assert!(total > 250, "{total}");
    }

    #[test]
    fn tangent_curves_have_no_false_crossings() {
        // A horizontal tangent line touches the top of a circle.
        let arcs = super::super::geom::arc_cubics(pt(0.0, 0.0), 50.0, 50.0, 0.0, 0.0, std::f64::consts::TAU);
        let line = Cubic::line(pt(-80.0, 50.0), pt(80.0, 50.0));
        for c in &arcs {
            assert!(points(c, &line).len() <= 1);
        }
        // The same line 1e-6 lower crosses two times.
        let line = Cubic::line(pt(-80.0, 50.0 - 1e-6), pt(80.0, 50.0 - 1e-6));
        assert_eq!(arcs.iter().map(|c| points(c, &line).len()).sum::<usize>(), 2);
    }

    #[test]
    fn parts_of_one_curve_are_the_same() {
        let c = Cubic::new(pt(0.0, 0.0), pt(30.0, 5.0), pt(50.0, 30.0), pt(60.0, 70.0));
        let (a, b) = (c.sub(0.0, 0.7), c.sub(1.0, 0.2));
        let same = contact((&a, false, Slope::of(&a)), (&b, false, Slope::of(&b)), 1e-7, 1e-12);
        assert_eq!(same, Contact::Same);
        let moved = b.map(|p| p + pt(0.0, 1e-3));
        assert!(points(&a, &moved).is_empty());
    }
}
