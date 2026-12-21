//! The filters of the menu Filter > Noise.

use super::super::registry::{Alias, FilterContext, FilterSpec, ParamSpec, Reach, Traits, Unit, Values};
use super::CoreFilter;
use super::conv::{box_blur, gaussian};
use super::img::{Buf, Img, luma, map_color, smoothstep, surface_rows};
use super::random::Row;
use super::rank::median;
use crate::rt_core::raster::Surface;
use crate::studio5::deep::DeepBuffer;

pub const LIST: &[CoreFilter] = &[
    CoreFilter {
        spec: FilterSpec {
            id: "filter.noise.addNoise",
            label: "Add Noise…",
            category: "Noise",
            description: "Add random values to the pixels, like film grain",
            params: &[
                ParamSpec::float("amount", "Amount", Unit::Percent, 0.0, 400.0, 10.0),
                ParamSpec::choice("distribution", "Distribution", &["uniform", "gaussian"], 0),
                ParamSpec::bool("mono", "Monochromatic", true),
                ParamSpec::int("seed", "Seed", Unit::None, 0, 999_999, 1),
            ],
            run: add_noise,
        },
        traits: Traits { aliases: &[Alias::new("monochromatic", "mono")], run_deep: Some(add_noise_deep), ..Traits::POINT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.noise.despeckle",
            label: "Despeckle",
            category: "Noise",
            description: "Remove small specks and keep the edges",
            params: &[],
            run: despeckle,
        },
        traits: Traits { reach: |_| Reach::Pixels(3), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.noise.dustAndScratches",
            label: "Dust & Scratches…",
            category: "Noise",
            description: "Replace pixels that are very different from their neighbors",
            params: &[
                ParamSpec::int("radius", "Radius", Unit::Pixels, 1, 100, 1),
                ParamSpec::int("threshold", "Threshold", Unit::None, 0, 255, 0),
            ],
            run: dust,
        },
        traits: Traits { reach: |v| Reach::Pixels(v.int("radius") as u32), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.noise.median",
            label: "Median…",
            category: "Noise",
            description: "Replace each pixel with the middle value of the pixels around it",
            params: &[ParamSpec::int("radius", "Radius", Unit::Pixels, 1, 500, 1)],
            run: |s, v, ctx| median(ctx, s, v.int("radius") as usize),
        },
        traits: Traits { reach: |v| Reach::Pixels(v.int("radius") as u32), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.noise.reduceNoise",
            label: "Reduce Noise…",
            category: "Noise",
            description: "Remove luminance noise, color noise and JPEG blocks and keep the details",
            params: &[
                ParamSpec::int("strength", "Strength", Unit::None, 0, 10, 6),
                ParamSpec::float("preserveDetails", "Preserve Details", Unit::Percent, 0.0, 100.0, 60.0),
                ParamSpec::float("reduceColorNoise", "Reduce Color Noise", Unit::Percent, 0.0, 100.0, 45.0),
                ParamSpec::float("sharpenDetails", "Sharpen Details", Unit::Percent, 0.0, 100.0, 25.0),
                ParamSpec::bool("removeJpeg", "Remove JPEG Artifact", false),
            ],
            run: reduce_noise,
        },
        // Two boxes of 8 for the color, two boxes of 3 for its guide, and 3 for the JPEG blocks.
        traits: Traits { reach: |_| Reach::Pixels(25), ..Traits::DEFAULT },
    },
];

/// The noise of one pixel for the channels red, green and blue. An amount of 100 % is the
/// complete range of a channel.
#[inline(always)]
fn grain(rows: &[Row; 3], x: i32, gaussian: bool, mono: bool, k: f32) -> [f32; 3] {
    let one = |r: Row| if gaussian { r.normal(x) } else { r.signed(x) } * k;
    if mono { [one(rows[0]); 3] } else { [one(rows[0]), one(rows[1]), one(rows[2])] }
}

/// The parameters of [`grain`] and the position of the image in the frame.
fn grain_setup(v: &Values, ctx: &FilterContext, w: usize, h: usize) -> (bool, bool, f32, u32, i32, i32) {
    let f = ctx.frame_for(w, h);
    (v.choice("distribution") == 1, v.bool("mono"), v.float("amount") / 100.0, ctx.seed_for(v), f.x.round() as i32, f.y.round() as i32)
}

