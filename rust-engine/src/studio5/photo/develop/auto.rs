//! The automatic functions of the Camera Raw filter: white balance and tone.

use super::color::{sliders_for_neutral, white_balance};
use super::params::{DevelopParams, WhiteBalance};
use super::render::Frame;
use super::tone::BLACK_OFFSET;
use crate::studio5::photo::color::{SPACES, lms_to_oklab, mul3};
use crate::studio5::photo::fastmath::log2;

/// About this many pixels are sufficient for the statistics.
const SAMPLES: usize = 60_000;

/// Visible pixels on a regular grid.
fn samples(f: &Frame) -> Vec<[f32; 3]> {
    let (w, h) = (f.w(), f.h());
    let step = (((w * h) as f64 / SAMPLES as f64).sqrt().floor() as usize).max(1);
    let mut v = Vec::with_capacity(SAMPLES * 2);
    for y in (step / 2..h).step_by(step) {
        for x in (step / 2..w).step_by(step) {
            if f.alpha.as_ref().is_none_or(|a| a.at(x, y) > 0.5) {
                v.push([f.rgb[0].at(x, y), f.rgb[1].at(x, y), f.rgb[2].at(x, y)]);
            }
        }
    }
    v
}

/// Temperature and tint that make the image neutral.
///
/// The first estimate uses a power mean of all pixels, which gives bright pixels more weight.
/// The next steps use only pixels that are almost neutral after the correction.
pub fn white_balance_sliders(f: &Frame) -> (f32, f32) {
    let px: Vec<[f32; 3]> = samples(f).into_iter().filter(|c| c.iter().all(|v| *v < 0.97) && c.iter().any(|v| *v > 0.01)).collect();
    if px.len() < 16 {
        return (0.0, 0.0);
    }
    let mut mean = [0.0f64; 3];
    for c in &px {
        (0..3).for_each(|k| mean[k] += (c[k].max(0.0) as f64).powi(4));
    }
    let mean = mean.map(|v| (v / px.len() as f64).powf(0.25));
    // A photo of a colored object must not become gray, so the first estimate gets less weight.
    let (t, g) = sliders_for_neutral(mean);
    let mut best = (t * 0.5, g * 0.5);
    for _ in 0..6 {
        let m = white_balance(best.0, best.1).as_f32();
        let mut sum = [0.0f64; 3];
        let mut n = 0usize;
        for c in &px {
            let lab = lms_to_oklab(mul3(&SPACES.work_to_lms, mul3(&m, *c)));
            if lab[0] > 0.3 && (lab[1] * lab[1] + lab[2] * lab[2]).sqrt() < 0.05 * lab[0] {
                let l = 1.0 / (c[0] + c[1] + c[2]).max(1e-6) as f64;
                (0..3).for_each(|k| sum[k] += c[k].max(0.0) as f64 * l);
                n += 1;
            }
        }
        if n < px.len() / 50 {
            break;
        }
        best = sliders_for_neutral(sum.map(|v| v / n as f64));
    }
    (best.0.clamp(-80.0, 80.0).round(), best.1.clamp(-80.0, 80.0).round())
}

/// The mean color around a point, as the sliders that make it neutral.
pub fn picked_white_balance(f: &Frame, point: [f32; 2]) -> (f32, f32) {
    let (w, h) = (f.w(), f.h());
    let (x, y) = ((point[0] * w as f32) as usize, (point[1] * h as f32) as usize);
    let r = (w.max(h) / 600).max(1);
    let mut sum = [0.0f64; 3];
    let mut n = 0.0;
    for v in y.saturating_sub(r)..(y + r + 1).min(h) {
        for u in x.saturating_sub(r)..(x + r + 1).min(w) {
            (0..3).for_each(|k| sum[k] += f.rgb[k].at(u, v) as f64);
            n += 1.0;
        }
    }
    if n == 0.0 || sum.iter().sum::<f64>() <= 1e-6 * n {
        return (0.0, 0.0);
    }
    sliders_for_neutral(sum.map(|v| v / n))
}

/// Finds the tone sliders from the brightness distribution.
pub fn tone(f: &Frame, raw: bool) -> DevelopParams {
    let l = SPACES.luma;
    let px = samples(f);
    let mut v: Vec<f32> = px.iter().map(|c| log2((l[0] * c[0] + l[1] * c[1] + l[2] * c[2]).max(0.0) + BLACK_OFFSET)).collect();
    let mut out = DevelopParams::default();
    if v.len() < 16 {
        return out;
    }
    v.sort_unstable_by(f32::total_cmp);
    let q = |t: f32| v[((v.len() - 1) as f32 * t).round() as usize];
    let middle = (q(0.25) + 2.0 * q(0.5) + q(0.75)) / 4.0;
    // The base curve of raw files already makes the middle tones brighter.
    let target = if raw { -3.1 } else { -2.5 };
    // Night and snow scenes must stay dark and light, so the correction is only partial.
    let ev = ((target - middle) * 0.5).clamp(-1.6, 2.2);
    out.exposure = (ev * 20.0).round() / 20.0;
    let limit = |v: f32, lo: f32, hi: f32| v.clamp(lo, hi).round();
    out.highlights = limit(-(q(0.95) + ev + 1.3) * 38.0, -75.0, 0.0);
    out.shadows = limit((-4.2 - (q(0.1) + ev)) * 14.0, 0.0, 55.0);
    out.whites = limit(-(q(0.998) + ev.min(0.0) + 0.06) * 55.0, 0.0, 45.0);
    out.blacks = limit((-8.2 - (q(0.004) + ev)) * 5.0, -30.0, 12.0);
    out.contrast = limit((3.6 - (q(0.9) - q(0.1))) * 7.0, 0.0, 24.0);
    let mean = px
        .iter()
        .map(|c| {
            let (hi, lo) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
            if hi > 1e-4 { (hi - lo.max(0.0)) / hi } else { 0.0 }
        })
        .sum::<f32>()
        / px.len() as f32;
    // A gray image must stay gray, and a colorful image needs no more color.
    out.vibrance = if mean < 0.02 { 0.0 } else { limit((0.6 - mean) * 32.0, 0.0, 18.0) };
    out
}

