//! The filters of the menu Filter > Sharpen.
//!
//! A sharpen filter adds the difference between the image and a blurred copy. The alpha of
//! the pixels does not change.

use super::super::registry::{FilterContext, FilterSpec, ParamSpec, Reach, Traits, Unit, Values};
use super::CoreFilter;
use super::blur::motion;
use super::conv::{gaussian, gaussian_reach};
use super::img::{Img, Plane, Px, byte, luma, smoothstep, surface_rows, unpremul};
use super::kernel::{Kernel, blur_scaled, ring};
use crate::rt_core::raster::Surface;

pub const LIST: &[CoreFilter] = &[
    CoreFilter {
        spec: FilterSpec {
            id: "filter.sharpen.sharpen",
            label: "Sharpen",
            category: "Sharpen",
            description: "Increase the contrast between adjacent pixels",
            params: &[],
            run: |s, _, ctx| neighbours(s, ctx, 1.0),
        },
        traits: Traits { reach: |_| Reach::Pixels(1), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.sharpen.sharpenMore",
            label: "Sharpen More",
            category: "Sharpen",
            description: "Sharpen with two times the effect of the Sharpen filter",
            params: &[],
            run: |s, _, ctx| neighbours(s, ctx, 2.0),
        },
        traits: Traits { reach: |_| Reach::Pixels(1), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.sharpen.sharpenEdges",
            label: "Sharpen Edges",
            category: "Sharpen",
            description: "Sharpen only the edges and keep smooth areas",
            params: &[],
            run: sharpen_edges,
        },
        traits: Traits { reach: |_| Reach::Pixels(5), ..Traits::DEFAULT },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.sharpen.smartSharpen",
            label: "Smart Sharpen…",
            category: "Sharpen",
            description: "Remove Gaussian, lens or motion blur, with less effect in shadows and highlights",
            params: &[
                ParamSpec::float("amount", "Amount", Unit::Percent, 0.0, 500.0, 100.0),
                ParamSpec::float("radius", "Radius", Unit::Pixels, 0.1, 64.0, 1.0),
                ParamSpec::float("reduceNoise", "Reduce Noise", Unit::Percent, 0.0, 100.0, 10.0),
                ParamSpec::choice("remove", "Remove", &["gaussian", "lens", "motion"], 0),
                ParamSpec::float("angle", "Motion Angle", Unit::Degrees, -360.0, 360.0, 0.0),
                ParamSpec::float("shadowFade", "Shadow Fade Amount", Unit::Percent, 0.0, 100.0, 0.0),
                ParamSpec::float("shadowWidth", "Shadow Tonal Width", Unit::Percent, 0.0, 100.0, 50.0),
                ParamSpec::float("shadowRadius", "Shadow Radius", Unit::Pixels, 1.0, 100.0, 1.0),
                ParamSpec::float("highlightFade", "Highlight Fade Amount", Unit::Percent, 0.0, 100.0, 0.0),
                ParamSpec::float("highlightWidth", "Highlight Tonal Width", Unit::Percent, 0.0, 100.0, 50.0),
                ParamSpec::float("highlightRadius", "Highlight Radius", Unit::Pixels, 1.0, 100.0, 1.0),
            ],
            run: smart_sharpen,
        },
        traits: Traits {
            // Two Gaussian blurs or three blurs with a disk or a line, and the tone of the fade.
            reach: |v| {
                let r = v.float("radius");
                let tone = v.float("shadowRadius").max(v.float("highlightRadius"));
                Reach::Pixels((2 * gaussian_reach(r)).max(3 * (r.ceil() as u32 + 3)).max(gaussian_reach(tone)) + 2)
            },
            ..Traits::DEFAULT
        },
    },
    CoreFilter {
        spec: FilterSpec {
            id: "filter.sharpen.unsharpMask",
            label: "Unsharp Mask…",
            category: "Sharpen",
            description: "Add the difference to a blurred copy where it is larger than the threshold",
            params: &[
                ParamSpec::float("amount", "Amount", Unit::Percent, 0.0, 500.0, 100.0),
                ParamSpec::float("radius", "Radius", Unit::Pixels, 0.1, 1000.0, 2.0),
                ParamSpec::int("threshold", "Threshold", Unit::None, 0, 255, 0),
            ],
            run: |s, v, ctx| if v.float("amount") <= 0.0 { Ok(s.clone_surface()) } else { Ok(unsharp(&Img::premul(s), v, ctx)?.surface()) },
        },
        traits: Traits {
            reach: |v| Reach::Pixels(gaussian_reach(v.float("radius"))),
            run_deep: Some(|d, v, ctx| if v.float("amount") <= 0.0 { Ok(d.clone()) } else { Ok(unsharp(&Img::from_deep(d), v, ctx)?.deep()) }),
            ..Traits::DEFAULT
        },
    },
];

