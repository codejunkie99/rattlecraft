//! Sketch filters: Bas Relief to Water Paper. They draw with the foreground color (ink) on the
//! background color (paper). Chrome and Water Paper keep their own colors.

use super::buf::{Img, Plane, blur, contrast, luma, mix, mix3, rgb, smear, smoothstep};
use super::flow::{flow_dog, flow_of, ink};
use super::noise::{covered, normal, smooth_noise, strokes};
use super::relief::{light, shade, texture};
use super::{FALLING, INVERT, RISING, SCALING, STROKE_DIRECTIONS, level, light_param, px, stroke_direction, texture_param, two_colors};
use crate::studio5::filters::registry::{FilterContext, ParamSpec, Values};

type Out = Result<Img, String>;

filters! { "Sketch";
    "filter.sketch.basRelief", "Bas Relief…", recolored(bas_relief),
        "A low relief with light from one side. Dark areas take the foreground color.",
        [level("detail", "Detail", 1, 15, 13), px("smoothness", "Smoothness", 1, 15, 3), light_param(0)];
    "filter.sketch.chalkAndCharcoal", "Chalk & Charcoal…", recolored(chalk_and_charcoal),
        "Chalk in the background color and charcoal in the foreground color on gray paper.",
        [level("charcoalArea", "Charcoal Area", 0, 20, 6), level("chalkArea", "Chalk Area", 0, 20, 6), level("strokePressure", "Stroke Pressure", 0, 5, 1)];
    "filter.sketch.charcoal", "Charcoal…", recolored(charcoal),
        "Bold charcoal lines at the edges and diagonal strokes in the middle tones.",
        [px("charcoalThickness", "Charcoal Thickness", 1, 7, 1), level("detail", "Detail", 0, 5, 5), level("lightDarkBalance", "Light/Dark Balance", 0, 100, 50)];
    "filter.sketch.chrome", "Chrome…", recolored(chrome),
        "Polished metal: the light areas are high and the dark areas are low.",
        [level("detail", "Detail", 0, 10, 4), px("smoothness", "Smoothness", 0, 10, 7)];
    "filter.sketch.conteCrayon", "Conté Crayon…", recolored(conte_crayon),
        "Dark crayon and white crayon on textured gray paper.",
        [level("foregroundLevel", "Foreground Level", 1, 15, 11), level("backgroundLevel", "Background Level", 1, 15, 7), texture_param(2), SCALING,
         level("relief", "Relief", 0, 50, 4), light_param(4), INVERT];
    "filter.sketch.graphicPen", "Graphic Pen…", recolored(graphic_pen),
        "Fine straight ink strokes in one direction.",
        [px("strokeLength", "Stroke Length", 1, 15, 15), level("lightDarkBalance", "Light/Dark Balance", 0, 100, 50),
         ParamSpec::choice("strokeDirection", "Stroke Direction", STROKE_DIRECTIONS, 0)];
    "filter.sketch.halftonePattern", "Halftone Pattern…", recolored(halftone_pattern),
        "A halftone screen that keeps all tones.",
        [px("size", "Size", 1, 12, 1), level("contrast", "Contrast", 0, 50, 5), ParamSpec::choice("patternType", "Pattern Type", &["Circle", "Dot", "Line"], 1)];
    "filter.sketch.notePaper", "Note Paper…", recolored(note_paper),
        "Two sheets of handmade paper. The dark areas are holes in the top sheet.",
        [level("imageBalance", "Image Balance", 0, 50, 25), level("graininess", "Graininess", 0, 20, 10), level("relief", "Relief", 0, 25, 11)];
    "filter.sketch.photocopy", "Photocopy…", recolored(photocopy),
        "Toner stays at the edges of the dark areas, as in an old photocopy.",
        [px("detail", "Detail", 1, 24, 7), level("darkness", "Darkness", 1, 50, 8)];
    "filter.sketch.plaster", "Plaster…", recolored(plaster),
        "Wet plaster: the dark areas are raised and the light areas are low.",
        [level("imageBalance", "Image Balance", 0, 50, 20), px("smoothness", "Smoothness", 1, 15, 2), light_param(4)];
    "filter.sketch.reticulation", "Reticulation…", recolored(reticulation),
        "Film emulsion that shrinks into clumps in the shadows and fine grain in the highlights.",
        [level("density", "Density", 0, 50, 12), level("foregroundLevel", "Foreground Level", 0, 50, 40), level("backgroundLevel", "Background Level", 0, 50, 5)];
    "filter.sketch.stamp", "Stamp…", recolored(stamp),
        "The print of a rubber stamp in two colors.",
        [level("lightDarkBalance", "Light/Dark Balance", 0, 50, 25), px("smoothness", "Smoothness", 1, 50, 5)];
    "filter.sketch.tornEdges", "Torn Edges…", recolored(torn_edges),
        "Torn paper in two colors with rough borders.",
        [level("imageBalance", "Image Balance", 0, 50, 25), level("smoothness", "Smoothness", 1, 15, 11), level("contrast", "Contrast", 1, 25, 17)];
    "filter.sketch.waterPaper", "Water Paper…", recolored(water_paper),
        "Paint that flows along the fibers of wet paper.",
        [px("fiberLength", "Fiber Length", 3, 50, 15), level("brightness", "Brightness", 0, 100, 60), level("contrast", "Contrast", 0, 100, 80)];
}

