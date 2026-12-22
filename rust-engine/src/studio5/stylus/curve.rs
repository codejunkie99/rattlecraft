//! The pressure curve: a monotonic spline through editable points.

use serde::{Deserialize, Serialize};

pub const MAX_POINTS: usize = 16;

/// Maps the pressure of the device to the pressure of the brush, both from 0 to 1.
///
/// The curve is a cubic spline with limited tangents, so it never decreases between points
/// that do not decrease, and it never leaves the range of the points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Raw", into = "Raw")]
pub struct PressureCurve {
    name: String,
    points: Vec<(f32, f32)>,
    tangents: Vec<f32>,
}

#[derive(Serialize, Deserialize)]
struct Raw {
    #[serde(default)]
    name: String,
    points: Vec<(f32, f32)>,
}

impl TryFrom<Raw> for PressureCurve {
    type Error = String;

    fn try_from(r: Raw) -> Result<Self, String> {
        Self::new(if r.name.is_empty() { "custom" } else { &r.name }, r.points)
    }
}

impl From<PressureCurve> for Raw {
    fn from(c: PressureCurve) -> Raw {
        Raw { name: c.name, points: c.points }
    }
}

/// Names of the built-in curves. `off` ignores the pressure.
pub const PRESETS: &[&str] = &["linear", "soft", "firm", "s", "off"];

impl Default for PressureCurve {
    fn default() -> Self {
        Self::build("linear", vec![(0.0, 0.0), (1.0, 1.0)])
    }
}

impl PressureCurve {
    /// Checks the points: 2 to 16 points, x ascending, y not descending, all from 0 to 1.
    pub fn new(name: &str, points: Vec<(f32, f32)>) -> Result<Self, String> {
        if points.len() < 2 || points.len() > MAX_POINTS {
            return Err(format!("A pressure curve needs 2 to {MAX_POINTS} points"));
        }
        if points.iter().any(|p| !(0.0..=1.0).contains(&p.0) || !(0.0..=1.0).contains(&p.1)) {
            return Err("The points of a pressure curve must be between 0 and 1".into());
        }
        if points.windows(2).any(|w| w[1].0 - w[0].0 < 1e-4) {
            return Err("The input values of a pressure curve must increase from point to point".into());
        }
        if points.windows(2).any(|w| w[1].1 < w[0].1) {
            return Err("The output values of a pressure curve must not decrease".into());
        }
        Ok(Self::build(name, points))
    }

    pub fn preset(name: &str) -> Option<Self> {
        let points = match name.to_ascii_lowercase().as_str() {
            "linear" => vec![(0.0, 0.0), (1.0, 1.0)],
            // A light touch gives a strong result.
            "soft" => vec![(0.0, 0.0), (0.2, 0.42), (0.5, 0.74), (1.0, 1.0)],
            // The artist must press hard.
            "firm" => vec![(0.0, 0.0), (0.4, 0.18), (0.75, 0.56), (1.0, 1.0)],
            "s" => vec![(0.0, 0.0), (0.25, 0.1), (0.5, 0.5), (0.75, 0.9), (1.0, 1.0)],
            "off" => vec![(0.0, 1.0), (1.0, 1.0)],
            _ => return None,
        };
        Some(Self::build(&name.to_ascii_lowercase(), points))
    }