/// Adds `amount` times the difference to the mean value of the eight neighbors.
fn neighbours(s: &Surface, ctx: &FilterContext, amount: f32) -> Result<Surface, String> {
    let img = Img::premul(s);
    let (w, h) = (img.w, img.h);
    surface_rows(ctx, w, h, |y, row| {
        let rows = [img.row_clamped(y as isize - 1), img.row(y), img.row_clamped(y as isize + 1)];
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let (l, r) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let mut sum = [0.0f32; 4];
            for p in [rows[0][l], rows[0][x], rows[0][r], rows[1][l], rows[1][r], rows[2][l], rows[2][x], rows[2][r]] {
                for c in 0..4 {
                    sum[c] += p[c];
                }
            }
            add_detail(&s.data[(y * w + x) * 4..][..4], sum, amount, o);
        }
    })
}

/// Writes `p + amount * (p - soft)` and keeps the alpha of `p`. A blurred pixel without alpha
/// has no color, so then nothing changes.
#[inline(always)]
fn add_detail(p: &[u8], soft: Px, amount: f32, o: &mut [u8]) {
    o.copy_from_slice(p);
    if p[3] > 0 && soft[3] > 0.0 {
        let soft = unpremul(soft);
        for c in 0..3 {
            let v = p[c] as f32 / 255.0;
            o[c] = byte(v + amount * (v - soft[c]));
        }
    }
}

fn sharpen_edges(s: &Surface, _: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let img = Img::premul(s);
    let soft = gaussian(ctx, &img, 0.7)?;
    let (w, h) = (img.w, img.h);
    // The slope of the soft luminance finds edges and ignores the grain.
    let tone = soft.luma_plane();
    surface_rows(ctx, w, h, |y, row| {
        let (a, b, c) = (tone.row_clamped(y as isize - 1), tone.row(y), tone.row_clamped(y as isize + 1));
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let (l, r) = (x.saturating_sub(1), (x + 1).min(w - 1));
            let gx = (a[r][0] + 2.0 * b[r][0] + c[r][0] - a[l][0] - 2.0 * b[l][0] - c[l][0]) * 0.25;
            let gy = (c[l][0] + 2.0 * c[x][0] + c[r][0] - a[l][0] - 2.0 * a[x][0] - a[r][0]) * 0.25;
            let edge = smoothstep(0.06, 0.22, gx.hypot(gy));
            add_detail(&s.data[(y * w + x) * 4..][..4], soft.row(y)[x], 1.5 * edge, o);
        }
    })
}

fn unsharp(img: &Img, v: &Values, ctx: &FilterContext) -> Result<Img, String> {
    let soft = gaussian(ctx, img, v.float("radius"))?;
    let k = v.float("amount") / 100.0;
    // Half a level of tolerance, because the blurred values are not whole levels.
    let limit = v.float("threshold") / 255.0 - 0.5 / 255.0;
    let top = if ctx.hdr { f32::MAX } else { 1.0 };
    Img::from_rows(ctx, img.w, img.h, |y, row| {
        for ((o, p), q) in row.iter_mut().zip(img.row(y)).zip(soft.row(y)) {
            let (a, b) = (unpremul(*p), unpremul(*q));
            for c in 0..3 {
                let d = a[c] - b[c];
                let d = if d.abs() >= limit { d } else { 0.0 };
                o[c] = (a[c] + k * d).clamp(0.0, top) * p[3];
            }
            o[3] = p[3];
        }
    })
}

/// The blur that Smart Sharpen removes.
fn lens(ctx: &FilterContext, img: &Img, v: &Values) -> Result<Img, String> {
    let r = v.float("radius");
    match v.choice("remove") {
        0 => gaussian(ctx, img, r),
        1 => blur_scaled(ctx, img, r + 0.5, 40.0, |r| Kernel::polygon(&ring(48, None), r)),
        _ => motion(ctx, img, v.float("angle"), 2.0 * r + 1.0),
    }
}