/// Replaces the automatic functions by the slider values that they find. The result contains no
/// automatic function, so the UI can show it and the renderer needs no second analysis.
pub fn resolve(p: &DevelopParams, f: &Frame, raw: bool) -> DevelopParams {
    let mut out = p.clone();
    let found = match (p.white_balance, p.neutral_point) {
        (_, Some(at)) => Some(picked_white_balance(f, at)),
        (WhiteBalance::Auto, None) => Some(white_balance_sliders(f)),
        _ => None,
    };
    if let Some((t, g)) = found {
        // The sliders stay useful as a correction of the automatic value.
        out.temperature = (t + p.temperature).clamp(-100.0, 100.0);
        out.tint = (g + p.tint).clamp(-100.0, 100.0);
    }
    out.white_balance = WhiteBalance::Manual;
    out.neutral_point = None;
    if p.auto_tone {
        let a = tone(f, raw);
        let add = |a: f32, b: f32| (a + b).clamp(-100.0, 100.0);
        out.exposure = (a.exposure + p.exposure).clamp(-5.0, 5.0);
        out.contrast = add(a.contrast, p.contrast);
        out.highlights = add(a.highlights, p.highlights);
        out.shadows = add(a.shadows, p.shadows);
        out.whites = add(a.whites, p.whites);
        out.blacks = add(a.blacks, p.blacks);
        out.vibrance = add(a.vibrance, p.vibrance);
        out.auto_tone = false;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::photo::linalg::Rng;
    use crate::studio5::photo::plane::Plane;

    /// Random surfaces with moderate colors under white light.
    fn surfaces(seed: u64, light: f32) -> Frame {
        let mut r = Rng::new(seed);
        let (w, h) = (64usize, 48usize);
        let mut rgb = [Plane::new(w, h, 0.0), Plane::new(w, h, 0.0), Plane::new(w, h, 0.0)];
        for y in 0..h {
            for x in 0..w {
                let v = (r.unit() as f32).powi(2) * light;
                let c = if (x / 4 + y / 4) % 3 == 0 { 0.0 } else { 0.5 };
                for p in &mut rgb {
                    p.data[y * w + x] = v * (1.0 + c * (r.unit() as f32 - 0.5));
                }
            }
        }
        Frame { rgb, alpha: None }
    }

    #[test]
    fn the_white_balance_finds_a_color_cast() {
        for (t, g) in [(-50.0f32, 10.0f32), (35.0, -15.0)] {
            // The cast is the reverse of the correction.
            let m = white_balance(t, g).inverse().unwrap().as_f32();
            let mut f = surfaces(4, 0.6);
            for i in 0..f.rgb[0].data.len() {
                let c = mul3(&m, [f.rgb[0].data[i], f.rgb[1].data[i], f.rgb[2].data[i]]);
                (0..3).for_each(|k| f.rgb[k].data[i] = c[k]);
            }
            let (t2, g2) = white_balance_sliders(&f);
            assert!((t - t2).abs() < 8.0 && (g - g2).abs() < 8.0, "{t} {g} -> {t2} {g2}");
        }
        let (t, g) = white_balance_sliders(&surfaces(9, 0.6));
        assert!(t.abs() < 5.0 && g.abs() < 5.0, "{t} {g}");
        let black = Frame { rgb: [Plane::new(9, 9, 0.0), Plane::new(9, 9, 0.0), Plane::new(9, 9, 0.0)], alpha: None };
        assert_eq!(white_balance_sliders(&black), (0.0, 0.0));
    }

    #[test]
    fn the_tone_function_moves_dark_and_light_images_to_the_middle() {
        let dark = tone(&surfaces(1, 0.06), false);
        let normal = tone(&surfaces(1, 1.0), false);
        let light = Frame { rgb: surfaces(1, 0.3).rgb.map(|p| p.map(|v| 0.68 + v)), alpha: None };
        let light = tone(&light, false);
        assert!(
            dark.exposure > 0.8 && normal.exposure.abs() < 0.8 && light.exposure < -0.5,
            "{} {} {}",
            dark.exposure,
            normal.exposure,
            light.exposure
        );
        assert!(light.highlights < 0.0 && dark.highlights == 0.0, "{} {}", light.highlights, dark.highlights);
        let gray = Frame { rgb: [Plane::new(40, 40, 0.2), Plane::new(40, 40, 0.2), Plane::new(40, 40, 0.2)], alpha: None };
        assert_eq!(tone(&gray, false).vibrance, 0.0);
    }

    #[test]
    fn resolved_settings_contain_no_automatic_function() {
        let f = surfaces(2, 0.1);
        let p = DevelopParams { auto_tone: true, white_balance: WhiteBalance::Auto, exposure: 0.5, ..Default::default() };
        let r = resolve(&p, &f, false);
        assert!(!r.auto_tone && r.white_balance == WhiteBalance::Manual && r.exposure > 0.8);
        assert_eq!(resolve(&r, &f, false), r);
        let p = DevelopParams { neutral_point: Some([1.0, 1.0]), ..Default::default() };
        assert!(resolve(&p, &f, false).neutral_point.is_none());
    }
}
