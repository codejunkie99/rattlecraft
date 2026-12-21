//! Blur filters that keep edges: they average only the neighbors with a similar value.

use rayon::prelude::*;

use super::super::registry::{FilterContext, FilterSpec, ParamSpec, Reach, Traits, Unit, Values};
use super::CoreFilter;
use super::img::{Img, luma, surface_from, surface_rows, unpremul};
use crate::rt_core::raster::Surface;
use crate::studio5::deep::DeepBuffer;

pub const LIST: &[CoreFilter] = &[
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.smartBlur",
            label: "Smart Blur…",
            category: "Blur",
            description: "Blur the areas between edges, or show the edges",
            params: &[
                ParamSpec::float("radius", "Radius", Unit::Pixels, 0.1, 100.0, 3.0),
                ParamSpec::float("threshold", "Threshold", Unit::None, 0.1, 100.0, 25.0),
                ParamSpec::choice("quality", "Quality", &["low", "medium", "high"], 0),
                ParamSpec::choice("mode", "Mode", &["normal", "edgeOnly", "overlayEdge"], 0),
            ],
            run: smart_blur,
        },
        traits: Traits { reach: |v| Reach::Pixels(3 * v.float("radius").ceil() as u32 + 2), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.blur.surfaceBlur",
            label: "Surface Blur…",
            category: "Blur",
            description: "Blur the grain of surfaces and keep edges",
            params: &[
                ParamSpec::int("radius", "Radius", Unit::Pixels, 1, 100, 5),
                ParamSpec::int("threshold", "Threshold", Unit::None, 2, 255, 15),
            ],
            run: |s, v, ctx| {
                // The weight goes down in a straight line and is zero at 2.5 times the threshold.
                let end = 2.5 * v.float("threshold");
                near_mean(ctx, s, v.float("radius").round().max(1.0) as usize, |d| 1.0 - d as f32 / end)
            },
        },
        traits: Traits { reach: |v| Reach::Pixels(v.float("radius").ceil() as u32 + 1), run_deep: Some(surface_blur_deep), ..Traits::DEFAULT },
    },
];

/// For each channel, the mean value of the square with `2 * r + 1` pixels on each side.
/// `weight` gives the weight for the difference to the pixel in the center, from 0 to 255.
///
/// Each column of the image has a histogram of its pixels near the current row. The histogram
/// of the square is the sum of these columns, and moves by one column for each pixel. The time
/// for a pixel does not depend on the radius, and the result is exact.
fn near_mean(ctx: &FilterContext, s: &Surface, r: usize, weight: impl Fn(usize) -> f32) -> Result<Surface, String> {
    let (w, h) = (s.w as usize, s.h as usize);
    // Whole numbers, so that the result does not depend on the order of the additions.
    let table: Vec<u32> = (0..256).map(|d| (weight(d).clamp(0.0, 1.0) * 1024.0 + 0.5) as u32).collect();
    let span = table.iter().rposition(|v| *v > 0).unwrap_or(0);
    // The weights for the differences from -span to span.
    let line: Vec<u32> = (0..=2 * span).map(|i| table[i.abs_diff(span)]).collect();
    let (rx, ry) = (r.min(w - 1), r.min(h - 1));
    let rows = (2 * ry).clamp(64, 256);
    let mut out = vec![0u8; s.data.len()];
    out.par_chunks_mut(w * 4 * rows).enumerate().for_each(|(chunk, out)| {
        let top = chunk * rows;
        let mut columns = vec![[0u16; 256]; w * 3];
        // Pixels without alpha have no color.
        let change = |columns: &mut [[u16; 256]], y: usize, add: bool| {
            for (col, p) in columns.chunks_exact_mut(3).zip(s.data[y * w * 4..(y + 1) * w * 4].chunks_exact(4)) {
                if p[3] > 0 {
                    for c in 0..3 {
                        let v = &mut col[c][p[c] as usize];
                        *v = if add { *v + 1 } else { *v - 1 };
                    }
                }
            }
        };
        for y in top.saturating_sub(ry)..(top + ry).min(h) {
            change(&mut columns, y, true);
        }
        for (j, row) in out.chunks_exact_mut(w * 4).enumerate() {
            let y = top + j;
            if ctx.cancelled() {
                return;
            }
            if y + ry < h {
                change(&mut columns, y + ry, true);
            }
            if y > ry && j > 0 {
                change(&mut columns, y - ry - 1, false);
            }
            let source = &s.data[y * w * 4..(y + 1) * w * 4];
            for c in 0..3 {
                let mut sum = [0u16; 256];
                for col in columns.chunks_exact(3).take(rx) {
                    sum.iter_mut().zip(&col[c]).for_each(|(a, b)| *a += b);
                }
                for x in 0..w {
                    if x + rx < w {
                        sum.iter_mut().zip(&columns[(x + rx) * 3 + c]).for_each(|(a, b)| *a += b);
                    }
                    if x > rx {
                        sum.iter_mut().zip(&columns[(x - rx - 1) * 3 + c]).for_each(|(a, b)| *a -= b);
                    }
                    let v = source[x * 4 + c] as usize;
                    if source[x * 4 + 3] == 0 {
                        row[x * 4 + c] = v as u8;
                        continue;
                    }
                    let (lo, hi) = (v.saturating_sub(span), (v + span).min(255));
                    let weights = &line[lo + span - v..];
                    // 40401 pixels with the weight 1024 fit in 32 bits, also after the
                    // multiplication with the largest difference to `lo` in parts of 64 bits.
                    let (mut n, mut total) = (0u32, 0u64);
                    for (block, (counts, weights)) in sum[lo..=hi].chunks(16).zip(weights.chunks(16)).enumerate() {
                        let (mut a, mut b) = (0u32, 0u32);
                        for (i, (count, weight)) in counts.iter().zip(weights).enumerate() {
                            let k = *count as u32 * weight;
                            a += k;
                            b += k * i as u32;
                        }
                        n += a;
                        total += a as u64 * (block as u64 * 16) + b as u64;
                    }
                    row[x * 4 + c] = (lo as u64 + (total + n as u64 / 2) / n.max(1) as u64) as u8;
                }
            }
            row.chunks_exact_mut(4).zip(source.chunks_exact(4)).for_each(|(o, p)| o[3] = p[3]);
        }
    });
    ctx.check()?;
    Ok(surface_from(w, h, out))
}

