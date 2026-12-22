//! Photo looks: film, darkroom and print effects.

use std::sync::LazyLock;

use super::buf::{Img, Plane, blur, contrast, lum, luma, mix, mix3, rgb, saturate, smoothstep, to_linear, to_srgb};
use super::flow::{flow_dog, flow_of, ink};
use super::noise::{covered, fbm, normal, rnd, smooth_noise, strokes, uniform, value};
use super::{RISING, color, level, percent, px};
use crate::studio5::filters::registry::{FilterContext, ParamSpec, Unit, Values};

type Out = Result<Img, String>;

const PROCESSES: &[&str] = &["Slide Film in Negative Chemistry", "Negative Film in Slide Chemistry"];
const INFRARED: &[&str] = &["Black & White", "Aerochrome", "Blue Sky"];
const SCREENS: &[&str] = &["Grain", "Line", "Dot"];

filters! { "Looks";
    "filter.plugin.ortonGlow", "Orton Glow…", recolored(orton_glow),
        "A soft bright copy of the image over the sharp image.",
        [px("radius", "Radius", 1, 200, 4), percent("amount", "Amount", 0, 100, 45), percent("saturation", "Saturation", -100, 100, 0), percent("contrast", "Contrast", 0, 100, 0)];
    "filter.plugin.filmGrain", "Film Grain…", recolored(film_grain),
        "Grain of a film. The grain follows the tone: it is strongest in the midtones.",
        [percent("amount", "Amount", 0, 100, 18), ParamSpec::float("size", "Size", Unit::Pixels, 0.5, 8.0, 1.0), percent("roughness", "Roughness", 0, 100, 40),
         percent("shadows", "Shadows", 0, 100, 60), percent("highlights", "Highlights", 0, 100, 40), ParamSpec::bool("monochromatic", "Monochromatic", true)];
    "filter.plugin.tealOrange", "Teal & Orange…", recolored(teal_orange),
        "Teal shadows and orange highlights at the same brightness.",
        [percent("amount", "Amount", 0, 100, 65), percent("balance", "Balance", -100, 100, 0), percent("protectSkin", "Protect Skin", 0, 100, 50), percent("contrast", "Contrast", 0, 100, 15)];
    "filter.plugin.duotone", "Duotone…", recolored(duotone),
        "Two colors: one for the shadows and one for the highlights.",
        [ParamSpec::color("shadowColor", "Shadow Color", [16, 52, 88]), ParamSpec::color("highlightColor", "Highlight Color", [250, 200, 92]),
         percent("balance", "Balance", -100, 100, 0), percent("contrast", "Contrast", 0, 100, 0), percent("amount", "Amount", 0, 100, 100)];
    "filter.plugin.edgeSketch", "Edge Sketch…", recolored(edge_sketch),
        "Pencil lines along the edges on paper, with optional hatching and color.",
        [px("lineWidth", "Line Width", 1, 12, 1), percent("sensitivity", "Sensitivity", 0, 100, 50), percent("hatching", "Hatching", 0, 100, 0), percent("colorAmount", "Color", 0, 100, 0),
         ParamSpec::color("lineColor", "Line Color", [0, 0, 0]), ParamSpec::color("paperColor", "Paper Color", [255, 255, 255])];
    "filter.plugin.halation", "Halation…", recolored(halation),
        "Red light around the highlights, as on film without a full light barrier. The work happens in linear light.",
        [percent("threshold", "Threshold", 0, 100, 75), px("radius", "Radius", 1, 200, 24), percent("amount", "Amount", 0, 100, 60), ParamSpec::color("tint", "Tint", [255, 72, 24])];
    "filter.plugin.bleachBypass", "Bleach Bypass…", recolored(bleach_bypass),
        "The silver stays in the film: more contrast and less color.",
        [percent("amount", "Amount", 0, 100, 70), percent("contrast", "Contrast", 0, 100, 25), percent("grain", "Grain", 0, 100, 15)];
    "filter.plugin.crossProcess", "Cross Process…", recolored(cross_process),
        "Film in the wrong chemistry: each color layer gets its own curve.",
        [ParamSpec::choice("process", "Process", PROCESSES, 0), percent("amount", "Amount", 0, 100, 80), percent("saturation", "Saturation", -100, 100, 15)];
    "filter.plugin.infrared", "Infrared…", recolored(infrared),
        "Infrared film: plants get bright and a blue sky gets dark.",
        [ParamSpec::choice("style", "Style", INFRARED, 0), percent("foliage", "Foliage", 0, 100, 80), percent("glow", "Glow", 0, 100, 35), px("glowRadius", "Glow Radius", 1, 200, 12), percent("grain", "Grain", 0, 100, 15)];
    "filter.plugin.risograph", "Risograph…", recolored(risograph),
        "Two to four spot inks with a screen. The plates do not align exactly.",
        [level("inks", "Number of Inks", 2, 4, 3), ParamSpec::color("ink1", "Ink 1", [0, 120, 191]), ParamSpec::color("ink2", "Ink 2", [255, 72, 176]),
         ParamSpec::color("ink3", "Ink 3", [255, 232, 0]), ParamSpec::color("ink4", "Ink 4", [70, 70, 72]), ParamSpec::color("paper", "Paper", [246, 242, 232]),
         ParamSpec::choice("screen", "Screen", SCREENS, 0), px("screenSize", "Screen Size", 2, 24, 3), px("misregistration", "Misregistration", 0, 20, 2)];
    "filter.plugin.cyanotype", "Cyanotype…", recolored(cyanotype),
        "Prussian blue print on watercolor paper.",
        [percent("exposure", "Exposure", -100, 100, 0), percent("contrast", "Contrast", 0, 100, 35), percent("paperTexture", "Paper Texture", 0, 100, 30), percent("brushedEdge", "Brushed Edge", 0, 100, 0),
         ParamSpec::color("blue", "Blue", [8, 44, 92]), ParamSpec::color("paper", "Paper", [244, 240, 226])];
    "filter.plugin.vintagePrint", "Vintage Print…", recolored(vintage_print),
        "An old color print: faded dyes, yellow paper, dark corners, dust and a white border.",
        [percent("fade", "Fade", 0, 100, 50), percent("warmth", "Warmth", 0, 100, 50), percent("vignette", "Vignette", 0, 100, 35), percent("grain", "Grain", 0, 100, 25),
         percent("dust", "Dust", 0, 100, 20), px("border", "Border", 0, 200, 16)];
}

