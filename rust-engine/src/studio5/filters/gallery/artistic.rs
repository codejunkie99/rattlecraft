//! Artistic filters: Colored Pencil to Watercolor.

use super::brush::{Canvas, Layer, Tip};
use super::buf::{Img, Plane, blur, contrast, lum, luma, mix, mix3, rgb, saturate, shrink, smear, smoothstep};
use super::flow::{Flow, flow_dog, flow_of, ink, kuwahara, lic};
use super::noise::{covered, displace, fbm, normal, smooth_noise, strokes, uniform};
use super::relief::{light, shade, texture};
use super::segment::{classify, draw_areas, palette, simplify};
use super::{FALLING, INVERT, RISING, SCALING, color, inks, level, light_param, px, texture_param};
use crate::studio5::filters::registry::{FilterContext, ParamSpec, Values};

type Out = Result<Img, String>;

filters! { "Artistic";
    "filter.artistic.coloredPencil", "Colored Pencil…", recolored(colored_pencil),
        "Crosshatched pencil strokes on paper with the background color. Strong detail keeps more strokes.",
        [px("pencilWidth", "Pencil Width", 1, 24, 4), level("strokePressure", "Stroke Pressure", 0, 15, 8), level("paperBrightness", "Paper Brightness", 0, 50, 25)];
    "filter.artistic.cutout", "Cutout…", recolored(cutout),
        "Flat pieces of colored paper with simple polygon edges.",
        [level("numberOfLevels", "Number of Levels", 2, 8, 4), level("edgeSimplicity", "Edge Simplicity", 0, 10, 4), level("edgeFidelity", "Edge Fidelity", 1, 3, 2)];
    "filter.artistic.dryBrush", "Dry Brush…", recolored(dry_brush),
        "Bristle strokes with little paint along the edges, and fewer tones.",
        [px("brushSize", "Brush Size", 0, 10, 2), level("brushDetail", "Brush Detail", 0, 10, 8), level("texture", "Texture", 1, 3, 1)];
    "filter.artistic.filmGrain", "Film Grain…", recolored(film_grain),
        "Even grain in the shadows and midtones, and brighter, more saturated highlights.",
        [level("grain", "Grain", 0, 20, 4), level("highlightArea", "Highlight Area", 0, 20, 0), level("intensity", "Intensity", 0, 10, 10)];
    "filter.artistic.fresco", "Fresco…", recolored(fresco),
        "Short round dabs in dark, strong tones with black outlines on plaster.",
        [px("brushSize", "Brush Size", 0, 10, 2), level("brushDetail", "Brush Detail", 0, 10, 8), level("texture", "Texture", 1, 3, 1)];
    "filter.artistic.neonGlow", "Neon Glow…", recolored(neon_glow),
        "A glow around the outlines between the foreground and background colors. A negative size makes the glow inside.",
        [px("glowSize", "Glow Size", -24, 24, 5), level("glowBrightness", "Glow Brightness", 0, 50, 15), ParamSpec::color("glowColor", "Glow Color", [0, 0, 255])];
    "filter.artistic.paintDaubs", "Paint Daubs…", recolored(paint_daubs),
        "Daubs of paint with crisp borders and six brush types.",
        [px("brushSize", "Brush Size", 1, 50, 8), level("sharpness", "Sharpness", 0, 40, 7),
         ParamSpec::choice("brushType", "Brush Type", &["Simple", "Light Rough", "Dark Rough", "Wide Sharp", "Wide Blurry", "Sparkle"], 0)];
    "filter.artistic.paletteKnife", "Palette Knife…", recolored(palette_knife),
        "Flat strokes of a painting knife. The strokes are smaller where the image has detail.",
        [px("strokeSize", "Stroke Size", 1, 50, 25), level("strokeDetail", "Stroke Detail", 1, 3, 3), level("softness", "Softness", 0, 10, 0)];
    "filter.artistic.plasticWrap", "Plastic Wrap…", recolored(plastic_wrap),
        "Shiny plastic film over the shapes of the image.",
        [level("highlightStrength", "Highlight Strength", 0, 20, 15), level("detail", "Detail", 1, 15, 9), px("smoothness", "Smoothness", 1, 15, 7)];
    "filter.artistic.posterEdges", "Poster Edges…", recolored(poster_edges),
        "Fewer tones and black lines along the edges.",
        [px("edgeThickness", "Edge Thickness", 0, 10, 2), level("edgeIntensity", "Edge Intensity", 0, 10, 1), level("posterization", "Posterization", 0, 6, 2)];
    "filter.artistic.roughPastels", "Rough Pastels…", recolored(rough_pastels),
        "Diagonal chalk strokes on a texture. The texture shows more in dark areas.",
        [px("strokeLength", "Stroke Length", 0, 40, 6), level("strokeDetail", "Stroke Detail", 1, 20, 4), texture_param(2), SCALING,
         level("relief", "Relief", 0, 50, 20), light_param(0), INVERT];
    "filter.artistic.smudgeStick", "Smudge Stick…", recolored(smudge_stick),
        "Short diagonal smears of the dark areas, and brighter highlights.",
        [px("strokeLength", "Stroke Length", 0, 10, 2), level("highlightArea", "Highlight Area", 0, 20, 0), level("intensity", "Intensity", 0, 10, 10)];
    "filter.artistic.sponge", "Sponge…", recolored(sponge),
        "Blotches of contrasting tone, as from a wet sponge.",
        [px("brushSize", "Brush Size", 0, 10, 2), level("definition", "Definition", 0, 25, 12), level("smoothness", "Smoothness", 1, 15, 5)];
    "filter.artistic.underpainting", "Underpainting…", recolored(underpainting),
        "A soft first painting on a texture, with the final image painted over it.",
        [px("brushSize", "Brush Size", 0, 40, 6), level("textureCoverage", "Texture Coverage", 0, 40, 16), texture_param(2), SCALING,
         level("relief", "Relief", 0, 50, 4), light_param(4), INVERT];
    "filter.artistic.watercolor", "Watercolor…", recolored(watercolor),
        "Transparent washes with dark, saturated borders on paper.",
        [level("brushDetail", "Brush Detail", 1, 14, 9), level("shadowIntensity", "Shadow Intensity", 0, 10, 1), level("texture", "Texture", 1, 3, 1)];
}

