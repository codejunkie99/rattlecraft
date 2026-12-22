//! The tone functions of the Camera Raw filter: zones, shoulder, contrast and curves.

use super::params::DevelopParams;
use crate::studio5::photo::color::{srgb_decode, srgb_encode};
use crate::studio5::photo::fastmath::{UnitLut, exp2, smoothstep};

/// Linear light of middle gray, the center of the contrast curve.
pub const MIDDLE_GRAY: f32 = 0.18;
/// This much light is added before the logarithm. It keeps the noise of almost black pixels small.
pub const BLACK_OFFSET: f32 = 1.0 / 1024.0;

/// The range of the zone table in stops relative to white.
const ZONE_MIN: f32 = -14.0;
const ZONE_MAX: f32 = 10.0;
const ZONE_STEPS: usize = 480;

/// Change in stops of the four zone sliders at the full value, for a region with the average
/// brightness `b` in stops below white. `positive` selects the direction of the sliders.
///
/// `headroom` is the brightness above white that a raw file or an exposure increase contains.
fn zone_units(b: f32, headroom: f32, positive: bool) -> [f32; 4] {
    // Highlights: a bump below white, so that clipped white areas stay almost white.
    let z = if b > -2.5 { -2.5 + (b + 2.5) * 2.5 / (2.5 + headroom) } else { b };
    let bump = smoothstep(-3.2, -1.1, z) * (1.0 - 0.72 * smoothstep(-1.1, 0.0, z));
    // Shadows: the darkest parts move less, which keeps black areas black.
    let sh = (1.0 - smoothstep(-4.6, -1.4, b)) * (0.45 + 0.55 * smoothstep(-11.0, -7.0, b));
    let wh = smoothstep(-3.4, 0.0, z);
    let bl = 1.0 - smoothstep(-9.0, -4.2, b);
    if positive { [0.75 * bump, 1.7 * sh, 0.85 * wh, 1.6 * bl] } else { [bump + headroom * smoothstep(-2.5, 0.0, z), 1.5 * sh, 0.85 * wh, 0.5 * bl] }
}

/// The local tone change as a function of the average brightness around a pixel.
pub struct Zones {
    /// Stops for the global sliders.
    global: Vec<f32>,
    /// Stops for a full positive value and a full negative value of each slider.
    units: Vec<[f32; 8]>,
    pub active: bool,
}

/// Highlights, shadows, whites and blacks from -1 to 1.
pub type ZoneAmounts = [f32; 4];

fn combine(u: &[f32; 8], a: &ZoneAmounts) -> f32 {
    (0..4).map(|k| a[k].max(0.0) * u[k] + a[k].min(0.0) * u[k + 4]).sum()
}

impl Zones {
    pub fn new(a: ZoneAmounts, headroom: f32) -> Self {
        let step = (ZONE_MAX - ZONE_MIN) / ZONE_STEPS as f32;
        let units: Vec<[f32; 8]> = (0..=ZONE_STEPS + 1)
            .map(|i| {
                let b = ZONE_MIN + i as f32 * step;
                let (p, n) = (zone_units(b, headroom, true), zone_units(b, headroom, false));
                [p[0], p[1], p[2], p[3], n[0], n[1], n[2], n[3]]
            })
            .collect();
        let mut global: Vec<f32> = units.iter().map(|u| combine(u, &a)).collect();
        // Strong opposite sliders could make a bright region darker than a dark region. A minimum
        // slope of the brightness curve prevents this. The curve is fixed at three stops below white.
        let least = 0.08 * step;
        let mid = ((-3.0 - ZONE_MIN) / step) as usize;
        for i in mid + 1..global.len() {
            global[i] = global[i].max(global[i - 1] - step + least);
        }
        for i in (0..mid).rev() {
            global[i] = global[i].min(global[i + 1] + step - least);
        }
        Self { global, units, active: a != [0.0; 4] }
    }