fn bas_relief(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let detail = v.float("detail").clamp(1.0, 15.0);
    let smooth = v.float("smoothness").max(0.3);
    let tone = blur(&luma(s), 0.4 + (15.0 - detail) * 0.30 + (smooth - 1.0).max(0.0) * 0.38);
    let relief = shade(&tone, 9.0 + detail * 1.4 + smooth * 1.6, light(v.choice("lightDirection")));
    Ok(two_colors(&relief.zip(&tone, |r, t| 0.5 + r * if r > 0.0 { 1.35 } else { 0.95 } + (t - 0.5) * 0.42), cx))
}

fn chalk_and_charcoal(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let coal = v.float("charcoalArea") / 20.0;
    let chalk = v.float("chalkArea") / 20.0;
    let pressure = v.float("strokePressure") / 5.0;
    let tone = blur(&luma(s), 1.2);
    // Local contrast keeps the shapes readable with only three tones.
    let tone = tone.zip(&blur(&tone, 14.0), |t, m| t + (t - m) * 0.9);
    let dark = strokes(s.w, s.h, RISING, 26.0, 2.6, cx.seed);
    let pale = strokes(s.w, s.h, FALLING, 20.0, 3.0, cx.seed ^ 1);
    let soft = 0.26 - 0.16 * pressure;
    let gain = 0.85 + 0.6 * pressure;
    let out = Plane::from_fn(s.w, s.h, |x, y| {
        let t = tone.get(x, y);
        let hi = 0.92 - 0.74 * chalk;
        let lo = 0.10 + 0.74 * coal;
        let c = smoothstep(hi - 0.22, hi + 0.22, t) * gain;
        let k = (1.0 - smoothstep(lo - 0.24, lo + 0.18, t)) * gain;
        let c = if chalk > 0.0 { covered(pale.get(x, y), c.min(1.0), soft) } else { 0.0 };
        let k = if coal > 0.0 { covered(dark.get(x, y), k.min(1.0), soft) } else { 0.0 };
        mix(mix(0.5, 1.0, c), 0.0, k)
    });
    Ok(two_colors(&out, cx))
}

fn charcoal(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let thick = v.float("charcoalThickness").max(0.5);
    let detail = v.float("detail") / 5.0;
    let shift = (v.float("lightDarkBalance") / 100.0 - 0.5) * 1.1;
    let tone = blur(&luma(s), 0.6 + (1.0 - detail) * 1.6);
    let flow = flow_of(s, 1.5 + thick * 0.5, RISING);
    let lines = flow_dog(&tone, &flow, 0.6 + thick * 0.45, 5.0 + detail * 8.0, 4.0 + thick * 2.0);
    let hatch = strokes(s.w, s.h, RISING, 14.0 + thick * 5.0, 1.2 + thick * 0.7, cx.seed);
    let tooth = smooth_noise(s.w, s.h, 0.7, cx.seed ^ 3);
    let out = Plane::from_fn(s.w, s.h, |x, y| {
        let d = (1.0 - tone.get(x, y) + shift).clamp(0.0, 1.0);
        let line = ink(lines.get(x, y), 0.16 + 0.10 * detail, 3.5);
        let mid = covered(hatch.get(x, y), smoothstep(0.22, 0.98, d), 0.22);
        // Charcoal dust: a soft tone below the strokes.
        let dust = smoothstep(0.35, 1.0, d) * 0.35;
        let dark = 1.0 - (1.0 - line * 0.95) * (1.0 - mid * 0.80) * (1.0 - dust);
        1.0 - (dark * (1.0 + tooth.get(x, y) * 0.10)).clamp(0.0, 1.0)
    });
    Ok(two_colors(&out, cx))
}

