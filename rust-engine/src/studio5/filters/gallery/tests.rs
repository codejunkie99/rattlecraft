//! Rules that each gallery filter must obey, and known answers for single filters.

use std::collections::HashSet;

use serde_json::{Map, Value, json};

use super::noise::rnd;
use super::*;
use crate::rt_core::color::Rgba8;
use crate::studio5::params::ParamKind;

/// A small scene: sky, a lawn, a red ball, a white disk with stripes, and fine texture.
fn photo(w: u32, h: u32) -> Surface {
    let mut s = Surface::new(w, h, Rgba8::new(0, 0, 0, 255));
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let mut c = if v < 0.55 { [90.0 + 60.0 * v, 140.0 + 70.0 * v, 220.0] } else { [70.0 + 60.0 * u, 130.0 - 50.0 * v + 40.0 * u, 50.0] };
            let ball = ((u - 0.32).powi(2) * 1.8 + (v - 0.55).powi(2)).sqrt();
            if ball < 0.24 {
                let light = 1.0 - ball * 2.8 + (0.4 - u) * 0.9;
                c = [210.0 * light + 40.0, 50.0 * light + 15.0, 40.0 * light + 20.0];
            }
            let disk = ((u - 0.72).powi(2) * 1.8 + (v - 0.42).powi(2)).sqrt();
            if disk < 0.22 {
                c = if (v * 22.0) as i32 % 3 == 0 { [40.0, 60.0, 120.0] } else { [240.0, 236.0, 225.0] };
            }
            let n = (rnd(x as i32, y as i32, 99) - 0.5) * 14.0;
            let b = |c: f32| (c + n).clamp(0.0, 255.0) as u8;
            s.set_pixel(x, y, Rgba8::new(b(c[0]), b(c[1]), b(c[2]), 255));
        }
    }
    s
}

fn flat(w: u32, h: u32, c: Rgba8) -> Surface {
    Surface::new(w, h, c)
}

fn find(id: &str) -> &'static FilterSpec {
    FILTERS.iter().find(|f| f.id == id).unwrap_or_else(|| panic!("no filter {id}"))
}

fn run_with(id: &str, s: &Surface, v: Value, cx: &FilterContext) -> Surface {
    let f = find(id);
    (f.run)(s, &Values::from_json(f.params, &v).unwrap(), cx).unwrap()
}

fn run(id: &str, s: &Surface, v: Value) -> Surface {
    run_with(id, s, v, &FilterContext::default())
}

/// The smallest and the largest value of a parameter as JSON.
fn ends(p: &ParamSpec) -> [Value; 2] {
    match p.kind {
        ParamKind::Int { min, max, .. } => [json!(min), json!(max)],
        ParamKind::Float { min, max, .. } => [json!(min), json!(max)],
        ParamKind::Bool { .. } => [json!(false), json!(true)],
        ParamKind::Choice { options, .. } => [json!(options[0]), json!(options[options.len() - 1])],
        ParamKind::Color { .. } => [json!("#000000"), json!("#ffffff")],
        _ => panic!("{}: a filter cannot have this parameter", p.key),
    }
}

/// The default values, all smallest values and all largest values.
fn value_sets(f: &'static FilterSpec) -> [Values; 3] {
    let all = |end: usize| Value::Object(f.params.iter().map(|p| (p.key.to_string(), ends(p)[end].clone())).collect::<Map<_, _>>());
    [json!({}), all(0), all(1)].map(|v| Values::from_json(f.params, &v).unwrap())
}

fn is_moved(f: &FilterSpec) -> bool {
    ["filter.distort.glass", "filter.distort.oceanRipple", "filter.plugin.kaleidoscope", "filter.plugin.tinyPlanet"].contains(&f.id)
}

fn alpha(s: &Surface) -> Vec<u8> {
    s.data.chunks_exact(4).map(|p| p[3]).collect()
}

/// The mean difference between two images in levels from 0 to 255.
fn difference(a: &Surface, b: &Surface) -> f64 {
    let sum: u64 = a.data.iter().zip(&b.data).map(|(x, y)| x.abs_diff(*y) as u64).sum();
    sum as f64 / (a.w as f64 * a.h as f64 * 3.0)
}

fn texture_map() -> Surface {
    let mut s = Surface::blank(23, 17);
    for y in 0..17 {
        for x in 0..23 {
            let v = (rnd(x as i32 / 3, y as i32 / 3, 5) * 255.0) as u8;
            s.set_pixel(x, y, Rgba8::new(v, v, v, 255));
        }
    }
    s
}

