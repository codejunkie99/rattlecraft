//! Resampling of planes with a function that gives the source position of each pixel.
//!
//! Pixel centers are at whole numbers. A position that is not finite is outside of the image.

use rayon::prelude::*;

use super::linalg::Mat3;
use super::plane::{Plane, gaussian};

/// Weights of the Catmull-Rom spline for the four pixels around a position. `t` is the distance
/// from the second pixel.
#[inline(always)]
pub fn cubic(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [-0.5 * t3 + t2 - 0.5 * t, 1.5 * t3 - 2.5 * t2 + 1.0, -1.5 * t3 + 2.0 * t2 + 0.5 * t, 0.5 * t3 - 0.5 * t2]
}

/// Bicubic samples of several planes at one position. The border pixels repeat.
#[inline(always)]
pub fn sample<const N: usize>(src: &[&Plane; N], x: f32, y: f32) -> [f32; N] {
    let (w, h) = (src[0].w, src[0].h);
    // The limits keep the conversion to a whole number valid for all inputs.
    let x = x.clamp(-2.0, w as f32 + 1.0);
    let y = y.clamp(-2.0, h as f32 + 1.0);
    let (fx, fy) = (x.floor(), y.floor());
    let (wx, wy) = (cubic(x - fx), cubic(y - fy));
    let (ix, iy) = (fx as isize - 1, fy as isize - 1);
    if ix >= 0 && iy >= 0 && ix as usize + 4 <= w && iy as usize + 4 <= h {
        let start = iy as usize * w + ix as usize;
        return std::array::from_fn(|k| {
            let d = &src[k].data;
            let mut s = 0.0;
            for (j, wy) in wy.iter().enumerate() {
                let r = &d[start + j * w..][..4];
                s += wy * (r[0] * wx[0] + r[1] * wx[1] + r[2] * wx[2] + r[3] * wx[3]);
            }
            s
        });
    }
    std::array::from_fn(|k| {
        let mut s = 0.0;
        for (j, wy) in wy.iter().enumerate() {
            for (i, wx) in wx.iter().enumerate() {
                s += wx * wy * src[k].clamped(ix + i as isize, iy + j as isize);
            }
        }
        s
    })
}

/// How much of a pixel at this position is inside an image, 0..1.
#[inline(always)]
pub fn coverage(x: f32, y: f32, w: usize, h: usize) -> f32 {
    // This test is also false for a position that is not a number.
    if !(x > -1.0 && y > -1.0 && x < w as f32 && y < h as f32) {
        return 0.0;
    }
    let dx = (x + 1.0).min(w as f32 - x);
    let dy = (y + 1.0).min(h as f32 - y);
    dx.min(1.0) * dy.min(1.0)
}

/// Mutable rows of several planes with the same size.
pub fn rows_of<'a, const N: usize>(planes: &'a mut [Plane; N]) -> Vec<[&'a mut [f32]; N]> {
    let w = planes[0].w.max(1);
    let h = planes[0].h;
    let mut it: Vec<_> = planes.iter_mut().map(|p| p.data.chunks_mut(w)).collect();
    (0..h).map(|_| std::array::from_fn(|k| it[k].next().unwrap_or_default())).collect()
}

/// Resamples planes to a new image with the size `w` x `h`. `coords(y, xs, ys)` writes the
/// source positions of one output row. The second result is the part of each pixel that the
/// source covers.
pub fn warp<const N: usize>(
    src: &[&Plane; N],
    w: usize,
    h: usize,
    coords: impl Fn(usize, &mut [f32], &mut [f32]) + Sync,
) -> ([Plane; N], Plane) {
    let mut out: [Plane; N] = std::array::from_fn(|_| Plane::new(w, h, 0.0));
    let mut cover = Plane::new(w, h, 0.0);
    let (sw, sh) = (src[0].w, src[0].h);
    if w == 0 || h == 0 || sw == 0 || sh == 0 {
        return (out, cover);
    }
    rows_of(&mut out).into_par_iter().zip(cover.data.par_chunks_mut(w)).enumerate().for_each_init(
        || (vec![0.0f32; w], vec![0.0f32; w]),
        |(xs, ys), (y, (mut rows, cover))| {
            coords(y, xs, ys);
            for x in 0..w {
                let c = coverage(xs[x], ys[x], sw, sh);
                cover[x] = c;
                if c > 0.0 {
                    let v = sample(src, xs[x], ys[x]);
                    for (r, v) in rows.iter_mut().zip(v) {
                        r[x] = v;
                    }
                }
            }
        },
    );
    (out, cover)
}