fn chrome(s: &Img, v: &Values, _: &FilterContext) -> Out {
    let detail = v.float("detail") / 10.0;
    let smooth = v.float("smoothness").max(0.0);
    let tone = blur(&luma(s), 1.2 + smooth * 0.95);
    // Flat areas of a photo must not become flat metal, so the height adds the local contrast.
    let wide = blur(&tone, 10.0 + smooth * 3.0);
    let height = tone.zip(&wide, |t, m| t * 0.8 + (t - m) * (1.2 + detail));
    let depth = 26.0 + smooth * 7.0 + detail * 20.0;
    let bands = 1.6 + detail * 3.4;
    let out = Plane::from_fn(s.w, s.h, |x, y| {
        let (xi, yi) = (x as i32, y as i32);
        let dx = (height.at(xi + 1, yi) - height.at(xi - 1, yi)) * 0.5 * depth;
        let dy = (height.at(xi, yi + 1) - height.at(xi, yi - 1)) * 0.5 * depth;
        let len = (1.0 + dx * dx + dy * dy).sqrt();
        // The room that the metal reflects: a light sky, a sharp dark horizon, a gray floor.
        let up = (dy * 0.85 + dx * 0.35) / len;
        let e = up * 0.75 + (height.get(x, y) * bands * std::f32::consts::TAU).sin() * 0.42;
        let sky = 0.55 + 0.45 * smoothstep(0.02, 0.75, e);
        let floor = 0.05 + 0.55 * smoothstep(0.0, 0.9, -e);
        let v = mix(floor, sky, smoothstep(-0.05, 0.05, e));
        let glint = smoothstep(0.55, 0.80, up) * 0.5;
        (v + glint).min(1.0)
    });
    let out = blur(&out, 0.6);
    Ok(out.map(|t| [contrast(t, 0.5, 0.25); 4]).zip(s, |a, b| [a[0], a[1], a[2], b[3]]))
}

fn conte_crayon(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let dark = v.float("foregroundLevel") / 15.0;
    let pale = v.float("backgroundLevel") / 15.0;
    let t = texture(s.w, s.h, v, cx)?;
    let relief = shade(&t.height, 0.4 + v.float("relief") * 0.12, t.light);
    let tone = blur(&luma(s), 0.9);
    let tone = tone.zip(&blur(&tone, 12.0), |t, m| t + (t - m) * 0.5);
    let out = Plane::from_fn(s.w, s.h, |x, y| {
        let l = tone.get(x, y);
        // The crayon touches the high parts of the paper first.
        let low = 1.0 - t.height.get(x, y);
        let grain = (low * 0.85 + 0.075 + 0.05 * normal(x as i32, y as i32, cx.seed)).clamp(0.0, 1.0);
        let k = covered(grain, (1.0 - smoothstep(0.02, 0.62, l)) * (0.25 + 0.95 * dark), 0.26);
        let w = covered(grain, smoothstep(0.38, 1.0, l) * (0.25 + 0.95 * pale), 0.26);
        let v = mix(mix(0.5, 0.0, k * (0.45 + 0.55 * dark)), 1.0, w * (0.45 + 0.55 * pale));
        v + relief.get(x, y) * 0.55
    });
    Ok(two_colors(&out, cx))
}

fn graphic_pen(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let length = v.float("strokeLength").max(0.5);
    let shift = (v.float("lightDarkBalance") / 100.0 - 0.5) * 1.3;
    let dir = stroke_direction(v.choice("strokeDirection"));
    let pen = strokes(s.w, s.h, dir, 1.0 + length * 1.9, 1.0, cx.seed);
    let tone = luma(s);
    // The pen follows the shapes: raise the contrast at the edges.
    let tone = tone.zip(&blur(&tone, 6.0), |t, m| t + (t - m) * 1.1);
    let out = pen.zip(&tone, |n, t| 1.0 - covered(n, smoothstep(0.08, 0.86, 1.0 - t + shift), 0.07));
    Ok(two_colors(&out, cx))
}