/// Moves the brightness to a small number of steps with soft transitions (Winnemoeller et al.
/// 2006). `hard` sets the slope of the transitions.
pub fn soft_steps(p: [f32; 4], steps: f32, hard: f32) -> [f32; 4] {
    let l = lum(p);
    let x = l * steps;
    let n = (x - 0.5).floor();
    let t = x - 0.5 - n;
    let s = 0.5 + 0.5 * ((t - 0.5) * hard).tanh() / (0.5 * hard).tanh();
    let d = (n + 0.5 + s) / steps - l;
    rgb(p, |c| c + d)
}

fn colored_pencil(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let width = v.float("pencilWidth").max(0.6);
    let pressure = v.float("strokePressure") / 15.0;
    let bright = v.float("paperBrightness") / 50.0;
    let paper = rgb(inks(cx).1, |c| c * bright);
    let tone = luma(s);
    let detail = tone.zip(&blur(&tone, width * 0.8 + 2.0), |a, b| (a - b).abs());
    let detail = blur(&detail, width * 0.3 + 0.8);
    let rising = strokes(s.w, s.h, RISING, width * 5.0 + 10.0, width * 0.8, cx.seed);
    let falling = strokes(s.w, s.h, FALLING, width * 4.0 + 8.0, width * 0.8, cx.seed ^ 0x51);
    // The pencil carries the color along its stroke.
    let drawn = smear(s, RISING, width, 0.5);
    let masks = rising.zip(&falling, |a, b| [a, b, 0.0, 0.0]);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let near = smoothstep(0.012, 0.075, detail.get(x, y));
        let cover = (pressure * 0.62 + near * (0.30 + 0.60 * pressure)).min(1.0);
        let m = masks.get(x, y);
        let (a, b) = (covered(m[0], cover, 0.14), covered(m[1], cover * 0.72, 0.14));
        // The grain of the paper breaks the strokes.
        let grain = 0.86 + 0.10 * normal(x as i32, y as i32, cx.seed ^ 7);
        let k = (1.0 - (1.0 - 0.82 * a) * (1.0 - 0.70 * b)) * grain;
        let c = saturate(drawn.get(x, y), 1.25);
        mix3(paper, c, k.clamp(0.0, 1.0))
    }))
}

