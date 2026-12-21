//! Resampling for thumbnails, web assets, favicons and previews.
//!
//! The functions work with premultiplied alpha, so the color of transparent pixels does not
//! bleed into the edges. A smaller result uses a wider kernel, so fine detail does not alias.

use rayon::prelude::*;

use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::Surface;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kernel {
    /// The nearest pixel, for pixel art.
    Nearest,
    Bilinear,
    /// Catmull-Rom cubic.
    Bicubic,
    /// Lanczos with three lobes.
    Lanczos,
}

pub const KERNELS: &[&str] = &["nearest", "bilinear", "bicubic", "lanczos"];

impl Kernel {
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "nearest" => Self::Nearest,
            "bilinear" => Self::Bilinear,
            "bicubic" => Self::Bicubic,
            "lanczos" => Self::Lanczos,
            _ => return None,
        })
    }

    fn radius(self) -> f64 {
        match self {
            Self::Nearest => 0.5,
            Self::Bilinear => 1.0,
            Self::Bicubic => 2.0,
            Self::Lanczos => 3.0,
        }
    }

    fn at(self, x: f64) -> f64 {
        let x = x.abs();
        match self {
            Self::Nearest => (x <= 0.5) as u8 as f64,
            Self::Bilinear => (1.0 - x).max(0.0),
            Self::Bicubic if x < 1.0 => (1.5 * x - 2.5) * x * x + 1.0,
            Self::Bicubic if x < 2.0 => ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0,
            Self::Lanczos if x < 1e-9 => 1.0,
            Self::Lanczos if x < 3.0 => {
                let p = std::f64::consts::PI * x;
                3.0 * p.sin() * (p / 3.0).sin() / (p * p)
            }
            _ => 0.0,
        }
    }
}

/// For each output position: the first input position and the weights.
fn weights(src: u32, dst: u32, kernel: Kernel) -> Vec<(usize, Vec<f32>)> {
    let step = src as f64 / dst as f64;
    if kernel == Kernel::Nearest {
        return (0..dst).map(|i| ((((i as f64 + 0.5) * step) as usize).min(src as usize - 1), vec![1.0])).collect();
    }
    let stretch = step.max(1.0);
    let radius = kernel.radius() * stretch;
    (0..dst)
        .map(|i| {
            let center = (i as f64 + 0.5) * step;
            let first = (center - radius).floor().max(0.0) as usize;
            let last = ((center + radius).ceil() as usize).min(src as usize);
            let mut w: Vec<f64> = (first..last).map(|j| kernel.at((j as f64 + 0.5 - center) / stretch)).collect();
            let sum: f64 = w.iter().sum();
            if sum.abs() < 1e-9 {
                w.fill(1.0 / (last - first) as f64);
            } else {
                w.iter_mut().for_each(|v| *v /= sum);
            }
            (first, w.into_iter().map(|v| v as f32).collect())
        })
        .collect()
}

/// Resamples `src` to `w` x `h` pixels. The size is limited to 1..=16384.
pub fn resize(src: &Surface, w: u32, h: u32, kernel: Kernel) -> Surface {
    let (w, h) = (w.clamp(1, MAX_DIM), h.clamp(1, MAX_DIM));
    if (w, h) == (src.w, src.h) {
        return src.clone_surface();
    }
    let mut out = Surface::blank(w, h);
    let columns = weights(src.w, w, kernel);
    let rows = weights(src.h, h, kernel);
    let mut wide = vec![[0f32; 4]; w as usize * src.h as usize];
    wide.par_chunks_mut(w as usize).zip(src.data.par_chunks_exact(src.w as usize * 4)).for_each(|(dst, line)| {
        for (d, (first, ws)) in dst.iter_mut().zip(&columns) {
            for (p, k) in line[first * 4..].chunks_exact(4).zip(ws) {
                let a = p[3] as f32 * k;
                d[0] += p[0] as f32 * a;
                d[1] += p[1] as f32 * a;
                d[2] += p[2] as f32 * a;
                d[3] += a;
            }
        }
    });
    out.data.par_chunks_exact_mut(w as usize * 4).zip(&rows).for_each(|(dst, (first, ws))| {
        let mut sum = vec![[0f32; 4]; w as usize];
        for (line, k) in wide[first * w as usize..].chunks_exact(w as usize).zip(ws) {
            for (s, p) in sum.iter_mut().zip(line) {
                for c in 0..4 {
                    s[c] += p[c] * k;
                }
            }
        }
        for (d, s) in dst.chunks_exact_mut(4).zip(&sum) {
            if s[3] >= 0.5 {
                for c in 0..3 {
                    d[c] = (s[c] / s[3] + 0.5).clamp(0.0, 255.0) as u8;
                }
                d[3] = (s[3] + 0.5).min(255.0) as u8;
            }
        }
    });
    out
}

/// The largest size inside `max` x `max` with the proportions of `w` x `h`. Never larger than
/// the input.
pub fn fit(w: u32, h: u32, max: u32) -> (u32, u32) {
    let long = w.max(h).max(1);
    if long <= max {
        return (w.max(1), h.max(1));
    }
    let side = |v: u32| ((v as u64 * max as u64 + long as u64 / 2) / long as u64).max(1) as u32;
    (side(w), side(h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    #[test]
    fn a_flat_color_stays_flat_and_transparent_color_does_not_bleed() {
        for kernel in [Kernel::Nearest, Kernel::Bilinear, Kernel::Bicubic, Kernel::Lanczos] {
            let flat = Surface::new(37, 19, Rgba8::new(10, 200, 90, 255));
            for (w, h) in [(1, 1), (5, 40), (37, 7), (90, 19), (200, 3)] {
                let r = resize(&flat, w, h, kernel);
                assert_eq!((r.w, r.h), (w, h));
                assert!(r.data.chunks_exact(4).all(|p| p == [10, 200, 90, 255]), "{kernel:?} {w}x{h}");
            }
            // The left half is red. The right half is transparent green.
            let mut s = Surface::new(40, 8, Rgba8::new(255, 0, 0, 255));
            for y in 0..8 {
                (20..40).for_each(|x| s.set_pixel(x, y, Rgba8::new(0, 255, 0, 0)));
            }
            let r = resize(&s, 13, 5, kernel);
            for p in r.data.chunks_exact(4).filter(|p| p[3] > 0) {
                assert_eq!(p[..3], [255, 0, 0], "{kernel:?}");
            }
            assert_eq!((r.get_pixel(0, 2).a, r.get_pixel(12, 2).a), (255, 0));
        }
    }

    #[test]
    fn a_smaller_picture_has_the_mean_of_the_source() {
        let mut s = Surface::blank(64, 64);
        for y in 0..64 {
            for x in 0..64 {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                s.set_pixel(x, y, Rgba8::new(v, v, v, 255));
            }
        }
        for kernel in [Kernel::Bilinear, Kernel::Bicubic, Kernel::Lanczos] {
            let r = resize(&s, 8, 8, kernel);
            assert!(r.data.chunks_exact(4).all(|p| (126..=129).contains(&p[0])), "{kernel:?}: a fine checkerboard becomes gray");
        }
        assert_eq!(fit(3000, 1000, 256), (256, 85));
        assert_eq!(fit(100, 50, 256), (100, 50));
        assert_eq!(fit(16384, 1, 256), (256, 1));
    }
}