fn halftone_pattern(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let period = 2.0 + v.float("size").max(0.5) * 2.0;
    let hard = v.float("contrast") / 50.0;
    let kind = v.choice("patternType");
    let tone = blur(&luma(s), 0.3 + period * 0.08);
    let (cx0, cy0) = ((s.w as f32 - 1.0) * 0.5, (s.h as f32 - 1.0) * 0.5);
    let k = std::f32::consts::TAU / period;
    let out = Plane::from_fn(s.w, s.h, |x, y| {
        let (fx, fy) = (x as f32, y as f32);
        // The screen has the mean 0 and the range -0.5 to 0.5.
        let screen = match kind {
            0 => 0.5 * (((fx - cx0).powi(2) + (fy - cy0).powi(2)).sqrt() * k).cos(),
            1 => 0.25 * ((fx * k).cos() + (fy * k).cos()),
            _ => 0.5 * (fy * k).cos(),
        };
        let t = tone.get(x, y);
        // Black and white stay clean. The middle tones get the full screen.
        let room = 1.0 - (2.0 * t - 1.0).abs().powi(3);
        contrast(t + screen * (0.55 + 0.35 * hard) * room, 0.5, 0.15 + hard * 7.0)
    });
    Ok(two_colors(&out, cx))
}

/// The two parts of an image: near 1 in the light part and near 0 in the dark part. The width
/// of the transition is about one pixel.
fn split(tone: &Plane, limit: f32) -> Plane {
    Plane::from_fn(tone.w, tone.h, |x, y| {
        let (xi, yi) = (x as i32, y as i32);
        let gx = tone.at(xi + 1, yi) - tone.at(xi - 1, yi);
        let gy = tone.at(xi, yi + 1) - tone.at(xi, yi - 1);
        let slope = ((gx * gx + gy * gy).sqrt() * 0.5).max(1e-4);
        ((tone.get(x, y) - limit) / slope + 0.5).clamp(0.0, 1.0)
    })
}

fn note_paper(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let limit = v.float("imageBalance") / 50.0;
    let grain = v.float("graininess") / 20.0;
    let depth = v.float("relief") / 25.0;
    let sheet = split(&blur(&luma(s), 2.2), limit);
    let fiber = smooth_noise(s.w, s.h, 0.8, cx.seed);
    let pulp = smooth_noise(s.w, s.h, 2.2, cx.seed ^ 5);
    // The top sheet has a soft edge and a rough surface.
    let height = blur(&sheet, 1.2).zip(&fiber.zip(&pulp, |a, b| a * 0.6 + b * 0.7), |h, n| h * (0.8 + depth * 7.0) + n * grain * 0.55);
    let relief = shade(&height, 1.0, light(3));
    let out = sheet.zip(&relief, |m, r| mix(0.30, 0.80, m) + r * 0.62);
    Ok(two_colors(&out, cx))
}

fn photocopy(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let sigma = 0.8 + v.float("detail").max(0.0) * 1.1;
    let dark = v.float("darkness") / 50.0;
    let tone = blur(&luma(s), 0.7);
    let near = blur(&tone, sigma);
    let speck = smooth_noise(s.w, s.h, 0.5, cx.seed);
    let out = Plane::from_fn(s.w, s.h, |x, y| {
        let (t, m) = (tone.get(x, y), near.get(x, y));
        // The drum charges only where the page is darker than its neighborhood.
        let toner = ((m - t) / (m + 0.06) * (3.0 + dark * 16.0)).max(0.0);
        let solid = (1.0 - smoothstep(0.0, 0.10 + 0.35 * dark, t)) * (0.18 + 0.75 * dark);
        let k = 1.0 - (-toner * 1.3).exp() * (1.0 - solid);
        1.0 - (k + speck.get(x, y) * 0.03 * (0.3 + k)).clamp(0.0, 1.0)
    });
    Ok(two_colors(&out, cx))
}

fn plaster(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let limit = v.float("imageBalance") / 50.0;
    let smooth = v.float("smoothness").max(0.3);
    let part = split(&blur(&luma(s), 1.0 + smooth * 0.9), limit);
    // The dark part swells: a blur of the mask gives a round shoulder.
    let round = 2.0 + smooth * 1.1;
    let raised = blur(&part.map(|m| 1.0 - m), round);
    let height = part.zip(&raised, |m, r| r * (1.0 - m * 0.55));
    let relief = shade(&height, 5.5 * round, light(v.choice("lightDirection")));
    let gloss = blur(&relief, 0.7);
    let out = Plane::from_fn(s.w, s.h, |x, y| {
        let m = part.get(x, y);
        let r = gloss.get(x, y);
        // The high part is ink with a shine, and the low part is paper with a shadow.
        let top = 0.24 + r.max(0.0) * 2.1 + r.min(0.0) * 0.4;
        let low = 0.86 + r.min(0.0) * 1.1 + r.max(0.0) * 0.4;
        mix(top, low, m)
    });
    Ok(two_colors(&out, cx))
}