/// A percentage as a factor.
fn part(v: &Values, key: &str) -> f32 {
    v.float(key) / 100.0
}

fn orton_glow(s: &Img, v: &Values, _: &FilterContext) -> Out {
    let soft = blur(s, v.float("radius"));
    let (amount, sat, k) = (part(v, "amount"), 1.0 + part(v, "saturation"), part(v, "contrast"));
    Ok(s.zip(&soft, |p, b| {
        let mut o = p;
        for i in 0..3 {
            o[i] = mix(p[i], 1.0 - (1.0 - p[i]) * (1.0 - b[i]), amount);
        }
        rgb(saturate(o, sat), |c| contrast(c, 0.5, k))
    }))
}

/// Film grain with a strength that depends on the tone. `strength` is the deviation in the
/// midtones.
fn add_grain(img: &Img, strength: f32, size: f32, rough: f32, ends: (f32, f32), mono: bool, seed: u32) -> Img {
    if strength <= 0.0 {
        return img.clone();
    }
    let fine = smooth_noise(img.w, img.h, size * 0.45, seed);
    let clumps = smooth_noise(img.w, img.h, size * 1.5, seed ^ 0x31);
    let tint = smooth_noise(img.w, img.h, size * 0.45, seed ^ 0x77);
    Img::from_fn(img.w, img.h, |x, y| {
        let p = img.get(x, y);
        let l = lum(p).clamp(0.0, 1.0);
        let k = strength * (4.0 * l * (1.0 - l) + ends.0 * (1.0 - l).powi(3) + ends.1 * l.powi(3)).min(1.0);
        // Rough grain has groups of crystals with more or less density.
        let n = fine.get(x, y) * (1.0 + rough * 0.7 * clumps.get(x, y));
        if mono {
            return rgb(p, |c| c + n * k);
        }
        let t = tint.get(x, y);
        [p[0] + (n * 0.75 + t * 0.7) * k, p[1] + (n * 0.75 - t * 0.35) * k, p[2] + (n * 0.75 - t * 0.7) * k, p[3]]
    })
}

fn film_grain(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let ends = (part(v, "shadows"), part(v, "highlights"));
    Ok(add_grain(s, part(v, "amount") * 0.28, v.float("size").max(0.3), part(v, "roughness"), ends, v.bool("monochromatic"), cx.seed))
}