    #[inline(always)]
    fn position(b: f32) -> (usize, f32) {
        let u = (b.clamp(ZONE_MIN, ZONE_MAX) - ZONE_MIN) * (ZONE_STEPS as f32 / (ZONE_MAX - ZONE_MIN));
        let i = u as usize;
        (i, u - i as f32)
    }

    #[inline(always)]
    pub fn global(&self, b: f32) -> f32 {
        let (i, f) = Self::position(b);
        self.global[i] + (self.global[i + 1] - self.global[i]) * f
    }

    /// The additional change of local amounts.
    #[inline(always)]
    pub fn local(&self, b: f32, a: &ZoneAmounts) -> f32 {
        let (i, f) = Self::position(b);
        combine(&self.units[i], a) * (1.0 - f) + combine(&self.units[i + 1], a) * f
    }
}

/// Darkens values near black without a hard limit. `t` is the light that becomes black.
#[inline(always)]
pub fn toe(x: f32, t: f32) -> f32 {
    let t1 = t + 1e-9;
    (x - t1 * (1.0 - exp2(-x / t1 * std::f32::consts::LOG2_E))) / (1.0 - t)
}

/// Below this value the shoulder changes nothing.
pub const KNEE: f32 = 0.5;

/// The shoulder parameter that maps `peak` to white. A peak of 1 or less gives a straight line.
#[inline(always)]
pub fn shoulder_q(peak: f32) -> f32 {
    1.0 - (1.0 - KNEE) / (peak.max(1.0) - KNEE)
}

/// Compresses bright values, so that an exposure increase rolls off to white and does not clip.
#[inline(always)]
pub fn shoulder(x: f32, q: f32) -> f32 {
    let a = (x - KNEE).max(0.0) * (1.0 / (1.0 - KNEE));
    x.min(KNEE) + (1.0 - KNEE) * a / (1.0 + a * q)
}

const PIVOT: f32 = 0.424_264_07; // square root of MIDDLE_GRAY

/// The slope parameter of [`contrast`] for a slider value from -1 to 1.
#[inline(always)]
pub fn contrast_k(amount: f32) -> f32 {
    exp2(amount * 0.75) - 1.0
}

/// An S-curve on the square root of light. Black, middle gray and white stay fixed.
#[inline(always)]
pub fn contrast(u: f32, k: f32) -> f32 {
    // Each half is the rational curve t / (1 + k (1 - t)). A negative k gives the inverse curve.
    let low = u / PIVOT;
    let lo = PIVOT * low / (1.0 + k * (1.0 - low).max(0.0));
    let t = (1.0 - u) / (1.0 - PIVOT);
    // Above white the curve continues as a straight line with the slope at white.
    let hi = 1.0 - (1.0 - PIVOT) * t / (1.0 + k * (1.0 - t.max(0.0)).max(0.0));
    if u < PIVOT { lo } else { hi }
}

/// A smooth curve through points that never overshoots them (Fritsch and Carlson).
pub struct MonotoneCurve {
    x: Vec<f64>,
    y: Vec<f64>,
    m: Vec<f64>,
}

impl MonotoneCurve {
    /// `points` are pairs of input and output, 0 to 255. Points with the same input keep the last output.
    pub fn new(points: &[[f32; 2]]) -> Self {
        let mut p: Vec<(f64, f64)> = points.iter().map(|p| (p[0] as f64 / 255.0, p[1] as f64 / 255.0)).collect();
        p.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut x: Vec<f64> = Vec::with_capacity(p.len());
        let mut y: Vec<f64> = Vec::with_capacity(p.len());
        for (a, b) in p {
            if x.last().is_some_and(|l| a - l < 1e-6) {
                if let Some(l) = y.last_mut() {
                    *l = b;
                }
            } else {
                x.push(a);
                y.push(b);
            }
        }
        let n = x.len();
        let d: Vec<f64> = (0..n.saturating_sub(1)).map(|i| (y[i + 1] - y[i]) / (x[i + 1] - x[i])).collect();
        let mut m = vec![0.0; n];
        if n > 1 {
            m[0] = d[0];
            m[n - 1] = d[n - 2];
            for i in 1..n - 1 {
                m[i] = if d[i - 1] * d[i] <= 0.0 { 0.0 } else { (d[i - 1] + d[i]) / 2.0 };
            }
            for i in 0..n - 1 {
                if d[i] == 0.0 {
                    m[i] = 0.0;
                    m[i + 1] = 0.0;
                } else {
                    let (a, b) = (m[i] / d[i], m[i + 1] / d[i]);
                    let s = a * a + b * b;
                    if s > 9.0 {
                        let t = 3.0 / s.sqrt();
                        m[i] = t * a * d[i];
                        m[i + 1] = t * b * d[i];
                    }
                }
            }
        }
        Self { x, y, m }
    }