fn cutout(s: &Img, v: &Values, _: &FilterContext) -> Out {
    let levels = v.int("numberOfLevels").clamp(2, 8) as usize;
    let simple = v.float("edgeSimplicity").clamp(0.0, 10.0);
    let loose = [1.5, 1.0, 0.6][v.int("edgeFidelity").clamp(1, 3) as usize - 1];
    let f = if s.w.min(s.h) < 200 { 1 } else { 2 };
    let small = shrink(s, f);
    let k = 1.0 / f as f32;
    let flat = kuwahara(&small, &flow_of(&small, 2.0, RISING), (2.0 + simple * 0.6) * k * loose + 1.0, 0.3, 4);
    // Strong colors keep areas with the same tone and a different hue apart.
    let flat = flat.map(|p| rgb(saturate(p, 1.35), |c| c.clamp(0.0, 1.0)));
    // Each level of the tone needs several sheets of paper, because areas with the same tone
    // can have different colors.
    let colors = palette(&flat, 4 * levels - 5);
    let mut labels = classify(&flat, &colors);
    for _ in 0..2 {
        simplify(&mut labels, small.w, small.h, colors.len(), (0.5 + simple * 0.55) * k * loose + 0.4);
    }
    Ok(draw_areas(&labels, small.w, small.h, &colors, f as f32, (0.5 + simple * 0.18) * loose, s.w, s.h))
}

fn dry_brush(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let width = 4.0 + v.float("brushSize").max(0.0) * 1.7;
    let detail = v.float("brushDetail") / 10.0;
    let rough = v.float("texture");
    let flow = flow_of(s, 1.5 + width * 0.35, RISING);
    let mut c = Canvas::new(blur(s, width * 0.4));
    let base = Layer {
        tip: Tip::Bristle,
        length: width * 4.5,
        width: width * 1.6,
        spacing: 0.55,
        turn: 0.22,
        vary: 0.018 * rough,
        threshold: 0.0,
        opacity: 0.95,
    };
    c.paint(s, &flow, &base, cx.seed);
    c.paint(s, &flow, &Layer { length: width * 2.8, width: width * 0.9, threshold: 0.16 - 0.10 * detail, ..base }, cx.seed ^ 1);
    if detail > 0.25 {
        let fine = Layer { length: width * 1.5, width: width * 0.45, threshold: 0.26 - 0.16 * detail, ..base };
        c.paint(s, &flow, &fine, cx.seed ^ 2);
    }
    let shine = shade(&c.height, 0.35 + rough * 0.45, light(3));
    let steps = 8.0 + detail * 8.0;
    Ok(c.img.zip(&shine, |p, l| rgb(soft_steps(p, steps, 3.0), |c| c + l * 0.32)))
}

fn film_grain(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let grain = v.float("grain") / 20.0;
    let area = v.float("highlightArea") / 20.0;
    let power = v.float("intensity") / 10.0;
    let noise = smooth_noise(s.w, s.h, 0.45, cx.seed);
    let start = 0.72 - 0.70 * area;
    Ok(s.zip(&noise, |p, n| {
        let high = smoothstep(start, start + 0.38, lum(p)) * power;
        let c = rgb(saturate(p, 1.0 + 0.45 * high), |c| c + (1.0 - c) * high * 0.42);
        // The grain is smooth in the light areas, and the saturated colors carry it.
        let k = grain * mix(0.40, 0.16, high);
        rgb(saturate(c, 1.0 + n * k * 0.8 * high), |c| c + n * k)
    }))
}