fn teal_orange(s: &Img, v: &Values, _: &FilterContext) -> Out {
    let (amount, balance, skin, k) = (part(v, "amount"), part(v, "balance"), part(v, "protectSkin"), part(v, "contrast"));
    const TEAL: [f32; 4] = [0.02, 0.46, 0.56, 1.0];
    const ORANGE: [f32; 4] = [1.0, 0.60, 0.26, 1.0];
    Ok(s.map(|p| {
        let l = lum(p);
        let t = smoothstep(0.12, 0.88, l + balance * 0.35);
        let tint = mix3(TEAL, ORANGE, t);
        // Only the difference to the gray of the same brightness, so the tone stays.
        let gray = lum(tint);
        // Warm pixels already have the orange. The protection keeps skin natural.
        let warm = smoothstep(0.04, 0.30, p[0] - p[2]);
        let force = amount * 0.62 * (0.35 + 0.65 * (1.0 - (2.0 * l - 1.0).powi(4))) * (1.0 - 0.75 * skin * warm);
        let o = [p[0] + (tint[0] - gray) * force, p[1] + (tint[1] - gray) * force, p[2] + (tint[2] - gray) * force, p[3]];
        rgb(o, |c| contrast(c, 0.45, k * amount * 0.8))
    }))
}

fn duotone(s: &Img, v: &Values, _: &FilterContext) -> Out {
    let (dark, pale) = (color(v.color("shadowColor")), color(v.color("highlightColor")));
    let (balance, k, amount) = (part(v, "balance") * 0.4, part(v, "contrast") * 1.5, part(v, "amount"));
    Ok(s.map(|p| {
        let t = contrast((lum(p) + balance).clamp(0.0, 1.0), 0.5, k);
        mix3(p, mix3(dark, pale, t), amount)
    }))
}

fn edge_sketch(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let width = v.float("lineWidth").max(0.5);
    let gain = part(v, "sensitivity");
    let (hatch, tint) = (part(v, "hatching"), part(v, "colorAmount"));
    let (line, paper) = (color(v.color("lineColor")), color(v.color("paperColor")));
    let flow = flow_of(s, 1.4 + width * 0.5, RISING);
    let tone = luma(s);
    let crisp = flow_dog(&tone, &flow, 0.5 + width * 0.32, 4.0 + gain * 26.0, 3.0 + width * 2.0);
    let soft = blur(&flow.map(|f| f[3]), width * 0.4);
    let a = strokes(s.w, s.h, RISING, 26.0, 1.3, cx.seed);
    let b = strokes(s.w, s.h, (0.94, 0.34), 26.0, 1.3, cx.seed ^ 5);
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let l = tone.get(x, y);
        // The strength of the edge gives the pressure, and the difference of Gaussians gives
        // the thin dark core of the line.
        let press = 1.0 - (-soft.get(x, y) * (2.0 + 16.0 * gain)).exp();
        let core = ink(crisp.get(x, y), 0.02 + 0.10 * gain, 5.0);
        let shade = covered(a.get(x, y), (1.0 - l) * 0.85, 0.12).max(covered(b.get(x, y), (0.62 - l) * 1.1, 0.12)) * hatch * 0.75;
        let grain = 0.92 + 0.08 * normal(x as i32, y as i32, cx.seed);
        let k = ((press * 0.8).max(core).max(shade) * grain).clamp(0.0, 1.0);
        let ground = mix3(paper, s.get(x, y), tint);
        mix3(ground, line, k)
    }))
}

fn halation(s: &Img, v: &Values, _: &FilterContext) -> Out {
    let start = part(v, "threshold");
    let radius = v.float("radius").max(0.5);
    let amount = part(v, "amount");
    let tint = color(v.color("tint"));
    let light = to_linear(s);
    let bright = light.zip(s, |p, q| {
        let k = smoothstep(start - 0.12, start + 0.12, q[0].max(q[1]).max(q[2]));
        let l = (p[0] * 0.2126 + p[1] * 0.7152 + p[2] * 0.0722) * k;
        // Two copies: the red light goes farther through the film than the green light.
        [l, l, 0.0, 0.0]
    });
    let wide = blur(&bright, radius);
    let near = blur(&bright, radius * 0.4);
    let out = Img::from_fn(s.w, s.h, |x, y| {
        let p = light.get(x, y);
        let own = bright.get(x, y)[0];
        // The light comes back from the film base, so it appears around the bright area.
        let far = (wide.get(x, y)[0] - own * 0.8).max(0.0) * amount * 2.4;
        let close = (near.get(x, y)[0] - own * 0.8).max(0.0) * amount * 1.2;
        let lit = |i: usize, light: f32| p[i] + light * tint[i] * tint[i];
        [lit(0, far + close), lit(1, close * 1.6 + far * 0.4), lit(2, close), p[3]]
    });
    Ok(to_srgb(&out))
}

