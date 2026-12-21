//! A resampler for exports and placed images: Lanczos with 3 lobes, on premultiplied colors.
//!
//! The filter gets wider when the image becomes smaller, so all source pixels count. At the
//! edges the weights use only pixels of the image. An opaque image therefore stays opaque up
//! to its last pixel.

use rayon::prelude::*;

use super::canvas::copy_into;
use crate::rt_core::raster::Surface;

const LOBES: f64 = 3.0;

fn lanczos(x: f64) -> f64 {
    let x = x.abs();
    if x < 1e-9 {
        return 1.0;
    }
    if x >= LOBES {
        return 0.0;
    }
    let p = std::f64::consts::PI * x;
    LOBES * p.sin() * (p / LOBES).sin() / (p * p)
}

/// The source pixels and weights for one output pixel on one axis.
struct Tap {
    start: usize,
    weights: Vec<f32>,
    /// The part of the output pixel that the image covers.
    cover: f32,
}

/// Calculates the taps for `n` output pixels. The image has `len` source pixels, the size
/// `len * scale`, and starts at `at`.
fn taps(len: u32, scale: f64, at: f64, n: u32) -> Vec<Option<Tap>> {
    let end = at + len as f64 * scale;
    let stretch = (1.0 / scale).max(1.0);
    let reach = LOBES * stretch;
    (0..n)
        .map(|i| {
            let (a, b) = (i as f64, i as f64 + 1.0);
            let cover = b.min(end) - a.max(at);
            if cover <= 1e-6 {
                return None;
            }
            let center = ((a + 0.5 - at) / scale).clamp(0.0, len as f64);
            let first = (center - reach - 0.5).ceil().max(0.0) as usize;
            let last = ((center + reach - 0.5).floor().max(0.0) as usize).min(len as usize - 1);
            let first = first.min(last);
            let raw: Vec<f64> = (first..=last).map(|s| lanczos((s as f64 + 0.5 - center) / stretch)).collect();
            let sum: f64 = raw.iter().sum();
            let weights = if sum.abs() > 1e-9 {
                raw.iter().map(|w| (w / sum) as f32).collect()
            } else {
                vec![1.0 / raw.len() as f32; raw.len()]
            };
            Some(Tap { start: first, weights, cover: cover.min(1.0) as f32 })
        })
        .collect()
}

/// Draws `src` with the scale `(sx, sy)` at `(dx, dy)` into a new surface of `w` x `h` pixels.
/// An invalid scale gives an empty surface.
pub fn place(src: &Surface, (sx, sy): (f64, f64), (dx, dy): (f64, f64), w: u32, h: u32) -> Surface {
    let mut out = Surface::blank(w, h);
    let valid = |v: f64| v.is_finite() && v > 1e-6 && v < 1e6;
    if !valid(sx) || !valid(sy) || !dx.is_finite() || !dy.is_finite() || src.w == 0 || src.h == 0 {
        return out;
    }
    let whole = |v: f64| v.fract() == 0.0 && v.abs() < 1e9;
    if sx == 1.0 && sy == 1.0 && whole(dx) && whole(dy) {
        copy_into(&mut out, src, dx as i32, dy as i32);
        return out;
    }
    let columns = taps(src.w, sx, dx, out.w);
    let rows = taps(src.h, sy, dy, out.h);
    let used = columns.iter().flatten();
    let (Some(from), Some(to)) =
        (used.clone().map(|t| t.start).min(), used.map(|t| t.start + t.weights.len()).max())
    else {
        return out;
    };
    let stride = src.w as usize * 4;
    let width = out.w as usize * 4;
    out.data.par_chunks_mut(width).zip(rows.par_iter()).for_each_init(
        || vec![[0f32; 4]; to - from],
        |line, (row, tap)| {
            let Some(tap) = tap else { return };
            line.fill([0.0; 4]);
            for (k, &weight) in tap.weights.iter().enumerate() {
                let y = tap.start + k;
                let Some(pixels) = src.data.get(y * stride + from * 4..y * stride + to * 4) else { return };
                for (sum, p) in line.iter_mut().zip(pixels.chunks_exact(4)) {
                    let a = p[3] as f32 * weight;
                    // The colors are premultiplied, so a transparent pixel has no influence.
                    let c = a / 255.0;
                    sum[0] += p[0] as f32 * c;
                    sum[1] += p[1] as f32 * c;
                    sum[2] += p[2] as f32 * c;
                    sum[3] += a;
                }
            }
            for (px, column) in row.chunks_exact_mut(4).zip(&columns) {
                let Some(column) = column else { continue };
                let mut v = [0f32; 4];
                for (s, &weight) in line[column.start - from..].iter().zip(&column.weights) {
                    for c in 0..4 {
                        v[c] += s[c] * weight;
                    }
                }
                let a = v[3].clamp(0.0, 255.0);
                if a < 0.25 {
                    continue;
                }
                for c in 0..3 {
                    px[c] = (v[c] * 255.0 / a).round().clamp(0.0, 255.0) as u8;
                }
                px[3] = (a * column.cover * tap.cover).round() as u8;
                if px[3] == 0 {
                    px.fill(0);
                }
            }
        },
    );
    out
}