fn add_noise(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let (gaussian, mono, k, seed, fx, fy) = grain_setup(v, ctx, s.w as usize, s.h as usize);
    if k <= 0.0 {
        return Ok(s.clone_surface());
    }
    let w = s.w as usize;
    surface_rows(ctx, w, s.h as usize, |y, row| {
        let rows = [0, 1, 2].map(|c| Row::new(seed, y as i32 + fy, c));
        for (x, (o, i)) in row.chunks_exact_mut(4).zip(s.data[y * w * 4..].chunks_exact(4)).enumerate() {
            let n = grain(&rows, x as i32 + fx, gaussian, mono, k * 255.0);
            for c in 0..3 {
                o[c] = (i[c] as f32 + n[c] + 0.5) as u8;
            }
            o[3] = i[3];
        }
    })
}

fn add_noise_deep(d: &DeepBuffer, v: &Values, ctx: &FilterContext) -> Result<DeepBuffer, String> {
    let w = d.w as usize;
    let (gaussian, mono, k, seed, fx, fy) = grain_setup(v, ctx, w, d.h as usize);
    let mut px = d.rgba.to_vec();
    super::img::each_row(ctx, &mut px, w * 4, |y, row| {
        let rows = [0, 1, 2].map(|c| Row::new(seed, y as i32 + fy, c));
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            let n = grain(&rows, x as i32 + fx, gaussian, mono, k);
            for c in 0..3 {
                p[c] = (p[c] + n[c]).max(0.0);
            }
        }
    })?;
    Ok(DeepBuffer { w: d.w, h: d.h, rgba: px.into() })
}

/// The median where the picture is smooth, and the old pixels at edges. The edges come from
/// the median image, so a speck does not count as an edge.
fn despeckle(s: &Surface, _: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let clean = median(ctx, s, 1)?;
    let tone = gaussian(ctx, &Img::premul(&clean), 0.5)?.luma_plane();
    let w = s.w as usize;
    surface_rows(ctx, w, s.h as usize, |y, row| {
        let (a, b, c) = (tone.row_clamped(y as isize - 1), tone.row(y), tone.row_clamped(y as isize + 1));
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let i = (y * w + x) * 4;
            let slope = (b[(x + 1).min(w - 1)][0] - b[x.saturating_sub(1)][0]).abs().max((c[x][0] - a[x][0]).abs());
            let keep = smoothstep(0.08, 0.24, slope);
            for c in 0..3 {
                let (p, m) = (s.data[i + c] as f32, clean.data[i + c] as f32);
                o[c] = (m + (p - m) * keep + 0.5) as u8;
            }
            o[3] = s.data[i + 3];
        }
    })
}

fn dust(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let mid = median(ctx, s, v.int("radius") as usize)?;
    let limit = v.int("threshold") as u8;
    let w = s.w as usize * 4;
    surface_rows(ctx, s.w as usize, s.h as usize, |y, row| {
        for ((o, p), m) in row.chunks_exact_mut(4).zip(s.data[y * w..].chunks_exact(4)).zip(mid.data[y * w..].chunks_exact(4)) {
            let far = (0..3).any(|c| p[c].abs_diff(m[c]) > limit);
            o.copy_from_slice(if far { m } else { p });
            o[3] = p[3];
        }
    })
}

