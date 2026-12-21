//! Tone curves: a spline through points, or 256 values from the pencil tool.
//!
//! The model uses the range 0..255 on both axes, as the curve editor shows it. The prepared
//! [`Spline`] uses 0..1 and has no steps between the 256 positions, so it is exact enough for
//! 16-bit and 32-bit pixels.

use serde::{Deserialize, Serialize};

/// The curve editor stops at this number of points.
pub const MAX_POINTS: usize = 16;
/// Photoshop files can contain more points than the editor permits.
const MAX_FILE_POINTS: usize = 19;
/// The smallest distance between two points in the editor, in input levels.
pub const MIN_DISTANCE: f32 = 1.0;

/// The shape of the curve between two points.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Interpolation {
    /// Natural cubic spline: smooth, and it can go above or below the points.
    #[default]
    Natural,
    /// Fritsch-Carlson spline: it never goes above or below the two neighbor points.
    Monotone,
}

/// One tone curve.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Curve {
    /// Input and output of 2 or more points, in ascending order of the input. Outside the
    /// first and the last point the curve is flat.
    pub points: Vec<[f32; 2]>,
    /// The output of the 256 input levels. When it is present, the curve ignores `points`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pencil: Option<Vec<f32>>,
}

impl Default for Curve {
    fn default() -> Self {
        Self { points: vec![[0.0, 0.0], [255.0, 255.0]], pencil: None }
    }
}

/// The part of a curve under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CurveHit {
    /// The point with this index.
    Point(usize),
    /// The line of the curve. A click adds a point at this input and output.
    Line([f32; 2]),
}

impl Curve {
    pub fn from_points(points: &[(f32, f32)]) -> Self {
        Self { points: points.iter().map(|&(x, y)| [x, y]).collect(), pencil: None }
    }

    /// True if the output is equal to the input for all values from 0 to 1.
    pub fn is_neutral(&self) -> bool {
        match &self.pencil {
            Some(p) => p.iter().enumerate().all(|(i, &v)| v == i as f32),
            None => {
                self.points.iter().all(|p| p[0] == p[1])
                    && self.points.first().is_some_and(|p| p[0] <= 0.0)
                    && self.points.last().is_some_and(|p| p[0] >= 255.0)
            }
        }
    }

    /// Sorts the points, and gives an error for data that is not a curve.
    pub fn validate(&mut self) -> Result<(), String> {
        let ok = |v: &f32| (0.0..=255.0).contains(v);
        if let Some(p) = &self.pencil {
            if p.len() != 256 {
                return Err(format!("A pencil curve must have 256 values, not {}", p.len()));
            }
            if !p.iter().all(ok) {
                return Err("The values of a pencil curve must be between 0 and 255".into());
            }
        }
        let n = self.points.len();
        if !(2..=MAX_FILE_POINTS).contains(&n) {
            return Err(format!("A curve must have 2 to {MAX_POINTS} points, not {n}"));
        }
        if !self.points.iter().flatten().all(ok) {
            return Err("The points of a curve must be between 0 and 255".into());
        }
        self.points.sort_by(|a, b| a[0].total_cmp(&b[0]));
        if self.points.windows(2).any(|w| w[1][0] - w[0][0] < 0.01) {
            return Err("Two points of a curve have the same input value".into());
        }
        Ok(())
    }

    // --- Functions for a curve editor ------------------------------------------------

    /// The output (0..255) for each of the 256 input levels.
    pub fn sample(&self, interpolation: Interpolation) -> Vec<f32> {
        let s = Spline::new(self, interpolation);
        (0..256).map(|i| s.eval(i as f32 / 255.0) * 255.0).collect()
    }

    /// The output (0..255) for one input (0..255).
    pub fn eval(&self, input: f32, interpolation: Interpolation) -> f32 {
        Spline::new(self, interpolation).eval(input / 255.0) * 255.0
    }