/// The version for float pixels. A large area is read in steps, with at most 21 x 21 pixels.
fn surface_blur_deep(d: &DeepBuffer, v: &Values, ctx: &FilterContext) -> Result<DeepBuffer, String> {
    let img = Img::from_deep(d).map(|p| {
        let c = unpremul(p);
        [c[0], c[1], c[2], p[3]]
    });
    let r = v.float("radius").round().max(1.0) as isize;
    let end = 1.0 / (2.5 * v.float("threshold") / 255.0);
    let step = (r as usize).div_ceil(10) as isize;
    let (w, h) = (img.w as isize, img.h as isize);
    let out = Img::from_rows(ctx, img.w, img.h, |y, row| {
        for (x, o) in row.iter_mut().enumerate() {
            let p = img.px[y * img.w + x];
            if p[3] <= 0.0 {
                continue;
            }
            let (mut n, mut sum) = ([0.0f32; 3], [0.0f32; 3]);
            let count = r / step;
            for j in -count..=count {
                let sy = y as isize + j * step;
                if sy < 0 || sy >= h {
                    continue;
                }
                for i in -count..=count {
                    let sx = x as isize + i * step;
                    if sx < 0 || sx >= w {
                        continue;
                    }
                    let q = img.px[(sy * w + sx) as usize];
                    if q[3] <= 0.0 {
                        continue;
                    }
                    for c in 0..3 {
                        let k = (1.0 - (q[c] - p[c]).abs() * end).max(0.0);
                        n[c] += k;
                        sum[c] += k * q[c];
                    }
                }
            }
            for c in 0..3 {
                o[c] = if n[c] > 0.0 { sum[c] / n[c] } else { p[c] } * p[3];
            }
            o[3] = p[3];
        }
    })?;
    Ok(out.deep())
}

