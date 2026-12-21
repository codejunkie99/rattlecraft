//! Brush stroke filters: Accented Edges to Sumi-e.

use super::buf::{Img, Plane, blur, contrast, lum, luma, mix3, rgb, saturate, smear, smoothstep};
use super::flow::{flow_dog, flow_of, ink, kuwahara, lic};
use super::noise::{normal, smooth_noise, strokes};
use super::{FALLING, RISING, STROKE_DIRECTIONS, level, px, stroke_direction};
use crate::studio5::filters::registry::{FilterContext, ParamSpec, Values};

type Out = Result<Img, String>;

filters! { "Brush Strokes";
    "filter.brushStrokes.accentedEdges", "Accented Edges…", recolored(accented_edges),
        "Accents along the edges: white chalk for a high brightness, black ink for a low brightness.",
        [px("edgeWidth", "Edge Width", 1, 14, 2), level("edgeBrightness", "Edge Brightness", 0, 50, 38), level("smoothness", "Smoothness", 1, 15, 5)];
    "filter.brushStrokes.angledStrokes", "Angled Strokes…", recolored(angled_strokes),
        "Diagonal strokes: the light areas and the dark areas go in opposite directions.",
        [level("directionBalance", "Direction Balance", 0, 100, 50), px("strokeLength", "Stroke Length", 3, 50, 15), level("sharpness", "Sharpness", 0, 10, 3)];
    "filter.brushStrokes.crosshatch", "Crosshatch…", recolored(crosshatch),
        "Pencil hatching in two directions that keeps the details.",
        [px("strokeLength", "Stroke Length", 3, 50, 9), level("sharpness", "Sharpness", 0, 20, 6), level("strength", "Strength", 1, 3, 1)];
    "filter.brushStrokes.darkStrokes", "Dark Strokes…", recolored(dark_strokes),
        "Short dark strokes in the dark areas and long white strokes in the light areas.",
        [level("balance", "Balance", 0, 10, 5), level("blackIntensity", "Black Intensity", 0, 10, 6), level("whiteIntensity", "White Intensity", 0, 10, 2)];
    "filter.brushStrokes.inkOutlines", "Ink Outlines…", recolored(ink_outlines),
        "Fine pen lines over the details.",
        [px("strokeLength", "Stroke Length", 1, 50, 4), level("darkIntensity", "Dark Intensity", 0, 50, 20), level("lightIntensity", "Light Intensity", 0, 50, 10)];
    "filter.brushStrokes.spatter", "Spatter…", recolored(spatter),
        "Rough borders as from a spatter airbrush.",
        [px("sprayRadius", "Spray Radius", 0, 25, 10), level("smoothness", "Smoothness", 1, 15, 5)];
    "filter.brushStrokes.sprayedStrokes", "Sprayed Strokes…", recolored(sprayed_strokes),
        "Sprayed strokes of color in one direction.",
        [px("strokeLength", "Stroke Length", 0, 20, 12), px("sprayRadius", "Spray Radius", 0, 25, 7),
         ParamSpec::choice("strokeDirection", "Stroke Direction", STROKE_DIRECTIONS, 0)];
    "filter.brushStrokes.sumiE", "Sumi-e…", recolored(sumi_e),
        "A wet brush with black ink on rice paper: soft, dark borders.",
        [px("strokeWidth", "Stroke Width", 3, 15, 10), level("strokePressure", "Stroke Pressure", 0, 15, 2), level("contrast", "Contrast", 0, 40, 16)];
}

fn sharpen(img: &Img, sigma: f32, amount: f32) -> Img {
    img.zip(&blur(img, sigma), |a, b| [a[0] + (a[0] - b[0]) * amount, a[1] + (a[1] - b[1]) * amount, a[2] + (a[2] - b[2]) * amount, a[3]])
}

/// Adds gray noise. A smear turns it into streaks.
fn grainy(img: &Img, amount: f32, seed: u32) -> Img {
    Img::from_fn(img.w, img.h, |x, y| {
        let n = normal(x as i32, y as i32, seed) * amount;
        rgb(img.get(x, y), |c| c + n)
    })
}

