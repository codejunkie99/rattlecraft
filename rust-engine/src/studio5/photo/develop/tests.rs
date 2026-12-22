//! Tests of the complete Camera Raw filter.

use serde_json::json;

use super::params::DevelopParams;
use super::render::render;
use super::*;
use crate::studio5::photo::color::{srgb_decode, srgb_encode};
use crate::studio5::photo::linalg::Rng;
use crate::studio5::photo::plane::Plane;
use crate::studio5::photo::testkit::{Scene, best_time, psnr};

fn params(v: Value) -> DevelopParams {
    DevelopParams::from_json(&v).unwrap().0
}

fn run(s: &Surface, v: Value) -> Surface {
    develop_surface(s, &params(v), &RenderOptions::default()).0
}

/// A horizontal gray ramp with one pixel for each 8-bit value.
fn ramp() -> Surface {
    let mut s = Surface::blank(256, 8);
    for (i, p) in s.data.chunks_exact_mut(4).enumerate() {
        let v = (i % 256) as u8;
        p.copy_from_slice(&[v, v, v, 255]);
    }
    s
}

fn flat(w: u32, h: u32, c: [u8; 3]) -> Surface {
    let mut s = Surface::blank(w, h);
    s.data.chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&[c[0], c[1], c[2], 255]));
    s
}

fn px(s: &Surface, x: u32, y: u32) -> [i32; 3] {
    let i = ((y * s.w + x) * 4) as usize;
    [s.data[i] as i32, s.data[i + 1] as i32, s.data[i + 2] as i32]
}

fn largest_change(a: &Surface, b: &Surface) -> i32 {
    a.data.iter().zip(&b.data).map(|(x, y)| (*x as i32 - *y as i32).abs()).max().unwrap()
}

#[test]
fn neutral_settings_change_nothing() {
    let s = Scene(3).image(80, 60);
    for v in [json!({}), json!({"preset": "Neutral"}), json!({"sharpenRadius": 2.5, "vignetteFeather": 3, "gradeShadowsHue": 90})] {
        assert_eq!(run(&s, v).data, s.data);
    }
    let deep = DeepBuffer { w: 2, h: 1, rgba: std::sync::Arc::new(vec![0.123_456_7, 0.5, 1.7, 0.4, -0.2, 0.0, 1.0, 1.0]) };
    for hdr in [false, true] {
        let o = RenderOptions { hdr, ..Default::default() };
        assert_eq!(develop_deep(&deep, &DevelopParams::default(), &o).0.rgba, deep.rgba);
    }
}

#[test]
fn the_renderer_reproduces_all_colors_when_no_slider_is_active() {
    // The renderer runs all steps here. The result shows that the color conversions are exact.
    let mut s = Surface::blank(512, 512);
    for (i, p) in s.data.chunks_exact_mut(4).enumerate() {
        let c = |v: usize| (v * 255 / 63) as u8;
        p.copy_from_slice(&[c(i % 64), c(i / 64 % 64), c(i / 4096), (i % 7 * 42) as u8]);
    }
    let r = render(Frame::from_surface(&s), &DevelopParams::default(), &RenderOptions::default());
    assert_eq!(largest_change(&r.frame.to_surface(), &s), 0);
}

#[test]
fn exposure_works_in_stops() {
    // 0.1 in linear light is below the shoulder also after one stop.
    let v = (srgb_encode(0.1) * 255.0).round();
    let s = flat(8, 8, [v as u8; 3]);
    let want = |stops: f64| (srgb_encode(srgb_decode(v / 255.0) * stops.exp2()) * 255.0).round() as i32;
    for ev in [-2.0, -1.0, 1.0, 2.0] {
        assert_eq!(px(&run(&s, json!({"exposure": ev})), 3, 3), [want(ev); 3], "{ev}");
    }
    // White stays white and the highlights roll off without a hard limit.
    let r = run(&ramp(), json!({"exposure": 1}));
    assert_eq!(px(&r, 255, 0), [255; 3]);
    assert!(px(&r, 240, 0)[0] < 255 && px(&r, 200, 0)[0] > 200);
}

