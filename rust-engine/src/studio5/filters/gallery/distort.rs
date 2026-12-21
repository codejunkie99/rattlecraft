//! The distort filters of the gallery: Diffuse Glow, Glass and Ocean Ripple.

use super::buf::{Img, blur, luma, mix3, smoothstep};
use super::noise::{rnd, smooth_noise};
use super::relief::{GLASS, glass};
use super::{INVERT, SCALING, inks, level, px};
use crate::studio5::filters::registry::{FilterContext, ParamSpec, Values};

type Out = Result<Img, String>;

filters! { "Distort";
    "filter.distort.diffuseGlow", "Diffuse Glow…", recolored(diffuse_glow),
        "A glow in the background color over the light areas, with grain that shows the image.",
        [level("graininess", "Graininess", 0, 10, 6), level("glowAmount", "Glow Amount", 0, 20, 10), level("clearAmount", "Clear Amount", 0, 20, 15)];
    "filter.distort.glass", "Glass…", moved(glass_filter),
        "The image behind structured glass. The transparency moves with the image.",
        [level("distortion", "Distortion", 0, 20, 5), px("smoothness", "Smoothness", 1, 15, 3), ParamSpec::choice("texture", "Texture", GLASS, 2), SCALING, INVERT];
    "filter.distort.oceanRipple", "Ocean Ripple…", moved(ocean_ripple),
        "The image below moving water. The transparency moves with the image.",
        [px("rippleSize", "Ripple Size", 1, 15, 9), level("rippleMagnitude", "Ripple Magnitude", 0, 20, 9)];
}

fn diffuse_glow(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let grain = v.float("graininess") / 10.0;
    let glow = v.float("glowAmount") / 20.0;
    let clear = v.float("clearAmount") / 20.0;
    let paper = inks(cx).1;
    let tone = luma(s);
    let soft = blur(&tone, 7.0);
    let noise = smooth_noise(s.w, s.h, 0.4, cx.seed);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let t = tone.get(x, y) * 0.55 + soft.get(x, y) * 0.45;
        // The clear amount is the part of the tones without glow.
        let start = 0.05 + 0.55 * clear;
        let k = smoothstep(start - 0.30, start + 0.42, t) * (0.25 + 1.15 * glow);
        let n = noise.get(x, y) * grain;
        let haze = (k * (1.0 + n * 0.55) + (n * 0.06).max(0.0) * glow).clamp(0.0, 1.0);
        mix3(s.get(x, y), paper, haze)
    }))
}

fn glass_filter(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let kind = v.choice("texture");
    let scale = (v.float("scaling") / 100.0).clamp(0.05, 20.0);
    let smooth = v.float("smoothness").max(0.0);
    let height = glass(kind, s.w, s.h, scale, cx)?;
    let height = blur(&height, (smooth - 1.0).max(0.0) * 0.45);
    // The slope of the glass bends the light. Large structures have a small slope, so they get
    // a larger factor.
    let depth = v.float("distortion") * [16.0, 2.6, 3.4, 4.5, 4.0][kind.min(4)] * scale.max(0.5) * if v.bool("invert") { 1.0 } else { -1.0 };
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let (xi, yi) = (x as i32, y as i32);
        let dx = (height.at(xi + 1, yi) - height.at(xi - 1, yi)) * depth;
        let dy = (height.at(xi, yi + 1) - height.at(xi, yi - 1)) * depth;
        s.sample(x as f32 + dx, y as f32 + dy)
    }))
}

fn ocean_ripple(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let size = 6.0 + v.float("rippleSize").max(0.3) * 4.2;
    let strength = v.float("rippleMagnitude").max(0.0) * 0.62;
    // The surface is a sum of plane waves in random directions with nearly the same length.
    const WAVES: i32 = 9;
    let waves: Vec<[f32; 5]> = (0..WAVES)
        .map(|i| {
            let r = |j: i32| rnd(i, j, cx.seed ^ 0xF00D);
            // Most waves run up and down the image, as on a lake.
            let angle = std::f32::consts::PI * ((i as f32 + r(0)) / WAVES as f32);
            let k = std::f32::consts::TAU / (size * (0.65 + 0.9 * r(1)));
            let (sin, cos) = angle.sin_cos();
            let a = strength * (0.35 + 0.65 * sin) / (WAVES as f32).sqrt() * 1.35;
            [cos * k * 0.72, sin * k, r(2) * std::f32::consts::TAU, cos * a, sin * a]
        })
        .collect();
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let (fx, fy) = (x as f32, y as f32);
        let (mut dx, mut dy) = (0.0, 0.0);
        for w in &waves {
            let c = (w[0] * fx + w[1] * fy + w[2]).cos();
            dx += w[3] * c;
            dy += w[4] * c;
        }
        s.sample(fx + dx, fy + dy)
    }))
}