#[test]
fn the_list_has_all_filters_with_correct_ids() {
    let count = |c: &str| FILTERS.iter().filter(|f| f.category == c).count();
    assert_eq!(
        (count("Artistic"), count("Brush Strokes"), count("Distort"), count("Sketch"), count("Texture"), count("Looks")),
        (15, 8, 3, 14, 6, 20)
    );
    let ids: HashSet<&str> = FILTERS.iter().map(|f| f.id).collect();
    assert_eq!(ids.len(), FILTERS.len(), "each id appears one time");
    for f in FILTERS {
        let group = match f.category {
            "Artistic" => "filter.artistic.",
            "Brush Strokes" => "filter.brushStrokes.",
            "Distort" => "filter.distort.",
            "Sketch" => "filter.sketch.",
            "Texture" => "filter.texture.",
            _ => "filter.plugin.",
        };
        assert!(f.id.starts_with(group) && f.label.ends_with('…') && f.description.ends_with('.'), "{}", f.id);
        let keys: HashSet<&str> = f.params.iter().map(|p| p.key).collect();
        assert_eq!(keys.len(), f.params.len(), "{}: each key appears one time", f.id);
    }
}

#[test]
fn each_filter_accepts_all_sizes_and_all_parameter_ends() {
    let map = texture_map();
    let cx = FilterContext { map: Some(&map), ..Default::default() };
    let mut clear = photo(20, 14);
    clear.data.chunks_exact_mut(4).for_each(|p| p[3] = 0);
    let mut soft = photo(64, 48);
    soft.data.chunks_exact_mut(4).enumerate().for_each(|(i, p)| p[3] = (i % 64 * 4) as u8);
    let images = [photo(1, 1), photo(1, 40), photo(40, 1), photo(64, 48), soft, clear];
    for f in FILTERS {
        for (n, v) in value_sets(f).iter().enumerate() {
            for s in &images {
                let tag = format!("{} values {n} on {}x{}", f.id, s.w, s.h);
                let out = (f.run)(s, v, &cx).unwrap_or_else(|e| panic!("{tag}: {e}"));
                assert_eq!((out.w, out.h, out.data.len()), (s.w, s.h, s.data.len()), "{tag}");
                if !is_moved(f) {
                    assert!(alpha(&out) == alpha(s), "{tag}: the alpha changed");
                }
                if s.data.chunks_exact(4).all(|p| p[3] == 0) {
                    assert!(out.data == s.data, "{tag}: a transparent image changed");
                }
            }
        }
    }
}

#[test]
fn preview_scales_outside_the_parameter_range_are_safe() {
    let map = texture_map();
    let cx = FilterContext { map: Some(&map), ..Default::default() };
    let s = photo(24, 17);
    for f in FILTERS {
        for v in value_sets(f) {
            for scale in [0.0, 0.01, 0.3, 5.0] {
                let out = (f.run)(&s, &v.scaled(scale), &cx).unwrap_or_else(|e| panic!("{} at {scale}: {e}", f.id));
                assert_eq!((out.w, out.h), (s.w, s.h));
            }
        }
    }
}

#[test]
fn the_number_of_threads_does_not_change_a_result() {
    let s = photo(131, 97);
    let pools: Vec<rayon::ThreadPool> = [1, 2, 3].iter().map(|n| rayon::ThreadPoolBuilder::new().num_threads(*n).build().unwrap()).collect();
    for f in FILTERS {
        let v = Values::from_json(f.params, &json!({})).unwrap();
        let all: Vec<Surface> = pools.iter().map(|p| p.install(|| (f.run)(&s, &v, &FilterContext::default()).unwrap())).collect();
        assert!(all[0].data == all[1].data && all[0].data == all[2].data, "{}", f.id);
    }
}

#[test]
fn each_filter_changes_the_photo_in_its_own_way() {
    let s = photo(200, 150);
    let all: Vec<Surface> = FILTERS.iter().map(|f| run(f.id, &s, json!({}))).collect();
    for (i, f) in FILTERS.iter().enumerate() {
        let own = difference(&all[i], &s);
        assert!(own > 1.0, "{} changes the photo by only {own:.2} levels", f.id);
        for j in i + 1..FILTERS.len() {
            let d = difference(&all[i], &all[j]);
            assert!(d > 1.0, "{} and {} differ by only {d:.2} levels", f.id, FILTERS[j].id);
        }
    }
}