fn reduce_noise(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let (w, h) = (s.w as usize, s.h as usize);
    let strength = v.int("strength") as f32 / 10.0;
    let color = v.float("reduceColorNoise") / 100.0;
    let sharpen = v.float("sharpenDetails") / 100.0;
    let blocks;
    let s = if v.bool("removeJpeg") {
        blocks = deblock(s, ctx)?;
        &blocks
    } else {
        s
    };
    // Luminance and two color differences, with the weight of the pixel in the last channel.
    let mut ycc = Buf::<4>::new(w, h);
    super::img::each_row(ctx, &mut ycc.px, w, |y, row| {
        for (o, p) in row.iter_mut().zip(s.data[y * w * 4..].chunks_exact(4)) {
            let [r, g, b] = [p[0], p[1], p[2]].map(|v| v as f32 / 255.0);
            let l = luma(r, g, b);
            let k = if p[3] > 0 { 1.0 } else { 0.0 };
            *o = [l * k, (b - l) * k, (r - l) * k, k];
        }
    })?;
    // The noise level that the filter removes. Details with a larger contrast stay.
    let level = strength * (1.0 - 0.85 * v.float("preserveDetails") / 100.0) * 0.12;
    let tone = if level > 0.0 { Some(guided(ctx, &ycc, [level * level, 1.0, 1.0], 3.0)?) } else { None };
    ctx.report(0.4);
    let chroma = if color > 0.0 {
        // The luminance that guides the color must be smooth, also when its own noise stays.
        let own;
        let guide = match &tone {
            Some(t) if level >= 0.03 => t,
            _ => {
                own = guided(ctx, &ycc, [0.05 * 0.05, 1.0, 1.0], 3.0)?;
                &own
            }
        };
        let level = 0.01 + 0.08 * color;
        Some(guided_color(ctx, &ycc, guide, level * level, 8.0)?)
    } else {
        None
    };
    ctx.report(0.8);
    let soft = if sharpen > 0.0 { Some(gaussian(ctx, tone.as_ref().unwrap_or(&ycc), 1.0)?) } else { None };
    map_color(ctx, s, |c, x, y| {
        let i = y * w + x;
        let p = ycc.px[i];
        if p[3] == 0.0 {
            return c;
        }
        let mut l = tone.as_ref().map_or(p[0], |t| t.px[i][0]);
        if let Some(soft) = &soft {
            let q = soft.px[i];
            let d = l - if q[3] > 0.0 { q[0] / q[3] } else { l };
            // Small differences are the rest of the noise.
            l += sharpen * 1.5 * d * (d * d / (d * d + 0.0004));
        }
        let (mut u, mut v) = (p[1], p[2]);
        if let Some(t) = &chroma {
            u += (t.px[i][1] - u) * color.sqrt();
            v += (t.px[i][2] - v) * color.sqrt();
        }
        let (r, b) = (l + v, l + u);
        [r, (l - 0.299 * r - 0.114 * b) / 0.587, b]
    })
}

/// The guided filter of K. He: each channel is its own guide. It smooths changes that are
/// smaller than the square root of `eps`. The last channel is the weight of a pixel.
fn guided(ctx: &FilterContext, src: &Buf<4>, eps: [f32; 3], r: f32) -> Result<Buf<4>, String> {
    let mean = box_blur(ctx, src, r, r)?;
    let square = box_blur(ctx, &src.map(|p| [p[0] * p[0], p[1] * p[1], p[2] * p[2], p[3]]), r, r)?;
    // The factor and the offset of a line for each window: channels 0..3 and 3..6.
    let mut line = Buf::<8>::new(src.w, src.h);
    super::img::each_row(ctx, &mut line.px, src.w, |y, row| {
        for ((o, m), q) in row.iter_mut().zip(mean.row(y)).zip(square.row(y)) {
            let n = m[3];
            if n <= 0.0 {
                continue;
            }
            for c in 0..3 {
                let avg = m[c] / n;
                let var = (q[c] / n - avg * avg).max(0.0);
                let a = var / (var + eps[c]);
                o[c] = a;
                o[c + 3] = avg * (1.0 - a);
            }
            o[6] = 1.0;
        }
    })?;
    let line = box_blur(ctx, &line, r, r)?;
    Buf::from_rows(ctx, src.w, src.h, |y, row| {
        for ((o, l), p) in row.iter_mut().zip(line.row(y)).zip(src.row(y)) {
            let n = l[6].max(1e-6);
            for c in 0..3 {
                o[c] = (l[c] * p[c] + l[c + 3] * p[3]) / n;
            }
            o[3] = p[3];
        }
    })
}