/// Source positions of one output row for a homography from output to source pixels.
pub fn homography_row(m: &[f64; 9], y: usize, xs: &mut [f32], ys: &mut [f32]) {
    let y = y as f64;
    let (a, b, c) = (m[1] * y + m[2], m[4] * y + m[5], m[7] * y + m[8]);
    for (x, (u, v)) in xs.iter_mut().zip(ys.iter_mut()).enumerate() {
        let x = x as f64;
        let d = m[6] * x + c;
        // The sign of the denominator separates the points before and behind the camera.
        if d * m[8] > 1e-9 * m[8].abs() {
            *u = ((m[0] * x + a) / d) as f32;
            *v = ((m[3] * x + b) / d) as f32;
        } else {
            (*u, *v) = (f32::NAN, f32::NAN);
        }
    }
}

/// Resamples planes with a homography from output pixels to source pixels.
pub fn warp_homography<const N: usize>(src: &[&Plane; N], w: usize, h: usize, out_to_src: &Mat3) -> ([Plane; N], Plane) {
    let m = out_to_src.0;
    warp(src, w, h, |y, xs, ys| homography_row(&m, y, xs, ys))
}

/// Blurs planes before a reduction, so that fine patterns do not alias. `minify` is the number of
/// source pixels for each output pixel.
pub fn prefilter<const N: usize>(src: [Plane; N], minify: f32) -> [Plane; N] {
    if !minify.is_finite() || minify <= 1.15 {
        return src;
    }
    let sigma = 0.5 * (minify * minify - 1.0).sqrt();
    src.map(|p| gaussian(&p, sigma))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave(x: f64, y: f64) -> f32 {
        (0.5 + 0.2 * (x * 0.31).sin() + 0.2 * (y * 0.23 + x * 0.11).cos()) as f32
    }

    #[test]
    fn a_whole_pixel_shift_is_exact_and_a_partial_shift_is_accurate() {
        let src = Plane::from_fn(60, 40, |x, y| wave(x as f64, y as f64));
        let (o, c) = warp_homography(&[&src], 60, 40, &Mat3::translation(3.0, 2.0));
        assert_eq!(o[0].at(10, 10), src.at(13, 12));
        assert_eq!((c.at(10, 10), c.at(56, 10), c.at(57, 10), c.at(30, 39)), (1.0, 1.0, 0.0, 0.0));
        let (o, _) = warp_homography(&[&src], 60, 40, &Mat3::translation(0.5, 0.25));
        assert!((o[0].at(20, 20) - wave(20.5, 20.25)).abs() < 1e-3);
        let (same, c) = warp_homography(&[&src], 60, 40, &Mat3::IDENTITY);
        assert_eq!(same[0], src);
        assert!(c.data.iter().all(|v| *v == 1.0));
    }

    #[test]
    fn a_homography_samples_the_correct_position() {
        let src = Plane::from_fn(120, 90, |x, y| wave(x as f64, y as f64));
        let m = Mat3([1.02, 0.05, 4.0, -0.04, 0.98, 6.0, 4e-4, -2e-4, 1.0]);
        let (o, c) = warp_homography(&[&src], 100, 80, &m);
        for (x, y) in [(10usize, 10usize), (50, 40), (80, 60)] {
            let (u, v) = m.map(x as f64, y as f64).unwrap();
            assert!(c.at(x, y) == 1.0 && (o[0].at(x, y) - wave(u, v)).abs() < 2e-3, "{x} {y}");
        }
    }

    #[test]
    fn positions_outside_and_invalid_positions_give_no_coverage() {
        let src = Plane::new(8, 8, 1.0);
        let (o, c) = warp(&[&src], 4, 1, |_, xs, ys| {
            xs.copy_from_slice(&[f32::NAN, f32::INFINITY, -1e30, 3.0]);
            ys.fill(2.0);
        });
        assert_eq!(c.data, vec![0.0, 0.0, 0.0, 1.0]);
        assert_eq!(o[0].data, vec![0.0, 0.0, 0.0, 1.0]);
        // Points behind the horizon are outside.
        let m = Mat3([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, -0.5, 0.0, 1.0]);
        let (_, c) = warp_homography(&[&src], 8, 8, &m);
        assert!(c.at(0, 0) == 1.0 && c.at(3, 0) == 0.0);
        let (o, _) = warp(&[&Plane::default()], 3, 3, |_, _, _| {});
        assert_eq!(o[0].data.len(), 9);
    }

    #[test]
    fn the_prefilter_removes_patterns_that_alias() {
        let stripes = Plane::from_fn(64, 8, |x, _| (x % 2) as f32);
        let [p] = prefilter([stripes.clone()], 4.0);
        assert!((p.at(30, 4) - 0.5).abs() < 0.01);
        assert_eq!(prefilter([stripes.clone()], 1.0)[0], stripes);
    }
}
