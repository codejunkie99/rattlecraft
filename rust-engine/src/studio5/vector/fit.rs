//! Fits smooth cubic curves to a list of points (Schneider, "An Algorithm for Automatically
//! Fitting Digitized Curves"). The freeform pen, image trace, selections and `simplify` use it.

use super::geom::{Cubic, Pt};

/// The largest number of steps that improve the parameters of the points.
const REFINE_STEPS: usize = 16;

/// Fits curves to an open polyline. The curves start at the first point and end at the last
/// point. Each point is within `tolerance` of the curves. `start` and `end` fix the direction
/// at the ends: both point away from the end into the curve. Without them the direction is the
/// one that fits best.
pub fn fit_open(points: &[Pt], tolerance: f64, start: Option<Pt>, end: Option<Pt>) -> Vec<Cubic> {
    let mut pts: Vec<Pt> = Vec::with_capacity(points.len());
    for &p in points {
        if p.is_finite() && pts.last() != Some(&p) {
            pts.push(p);
        }
    }
    if pts.len() < 2 {
        return Vec::new();
    }
    let tolerance = if tolerance.is_finite() { tolerance.max(1e-9) } else { 1.0 };
    // An explicit stack keeps the memory small for long inputs.
    let mut stack = vec![Run { a: 0, b: pts.len() - 1, t0: start.and_then(Pt::unit), t1: end.and_then(Pt::unit) }];
    let mut done: Vec<(Run, Cubic)> = Vec::new();
    while let Some(run) = stack.pop() {
        match fit_one(&pts[run.a..=run.b], run.t0, run.t1, tolerance) {
            Ok(c) => {
                let mut current = (run, c);
                // Two neighbours that came from different splits can often be one curve.
                while let Some(&(before, _)) = done.last() {
                    let both = Run { a: before.a, b: current.0.b, t0: before.t0, t1: current.0.t1 };
                    let Ok(c) = fit_one(&pts[both.a..=both.b], both.t0, both.t1, tolerance) else { break };
                    done.pop();
                    current = (both, c);
                }
                done.push(current);
            }
            Err(split) => {
                let m = run.a + split;
                let dir = center_direction(pts[m], |k| pts.get(m.checked_add_signed(k)?).copied(), tolerance);
                stack.push(Run { a: m, t0: Some(dir), ..run });
                stack.push(Run { b: m, t1: Some(-dir), ..run });
            }
        }
    }
    done.into_iter().map(|d| d.1).collect()
}

/// A part of the points with the directions at its ends.
#[derive(Clone, Copy)]
struct Run {
    a: usize,
    b: usize,
    t0: Option<Pt>,
    t1: Option<Pt>,
}

/// Fits curves to a closed polyline without corners. The first point does not repeat at the end.
pub fn fit_closed(points: &[Pt], tolerance: f64) -> Vec<Cubic> {
    let points: Vec<Pt> = points.iter().copied().filter(|p| p.is_finite()).collect();
    let n = points.len();
    if n < 3 {
        return Vec::new();
    }
    let mut loop_points = points.clone();
    loop_points.push(points[0]);
    // The curve is smooth at the start point, so both ends have the same direction there.
    let around = |k: isize| (k.unsigned_abs() <= n / 3).then(|| points[k.rem_euclid(n as isize) as usize]);
    let dir = center_direction(points[0], around, tolerance);
    fit_open(&loop_points, tolerance, Some(dir), Some(-dir))
}

/// Fits curves to a polyline with corners. `corners` are point indices in ascending order.
/// The curves are smooth everywhere else.
pub fn fit_with_corners(points: &[Pt], closed: bool, corners: &[usize], tolerance: f64) -> Vec<Cubic> {
    let n = points.len();
    let corners: Vec<usize> = corners.iter().copied().filter(|&c| c < n).collect();
    if !closed {
        let mut cuts = vec![0];
        cuts.extend(corners.iter().copied().filter(|&c| c > 0 && c + 1 < n));
        cuts.push(n.saturating_sub(1));
        return cuts.windows(2).flat_map(|w| fit_open(&points[w[0]..=w[1]], tolerance, None, None)).collect();
    }
    if corners.is_empty() {
        return fit_closed(points, tolerance);
    }
    let mut out = Vec::new();
    for (i, &a) in corners.iter().enumerate() {
        let b = corners[(i + 1) % corners.len()];
        let count = if b > a { b - a } else { b + n - a };
        let run: Vec<Pt> = (0..=count).map(|k| points[(a + k) % n]).collect();
        out.extend(fit_open(&run, tolerance, None, None));
    }
    out
}