/// Sharp dark lines at the edges, from 0 (no ink) to 1.
fn outlines(tone: &Plane, flow: &Flow, sigma: f32, gain: f32, level: f32) -> Plane {
    flow_dog(tone, flow, sigma, gain, 3.0 + sigma * 3.0).map(|v| ink(v, level, 5.0))
}

fn fresco(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let size = 4.0 + v.float("brushSize").max(0.0) * 1.7;
    let detail = v.float("brushDetail") / 10.0;
    let rough = v.float("texture");
    let flow = flow_of(s, 1.5 + size * 0.3, RISING);
    let mut c = Canvas::new(blur(s, size * 0.5));
    let base = Layer {
        tip: Tip::Round,
        length: size * 2.0,
        width: size * 1.7,
        spacing: 0.5,
        turn: 0.5,
        vary: 0.03 + 0.012 * rough,
        threshold: 0.0,
        opacity: 0.92,
    };
    c.paint(s, &flow, &base, cx.seed);
    let fine = Layer { length: size * 0.95, width: size * 0.8, threshold: 0.22 - 0.14 * detail, vary: 0.02, ..base };
    c.paint(s, &flow, &fine, cx.seed ^ 1);
    let lines = outlines(&luma(s), &flow, 0.9 + size * 0.06, 7.0 + 5.0 * detail, 0.12);
    let shine = shade(&c.height, 0.7 + rough * 0.4, light(3));
    let extra = lines.zip(&shine, |a, b| [a, b, 0.0, 0.0]);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let e = extra.get(x, y);
        let plaster = 0.05 * rough * fbm(x as f32 * 0.09, y as f32 * 0.09, 3, cx.seed);
        let p = saturate(c.img.get(x, y), 1.2);
        // Wet plaster takes the paint: the tones get deep and the shadows go to black.
        rgb(p, |c| (contrast(c.max(0.0).powf(1.25), 0.42, 0.35) + e[1] * 0.35 + plaster * c) * (1.0 - 0.92 * e[0]))
    }))
}

fn neon_glow(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let size = v.float("glowSize");
    let bright = v.float("glowBrightness") / 50.0;
    let glow = color(v.color("glowColor"));
    let (dark, pale) = inks(cx);
    let tone = luma(s);
    // A negative size inverts the tones, so the glow lies inside the shapes.
    let tone = if size < 0.0 { tone.map(|t| 1.0 - t) } else { tone };
    let r = size.abs();
    let sharp = blur(&tone, 0.8);
    let soft = blur(&tone, 1.2 + r * 0.45);
    let edge = Plane::from_fn(s.w, s.h, |x, y| {
        let (x, y) = (x as i32, y as i32);
        let gx = sharp.at(x + 1, y) - sharp.at(x - 1, y);
        let gy = sharp.at(x, y + 1) - sharp.at(x, y - 1);
        ((gx * gx + gy * gy).sqrt() * 3.0).min(1.0)
    });
    let halo = blur(&edge, 1.0 + r * 0.8);
    let near = blur(&edge, 0.8 + r * 0.15);
    let light = halo.zip(&near, |a, b| [a, b, 0.0, 0.0]);
    let gain = 1.0 + r * 0.22;
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let t = soft.get(x, y) * 0.75 + sharp.get(x, y) * 0.25;
        let l = light.get(x, y);
        let base = mix3(dark, pale, smoothstep(0.10, 1.05, t) * 0.92);
        // The glow color fills the middle tones and is strongest near the outlines.
        let body = bright * (1.1 * smoothstep(0.02, 0.45, t) * (1.0 - smoothstep(0.55, 1.0, t)) + 0.35);
        let tinted = mix3(base, glow, body.clamp(0.0, 0.85));
        let aura = (l[0] * gain * 1.3 + l[1] * 0.8) * bright * 2.6;
        let mut o = tinted;
        for i in 0..3 {
            o[i] = 1.0 - (1.0 - tinted[i]) * (1.0 - (glow[i] * aura).min(1.0));
        }
        // The middle of a neon tube is almost white.
        mix3(o, [1.0; 4], (l[1] * bright * 1.6 - 0.25).clamp(0.0, 0.75))
    }))
}