#[test]
fn a_gray_ramp_stays_gray_and_increases_for_each_tone_setting() {
    let mut rng = Rng::new(21);
    let keys = ["exposure", "contrast", "highlights", "shadows", "whites", "blacks", "curveShadows", "curveDarks", "curveLights", "curveHighlights"];
    for round in 0..40 {
        let mut v = json!({});
        for k in keys {
            let r = (rng.unit() * 2.0 - 1.0) * if round % 2 == 0 { 100.0 } else { 40.0 };
            v[k] = json!(if k == "exposure" { r / 40.0 } else { r });
        }
        // Without neighbors, the local brightness is equal to the pixel itself.
        for x in (0..256u32).step_by(5).collect::<Vec<_>>().windows(2) {
            let f = |x: u32| px(&run(&flat(1, 1, [x as u8; 3]), v.clone()), 0, 0);
            let (a, b) = (f(x[0]), f(x[1]));
            assert!(a[0] <= b[0], "{v}: {x:?} {a:?} {b:?}");
            assert!((a[0] - a[1]).abs() <= 1 && (a[1] - a[2]).abs() <= 1, "{v}: {a:?}");
        }
        if round > 8 {
            break;
        }
    }
    let r = run(&ramp(), json!({"contrast": 70, "highlights": -60, "shadows": 50}));
    assert_eq!((px(&r, 0, 0), px(&r, 0, 7)), ([0; 3], [0; 3]));
}

#[test]
fn each_slider_starts_without_a_jump() {
    let s = Scene(5).image(96, 72);
    let base = params(json!({"exposure": 0.01, "saturation": 0.5}));
    let before = develop_surface(&s, &base, &RenderOptions::default()).0;
    let wave = |x: u32, y: u32, k: u32| (128.0 + 60.0 * ((x + 20 * k) as f32 * 0.06).sin() + 40.0 * (y as f32 * 0.07).cos()) as u8;
    let mut smooth = Surface::blank(96, 72);
    for (i, p) in smooth.data.chunks_exact_mut(4).enumerate() {
        let (x, y) = (i as u32 % 96, i as u32 / 96);
        p.copy_from_slice(&[wave(x, y, 0), wave(x, y, 1), wave(x, y, 2), 255]);
    }
    for spec in params::specs() {
        use crate::studio5::params::ParamKind;
        let ParamKind::Float { min, max, default } = spec.kind else { continue };
        for (end, sign) in [(max, 1.0), (min, -1.0)] {
            if end == default || spec.key == "presetAmount" {
                continue;
            }
            let mut p = base.clone();
            let v = default + sign * (max - min) * 0.002;
            p.read(&crate::studio5::params::Params(&json!({ spec.key: v }))).unwrap();
            // A slider that moves pixels changes a sharp edge also with a small step. A smooth image
            // shows only a jump. The border of the image becomes transparent and does not count.
            let moves = spec.key.starts_with("transform") || spec.key.starts_with("lensDist") || spec.key.starts_with("ca");
            let d = if moves {
                let a = develop_surface(&smooth, &base, &RenderOptions::default()).0;
                let b = develop_surface(&smooth, &p, &RenderOptions::default()).0;
                let inside = |x: u32, y: u32| (3..93).contains(&x) && (3..69).contains(&y);
                (0..96 * 72)
                    .filter(|i| inside(i % 96, i / 96))
                    .map(|i| (0..3).map(|k| (px(&a, i % 96, i / 96)[k] - px(&b, i % 96, i / 96)[k]).abs()).max().unwrap())
                    .max()
                    .unwrap()
            } else {
                largest_change(&before, &develop_surface(&s, &p, &RenderOptions::default()).0)
            };
            assert!(d <= 6, "{} {v}: {d}", spec.key);
        }
    }
}

