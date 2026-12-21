//! Size changes and rotation on float pixels.

use rayon::prelude::*;

use super::filter::transpose;
use super::geometry::{Geometry, remap};
use super::pixels::{Planes, rows_per_task};

/// The reconstruction filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kernel {
    Nearest,
    Bilinear,
    /// Cubic convolution with the parameter -0.5 (Catmull and Rom).
    Bicubic,
    /// The softer cubic filter of Mitchell and Netravali.
    Mitchell,
    /// A windowed sine with 3 lobes. It gives the sharpest result.
    Lanczos,
}

impl Kernel {
    pub const NAMES: &'static [&'static str] = &["nearest", "bilinear", "bicubic", "mitchell", "lanczos"];

    pub fn from_name(name: &str) -> Result<Self, String> {
        Ok(match name {
            "nearest" => Kernel::Nearest,
            "bilinear" => Kernel::Bilinear,
            "bicubic" => Kernel::Bicubic,
            "mitchell" => Kernel::Mitchell,
            "lanczos" => Kernel::Lanczos,
            _ => return Err(format!("Unknown filter `{name}`. Use one of: {}", Self::NAMES.join(", "))),
        })
    }

    fn support(self) -> f64 {
        match self {
            Kernel::Nearest => 0.5,
            Kernel::Bilinear => 1.0,
            Kernel::Bicubic | Kernel::Mitchell => 2.0,
            Kernel::Lanczos => 3.0,
        }
    }

    fn weight(self, x: f64) -> f64 {
        let x = x.abs();
        // The two-parameter family of cubic filters.
        let cubic = |b: f64, c: f64| {
            if x < 1.0 {
                ((12.0 - 9.0 * b - 6.0 * c) * x * x * x + (-18.0 + 12.0 * b + 6.0 * c) * x * x + 6.0 - 2.0 * b) / 6.0
            } else if x < 2.0 {
                ((-b - 6.0 * c) * x * x * x + (6.0 * b + 30.0 * c) * x * x + (-12.0 * b - 48.0 * c) * x + 8.0 * b + 24.0 * c) / 6.0
            } else {
                0.0
            }
        };
        let sinc = |x: f64| if x == 0.0 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
        match self {
            Kernel::Nearest => 1.0,
            Kernel::Bilinear => (1.0 - x).max(0.0),
            Kernel::Bicubic => cubic(0.0, 0.5),
            Kernel::Mitchell => cubic(1.0 / 3.0, 1.0 / 3.0),
            Kernel::Lanczos if x < 3.0 => sinc(x) * sinc(x / 3.0),
            Kernel::Lanczos => 0.0,
        }
    }
}

/// The source pixels and weights for one target pixel.
struct Weights {
    first: usize,
    values: Vec<f32>,
}

/// A smaller target size makes the filter wider, so it includes each source pixel.
fn weights(from: usize, to: usize, kernel: Kernel) -> Vec<Weights> {
    let scale = from as f64 / to as f64;
    if kernel == Kernel::Nearest {
        return (0..to).map(|i| Weights { first: (((i as f64 + 0.5) * scale) as usize).min(from - 1), values: vec![1.0] }).collect();
    }
    let wide = scale.max(1.0);
    let support = kernel.support() * wide;
    (0..to)
        .map(|i| {
            let center = (i as f64 + 0.5) * scale;
            let first = ((center - support + 0.5).max(0.0) as usize).min(from - 1);
            let end = ((center + support + 0.5) as usize).clamp(first + 1, from);
            let raw: Vec<f64> = (first..end).map(|x| kernel.weight((x as f64 + 0.5 - center) / wide)).collect();
            let sum: f64 = raw.iter().sum();
            Weights { first, values: raw.iter().map(|v| (v / sum) as f32).collect() }
        })
        .collect()
}