/// Adds `amount` of the difference to a blurred copy.
fn sharpen(img: &Img, sigma: f32, amount: f32) -> Img {
    if amount <= 0.0 {
        return img.clone();
    }
    img.zip(&blur(img, sigma), |a, b| [a[0] + (a[0] - b[0]) * amount, a[1] + (a[1] - b[1]) * amount, a[2] + (a[2] - b[2]) * amount, a[3]])
}

fn paint_daubs(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let kind = v.choice("brushType");
    let wide = kind == 3 || kind == 4;
    let r = 1.2 + v.float("brushSize").max(0.0) * if wide { 0.75 } else { 0.45 };
    let sharp = v.float("sharpness") / 40.0;
    let flow = flow_of(s, 1.2 + r * 0.3, RISING);
    let mut c = Canvas::new(kuwahara(s, &flow, r * 0.8, if wide { 1.0 } else { 0.5 }, 4));
    let size = 2.5 + r * if wide { 2.6 } else { 2.0 };
    let dab = Layer {
        tip: Tip::Round,
        length: size * if wide { 1.9 } else { 1.35 },
        width: size,
        spacing: 0.62,
        turn: 0.35,
        vary: 0.022,
        threshold: 0.0,
        opacity: 0.88,
    };
    c.paint(s, &flow, &dab, cx.seed);
    // Small dabs bring the details back.
    c.paint(s, &flow, &Layer { length: size * 0.65, width: size * 0.45, threshold: 0.12, vary: 0.012, ..dab }, cx.seed ^ 1);
    let shine = shade(&c.height, 0.9 + sharp * 2.2, light(3));
    let daubs = c.img.zip(&shine, |p, l| rgb(p, |c| c + l * 0.34));
    let mut img = sharpen(&daubs, 0.7 + r * 0.12, 0.3 + sharp * 3.0 + if kind == 3 { 0.8 } else { 0.0 });
    match kind {
        1 | 2 => {
            // Hairs of the brush leave light or dark traces along the daubs.
            let hair = lic(&smooth_noise(s.w, s.h, 0.7, cx.seed), &flow, 3.0 + r, 1.0);
            let sign = if kind == 1 { 0.20 } else { -0.22 };
            img = img.zip(&hair, |p, n| rgb(p, |c| c + (n * 1.3 - 0.1).max(0.0) * sign));
        }
        4 => img = blur(&img, r * 0.35),
        5 => {
            // Bright borders between the daubs, and strong local contrast.
            let soft = blur(&daubs, 1.0 + r * 0.5);
            img = img.zip(&soft, |p, q| {
                let d = lum(p) - lum(q);
                rgb(saturate(p, 1.25), |c| c + (d.abs() * 4.2 - 0.05).clamp(0.0, 0.8))
            });
        }
        _ => {}
    }
    Ok(img)
}

fn palette_knife(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let width = 2.5 + v.float("strokeSize").max(0.0) * 0.55;
    let detail = v.int("strokeDetail").clamp(1, 3);
    let soft = v.float("softness");
    let flow = flow_of(s, 2.0 + width * 0.35, RISING);
    let mut c = Canvas::new(blur(s, width * 0.8));
    let base = Layer { tip: Tip::Knife, length: width * 2.1, width, spacing: 0.62, turn: 0.35, vary: 0.022, threshold: 0.0, opacity: 1.0 };
    c.paint(s, &flow, &base, cx.seed);
    for i in 1..detail {
        let k = 0.55f32.powi(i);
        let l = Layer { length: width * 2.0 * k, width: (width * k).max(2.0), threshold: 0.13, turn: 0.25, ..base };
        c.paint(s, &flow, &l, cx.seed ^ i as u32);
    }
    let shine = shade(&c.height, 1.1, light(3));
    let out = c.img.zip(&shine, |p, l| rgb(p, |c| c + l * 0.30));
    Ok(blur(&out, soft * 0.45))
}

