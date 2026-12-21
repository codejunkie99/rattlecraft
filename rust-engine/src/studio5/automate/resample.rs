//! Changes the size of flat images.
//!
//! The weights are Lanczos 3 for a smaller image and Catmull-Rom for a larger one. The filter
//! gets wider with the reduction, so fine lines do not flicker. The colors are premultiplied,
//! so transparent pixels do not leave a border. The rows of the result are independent of each
//! other, and the thread count does not change the result.

use rayon::prelude::*;

use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;

/// The largest side of a surface.
pub const MAX_SIDE: u32 = 16384;
/// Rows of the result in one work item.
const BAND: usize = 64;

/// The source positions and weights for one output position.
struct Span {
    start: usize,
    weights: Vec<f32>,
}

fn lanczos(x: f64) -> f64 {
    if x.abs() < 1e-9 {
        return 1.0;
    }
    if x.abs() >= 3.0 {
        return 0.0;
    }
    let p = std::f64::consts::PI * x;
    3.0 * p.sin() * (p / 3.0).sin() / (p * p)
}

fn catmull_rom(x: f64) -> f64 {
    let x = x.abs();
    if x < 1.0 {
        1.5 * x * x * x - 2.5 * x * x + 1.0
    } else if x < 2.0 {
        -0.5 * x * x * x + 2.5 * x * x - 4.0 * x + 2.0
    } else {
        0.0
    }
}

fn spans(src: u32, dst: u32) -> Vec<Span> {
    let scale = src as f64 / dst as f64;
    let (width, radius, kernel): (f64, f64, fn(f64) -> f64) = if scale > 1.0 { (scale, 3.0 * scale, lanczos) } else { (1.0, 2.0, catmull_rom) };
    (0..dst)
        .map(|i| {
            if src == dst {
                return Span { start: i as usize, weights: vec![1.0] };
            }
            let center = (i as f64 + 0.5) * scale;
            let first = (center - radius).floor().max(0.0) as usize;
            let last = ((center + radius).ceil() as usize).clamp(first + 1, src as usize);
            let raw: Vec<f64> = (first..last).map(|p| kernel((p as f64 + 0.5 - center) / width)).collect();
            let sum: f64 = raw.iter().sum();
            if sum.abs() < 1e-6 {
                return Span { start: (center as usize).min(src as usize - 1), weights: vec![1.0] };
            }
            Span { start: first, weights: raw.iter().map(|w| (w / sum) as f32).collect() }
        })
        .collect()
}

/// Gives `src` a new size. The same size gives an exact copy.
pub fn resize(src: &Surface, w: u32, h: u32) -> Surface {
    let (w, h) = (w.clamp(1, MAX_SIDE), h.clamp(1, MAX_SIDE));
    if (w, h) == (src.w, src.h) || src.w == 0 || src.h == 0 {
        return src.clone_surface();
    }
    let columns = spans(src.w, w);
    let rows = spans(src.h, h);
    let stride = w as usize * 4;
    let src_stride = src.w as usize * 4;
    let mut out = Surface::new(w, h, Rgba8::transparent());
    out.data.par_chunks_mut(stride * BAND).enumerate().for_each(|(band, target)| {
        let first = band * BAND;
        let mine = &rows[first..first + target.len() / stride];
        let mut sum = vec![0f32; target.len()];
        let mut source = vec![0f32; src_stride];
        let mut line = vec![0f32; stride];
        let from = mine.iter().map(|s| s.start).min().unwrap_or(0);
        let to = mine.iter().map(|s| s.start + s.weights.len()).max().unwrap_or(0);
        for y in from..to {
            for (o, p) in source.chunks_exact_mut(4).zip(src.data[y * src_stride..(y + 1) * src_stride].chunks_exact(4)) {
                let a = p[3] as f32;
                let k = a / 255.0;
                o[0] = p[0] as f32 * k;
                o[1] = p[1] as f32 * k;
                o[2] = p[2] as f32 * k;
                o[3] = a;
            }
            for (o, c) in line.chunks_exact_mut(4).zip(&columns) {
                let mut acc = [0f32; 4];
                for (p, k) in source[c.start * 4..(c.start + c.weights.len()) * 4].chunks_exact(4).zip(&c.weights) {
                    for i in 0..4 {
                        acc[i] += p[i] * k;
                    }
                }
                o.copy_from_slice(&acc);
            }
            for (s, acc) in mine.iter().zip(sum.chunks_exact_mut(stride)) {
                let Some(k) = y.checked_sub(s.start).and_then(|i| s.weights.get(i)) else { continue };
                for (a, b) in acc.iter_mut().zip(&line) {
                    *a += b * k;
                }
            }
        }
        for (o, p) in target.chunks_exact_mut(4).zip(sum.chunks_exact(4)) {
            let a = p[3].clamp(0.0, 255.0);
            if a < 0.5 {
                o.copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let k = 255.0 / a;
            for i in 0..3 {
                o[i] = (p[i].clamp(0.0, a) * k).round().clamp(0.0, 255.0) as u8;
            }
            o[3] = a.round() as u8;
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_colors_stay_exact_and_the_same_size_is_a_copy() {
        let c = Rgba8::new(13, 200, 77, 255);
        let s = Surface::new(37, 21, c);
        for (w, h) in [(1, 1), (5, 90), (300, 2), (37, 21), (74, 42)] {
            let r = resize(&s, w, h);
            assert_eq!((r.w, r.h), (w, h));
            assert!(r.data.chunks_exact(4).all(|p| p == [13, 200, 77, 255]), "{w} x {h}");
        }
    }

    #[test]
    fn a_reduction_gives_the_mean_and_transparent_pixels_add_no_color() {
        let mut s = Surface::new(64, 64, Rgba8::transparent());
        for y in 0..64 {
            for x in 0..64 {
                s.set_pixel(x, y, if (x + y) % 2 == 0 { Rgba8::new(255, 255, 255, 255) } else { Rgba8::new(0, 0, 0, 255) });
            }
        }
        let r = resize(&s, 8, 8);
        assert!(r.data.chunks_exact(4).all(|p| (p[0] as i32 - 128).abs() <= 3), "a fine pattern becomes gray");
        // The hidden color of transparent pixels is green. It must not come through.
        let mut s = Surface::new(40, 40, Rgba8::new(0, 255, 0, 0));
        s.fill_rect(crate::rt_core::geom::Rect::new(10, 10, 20, 20), Rgba8::new(200, 0, 0, 255));
        for (w, h) in [(13, 13), (90, 90)] {
            let r = resize(&s, w, h);
            assert!(r.data.chunks_exact(4).all(|p| p[1] == 0));
            assert!(r.data.chunks_exact(4).any(|p| p[3] > 0 && p[3] < 255));
        }
    }
}