fn resize_rows(p: &Planes, w: usize, kernel: Kernel) -> Planes {
    if p.w == w {
        return p.clone();
    }
    let table = weights(p.w, w, kernel);
    let n = p.n;
    let mut out = Planes::new(w, p.h, n);
    let len = p.row_len();
    out.data.par_chunks_mut((w * n).max(1)).with_min_len(rows_per_task(w.max(p.w))).zip(p.data.par_chunks(len.max(1))).for_each(|(row, src)| {
        for (o, t) in row.chunks_exact_mut(n).zip(&table) {
            let mut sum = [0.0f64; 8];
            for (k, s) in t.values.iter().zip(src[t.first * n..].chunks_exact(n)) {
                for (sum, s) in sum.iter_mut().zip(s) {
                    *sum += *k as f64 * *s as f64;
                }
            }
            o.iter_mut().zip(sum).for_each(|(o, s)| *o = s as f32);
        }
    });
    out
}

/// Limits the overshoot of a filter with negative weights: alpha stays in 0..1, and a color
/// stays positive when the source has no negative value.
fn limit(p: &mut Planes, negative: bool) {
    let n = p.n;
    p.for_rows(|_, row| {
        for v in row.chunks_exact_mut(n) {
            v[n - 1] = v[n - 1].clamp(0.0, 1.0);
            if !negative {
                v[..n - 1].iter_mut().for_each(|c| *c = c.max(0.0));
            }
        }
    });
}

fn has_negative(p: &Planes) -> bool {
    p.data.par_chunks(1 << 14).any(|c| c.iter().any(|v| *v < 0.0))
}

/// Changes the size of an image with straight alpha.
pub fn resize(p: &Planes, w: usize, h: usize, kernel: Kernel) -> Planes {
    if p.data.is_empty() || w == 0 || h == 0 {
        return Planes::new(w, h, p.n);
    }
    let opaque = kernel == Kernel::Nearest || p.is_opaque();
    let mut src = p.clone();
    if !opaque {
        src.premultiply();
    }
    let wide = resize_rows(&src, w, kernel);
    let mut out = transpose(&resize_rows(&transpose(&wide), h, kernel));
    if kernel != Kernel::Nearest {
        if !opaque {
            out.unpremultiply();
        }
        limit(&mut out, has_negative(p));
    }
    out
}

/// The size of the rectangle that contains a rotated image.
pub fn rotated_size(w: usize, h: usize, degrees: f64) -> (usize, usize) {
    let (s, c) = degrees.to_radians().sin_cos();
    let size = |a: f64, b: f64| ((w as f64 * a.abs() + h as f64 * b.abs()) - 1e-6).ceil().max(1.0) as usize;
    (size(c, s), size(s, c))
}