    /// Finds the point or the line at the position (`x`, `y`). All values are in levels.
    /// The nearest point wins over the line.
    pub fn hit_test(&self, x: f32, y: f32, radius: f32, interpolation: Interpolation) -> Option<CurveHit> {
        let r2 = radius * radius;
        if self.pencil.is_none() {
            let near = |p: &[f32; 2]| (p[0] - x).powi(2) + (p[1] - y).powi(2);
            let best = (0..self.points.len()).min_by(|&a, &b| near(&self.points[a]).total_cmp(&near(&self.points[b])));
            if let Some(i) = best.filter(|&i| near(&self.points[i]) <= r2) {
                return Some(CurveHit::Point(i));
            }
        }
        // The curve can be steep, so the test uses the distance to the line and not only the
        // difference of the outputs at `x`.
        let s = Spline::new(self, interpolation);
        let at = |i: i32| [x + radius * i as f32 / 16.0, s.eval((x + radius * i as f32 / 16.0) / 255.0) * 255.0];
        let hit = (-16..16).any(|i| {
            let (a, b) = (at(i), at(i + 1));
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let t = (((x - a[0]) * dx + (y - a[1]) * dy) / (dx * dx + dy * dy).max(1e-9)).clamp(0.0, 1.0);
            (a[0] + dx * t - x).powi(2) + (a[1] + dy * t - y).powi(2) <= r2
        });
        (hit && (0.0..=255.0).contains(&x)).then(|| CurveHit::Line([x, at(0)[1]]))
    }

    /// Adds a point and returns its index. `None` means that the curve is full, that a point
    /// is too near, or that the curve comes from the pencil.
    pub fn insert_point(&mut self, x: f32, y: f32) -> Option<usize> {
        if self.pencil.is_some() || self.points.len() >= MAX_POINTS || !x.is_finite() || !y.is_finite() {
            return None;
        }
        let (x, y) = (x.clamp(0.0, 255.0), y.clamp(0.0, 255.0));
        if self.points.iter().any(|p| (p[0] - x).abs() < MIN_DISTANCE) {
            return None;
        }
        let i = self.points.partition_point(|p| p[0] < x);
        self.points.insert(i, [x, y]);
        Some(i)
    }

    /// Moves a point. It stops before its neighbor points. Returns the new position.
    pub fn move_point(&mut self, index: usize, x: f32, y: f32) -> Option<[f32; 2]> {
        if index >= self.points.len() || !x.is_finite() || !y.is_finite() {
            return None;
        }
        let low = if index == 0 { 0.0 } else { self.points[index - 1][0] + MIN_DISTANCE };
        let high = self.points.get(index + 1).map_or(255.0, |p| p[0] - MIN_DISTANCE);
        let p = [x.min(high).max(low), y.clamp(0.0, 255.0)];
        if low <= high {
            self.points[index] = p;
        }
        Some(self.points[index])
    }

    /// Removes a point. A curve keeps at least two points.
    pub fn remove_point(&mut self, index: usize) -> bool {
        let ok = index < self.points.len() && self.points.len() > 2;
        if ok {
            self.points.remove(index);
        }
        ok
    }

    /// Changes the curve to 256 pencil values with the same shape.
    pub fn to_pencil(&mut self, interpolation: Interpolation) {
        if self.pencil.is_none() {
            self.pencil = Some(self.sample(interpolation));
        }
    }

    /// Draws a straight line with the pencil from one position to another.
    pub fn draw_pencil(&mut self, from: (f32, f32), to: (f32, f32), interpolation: Interpolation) {
        if [from.0, from.1, to.0, to.1].iter().any(|v| !v.is_finite()) {
            return;
        }
        self.to_pencil(interpolation);
        let (a, b) = if from.0 <= to.0 { (from, to) } else { (to, from) };
        let (x0, x1) = (a.0.clamp(0.0, 255.0).round() as usize, b.0.clamp(0.0, 255.0).round() as usize);
        if let Some(p) = self.pencil.as_mut() {
            for (x, v) in p.iter_mut().enumerate().take(x1 + 1).skip(x0) {
                let t = if x1 > x0 { (x - x0) as f32 / (x1 - x0) as f32 } else { 1.0 };
                *v = (a.1 + (b.1 - a.1) * t).clamp(0.0, 255.0);
            }
        }
    }