#[test]
fn every_slider_and_every_preset_has_an_effect() {
    let s = Scene(8).surface(120, 90, |x, y| (x, y), |x, _, v| v * (0.3 + 0.7 * (x / 120.0) as f32));
    for spec in params::specs() {
        use crate::studio5::params::ParamKind;
        let ParamKind::Float { min, max, default } = spec.kind else { continue };
        if spec.key == "presetAmount" {
            continue;
        }
        // Some sliders only change another function.
        let mut v = json!({"pointCurve": [[0, 4], [255, 250]], "curveDarks": 40, "curveLights": -40, "gradeShadowsSaturation": 30, "gradeHighlightsSaturation": 30,
            "gradeHighlightsHue": 60, "gradeMidtonesSaturation": 20, "gradeGlobalSaturation": 10, "sharpenAmount": 60, "noiseLuminance": 40, "noiseColor": 40, "lensVignette": 40,
            "defringePurple": 10, "defringeGreen": 10, "grainAmount": 30, "vignetteAmount": -40});
        if spec.key.starts_with("gray") {
            v["profile"] = json!("monochrome");
        }
        let before = run(&s, v.clone());
        // A hue of 360 degrees is equal to 0 degrees.
        let max = if spec.key.starts_with("grade") && spec.key.ends_with("Hue") { 180.0 } else { max };
        let end = if (max - default).abs() >= (default - min).abs() { max } else { min };
        v[spec.key] = json!(if spec.key.starts_with("transform") { default + (end - default) * 0.2 } else { end });
        let after = run(&s, v);
        assert!(largest_change(&before, &after) > 0, "{} has no effect", spec.key);
    }
    for p in presets::PRESETS.iter().skip(1) {
        let r = run(&s, json!({"preset": p.name}));
        assert!(largest_change(&r, &s) >= 4, "{}", p.name);
        assert!(r.data.chunks_exact(4).all(|c| c[3] == 255), "{}", p.name);
    }
}

#[test]
fn random_settings_give_valid_pixels_for_all_sizes() {
    let mut rng = Rng::new(99);
    for (i, (w, h)) in [(1, 1), (1, 9), (17, 1), (3, 3), (300, 5), (64, 48), (257, 31)].into_iter().cycle().take(28).enumerate() {
        let mut v = json!({"seed": i, "removeCa": i % 3 == 0, "fillFrame": i % 2 == 0});
        for spec in params::specs() {
            use crate::studio5::params::ParamKind;
            match spec.kind {
                ParamKind::Float { min, max, .. } if rng.unit() < 0.35 && spec.key != "presetAmount" => {
                    v[spec.key] = json!(min + (max - min) * rng.unit() as f32);
                }
                ParamKind::Choice { options, .. } if spec.key != "preset" => {
                    let o = options[rng.below(options.len())];
                    if o != "guided" {
                        v[spec.key] = json!(o);
                    }
                }
                _ => {}
            }
        }
        v["masks"] = json!([
            {"components": [{"type": "radial", "x": 0.4, "y": 0.5, "rx": 0.3, "ry": 0.4}], "adjust": {"exposure": 3, "clarity": -80, "hue": 120, "noise": 50, "sharpness": 90, "dehaze": -60}},
            {"invert": true, "components": [{"type": "luminanceRange", "low": 20, "high": 60}], "adjust": {"temperature": 80, "saturation": 100, "colorHue": 30, "colorSaturation": 90, "blacks": -90}}
        ]);
        let s = Scene(i as u32).image(w, h);
        let p = params(v);
        let r = develop_surface(&s, &p, &RenderOptions::default()).0;
        assert_eq!((r.w, r.h, r.data.len()), (s.w, s.h, s.data.len()));
        for hdr in [false, true] {
            let d = develop_deep(&DeepBuffer::from_surface(&s), &p, &RenderOptions { hdr, ..Default::default() }).0;
            assert!(d.rgba.iter().all(|v| v.is_finite() && *v >= 0.0), "{w}x{h} {hdr}");
        }
    }
}