#[test]
fn each_parameter_has_an_effect() {
    let map = texture_map();
    let cx = FilterContext { map: Some(&map), ..Default::default() };
    let s = photo(120, 90);
    for f in FILTERS {
        // The fourth ink prints only with four inks.
        let base = if f.id == "filter.plugin.risograph" { json!({"inks": 4}) } else { json!({}) };
        let normal = run_with(f.id, &s, base.clone(), &cx);
        for p in f.params {
            let with = |v: Value| {
                let mut b = base.clone();
                b[p.key] = v;
                run_with(f.id, &s, b, &cx).data
            };
            if let ParamKind::Choice { options, .. } = p.kind {
                let all: Vec<Vec<u8>> = options.iter().map(|o| with(json!(o))).collect();
                for i in 0..all.len() {
                    for j in 0..i {
                        assert!(all[i] != all[j], "{} {}: `{}` and `{}` give the same image", f.id, p.key, options[i], options[j]);
                    }
                }
            } else {
                assert!(ends(p).into_iter().any(|v| with(v) != normal.data), "{}: `{}` has no effect", f.id, p.key);
            }
        }
    }
}

#[test]
fn hidden_colors_have_no_influence() {
    let make = |hidden: Rgba8| {
        let mut s = photo(60, 44);
        for y in 0..44 {
            for x in 0..60 {
                if (x / 12 + y / 11) % 3 == 0 {
                    s.set_pixel(x, y, hidden);
                }
            }
        }
        s
    };
    let (a, b) = (make(Rgba8::new(255, 0, 255, 0)), make(Rgba8::new(0, 255, 0, 0)));
    for f in FILTERS {
        let (p, q) = (run(f.id, &a, json!({})), run(f.id, &b, json!({})));
        for (i, (p, q)) in p.data.chunks_exact(4).zip(q.data.chunks_exact(4)).enumerate() {
            assert!(p[3] == q[3] && (p[3] == 0 || p == q), "{}: pixel {i}: {p:?} {q:?}", f.id);
        }
    }
}

#[test]
fn wrong_input_gives_an_error() {
    let s = photo(8, 8);
    for id in [
        "filter.texture.texturizer",
        "filter.distort.glass",
        "filter.artistic.roughPastels",
        "filter.artistic.underpainting",
        "filter.sketch.conteCrayon",
    ] {
        let f = find(id);
        let v = Values::from_json(f.params, &json!({"texture": "Loaded"})).unwrap();
        let e = (f.run)(&s, &v, &FilterContext::default()).unwrap_err();
        assert!(e.contains("Loaded"), "{id}: {e}");
    }
    let f = find("filter.plugin.duotone");
    let v = Values::from_json(f.params, &json!({})).unwrap();
    let huge = Surface { w: 8193, h: 8192, fmt: s.fmt, data: vec![0; 8193 * 8192 * 4] };
    assert!((f.run)(&huge, &v, &FilterContext::default()).unwrap_err().contains("megapixels"));
    let short = Surface { w: 5, h: 5, fmt: s.fmt, data: vec![0; 7] };
    assert!((f.run)(&short, &v, &FilterContext::default()).is_err());
}

#[test]
fn the_seed_changes_the_noise_only() {
    let s = photo(80, 60);
    let with = |id: &str, seed: u32| run_with(id, &s, json!({}), &FilterContext { seed, ..Default::default() }).data;
    for id in
        ["filter.texture.grain", "filter.artistic.dryBrush", "filter.texture.stainedGlass", "filter.plugin.filmGrain", "filter.sketch.reticulation"]
    {
        assert!(with(id, 1) == with(id, 1) && with(id, 1) != with(id, 2), "{id}");
    }
    assert!(with("filter.plugin.duotone", 1) == with("filter.plugin.duotone", 2));
}

#[test]
fn duotone_maps_black_and_white_to_the_two_colors() {
    let v = json!({"shadowColor": "#102030", "highlightColor": "#f0e0d0"});
    let dark = run("filter.plugin.duotone", &flat(3, 3, Rgba8::new(0, 0, 0, 255)), v.clone());
    let pale = run("filter.plugin.duotone", &flat(3, 3, Rgba8::new(255, 255, 255, 255)), v);
    assert_eq!(&dark.data[..4], &[0x10, 0x20, 0x30, 255]);
    assert_eq!(&pale.data[..4], &[0xf0, 0xe0, 0xd0, 255]);
}