/// Rotates an image with straight alpha clockwise around its center. The result has `w` by
/// `h` pixels, and the area outside the image is transparent. Multiples of 90 degrees move the pixels
/// without a filter.
pub fn rotate(p: &Planes, degrees: f64, w: usize, h: usize, kernel: Kernel) -> Planes {
    let turn = degrees.rem_euclid(360.0);
    let exact = match turn {
        0.0 => Some((Geometry::Shift(0, 0), p.w, p.h)),
        90.0 => Some((Geometry::Cw, p.h, p.w)),
        180.0 => Some((Geometry::Half, p.w, p.h)),
        270.0 => Some((Geometry::Ccw, p.h, p.w)),
        _ => None,
    };
    if let Some((g, tw, th)) = exact
        && (tw, th) == (w, h)
    {
        let data = remap(&p.data, p.n, (p.w as u32, p.h as u32), (w as u32, h as u32), g);
        return Planes { w, h, n: p.n, data };
    }
    let mut src = p.clone();
    src.premultiply();
    let n = p.n;
    let (sin, cos) = turn.to_radians().sin_cos();
    let mut out = Planes::new(w, h, n);
    let reach = kernel.support().ceil() as i64;
    let (cx, cy) = (p.w as f64 / 2.0, p.h as f64 / 2.0);
    out.for_rows(|y, row| {
        for (x, o) in row.chunks_exact_mut(n).enumerate() {
            let (dx, dy) = (x as f64 + 0.5 - w as f64 / 2.0, y as f64 + 0.5 - h as f64 / 2.0);
            // The position in the source, relative to the centers of the pixels.
            let (sx, sy) = (dx * cos + dy * sin + cx - 0.5, dy * cos - dx * sin + cy - 0.5);
            if sx < -(reach as f64) || sy < -(reach as f64) || sx > p.w as f64 + reach as f64 || sy > p.h as f64 + reach as f64 {
                continue;
            }
            let inside = |x: i64, y: i64| x >= 0 && y >= 0 && x < p.w as i64 && y < p.h as i64;
            if kernel == Kernel::Nearest {
                let (ix, iy) = ((sx + 0.5).floor() as i64, (sy + 0.5).floor() as i64);
                if inside(ix, iy) {
                    o.copy_from_slice(src.pixel(ix as usize, iy as usize));
                }
                continue;
            }
            let (x0, y0) = (sx.floor() as i64 - reach + 1, sy.floor() as i64 - reach + 1);
            let count = 2 * reach as usize;
            let axis = |s: f64, first: i64| {
                let mut k = [0.0f64; 6];
                k.iter_mut().take(count).enumerate().for_each(|(i, k)| *k = kernel.weight(s - (first + i as i64) as f64));
                let sum: f64 = k.iter().sum();
                k.map(|v| v / sum)
            };
            let (kx, ky) = (axis(sx, x0), axis(sy, y0));
            let mut sum = [0.0f64; 8];
            for (j, ky) in ky.iter().take(count).enumerate() {
                for (i, kx) in kx.iter().take(count).enumerate() {
                    let (px, py) = (x0 + i as i64, y0 + j as i64);
                    // Pixels outside are transparent, so the edge of the image is smooth.
                    if inside(px, py) {
                        let k = kx * ky;
                        for (s, v) in sum.iter_mut().zip(src.pixel(px as usize, py as usize)) {
                            *s += k * *v as f64;
                        }
                    }
                }
            }
            o.iter_mut().zip(sum).for_each(|(o, s)| *o = s as f32);
        }
    });
    out.unpremultiply();
    limit(&mut out, has_negative(p));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::deep::palette::hash2;

    const ALL: [Kernel; 5] = [Kernel::Nearest, Kernel::Bilinear, Kernel::Bicubic, Kernel::Mitchell, Kernel::Lanczos];

    fn ramp(w: usize, h: usize) -> Planes {
        let mut p = Planes::new(w, h, 4);
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                p.data[i..i + 4].copy_from_slice(&[0.1 + 0.8 * x as f32 / w as f32, 0.2 + 0.5 * y as f32 / h as f32, 0.5, 1.0]);
            }
        }
        p
    }

    #[test]
    fn each_filter_keeps_a_flat_color_and_the_size_is_correct() {
        for k in ALL {
            assert_eq!(Kernel::from_name(Kernel::NAMES[ALL.iter().position(|a| *a == k).unwrap()]).unwrap(), k);
            let p = Planes { w: 31, h: 17, n: 5, data: vec![0.42; 31 * 17 * 5] };
            for (w, h) in [(7, 5), (31, 17), (90, 33), (1, 1), (200, 1)] {
                let r = resize(&p, w, h, k);
                assert_eq!((r.w, r.h, r.data.len()), (w, h, w * h * 5));
                assert!(r.data.iter().all(|v| (v - 0.42).abs() < 1e-5), "{k:?} {w}x{h}");
            }
        }
        assert!(Kernel::from_name("soft").is_err());
    }

    #[test]
    fn a_linear_ramp_stays_linear() {
        for k in [Kernel::Bilinear, Kernel::Bicubic, Kernel::Mitchell] {
            let r = resize(&ramp(60, 40), 150, 100, k);
            for x in 12..138 {
                let want = 0.1 + 0.8 * ((x as f32 + 0.5) * 0.4 - 0.5) / 60.0;
                assert!((r.pixel(x, 50)[0] - want).abs() < 2e-4, "{k:?} {x}: {} {want}", r.pixel(x, 50)[0]);
            }
        }
        // A smaller image keeps the mean value.
        let small = resize(&ramp(60, 40), 6, 4, Kernel::Lanczos);
        assert!((small.data.iter().step_by(4).sum::<f32>() / 24.0 - 0.4933).abs() < 2e-3);
    }

    #[test]
    fn transparent_pixels_do_not_change_the_color() {
        let mut p = Planes::new(16, 16, 4);
        for y in 0..16 {
            for x in 0..16 {
                let i = (y * 16 + x) * 4;
                p.data[i..i + 4].copy_from_slice(&if x < 8 { [0.9, 0.3, 0.1, 1.0] } else { [0.0, 1.0, 0.0, 0.0] });
            }
        }
        for k in [Kernel::Bilinear, Kernel::Bicubic, Kernel::Lanczos] {
            for r in [resize(&p, 40, 40, k), resize(&p, 5, 5, k), rotate(&p, 33.0, 24, 24, k)] {
                for v in r.data.chunks_exact(4).filter(|v| v[3] > 0.02) {
                    assert!((v[0] - 0.9).abs() < 1e-3 && (v[1] - 0.3).abs() < 1e-3, "{k:?} {v:?}");
                }
                assert!(r.data.chunks_exact(4).all(|v| (0.0..=1.0).contains(&v[3])));
            }
        }
    }

    #[test]
    fn right_angles_are_exact() {
        let mut p = Planes::new(9, 5, 4);
        p.data.iter_mut().enumerate().for_each(|(i, v)| *v = hash2(i as u32, 0, 0) as f32 / u32::MAX as f32);
        assert_eq!([0.0, 90.0, 180.0, 270.0, 30.0].map(|d| rotated_size(9, 5, d)), [(9, 5), (5, 9), (9, 5), (5, 9), (11, 9)]);
        let mut q = p.clone();
        for _ in 0..4 {
            q = rotate(&q, 90.0, q.h, q.w, Kernel::Bicubic);
        }
        assert_eq!(q, p);
        assert_eq!(rotate(&rotate(&p, 90.0, 5, 9, Kernel::Lanczos), -90.0, 9, 5, Kernel::Lanczos), p);
        let cw = rotate(&p, 90.0, 5, 9, Kernel::Bicubic);
        assert_eq!(cw.pixel(4, 0), p.pixel(0, 0), "the top left corner moves to the top right");
        assert_eq!(rotate(&p, 180.0, 9, 5, Kernel::Bicubic).pixel(8, 4), p.pixel(0, 0));
    }

    #[test]
    fn a_rotation_moves_a_ramp_to_the_correct_place() {
        let p = ramp(80, 80);
        let (w, h) = rotated_size(80, 80, 30.0);
        let r = rotate(&p, 30.0, w, h, Kernel::Bicubic);
        let (s, c) = 30f64.to_radians().sin_cos();
        for (dx, dy) in [(0.5, 0.5), (12.5, -7.5), (-20.5, 9.5), (3.5, 25.5)] {
            // A point of the source moves clockwise on the screen, where y goes down.
            let (tx, ty) = (dx * c - dy * s, dx * s + dy * c);
            let (x, y) = ((tx + w as f64 / 2.0 - 0.5).round() as usize, (ty + h as f64 / 2.0 - 0.5).round() as usize);
            let want = 0.1 + 0.8 * (dx as f32 + 39.5) / 80.0;
            assert!((r.pixel(x, y)[0] - want).abs() < 0.012, "{} {want}", r.pixel(x, y)[0]);
        }
        assert_eq!(r.pixel(0, 0)[3], 0.0);
    }
}