fn plastic_wrap(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let power = v.float("highlightStrength") / 20.0;
    let detail = v.float("detail").clamp(1.0, 15.0);
    let smooth = v.float("smoothness").max(0.5);
    let tone = blur(&luma(s), 0.8 + (15.0 - detail) * 0.28);
    // The film rises over each edge and sinks between the edges.
    let edge = Plane::from_fn(s.w, s.h, |x, y| {
        let (x, y) = (x as i32, y as i32);
        let gx = tone.at(x + 1, y) - tone.at(x - 1, y);
        let gy = tone.at(x, y + 1) - tone.at(x, y - 1);
        let g = (gx * gx + gy * gy).sqrt();
        g / (g + 0.045)
    });
    let height = blur(&edge, 1.2 + smooth * 0.55);
    let folds = smooth_noise(s.w, s.h, 6.0 + smooth * 2.0, cx.seed);
    // The tone of the image lifts the film too, so the light also follows round shapes.
    let lift = 8.0 + smooth * 2.7;
    let body = blur(&tone, 1.5 + smooth * 0.6);
    let height = Plane::from_fn(s.w, s.h, |x, y| height.get(x, y) * lift + folds.get(x, y) * 1.1 + body.get(x, y) * (12.0 + smooth * 2.8));
    // Two lamps make the reflections. Both stand low, so only slopes send light to the eye.
    let lamps = [([-0.52f32, -0.60, 0.608], 26.0, 1.0), ([0.62, 0.36, 0.697], 60.0, 0.55)];
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let p = s.get(x, y);
        let (xi, yi) = (x as i32, y as i32);
        let dx = (height.at(xi + 1, yi) - height.at(xi - 1, yi)) * 0.5;
        let dy = (height.at(xi, yi + 1) - height.at(xi, yi - 1)) * 0.5;
        let nz = 1.0 / (1.0 + dx * dx + dy * dy).sqrt();
        // The view direction (0, 0, 1) reflected at the normal (-dx, -dy, 1) * nz.
        let (rx, ry, rz) = (-2.0 * nz * nz * dx, -2.0 * nz * nz * dy, 2.0 * nz * nz - 1.0);
        let mut shine = 0.0;
        for (l, sharp, k) in lamps {
            shine += (rx * l[0] + ry * l[1] + rz * l[2]).max(0.0).powf(sharp) * k;
        }
        let shine = (shine * power * 1.45).min(0.96);
        // A steep film sends less light through.
        let dim = 1.0 - 0.38 * power * (1.0 - nz);
        rgb(p, |c| {
            let c = c * dim;
            c + (1.0 - c) * shine
        })
    }))
}

fn poster_edges(s: &Img, v: &Values, _: &FilterContext) -> Out {
    let thick = v.float("edgeThickness").max(0.0);
    let strong = v.float("edgeIntensity") / 10.0;
    let steps = 3.0 + v.float("posterization").max(0.0) * 1.6;
    let flow = flow_of(s, 2.2, RISING);
    let flat = kuwahara(s, &flow, 3.2, 0.8, 4);
    let lines = outlines(&luma(s), &flow, 0.6 + thick * 0.28, 14.0 + strong * 24.0, 0.16 + strong * 0.20);
    Ok(flat.zip(&lines, |p, i| {
        let k = 1.0 - (i * 1.15).min(1.0);
        rgb(saturate(soft_steps(p, steps, 9.0), 1.15), |c| c.max(0.0) * k)
    }))
}