#[test]
fn deep_and_8_bit_images_have_the_same_look() {
    let s = Scene(2).image(150, 100);
    let p = params(json!({"preset": "Crisp Landscape", "temperature": -12}));
    let a = develop_surface(&s, &p, &RenderOptions::default()).0;
    let b = develop_deep(&DeepBuffer::from_surface(&s), &p, &RenderOptions::default()).0;
    let worst = a.data.iter().zip(b.rgba.iter()).map(|(x, y)| (*x as f32 - y * 255.0).abs()).fold(0.0, f32::max);
    assert!(worst < 0.8, "{worst}");
}

#[test]
fn a_32_bit_image_keeps_light_above_white() {
    let b = DeepBuffer { w: 2, h: 1, rgba: std::sync::Arc::new(vec![3.0, 2.0, 1.0, 1.0, 0.1, 0.1, 0.1, 1.0]) };
    let r = develop_deep(&b, &params(json!({"exposure": 1})), &RenderOptions { hdr: true, ..Default::default() }).0;
    for (got, want) in r.rgba.iter().zip([6.0, 4.0, 2.0, 1.0, 0.2, 0.2, 0.2, 1.0]) {
        assert!((got - want).abs() < 2e-3 * want, "{got} {want}");
    }
}

#[test]
fn the_result_does_not_depend_on_the_number_of_threads() {
    let s = Scene(6).image(210, 170);
    let p = params(
        json!({"preset": "Crisp Landscape", "noiseLuminance": 30, "noiseColor": 30, "grainAmount": 20, "dehaze": 30, "removeCa": true, "transformRotate": 3,
        "masks": [{"components": [{"type": "brush", "strokes": [{"points": [[0.1, 0.1], [0.8, 0.7]], "size": 0.2}]}], "adjust": {"exposure": 1}}]}),
    );
    let on = |n: usize| {
        rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap().install(|| develop_surface(&s, &p, &RenderOptions::default()).0.data)
    };
    assert!(on(1) == on(3));
}

#[test]
fn local_masks_change_their_area_and_do_not_depend_on_the_order() {
    let s = flat(100, 60, [110, 110, 110]);
    let left = json!({"components": [{"type": "linear", "x0": 0.45, "y0": 0.5, "x1": 0.55, "y1": 0.5}], "adjust": {"exposure": 1}});
    let all = json!({"components": [{"type": "all"}], "adjust": {"exposure": 0.5, "saturation": -20}});
    let r = run(&s, json!({"masks": [left]}));
    assert!(px(&r, 10, 30)[0] > 145 && px(&r, 90, 30) == [110; 3]);
    let (a, b) = (run(&s, json!({"masks": [left, all]})), run(&s, json!({"masks": [all, left]})));
    assert_eq!(a.data, b.data);
    assert!(px(&a, 90, 30)[0] > 120);
    // The amount scales the effect, and a mask that is off has no effect.
    let mut half = left.clone();
    half["amount"] = json!(50);
    let h = px(&run(&s, json!({"masks": [half]})), 10, 30)[0];
    assert!(h > 115 && h < px(&r, 10, 30)[0]);
    let mut off = left.clone();
    off["enabled"] = json!(false);
    assert_eq!(run(&s, json!({"masks": [off]})).data, s.data);
    // The local temperature agrees with the global slider.
    let local = run(&s, json!({"masks": [{"components": [{"type": "all"}], "adjust": {"temperature": 50}}]}));
    let global = run(&s, json!({"temperature": 50}));
    assert!(largest_change(&local, &global) <= 3, "{:?} {:?}", px(&local, 5, 5), px(&global, 5, 5));
}