fn accented_edges(s: &Img, v: &Values, _: &FilterContext) -> Out {
    let width = v.float("edgeWidth").max(0.5);
    let bright = v.float("edgeBrightness") / 25.0 - 1.0;
    let smooth = v.float("smoothness").max(0.5);
    let flow = flow_of(s, 1.2 + smooth * 0.35, RISING);
    let base = kuwahara(s, &flow, 1.2 + smooth * 0.42, 0.8, 4);
    let soft = blur(&base, 0.6);
    // The edge strength over all channels, so that edges between two hues get an accent too.
    let edge = Plane::from_fn(s.w, s.h, |x, y| {
        let (x, y) = (x as i32, y as i32);
        let (l, r, u, d) = (soft.at(x - 1, y), soft.at(x + 1, y), soft.at(x, y - 1), soft.at(x, y + 1));
        let sum: f32 = (0..3).map(|i| (r[i] - l[i]).powi(2) + (d[i] - u[i]).powi(2)).sum();
        let g = sum.sqrt();
        (g * g / (g * g + 0.006)).min(1.0)
    });
    let edge = lic(&edge, &flow, 2.0 + smooth * 0.4, 1.0);
    let wide = blur(&edge, width * 0.42);
    let gain = 1.0 + width * 0.22;
    Ok(base.zip(&wide, |p, e| {
        let k = (e * gain * 1.25).min(1.0);
        if bright >= 0.0 {
            // Chalk with a trace of the local color.
            let chalk = rgb(saturate(p, 1.3), |c| (c * 1.35 + 0.30).min(1.0));
            mix3(p, mix3(chalk, [1.0; 4], bright * 0.55), k * bright.sqrt())
        } else {
            rgb(p, |c| c * (1.0 + k * bright * 1.05).max(0.0))
        }
    }))
}

fn angled_strokes(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let limit = 1.0 - v.float("directionBalance") / 100.0;
    let half = v.float("strokeLength").max(1.0) * 0.5;
    let sharp = v.float("sharpness") / 10.0;
    let noisy = grainy(s, 0.16, cx.seed);
    let light = smear(&noisy, RISING, half, 0.35);
    let dark = smear(&noisy, FALLING, half, 0.35);
    let tone = blur(&luma(s), 1.5);
    let both = light.zip(&dark, |a, b| (a, b)).zip(&tone, |(a, b), t| {
        // The two ends of the balance give strokes in one direction only.
        let m = smoothstep(-0.12, 0.12, t * 1.24 - 0.12 - limit);
        mix3(b, a, m)
    });
    Ok(sharpen(&both, 1.1, 0.35 + sharp * 2.6))
}

fn crosshatch(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let length = v.float("strokeLength").max(1.0);
    let sharp = v.float("sharpness") / 20.0;
    let mut img = s.clone();
    for pass in 0..v.int("strength").clamp(1, 3) as u32 {
        let seed = cx.seed ^ (pass * 0x101);
        let noisy = grainy(&img, 0.13, seed);
        let a = smear(&noisy, RISING, length * 0.5, 0.3);
        let b = smear(&noisy, FALLING, length * 0.5, 0.3);
        // At each place one of the two directions is on top.
        let ma = strokes(s.w, s.h, RISING, length * 1.6, 2.2, seed ^ 5);
        let mb = strokes(s.w, s.h, FALLING, length * 1.6, 2.2, seed ^ 6);
        let top = ma.zip(&mb, |a, b| smoothstep(-0.10, 0.10, a - b));
        img = sharpen(&a.zip(&b, |a, b| (a, b)).zip(&top, |(a, b), t| mix3(b, a, t)), 0.9, 0.5 + sharp * 3.2);
    }
    Ok(img)
}

fn dark_strokes(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let limit = 0.12 + 0.76 * v.float("balance") / 10.0;
    let black = v.float("blackIntensity") / 10.0;
    let white = v.float("whiteIntensity") / 10.0;
    let short = strokes(s.w, s.h, FALLING, 8.0, 2.0, cx.seed);
    let long = strokes(s.w, s.h, RISING, 34.0, 2.4, cx.seed ^ 1);
    let a = smear(s, FALLING, 3.0, 0.4);
    let b = smear(s, RISING, 9.0, 0.4);
    let tone = blur(&luma(s), 1.0);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let t = tone.get(x, y);
        let m = smoothstep(limit - 0.14, limit + 0.14, t);
        let (dark, light) = (a.get(x, y), b.get(x, y));
        // Tight strokes: the darker the area, the more ink.
        let d = (1.0 - smoothstep(0.0, limit + 0.14, t)) * 0.75 + 0.25;
        let k = black * d * (0.45 + 0.95 * smoothstep(0.25, 0.75, short.get(x, y)));
        let dark = rgb(dark, |c| c * (1.0 - k).max(0.0));
        let w = white * (0.25 + 0.75 * t) * smoothstep(0.45, 0.80, long.get(x, y));
        let streak = 1.0 - 0.16 * black * smoothstep(0.55, 0.10, long.get(x, y));
        let light = rgb(light, |c| {
            let c = c * streak;
            c + (1.0 - c) * w
        });
        mix3(dark, light, m)
    }))
}

