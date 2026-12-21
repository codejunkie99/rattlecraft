//! Tone curves of ICC profiles, and their inverse.

use std::sync::Arc;

/// `y = (a x + b)^g + e` for `x >= d`, and `y = c x + f` for `x < d`.
///
/// The five function types of the ICC type `para` are special cases of this form.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Param {
    pub g: f64,
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Param {
    fn eval(&self, x: f64) -> f64 {
        if x >= self.d { (self.a * x + self.b).max(0.0).powf(self.g) + self.e } else { self.c * x + self.f }
    }

    /// The inverse of an increasing curve.
    fn eval_inverse(&self, y: f64) -> f64 {
        let start = (self.a * self.d + self.b).max(0.0).powf(self.g) + self.e;
        if y >= start {
            ((y - self.e).max(0.0).powf(1.0 / self.g) - self.b) / self.a
        } else if self.c > 0.0 {
            // A value in a gap between the two parts gives the start of the upper part.
            ((y - self.f) / self.c).min(self.d)
        } else {
            self.d.max(0.0)
        }
    }

    /// True when the curve increases, so that an exact inverse exists.
    fn is_increasing(&self) -> bool {
        self.g > 0.0 && self.a > 0.0 && self.c >= 0.0 && self.c * self.d + self.f <= self.eval(self.d) + 1e-4
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Curve {
    Linear,
    Param(Param),
    /// Samples at equal steps of x from 0 to 1. The table has at least 2 samples.
    Table(Arc<[f32]>),
    /// The inverse of [`Curve::Param`].
    InvParam(Param),
    /// The inverse of [`Curve::Table`]. The samples increase or decrease without exception.
    InvTable(Arc<[f32]>),
}

/// Number of samples when a curve has no exact inverse.
const RESAMPLE: usize = 4096;

impl Curve {
    pub fn gamma(g: f64) -> Curve {
        if g == 1.0 { Curve::Linear } else { Curve::Param(Param { g, a: 1.0, b: 0.0, c: 0.0, d: 0.0, e: 0.0, f: 0.0 }) }
    }

    /// `values` with fewer than 2 samples give a linear curve.
    pub fn table(values: Vec<f32>) -> Curve {
        if values.len() < 2 { Curve::Linear } else { Curve::Table(values.into()) }
    }

    pub fn sampled(n: usize, f: impl Fn(f64) -> f64) -> Curve {
        let n = n.max(2);
        Curve::table((0..n).map(|i| f(i as f64 / (n - 1) as f64) as f32).collect())
    }

    /// The sRGB curve from encoded values to linear light, as `para` type 3 stores it.
    pub fn srgb() -> Curve {
        Curve::Param(Param { g: 2.4, a: 1.0 / 1.055, b: 0.055 / 1.055, c: 1.0 / 12.92, d: 0.04045, e: 0.0, f: 0.0 })
    }

    pub fn eval(&self, x: f64) -> f64 {
        match self {
            Curve::Linear => x,
            Curve::Param(p) => p.eval(x),
            Curve::InvParam(p) => p.eval_inverse(x),
            Curve::Table(t) => {
                let last = t.len() - 1;
                // `max` turns NaN into 0.
                let pos = x.max(0.0).min(1.0) * last as f64;
                let i = (pos as usize).min(last - 1);
                let (a, b) = (t[i] as f64, t[i + 1] as f64);
                a + (b - a) * (pos - i as f64)
            }
            Curve::InvTable(t) => {
                let last = t.len() - 1;
                let y = if x.is_nan() { 0.0 } else { x as f32 };
                if t[0] <= t[last] {
                    inverse_position(t.len(), |i| t[i], y) / last as f64
                } else {
                    1.0 - inverse_position(t.len(), |i| t[last - i], y) / last as f64
                }
            }
        }
    }

    /// The exact inverse. A table that is not monotone changes to the nearest monotone table
    /// first, because it has no inverse.
    pub fn inverse(&self) -> Curve {
        match self {
            Curve::Linear => Curve::Linear,
            Curve::InvParam(p) => Curve::Param(*p),
            Curve::InvTable(t) => Curve::Table(t.clone()),
            Curve::Param(p) if p.is_increasing() => Curve::InvParam(*p),
            Curve::Param(_) => Curve::sampled(RESAMPLE, |x| self.eval(x).clamp(0.0, 1.0)).inverse(),
            Curve::Table(t) => {
                let rises = t[0] <= t[t.len() - 1];
                let mut out = t.to_vec();
                for i in 1..out.len() {
                    out[i] = if rises { out[i].max(out[i - 1]) } else { out[i].min(out[i - 1]) };
                }
                Curve::InvTable(out.into())
            }
        }
    }

    pub fn is_linear(&self) -> bool {
        matches!(self, Curve::Linear)
    }

    /// The gamma value nearest to this curve. `None` when a pure gamma curve does not fit.
    pub fn fitted_gamma(&self) -> Option<f64> {
        let (mut sum, mut sum2, mut n) = (0.0, 0.0, 0.0);
        for i in 1..64 {
            let x = i as f64 / 64.0;
            let y = self.eval(x);
            if x > 0.1 && y > 0.0 && y < 1.0 {
                let g = y.ln() / x.ln();
                sum += g;
                sum2 += g * g;
                n += 1.0;
            }
        }
        if n < 8.0 {
            return None;
        }
        let mean: f64 = sum / n;
        let spread = (sum2 / n - mean * mean).max(0.0).sqrt();
        (spread < 0.25).then_some(mean)
    }
}

/// The position of `y` in `n` samples that do not decrease. A value that several samples share
/// gives the middle of them, and a value outside the samples gives the first or last position.
fn inverse_position(n: usize, at: impl Fn(usize) -> f32, y: f32) -> f64 {
    let last = n - 1;
    if y <= at(0) {
        return 0.0;
    }
    if y >= at(last) {
        return last as f64;
    }
    // The first index with a sample that is not smaller than y.
    let first_index = |keep: &dyn Fn(f32) -> bool| {
        let (mut lo, mut hi) = (0, n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if keep(at(mid)) { lo = mid + 1 } else { hi = mid }
        }
        lo
    };
    let lower = first_index(&|v| v < y);
    if at(lower) == y {
        let upper = first_index(&|v| v <= y) - 1;
        return 0.5 * (lower + upper) as f64;
    }
    let (a, b) = (at(lower - 1) as f64, at(lower) as f64);
    (lower - 1) as f64 + (y as f64 - a) / (b - a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tolerance: f64) {
        assert!((a - b).abs() <= tolerance, "{a} is not {b}");
    }

    #[test]
    fn the_srgb_curve_has_the_published_values_and_an_exact_inverse() {
        let c = Curve::srgb();
        close(c.eval(0.5), 0.214_041_14, 1e-7);
        close(c.eval(0.04), 0.04 / 12.92, 1e-12);
        close(c.eval(1.0), 1.0, 1e-12);
        let inv = c.inverse();
        for i in 0..=1000 {
            let x = i as f64 / 1000.0;
            close(inv.eval(c.eval(x)), x, 1e-7);
        }
        // Values outside 0..1 continue, so that 32-bit pixels keep highlights.
        close(inv.eval(c.eval(1.7)), 1.7, 1e-9);
        assert_eq!(inv.inverse(), c);
    }

    #[test]
    fn a_table_interpolates_and_inverts() {
        let c = Curve::table(vec![0.0, 0.1, 0.4, 1.0]);
        close(c.eval(0.5), 0.25, 1e-7);
        close(c.eval(-3.0), 0.0, 0.0);
        close(c.eval(9.0), 1.0, 0.0);
        close(c.eval(f64::NAN), 0.0, 0.0);
        let inv = c.inverse();
        for i in 0..=300 {
            let x = i as f64 / 300.0;
            close(inv.eval(c.eval(x)), x, 1e-6);
        }
        close(inv.eval(f64::NAN), 0.0, 0.0);
    }

    #[test]
    fn flat_decreasing_and_uneven_tables_have_a_stable_inverse() {
        // Black and white stay at the ends although the table is flat there.
        let flat = Curve::table(vec![0.0, 0.0, 0.5, 0.5, 1.0, 1.0]).inverse();
        close(flat.eval(0.0), 0.0, 0.0);
        close(flat.eval(1.0), 1.0, 0.0);
        close(flat.eval(0.5), 0.5, 1e-9);
        let falling = Curve::table(vec![1.0, 0.7, 0.0]);
        let inv = falling.inverse();
        for i in 0..=10 {
            let x = i as f64 / 10.0;
            close(inv.eval(falling.eval(x)), x, 1e-6);
        }
        let uneven = Curve::table(vec![0.0, 0.6, 0.4, 1.0]).inverse();
        let mut before = -1.0;
        for i in 0..=100 {
            let x = uneven.eval(i as f64 / 100.0);
            assert!((0.0..=1.0).contains(&x) && x >= before);
            before = x;
        }
        // All samples equal: no division by zero.
        assert!(Curve::table(vec![0.3; 5]).inverse().eval(0.3).is_finite());
    }

    #[test]
    fn unusual_parameters_give_finite_values() {
        for g in [0.0, -1.0, 1e-3, 90.0] {
            for a in [-1.0, 0.0, 2.0] {
                for d in [-1.0, 0.0, 0.5, 2.0] {
                    let c = Curve::Param(Param { g, a, b: 0.1, c: 0.2, d, e: 0.0, f: 0.0 });
                    let inv = c.inverse();
                    for x in [0.0, 0.3, 1.0] {
                        assert!(!inv.eval(x).is_nan(), "{g} {a} {d} {x}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_gamma_curve_reports_its_gamma() {
        close(Curve::gamma(2.2).fitted_gamma().unwrap(), 2.2, 1e-6);
        close(Curve::srgb().fitted_gamma().unwrap(), 2.2, 0.1);
        assert_eq!(Curve::table(vec![0.0, 0.0, 0.0, 1.0]).fitted_gamma(), None);
    }
}