fn rough_pastels(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let length = v.float("strokeLength").max(0.0);
    let detail = v.float("strokeDetail") / 20.0;
    let t = texture(s.w, s.h, v, cx)?;
    let relief = shade(&blur(&t.height, 0.5), 0.3 + v.float("relief") * 0.055, t.light);
    let base = smear(s, RISING, 1.5 + length * 0.6, 0.6);
    let marks = strokes(s.w, s.h, RISING, 10.0 + length * 1.5, 3.2 - 2.0 * detail, cx.seed);
    let wild = strokes(s.w, s.h, RISING, 24.0 + length * 2.0, 5.0, cx.seed ^ 3);
    let amount = 0.12 + 0.34 * detail;
    let depth = v.float("relief") * 0.018;
    let marks = marks.zip(&wild, |a, b| a * 0.65 + b * 0.35 - 0.5);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let p = base.get(x, y);
        let l = lum(p);
        // Bright chalk is thick and hides the texture. Dark chalk is thin.
        let thin = 1.0 - 0.75 * smoothstep(0.25, 0.85, l);
        // Thin chalk stays on the high parts of the texture only.
        let gap = (0.60 - t.height.get(x, y)).max(0.0) * thin * depth;
        let k = marks.get(x, y) * amount * 2.0;
        rgb(saturate(p, 1.15), |c| c * (1.0 + k * 0.9) + k * 0.10 + relief.get(x, y) * thin * 0.75 - gap * c)
    }))
}

fn smudge_stick(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let half = 2.5 + v.float("strokeLength").max(0.0) * 2.2;
    let area = v.float("highlightArea") / 20.0;
    let power = v.float("intensity") / 10.0;
    // Dark pixels have a larger weight, so the smear spreads the dark areas.
    let marks = strokes(s.w, s.h, RISING, half * 3.0, 2.0, cx.seed);
    let heavy = s.zip(&marks, |p, m| {
        let k = 0.06 + (1.0 - lum(p)).max(0.0).powi(3) * (0.35 + 1.3 * m);
        [p[0] * k, p[1] * k, p[2] * k, k]
    });
    let spread = smear(&heavy, RISING, half, 0.4).map(|p| p_div(p));
    let start = 0.62 - 0.60 * area;
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let q = spread.get(x, y);
        let l = lum(s.get(x, y));
        let high = smoothstep(start, start + 0.34, l) * power;
        // The light areas get brighter and lose detail.
        let soft = mix3(q, s.get(x, y), 0.25 * high);
        let streak = (marks.get(x, y) - 0.5) * 0.10 * (1.0 - high);
        rgb(soft, |c| {
            let c = c * (1.0 + streak);
            c + (1.0 - c) * high * 0.48
        })
    }))
}

/// Divides the color by the weight in the fourth value.
fn p_div(p: [f32; 4]) -> [f32; 4] {
    let k = 1.0 / p[3].max(1e-6);
    [p[0] * k, p[1] * k, p[2] * k, 1.0]
}

fn sponge(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let size = 1.6 + v.float("brushSize").max(0.0) * 1.0;
    let definition = v.float("definition") / 25.0;
    let soft = 0.10 + v.float("smoothness") * 0.055;
    let flow = flow_of(s, 1.5 + size * 0.4, RISING);
    let flat = kuwahara(s, &flow, 1.5 + size * 1.1, 0.0, 4);
    let big = smooth_noise(s.w, s.h, size * 1.15, cx.seed);
    let small = smooth_noise(s.w, s.h, size * 0.42, cx.seed ^ 9);
    let print = big.zip(&small, |a, b| {
        // The sponge touches the paper with islands. Small pores inside them stay open.
        let island = smoothstep(-soft, soft, a * 0.85 + b * 0.35 - 0.10);
        island * (1.0 - 0.75 * smoothstep(0.9, 1.3 + soft, b - a * 0.25))
    });
    let shift = smooth_noise(s.w, s.h, size * 2.6, cx.seed ^ 21);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let p = flat.get(x, y);
        let m = print.get(x, y);
        let k = definition * (0.60 + 0.17 * shift.get(x, y));
        let dark = rgb(saturate(p, 1.12), |c| c * (1.0 - 0.80 * k));
        let pale = rgb(p, |c| c + (1.0 - c) * 0.34 * k);
        mix3(pale, dark, m)
    }))
}