fn ink_outlines(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let length = v.float("strokeLength").max(0.5);
    let dark = v.float("darkIntensity") / 50.0;
    let pale = v.float("lightIntensity") / 50.0;
    let flow = flow_of(s, 1.4 + (length * 0.08).min(2.0), RISING);
    let tone = luma(s);
    let lines = flow_dog(&tone, &flow, 0.75, 14.0, 2.0 + length * 0.7);
    let hatch = strokes(s.w, s.h, RISING, 5.0 + length * 1.8, 1.0, cx.seed);
    let base = smear(s, RISING, 0.6 + length * 0.28, 0.5);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let t = tone.get(x, y);
        let line = ink(lines.get(x, y), 0.10 + 0.30 * dark, 3.0) * (0.35 + 0.95 * dark).min(1.0);
        // Pen hatching: more strokes in the darker areas.
        let h = hatch.get(x, y);
        let shadow = dark * 1.05 * (1.0 - smoothstep(0.05, 0.75, t)) * smoothstep(0.75, 0.25, h);
        let high = pale * smoothstep(0.25, 0.95, t) * smoothstep(0.35, 0.80, h);
        let p = rgb(base.get(x, y), |c| {
            let c = c * (1.0 - shadow).max(0.0);
            c + (1.0 - c) * high
        });
        rgb(p, |c| c * (1.0 - line))
    }))
}

fn spatter(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let radius = v.float("sprayRadius").max(0.0);
    let sigma = 0.25 + (v.float("smoothness").max(0.0) - 1.0).max(0.0) * 0.30;
    let nx = smooth_noise(s.w, s.h, sigma, cx.seed);
    let ny = smooth_noise(s.w, s.h, sigma, cx.seed ^ 0x77);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        // Two thirds of the drops stay within the half radius.
        s.sample(x as f32 + nx.get(x, y) * radius * 0.5, y as f32 + ny.get(x, y) * radius * 0.5)
    }))
}

fn sprayed_strokes(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let length = v.float("strokeLength").max(0.0);
    let radius = v.float("sprayRadius").max(0.0);
    let dir = stroke_direction(v.choice("strokeDirection"));
    let along = strokes(s.w, s.h, dir, 4.0 + length * 1.4, 1.5, cx.seed);
    let across = strokes(s.w, s.h, dir, 2.0 + length * 0.5, 1.2, cx.seed ^ 0x33);
    let out = Img::from_fn(s.w, s.h, |x, y| {
        let a = (along.get(x, y) - 0.5) * 2.0 * (length + radius * 0.4);
        let b = (across.get(x, y) - 0.5) * 1.3 * radius;
        s.sample(x as f32 + dir.0 * a - dir.1 * b, y as f32 + dir.1 * a + dir.0 * b)
    });
    Ok(sharpen(&out, 1.0, 0.35))
}

fn sumi_e(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let width = v.float("strokeWidth").max(1.0);
    let pressure = v.float("strokePressure") / 15.0;
    let hard = v.float("contrast") / 40.0;
    let bristle = strokes(s.w, s.h, RISING, width * 3.2, 1.6 + width * 0.08, cx.seed);
    // The wet brush pulls the dark tones along the stroke.
    let heavy = s.zip(&bristle, |p, m| {
        let k = 0.03 + (1.0 - lum(p)).max(0.0).powi(4) * (0.4 + 1.2 * m);
        [p[0] * k, p[1] * k, p[2] * k, k]
    });
    let spread = smear(&blur(&heavy, 0.3 + width * 0.05), RISING, width * 0.95, 0.5);
    let flow = flow_of(s, 1.5 + width * 0.2, RISING);
    let lines = flow_dog(&luma(s), &flow, 0.6 + width * 0.16, 9.0, 3.0 + width * 0.5).map(|t| ink(t, 0.16, 3.0));
    let lines = smear(&blur(&lines, width * 0.12), RISING, width * 0.55, 0.6);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let q = spread.get(x, y);
        let k = 1.0 / q[3].max(1e-6);
        let p = mix3(s.get(x, y), [q[0] * k, q[1] * k, q[2] * k, 1.0], 0.86);
        let edge = (lines.get(x, y) * (0.85 + 0.9 * pressure)).min(1.0);
        let streak = 1.0 - (0.10 + 0.25 * pressure) * (bristle.get(x, y) - 0.35).max(0.0);
        rgb(saturate(p, 1.1), |c| contrast(c * streak, 0.42, hard * 1.6) * (1.0 - edge))
    }))
}