fn smart_blur(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let limit = v.float("threshold") / 100.0 * 255.0;
    let mode = v.choice("mode");
    let mut out = s.clone_surface();
    if mode != 1 {
        // More passes with a smaller radius have the same reach and a softer result.
        let passes = v.choice("quality") + 1;
        let r = (v.float("radius") / (passes as f32).sqrt()).round().max(1.0) as usize;
        for i in 0..passes {
            out = near_mean(ctx, &out, r, |d| if d as f32 <= limit { 1.0 } else { 0.0 })?;
            ctx.report((i + 1) as f32 / (passes + 1) as f32);
        }
    }
    if mode == 0 {
        return Ok(out);
    }
    // An edge is a place where the brightness changes by more than the threshold between two
    // neighbors.
    let (w, h) = (s.w as usize, s.h as usize);
    let tone = |x: usize, y: usize| {
        let p = &out.data[(y * w + x) * 4..][..4];
        luma(p[0] as f32, p[1] as f32, p[2] as f32)
    };
    surface_rows(ctx, w, h, |y, row| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let p = &out.data[(y * w + x) * 4..][..4];
            let (dx, dy) = (tone((x + 1).min(w - 1), y) - tone(x, y), tone(x, (y + 1).min(h - 1)) - tone(x, y));
            let edge = dx.hypot(dy) > limit * 0.5;
            let c = match (edge, mode) {
                (true, _) => [255; 3],
                (false, 1) => [0; 3],
                _ => [p[0], p[1], p[2]],
            };
            o.copy_from_slice(&[c[0], c[1], c[2], p[3]]);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::super::find;
    use super::super::random::hash;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use serde_json::{Value, json};

    fn run(id: &str, s: &Surface, p: Value) -> Surface {
        let f = find(id).unwrap();
        (f.run)(s, &f.values(&p).unwrap(), &FilterContext::default()).unwrap()
    }

    /// Two noisy areas. The left one is dark, the right one is bright.
    fn picture(w: usize, h: usize, transparent: bool) -> Surface {
        let px = (0..w * h).flat_map(|i| {
            let n = |c: i32| (hash(&[i as i32, c]) >> 27) as u8;
            let base = if i % w < w / 2 { 50 } else { 170 };
            [base + n(0), base + n(1), 20 + n(2), if transparent && n(3) < 8 { 0 } else { 255 }]
        });
        surface_from(w, h, px.collect())
    }

    #[test]
    fn the_surface_blur_is_the_same_as_the_direct_sum() {
        for (w, h, r, t, hole) in [(30, 90, 3, 15, false), (41, 23, 12, 40, true), (1, 9, 5, 15, false), (9, 1, 100, 255, false)] {
            let s = picture(w, h, hole);
            let out = run("filter.blur.surfaceBlur", &s, json!({"radius": r, "threshold": t}));
            for (x, y) in (0..h as i32).flat_map(|y| (0..w as i32).map(move |x| (x, y))) {
                let p = s.get_pixel(x as u32, y as u32);
                if p.a == 0 {
                    continue;
                }
                let (mut n, mut sum) = (0.0f64, 0.0f64);
                for (i, j) in (y - r..=y + r).flat_map(|j| (x - r..=x + r).map(move |i| (i, j))) {
                    if i < 0 || j < 0 || i >= w as i32 || j >= h as i32 || s.get_pixel(i as u32, j as u32).a == 0 {
                        continue;
                    }
                    let q = s.get_pixel(i as u32, j as u32).g as f64;
                    let k = (1.0 - (q - p.g as f64).abs() / (2.5 * t as f64)).max(0.0);
                    n += k;
                    sum += k * q;
                }
                let got = out.get_pixel(x as u32, y as u32).g as f64;
                assert!((got - sum / n).abs() <= 0.52, "{w}x{h} r{r} {x},{y}: {got} {}", sum / n);
            }
        }
    }

    #[test]
    fn edges_stay_and_grain_goes() {
        let s = picture(60, 40, false);
        for (id, p) in [("filter.blur.surfaceBlur", json!({})), ("filter.blur.smartBlur", json!({"quality": "high"}))] {
            let out = run(id, &s, p);
            let dev = |s: &Surface, x: std::ops::Range<u32>, base: f64| {
                (0..40).flat_map(|y| x.clone().map(move |x| (x, y))).map(|(x, y)| (s.get_pixel(x, y).r as f64 - base).powi(2)).sum::<f64>()
            };
            assert!(dev(&out, 0..30, 65.5) < 0.2 * dev(&s, 0..30, 65.5), "{id}");
            assert!((0..40).all(|y| out.get_pixel(29, y).r < 85 && out.get_pixel(30, y).r > 165), "{id}");
        }
    }

    #[test]
    fn the_float_version_agrees_with_the_8_bit_version() {
        let s = picture(40, 30, false);
        let f = find("filter.blur.surfaceBlur").unwrap();
        let v = f.values(&json!({"radius": 6, "threshold": 30})).unwrap();
        let d = f.run_deep().unwrap()(&DeepBuffer::from_surface(&s), &v, &FilterContext::default()).unwrap();
        let out = (f.run)(&s, &v, &FilterContext::default()).unwrap();
        assert!(d.rgba.iter().zip(&out.data).all(|(a, b)| (a * 255.0 - *b as f32).abs() < 0.8));
    }

    #[test]
    fn smart_blur_shows_edges() {
        let mut s = Surface::new(20, 10, Rgba8::new(40, 40, 40, 255));
        for (x, y) in (0..10).flat_map(|y| (10..20).map(move |x| (x, y))) {
            s.set_pixel(x, y, Rgba8::new(200, 200, 200, 255));
        }
        let only = run("filter.blur.smartBlur", &s, json!({"mode": "edgeOnly"}));
        assert_eq!([8, 9, 10].map(|x| only.get_pixel(x, 5).r), [0, 255, 0]);
        let over = run("filter.blur.smartBlur", &s, json!({"mode": "overlayEdge"}));
        assert_eq!([8, 9, 10].map(|x| over.get_pixel(x, 5).r), [40, 255, 200]);
    }
}
