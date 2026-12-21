//! Noise with a seed: the same position and seed always give the same value.

use std::sync::LazyLock;

use super::buf::{Img, Plane, blur_factor, convolve, enlarge, kernel, reduced_sigma, smear, smoothstep};

/// Mixes a grid position and a seed into 32 random bits.
#[inline(always)]
pub fn hash(x: i32, y: i32, seed: u32) -> u32 {
    let mut h = seed.wrapping_mul(0x9E37_79B1) ^ (x as u32).wrapping_mul(0x85EB_CA77) ^ (y as u32).wrapping_mul(0xC2B2_AE3D).rotate_left(16);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}

/// A uniform random number from 0 to 1 (1 is not included).
#[inline(always)]
pub fn rnd(x: i32, y: i32, seed: u32) -> f32 {
    (hash(x, y, seed) >> 8) as f32 * (1.0 / 16_777_216.0)
}

/// A random number with the mean 0 and the standard deviation 1. The sum of four bytes is
/// close to a normal distribution.
#[inline(always)]
pub fn normal(x: i32, y: i32, seed: u32) -> f32 {
    let h = hash(x, y, seed);
    let s = (h & 255) + ((h >> 8) & 255) + ((h >> 16) & 255) + (h >> 24);
    (s as f32 - 510.0) * (1.0 / 147.8)
}

/// Value noise from 0 to 1. One cell of the random grid is one unit.
#[inline]
pub fn value(x: f32, y: f32, seed: u32) -> f32 {
    let (xf, yf) = (x.floor(), y.floor());
    let (xi, yi) = (xf as i32, yf as i32);
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v) = (fade(x - xf), fade(y - yf));
    let (xj, yj) = (xi.wrapping_add(1), yi.wrapping_add(1));
    let top = rnd(xi, yi, seed) * (1.0 - u) + rnd(xj, yi, seed) * u;
    let bottom = rnd(xi, yj, seed) * (1.0 - u) + rnd(xj, yj, seed) * u;
    top * (1.0 - v) + bottom * v
}

/// Simplex noise from about -1 to 1. It has no visible grid direction.
#[inline]
pub fn simplex(x: f32, y: f32, seed: u32) -> f32 {
    const F: f32 = 0.366_025_42;
    const G: f32 = 0.211_324_87;
    let s = (x + y) * F;
    let (i, j) = ((x + s).floor(), (y + s).floor());
    let t = (i + j) * G;
    let (x0, y0) = (x - (i - t), y - (j - t));
    let (i1, j1) = if x0 > y0 { (1.0, 0.0) } else { (0.0, 1.0) };
    let (ii, jj) = (i as i32, j as i32);
    let corner = |dx: f32, dy: f32, a: i32, b: i32| {
        let t = 0.5 - dx * dx - dy * dy;
        if t <= 0.0 {
            return 0.0;
        }
        // Eight gradient directions are sufficient, because the falloff hides them.
        let h = hash(ii.wrapping_add(a), jj.wrapping_add(b), seed) >> 13;
        let (u, v) = if h & 4 == 0 { (dx, dy) } else { (dy, dx) };
        let g = (if h & 1 == 0 { u } else { -u }) + (if h & 2 == 0 { 0.5 * v } else { -0.5 * v });
        t * t * t * t * g
    };
    let sum = corner(x0, y0, 0, 0)
        + corner(x0 - i1 + G, y0 - j1 + G, i1 as i32, j1 as i32)
        + corner(x0 - 1.0 + 2.0 * G, y0 - 1.0 + 2.0 * G, 1, 1);
    sum * 88.0
}

/// Fractal noise from about -1 to 1: each octave has half the size and half the strength.
#[inline]
pub fn fbm(mut x: f32, mut y: f32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut amp, mut total) = (0.0, 1.0, 0.0);
    for i in 0..octaves {
        sum += simplex(x, y, seed.wrapping_add(i * 101)) * amp;
        total += amp;
        amp *= 0.5;
        x = x * 2.03 + 17.1;
        y = y * 2.03 - 9.7;
    }
    sum / total
}

/// Smooth random noise with the mean 0, the standard deviation 1 and a blob radius of about
/// `sigma` pixels. The work happens on a reduced grid, so a large size costs no extra time.
pub fn smooth_noise(w: usize, h: usize, sigma: f32, seed: u32) -> Plane {
    if !(sigma > 0.3) {
        return Plane::from_fn(w, h, |x, y| normal(x as i32, y as i32, seed));
    }
    let f = blur_factor(sigma);
    let (sw, sh) = (w.div_ceil(f), h.div_ceil(f));
    let k = kernel(if f == 1 { sigma } else { reduced_sigma(sigma, f) });
    let small = convolve(&Plane::from_fn(sw, sh, |x, y| normal(x as i32, y as i32, seed)), &k);
    // The variance of filtered white noise is the sum of the squared weights.
    let energy = |k: &[f32]| k[0] * k[0] + 2.0 * k[1..].iter().map(|v| v * v).sum::<f32>();
    let (gain, out) = if f == 1 {
        (1.0 / energy(&k), small)
    } else {
        // Variance of a Gaussian with the total sigma, measured in cells of the reduced grid.
        let s2 = reduced_sigma(sigma, f).powi(2) + 1.0 / 3.0;
        ((4.0 * std::f32::consts::PI * s2).sqrt(), enlarge(&small, w, h, f))
    };
    out.map(|v| v * gain)
}