    pub fn eval(&self, v: f64) -> f64 {
        let n = self.x.len();
        if n == 0 {
            return v;
        }
        if v <= self.x[0] {
            return self.y[0];
        }
        if v >= self.x[n - 1] {
            return self.y[n - 1];
        }
        let i = self.x.partition_point(|x| *x <= v) - 1;
        let h = self.x[i + 1] - self.x[i];
        let t = (v - self.x[i]) / h;
        let (t2, t3) = (t * t, t * t * t);
        let v = (2.0 * t3 - 3.0 * t2 + 1.0) * self.y[i]
            + (t3 - 2.0 * t2 + t) * h * self.m[i]
            + (3.0 * t2 - 2.0 * t3) * self.y[i + 1]
            + (t3 - t2) * h * self.m[i + 1];
        v.clamp(0.0, 1.0)
    }
}

/// The parametric curve on encoded values 0..1, as a table with 257 entries.
fn parametric(p: &DevelopParams) -> Option<Vec<f64>> {
    let a = [p.curve_shadows, p.curve_darks, p.curve_lights, p.curve_highlights].map(|v| v as f64 / 100.0);
    if a == [0.0; 4] {
        return None;
    }
    // The splits must stay in order with a minimum distance.
    let s1 = p.curve_split_shadows as f64 / 100.0;
    let s2 = (p.curve_split_midtones as f64 / 100.0).max(s1 + 0.05);
    let s3 = (p.curve_split_highlights as f64 / 100.0).max(s2 + 0.05).min(0.98);
    let centers = [0.0, s1 / 2.0, (s1 + s2) / 2.0, (s2 + s3) / 2.0, (s3 + 1.0) / 2.0, 1.0];
    let mut t: Vec<f64> = (0..=256)
        .map(|i| {
            let x = i as f64 / 256.0;
            let mut y = x;
            for (k, a) in a.iter().enumerate() {
                let (l, c, r) = (centers[k], centers[k + 1], centers[k + 2]);
                let d = if x < c { (c - x) / (c - l) } else { (x - c) / (r - c) };
                if d < 1.0 {
                    // The height follows the width of the region, so the slope stays limited.
                    y += a * (0.5 + 0.5 * (std::f64::consts::PI * d).cos()) * (c - l).min(r - c) * 0.6;
                }
            }
            y.clamp(0.0, 1.0)
        })
        .collect();
    for i in 1..t.len() {
        t[i] = t[i].max(t[i - 1]);
    }
    Some(t)
}

fn sample(t: &[f64], x: f64) -> f64 {
    let u = x.clamp(0.0, 1.0) * (t.len() - 1) as f64;
    let i = (u as usize).min(t.len() - 2);
    t[i] + (t[i + 1] - t[i]) * (u - i as f64)
}

/// A table for a curve on encoded values. The table maps the square root of light to the square
/// root of light, so the pixel loop needs no transfer function.
fn root_table(f: impl Fn(f64) -> f64) -> UnitLut {
    UnitLut::new(4096, |u| srgb_decode(f(srgb_encode((u as f64).powi(2)))).max(0.0).sqrt() as f32)
}