/// Finds corners in a polyline: points where the direction changes by more than `angle_deg`
/// between the parts of length `reach` before and after the point.
pub fn find_corners(points: &[Pt], closed: bool, angle_deg: f64, reach: f64) -> Vec<usize> {
    let n = points.len();
    if n < 3 {
        return Vec::new();
    }
    let mut turn = vec![0.0f64; n];
    for i in 0..n {
        if !closed && (i == 0 || i == n - 1) {
            continue;
        }
        let walk = |forward: bool| {
            let mut last = points[i];
            for k in 1..n {
                let j = match (forward, closed) {
                    (true, true) => (i + k) % n,
                    (false, true) => (i + n - k % n) % n,
                    (true, false) if i + k < n => i + k,
                    (false, false) if k <= i => i - k,
                    _ => break,
                };
                last = points[j];
                if last.dist(points[i]) >= reach {
                    break;
                }
            }
            last
        };
        let (a, b) = (points[i] - walk(false), walk(true) - points[i]);
        turn[i] = a.cross(b).atan2(a.dot(b)).abs().to_degrees();
    }
    // A corner is the sharpest point in its neighbourhood.
    let mut order: Vec<usize> = (0..n).filter(|&i| turn[i] > angle_deg).collect();
    order.sort_by(|&a, &b| turn[b].total_cmp(&turn[a]).then(a.cmp(&b)));
    let mut out: Vec<usize> = Vec::new();
    for i in order {
        if out.iter().all(|&c| points[c].dist(points[i]) >= reach * 0.75) {
            out.push(i);
        }
    }
    out.sort_unstable();
    out
}

/// The direction of a polyline at the point `p`. `at(k)` gives the point `k` steps after `p`.
/// The centres of the points before and after `p` give a direction that noise changes little.
fn center_direction(p: Pt, at: impl Fn(isize) -> Option<Pt>, tolerance: f64) -> Pt {
    const MOST_POINTS: isize = 200;
    let side = |sign: isize, limit: f64| {
        let (mut sum, mut count, mut far) = (Pt::default(), 0.0, 0.0f64);
        for k in 1..=MOST_POINTS {
            let Some(q) = at(sign * k) else { break };
            let d = q.dist(p);
            if k > 1 && d > limit {
                break;
            }
            sum = sum + q;
            count += 1.0;
            far = far.max(d);
        }
        (if count > 0.0 { sum * (1.0 / count) } else { p }, far)
    };
    let reach = tolerance * 4.0;
    // Windows of the same size on both sides give no error on a circular arc.
    let limit = side(-1, reach).1.min(side(1, reach).1);
    let (a, b) = (side(-1, limit).0, side(1, limit).0);
    let (s0, s1) = (p.dist(a), b.dist(p));
    let parabola = match ((p - a).unit(), (b - p).unit()) {
        (Some(u), Some(v)) => (u * s1 + v * s0).unit(),
        (u, v) => u.or(v),
    };
    parabola.or_else(|| (b - a).unit()).or_else(|| (b - p).unit()).unwrap_or(super::geom::pt(1.0, 0.0))
}

/// Fits one curve. `Err` gives the index of the point with the largest distance.
fn fit_one(points: &[Pt], t0: Option<Pt>, t1: Option<Pt>, tolerance: f64) -> Result<Cubic, usize> {
    let n = points.len();
    let mut u = Vec::with_capacity(n);
    let mut length = 0.0;
    u.push(0.0);
    for w in points.windows(2) {
        length += w[0].dist(w[1]);
        u.push(length);
    }
    for v in &mut u {
        *v /= length;
    }
    let mut worst = n / 2;
    let mut previous = f64::INFINITY;
    for step in 0..=REFINE_STEPS {
        let c = least_squares(points, &u, t0, t1, length);
        let (error, index) = largest_error(points, &u, &c);
        if error <= tolerance {
            return Ok(c);
        }
        worst = index;
        // Continue only when the present rate of progress reaches the tolerance in time.
        let left = (REFINE_STEPS - step) as i32;
        if error >= previous || (step > 0 && error * (error / previous).powi(left) > tolerance) {
            break;
        }
        previous = error;
        for (v, &p) in u.iter_mut().zip(points) {
            *v = improve(&c, p, *v);
        }
        if u.windows(2).any(|w| w[0] > w[1]) {
            break;
        }
    }
    Err(worst.clamp(1, n.saturating_sub(2).max(1)))
}