fn reticulation(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let density = v.float("density") / 50.0;
    let dark = v.float("foregroundLevel") / 50.0;
    let pale = v.float("backgroundLevel") / 50.0;
    let tone = blur(&luma(s), 1.0);
    let worm = smooth_noise(s.w, s.h, 1.9, cx.seed);
    let clump = smooth_noise(s.w, s.h, 1.1, cx.seed ^ 3);
    let dust = smooth_noise(s.w, s.h, 0.45, cx.seed ^ 6);
    let out = Plane::from_fn(s.w, s.h, |x, y| {
        let t = tone.get(x, y);
        // The emulsion contracts into round clumps with narrow open lines between them.
        let net = 1.0 - (worm.get(x, y).abs() * 1.15).min(1.0);
        let grain = clump.get(x, y) * 0.55 + dust.get(x, y) * 0.45;
        let shadow = 1.0 - smoothstep(0.0, 0.75, t);
        let rough = mix(grain * 0.55, net * 1.1 - 0.35 + grain * 0.35, shadow);
        let tone = t * 1.05 + rough * (0.62 - 0.30 * density) - (density - 0.24) * 0.9;
        // Tones below the first limit are solid ink, and tones above the second are clean
        // paper. A higher level moves its limit towards the middle.
        let ink = 0.05 + 0.42 * dark;
        let paper = (1.0 - 0.55 * pale).max(ink + 0.12);
        smoothstep(ink, paper, tone)
    });
    Ok(two_colors(&out, cx))
}

fn stamp(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let limit = 0.04 + 0.92 * v.float("lightDarkBalance") / 50.0;
    let tone = blur(&luma(s), 0.6 + v.float("smoothness").max(0.0) * 0.55);
    Ok(two_colors(&split(&tone, 1.0 - limit), cx))
}

fn torn_edges(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let limit = v.float("imageBalance") / 50.0;
    let rough = (16.0 - v.float("smoothness")).clamp(1.0, 15.0) / 15.0;
    let hard = v.float("contrast") / 25.0;
    let tone = blur(&luma(s), 1.6);
    let tear = smooth_noise(s.w, s.h, 1.0, cx.seed);
    let rag = smooth_noise(s.w, s.h, 4.5, cx.seed ^ 2);
    let out = Plane::from_fn(s.w, s.h, |x, y| {
        let n = tear.get(x, y) * (0.03 + 0.12 * rough) + rag.get(x, y) * (0.02 + 0.06 * rough);
        let width = 0.42 - 0.38 * hard;
        smoothstep(limit - width, limit + width, tone.get(x, y) + n)
    });
    Ok(two_colors(&out, cx))
}

fn water_paper(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let length = v.float("fiberLength").max(1.0);
    let bright = v.float("brightness") / 100.0;
    let hard = v.float("contrast") / 100.0;
    let speck = smooth_noise(s.w, s.h, 0.8, cx.seed);
    let wet = s.zip(&speck, |p, n| rgb(p, |c| c * (1.0 + n * 0.22)));
    // The paint runs along the fibers of the paper, which lie across each other.
    let across = smear(&wet, (1.0, 0.0), length, 0.8);
    let down = smear(&wet, (0.0, 1.0), length, 0.8);
    let h = strokes(s.w, s.h, (1.0, 0.0), length * 2.2, 1.4, cx.seed ^ 1);
    let d = strokes(s.w, s.h, (0.0, 1.0), length * 2.2, 1.4, cx.seed ^ 2);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let (a, b) = (h.get(x, y), d.get(x, y));
        let p = mix3(down.get(x, y), across.get(x, y), smoothstep(-0.25, 0.25, a - b));
        let p = mix3(p, wet.get(x, y), 0.18);
        let fiber = (a.max(b) - 0.66) * 0.34;
        rgb(p, |c| contrast(c * (0.55 + 0.85 * bright) + fiber * (0.4 + 0.6 * c), 0.5, (hard - 0.5) * 1.3))
    }))
}
