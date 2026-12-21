//! Image scaling for exports.
//!
//! The filters run on premultiplied colors, so the invisible color of transparent pixels does
//! not make dark or bright borders. When the image becomes smaller, the filters become wider,
//! so fine patterns do not make moiré.

use std::ops::Range;

use rayon::prelude::*;

use crate::rt_core::raster::Surface;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Bicubic,
    Bilinear,
    Nearest,
    Lanczos,
}

impl Filter {
    pub const NAMES: &[&str] = &["bicubic", "bilinear", "nearest", "lanczos"];

    pub fn from_name(name: &str) -> Option<Self> {
        let all = [Filter::Bicubic, Filter::Bilinear, Filter::Nearest, Filter::Lanczos];
        Self::NAMES.iter().position(|n| n.eq_ignore_ascii_case(name)).map(|i| all[i])
    }

    /// The distance at which the filter becomes zero, in source pixels.
    fn radius(self) -> f64 {
        match self {
            Filter::Nearest => 0.5,
            Filter::Bilinear => 1.0,
            Filter::Bicubic => 2.0,
            Filter::Lanczos => 3.0,
        }
    }

    fn weight(self, x: f64) -> f64 {
        let x = x.abs();
        match self {
            Filter::Nearest => 1.0,
            Filter::Bilinear => (1.0 - x).max(0.0),
            // Catmull-Rom: the curve goes through the source values.
            Filter::Bicubic if x < 1.0 => (1.5 * x - 2.5) * x * x + 1.0,
            Filter::Bicubic if x < 2.0 => ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0,
            Filter::Bicubic => 0.0,
            Filter::Lanczos if x < 1e-9 => 1.0,
            Filter::Lanczos if x < 3.0 => {
                let p = std::f64::consts::PI * x;
                3.0 * p.sin() * (p / 3.0).sin() / (p * p)
            }
            Filter::Lanczos => 0.0,
        }
    }
}

/// The source samples of one output sample, and their weights. The sum of the weights is 1.
struct Kernel {
    start: usize,
    weights: Vec<f32>,
}

impl Kernel {
    fn range(&self) -> Range<usize> {
        self.start..self.start + self.weights.len()
    }
}

fn kernels(from: usize, to: usize, filter: Filter) -> Vec<Kernel> {
    let ratio = from as f64 / to as f64;
    let stretch = ratio.max(1.0);
    let radius = filter.radius() * stretch;
    (0..to)
        .map(|i| {
            let center = (i as f64 + 0.5) * ratio;
            if filter == Filter::Nearest {
                return Kernel { start: (center as usize).min(from - 1), weights: vec![1.0] };
            }
            let start = ((center - radius).floor().max(0.0) as usize).min(from - 1);
            let end = ((center + radius).ceil() as usize).clamp(start + 1, from);
            let mut w: Vec<f64> = (start..end).map(|s| filter.weight((s as f64 + 0.5 - center) / stretch)).collect();
            let sum: f64 = w.iter().sum();
            if sum.abs() < 1e-9 {
                // This cannot occur inside the image. The nearest sample is a safe result.
                w.iter_mut().for_each(|v| *v = 0.0);
                w[((center as usize).min(from - 1) - start).min(end - start - 1)] = 1.0;
                return Kernel { start, weights: w.into_iter().map(|v| v as f32).collect() };
            }
            Kernel { start, weights: w.into_iter().map(|v| (v / sum) as f32).collect() }
        })
        .collect()
}

/// Output rows that one task calculates together.
const BAND: usize = 64;

