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
        for with_selection in [false, true] {
            let mut s = session(40, 30);
            if with_selection {
                run(&mut s, "select.rect", json!({"x": 5, "y": 5, "w": 20, "h": 10}));
            }
            let defaults: serde_json::Map<String, Value> = catalog::params(id)
                .iter()
                .map(|p| (p.key.to_string(), p.default_json()))
                .filter(|(_, v)| !v.is_null())
                .collect();
            for p in [json!({}), Value::Object(defaults)] {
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