#[test]
fn orton_glow_is_a_screen_with_the_blurred_copy() {
    let out = run("filter.plugin.ortonGlow", &flat(20, 20, Rgba8::new(100, 100, 100, 255)), json!({}));
    let c = 100.0f64 / 255.0;
    let want = (c + (1.0 - (1.0 - c).powi(2) - c) * 0.45) * 255.0;
    assert!((out.data[0] as f64 - want).abs() <= 1.0, "{} {want}", out.data[0]);
}

#[test]
fn pixel_art_uses_only_palette_colors_in_square_cells() {
    let s = photo(96, 64);
    for dither in ["None", "Bayer 8x8", "Floyd-Steinberg", "Atkinson"] {
        let out = run("filter.plugin.pixelArt", &s, json!({"palette": "Game Boy", "cellSize": 8, "dither": dither}));
        let allowed = [[15, 56, 15], [48, 98, 48], [139, 172, 15], [155, 188, 15]];
        let mut seen = HashSet::new();
        for y in 0..64 {
            for x in 0..96 {
                let p = out.get_pixel(x, y);
                assert!(allowed.contains(&[p.r, p.g, p.b]), "{dither}: {p:?}");
                assert_eq!(p, out.get_pixel(x / 8 * 8, y / 8 * 8));
                seen.insert(p.r);
            }
        }
        assert!(seen.len() >= 3, "{dither}: {seen:?}");
    }
    // The mean tone of a dithered gray area is the tone of the source.
    let gray = flat(256, 256, Rgba8::new(100, 100, 100, 255));
    let out = run(
        "filter.plugin.pixelArt",
        &gray,
        json!({"palette": "Grayscale", "colors": 2, "cellSize": 1, "dither": "Floyd-Steinberg", "ditherStrength": 100}),
    );
    let mean = out.data.chunks_exact(4).map(|p| p[0] as f64).sum::<f64>() / 65536.0;
    assert!((mean - 100.0).abs() < 2.0, "{mean}");
}

#[test]
fn areas_with_shared_borders_have_no_gaps() {
    // On a flat image each triangle has the same color, so an error of the triangles or of the
    // rasterizer becomes visible.
    let s = flat(150, 110, Rgba8::new(120, 80, 200, 255));
    let out = run("filter.plugin.lowPoly", &s, json!({"facets": 0, "cellSize": 13}));
    assert!(out.data.chunks_exact(4).all(|p| p[0].abs_diff(120) <= 1 && p[1].abs_diff(80) <= 1 && p[2].abs_diff(200) <= 1));
    // Cutout makes the color stronger, but the area must stay even.
    let out = run("filter.artistic.cutout", &s, json!({}));
    let first = out.data[..4].to_vec();
    assert!(out.data.chunks_exact(4).all(|p| p.iter().zip(&first).all(|(a, b)| a.abs_diff(*b) <= 1)));
}

#[test]
fn low_poly_puts_its_corners_on_the_edges() {
    let s = photo(240, 180);
    let error = |snap: u32| difference(&run("filter.plugin.lowPoly", &s, json!({"facets": 0, "cellSize": 24, "edgeSnap": snap})), &s);
    assert!(error(100) < error(0) * 0.92, "{} {}", error(100), error(0));
}

#[test]
fn a_kaleidoscope_is_symmetric() {
    let s = photo(121, 121);
    let out = run("filter.plugin.kaleidoscope", &s, json!({"segments": 6}));
    let mut sum = 0u32;
    for y in 0..121 {
        for x in 0..121 {
            sum += out.get_pixel(x, y).r.abs_diff(out.get_pixel(x, 120 - y).r) as u32;
        }
    }
    assert!((sum as f64) / (121.0 * 121.0) < 1.0, "{sum}");
}

#[test]
fn the_ground_is_in_the_middle_of_a_tiny_planet() {
    let mut s = flat(200, 100, Rgba8::new(60, 120, 250, 255));
    for y in 50..100 {
        for x in 0..200 {
            s.set_pixel(x, y, Rgba8::new(40, 160, 30, 255));
        }
    }
    let out = run("filter.plugin.tinyPlanet", &s, json!({}));
    let (mid, far) = (out.get_pixel(100, 50), out.get_pixel(2, 2));
    assert!(mid.g > mid.b && far.b > far.g, "{mid:?} {far:?}");
    // The horizon is a circle with a radius of one quarter of the smaller side.
    assert!(out.get_pixel(100 + 21, 50).g > 140 && out.get_pixel(100 + 29, 50).b > 200);
    let inside = run("filter.plugin.tinyPlanet", &s, json!({"insideOut": true}));
    assert!(inside.get_pixel(100, 50).b > 200);
}