/// Changes the size of an image to `w` x `h` pixels.
pub fn resize(src: &Surface, w: u32, h: u32) -> Surface {
    if (src.w, src.h) == (w, h) {
        return src.clone();
    }
    place(src, (w as f64 / src.w.max(1) as f64, h as f64 / src.h.max(1) as f64), (0.0, 0.0), w, h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn noise(w: u32, h: u32) -> Surface {
        let mut s = Surface::blank(w, h);
        let mut v = 12345u32;
        for b in &mut s.data {
            v = v.wrapping_mul(1_103_515_245).wrapping_add(12345);
            *b = (v >> 16) as u8;
        }
        s
    }

    #[test]
    fn one_color_stays_one_color_at_each_size() {
        let c = Rgba8::new(200, 17, 93, 255);
        let src = Surface::new(37, 23, c);
        for (w, h) in [(37, 23), (74, 46), (18, 11), (1, 1), (100, 5), (36, 24)] {
            let out = resize(&src, w, h);
            assert_eq!((out.w, out.h), (w, h));
            assert!(out.data.chunks_exact(4).all(|p| p == [200, 17, 93, 255]), "{w} x {h}");
        }
        let half = Surface::new(9, 9, Rgba8::new(10, 20, 30, 128));
        assert!(resize(&half, 5, 14).data.chunks_exact(4).all(|p| p == [10, 20, 30, 128]));
    }

    #[test]
    fn scale_one_is_an_exact_copy() {
        let src = noise(13, 9);
        assert_eq!(resize(&src, 13, 9).data, src.data);
        let out = place(&src, (1.0, 1.0), (2.0, -3.0), 20, 20);
        assert_eq!(out.get_pixel(2, 0), src.get_pixel(0, 3));
        assert_eq!(out.get_pixel(1, 0), Rgba8::transparent());
    }

    #[test]
    fn a_large_reduction_keeps_the_average() {
        // Black and white columns have the average 127.5.
        let mut src = Surface::new(256, 64, Rgba8::black());
        for y in 0..64 {
            for x in (0..256).step_by(2) {
                src.set_pixel(x, y, Rgba8::white());
            }
        }
        let out = resize(&src, 16, 4);
        for (i, p) in out.data.chunks_exact(4).enumerate() {
            // The filter is 48 source pixels wide on each side. In the columns 3 to 12, it is
            // completely inside the image, and the average is exact. Near the edges, it stops at
            // the last column of the image. This column is white on the left and black on the
            // right, so its larger weight changes the average by 2.6 at most.
            let limit = if (3..=12).contains(&(i % 16)) { 0.5 } else { 2.75 };
            assert!((p[0] as f64 - 127.5).abs() <= limit, "column {}: {p:?}", i % 16);
            assert_eq!(p[3], 255);
        }
    }

    #[test]
    fn transparent_pixels_do_not_change_the_color() {
        // A red square on a transparent green background.
        let mut src = Surface::new(16, 16, Rgba8::new(0, 255, 0, 0));
        for y in 4..12 {
            for x in 4..12 {
                src.set_pixel(x, y, Rgba8::new(255, 0, 0, 255));
            }
        }
        for p in resize(&src, 25, 7).data.chunks_exact(4) {
            assert!(p[3] == 0 || (p[0] == 255 && p[1] == 0), "{p:?}");
        }
    }

    #[test]
    fn a_fractional_position_gives_partial_edge_pixels() {
        let src = Surface::new(4, 4, Rgba8::white());
        let out = place(&src, (1.0, 1.0), (0.25, 0.0), 6, 4);
        assert_eq!(out.get_pixel(0, 1).a, 191);
        assert_eq!(out.get_pixel(1, 1).a, 255);
        assert_eq!(out.get_pixel(4, 1).a, 64);
        assert_eq!(out.get_pixel(5, 1).a, 0);
    }

    #[test]
    fn invalid_values_give_an_empty_surface() {
        let src = Surface::new(4, 4, Rgba8::white());
        for (s, d) in [((f64::NAN, 1.0), (0.0, 0.0)), ((0.0, 1.0), (0.0, 0.0)), ((1.0, 1.0), (f64::INFINITY, 0.0)), ((1.0, 1.0), (1e300, 0.0))] {
            assert!(place(&src, s, d, 5, 5).data.iter().all(|&v| v == 0), "{s:?} {d:?}");
        }
        assert!(place(&src, (0.5, 0.5), (90.0, 0.0), 5, 5).data.iter().all(|&v| v == 0));
        // An image that is much larger than the window.
        assert!(place(&src, (5000.0, 5000.0), (-900.5, -900.5), 5, 5).data.iter().all(|&v| v == 255));
    }
}