fn smart_sharpen(s: &Surface, v: &Values, ctx: &FilterContext) -> Result<Surface, String> {
    let amount = v.float("amount") / 100.0;
    if amount <= 0.0 {
        return Ok(s.clone_surface());
    }
    let img = Img::premul(s);
    let (w, h) = (img.w, img.h);
    // The inverse of the blur is a sum of the terms blur^i(image) - blur^(i + 1)(image). Each
    // term is zero in flat areas, so the mean tone stays.
    let weights: &[f32] = if v.choice("remove") == 0 {
        // The response of a Gaussian is never negative. These are two steps of the iteration
        // e = e + w * (image - blur(e)) with w = 1.5 and then w = 1.
        &[2.5, -1.5]
    } else {
        // The response b of a disk and of a line is negative for some details, and there the
        // iteration makes the error larger. This is the least squares fit to 1 / b for b from
        // -0.25 to 1. The square of the gain counts with the factor 0.03, to limit the noise.
        &[-0.51, 11.34, -12.58]
    };
    let mut soft: Vec<Img> = Vec::with_capacity(weights.len());
    for i in 1..=weights.len() {
        let next = lens(ctx, soft.last().unwrap_or(&img), v)?;
        soft.push(next);
        ctx.report(0.6 * i as f32 / weights.len() as f32);
    }
    // A small difference is noise. The curve d^3 / (d^2 + t^2) removes it without a step.
    let noise = (v.float("reduceNoise") / 100.0 * 16.0 / 255.0).powi(2);
    let side = |fade: &str, width: &str, radius: &str| -> Result<Option<(f32, f32, Plane)>, String> {
        let f = v.float(fade) / 100.0;
        if f <= 0.0 {
            return Ok(None);
        }
        let tone = gaussian(ctx, &img, v.float(radius) * 0.5)?.map(|p: Px| if p[3] > 0.0 { [luma(p[0], p[1], p[2]) / p[3]] } else { [0.0] });
        Ok(Some((f, v.float(width) / 100.0, tone)))
    };
    let shadows = side("shadowFade", "shadowWidth", "shadowRadius")?;
    let lights = side("highlightFade", "highlightWidth", "highlightRadius")?;
    surface_rows(ctx, w, h, |y, row| {
        let (a, b, below) = (img.row_clamped(y as isize - 1), img.row(y), img.row_clamped(y as isize + 1));
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let i = y * w + x;
            let p = b[x];
            o.copy_from_slice(&s.data[i * 4..i * 4 + 4]);
            if p[3] <= 0.0 {
                continue;
            }
            let mut k = amount;
            if let Some((f, width, tone)) = &shadows {
                k *= 1.0 - f * (1.0 - smoothstep(0.0, *width, tone.px[i][0]));
            }
            if let Some((f, width, tone)) = &lights {
                k *= 1.0 - f * smoothstep(1.0 - width, 1.0, tone.px[i][0]);
            }
            let src = unpremul(p);
            // The range of the visible neighbors, to keep halos small.
            let near = [a[x], below[x], b[x.saturating_sub(1)], b[(x + 1).min(w - 1)]];
            for c in 0..3 {
                // The colors without the alpha. A blurred pixel without alpha has no color.
                let color = |v: Px| if v[3] > 1e-3 { v[c] / v[3] } else { src[c] };
                let (mut d, mut last) = (0.0f32, src[c]);
                for (blurred, weight) in soft.iter().zip(weights) {
                    let next = color(blurred.px[i]);
                    d += weight * (last - next);
                    last = next;
                }
                let d = if noise > 0.0 { d * d * d / (d * d + noise) } else { d };
                let v = src[c] + k * d;
                let (lo, hi) = near.iter().filter(|n| n[3] > 0.0).fold((src[c], src[c]), |(l, h), n| {
                    let n = n[c] / n[3];
                    (l.min(n), h.max(n))
                });
                // Outside the range, only a part of the change stays.
                let v = if v > hi {
                    hi + (v - hi) * 0.75
                } else if v < lo {
                    lo + (v - lo) * 0.75
                } else {
                    v
                };
                o[c] = byte(v);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::super::find;
    use super::super::img::surface_from;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::studio5::deep::DeepBuffer;
    use serde_json::{Value, json};

    fn run(id: &str, s: &Surface, p: Value) -> Surface {
        let f = find(id).unwrap();
        (f.run)(s, &f.values(&p).unwrap(), &FilterContext::default()).unwrap()
    }

    /// A vertical edge from 80 to 160 with a soft step.
    fn edge() -> Surface {
        let mut s = Surface::blank(40, 12);
        for y in 0..12 {
            for x in 0..40 {
                let v = match x {
                    0..19 => 80,
                    19 => 107,
                    20 => 133,
                    _ => 160,
                };
                s.set_pixel(x, y, Rgba8::new(v, v, v, 255));
            }
        }
        s
    }

    #[test]
    fn sharpen_has_the_known_kernel() {
        let mut s = Surface::new(5, 5, Rgba8::new(100, 100, 100, 255));
        s.set_pixel(2, 2, Rgba8::new(110, 100, 100, 255));
        let out = run("filter.sharpen.sharpen", &s, json!({}));
        // Center: 110 + (110 - 100). Neighbor: 100 - 10 / 8.
        assert_eq!((out.get_pixel(2, 2).r, out.get_pixel(1, 2).r, out.get_pixel(0, 0).r), (120, 99, 100));
        assert_eq!(run("filter.sharpen.sharpenMore", &s, json!({})).get_pixel(2, 2).r, 130);
    }

    #[test]
    fn the_unsharp_mask_adds_the_difference_to_the_blur() {
        let s = edge();
        let soft = run("filter.blur.gaussianBlur", &s, json!({"radius": 3}));
        let out = run("filter.sharpen.unsharpMask", &s, json!({"radius": 3, "amount": 150}));
        for x in 0..40 {
            let (p, b, o) = (s.get_pixel(x, 5).r as f32, soft.get_pixel(x, 5).r as f32, out.get_pixel(x, 5).r as f32);
            assert!((o - (p + 1.5 * (p - b))).abs() <= 1.3, "{x}: {o}");
        }
        assert_eq!(run("filter.sharpen.unsharpMask", &s, json!({"amount": 0})).data, s.data);
        // The largest difference is below the threshold.
        assert_eq!(run("filter.sharpen.unsharpMask", &s, json!({"radius": 3, "threshold": 60})).data, s.data);
    }

    #[test]
    fn the_deep_unsharp_mask_keeps_values_above_one() {
        let px: Vec<f32> = (0..20 * 5).flat_map(|i| [if i % 20 < 10 { 0.5 } else { 4.0 }, 0.5, 0.5, 1.0]).collect();
        let d = DeepBuffer { w: 20, h: 5, rgba: px.into() };
        let f = find("filter.sharpen.unsharpMask").unwrap();
        let v = f.values(&json!({"radius": 2})).unwrap();
        let out = f.run_deep().unwrap()(&d, &v, &FilterContext { hdr: true, ..Default::default() }).unwrap();
        assert!(out.rgba[(2 * 20 + 10) * 4] > 5.0 && out.rgba[(2 * 20 + 9) * 4] == 0.0);
        let out = f.run_deep().unwrap()(&d, &v, &FilterContext::default()).unwrap();
        assert!(out.rgba.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn smart_sharpen_restores_a_blurred_image() {
        let mut s = Surface::blank(60, 60);
        for y in 0..60u32 {
            for x in 0..60u32 {
                let v = 70 + if (x / 6 + y / 5) % 2 == 0 { 100 } else { 0 };
                s.set_pixel(x, y, Rgba8::new(v, v, v, 255));
            }
        }
        let error = |a: &Surface| -> f64 { a.data.iter().zip(&s.data).map(|(a, b)| (*a as f64 - *b as f64).powi(2)).sum::<f64>().sqrt() };
        for (remove, soft) in [
            ("gaussian", run("filter.blur.gaussianBlur", &s, json!({"radius": 1.2}))),
            ("motion", run("filter.blur.motionBlur", &s, json!({"distance": 3.4, "angle": 25}))),
        ] {
            let p = json!({"radius": 1.2, "remove": remove, "angle": 25, "reduceNoise": 0});
            let sharp = run("filter.sharpen.smartSharpen", &soft, p);
            assert!(error(&sharp) < 0.75 * error(&soft), "{remove}: {} {}", error(&sharp), error(&soft));
        }
    }

    #[test]
    fn smart_sharpen_fades_in_shadows_and_highlights() {
        let s = edge();
        let id = "filter.sharpen.smartSharpen";
        let full = run(id, &s, json!({"radius": 2}));
        let dark = run(id, &s, json!({"radius": 2, "shadowFade": 100, "shadowWidth": 100}));
        let light = run(id, &s, json!({"radius": 2, "highlightFade": 100, "highlightWidth": 100}));
        let change = |o: &Surface, x: u32| o.get_pixel(x, 5).r.abs_diff(s.get_pixel(x, 5).r);
        assert!(change(&full, 18) > 4 && change(&full, 21) > 4);
        assert!(change(&dark, 18) < change(&full, 18) && change(&light, 21) < change(&full, 21));
        assert_eq!(run(id, &s, json!({"amount": 0})).data, s.data);
    }

    #[test]
    fn sharpening_keeps_alpha_and_does_not_read_hidden_colors() {
        // The transparent pixels are white. They must not make the red pixels darker.
        let mut s = surface_from(12, 12, [255, 255, 255, 0].repeat(144));
        for y in 3..9 {
            for x in 3..9 {
                s.set_pixel(x, y, Rgba8::new(200, 30, 30, 255));
            }
        }
        for id in ["filter.sharpen.sharpen", "filter.sharpen.sharpenEdges", "filter.sharpen.unsharpMask"] {
            let out = run(id, &s, json!({}));
            assert_eq!(out.get_pixel(3, 5), Rgba8::new(200, 30, 30, 255), "{id}");
            assert_eq!(out.get_pixel(0, 0).a, 0, "{id}");
        }
    }
}