    /// Makes the pencil values smoother. The first and the last value stay.
    pub fn smooth_pencil(&mut self) {
        if let Some(p) = self.pencil.as_mut().filter(|p| p.len() == 256) {
            let old = p.clone();
            for i in 1..255 {
                let r = i.min(255 - i).min(3);
                let part = &old[i - r..=i + r];
                p[i] = part.iter().sum::<f32>() / part.len() as f32;
            }
        }
    }

    /// Changes pencil values to a spline. It starts with the two end points and adds the
    /// position with the largest error until the curve is near enough or full.
    pub fn to_points(&mut self) {
        let Some(p) = self.pencil.take().filter(|p| p.len() == 256) else { return };
        self.points = vec![[0.0, p[0]], [255.0, p[255]]];
        while self.points.len() < MAX_POINTS {
            let now = self.sample(Interpolation::Natural);
            let free = |i: usize| self.points.iter().all(|q| (q[0] - i as f32).abs() >= 4.0);
            let error = |i: usize| (now[i] - p[i]).abs();
            let worst = (0..256).filter(|&i| free(i)).max_by(|&a, &b| error(a).total_cmp(&error(b)));
            match worst.filter(|&i| error(i) > 0.75) {
                Some(i) => self.insert_point(i as f32, p[i]),
                None => break,
            };
        }
    }
}

/// A curve that is ready for fast evaluation. Input and output are in 0..1.
#[derive(Clone, Debug)]
pub struct Spline {
    /// The input of each point.
    x: Vec<f32>,
    /// The four coefficients of the polynomial after each point: a + t (b + t (c + t d)).
    seg: Vec<[f32; 4]>,
    /// The output before the first point and after the last point.
    ends: [f32; 2],
    /// The segment at the start of each of 256 equal parts of the input range.
    cell: [u8; 256],
}

impl Spline {
    /// `curve` must be valid. A curve without points gives the identity.
    pub fn new(curve: &Curve, interpolation: Interpolation) -> Self {
        let points: Vec<[f64; 2]> = match &curve.pencil {
            Some(p) => p.iter().enumerate().map(|(i, &y)| [i as f64 / 255.0, y as f64 / 255.0]).collect(),
            None => curve.points.iter().map(|p| [p[0] as f64 / 255.0, p[1] as f64 / 255.0]).collect(),
        };
        let slopes = match (&curve.pencil, interpolation) {
            (Some(_), _) => None,
            (None, Interpolation::Natural) => Some(natural_slopes(&points)),
            (None, Interpolation::Monotone) => Some(monotone_slopes(&points)),
        };
        Self::build(&points, slopes.as_deref())
    }

    /// Makes the segments from the slopes at the points. Without slopes, the lines are straight.
    fn build(p: &[[f64; 2]], slopes: Option<&[f64]>) -> Self {
        if p.len() < 2 || p.len() > 256 {
            return Self::build(&[[0.0, 0.0], [1.0, 1.0]], None);
        }
        let seg = p
            .windows(2)
            .enumerate()
            .map(|(i, w)| {
                let h = w[1][0] - w[0][0];
                let d = (w[1][1] - w[0][1]) / h;
                let (m0, m1) = slopes.map_or((d, d), |s| (s[i], s[i + 1]));
                let c = (3.0 * d - 2.0 * m0 - m1) / h;
                let e = (m0 + m1 - 2.0 * d) / (h * h);
                [w[0][1] as f32, m0 as f32, c as f32, e as f32]
            })
            .collect::<Vec<_>>();
        let x: Vec<f32> = p.iter().map(|q| q[0] as f32).collect();
        let cell = std::array::from_fn(|i| {
            let start = i as f32 / 256.0;
            x[1..x.len() - 1].iter().take_while(|&&v| v <= start).count() as u8
        });
        Self { seg, ends: [p[0][1] as f32, p[p.len() - 1][1] as f32], cell, x }
    }