fn bleach_bypass(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let (amount, k) = (part(v, "amount"), part(v, "contrast"));
    let out = s.map(|p| {
        let l = lum(p);
        // The silver image lies on the color image: an overlay of the gray image.
        let laid = rgb(p, |c| if c < 0.5 { 2.0 * c * l } else { 1.0 - 2.0 * (1.0 - c) * (1.0 - l) });
        let o = mix3(p, saturate(laid, 0.62), amount);
        rgb(o, |c| contrast(c, 0.48, k * 0.7))
    });
    Ok(add_grain(&out, part(v, "grain") * 0.20, 1.1, 0.6, (0.7, 0.3), true, cx.seed))
}

/// A smooth curve through the points that never overshoots (Fritsch and Carlson 1980).
fn curve(points: &[(f32, f32)]) -> Vec<f32> {
    let n = points.len();
    let slope: Vec<f32> = points.windows(2).map(|p| (p[1].1 - p[0].1) / (p[1].0 - p[0].0)).collect();
    let mut m: Vec<f32> = (0..n)
        .map(|i| match i {
            0 => slope[0],
            i if i == n - 1 => slope[n - 2],
            i => (slope[i - 1] + slope[i]) * 0.5,
        })
        .collect();
    for i in 0..n - 1 {
        let limit = 3.0 * slope[i];
        m[i] = m[i].min(limit);
        m[i + 1] = m[i + 1].min(limit);
    }
    (0..=256)
        .map(|j| {
            let x = j as f32 / 256.0;
            let i = points.iter().rposition(|p| p.0 <= x).unwrap_or(0).min(n - 2);
            let h = points[i + 1].0 - points[i].0;
            let t = (x - points[i].0) / h;
            let (t2, t3) = (t * t, t * t * t);
            points[i].1 * (2.0 * t3 - 3.0 * t2 + 1.0)
                + h * m[i] * (t3 - 2.0 * t2 + t)
                + points[i + 1].1 * (3.0 * t2 - 2.0 * t3)
                + h * m[i + 1] * (t3 - t2)
        })
        .collect()
}

fn read_curve(c: &[f32], x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0) * 256.0;
    let i = (x as usize).min(255);
    mix(c[i], c[i + 1], x - i as f32)
}

fn cross_process(s: &Img, v: &Values, _: &FilterContext) -> Out {
    let (amount, sat) = (part(v, "amount"), 1.0 + part(v, "saturation"));
    let curves = if v.choice("process") == 0 {
        // Strong contrast. The blue layer stays flat, so shadows get blue and highlights yellow.
        [
            curve(&[(0.0, 0.0), (0.25, 0.14), (0.5, 0.54), (0.75, 0.90), (1.0, 1.0)]),
            curve(&[(0.0, 0.02), (0.25, 0.20), (0.5, 0.58), (0.75, 0.90), (1.0, 1.0)]),
            curve(&[(0.0, 0.17), (0.25, 0.29), (0.5, 0.47), (0.75, 0.66), (1.0, 0.80)]),
        ]
    } else {
        // Low contrast with open shadows and a magenta cast.
        [
            curve(&[(0.0, 0.13), (0.25, 0.34), (0.5, 0.58), (0.75, 0.80), (1.0, 0.96)]),
            curve(&[(0.0, 0.05), (0.25, 0.23), (0.5, 0.45), (0.75, 0.70), (1.0, 0.92)]),
            curve(&[(0.0, 0.18), (0.25, 0.34), (0.5, 0.52), (0.75, 0.70), (1.0, 0.86)]),
        ]
    };
    Ok(s.map(|p| {
        let o = [read_curve(&curves[0], p[0]), read_curve(&curves[1], p[1]), read_curve(&curves[2], p[2]), p[3]];
        mix3(p, saturate(o, sat), amount)
    }))
}