    /// Tangents by the method of Fritsch and Carlson, which keeps the curve monotonic.
    fn build(name: &str, points: Vec<(f32, f32)>) -> Self {
        let n = points.len();
        let slope: Vec<f32> = points.windows(2).map(|w| (w[1].1 - w[0].1) / (w[1].0 - w[0].0)).collect();
        let mut m = vec![0.0f32; n];
        m[0] = slope[0];
        m[n - 1] = slope[n - 2];
        for i in 1..n - 1 {
            m[i] = if slope[i - 1] * slope[i] <= 0.0 { 0.0 } else { (slope[i - 1] + slope[i]) * 0.5 };
        }
        for i in 0..n - 1 {
            if slope[i] == 0.0 {
                m[i] = 0.0;
                m[i + 1] = 0.0;
                continue;
            }
            let (a, b) = (m[i] / slope[i], m[i + 1] / slope[i]);
            let s = a * a + b * b;
            if s > 9.0 {
                let t = 3.0 / s.sqrt();
                m[i] = t * a * slope[i];
                m[i + 1] = t * b * slope[i];
            }
        }
        Self { name: name.to_string(), points, tangents: m }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn points(&self) -> &[(f32, f32)] {
        &self.points
    }

    pub fn eval(&self, p: f32) -> f32 {
        let p = if p.is_finite() { p.clamp(0.0, 1.0) } else { 0.0 };
        let pts = &self.points;
        let last = pts.len() - 1;
        if p <= pts[0].0 {
            return pts[0].1;
        }
        if p >= pts[last].0 {
            return pts[last].1;
        }
        let i = pts.partition_point(|q| q.0 <= p) - 1;
        let h = pts[i + 1].0 - pts[i].0;
        let t = (p - pts[i].0) / h;
        let (t2, t3) = (t * t, t * t * t);
        let y = (2.0 * t3 - 3.0 * t2 + 1.0) * pts[i].1
            + (t3 - 2.0 * t2 + t) * h * self.tangents[i]
            + (-2.0 * t3 + 3.0 * t2) * pts[i + 1].1
            + (t3 - t2) * h * self.tangents[i + 1];
        y.clamp(pts[i].1, pts[i + 1].1)
    }

    /// Makes a curve from the pressure values of normal strokes: the light touch of the artist
    /// gives a thin line, the median gives half pressure, and a firm stroke gives full pressure.
    pub fn calibrate(pressures: &[f32]) -> Result<Self, String> {
        let mut v: Vec<f32> = pressures.iter().copied().filter(|p| p.is_finite() && *p > 0.0 && *p <= 1.0).collect();
        if v.len() < 20 {
            return Err("The calibration needs at least 20 samples with pressure".into());
        }
        v.sort_by(f32::total_cmp);
        let q = |f: f32| v[((v.len() - 1) as f32 * f).round() as usize];
        let (lo, mid, hi) = (q(0.05), q(0.5), q(0.95));
        if hi - lo < 0.05 {
            return Err(format!("The pressure of the samples is almost constant ({lo:.2} to {hi:.2})"));
        }
        // Keep a minimum distance between the points, so that no part of the curve is a step.
        let mid = mid.clamp(lo + 0.02, hi - 0.02);
        let mut pts = vec![(0.0, 0.0)];
        if lo > 0.02 {
            pts.push((lo, 0.06));
        }
        pts.push((mid, 0.5));
        pts.push((hi, 0.97));
        if hi < 0.98 {
            pts.push((1.0, 1.0));
        }
        Self::new("calibrated", pts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_presets_are_monotonic_and_stay_in_the_range() {
        for name in PRESETS {
            let c = PressureCurve::preset(name).unwrap();
            let mut last = 0.0;
            for i in 0..=4000 {
                let y = c.eval(i as f32 / 4000.0);
                assert!(y >= last - 1e-6 && (0.0..=1.0).contains(&y), "{name} at {i}: {last} -> {y}");
                last = y;
            }
        }
        let linear = PressureCurve::default();
        for i in 0..=100 {
            assert!((linear.eval(i as f32 / 100.0) - i as f32 / 100.0).abs() < 1e-5);
        }
        assert!(PressureCurve::preset("soft").unwrap().eval(0.3) > 0.45);
        assert!(PressureCurve::preset("firm").unwrap().eval(0.3) < 0.2);
        assert_eq!(PressureCurve::preset("off").unwrap().eval(0.0), 1.0);
        assert_eq!(linear.eval(f32::NAN), 0.0);
    }

    #[test]
    fn random_monotonic_points_give_a_monotonic_curve_through_the_points() {
        for seed in 0..200u32 {
            let n = 2 + (seed % 14) as usize;
            let (mut x, mut y) = (0.0f32, 0.0f32);
            let mut raw = Vec::new();
            for i in 0..n {
                x += 0.01 + super::super::util::hash01(seed, i as u32, 0);
                let step = super::super::util::hash01(seed, i as u32, 1);
                y += if step < 0.3 { 0.0 } else { step * step * 4.0 };
                raw.push((x, y));
            }
            let pts: Vec<(f32, f32)> = raw.iter().map(|p| (p.0 / x, if y > 0.0 { p.1 / y } else { 0.0 })).collect();
            let c = PressureCurve::new("t", pts.clone()).unwrap();
            for p in &pts {
                assert!((c.eval(p.0) - p.1).abs() < 1e-4);
            }
            let mut last = 0.0;
            for i in 0..=2000 {
                let v = c.eval(i as f32 / 2000.0);
                assert!(v >= last - 1e-6, "seed {seed}");
                last = v;
            }
        }
    }

    #[test]
    fn wrong_points_give_errors() {
        assert!(PressureCurve::new("a", vec![(0.0, 0.0)]).is_err());
        assert!(PressureCurve::new("a", vec![(0.0, 0.5), (1.0, 0.4)]).is_err());
        assert!(PressureCurve::new("a", vec![(0.5, 0.0), (0.5, 1.0)]).is_err());
        assert!(PressureCurve::new("a", vec![(0.0, 0.0), (1.0, f32::NAN)]).is_err());
        assert!(PressureCurve::new("a", vec![(0.0, 0.0), (1.2, 1.0)]).is_err());
        let c = PressureCurve::preset("s").unwrap();
        let back: PressureCurve = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
        assert!(serde_json::from_str::<PressureCurve>(r#"{"points":[[0,1],[1,0]]}"#).is_err());
    }

    #[test]
    fn calibration_maps_the_range_of_the_artist_to_the_complete_range() {
        // An artist with a light hand: the pressure is between 0.15 and 0.45.
        let p: Vec<f32> = (0..500).map(|i| 0.15 + 0.3 * super::super::util::hash01(3, i, 0)).collect();
        let c = PressureCurve::calibrate(&p).unwrap();
        assert!(c.eval(0.16) < 0.12, "{}", c.eval(0.16));
        assert!((c.eval(0.3) - 0.5).abs() < 0.08, "{}", c.eval(0.3));
        assert!(c.eval(0.44) > 0.93, "{}", c.eval(0.44));
        assert!(PressureCurve::calibrate(&[0.5; 100]).is_err());
        assert!(PressureCurve::calibrate(&[0.1, 0.9]).is_err());
    }
}