    /// The output for an input from 0 to 1. The result is always in 0..1.
    #[inline(always)]
    pub fn eval(&self, v: f32) -> f32 {
        // NaN fails this comparison and gives the output of black.
        if !(v > self.x[0]) {
            return self.ends[0];
        }
        if v >= self.x[self.x.len() - 1] {
            return self.ends[1];
        }
        let mut i = self.cell[((v * 256.0) as usize).min(255)] as usize;
        while v >= self.x[i + 1] {
            i += 1;
        }
        let (s, t) = (&self.seg[i], v - self.x[i]);
        (s[0] + t * (s[1] + t * (s[2] + t * s[3]))).clamp(0.0, 1.0)
    }
}

/// The slopes at the points of a natural cubic spline. The second derivative is zero at both
/// ends.
fn natural_slopes(p: &[[f64; 2]]) -> Vec<f64> {
    let n = p.len();
    if n < 3 {
        return vec![if n == 2 { (p[1][1] - p[0][1]) / (p[1][0] - p[0][0]) } else { 1.0 }; n];
    }
    let h = |i: usize| p[i + 1][0] - p[i][0];
    let d = |i: usize| (p[i + 1][1] - p[i][1]) / h(i);
    // Solves the tridiagonal system for the second derivatives.
    let (mut c, mut m) = (vec![0.0; n], vec![0.0; n]);
    for i in 1..n - 1 {
        let k = 2.0 * (h(i - 1) + h(i)) - h(i - 1) * c[i - 1];
        c[i] = h(i) / k;
        m[i] = (6.0 * (d(i) - d(i - 1)) - h(i - 1) * m[i - 1]) / k;
    }
    for i in (1..n - 1).rev() {
        m[i] -= c[i] * m[i + 1];
    }
    (0..n)
        .map(|i| {
            if i + 1 < n {
                d(i) - h(i) * (2.0 * m[i] + m[i + 1]) / 6.0
            } else {
                d(i - 1) + h(i - 1) * (m[i - 1] + 2.0 * m[i]) / 6.0
            }
        })
        .collect()
}