/// Fits one curve to all points, also when no curve is close to them. `u` is the first guess
/// for the parameter of each point. The result is the best curve of all steps.
pub fn fit_single(points: &[Pt], mut u: Vec<f64>, start: Option<Pt>, end: Option<Pt>) -> Option<Cubic> {
    let length: f64 = points.windows(2).map(|w| w[0].dist(w[1])).sum();
    if points.len() < 2 || u.len() != points.len() || !(length > 0.0 && length.is_finite()) {
        return None;
    }
    let (t0, t1) = (start.and_then(Pt::unit), end.and_then(Pt::unit));
    let mut best: Option<(f64, Cubic)> = None;
    for _ in 0..=REFINE_STEPS {
        let c = least_squares(points, &u, t0, t1, length);
        let error = largest_error(points, &u, &c).0;
        if best.is_none_or(|b| error < b.0) {
            best = Some((error, c));
        }
        for (v, &p) in u.iter_mut().zip(points) {
            *v = improve(&c, p, *v);
        }
        if u.windows(2).any(|w| w[0] > w[1]) {
            break;
        }
    }
    best.map(|b| b.1)
}

/// The curve with the smallest sum of squared distances. A handle with a direction has one
/// unknown length. A free handle has two unknowns, one for each axis.
fn least_squares(points: &[Pt], u: &[f64], t0: Option<Pt>, t1: Option<Pt>, length: f64) -> Cubic {
    let n = points.len();
    let (first, last) = (points[0], points[n - 1]);
    let third = length / 3.0;
    let guess = [t0.or_else(|| (points[1] - first).unit()), t1.or_else(|| (points[n - 2] - last).unit())].map(|d| d.unwrap_or_default() * third);
    let make = |a: Pt, b: Pt| Cubic::new(first, first + a, last + b, last);
    if n == 2 {
        return make(guess[0], guess[1]);
    }
    let (mut s, mut v) = ([[0.0f64; 2]; 2], [Pt::default(); 2]);
    for (&p, &t) in points.iter().zip(u) {
        let r = 1.0 - t;
        let b = [3.0 * t * r * r, 3.0 * t * t * r];
        let d = p - first * (r * r * r + b[0]) - last * (b[1] + t * t * t);
        for i in 0..2 {
            v[i] = v[i] + d * b[i];
            for k in 0..2 {
                s[i][k] += b[i] * b[k];
            }
        }
    }
    let axes = [super::geom::pt(1.0, 0.0), super::geom::pt(0.0, 1.0)];
    let mut unknown: Vec<(usize, Pt)> = Vec::with_capacity(4);
    for (i, dir) in [t0, t1].into_iter().enumerate() {
        match dir {
            Some(d) => unknown.push((i, d)),
            None => unknown.extend(axes.map(|a| (i, a))),
        }
    }
    // A very small pull to a safe curve gives one solution also for three points.
    let pull = (s[0][0] + s[1][1]) * 1e-7 + 1e-30;
    let m = unknown.len();
    let mut a = [[0.0f64; 5]; 4];
    for (row, &(i, d)) in unknown.iter().enumerate() {
        for (col, &(k, e)) in unknown.iter().enumerate() {
            a[row][col] = s[i][k] * d.dot(e);
        }
        a[row][row] += pull;
        a[row][4] = v[i].dot(d) + pull * guess[i].dot(d);
    }
    let Some(x) = solve(&mut a, m) else { return make(guess[0], guess[1]) };
    let mut handle = [Pt::default(); 2];
    for (&(i, d), &l) in unknown.iter().zip(&x) {
        handle[i] = handle[i] + d * l;
    }
    let valid = |h: Pt, dir: Option<Pt>| {
        let l = dir.map_or(h.len(), |d| h.dot(d));
        l.is_finite() && l < length * 3.0 && (dir.is_none() || l > length * 1e-4)
    };
    if valid(handle[0], t0) && valid(handle[1], t1) { make(handle[0], handle[1]) } else { make(guess[0], guess[1]) }
}