#[test]
fn dehaze_brings_the_clear_scene_back() {
    let (w, h) = (240usize, 160usize);
    let clear = Scene(12).planes(w, h, |x, y| (x, y));
    // The haze becomes thicker towards the top.
    let hazy: [Plane; 3] = std::array::from_fn(|k| {
        Plane::from_fn(w, h, |x, y| {
            let t = 0.35 + 0.6 * y as f32 / h as f32;
            clear[k].at(x, y) * 0.8 * t + 0.8 * (1.0 - t)
        })
    });
    let to_surface = |p: &[Plane; 3]| Frame { rgb: p.clone().map(|p| p.map(|v| srgb_encode(v as f64) as f32)), alpha: None }.to_surface();
    let clear = to_surface(&clear.map(|p| p.map(|v| v * 0.8)));
    let hazy = to_surface(&hazy);
    let (before, after) = (psnr(&hazy, &clear, 8), psnr(&run(&hazy, json!({"dehaze": 100})), &clear, 8));
    assert!(after > before + 5.0, "{before} -> {after}");
    // A negative value adds haze.
    let more = run(&clear, json!({"dehaze": -60}));
    let spread = |s: &Surface| s.data.chunks_exact(4).map(|c| c[1]).max().unwrap() - s.data.chunks_exact(4).map(|c| c[1]).min().unwrap();
    assert!(spread(&more) < spread(&clear));
}

#[test]
fn clarity_and_texture_change_the_local_contrast() {
    let s = Scene(4).image(200, 150);
    let detail = |s: &Surface, r: f32| {
        let y = Frame::from_surface(s).encoded_luminance();
        let b = crate::studio5::photo::plane::gaussian(&y, r);
        y.zip(&b, |a, b| (a - b).powi(2)).mean().sqrt()
    };
    for (key, radius) in [("clarity", 4.0), ("texture", 2.5)] {
        let (up, down) = (run(&s, json!({ key: 70 })), run(&s, json!({ key: -70 })));
        let (a, b, c) = (detail(&down, radius), detail(&s, radius), detail(&up, radius));
        assert!(a < b * 0.88 && c > b * 1.12, "{key}: {a} {b} {c}");
        // The mean brightness stays almost the same.
        let mean = |s: &Surface| Frame::from_surface(s).encoded_luminance().mean();
        assert!((mean(&up) - mean(&s)).abs() < 0.02, "{key}");
    }
}

#[test]
fn the_vignette_styles_have_their_character() {
    let s = flat(200, 120, [240, 120, 90]);
    for style in ["highlightPriority", "colorPriority", "paintOverlay"] {
        let r = run(&s, json!({"vignetteAmount": -60, "vignetteStyle": style}));
        assert!(px(&r, 1, 1)[0] < 170, "{style}");
        assert!(
            largest_change(
                &run(&flat(9, 9, [240, 120, 90]), json!({"vignetteAmount": -60, "vignetteStyle": style, "vignetteMidpoint": 100})),
                &flat(9, 9, [240, 120, 90])
            ) < 200
        );
        assert_eq!(px(&r, 100, 60), [240, 120, 90], "{style}");
        let light = run(&s, json!({"vignetteAmount": 60, "vignetteStyle": style}));
        assert!(px(&light, 1, 1)[1] > 150, "{style}");
    }
    let keep = run(&s, json!({"vignetteAmount": -60, "vignetteHighlights": 100}));
    assert!(px(&keep, 1, 1)[0] > px(&run(&s, json!({"vignetteAmount": -60})), 1, 1)[0] + 20);
}

#[test]
fn grain_has_a_fixed_pattern_and_keeps_the_mean() {
    let s = flat(256, 256, [128, 128, 128]);
    let stats = |s: &Surface| {
        let v: Vec<f64> = s.data.chunks_exact(4).map(|c| c[1] as f64).collect();
        let m = v.iter().sum::<f64>() / v.len() as f64;
        (m, (v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / v.len() as f64).sqrt())
    };
    for size in [0, 25, 100] {
        let a = run(&s, json!({"grainAmount": 50, "grainSize": size, "seed": 7}));
        assert_eq!(a.data, run(&s, json!({"grainAmount": 50, "grainSize": size, "seed": 7})).data);
        let (m, d) = stats(&a);
        assert!((m - 128.0).abs() < 1.0 && (d - 0.08 * 255.0).abs() < 4.0, "{size}: {m} {d}");
    }
    assert_ne!(run(&s, json!({"grainAmount": 50})).data, run(&s, json!({"grainAmount": 50, "seed": 2})).data);
}