/// The base curve for raw files: more light in the middle tones and a soft shoulder.
///
/// Sensor data needs this curve because a linear picture looks dark and flat on a display.
fn base_curve(x: f64) -> f64 {
    // The points follow the usual shape of a neutral camera rendering on encoded values.
    static CURVE: std::sync::LazyLock<MonotoneCurve> = std::sync::LazyLock::new(|| {
        MonotoneCurve::new(&[
            [0.0, 0.0],
            [20.0, 13.0],
            [50.0, 50.0],
            [90.0, 109.0],
            [118.0, 146.0],
            [160.0, 193.0],
            [200.0, 225.0],
            [230.0, 243.0],
            [255.0, 255.0],
        ])
    });
    CURVE.eval(x)
}

/// The curves that apply to all channels together, or `None`.
pub fn master_curve(p: &DevelopParams, raw: bool) -> Option<UnitLut> {
    let param = parametric(p);
    let point = (!p.point_curve.is_empty()).then(|| MonotoneCurve::new(&p.point_curve));
    if param.is_none() && point.is_none() && !raw {
        return None;
    }
    Some(root_table(|x| {
        let x = if raw { base_curve(x) } else { x };
        let x = param.as_ref().map_or(x, |t| sample(t, x));
        point.as_ref().map_or(x, |c| c.eval(x))
    }))
}

