//! Tests of the commands, from the parameters to the selection of the document.

use super::*;
use crate::rt_core::color::Rgba8;

fn session(w: u32, h: u32) -> StudioSession {
    StudioSession::new_blank("select", w, h, Rgba8::white())
}

fn run(s: &mut StudioSession, id: &str, p: Value) -> Value {
    s.dispatch(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// Runs a command that must fail, and checks that it changed nothing.
fn fails(s: &mut StudioSession, id: &str, p: Value) -> String {
    let before = (s.past.len(), s.dirty, s.doc.has_selection, s.doc.selection.data.clone(), s.alpha_channels.len());
    let pixels: Vec<_> = s.doc.layers.iter().map(|l| l.pixels.data.clone()).collect();
    let error = match s.dispatch(id, &p) {
        Ok(v) => panic!("{id} {p} must fail, but the result is {v}"),
        Err(e) => e,
    };
    let after = (s.past.len(), s.dirty, s.doc.has_selection, s.doc.selection.data.clone(), s.alpha_channels.len());
    assert!(before == after, "{id} changed the session");
    assert!(pixels.iter().zip(&s.doc.layers).all(|(a, b)| *a == b.pixels.data), "{id} changed pixels");
    error
}

fn area(v: &Value) -> f64 {
    v["area"].as_f64().unwrap_or(f64::NAN)
}

#[test]
fn shapes_combine_in_four_ways() {
    let mut s = session(100, 80);
    let v = run(&mut s, "select.rect", json!({"x": 10, "y": 10, "w": 40, "h": 40}));
    assert_eq!((area(&v), v["selected"].as_u64()), (1600.0, Some(1600)));
    assert_eq!(v["bounds"], json!({"x": 10, "y": 10, "w": 40, "h": 40}));
    let second = |mode: &str| json!({"x": 30, "y": 30, "w": 40, "h": 40, "mode": mode});
    for (mode, want) in [("add", 2800.0), ("subtract", 1200.0), ("intersect", 400.0), ("new", 1600.0)] {
        let v = run(&mut s, "select.rect", second(mode));
        assert_eq!(area(&v), want, "{mode}");
        assert!(s.undo());
        assert_eq!(s.doc.selection.count_selected(), 1600);
    }
    assert!(fails(&mut s, "select.rect", second("xor")).contains("intersect"));
    // Without a selection, "add" starts one, and the other two modes have an empty result.
    run(&mut s, "select.deselect", json!({}));
    assert_eq!(run(&mut s, "select.rect", second("subtract"))["empty"], json!(true));
    assert_eq!(run(&mut s, "select.rect", second("intersect"))["empty"], json!(true));
    assert!(!s.doc.has_selection);
    assert_eq!(area(&run(&mut s, "select.rect", second("add"))), 1600.0);
}

#[test]
fn the_default_marquee_is_half_of_the_canvas() {
    let mut s = session(101, 80);
    let v = run(&mut s, "select.rect", json!({}));
    assert_eq!(v["bounds"], json!({"x": 0, "y": 0, "w": 50, "h": 40}));
    let v = run(&mut s, "select.ellipse", json!({}));
    assert!((area(&v) - std::f64::consts::PI * 25.0 * 20.0).abs() < 1.0);
    // Outside of the canvas.
    let v = run(&mut s, "select.ellipse", json!({"x": 500, "y": 0, "w": 20, "h": 20}));
    assert_eq!((v["empty"].as_bool(), s.doc.has_selection), (Some(true), false));
}

#[test]
fn feather_and_hard_edges_are_options_of_a_shape() {
    let mut s = session(120, 120);
    let shape = |extra: Value| {
        let mut v = json!({"x": 30, "y": 30, "w": 60, "h": 60});
        v.as_object_mut().zip(extra.as_object()).map(|(a, b)| a.extend(b.clone()));
        v
    };
    run(&mut s, "select.ellipse", shape(json!({"antiAlias": false})));
    assert!(s.doc.selection.data.iter().all(|&v| v == 0 || v == 255));
    let v = run(&mut s, "select.ellipse", shape(json!({"feather": 6})));
    assert!((area(&v) - std::f64::consts::PI * 900.0).abs() < 6.0, "a blur keeps the area: {}", area(&v));
    assert!((s.doc.selection.get(60, 30) as i32 - 128).abs() < 16);
    assert!(fails(&mut s, "select.ellipse", shape(json!({"feather": -1}))).contains("feather"));
}

#[test]
fn a_row_and_a_column_are_one_pixel_wide() {
    let mut s = session(50, 30);
    let v = run(&mut s, "select.singleRow", json!({"y": 29}));
    assert_eq!(v["bounds"], json!({"x": 0, "y": 29, "w": 50, "h": 1}));
    let v = run(&mut s, "select.singleColumn", json!({"x": 7, "mode": "add"}));
    assert_eq!(v["selected"], json!(50 + 30 - 1));
    assert!(fails(&mut s, "select.singleRow", json!({"y": 30})).contains("29"));
}

#[test]
fn a_lasso_selects_the_inside_of_the_line() {
    let mut s = session(100, 100);
    // A star with five points, drawn with one line. The center is inside two times.
    let star: Vec<[f32; 2]> = (0..5)
        .map(|i| {
            let a = (i * 2) as f32 * std::f32::consts::TAU / 5.0 - std::f32::consts::FRAC_PI_2;
            [50.0 + 40.0 * a.cos(), 50.0 + 40.0 * a.sin()]
        })
        .collect();
    let all = area(&run(&mut s, "select.lasso", json!({"points": star})));
    assert_eq!(s.doc.selection.get(50, 50), 255);
    let hole = area(&run(&mut s, "select.polygonalLasso", json!({"points": star, "fillRule": "evenOdd"})));
    assert_eq!(s.doc.selection.get(50, 50), 0);
    // The inner pentagon has the circumradius r / phi².
    let r = 40.0 / ((1.0 + 5f64.sqrt()) / 2.0).powi(2);
    let pentagon = 2.5 * r * r * (std::f64::consts::TAU / 5.0).sin();
    assert!((all - hole - pentagon).abs() < 1.5, "{all} - {hole} and {pentagon}");
    assert!(fails(&mut s, "select.lasso", json!({})).contains("points"));
    assert!(fails(&mut s, "select.lasso", json!({"points": [[1, 1], [2, 2]]})).contains("3 points"));
}

#[test]
fn inverse_reselect_and_deselect() {
    let mut s = session(20, 10);
    assert!(fails(&mut s, "select.reselect", json!({})).contains("no earlier"));
    // Without a selection, "Inverse" selects all pixels, as the base command did.
    assert_eq!(run(&mut s, "select.inverse", json!({}))["selected"], json!(200));
    assert_eq!(run(&mut s, "select.inverse", json!({}))["empty"], json!(true));
    assert!(!s.doc.has_selection);
    run(&mut s, "select.rect", json!({"x": 2, "y": 2, "w": 5, "h": 4}));
    assert_eq!(run(&mut s, "select.inverse", json!({}))["selected"], json!(180));
    let v = run(&mut s, "select.deselect", json!({}));
    assert_eq!((v["hasSelection"].as_bool(), s.doc.has_selection), (Some(false), false));
    let steps = s.past.len();
    run(&mut s, "select.deselect", json!({}));
    assert_eq!(s.past.len(), steps, "a second deselect changes nothing");
    assert_eq!(run(&mut s, "select.reselect", json!({}))["selected"], json!(180));
    assert!(fails(&mut s, "select.reselect", json!({})).contains("There is a selection"));
}

#[test]
fn modify_commands_need_a_selection() {
    let mut s = session(60, 60);
    for id in ["expand", "contract", "feather", "smooth", "border"] {
        assert!(fails(&mut s, &format!("select.modify.{id}"), json!({})).contains("no selection"));
    }
    assert!(fails(&mut s, "select.move", json!({"dx": 3})).contains("no selection"));
    assert!(fails(&mut s, "select.transformSelection", json!({"rotate": 3})).contains("no selection"));
}

#[test]
fn modify_commands_have_known_areas() {
    let mut s = session(200, 200);
    let pi = std::f64::consts::PI;
    let circle = json!({"x": 60, "y": 60, "w": 80, "h": 80});
    for (id, p, want) in [
        ("select.modify.expand", json!({"radius": 10}), pi * 2500.0),
        ("select.modify.contract", json!({"radius": 10}), pi * 900.0),
        ("select.modify.border", json!({"width": 10}), pi * (45.0 * 45.0 - 35.0 * 35.0)),
        ("select.modify.feather", json!({"radius": 4}), pi * 1600.0),
        ("select.modify.smooth", json!({"radius": 4}), pi * 1600.0),
    ] {
        run(&mut s, "select.ellipse", circle.clone());
        let got = area(&run(&mut s, id, p));
        assert!((got - want).abs() / want < 0.01, "{id}: {got} and {want}");
        assert!(s.undo());
        assert!((s.doc.selection.data.iter().map(|&v| v as f64).sum::<f64>() / 255.0 - pi * 1600.0).abs() < 1.0);
    }
    run(&mut s, "select.ellipse", circle);
    let v = run(&mut s, "select.modify.contract", json!({"radius": 60}));
    assert_eq!((v["empty"].as_bool(), s.doc.has_selection), (Some(true), false));
    assert!(fails(&mut s, "select.modify.expand", json!({"radius": 4000})).contains("radius"));
}

#[test]
fn move_and_transform_change_only_the_selection() {
    let mut s = session(100, 100);
    let pixels = s.doc.layers[0].pixels.data.clone();
    run(&mut s, "select.rect", json!({"x": 10, "y": 20, "w": 30, "h": 10}));
    let v = run(&mut s, "select.move", json!({"dx": 5, "dy": -4}));
    assert_eq!(v["bounds"], json!({"x": 15, "y": 16, "w": 30, "h": 10}));
    let v = run(&mut s, "select.transformSelection", json!({"rotate": 90}));
    assert_eq!(v["bounds"], json!({"x": 25, "y": 6, "w": 10, "h": 30}));
    let v = run(&mut s, "select.transformSelection", json!({"matrix": [2, 0, 0, 1, 0, 0]}));
    assert_eq!(v["bounds"]["y"], json!(6));
    assert!((area(&v) - 600.0).abs() < 1.0);
    let v = run(&mut s, "select.move", json!({"dx": 5000}));
    assert_eq!(v["empty"], json!(true));
    assert_eq!(s.doc.layers[0].pixels.data, pixels);
}

#[test]
fn a_document_of_one_pixel_works() {
    let mut s = session(1, 1);
    for (id, p) in [
        ("select.all", json!({})),
        ("select.rect", json!({})),
        ("select.ellipse", json!({})),
        ("select.singleRow", json!({})),
        ("select.singleColumn", json!({})),
        ("select.modify.expand", json!({})),
        ("select.modify.contract", json!({})),
        ("select.modify.feather", json!({})),
        ("select.modify.smooth", json!({})),
        ("select.inverse", json!({})),
        ("select.inverse", json!({})),
        ("select.modify.border", json!({"applyAtCanvasBounds": true})),
        ("select.all", json!({})),
        ("select.transformSelection", json!({"rotate": 45})),
        ("select.info", json!({})),
    ] {
        let v = run(&mut s, id, p);
        assert_eq!(v["hasSelection"].as_bool(), Some(s.doc.has_selection), "{id}");
        assert_eq!(v["selected"].as_u64(), Some(s.doc.selection.count_selected()), "{id}");
    }
}

#[test]
fn a_selection_of_a_different_size_is_cut_to_the_canvas() {
    let mut s = session(30, 20);
    s.doc.has_selection = true;
    s.doc.selection = Mask8::new(50, 10, 255);
    assert_eq!(run(&mut s, "select.info", json!({}))["selected"], json!(300));
    assert_eq!(run(&mut s, "select.inverse", json!({}))["selected"], json!(300));
    assert_eq!((s.doc.selection.w, s.doc.selection.h), (30, 20));
    // A flag without selected pixels is not a selection.
    s.doc.selection = Mask8::new(1, 1, 0);
    assert_eq!(run(&mut s, "select.info", json!({}))["hasSelection"], json!(false));
}

#[test]
fn a_new_document_has_no_earlier_selection() {
    let mut s = session(30, 20);
    run(&mut s, "select.all", json!({}));
    run(&mut s, "select.deselect", json!({}));
    assert!(s.v5.select.last.is_some());
    s.replace_document(Document::new(5, 5, Rgba8::white()), "new", None);
    assert!(s.v5.select.last.is_none());
}

/// Each command accepts its own default values, and each error leaves the session unchanged.
#[test]
fn all_commands_accept_their_default_values() {
    for id in COMMANDS.iter().map(|c| c.id).chain(catalog::OVERRIDES.iter().copied()) {
        for (with_selection, size) in [(false, (40, 30)), (true, (40, 30)), (false, (1, 1)), (true, (1, 1))] {
            let mut s = session(size.0, size.1);
            if with_selection {
                run(&mut s, "select.rect", json!({"x": size.0 / 8, "y": size.1 / 8, "w": 20, "h": 10}));
            }
            let defaults: serde_json::Map<String, Value> =
                catalog::params(id).iter().map(|p| (p.key.to_string(), p.default_json())).filter(|(_, v)| !v.is_null()).collect();
            let points = json!({"points": [[0, 0], [30, 1], [9, 20]], "x": 0, "y": 0, "radius": 5});
            for p in [json!({}), Value::Object(defaults), points] {
                let steps = s.past.len();
                match s.dispatch(id, &p) {
                    Ok(v) => assert!(v.as_object().is_some_and(|o| o.len() > 1), "{id}: {v}"),
                    Err(e) => {
                        assert!(!e.is_empty() && !e.starts_with("Unknown command"), "{id}: {e}");
                        assert_eq!(s.past.len(), steps, "{id}");
                    }
                }
                assert!(!s.doc.has_selection || s.doc.selection.count_selected() > 0, "{id} left an empty selection");
            }
        }
    }
}

/// Values of a wrong type or out of range give an error and no change.
#[test]
fn wrong_parameters_are_rejected() {
    for id in COMMANDS.iter().map(|c| c.id).chain(catalog::OVERRIDES.iter().copied()) {
        for spec in catalog::params(id) {
            let mut s = session(40, 30);
            run(&mut s, "select.rect", json!({"x": 5, "y": 5, "w": 20, "h": 10}));
            use crate::studio5::params::ParamKind;
            let wrong = match spec.kind {
                ParamKind::Int { max, .. } => vec![json!("x"), json!(max as i64 + 1), json!(1.5)],
                ParamKind::Float { max, .. } => vec![json!("x"), json!(max as f64 * 2.0 + 1.0), json!([1])],
                ParamKind::Bool { .. } => vec![json!("yes"), json!(1)],
                ParamKind::Choice { .. } => vec![json!("no such option"), json!(3.5)],
                ParamKind::Color { .. } => vec![json!("#12"), json!(5)],
                ParamKind::Text { .. } | ParamKind::File { .. } => vec![json!(5)],
            };
            for w in wrong {
                let mut p = json!({"points": [[1, 1], [20, 2], [9, 20]]});
                p[spec.key] = w;
                let e = fails(&mut s, id, p.clone());
                assert!(e.contains(spec.key), "{id} {p}: {e}");
            }
        }
    }
}

/// A red disc on a blue background, both with noise. The disc has a soft edge.
fn disc(w: u32, h: u32, r: f32) -> StudioSession {
    let mut s = session(w, h);
    let noise = distance::test_noise((w * h) as usize, 11);
    for y in 0..h {
        for x in 0..w {
            let d = (x as f32 + 0.5 - w as f32 / 2.0).hypot(y as f32 + 0.5 - h as f32 / 2.0);
            let a = (r - d + 0.5).clamp(0.0, 1.0);
            let n = (noise[(y * w + x) as usize] % 13) as f32 - 6.0;
            let c = |f: f32, b: f32| (a * f + (1.0 - a) * b + n).clamp(0.0, 255.0) as u8;
            s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(c(190.0, 50.0), c(60.0, 80.0), c(50.0, 150.0), 255));
        }
    }
    s
}

#[test]
fn quick_selection_grows_to_the_edge_of_the_object() {
    let mut s = disc(240, 200, 60.0);
    let steps = s.past.len();
    let v = run(&mut s, "select.quickSelect", json!({"points": [[100, 90], [130, 105], [140, 90]], "radius": 8, "mode": "add"}));
    let want = std::f64::consts::PI * 3600.0;
    assert!((area(&v) - want).abs() / want < 0.02, "{} and {want}", area(&v));
    assert_eq!(s.past.len(), steps + 1, "a stroke is one undo step");
    // A dab in an even area grows, but it does not cross the edge of the disc.
    let v = run(&mut s, "select.quickSelect", json!({"x": 30, "y": 100, "radius": 12, "mode": "new"}));
    assert!(area(&v) > 3.0 * std::f64::consts::PI * 144.0, "{}", area(&v));
    let inside = |x: u32, y: u32| (x as f32 + 0.5 - 120.0).hypot(y as f32 + 0.5 - 100.0) < 58.0;
    let wrong = (0..200).flat_map(|y| (0..240).map(move |x| (x, y))).filter(|&(x, y)| inside(x, y) && s.doc.selection.get(x, y) > 0).count();
    assert!(wrong < 60, "{wrong} pixels of the disc are selected");
    assert!(s.undo());
    let v = run(&mut s, "select.quickSelect", json!({"x": 120, "y": 100, "radius": 10, "mode": "subtract"}));
    assert!(area(&v) < want * 0.05, "{}", area(&v));
    // A click with a small brush selects the pixels near the pointer.
    let v = run(&mut s, "select.quickSelect", json!({"x": 30, "y": 100, "radius": 3, "mode": "new"}));
    assert!(area(&v) > 20.0 && s.doc.selection.get(30, 100) > 0, "{}", area(&v));
    assert!(fails(&mut s, "select.quickSelect", json!({"x": 3})).contains("`points` or `x` and `y`"));
    assert!(fails(&mut s, "select.quickSelect", json!({"x": 3, "y": 3, "mode": "intersect"})).contains("new, add and subtract"));
}

#[test]
fn a_quick_selection_stroke_has_steps() {
    let mut s = disc(160, 120, 40.0);
    assert!(quick::extend(&mut s, &[(1.0, 1.0)], 4.0).is_err());
    assert!(quick::finish(&mut s).is_err());
    assert!(quick::begin(&mut s, quick::Options { mode: Combine::Subtract, ..Default::default() }).is_err());
    quick::begin(&mut s, quick::Options::default()).expect("the stroke starts");
    let a = quick::extend(&mut s, &[(80.0, 60.0)], 5.0).expect("a step").area();
    let b = quick::extend(&mut s, &[(f32::NAN, 60.0), (95.0, 60.0)], 5.0).expect("a step").area();
    assert!(a > 0.0 && b >= a * 0.9 && s.doc.has_selection);
    quick::finish(&mut s).expect("the stroke ends");
    assert!(s.v5.select.stroke.is_none() && s.undo() && !s.doc.has_selection);
}

#[test]
fn channels_save_load_and_combine_selections() {
    let mut s = session(40, 30);
    assert!(fails(&mut s, "select.saveSelection", json!({})).contains("no selection"));
    assert!(fails(&mut s, "select.loadSelection", json!({})).contains("no saved channel"));
    run(&mut s, "select.rect", json!({"x": 0, "y": 0, "w": 20, "h": 10}));
    assert_eq!(run(&mut s, "select.saveSelection", json!({"name": "Größe"}))["selected"], json!(200));
    run(&mut s, "select.rect", json!({"x": 10, "y": 0, "w": 20, "h": 10}));
    for (op, want) in [("add", 300), ("subtract", 100), ("replace", 200), ("intersect", 200)] {
        let v = run(&mut s, "select.saveSelection", json!({"channel": "Größe", "operation": op}));
        assert_eq!(v["selected"], json!(want), "{op}");
    }
    assert!(fails(&mut s, "select.saveSelection", json!({"name": "Größe"})).contains("Größe"));
    let v = run(&mut s, "select.loadSelection", json!({"channel": 0, "invert": true}));
    assert_eq!(v["selected"], json!(1000));
    run(&mut s, "channels.duplicate", json!({"channel": 0, "name": "B", "invert": true}));
    run(&mut s, "channels.rename", json!({"channel": "B", "name": "C"}));
    run(&mut s, "channels.invert", json!({"channel": "C"}));
    assert_eq!(s.alpha_channels[0].mask.data, s.alpha_channels[1].mask.data);
    assert_eq!(run(&mut s, "channels.delete", json!({"channel": "Größe"}))["count"], json!(1));
    assert_eq!(s.alpha_channels[0].name, "C");
    // The parameters of the two base commands.
    run(&mut s, "select.saveToAlpha", json!({"name": "Edge"}));
    assert_eq!(run(&mut s, "select.loadFromAlpha", json!({"index": 1}))["name"], json!("Edge"));
}

#[test]
fn spot_channels_have_an_ink() {
    let mut s = session(8, 4);
    run(&mut s, "select.rect", json!({"x": 0, "y": 0, "w": 4, "h": 4}));
    let v = run(&mut s, "channels.newSpot", json!({"name": "Gold", "color": "#ff8000", "solidity": 0}));
    assert_eq!(v["spot"], json!({"color": [255, 128, 0], "solidity": 0}));
    s.doc.layers[0].pixels = Surface::new(8, 4, Rgba8::new(100, 100, 100, 255));
    let mut img = s.composite_output();
    channels::draw_spots(&s, &mut img);
    let at = |img: &Surface, x| (img.get_pixel(x, 0).r, img.get_pixel(x, 0).g, img.get_pixel(x, 0).b);
    assert_eq!((at(&img, 0), at(&img, 5)), ((100, 50, 0), (100, 100, 100)), "a transparent ink multiplies");
    run(&mut s, "channels.spotOptions", json!({"channel": "Gold", "solidity": 100}));
    channels::draw_spots(&s, &mut img);
    assert_eq!(at(&img, 0), (255, 128, 0), "a solid ink covers");
    // The project file keeps the solidity.
    let mut state = State::default();
    state.load_chunks(&s.v5.select.save_chunks()).expect("valid chunks");
    assert_eq!(state.spots.get("Gold"), Some(&100));
    assert!(state.load_chunks(&[Chunk::new("select.spots", b"{\"a\":".to_vec())]).is_err());
}

#[test]
fn split_and_merge_give_the_same_image() {
    let mut s = disc(30, 20, 8.0);
    let old = s.doc.layers[0].pixels.data.clone();
    run(&mut s, "channels.split", json!({"to": "channels"}));
    let v = run(&mut s, "channels.merge", json!({}));
    let i = s.doc.find_layer_index(v["layerId"].as_u64().unwrap_or(0) as u32).expect("a new layer");
    assert_eq!(s.doc.layers[i].pixels.data, old);
    assert_eq!(s.active_layer_idx(), i);
    let v = run(&mut s, "channels.split", json!({"source": 0}));
    assert_eq!(v["layerIds"].as_array().map(Vec::len), Some(3));
    assert!(s.undo() && s.undo());
    assert_eq!(s.doc.layers.len(), 1);
    assert!(fails(&mut s, "channels.merge", json!({"green": "no layer"})).contains("green"));
}

#[test]
fn apply_image_and_calculations_have_known_values() {
    let gray = |s: &mut StudioSession, v: u8| s.doc.layers[0].pixels = Surface::new(4, 2, Rgba8::new(v, v, v, 255));
    let mut s = session(4, 2);
    let pixel = |s: &StudioSession| s.doc.layers[0].pixels.get_pixel(1, 1).g;
    for (p, want) in [
        (json!({"blendMode": "multiply"}), 57),
        (json!({"blendMode": "linearDodge"}), 240),
        (json!({"blendMode": "linearDodge", "scale": 2, "offset": 10}), 130),
        (json!({"blendMode": "subtract", "scale": 1, "offset": 128}), 128),
        (json!({"blendMode": "normal", "invert": true}), 135),
        (json!({"blendMode": "normal", "invert": true, "opacity": 0}), 120),
        (json!({"blendMode": "screen", "channel": "luminosity"}), 184),
    ] {
        gray(&mut s, 120);
        run(&mut s, "image.applyImage", p.clone());
        assert!((pixel(&s) as i32 - want).abs() <= 1, "{p}: {} and {want}", pixel(&s));
        assert!(s.undo());
    }
    gray(&mut s, 120);
    run(&mut s, "select.rect", json!({"x": 0, "y": 0, "w": 2, "h": 2}));
    let v = run(&mut s, "image.calculations", json!({"channel1": "red", "channel2": "selection", "blendMode": "multiply", "name": "Product"}));
    assert_eq!((v["name"].as_str(), v["selected"].as_u64()), (Some("Product"), Some(4)));
    assert_eq!(s.alpha_channels[0].mask.data[..4], [120, 120, 0, 0]);
    let v = run(
        &mut s,
        "image.calculations",
        json!({"channel1": "Product", "channel2": "Product", "invert1": true, "result": "selection", "blendMode": "normal"}),
    );
    assert_eq!(v["selected"], json!(8));
    assert_eq!(s.doc.selection.data[..4], [135, 135, 255, 255]);
    // The mask limits the effect to the two left columns.
    run(
        &mut s,
        "image.calculations",
        json!({"channel1": "red", "channel2": "red", "invert1": true, "blendMode": "normal", "maskChannel": "Product", "maskInvert": true, "name": "M"}),
    );
    assert_eq!(s.alpha_channels[1].mask.data[3], 135);
    assert!(fails(&mut s, "image.calculations", json!({"channel2": "nothing"})).contains("channel2"));
}

#[test]
fn selections_from_layers_paths_and_tones() {
    let mut s = session(20, 10);
    run(&mut s, "select.rect", json!({"x": 2, "y": 2, "w": 6, "h": 5}));
    s.foreground = Rgba8::black();
    run(&mut s, "edit.fill", json!({}));
    let v = run(&mut s, "select.luminosity", json!({"tones": "darks", "level": 3}));
    assert_eq!(v["selected"], json!(30));
    assert_eq!(run(&mut s, "select.luminosity", json!({"tones": "lights"}))["selected"], json!(170));
    assert_eq!(run(&mut s, "select.fromChannel", json!({"channel": "red", "invert": true}))["selected"], json!(30));
    assert_eq!(run(&mut s, "select.layerTransparency", json!({}))["selected"], json!(200));
    assert!(fails(&mut s, "select.layerMask", json!({})).contains("no mask"));
    s.doc.layers[0].has_mask = true;
    s.doc.layers[0].mask = Mask8::new(20, 10, 0);
    s.doc.layers[0].mask.set(3, 3, 200);
    assert_eq!(run(&mut s, "select.layerMask", json!({}))["selected"], json!(1));
    s.paths.clear();
    assert!(fails(&mut s, "select.fromPath", json!({})).contains("path"));
}

#[test]
fn fill_has_contents_modes_and_locks() {
    let mut s = session(12, 8);
    let at = |s: &StudioSession, x, y| {
        let c = s.doc.layers[0].pixels.get_pixel(x, y);
        [c.r, c.g, c.b, c.a]
    };
    (s.foreground, s.background) = (Rgba8::new(10, 20, 30, 255), Rgba8::new(200, 100, 50, 255));
    run(&mut s, "select.rect", json!({"x": 0, "y": 0, "w": 6, "h": 8}));
    for (p, want) in [
        (json!({}), [10, 20, 30]),
        (json!({"contents": "background"}), [200, 100, 50]),
        (json!({"contents": "color", "color": "#010203"}), [1, 2, 3]),
        (json!({"contents": "black"}), [0; 3]),
        (json!({"contents": "gray50"}), [128; 3]),
        (json!({"contents": "white"}), [255; 3]),
        (json!({"contents": "gray50", "blendMode": "multiply"}), [128; 3]),
        (json!({"contents": "black", "opacity": 50}), [127; 3]),
        (json!({"contents": "history"}), [255; 3]),
    ] {
        let v = run(&mut s, "edit.fill", p.clone());
        assert_eq!(v["pixels"], json!(48));
        let got = at(&s, 2, 2);
        assert!((0..3).all(|k| got[k].abs_diff(want[k]) <= 1), "{p}: {got:?}");
        assert_eq!(at(&s, 8, 2), [255; 4], "outside of the selection");
        assert!(s.undo());
        assert_eq!(at(&s, 2, 2), [255; 4]);
    }
    let pixels = [[255u8, 0, 0, 255], [0, 0, 255, 255]].concat();
    s.patterns = vec![crate::formats_pro::PatternPreset { name: "Müster".into(), w: 2, h: 1, pixels }];
    run(&mut s, "edit.fill", json!({"contents": "pattern", "pattern": "Müster", "patternX": 1}));
    assert_eq!((at(&s, 0, 0), at(&s, 1, 0)), ([0, 0, 255, 255], [255, 0, 0, 255]));
    // Transparent pixels stay transparent with the option or with the lock of the layer.
    s.doc.layers[0].pixels = Surface::blank(12, 8);
    s.doc.layers[0].pixels.set_pixel(1, 1, Rgba8::new(9, 9, 9, 100));
    run(&mut s, "edit.fill", json!({"contents": "white", "preserveTransparency": true}));
    assert_eq!((at(&s, 1, 1), at(&s, 0, 0)), ([255, 255, 255, 100], [0; 4]));
    s.doc.layers[0].flags.locked_all = true;
    assert!(fails(&mut s, "edit.fill", json!({})).contains("locked"));
    assert!(fails(&mut s, "edit.stroke", json!({})).contains("locked"));
}

#[test]
fn a_fill_makes_a_small_layer_larger() {
    let mut s = session(20, 20);
    let l = &mut s.doc.layers[0];
    l.pixels = Surface::new(4, 4, Rgba8::new(1, 2, 3, 255));
    (l.offset_x, l.offset_y) = (10, 10);
    run(&mut s, "select.rect", json!({"x": 2, "y": 3, "w": 5, "h": 5}));
    run(&mut s, "edit.fill", json!({"contents": "white"}));
    let l = &s.doc.layers[0];
    assert_eq!((l.offset_x, l.offset_y, l.pixels.w, l.pixels.h), (2, 3, 12, 11));
    assert_eq!((l.pixels.get_pixel(0, 0).r, l.pixels.get_pixel(8, 7).r, l.pixels.get_pixel(6, 0).a), (255, 1, 0));
}

#[test]
fn a_stroke_has_the_area_of_its_band() {
    let pi = std::f64::consts::PI;
    for (position, inner, outer) in [("inside", 24.0, 30.0), ("center", 27.0, 33.0), ("outside", 30.0, 36.0)] {
        let mut s = session(100, 100);
        s.doc.layers[0].pixels = Surface::blank(100, 100);
        run(&mut s, "select.ellipse", json!({"x": 20, "y": 20, "w": 60, "h": 60}));
        run(&mut s, "edit.stroke", json!({"width": 6, "position": position, "color": "#ff0000"}));
        let got: f64 = s.doc.layers[0].pixels.data.chunks_exact(4).map(|p| p[3] as f64 / 255.0).sum();
        let want = pi * (outer * outer - inner * inner);
        assert!((got - want).abs() / want < 0.01, "{position}: {got} and {want}");
    }
    // A stroke at the side of the canvas is visible.
    let mut s = session(20, 20);
    run(&mut s, "select.all", json!({}));
    run(&mut s, "edit.stroke", json!({"width": 2, "position": "inside", "color": "#000000"}));
    assert_eq!((s.doc.layers[0].pixels.get_pixel(0, 9).r, s.doc.layers[0].pixels.get_pixel(3, 9).r), (0, 255));
}

#[test]
fn select_and_mask_has_five_outputs() {
    let rough = json!({"x": 45, "y": 25, "w": 110, "h": 110});
    let p = |output: &str| json!({"radius": 9, "output": output, "decontaminate": true});
    let want = std::f64::consts::PI * 2500.0;
    let mut s = disc(200, 160, 50.0);
    let mut area_of = |output: &str, check: &dyn Fn(&StudioSession, &Value) -> f64| {
        let steps = s.past.len();
        run(&mut s, "select.ellipse", rough.clone());
        let v = run(&mut s, "select.selectAndMask", p(output));
        let got = check(&s, &v);
        assert!((got - want).abs() / want < 0.02, "{output}: {got} and {want}");
        while s.past.len() > steps {
            s.undo();
        }
        assert_eq!(s.doc.layers.len(), 1);
    };
    let sum = |d: &mut dyn Iterator<Item = u8>| d.map(|v| v as f64 / 255.0).sum::<f64>();
    area_of("selection", &|_, v| area(v));
    area_of("layerMask", &|s, _| {
        assert!(s.doc.layers[0].has_mask && !s.doc.has_selection);
        sum(&mut s.doc.layers[0].mask.data.iter().copied())
    });
    area_of("newLayer", &|s, _| sum(&mut s.doc.layers[1].pixels.data.chunks_exact(4).map(|c| c[3])));
    area_of("newLayerWithMask", &|s, _| {
        assert!(!s.doc.layers[0].flags.visible && s.doc.layers[1].has_mask);
        sum(&mut s.doc.layers[1].mask.data.iter().copied())
    });
    area_of("newDocument", &|_, v| {
        let path = v["path"].as_str().expect("a path");
        let img = image::open(path).expect("a PNG file").to_rgba8();
        std::fs::remove_file(path).expect("the file exists");
        // The edge has the color of the disc and not of the background.
        assert!(img.pixels().filter(|p| p[3] > 40 && p[3] < 200).all(|p| p[0] > p[2]), "the edge is clean");
        sum(&mut img.pixels().map(|p| p[3]))
    });
}

#[test]
fn select_and_mask_adjusts_the_edge() {
    let mut s = disc(200, 160, 50.0);
    let start = json!({"x": 50, "y": 30, "w": 100, "h": 100});
    let mut result = |p: Value| {
        run(&mut s, "select.ellipse", start.clone());
        let a = area(&run(&mut s, "select.selectAndMask", p));
        (a, s.doc.selection.clone_mask())
    };
    let partial = |m: &Mask8| m.data.iter().filter(|&&v| v > 0 && v < 255).count();
    let (plain, m) = result(json!({}));
    let soft = partial(&m);
    let (_, m) = result(json!({"feather": 4}));
    assert!(partial(&m) > soft * 4);
    let (_, m) = result(json!({"feather": 4, "contrast": 100}));
    assert!(partial(&m) < soft);
    let want = |r: f64| std::f64::consts::PI * r * r;
    assert!((result(json!({"shiftEdge": 50})).0 / want(55.0) - 1.0).abs() < 0.01);
    assert!((result(json!({"shiftEdge": -50})).0 / want(45.0) - 1.0).abs() < 0.01);
    assert!((result(json!({"smooth": 30})).0 / plain - 1.0).abs() < 0.01);
    // A smart radius is thin at a sharp edge.
    let img = sources::image(&disc(200, 160, 50.0), true).expect("an image");
    let rough = shapes::ellipse(200, 160, shapes::Frame { x0: 50.0, y0: 30.0, x1: 150.0, y1: 130.0 });
    let count = |smart: bool, strokes: Value| {
        let v = json!({"radius": 20, "smartRadius": smart, "strokes": strokes});
        let o = refine::Options::from_params(&Params(&v)).expect("valid options");
        refine::band(&img, &rough, &o).iter().filter(|&&v| v == matting::UNKNOWN).count()
    };
    let wide = count(false, json!([]));
    assert!(count(true, json!([])) < wide / 3);
    assert!(count(false, json!([{"mode": "refine", "radius": 10, "points": [[20, 20]]}])) > wide + 290);
    assert!(count(false, json!([{"mode": "restore", "radius": 10, "points": [[100, 30]]}])) < wide - 290);
    assert!(fails(&mut s, "select.selectAndMask", json!({"strokes": [{"mode": "draw"}]})).contains("stroke 0"));
}

#[test]
fn the_object_hook_uses_the_function_of_the_other_area() {
    let mut s = session(20, 20);
    // The other area can set its function first, so the test accepts both cases.
    if set_object_selector(|img, (x, y, w, h)| {
        Ok(shapes::rectangle(img.w, img.h, shapes::Frame { x0: x as f64, y0: y as f64, x1: (x + w) as f64, y1: (y + h) as f64 }))
    }) {
        let v = select_object(&mut s, (5, 6, 90, 4), Combine::New, true).expect("a selection");
        assert_eq!(v["bounds"], json!({"x": 5, "y": 6, "w": 15, "h": 4}));
    }
    assert!(select_object(&mut s, (50, 0, 3, 3), Combine::New, true).is_err());
}

/// Prints the time of the operations. Run it with
/// `cargo test --release --lib studio5::select::tests::times -- --ignored --nocapture`.
#[test]
#[ignore = "measures time in a release build"]
fn times_at_1920_x_1080() {
    let time = |name: &str, f: &mut dyn FnMut()| {
        let mut all: Vec<f64> = (0..5)
            .map(|_| {
                let t = std::time::Instant::now();
                f();
                t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        all.sort_by(f64::total_cmp);
        println!("{name}: median {:.1} ms, longest {:.1} ms", all[2], all[4]);
    };
    let mut s = disc(1920, 1080, 400.0);
    let img = Arc::new(sources::image(&s, true).expect("an image"));
    let frame = shapes::Frame { x0: 500.0, y0: 100.0, x1: 1400.0, y1: 1000.0 };
    let m = shapes::ellipse(1920, 1080, frame);
    time("outline of an ellipse", &mut || drop(contour::outline(&m)));
    let noise = distance::test_noise(200, 4);
    let blobs = noise.iter().fold(Mask8::new(1920, 1080, 0), |m, n| {
        let (x, y) = ((n % 1800) as f64, (n / 1800 % 1000) as f64);
        mask::combine(&m, &shapes::ellipse(1920, 1080, shapes::Frame { x0: x, y0: y, x1: x + 90.0, y1: y + 70.0 }), Combine::Add)
    });
    time("outline of 200 ellipses", &mut || drop(contour::outline(&blobs)));
    time("overlay pixels", &mut || drop(contour::overlay_pixels(&m, Rgba8::new(255, 0, 0, 128), contour::Cover::Masked)));
    time("expand by 20", &mut || drop(morph::expand(&m, 20.0)));
    time("smooth with radius 5", &mut || drop(morph::smooth(&m, 5.0, false)));
    time("feather with radius 20", &mut || drop(morph::feather(&m, 20.0, false)));
    let o = wand::Wand { tolerance: 28, contiguous: true, anti_alias: true, sample_size: 1 };
    time("magic wand", &mut || drop(wand::magic_wand(&img, 960, 540, o)));
    time("quick selection: regions of the image", &mut || drop(regions::RegionMap::new(img.clone())));
    let mut steps = Vec::new();
    quick::begin(&mut s, quick::Options::default()).expect("a stroke");
    for i in 0..30 {
        let t = std::time::Instant::now();
        let x = 700.0 + 18.0 * i as f32;
        quick::extend(&mut s, &[(x, 540.0 + 6.0 * (i % 7) as f32)], 25.0).expect("a step");
        steps.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let t = std::time::Instant::now();
    quick::finish(&mut s).expect("the end");
    let end = t.elapsed().as_secs_f64() * 1000.0;
    steps.sort_by(f64::total_cmp);
    println!("quick selection: median step {:.1} ms, longest step {:.1} ms, end {end:.1} ms", steps[15], steps[29]);
    let p = json!({"radius": 10});
    let options = refine::Options::from_params(&Params(&p)).expect("options");
    time("select and mask with radius 10", &mut || drop(refine::refine(&img, &m, &options)));
    time("decontaminate colors", &mut || drop(refine::decontaminate(&img, &m, 1.0)));
    time("focus area", &mut || drop(detect::focus_area(&img, None, None, true)));
    time("sky", &mut || drop(detect::sky(&img, true)));
    time("live wire: map of the edges", &mut || drop(livewire::EdgeMap::new(&img)));
    for (id, p) in [
        ("select.colorRange", json!({"color": "#be3c32"})),
        ("select.magneticLasso", json!({"points": [[600, 300], [1200, 300], [1300, 800], [600, 800]]})),
        ("edit.fill", json!({"contents": "gray50", "blendMode": "multiply"})),
        ("edit.stroke", json!({"width": 10})),
        ("image.applyImage", json!({})),
        ("image.calculations", json!({"result": "selection"})),
    ] {
        time(id, &mut || drop(run(&mut s, id, p.clone())));
    }
}