#[test]
fn halation_puts_red_light_around_a_lamp() {
    let mut s = flat(120, 120, Rgba8::new(0, 0, 0, 255));
    for y in 52..68 {
        for x in 52..68 {
            s.set_pixel(x, y, Rgba8::new(255, 255, 255, 255));
        }
    }
    let out = run("filter.plugin.halation", &s, json!({"radius": 10}));
    let p = out.get_pixel(74, 60);
    assert!(p.r > 60 && p.r > p.g * 2 && p.g >= p.b, "{p:?}");
    let dim = flat(40, 40, Rgba8::new(90, 90, 90, 255));
    assert!(difference(&run("filter.plugin.halation", &dim, json!({})), &dim) < 0.6, "dark areas do not glow");
}

#[test]
fn infrared_makes_plants_bright_and_the_sky_dark() {
    let tone =
        |c: [u8; 3]| run("filter.plugin.infrared", &flat(9, 9, Rgba8::new(c[0], c[1], c[2], 255)), json!({"glow": 0, "grain": 0})).data[0] as i32;
    let (plant, gray, sky) = (tone([70, 130, 50]), tone([105, 105, 105]), tone([80, 110, 190]));
    assert!(plant > gray + 40 && sky < gray - 20, "{plant} {gray} {sky}");
}

#[test]
fn ink_filters_use_the_foreground_and_background_colors() {
    let cx = FilterContext { foreground: Rgba8::new(200, 0, 0, 255), background: Rgba8::new(0, 0, 200, 255), ..Default::default() };
    let s = photo(100, 80);
    // Chrome is always gray, and Water Paper keeps the colors of the image.
    for f in FILTERS.iter().filter(|f| f.category == "Sketch" && !["filter.sketch.chrome", "filter.sketch.waterPaper"].contains(&f.id)) {
        let out = run_with(f.id, &s, json!({}), &cx);
        // Green has no part in the two colors.
        assert!(out.data.chunks_exact(4).all(|p| p[1] == 0), "{}: a color outside of the two inks", f.id);
        assert!(out.data.chunks_exact(4).any(|p| p[0] > 90) && out.data.chunks_exact(4).any(|p| p[2] > 90), "{}", f.id);
    }
    let glass = run_with("filter.texture.stainedGlass", &s, json!({}), &cx);
    let lead = glass.data.chunks_exact(4).filter(|p| p[0] > 180 && p[1] < 40 && p[2] < 40).count();
    assert!(lead > 100 * 80 / 10, "{lead}");
}

#[test]
fn ascii_art_shows_the_tone_with_characters() {
    let light = |c: u8| {
        let out =
            run("filter.plugin.asciiArt", &flat(90, 90, Rgba8::new(c, c, c, 255)), json!({"colors": "Foreground and Background", "contrast": 0}));
        // The text is black on white, so the ink is the missing light.
        out.data.chunks_exact(4).map(|p| 255.0 - p[0] as f64).sum::<f64>() / 8100.0
    };
    let tones = [light(0), light(60), light(128), light(255)];
    assert!(tones.windows(2).all(|t| t[1] > t[0] + 3.0) && tones[0] < 1.0, "{tones:?}");
}

#[test]
fn the_texturizer_light_comes_from_the_selected_side() {
    // A map with one step: dark on the left, light on the right.
    let mut map = Surface::blank(64, 64);
    for y in 0..64 {
        for x in 0..64 {
            let v = if x < 32 { 0 } else { 255 };
            map.set_pixel(x, y, Rgba8::new(v, v, v, 255));
        }
    }
    let cx = FilterContext { map: Some(&map), ..Default::default() };
    let s = flat(64, 64, Rgba8::new(128, 128, 128, 255));
    let at = |v: Value| run_with("filter.texture.texturizer", &s, v, &cx).get_pixel(32, 30).r;
    let left = at(json!({"texture": "Loaded", "lightDirection": "Left", "relief": 10}));
    let right = at(json!({"texture": "Loaded", "lightDirection": "Right", "relief": 10}));
    let turned = at(json!({"texture": "Loaded", "lightDirection": "Left", "relief": 10, "invert": true}));
    assert!(left > 140 && right < 110, "{left} {right}");
    assert!(turned < 110, "an inverted texture has the shadow at the other side: {turned}");
}