#[test]
fn a_preview_looks_like_the_full_result() {
    let s = Scene(10).image(720, 480);
    for v in [
        json!({"preset": "Golden Hour"}),
        json!({"preset": "B&W Silver", "grainAmount": 0}),
        json!({"exposure": 0.6, "shadows": 60, "transformRotate": 5, "vignetteAmount": -50}),
    ] {
        let p = params(v.clone());
        let o = RenderOptions::default();
        let (small, _) = preview(&s, &p, &o, 240);
        assert_eq!((small.w, small.h), (240, 160));
        let full = develop_surface(&s, &p, &o).0;
        let full = Frame::from_surface(&full).resized(240, 160);
        let full = render(full, &DevelopParams::default(), &o).frame.to_surface();
        let q = psnr(&small, &full, 4);
        assert!(q > 27.0, "{v}: {q}");
    }
    let same = preview(&s, &params(json!({"exposure": 1})), &RenderOptions::default(), 4000).0;
    assert_eq!(same.data, run(&s, json!({"exposure": 1})).data);
}

#[test]
fn automatic_functions_report_their_values() {
    let s = Scene(1).surface(200, 140, |x, y| (x, y), |_, _, v| v * 0.12);
    let (r, report) = develop_surface(&s, &params(json!({"autoTone": true, "whiteBalance": "auto"})), &RenderOptions::default());
    assert!(report.resolved.exposure > 0.5 && !report.resolved.auto_tone, "{}", report.resolved.exposure);
    let mean = |s: &Surface| s.data.chunks_exact(4).map(|c| c[1] as f64).sum::<f64>() / (s.w * s.h) as f64;
    assert!(mean(&r) > mean(&s) + 25.0);
    // The resolved values give the same image.
    assert_eq!(develop_surface(&s, &report.resolved, &RenderOptions::default()).0.data, r.data);
}

#[test]
fn transparent_pixels_stay_transparent() {
    let mut s = Scene(1).image(40, 30);
    s.data.chunks_exact_mut(4).enumerate().for_each(|(i, p)| p[3] = (i % 40 * 6) as u8);
    let r = run(&s, json!({"exposure": 0.5, "sharpenAmount": 50}));
    assert!(s.data.chunks_exact(4).zip(r.data.chunks_exact(4)).all(|(a, b)| a[3] == b[3]));
    let r = run(&s, json!({"transformX": 50}));
    assert_eq!(r.data[3], 0);
}

/// Run with `cargo test --release -- --ignored --nocapture develop_speed`.
#[test]
#[ignore]
fn develop_speed() {
    let s = Scene(7).image(1920, 1080);
    let sets = [
        ("basic", json!({"exposure": 0.3, "contrast": 15, "highlights": -30, "shadows": 25, "temperature": 10, "vibrance": 20})),
        ("typical", json!({"preset": "Crisp Landscape"})),
        ("typical with vignette and grain", json!({"preset": "Vintage 70s", "clarity": 20, "sharpenAmount": 40})),
        ("noise reduction", json!({"noiseLuminance": 40, "noiseColor": 40})),
        ("geometry", json!({"transformRotate": 2, "lensDistortion": 20, "transformVertical": -20})),
        ("upright", json!({"upright": "auto"})),
        (
            "all",
            json!({"preset": "Crisp Landscape", "noiseLuminance": 30, "noiseColor": 30, "transformRotate": 2, "removeCa": true, "grainAmount": 20, "vignetteAmount": -30,
            "hueBlue": 10, "gradeShadowsHue": 200, "gradeShadowsSaturation": 20, "defringePurple": 5,
            "masks": [{"components": [{"type": "linear", "x0": 0, "y0": 0, "x1": 0, "y1": 0.6}], "adjust": {"exposure": -1}}]}),
        ),
    ];
    for (name, v) in sets {
        let p = params(v);
        let full = best_time(12, || drop(develop_surface(&s, &p, &RenderOptions::default())));
        let small = best_time(12, || drop(preview(&s, &p, &RenderOptions::default(), 960)));
        println!("{name}: {full:.0} ms at 1920x1080, {small:.0} ms for a preview with 960 pixels");
    }
}