/// The cumulative normal distribution. It turns normal noise into uniform noise, so that the
/// threshold `noise < coverage` covers exactly this part of the area.
static CDF: LazyLock<[f32; 258]> = LazyLock::new(|| {
    let mut t = [0.0; 258];
    let mut sum = 0.0;
    for (i, v) in t.iter_mut().enumerate() {
        *v = sum;
        let x = (i as f32 + 0.5) / 32.0 - 4.0;
        sum += (-0.5 * x * x).exp() / (2.0 * std::f32::consts::PI).sqrt() / 32.0;
    }
    t
});

#[inline(always)]
pub fn uniform(n: f32) -> f32 {
    let x = (n.clamp(-3.999, 3.999) + 4.0) * 32.0;
    let i = (x as usize).min(255);
    CDF[i] + (CDF[i + 1] - CDF[i]) * (x - i as f32)
}

/// Random strokes in one direction as uniform noise from 0 to 1. `length` and `width` are the
/// size of one stroke in pixels. A threshold gives strokes that cover this part of the area.
pub fn strokes(w: usize, h: usize, dir: (f32, f32), length: f32, width: f32, seed: u32) -> Plane {
    let sigma = width * 0.4;
    let run = |p: &Plane| {
        let p = if sigma > 0.35 { convolve(p, &kernel(sigma)) } else { p.clone() };
        smear(&p, dir, length * 0.5, 0.35)
    };
    // The response to one pixel gives the exact variance of the filtered noise.
    let r = ((length * 0.5).clamp(0.0, 512.0) + sigma.clamp(0.0, 64.0) * 3.0).ceil() as usize + 2;
    let probe = run(&Plane::from_fn(2 * r + 1, 2 * r + 1, |x, y| if x == r && y == r { 1.0 } else { 0.0 }));
    let energy: f32 = probe.v.iter().map(|v| v * v).sum();
    let gain = 1.0 / energy.max(1e-12).sqrt();
    let cdf = &*CDF;
    run(&Plane::from_fn(w, h, |x, y| normal(x as i32, y as i32, seed))).map(|v| {
        let x = ((v * gain).clamp(-3.999, 3.999) + 4.0) * 32.0;
        let i = (x as usize).min(255);
        cdf[i] + (cdf[i + 1] - cdf[i]) * (x - i as f32)
    })
}

/// Turns uniform noise into a mask that covers the part `cover` of the area. `soft` is the
/// width of the transition. A coverage of 0 gives no strokes, and 1 gives a full area.
#[inline(always)]
pub fn covered(noise: f32, cover: f32, soft: f32) -> f32 {
    let c = cover * (1.0 + 2.0 * soft) - soft;
    1.0 - smoothstep(c - soft, c + soft, noise)
}

/// Moves each sample position by smooth noise. `amount` is the typical distance in pixels.
pub fn displace(img: &Img, amount: f32, sigma: f32, seed: u32) -> Img {
    let nx = smooth_noise(img.w, img.h, sigma, seed);
    let ny = smooth_noise(img.w, img.h, sigma, seed ^ 0x5bd1_e995);
    Img::from_fn(img.w, img.h, |x, y| {
        img.sample(x as f32 + nx.get(x, y) * amount, y as f32 + ny.get(x, y) * amount)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(p: &Plane) -> (f32, f32) {
        let n = p.v.len() as f32;
        let mean = p.v.iter().sum::<f32>() / n;
        (mean, (p.v.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / n).sqrt())
    }

    #[test]
    fn smooth_noise_has_unit_deviation_at_all_sizes() {
        for sigma in [0.0, 0.8, 2.5, 7.0, 15.0] {
            let (mean, dev) = stats(&smooth_noise(700, 700, sigma, 5));
            assert!(mean.abs() < 0.15, "sigma {sigma}: mean {mean}");
            assert!((dev - 1.0).abs() < 0.12, "sigma {sigma}: deviation {dev}");
        }
    }

    #[test]
    fn a_threshold_on_strokes_covers_the_requested_area() {
        for (dir, len, width) in [((1.0, 0.0), 20.0, 1.0), ((0.6, 0.8), 12.0, 3.0), ((0.7071, -0.7071), 30.0, 2.0)] {
            let s = strokes(500, 500, dir, len, width, 3);
            for cover in [0.1, 0.35, 0.5, 0.8] {
                let part = s.v.iter().filter(|v| **v < cover).count() as f32 / s.v.len() as f32;
                assert!((part - cover).abs() < 0.03, "{dir:?} {len} {width}: {part} for {cover}");
            }
        }
        assert_eq!((covered(0.3, 0.0, 0.1), covered(0.999, 1.0, 0.1)), (0.0, 1.0));
    }

    #[test]
    fn noise_stays_in_its_range_and_depends_on_the_seed() {
        let mut range = (f32::MAX, f32::MIN);
        for i in 0..40_000 {
            let (x, y) = ((i % 200) as f32 * 0.173 - 11.0, (i / 200) as f32 * 0.211 - 17.0);
            let v = simplex(x, y, 9);
            range = (range.0.min(v), range.1.max(v));
            assert!((0.0..=1.0).contains(&value(x, y, 9)));
        }
        assert!(range.0 < -0.6 && range.1 > 0.6 && range.0 >= -1.05 && range.1 <= 1.05, "{range:?}");
        assert_ne!(hash(1, 2, 3), hash(2, 1, 3));
        assert_ne!(hash(1, 2, 3), hash(1, 2, 4));
        assert!((uniform(0.0) - 0.5).abs() < 1e-3, "the median of normal noise");
    }
}
