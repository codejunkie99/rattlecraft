//! Random numbers that depend only on the position and on a seed. The result of a filter then
//! does not depend on the order of the pixels or on the number of threads.

use std::sync::LazyLock;

/// Mixes the bits of a number, so that near numbers give results without a visible relation.
#[inline(always)]
pub fn mix(mut h: u32) -> u32 {
    h = (h ^ (h >> 16)).wrapping_mul(0x21F0_AAAD);
    h = (h ^ (h >> 15)).wrapping_mul(0x735A_2D97);
    h ^ (h >> 15)
}

/// A random number for a list of keys.
pub fn hash(keys: &[i32]) -> u32 {
    keys.iter().fold(0x6A09_E667, |h, k| mix(h ^ (*k as u32).wrapping_mul(0x9E37_79B1)).wrapping_add(0x3C6E_F372))
}

/// Like [`hash`], as a number from 0 (included) to 1 (not included).
pub fn unit(keys: &[i32]) -> f32 {
    to_unit(hash(keys))
}

#[inline(always)]
pub fn to_unit(h: u32) -> f32 {
    (h >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// The random numbers of one row of an image. `channel` separates independent numbers for the
/// same pixel.
#[derive(Clone, Copy)]
pub struct Row(u32);

impl Row {
    pub fn new(seed: u32, y: i32, channel: i32) -> Self {
        Row(hash(&[seed as i32, y, channel]))
    }

    #[inline(always)]
    pub fn bits(self, x: i32) -> u32 {
        mix((x as u32).wrapping_mul(0x9E37_79B1) ^ self.0)
    }

    /// From 0 (included) to 1 (not included).
    #[inline(always)]
    pub fn unit(self, x: i32) -> f32 {
        to_unit(self.bits(x))
    }

    /// From -1 to 1, with the same probability for each value.
    #[inline(always)]
    pub fn signed(self, x: i32) -> f32 {
        self.unit(x) * 2.0 - 1.0
    }

    /// A normal distribution with the mean value 0 and the standard deviation 1. The largest
    /// value is 3.7.
    #[inline(always)]
    pub fn normal(self, x: i32) -> f32 {
        normal(self.bits(x))
    }
}

const STEPS: usize = 4096;

/// Converts random bits to a normal distribution with a table of the inverse function.
#[inline(always)]
pub fn normal(bits: u32) -> f32 {
    static TABLE: LazyLock<[f32; STEPS + 1]> =
        LazyLock::new(|| std::array::from_fn(|i| inverse_normal((i as f64).clamp(0.5, STEPS as f64 - 0.5) / STEPS as f64) as f32));
    let t = &*TABLE;
    let i = (bits >> 20) as usize;
    let f = (bits & 0xF_FFFF) as f32 / 1_048_576.0;
    t[i] + (t[i + 1] - t[i]) * f
}

/// The inverse of the normal distribution function (the rational approximation of P. Acklam).
fn inverse_normal(p: f64) -> f64 {
    const A: [f64; 6] =
        [-39.69683028665376, 220.9460984245205, -275.9285104469687, 138.357751867269, -30.66479806614716, 2.506628277459239];
    const B: [f64; 5] = [-54.47609879822406, 161.5858368580409, -155.6989798598866, 66.80131188771972, -13.28068155288572];
    const C: [f64; 6] =
        [-0.007784894002430293, -0.3223964580411365, -2.400758277161838, -2.549732539343734, 4.374664141464968, 2.938163982698783];
    const D: [f64; 4] = [0.007784695709041462, 0.3224671290700398, 2.445134137142996, 3.754408661907416];
    let poly = |c: &[f64], x: f64| c.iter().fold(0.0, |s, k| s * x + k);
    let tail = |q: f64| poly(&C, q) / (poly(&D, q) * q + 1.0);
    if p < 0.02425 {
        tail((-2.0 * p.ln()).sqrt())
    } else if p > 1.0 - 0.02425 {
        -tail((-2.0 * (1.0 - p).ln()).sqrt())
    } else {
        let q = p - 0.5;
        let r = q * q;
        poly(&A, r) * q / (poly(&B, r) * r + 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_distributions_have_the_right_mean_and_deviation() {
        let (mut u, mut n) = ([0.0f64; 2], [0.0f64; 2]);
        let mut near = 0.0f64;
        let count = 200_000;
        for i in 0..count {
            let r = Row::new(5, i / 500, 0);
            let (a, b) = (r.signed(i % 500) as f64, r.normal(i % 500) as f64);
            u = [u[0] + a, u[1] + a * a];
            n = [n[0] + b, n[1] + b * b];
            near += b * Row::new(5, i / 500 + 1, 0).normal(i % 500) as f64;
        }
        let k = count as f64;
        assert!((u[0] / k).abs() < 0.01 && (u[1] / k - 1.0 / 3.0).abs() < 0.01, "{u:?}");
        assert!((n[0] / k).abs() < 0.01 && (n[1] / k - 1.0).abs() < 0.02, "{n:?}");
        assert!((near / k).abs() < 0.01, "two rows are independent");
    }

    #[test]
    fn the_inverse_normal_function_has_known_values() {
        for (p, x) in [(0.5, 0.0), (0.975, 1.959964), (0.025, -1.959964), (0.99865, 2.99998), (0.001, -3.090232)] {
            assert!((inverse_normal(p) - x).abs() < 1e-4, "{p}");
        }
    }
}