/// A guided filter for the two color differences in the channels 1 and 2. The guides of a
/// difference are the smooth luminance `tone` and the difference itself. With only itself as
/// the guide, a wide filter mixes the colors of the two sides of an edge.
fn guided_color(ctx: &FilterContext, src: &Buf<4>, tone: &Buf<4>, eps: f32, r: f32) -> Result<Buf<4>, String> {
    let joint = Buf::<4>::from_rows(ctx, src.w, src.h, |y, row| {
        for ((o, p), t) in row.iter_mut().zip(src.row(y)).zip(tone.row(y)) {
            *o = [t[0], p[1], p[2], p[3]];
        }
    })?;
    let mean = box_blur(ctx, &joint, r, r)?;
    let square = box_blur(ctx, &joint.map(|[l, u, v, _]| [l * l, u * u, v * v, l * u, l * v]), r, r)?;
    // For each difference: the factor of the luminance, the factor of the difference, the offset.
    let mut line = Buf::<8>::new(src.w, src.h);
    super::img::each_row(ctx, &mut line.px, src.w, |y, row| {
        for ((o, m), q) in row.iter_mut().zip(mean.row(y)).zip(square.row(y)) {
            let n = m[3];
            if n <= 0.0 {
                continue;
            }
            let l = m[0] / n;
            // The small value keeps the equations stable where the luminance is flat.
            let var_l = (q[0] / n - l * l).max(0.0) + 1e-4;
            for c in 0..2 {
                let avg = m[c + 1] / n;
                let var = (q[c + 1] / n - avg * avg).max(0.0);
                let cov = q[c + 3] / n - l * avg;
                let det = (var_l * (var + eps) - cov * cov).max(1e-9);
                let (a, b) = (cov * eps / det, (var_l * var - cov * cov).max(0.0) / det);
                o[c * 3] = a;
                o[c * 3 + 1] = b;
                o[c * 3 + 2] = avg - a * l - b * avg;
            }
            o[6] = 1.0;
        }
    })?;
    let line = box_blur(ctx, &line, r, r)?;
    Buf::from_rows(ctx, src.w, src.h, |y, row| {
        for ((o, l), p) in row.iter_mut().zip(line.row(y)).zip(joint.row(y)) {
            let n = l[6].max(1e-6);
            for c in 0..2 {
                o[c + 1] = (l[c * 3] * p[0] + l[c * 3 + 1] * p[c + 1] + l[c * 3 + 2] * p[3]) / n;
            }
            o[3] = p[3];
        }
    })
}

/// Makes the borders of the 8 x 8 blocks of a JPEG file smooth where both sides are flat.
fn deblock(s: &Surface, ctx: &FilterContext) -> Result<Surface, String> {
    let f = ctx.frame_for(s.w as usize, s.h as usize);
    let pass = |s: &Surface, first: i64| -> Surface {
        // Works along the rows. `first` is the position of the first pixel in the frame.
        let w = s.w as usize;
        let mut out = s.clone_surface();
        for row in out.data.chunks_exact_mut(w * 4) {
            for x in 2..w.saturating_sub(1) {
                if (first + x as i64).rem_euclid(8) != 0 {
                    continue;
                }
                for c in 0..3 {
                    let at = |i: usize| row[(x - 2 + i) * 4 + c] as i32;
                    let (p1, p0, q0, q1) = (at(0), at(1), at(2), at(3));
                    let step = q0 - p0;
                    if step.abs() <= 24 && (p1 - p0).abs() * 2 <= step.abs() && (q1 - q0).abs() * 2 <= step.abs() {
                        let mut put = |i: usize, v: i32| row[(x - 2 + i) * 4 + c] = v.clamp(0, 255) as u8;
                        put(0, p1 + step / 8);
                        put(1, p0 + step * 3 / 8);
                        put(2, q0 - step * 3 / 8);
                        put(3, q1 - step / 8);
                    }
                }
            }
        }
        out
    };
    let turn = |s: &Surface| -> Surface {
        let (w, h) = (s.w as usize, s.h as usize);
        let mut data = vec![0u8; s.data.len()];
        for y in 0..h {
            for x in 0..w {
                data[(x * h + y) * 4..][..4].copy_from_slice(&s.data[(y * w + x) * 4..][..4]);
            }
        }
        super::img::surface_from(h, w, data)
    };
    ctx.check()?;
    let rows = pass(s, f.x.round() as i64);
    Ok(turn(&pass(&turn(&rows), f.y.round() as i64)))
}

#[cfg(test)]
mod tests {
    use super::super::super::find;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use serde_json::{Value, json};

    fn run(id: &str, s: &Surface, p: Value) -> Surface {
        let f = find(id).unwrap();
        (f.run)(s, &f.values(&p).unwrap(), &FilterContext::default()).unwrap()
    }