/// Scales an image to `w` x `h`. The result does not depend on the number of threads.
pub fn resize(src: &Surface, w: u32, h: u32, filter: Filter) -> Surface {
    let mut out = Surface::blank(w, h);
    let (sw, sh) = (src.w as usize, src.h as usize);
    if (src.w, src.h) == (out.w, out.h) || sw == 0 || sh == 0 || src.data.len() != sw * sh * 4 {
        return src.clone_surface();
    }
    let (columns, rows) = (kernels(sw, out.w as usize, filter), kernels(sh, out.h as usize, filter));
    let line = out.w as usize * 4;
    out.data.par_chunks_mut(line * BAND).enumerate().for_each(|(band, target)| {
        let rows = &rows[band * BAND..(band * BAND + target.len() / line)];
        let first = rows.iter().map(|k| k.start).min().unwrap_or(0);
        let last = rows.iter().map(|k| k.range().end).max().unwrap_or(0);
        // The source rows of this band, scaled in the horizontal direction.
        let mut wide = vec![0f32; (last - first) * line];
        for (y, wide) in (first..last).zip(wide.chunks_exact_mut(line)) {
            let source = &src.data[y * sw * 4..(y + 1) * sw * 4];
            for (k, px) in columns.iter().zip(wide.chunks_exact_mut(4)) {
                let mut sum = [0f32; 4];
                for (s, weight) in source[k.start * 4..].chunks_exact(4).zip(&k.weights) {
                    let a = s[3] as f32 * weight;
                    let c = a / 255.0;
                    sum[0] += s[0] as f32 * c;
                    sum[1] += s[1] as f32 * c;
                    sum[2] += s[2] as f32 * c;
                    sum[3] += a;
                }
                px.copy_from_slice(&sum);
            }
        }
        let mut sums = vec![0f32; line];
        for (k, target) in rows.iter().zip(target.chunks_exact_mut(line)) {
            sums.fill(0.0);
            for (y, weight) in k.range().zip(&k.weights) {
                let source = &wide[(y - first) * line..(y - first + 1) * line];
                for (sum, v) in sums.iter_mut().zip(source) {
                    *sum += v * weight;
                }
            }
            for (px, sum) in target.chunks_exact_mut(4).zip(sums.chunks_exact(4)) {
                let a = sum[3].clamp(0.0, 255.0);
                px[3] = (a + 0.5) as u8;
                if px[3] > 0 {
                    for (c, v) in px[..3].iter_mut().zip(sum) {
                        *c = (v * 255.0 / a + 0.5).clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    const ALL: [Filter; 4] = [Filter::Bicubic, Filter::Bilinear, Filter::Nearest, Filter::Lanczos];

    #[test]
    fn a_flat_color_stays_exact_at_every_size() {
        let c = Rgba8::new(13, 128, 251, 200);
        let src = Surface::new(37, 23, c);
        for f in ALL {
            for (w, h) in [(1, 1), (5, 90), (74, 46), (37, 1), (300, 22)] {
                let out = resize(&src, w, h, f);
                assert_eq!((out.w, out.h), (w, h));
                assert!(out.data.chunks_exact(4).all(|p| p == [13, 128, 251, 200]), "{f:?} {w}x{h}");
            }
        }
    }

    #[test]
    fn a_box_of_equal_pixels_has_the_mean_value() {
        // Bilinear at 50 % uses the weights 1/8, 3/8, 3/8, 1/8 inside the image.
        let mut src = Surface::new(8, 1, Rgba8::black());
        for (x, v) in [0u8, 0, 0, 80, 160, 0, 0, 0].into_iter().enumerate() {
            src.set_pixel(x as u32, 0, Rgba8::new(v, v, v, 255));
        }
        let out = resize(&src, 4, 1, Filter::Bilinear);
        assert_eq!(out.get_pixel(1, 0).r, 50, "80 * 3/8 + 160 * 1/8");
        assert_eq!(out.get_pixel(2, 0).r, 70, "80 * 1/8 + 160 * 3/8");
        let nearest = resize(&src, 16, 2, Filter::Nearest);
        assert_eq!((nearest.get_pixel(6, 1).r, nearest.get_pixel(7, 0).r, nearest.get_pixel(8, 0).r), (80, 80, 160));
    }

    #[test]
    fn the_color_of_transparent_pixels_has_no_effect() {
        let mut src = Surface::new(16, 16, Rgba8::new(0, 255, 0, 0));
        for y in 0..16 {
            for x in 8..16 {
                src.set_pixel(x, y, Rgba8::new(255, 0, 0, 255));
            }
        }
        for f in ALL {
            for (w, h) in [(7, 7), (40, 40)] {
                let out = resize(&src, w, h, f);
                assert!(out.data.chunks_exact(4).all(|p| p[3] == 0 || (p[0] == 255 && p[1] == 0)), "{f:?}");
                assert!(out.data.chunks_exact(4).any(|p| p[3] == 255));
            }
        }
    }

    #[test]
    fn a_fine_pattern_becomes_gray() {
        let mut src = Surface::new(400, 400, Rgba8::black());
        for y in 0..400 {
            for x in 0..400 {
                if (x + y) % 2 == 0 {
                    src.set_pixel(x, y, Rgba8::white());
                }
            }
        }
        for f in [Filter::Bicubic, Filter::Bilinear, Filter::Lanczos] {
            let out = resize(&src, 90, 90, f);
            for y in 5..85 {
                for x in 5..85 {
                    let v = out.get_pixel(x, y).r;
                    assert!((123..=132).contains(&v), "{f:?} {x},{y}: {v}");
                }
            }
        }
    }
}