fn underpainting(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let width = 3.0 + v.float("brushSize").max(0.0) * 0.75;
    let cover = v.float("textureCoverage") / 40.0;
    let t = texture(s.w, s.h, v, cx)?;
    let relief = shade(&blur(&t.height, 0.6), 0.3 + v.float("relief") * 0.10, t.light);
    let patch = smooth_noise(s.w, s.h, 3.0 + width * 0.8, cx.seed ^ 15);
    let flow = flow_of(s, 2.0 + width * 0.3, RISING);
    // The first painting: large soft strokes.
    let mut c = Canvas::new(blur(s, width * 0.8));
    let base =
        Layer { tip: Tip::Bristle, length: width * 3.6, width: width * 1.8, spacing: 0.6, turn: 0.3, vary: 0.02, threshold: 0.0, opacity: 0.8 };
    c.paint(s, &flow, &base, cx.seed);
    let shine = shade(&c.height, 0.9, light(3));
    let under = blur(&c.img, width * 0.10).zip(&shine, |p, l| rgb(p, |c| c + l * 0.22));
    // The final image stays on the high parts of the texture. More coverage shows more of the
    // first painting.
    let top = kuwahara(s, &flow, 1.5 + width * 0.35, 0.8, 4);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        // The final paint covers irregular patches. Inside a patch the texture breaks it a little.
        let h = uniform(patch.get(x, y)) * 0.8 + t.height.get(x, y) * 0.2;
        let m = smoothstep(cover * 1.1 - 0.16, cover * 1.1 + 0.16, h) * (1.0 - 0.25 * cover);
        let p = mix3(under.get(x, y), top.get(x, y), m);
        rgb(p, |c| c + relief.get(x, y) * (0.35 + 0.65 * cover) * 0.9 * (0.45 + 0.55 * c))
    }))
}

fn watercolor(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let coarse = (14.0 - v.float("brushDetail")).clamp(0.0, 13.0);
    let shadow = v.float("shadowIntensity") / 10.0;
    let rough = v.float("texture");
    // A hand never follows the outlines exactly.
    let drawn = displace(s, 0.9 + coarse * 0.06, 4.0, cx.seed);
    let flow = flow_of(&drawn, 2.0, RISING);
    let wash = blur(&kuwahara(&drawn, &flow, 2.6 + coarse * 0.62, 0.5, 4), 0.6);
    let near = blur(&wash, 1.6 + coarse * 0.12);
    let flood = smooth_noise(s.w, s.h, 26.0, cx.seed ^ 2);
    let cloud = smooth_noise(s.w, s.h, 7.0, cx.seed ^ 3);
    let grain = smooth_noise(s.w, s.h, 0.8, cx.seed ^ 4);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let p = wash.get(x, y);
        let n = near.get(x, y);
        // The pigment collects at the darker side of each border.
        let border = ((lum(n) - lum(p)).max(0.0) * 9.0).min(1.4);
        let paper = grain.get(x, y) * (0.07 + 0.09 * rough);
        let density = 1.0 + 0.16 * flood.get(x, y) + 0.13 * cloud.get(x, y) + border + paper;
        // Pigment density model (Bousseau et al. 2006): white and black stay, the middle tones
        // change most.
        let p = rgb(p, |c| c * (1.0 - (1.0 - c) * (density - 1.0)));
        let l = lum(p);
        let p = saturate(p, 1.18 + 0.5 * border.min(1.0));
        // Thin washes let the paper shine through. The shadows get more layers of paint.
        let deep = 1.0 - (0.10 + 0.62 * shadow) * (1.0 - smoothstep(0.05, 0.55, l));
        rgb(p, |c| {
            let c = c * deep;
            c + (1.0 - c) * 0.16 * smoothstep(0.35, 0.95, l)
        })
    }))
}