fn infrared(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let style = v.choice("style");
    let (foliage, glow) = (part(v, "foliage"), part(v, "glow"));
    // The camera does not record infrared light. Green is a good sign of plants, which reflect
    // it, and blue is a good sign of the sky, which does not.
    let parts = s.map(|p| {
        let sum = p[0] + p[1] + p[2] + 0.12;
        let plant = smoothstep(0.03, 0.30, (2.0 * p[1] - p[0] - p[2]) / sum);
        let sky = smoothstep(0.05, 0.40, (p[2] - p[0]) / sum) * (1.0 - plant);
        let base = p[0] * 0.55 + p[1] * 0.35 + p[2] * 0.10;
        let tone = base * (1.0 - 0.60 * sky);
        // Leaves go almost to white, and their shape stays visible.
        let leaf = 1.0 - (1.0 - tone).max(0.0).powf(2.6);
        [mix(tone, leaf, plant * foliage), plant * foliage, sky, 0.0]
    });
    let halo = blur(&parts.map(|p| p[0] * smoothstep(0.45, 0.95, p[0])), v.float("glowRadius"));
    let out = Img::from_fn(s.w, s.h, |x, y| {
        let p = s.get(x, y);
        let [t, plant, sky, _] = parts.get(x, y);
        let o = match style {
            0 => {
                let c = contrast(t, 0.45, 0.25);
                [c, c, c, p[3]]
            }
            // The three layers of the film record infrared, red and green light.
            1 => saturate([t * (1.0 + 0.12 * plant), p[0] * (1.0 - 0.30 * plant), mix(p[1], p[0], 0.25) * (1.0 - 0.12 * plant), p[3]], 1.15),
            _ => {
                let quiet = [mix(p[2], t, 0.55), mix(p[1], t, 0.55), mix(p[0], t, 0.55), p[3]];
                let leaf = [t * 1.03, t * 0.97, t * 0.80, p[3]];
                let air = [t * 0.55, t * 0.95, (t * 1.9 + 0.10).min(1.0), p[3]];
                mix3(mix3(quiet, leaf, plant), air, sky)
            }
        };
        let h = halo.get(x, y) * glow;
        rgb(o, |c| {
            let c = c.clamp(0.0, 1.0);
            c + (1.0 - c) * h
        })
    });
    Ok(add_grain(&out, part(v, "grain") * 0.20, 1.3, 0.7, (0.6, 0.5), true, cx.seed))
}

/// Turns the height of a round dot shape into a threshold that covers the exact area.
static DOTS: LazyLock<Vec<f32>> = LazyLock::new(|| {
    let mut count = vec![0u32; 257];
    for i in 0..256 * 256 {
        let f = |k: i32| (k as f32 / 256.0 * std::f32::consts::TAU).cos();
        count[(((f(i % 256) + f(i / 256)) * 0.25 + 0.5) * 256.0) as usize] += 1;
    }
    let mut sum = 0;
    count
        .iter()
        .map(|c| {
            sum += c;
            1.0 - sum as f32 / 65536.0
        })
        .collect()
});

/// A screen threshold from 0 to 1. `cover > threshold` prints exactly this part of the area.
fn screen_at(kind: usize, x: f32, y: f32, size: f32, angle: f32) -> f32 {
    let (s, c) = angle.sin_cos();
    let (u, w) = ((x * c + y * s) / size, (y * c - x * s) / size);
    if kind == 1 {
        return ((w - w.floor()) * 2.0 - 1.0).abs();
    }
    let f = |t: f32| (t * std::f32::consts::TAU).cos();
    let at = ((f(u) + f(w)) * 0.25 + 0.5) * 256.0;
    let i = (at as usize).min(255);
    let t = &*DOTS;
    mix(t[i], t[i + 1], at - i as f32)
}

