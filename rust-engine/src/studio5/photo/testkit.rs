//! Synthetic photos with an exact value at each position, for tests with a known truth.

use super::color::{Transfer, srgb_encode};
use super::plane::Plane;
use crate::rt_core::raster::Surface;

fn hash(x: i64, y: i64, seed: u32) -> f32 {
    let mut v = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ seed.wrapping_mul(0xC2B2_AE3D);
    v = (v ^ (v >> 15)).wrapping_mul(0x2C1B_3C6D);
    v = (v ^ (v >> 12)).wrapping_mul(0x297A_2D39);
    ((v ^ (v >> 15)) >> 8) as f32 / 16_777_216.0
}

/// Smooth random values 0..1 with one cell per unit.
fn noise(x: f64, y: f64, seed: u32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let f = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v) = (f((x - ix) as f32), f((y - iy) as f32));
    let (ix, iy) = (ix as i64, iy as i64);
    let (a, b) = (hash(ix, iy, seed), hash(ix + 1, iy, seed));
    let (c, d) = (hash(ix, iy + 1, seed), hash(ix + 1, iy + 1, seed));
    let (p, q) = (a + (b - a) * u, c + (d - c) * u);
    p + (q - p) * v
}

/// A scene with surfaces, edges and texture. The smallest details have a size of about 3 units,
/// so an image with one pixel per unit shows them without aliasing.
#[derive(Clone, Copy)]
pub struct Scene(pub u32);

impl Scene {
    /// Linear sRGB light at a position. The values are between 0.01 and 1.
    pub fn at(&self, x: f64, y: f64) -> [f32; 3] {
        let s = self.0.wrapping_mul(97);
        let n = |size: f64, k: u32| noise(x / size, y / size, s.wrapping_add(k));
        let base = 0.5 * n(140.0, 1) + 0.25 * n(47.0, 2) + 0.25 * n(17.0, 3);
        let texture = 0.6 * n(7.0, 4) + 0.4 * n(3.7, 5) - 0.5;
        // Patches with hard edges come from a threshold of another noise.
        let edge = |v: f32, t: f32, w: f32| ((v - t) / w + 0.5).clamp(0.0, 1.0);
        let patch = edge(n(38.0, 6), 0.55, 0.035);
        let dark = edge(n(29.0, 7), 0.62, 0.045);
        let v = (0.14 + 0.62 * base + 0.24 * texture) * (1.0 - 0.55 * dark) + 0.28 * patch;
        let (c, d) = (n(60.0, 8) - 0.5, n(75.0, 9) - 0.5);
        let k = 0.55 + 0.6 * patch;
        [v * (1.0 + k * c), v * (1.0 - 0.3 * k * c + 0.4 * k * d), v * (1.0 - 0.9 * k * d)].map(|v| v.clamp(0.1, 1.0).powi(2))
    }

    /// Linear planes of an image. `map` gives the scene position of each pixel.
    pub fn planes(&self, w: usize, h: usize, map: impl Fn(f64, f64) -> (f64, f64) + Sync) -> [Plane; 3] {
        std::array::from_fn(|k| {
            Plane::from_fn(w, h, |x, y| {
                let (u, v) = map(x as f64, y as f64);
                self.at(u, v)[k]
            })
        })
    }

    /// An 8-bit image. `light` changes the linear values before the encoding.
    pub fn surface(&self, w: usize, h: usize, map: impl Fn(f64, f64) -> (f64, f64) + Sync, light: impl Fn(f64, f64, f32) -> f32 + Sync) -> Surface {
        let p = self.planes(w, h, map);
        let mut s = Surface::blank(w as u32, h as u32);
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                for k in 0..3 {
                    let v = light(x as f64, y as f64, p[k].at(x, y)).clamp(0.0, 1.0);
                    s.data[i + k] = (srgb_encode(v as f64) * 255.0).round() as u8;
                }
                s.data[i + 3] = 255;
            }
        }
        s
    }

    pub fn image(&self, w: usize, h: usize) -> Surface {
        self.surface(w, h, |x, y| (x, y), |_, _, v| v)
    }
}

/// Peak signal to noise ratio in dB of two 8-bit images. The function compares the pixels that
/// are opaque in both images and at least `border` pixels away from the edge.
pub fn psnr(a: &Surface, b: &Surface, border: u32) -> f64 {
    assert_eq!((a.w, a.h), (b.w, b.h));
    let (mut e, mut n) = (0.0f64, 0.0f64);
    for y in border..a.h - border {
        for x in border..a.w - border {
            let i = ((y * a.w + x) * 4) as usize;
            if a.data[i + 3] == 255 && b.data[i + 3] == 255 {
                for k in 0..3 {
                    e += (a.data[i + k] as f64 - b.data[i + k] as f64).powi(2);
                    n += 1.0;
                }
            }
        }
    }
    10.0 * (255.0 * 255.0 * n / e.max(1e-9)).log10()
}

/// Peak signal to noise ratio in dB of linear planes after the sRGB transfer curve.
pub fn psnr_planes(a: &[Plane; 3], b: &[Plane; 3], border: usize) -> f64 {
    let t = Transfer::get();
    let (w, h) = (a[0].w, a[0].h);
    let (mut e, mut n) = (0.0f64, 0.0f64);
    for k in 0..3 {
        for y in border..h - border {
            for x in border..w - border {
                e += (t.encode(a[k].at(x, y)) as f64 - t.encode(b[k].at(x, y)) as f64).powi(2);
                n += 1.0;
            }
        }
    }
    10.0 * (n / e.max(1e-12)).log10()
}

/// The shortest time of several runs in milliseconds. Other programs share the computer, so the
/// shortest time is the best estimate.
pub fn best_time(runs: usize, mut f: impl FnMut()) -> f64 {
    (0..runs)
        .map(|_| {
            let t = std::time::Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1000.0
        })
        .fold(f64::MAX, f64::min)
}