/// Gauss elimination for up to four equations. Column 4 is the right side.
fn solve(a: &mut [[f64; 5]; 4], m: usize) -> Option<[f64; 4]> {
    for col in 0..m {
        let pivot = (col..m).max_by(|&i, &k| a[i][col].abs().total_cmp(&a[k][col].abs()))?;
        a.swap(col, pivot);
        if a[col][col].abs() < 1e-300 {
            return None;
        }
        for row in col + 1..m {
            let f = a[row][col] / a[col][col];
            for k in col..5 {
                a[row][k] -= f * a[col][k];
            }
        }
    }
    let mut x = [0.0; 4];
    for row in (0..m).rev() {
        let sum: f64 = (row + 1..m).map(|k| a[row][k] * x[k]).sum();
        x[row] = (a[row][4] - sum) / a[row][row];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

fn largest_error(points: &[Pt], u: &[f64], c: &Cubic) -> (f64, usize) {
    let mut worst = (0.0, points.len() / 2);
    for (i, (&p, &t)) in points.iter().zip(u).enumerate().skip(1).take(points.len() - 2) {
        let d = c.eval(t).dist(p);
        if d > worst.0 {
            worst = (d, i);
        }
    }
    worst
}

/// One Newton step to the parameter of the nearest point.
fn improve(c: &Cubic, p: Pt, t: f64) -> f64 {
    let (d, d1, d2) = (c.eval(t) - p, c.d1(t), c.d2(t));
    let slope = d1.dot(d1) + d.dot(d2);
    if slope.abs() < 1e-300 {
        return t;
    }
    let next = t - d.dot(d1) / slope;
    if next.is_finite() { next.clamp(0.0, 1.0) } else { t }
}

#[cfg(test)]
mod tests {
    use super::super::geom::{arc_cubics, pt, testing::Rng};
    use super::*;

    fn distance(curves: &[Cubic], p: Pt) -> f64 {
        curves.iter().map(|c| c.nearest(p).1).fold(f64::MAX, f64::min)
    }

    #[test]
    fn a_circle_needs_few_curves_and_stays_smooth() {
        let points: Vec<Pt> = (0..400).map(|i| pt(200.0, 200.0) + Pt::from_angle(i as f64 / 400.0 * std::f64::consts::TAU) * 100.0).collect();
        let curves = fit_closed(&points, 0.25);
        assert!((3..=8).contains(&curves.len()), "{} curves", curves.len());
        for &p in &points {
            assert!(distance(&curves, p) <= 0.25 + 1e-9);
        }
        for i in 0..curves.len() {
            let (a, b) = (curves[i], curves[(i + 1) % curves.len()]);
            assert_eq!(a.p3, b.p0);
            assert!(a.end_dir().unwrap().dot(b.start_dir().unwrap()) > 0.9999);
        }
    }

    #[test]
    fn samples_of_one_curve_give_one_curve() {
        let c = Cubic::new(pt(10.0, 80.0), pt(40.0, -20.0), pt(90.0, 10.0), pt(120.0, 100.0));
        let points: Vec<Pt> = (0..=100).map(|i| c.eval(i as f64 / 100.0)).collect();
        let fitted = fit_open(&points, 0.5, None, None);
        assert_eq!(fitted.len(), 1);
        assert_eq!((fitted[0].p0, fitted[0].p3), (c.p0, c.p3));
    }

    #[test]
    fn noise_below_the_tolerance_disappears() {
        let mut r = Rng(3);
        let arc = arc_cubics(pt(0.0, 0.0), 80.0, 50.0, 0.4, 0.0, 3.0);
        let points: Vec<Pt> = (0..=300)
            .map(|i| {
                let t = i as f64 / 100.0;
                let k = (t as usize).min(arc.len() - 1);
                arc[k].eval((t - k as f64).min(1.0)) + pt(r.range(-0.5, 0.5), r.range(-0.5, 0.5))
            })
            .collect();
        let fitted = fit_open(&points, 1.5, None, None);
        assert!(fitted.len() <= 4, "{} curves", fitted.len());
        assert!(points.iter().all(|&p| distance(&fitted, p) <= 1.5 + 1e-9));
    }

    #[test]
    fn corners_stay_sharp() {
        let mut points = Vec::new();
        for (a, b) in [((0.0, 0.0), (60.0, 0.0)), ((60.0, 0.0), (60.0, 40.0)), ((60.0, 40.0), (0.0, 40.0)), ((0.0, 40.0), (0.0, 0.0))] {
            points.extend((0..20).map(|i| pt(a.0, a.1).lerp(pt(b.0, b.1), i as f64 / 20.0)));
        }
        let corners = find_corners(&points, true, 45.0, 5.0);
        assert_eq!(corners, vec![0, 20, 40, 60]);
        let curves = fit_with_corners(&points, true, &corners, 0.5);
        assert_eq!(curves.len(), 4);
        assert!(curves.iter().all(|c| c.flatness() < 1e-6));
    }

    #[test]
    fn unusual_input_gives_no_panic() {
        assert!(fit_open(&[], 1.0, None, None).is_empty());
        assert!(fit_open(&[pt(1.0, 1.0); 5], 1.0, None, None).is_empty());
        assert!(fit_closed(&[pt(1.0, 1.0); 5], 1.0).is_empty());
        let mut r = Rng(9);
        for n in 2..40 {
            let points: Vec<Pt> = (0..n).map(|_| pt(r.range(0.0, 9.0), r.range(0.0, 9.0))).collect();
            for tolerance in [0.0, 1e-3, 1.0, f64::NAN] {
                let c = fit_open(&points, tolerance, None, None);
                assert!(!c.is_empty() && c.iter().all(Cubic::is_finite));
                assert!(c.windows(2).all(|w| w[0].p3 == w[1].p0));
            }
        }
        assert_eq!(fit_open(&[pt(f64::NAN, 0.0), pt(0.0, 0.0), pt(9.0, 0.0)], 1.0, None, None).len(), 1);
    }
}