fn risograph(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let n = v.int("inks").clamp(2, 4) as usize;
    let paper = color(v.color("paper")).map(|c| c.max(0.05));
    let inks: Vec<[f32; 4]> = ["ink1", "ink2", "ink3", "ink4"][..n].iter().map(|k| color(v.color(k))).collect();
    // The inks are transparent, so their densities add up.
    let density: Vec<[f32; 3]> = inks.iter().map(|c| std::array::from_fn(|i| (paper[i] / c[i].max(0.03)).ln().max(0.0))).collect();
    let dot = |a: &[f32; 3], b: &[f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let gram: Vec<Vec<f32>> = density.iter().map(|a| density.iter().map(|b| dot(a, b)).collect()).collect();
    let top: Vec<f32> = density.iter().map(|d| d[0].max(d[1]).max(d[2]).max(1e-3)).collect();
    // For each pixel: the amounts of ink with the smallest color error, each from 0 to 1.
    let plates = s.map(|p| {
        let want: [f32; 3] = std::array::from_fn(|i| (paper[i] / p[i].clamp(0.03, 1.0)).ln().max(0.0));
        let mut a = [0.0f32; 4];
        for _ in 0..8 {
            for i in 0..n {
                if gram[i][i] > 1e-6 {
                    let rest: f32 = (0..n).filter(|j| *j != i).map(|j| gram[i][j] * a[j]).sum();
                    a[i] = ((dot(&density[i], &want) - rest) / gram[i][i]).clamp(0.0, 1.0);
                }
            }
        }
        // A screen covers a part of the paper. This part gives the same mean density.
        for i in 0..n {
            a[i] = (1.0 - (-a[i] * top[i]).exp()) / (1.0 - (-top[i]).exp());
        }
        a
    });
    let kind = v.choice("screen");
    let size = v.float("screenSize").max(1.5);
    let shift = v.float("misregistration").max(0.0);
    let turns = [15.0f32, 75.0, 0.0, 45.0].map(f32::to_radians);
    let offsets: Vec<(f32, f32)> = (0..n)
        .map(|i| {
            // The first plate gives the position. The others move by a random distance.
            let (sin, cos) = (rnd(i as i32, 1, cx.seed) * std::f32::consts::TAU).sin_cos();
            let d = if i == 0 { 0.0 } else { shift * (0.6 + 0.4 * rnd(i as i32, 2, cx.seed)) };
            (cos * d, sin * d)
        })
        .collect();
    let grains: Vec<Plane> = (0..if kind == 0 { n } else { 0 }).map(|i| smooth_noise(s.w, s.h, size * 0.14, cx.seed ^ (0x61 + i as u32))).collect();
    let soft = if kind == 0 { 0.28 } else { (0.9 / size).min(0.3) };
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let (xf, yf) = (x as f32, y as f32);
        let mut o = paper;
        for i in 0..n {
            let a = plates.sample(xf - offsets[i].0, yf - offsets[i].1)[i];
            let t = if kind == 0 { uniform(grains[i].get(x, y)) } else { screen_at(kind, xf, yf, size, turns[i]) };
            // The drum does not give the same amount of ink everywhere.
            let k = covered(t, a, soft) * (0.95 + 0.05 * fbm(xf * 0.012, yf * 0.012, 1, cx.seed ^ i as u32));
            for c in 0..3 {
                o[c] *= mix(1.0, (inks[i][c] / paper[c]).min(1.0), k);
            }
        }
        let fiber = 1.0 + 0.012 * normal(x as i32, y as i32, cx.seed ^ 0x99);
        [o[0] * fiber, o[1] * fiber, o[2] * fiber, 1.0]
    }))
}

fn cyanotype(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let (light, k, rough, edge) = (part(v, "exposure"), part(v, "contrast"), part(v, "paperTexture"), part(v, "brushedEdge"));
    let (blue, paper) = (color(v.color("blue")), color(v.color("paper")));
    let (w, h) = (s.w as f32, s.h as f32);
    let reach = w.min(h) * 0.12 * edge;
    Ok(Img::from_fn(s.w, s.h, |x, y| {
        let (xf, yf) = (x as f32, y as f32);
        let t = contrast((lum(s.get(x, y)) + light * 0.35).clamp(0.0, 1.0), 0.5, k);
        // The paper takes more iron salt in its deep parts.
        let bumps = fbm(xf * 0.17, yf * 0.17, 3, cx.seed);
        let mut dose = (1.0 - t.powf(1.15)) * (1.0 + 0.30 * rough * bumps);
        if reach > 0.0 {
            // The brush leaves uneven strokes at the border of the coating.
            let along = |a: f32, s: u32| value(a / (reach * 0.35 + 2.0), 0.5, cx.seed ^ s) * 0.7 + value(a / 5.0, 0.5, cx.seed ^ s ^ 9) * 0.3;
            let d = (xf - reach * along(yf, 1))
                .min(w - 1.0 - xf - reach * along(yf, 2))
                .min(yf - reach * along(xf, 3))
                .min(h - 1.0 - yf - reach * along(xf, 4));
            dose *= smoothstep(-1.0, 2.0, d);
        }
        let dose = dose.clamp(0.0, 1.15);
        let shade = 1.0 + 0.035 * rough * bumps;
        let mut o = paper;
        for i in 0..3 {
            // The density of the pigment is proportional to the dose of light.
            o[i] = paper[i].max(0.02) * (blue[i].max(0.02) / paper[i].max(0.02)).powf(dose) * shade;
        }
        o
    }))
}