/// The slopes of a Fritsch-Carlson spline.
fn monotone_slopes(p: &[[f64; 2]]) -> Vec<f64> {
    let n = p.len();
    if n < 2 {
        return vec![1.0; n];
    }
    let d: Vec<f64> = p.windows(2).map(|w| (w[1][1] - w[0][1]) / (w[1][0] - w[0][0])).collect();
    let mut m: Vec<f64> = (0..n)
        .map(|i| match i {
            0 => d[0],
            _ if i == n - 1 => d[n - 2],
            _ if d[i - 1] * d[i] <= 0.0 => 0.0,
            _ => (d[i - 1] + d[i]) / 2.0,
        })
        .collect();
    for i in 0..n - 1 {
        if d[i] == 0.0 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let (a, b) = (m[i] / d[i], m[i + 1] / d[i]);
            let s = a.hypot(b);
            if s > 3.0 {
                m[i] = 3.0 / s * a * d[i];
                m[i + 1] = 3.0 / s * b * d[i];
            }
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Interpolation = Interpolation::Natural;

    #[test]
    fn a_natural_spline_has_the_calculated_values() {
        // Points (0,0), (0.5,1), (1,0). The slopes of the lines are 2 and -2. The second derivative
        // at the center comes from 2 (0.5 + 0.5) m = 6 (-2 - 2), so m = -12. The first segment is
        // y = 3t - 4t³, and the second segment is its mirror image.
        let s = Spline::new(&Curve::from_points(&[(0.0, 0.0), (127.5, 255.0), (255.0, 0.0)]), S);
        for (v, want) in [(0.0, 0.0), (0.25, 0.6875), (0.4, 0.944), (0.5, 1.0), (0.75, 0.6875), (1.0, 0.0)] {
            assert!((s.eval(v) - want).abs() < 1e-6, "{v}: {} and {want}", s.eval(v));
        }
    }

    #[test]
    fn the_curve_goes_through_its_points_and_is_flat_outside() {
        let c = Curve::from_points(&[(20.0, 40.0), (90.0, 70.0), (160.0, 200.0), (240.0, 230.0)]);
        for i in [Interpolation::Natural, Interpolation::Monotone] {
            for p in &c.points {
                assert!((c.eval(p[0], i) - p[1]).abs() < 1e-3);
            }
            assert_eq!((c.eval(0.0, i), c.eval(255.0, i)), (40.0, 230.0));
        }
        let s = Spline::new(&c, S);
        assert_eq!(s.eval(f32::NAN), 40.0 / 255.0);
        assert_eq!((s.eval(-9.0), s.eval(f32::INFINITY)), (40.0 / 255.0, 230.0 / 255.0));
    }

    #[test]
    fn the_spline_is_smooth_and_stays_in_range() {
        let c = Curve::from_points(&[(0.0, 0.0), (60.0, 20.0), (128.0, 200.0), (180.0, 210.0), (255.0, 255.0)]);
        let s = Spline::new(&c, S);
        let y: Vec<f32> = (0..=10_000).map(|i| s.eval(i as f32 / 10_000.0)).collect();
        assert!(y.iter().all(|v| (0.0..=1.0).contains(v)));
        // No jump of the value or of the slope at a point.
        assert!(y.windows(2).all(|w| (w[1] - w[0]).abs() < 5e-4));
        let steep = Spline::new(&Curve::from_points(&[(0.0, 0.0), (100.0, 255.0), (110.0, 0.0), (255.0, 255.0)]), S);
        assert!((0..=1000).all(|i| (0.0..=1.0).contains(&steep.eval(i as f32 / 1000.0))));
    }

    #[test]
    fn a_monotone_spline_never_changes_direction() {
        let c = Curve::from_points(&[(0.0, 0.0), (30.0, 5.0), (40.0, 180.0), (200.0, 185.0), (255.0, 255.0)]);
        let y = c.sample(Interpolation::Monotone);
        assert!(y.windows(2).all(|w| w[1] >= w[0]), "{y:?}");
        // The natural spline of the same points goes down between them.
        let y = c.sample(S);
        assert!(y.windows(2).any(|w| w[1] < w[0]));
    }

    #[test]
    fn the_monotone_spline_agrees_with_the_older_curve_editor() {
        let points = [(0u8, 0u8), (64, 54), (100, 160), (192, 206), (255, 255)];
        let old = crate::pro_tools::build_curves_lut(&points);
        let c = Curve::from_points(&points.map(|(x, y)| (x as f32, y as f32)));
        for (i, v) in c.sample(Interpolation::Monotone).iter().enumerate() {
            assert!((v - old[i] as f32).abs() <= 1.0, "{i}: {v} and {}", old[i]);
        }
    }

    #[test]
    fn a_pencil_curve_uses_its_256_values() {
        let p: Vec<f32> = (0..256).map(|i| if i < 128 { 10.0 } else { 200.0 }).collect();
        let c = Curve { pencil: Some(p.clone()), ..Curve::default() };
        assert_eq!(c.sample(S).iter().map(|v| v.round()).collect::<Vec<_>>(), p);
        assert!((c.eval(127.5, S) - 105.0).abs() < 1e-2, "between two levels the line is straight");
        assert!(!c.is_neutral() && Curve::default().is_neutral());
        assert!(Curve { pencil: Some((0..256).map(|i| i as f32).collect()), ..Curve::default() }.is_neutral());
    }

    #[test]
    fn bad_curves_give_an_error() {
        let bad = |c: Curve| c.clone().validate().is_err();
        assert!(bad(Curve::from_points(&[(0.0, 0.0)])));
        assert!(bad(Curve::from_points(&[(0.0, 0.0), (0.0, 9.0)])));
        assert!(bad(Curve::from_points(&[(0.0, 0.0), (256.0, 9.0)])));
        assert!(bad(Curve::from_points(&[(0.0, f32::NAN), (255.0, 9.0)])));
        assert!(bad(Curve::from_points(&(0..20).map(|i| (i as f32, 0.0)).collect::<Vec<_>>())));
        assert!(bad(Curve { pencil: Some(vec![0.0; 255]), ..Curve::default() }));
        assert!(bad(Curve { pencil: Some(vec![300.0; 256]), ..Curve::default() }));
        let mut c = Curve::from_points(&[(255.0, 255.0), (0.0, 0.0)]);
        assert!(c.validate().is_ok() && c == Curve::default(), "the points are in order after the check");
        // The spline does not panic for data that nobody checked.
        for c in [Curve { points: vec![], pencil: None }, Curve { points: vec![[f32::NAN; 2]; 3], pencil: Some(vec![]) }] {
            Spline::new(&c, S).eval(0.5);
            c.hit_test(3.0, 4.0, 5.0, S);
        }
    }

    #[test]
    fn the_editor_functions_find_and_change_points() {
        let mut c = Curve::default();
        assert_eq!(c.hit_test(100.0, 103.0, 5.0, S), Some(CurveHit::Line([100.0, 100.0])));
        assert_eq!(c.hit_test(100.0, 140.0, 5.0, S), None);
        assert_eq!(c.insert_point(100.0, 150.0), Some(1));
        assert_eq!(c.hit_test(103.0, 148.0, 5.0, S), Some(CurveHit::Point(1)));
        assert_eq!(c.insert_point(100.4, 0.0), None, "too near");
        assert_eq!(c.move_point(1, 400.0, -3.0), Some([254.0, 0.0]), "a point stops before its neighbor");
        assert_eq!(c.move_point(0, -5.0, 10.0), Some([0.0, 10.0]));
        assert_eq!(c.move_point(9, 0.0, 0.0), None);
        assert!(c.remove_point(1) && !c.remove_point(0), "two points stay");
        c = Curve::default();
        for i in 1..40 {
            c.insert_point(i as f32 * 6.0, 50.0);
        }
        assert_eq!(c.points.len(), MAX_POINTS);
        assert!(c.validate().is_ok());
        // A steep line: the distance to the line counts, not the difference at the same input.
        let steep = Curve::from_points(&[(100.0, 0.0), (102.0, 255.0)]);
        assert!(matches!(steep.hit_test(98.0, 128.0, 4.0, S), Some(CurveHit::Line(_))));
    }

    #[test]
    fn pencil_and_points_convert() {
        let mut c = Curve::from_points(&[(0.0, 0.0), (64.0, 40.0), (190.0, 215.0), (255.0, 255.0)]);
        let want = c.sample(S);
        c.to_pencil(S);
        assert_eq!(c.pencil.as_ref().map(Vec::len), Some(256));
        c.to_points();
        assert!(c.pencil.is_none() && c.validate().is_ok());
        for (a, b) in c.sample(S).iter().zip(&want) {
            assert!((a - b).abs() < 1.5, "{a} and {b}");
        }
        let mut c = Curve::default();
        c.draw_pencil((200.0, 50.0), (100.0, 0.0), S);
        let p = c.pencil.clone().unwrap();
        assert_eq!((p[99], p[100], p[150], p[200], p[201]), (99.0, 0.0, 25.0, 50.0, 201.0));
        c.smooth_pencil();
        let q = c.pencil.unwrap();
        assert!(q[100] > p[100] && q[99] < p[99] && q[0] == 0.0 && q[255] == 255.0);
    }
}
