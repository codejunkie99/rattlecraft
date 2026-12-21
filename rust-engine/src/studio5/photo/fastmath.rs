//! Fast versions of `log2`, `exp2`, `cbrt` and `atan2` for pixel loops.
//!
//! The functions have no branches and no library calls, so the compiler can use vector
//! instructions. The tests state the largest error of each function.

/// Base-2 logarithm. The absolute error is below 3e-6 for normal numbers. Zero gives about -127.
#[inline(always)]
pub fn log2(x: f32) -> f32 {
    // Split x into 2^e * m with m between sqrt(0.5) and sqrt(2), so that the series converges fast.
    let bits = x.to_bits();
    let i = bits.wrapping_sub(0x3f35_04f3) as i32;
    let e = i >> 23;
    let m = f32::from_bits(bits.wrapping_sub((e << 23) as u32));
    let f = (m - 1.0) / (m + 1.0);
    let s = f * f;
    let p = ((0.412_198_6 * s + 0.577_078_04) * s + 0.961_796_7) * s + 2.885_390_1;
    e as f32 + f * p
}

/// 2 to the power of `x`. The relative error is below 3e-7. The input is limited to -126..126.
#[inline(always)]
pub fn exp2(x: f32) -> f32 {
    const ROUND: f32 = 12_582_912.0; // 1.5 * 2^23: adding it rounds to a whole number
    let x = x.clamp(-126.0, 126.0);
    let t = x + ROUND;
    let i = t.to_bits().wrapping_sub(ROUND.to_bits());
    let f = (x - (t - ROUND)) * std::f32::consts::LN_2;
    let p = 1.0 + f * (1.0 + f * (0.5 + f * (0.166_666_67 + f * (0.041_666_668 + f * (0.008_333_334 + f * 0.001_388_888_9)))));
    f32::from_bits(p.to_bits().wrapping_add(i << 23))
}

/// Cube root that keeps the sign. The relative error is below 2e-6.
#[inline(always)]
pub fn cbrt(x: f32) -> f32 {
    exp2(log2(x.abs()) * (1.0 / 3.0)).copysign(x)
}

/// Angle of the vector (x, y) in radians, -pi to pi. The absolute error is below 1.2e-5.
#[inline(always)]
pub fn atan2(y: f32, x: f32) -> f32 {
    let (ax, ay) = (x.abs(), y.abs());
    let (lo, hi) = (ax.min(ay), ax.max(ay));
    let a = lo / (hi + 1e-30);
    let s = a * a;
    let p = ((((-0.011_719_1 * s + 0.052_647_2) * s - 0.116_428_7) * s + 0.193_540_3) * s - 0.332_623_47) * s + 0.999_977_26;
    let r = p * a;
    let r = if ay > ax { std::f32::consts::FRAC_PI_2 - r } else { r };
    let r = if x < 0.0 { std::f32::consts::PI - r } else { r };
    r.copysign(y)
}

/// Smooth step from 0 at `e0` to 1 at `e1`. `e0` can be larger than `e1`.
#[inline(always)]
pub fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline(always)]
pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// A table of a function on the square root scale: entry `i` holds `f((i / scale)^2)`.
///
/// The square root gives the shadows many entries, as the eye needs it. Linear interpolation
/// between the entries makes the table almost exact for smooth tone curves.
#[derive(Clone, Debug)]
pub struct SqrtLut {
    t: Vec<f32>,
    scale: f32,
}

impl SqrtLut {
    /// Tabulates `f` for inputs from 0 to `max` with `n` steps.
    pub fn new(n: usize, max: f32, f: impl Fn(f32) -> f32) -> Self {
        let scale = n as f32 / max.sqrt();
        let t = (0..=n + 1)
            .map(|i| {
                let u = i as f32 / scale;
                f(u * u)
            })
            .collect();
        Self { t, scale }
    }

    /// Values below 0 give `f(0)`. Values above the maximum continue with the last slope.
    #[inline(always)]
    pub fn get(&self, x: f32) -> f32 {
        let u = x.max(0.0).sqrt() * self.scale;
        let i = (u as usize).min(self.t.len() - 2);
        let a = self.t[i];
        a + (self.t[i + 1] - a) * (u - i as f32)
    }
}

/// A table of a function on 0..1 with linear interpolation. Inputs outside give the end values.
#[derive(Clone, Debug)]
pub struct UnitLut {
    t: Vec<f32>,
}

impl UnitLut {
    pub fn new(n: usize, f: impl Fn(f32) -> f32) -> Self {
        Self { t: (0..=n).map(|i| f(i as f32 / n as f32)).chain(std::iter::once(f(1.0))).collect() }
    }

    #[inline(always)]
    pub fn get(&self, x: f32) -> f32 {
        let u = x.clamp(0.0, 1.0) * (self.t.len() - 2) as f32;
        let i = u as usize;
        let a = self.t[i];
        a + (self.t[i + 1] - a) * (u - i as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fast_functions_stay_inside_their_error_limits() {
        let (mut el, mut ee, mut ec, mut ea) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for i in 0..200_000 {
            let x = 1e-6f32 * 1.000_15f32.powi(i % 150_000);
            el = el.max((log2(x) as f64 - (x as f64).log2()).abs());
            ec = ec.max((cbrt(x) as f64 / (x as f64).cbrt() - 1.0).abs());
            let y = (i as f32 / 200_000.0 - 0.5) * 60.0;
            ee = ee.max((exp2(y) as f64 / (y as f64).exp2() - 1.0).abs());
            let a = (i as f32 / 200_000.0 - 0.5) * 6.28;
            let (s, c) = a.sin_cos();
            let d = (atan2(s * x, c * x) as f64 - (s as f64).atan2(c as f64)).abs();
            ea = ea.max(d.min((d - std::f64::consts::TAU).abs()));
        }
        assert!(el < 3e-6, "log2 {el}");
        assert!(ee < 3e-7, "exp2 {ee}");
        assert!(ec < 2e-6, "cbrt {ec}");
        assert!(ea < 1.2e-5, "atan2 {ea}");
        assert_eq!(cbrt(-8.0).round(), -2.0);
        assert!(cbrt(0.0).abs() < 1e-12 && atan2(0.0, 0.0).abs() < 1e-6);
        assert!(exp2(1e9).is_finite() && exp2(-1e9) >= 0.0);
    }

    #[test]
    fn tables_interpolate_and_handle_values_outside() {
        let l = SqrtLut::new(4096, 4.0, |x| x * 2.0);
        for x in [0.0f32, 1e-5, 0.3, 1.0, 3.9] {
            assert!((l.get(x) - 2.0 * x).abs() < 1e-5, "{x}");
        }
        assert_eq!(l.get(-1.0), 0.0);
        assert!(l.get(9.0) > 8.0 && l.get(f32::NAN).is_finite());
        let u = UnitLut::new(256, |x| x * x);
        assert_eq!((u.get(-3.0), u.get(1.0), u.get(7.0)), (0.0, 1.0, 1.0));
        assert!((u.get(0.5) - 0.25).abs() < 1e-5);
    }
}