/// The curves of the red, green and blue channel, or `None`.
pub fn channel_curves(p: &DevelopParams) -> Option<[UnitLut; 3]> {
    let c = [&p.point_curve_red, &p.point_curve_green, &p.point_curve_blue];
    if c.iter().all(|c| c.is_empty()) {
        return None;
    }
    Some(c.map(|c| {
        let c = MonotoneCurve::new(c);
        root_table(|x| c.eval(x))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shoulder_maps_the_peak_to_white_and_keeps_the_middle() {
        for peak in [1.0f32, 1.5, 2.0, 8.0] {
            let q = shoulder_q(peak);
            assert!((shoulder(peak, q) - 1.0).abs() < 1e-5, "{peak}");
            assert_eq!(shoulder(0.3, q), 0.3);
            let v: Vec<f32> = (0..400).map(|i| shoulder(i as f32 * 0.04, q)).collect();
            assert!(v.windows(2).all(|w| w[1] > w[0]), "{peak}");
            // The curve has no corner at the knee.
            let slope = (shoulder(KNEE + 1e-3, q) - KNEE) / 1e-3;
            assert!((slope - 1.0).abs() < 0.02, "{peak}: {slope}");
        }
        assert!((shoulder(3.0, shoulder_q(1.0)) - 3.0).abs() < 1e-5);
    }

    #[test]
    fn contrast_keeps_black_gray_and_white_and_has_an_inverse() {
        for a in [-1.0f32, -0.4, 0.3, 1.0] {
            let k = contrast_k(a);
            for fixed in [0.0, PIVOT, 1.0] {
                assert!((contrast(fixed, k) - fixed).abs() < 1e-6, "{a} {fixed}");
            }
            let back = contrast_k(-a);
            let mut last = -1.0;
            for i in 0..=1000 {
                let u = i as f32 / 1000.0;
                let v = contrast(u, k);
                assert!(v > last && (contrast(v, back) - u).abs() < 1e-5, "{a} {u}");
                last = v;
            }
            let above = contrast(1.5, k);
            assert!(above > 1.0 && above.is_finite());
        }
        assert!((0..100).all(|i| (contrast(i as f32 / 50.0, 0.0) - i as f32 / 50.0).abs() < 1e-6));
    }

    #[test]
    fn a_brighter_region_never_becomes_darker_than_a_dark_region() {
        for bits in 0..81 {
            let a: Vec<f32> = (0..4).map(|k| [-1.0, 0.0, 1.0][bits / 3usize.pow(k) % 3]).collect();
            for headroom in [0.0, 2.0] {
                let z = Zones::new([a[0], a[1], a[2], a[3]], headroom);
                let t: Vec<f32> = (0..2300).map(|i| -13.0 + i as f32 * 0.01).map(|b| b + z.global(b)).collect();
                assert!(t.windows(2).all(|w| w[1] > w[0]), "{a:?} {headroom}");
            }
        }
    }

    #[test]
    fn the_zone_sliders_change_their_own_part() {
        let ev = |a: ZoneAmounts, b: f32| Zones::new(a, 0.0).global(b);
        assert!(ev([-1.0, 0.0, 0.0, 0.0], -1.2) < -0.8 && ev([-1.0, 0.0, 0.0, 0.0], -5.0).abs() < 0.01);
        assert!(ev([-1.0, 0.0, 0.0, 0.0], 0.0) > -0.4, "clipped white stays almost white");
        assert!(ev([0.0, 1.0, 0.0, 0.0], -5.5) > 1.4 && ev([0.0, 1.0, 0.0, 0.0], -0.5).abs() < 0.01);
        assert!(ev([0.0, 0.0, 1.0, 0.0], 0.0) > 0.7 && ev([0.0, 0.0, 1.0, 0.0], -4.0).abs() < 0.01);
        assert!(ev([0.0, 0.0, 0.0, 1.0], -9.0) > 1.4 && ev([0.0, 0.0, 0.0, 1.0], -3.0).abs() < 0.01);
        // Highlights at -100 bring two stops of headroom back below white.
        let z = Zones::new([-1.0, 0.0, 0.0, 0.0], 2.0);
        assert!(2.0 + z.global(2.0) < 0.0);
        // The local amounts use the same functions.
        let z = Zones::new([0.0; 4], 0.0);
        assert!((z.local(-5.5, &[0.0, 1.0, 0.0, 0.0]) - ev([0.0, 1.0, 0.0, 0.0], -5.5)).abs() < 1e-3);
    }

    #[test]
    fn curves_pass_through_their_points_without_overshoot() {
        let c = MonotoneCurve::new(&[[0.0, 0.0], [64.0, 40.0], [128.0, 128.0], [190.0, 220.0], [255.0, 255.0]]);
        assert!((c.eval(64.0 / 255.0) * 255.0 - 40.0).abs() < 1e-9 && (c.eval(0.0), c.eval(1.0)) == (0.0, 1.0));
        let v: Vec<f64> = (0..=1000).map(|i| c.eval(i as f64 / 1000.0)).collect();
        assert!(v.windows(2).all(|w| w[1] >= w[0]));
        let peak = MonotoneCurve::new(&[[0.0, 0.0], [100.0, 200.0], [255.0, 0.0]]);
        assert!((0..=1000).all(|i| peak.eval(i as f64 / 1000.0) <= 200.0 / 255.0 + 1e-9));
        let same = MonotoneCurve::new(&[[10.0, 5.0], [10.0, 50.0], [20.0, 60.0]]);
        assert!((same.eval(10.0 / 255.0) * 255.0 - 50.0).abs() < 1e-6);
    }

    #[test]
    fn the_parametric_curve_moves_only_its_region() {
        let p = DevelopParams { curve_darks: 60.0, ..Default::default() };
        let t = parametric(&p).unwrap();
        assert!(sample(&t, 0.37) > 0.4 && (sample(&t, 0.8) - 0.8).abs() < 1e-9);
        for v in [-100.0, 100.0] {
            let p = DevelopParams { curve_shadows: v, curve_darks: -v, curve_lights: v, curve_highlights: -v, ..Default::default() };
            let t = parametric(&p).unwrap();
            assert!(t.windows(2).all(|w| w[1] >= w[0]) && t[0] == 0.0 && t[256] == 1.0);
        }
        let id = root_table(|x| x);
        assert!((0..=100).all(|i| (id.get(i as f32 / 100.0) - i as f32 / 100.0).abs() < 1e-5));
    }

    #[test]
    fn the_toe_is_smooth_and_keeps_white() {
        assert!((toe(1.0, 0.02) - 1.0).abs() < 1e-5 && toe(0.0, 0.02).abs() < 1e-7);
        assert!(toe(0.01, 0.02) < 0.003 && (toe(0.5, 1e-7) - 0.5).abs() < 1e-5);
        assert!((0..100).all(|i| toe(i as f32 * 1e-3, 0.02) >= 0.0));
    }
}