fn vintage_print(s: &Img, v: &Values, cx: &FilterContext) -> Out {
    let (fade, warm, dark, dust) = (part(v, "fade"), part(v, "warmth"), part(v, "vignette"), part(v, "dust"));
    let (w, h) = (s.w as f32, s.h as f32);
    let border = v.float("border").max(0.0).min(w.min(h) * 0.12);
    let specks = smooth_noise(s.w, s.h, 0.9, cx.seed ^ 0x41);
    let hairs = strokes(s.w, s.h, (0.34, 0.94), 40.0, 1.0, cx.seed ^ 0x43);
    let soft = blur(s, 0.6 + fade * 0.5);
    let out = Img::from_fn(s.w, s.h, |x, y| {
        let (xf, yf) = (x as f32, y as f32);
        let p = soft.get(x, y);
        // The cyan dye fades first, then yellow, so the shadows get brown and red.
        let mut o = saturate(p, 1.0 - 0.35 * fade);
        let floor = [0.24 * fade, 0.15 * fade, 0.12 * fade];
        let ceil = [1.0 - 0.03 * fade, 1.0 - 0.06 * fade, 1.0 - 0.12 * fade];
        for i in 0..3 {
            o[i] = floor[i] + (ceil[i] - floor[i]) * o[i];
        }
        let paper = [1.0, 1.0 - 0.055 * warm, 1.0 - 0.24 * warm];
        let (dx, dy) = (xf / w - 0.5, yf / h - 0.5);
        let corner = 1.0 - dark * 0.85 * smoothstep(0.10, 0.62, dx * dx + dy * dy);
        for i in 0..3 {
            o[i] *= paper[i] * corner;
        }
        let spot = smoothstep(3.75 - 0.9 * dust, 4.0 - 0.9 * dust, specks.get(x, y)) * dust.min(0.25) * 4.0;
        let hair = smoothstep(0.004 * dust, 0.0, hairs.get(x, y)) * dust.min(0.25) * 2.4;
        let o = mix3(o, [0.93, 0.90, 0.82, 1.0], (spot + hair).clamp(0.0, 0.85));
        if border > 0.0 {
            let d = (xf + 0.5).min(w - xf - 0.5).min(yf + 0.5).min(h - yf - 0.5) - border;
            let frame = [0.965, 0.965 - 0.03 * warm, 0.955 - 0.13 * warm, 1.0];
            // The edge of the image throws a very thin shadow into the paper.
            let rim = 1.0 - 0.10 * (1.0 - (d.abs() / 2.0).min(1.0));
            return rgb(mix3(frame, o, (d + 0.5).clamp(0.0, 1.0)), |c| c * rim);
        }
        o
    });
    Ok(add_grain(&out, part(v, "grain") * 0.16, 1.2, 0.5, (0.5, 0.3), true, cx.seed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_covers_the_requested_area() {
        for kind in [1, 2] {
            for cover in [0.1f32, 0.3, 0.5, 0.85] {
                let n = 400;
                let hits = (0..n * n).filter(|i| screen_at(kind, (i % n) as f32, (i / n) as f32, 7.3, 0.6) < cover).count();
                let part = hits as f32 / (n * n) as f32;
                assert!((part - cover).abs() < 0.03, "screen {kind}: {part} for {cover}");
            }
        }
    }

    #[test]
    fn a_curve_goes_through_its_points_and_never_falls() {
        let points = [(0.0, 0.02), (0.25, 0.2), (0.5, 0.58), (0.75, 0.9), (1.0, 1.0)];
        let c = curve(&points);
        for (x, y) in points {
            assert!((read_curve(&c, x) - y).abs() < 1e-4);
        }
        assert!(c.windows(2).all(|w| w[1] >= w[0]));
    }
}