    #[test]
    fn noise_has_the_requested_strength_and_distribution() {
        let s = Surface::new(200, 200, Rgba8::new(128, 128, 128, 255));
        for (kind, want) in [("uniform", 25.5 / 3f64.sqrt()), ("gaussian", 25.5)] {
            for mono in [true, false] {
                let out = run("filter.noise.addNoise", &s, json!({"amount": 10, "distribution": kind, "mono": mono}));
                let d: Vec<f64> = out.data.chunks(4).map(|p| p[0] as f64 - 128.0).collect();
                let mean = d.iter().sum::<f64>() / d.len() as f64;
                let dev = (d.iter().map(|v| v * v).sum::<f64>() / d.len() as f64).sqrt();
                assert!(mean.abs() < 0.6 && (dev - want).abs() < 0.6, "{kind}: {mean} {dev}");
                assert_eq!(out.data.chunks(4).all(|p| p[0] == p[1] && p[1] == p[2]), mono);
            }
        }
        assert_eq!(run("filter.noise.addNoise", &s, json!({"amount": 0})).data, s.data);
        assert_ne!(run("filter.noise.addNoise", &s, json!({"seed": 2})).data, run("filter.noise.addNoise", &s, json!({})).data);
    }

    #[test]
    fn specks_disappear_and_edges_stay() {
        let mut s = Surface::new(30, 20, Rgba8::new(60, 60, 60, 255));
        for y in 0..20 {
            for x in 15..30 {
                s.set_pixel(x, y, Rgba8::new(200, 200, 200, 255));
            }
        }
        let clean = s.clone_surface();
        s.set_pixel(5, 5, Rgba8::white());
        s.set_pixel(24, 12, Rgba8::black());
        for (id, p) in [
            ("filter.noise.despeckle", json!({})),
            ("filter.noise.median", json!({})),
            ("filter.noise.median", json!({"radius": 3})),
            ("filter.noise.dustAndScratches", json!({"radius": 2, "threshold": 40})),
        ] {
            assert_eq!(run(id, &s, p).data, clean.data, "{id}");
        }
        // The speck is not different enough.
        assert_eq!(run("filter.noise.dustAndScratches", &s, json!({"radius": 2, "threshold": 220})).data, s.data);
    }

    #[test]
    fn reduce_noise_lowers_the_noise_and_keeps_an_edge() {
        let mut s = Surface::new(80, 60, Rgba8::new(70, 90, 110, 255));
        for y in 0..60 {
            for x in 40..80 {
                s.set_pixel(x, y, Rgba8::new(190, 170, 150, 255));
            }
        }
        let clean = s.clone_surface();
        let noisy = run("filter.noise.addNoise", &s, json!({"amount": 6, "mono": false}));
        let error = |a: &Surface| a.data.iter().zip(&clean.data).map(|(a, b)| (*a as f64 - *b as f64).powi(2)).sum::<f64>().sqrt();
        let out = run("filter.noise.reduceNoise", &noisy, json!({"strength": 10, "preserveDetails": 10, "reduceColorNoise": 100, "sharpenDetails": 0}));
        assert!(error(&out) < 0.45 * error(&noisy), "{} {}", error(&out), error(&noisy));
        assert!(out.get_pixel(42, 30).r > out.get_pixel(37, 30).r + 85);
        let none = json!({"strength": 0, "reduceColorNoise": 0, "sharpenDetails": 0});
        assert!(run("filter.noise.reduceNoise", &noisy, none).data.iter().zip(&noisy.data).all(|(a, b)| a.abs_diff(*b) <= 1));
    }

    #[test]
    fn jpeg_blocks_become_smooth() {
        let mut s = Surface::blank(32, 32);
        for y in 0..32 {
            for x in 0..32 {
                let v = 100 + ((x / 8 + y / 8) % 2) as u8 * 12;
                s.set_pixel(x, y, Rgba8::new(v, v, v, 255));
            }
        }
        let p = json!({"strength": 0, "reduceColorNoise": 0, "sharpenDetails": 0, "removeJpeg": true});
        let out = run("filter.noise.reduceNoise", &s, p);
        let step = |s: &Surface| (0..31).map(|x| s.get_pixel(x, 4).r.abs_diff(s.get_pixel(x + 1, 4).r)).max().unwrap();
        assert!(step(&s) == 12 && step(&out) <= 5, "{}", step(&out));
    }
}
