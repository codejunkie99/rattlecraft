//! Tests of the commands, the session state and SVG files.

use serde_json::{Value, json};

use super::geom::{Matrix, pt};
use super::layer::{Gradient, Paint, ShapeLayer, ShapeStroke};
use super::path::Path;
use super::shapes::Shape;
use super::stroke::StrokeStyle;
use super::{add_shape_layer, commands, is_shape_layer, refresh, svg, transform_all};
use crate::pro_tools::{BezierNode, VectorPath};
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::{LayerKind, ShapeKind};
use crate::session::StudioSession;
use crate::studio5::AreaState;
use crate::studio5::compositor::composite_doc;

fn session() -> StudioSession {
    StudioSession::new_blank("test", 120, 90, Rgba8::white())
}

fn run(s: &mut StudioSession, id: &str, p: Value) -> Value {
    commands::dispatch(s, id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// The largest difference of a channel, with colors weighted by alpha, and the mean difference.
fn difference(a: &StudioSession, b: &StudioSession) -> (f64, f64) {
    let (x, y) = (composite_doc(a, &a.doc), composite_doc(b, &b.doc));
    assert_eq!((x.w, x.h), (y.w, y.h));
    let (mut most, mut sum) = (0.0f64, 0.0);
    for (p, q) in x.data.chunks_exact(4).zip(y.data.chunks_exact(4)) {
        for i in 0..4 {
            let v = |c: &[u8]| if i == 3 { c[3] as f64 } else { c[i] as f64 * c[3] as f64 / 255.0 };
            let d = (v(p) - v(q)).abs();
            most = most.max(d);
            sum += d;
        }
    }
    (most, sum / x.data.len() as f64)
}

#[test]
fn every_command_has_parameters_and_a_handler() {
    for c in commands::COMMANDS {
        let mut s = session();
        if let Err(e) = commands::dispatch(&mut s, c.id, &json!({})) {
            assert!(!e.contains("Unknown command"), "{}: {e}", c.id);
        }
    }
    for id in commands::OVERRIDES {
        let mut s = session();
        if let Err(e) = commands::dispatch(&mut s, id, &json!({})) {
            assert!(!e.contains("Unknown command"), "{id}: {e}");
        }
    }
}

#[test]
fn paths_of_the_old_pen_tool_work() {
    let mut s = session();
    let node = |x: f32, y: f32| BezierNode { x, y, in_dx: 0.0, in_dy: 0.0, out_dx: 0.0, out_dy: 0.0 };
    s.paths.push(VectorPath {
        name: "Été <1>".into(),
        nodes: vec![node(10.0, 10.0), node(60.0, 10.0), node(60.0, 50.0), node(10.0, 50.0)],
        closed: true,
    });
    s.active_path_idx = 0;
    run(&mut s, "paths.makeSelection", json!({}));
    assert!(s.doc.has_selection);
    let area: u64 = s.doc.selection.data.iter().map(|v| *v as u64).sum();
    assert_eq!(area, 50 * 40 * 255);
    let list = run(&mut s, "paths.list", json!({}));
    assert_eq!(list["paths"][0]["name"], "Été <1>");
    // A path with two parts keeps both parts when the pen tool moves a point of the first part.
    run(&mut s, "paths.set", json!({"d": "M0 0H20V20H0Z M40 40H60V60H40Z"}));
    let i = s.active_path_idx;
    s.paths[i].nodes[0].x = -5.0;
    run(&mut s, "paths.list", json!({}));
    let path = &s.v5.vector.paths[i].path;
    assert_eq!((path.subpaths.len(), path.subpaths[0].anchors[0].p), (2, pt(-5.0, 0.0)));
}

#[test]
fn errors_change_nothing() {
    let cases = [
        ("paths.rename", json!({})),
        ("paths.set", json!({"d": "hello"})),
        ("paths.simplify", json!({"tolerance": -1})),
        ("paths.boolean", json!({"op": "melt"})),
        ("paths.addPoint", json!({"x": 1})),
        ("paths.transform", json!({"matrix": [0, 0, 0, 0, 0, 0]})),
        ("layer.vectorMask.properties", json!({"density": 50})),
        ("layer.shape.update", json!({"w": 10})),
        ("layer.shape.custom", json!({"name": "No such shape"})),
        ("layer.shape.rectangle", json!({"w": "wide"})),
        ("layer.shape.setFill", json!({"color": "#12"})),
        ("layer.shape.combine", json!({"op": "unite", "layers": [99, 98]})),
        ("file.placeSvg", json!({})),
        ("file.placeSvg", json!({"path": "missing.svg"})),
    ];
    for (id, p) in cases {
        let mut s = session();
        s.dirty = false;
        let before = (s.doc.layers.len(), s.past.len(), composite_doc(&s, &s.doc).data);
        assert!(commands::dispatch(&mut s, id, &p).is_err(), "{id} {p}");
        assert_eq!((s.doc.layers.len(), s.past.len(), composite_doc(&s, &s.doc).data), before, "{id} {p}");
        assert!(!s.dirty, "{id} {p}");
    }
}

#[test]
fn shapes_stay_editable() {
    let mut s = session();
    let r = run(&mut s, "layer.shape.rectangle", json!({"x": 10, "y": 10, "w": 40, "h": 30, "color": "#ff0000"}));
    let id = r["layerId"].as_u64().unwrap() as u32;
    assert!(is_shape_layer(&s, id));
    let red = |s: &StudioSession| composite_doc(s, &s.doc).data.chunks_exact(4).filter(|p| p[..3] == [255, 0, 0]).count();
    assert_eq!(red(&s), 1200);
    run(&mut s, "layer.shape.update", json!({"w": 60}));
    assert_eq!(red(&s), 1800);
    // The move tool changes only the offset of the layer.
    let i = s.active_layer_idx();
    s.doc.layers[i].offset_x += 5;
    run(&mut s, "layer.shape.update", json!({"h": 10}));
    assert_eq!(red(&s), 600);
    let Shape::Rectangle { x, w, h, .. } = s.v5.vector.shapes[&id].items[0].shape else { panic!("not a rectangle") };
    assert_eq!((x, w, h), (15.0, 60.0, 10.0));
    transform_all(&mut s, Matrix::scale(1.0, 2.0)).unwrap();
    assert_eq!(red(&s), 1200);
    let i = s.doc.find_layer_index(id).unwrap();
    s.doc.layers.remove(i);
    s.doc.active_layer = 0;
    refresh(&mut s);
    assert!(!is_shape_layer(&s, id));
}

#[test]
fn state_survives_a_project_file() {
    let mut s = session();
    run(
        &mut s,
        "layer.shape.star",
        json!({"cx": 50, "cy": 40, "radius": 30, "gradient": {"type": "radial", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}}),
    );
    run(&mut s, "layer.vectorMask.hideAll", json!({}));
    run(&mut s, "paths.new", json!({"name": "日本", "d": "M1 2C3 4 5 6 7 8"}));
    let chunks = s.v5.vector.save_chunks();
    let mut back = super::State::default();
    back.load_chunks(&chunks).unwrap();
    assert_eq!(back, s.v5.vector);
    for i in (0..chunks[0].data.len()).step_by(7) {
        let mut c = chunks.clone();
        c[0].data.truncate(i);
        assert!(super::State::default().load_chunks(&c).is_err());
    }
}

#[test]
fn masks_and_selections() {
    let mut s = session();
    run(&mut s, "paths.new", json!({"d": "M10 10H50V40H10Z"}));
    run(&mut s, "layer.vectorMask.fromPath", json!({}));
    let id = s.doc.layers[s.active_layer_idx()].id;
    let sum = |s: &StudioSession| s.vector_masks[&id].data.iter().map(|v| *v as u64).sum::<u64>();
    assert_eq!(sum(&s), 1200 * 255);
    run(&mut s, "layer.vectorMask.properties", json!({"density": 0}));
    assert_eq!(sum(&s), 120 * 90 * 255);
    run(&mut s, "layer.vectorMask.delete", json!({}));
    assert!(!s.vector_masks.contains_key(&id));
    // A selection becomes a path with the same area.
    run(&mut s, "paths.makeSelection", json!({}));
    let r = run(&mut s, "paths.makeWorkPath", json!({"tolerance": 0.5}));
    let path = s.v5.vector.paths[r["index"].as_u64().unwrap() as usize].path.clone();
    let area: f64 = path.mask(120, 90).data.iter().map(|v| *v as f64 / 255.0).sum();
    assert!((area - 1200.0).abs() < 12.0, "{area}");
}

/// A document with each part that the SVG writer supports.
fn sample() -> StudioSession {
    let mut s = StudioSession::new_blank("A & B <\"test\">", 120, 90, Rgba8::transparent());
    let gradient = |radial| {
        Paint::Gradient(Gradient {
            radial,
            stops: vec![(0.0, [255, 40, 0, 255]), (0.4, [250, 220, 30, 200]), (1.0, [0, 60, 220, 255])],
            angle: 30.0,
            ..Default::default()
        })
    };
    let stroke = |width, paint| Some(ShapeStroke { style: StrokeStyle { width, ..Default::default() }, paint });
    let shapes = [
        (
            "Back <1>",
            ShapeLayer::new(
                Shape::Rectangle { x: 5.0, y: 6.0, w: 80.0, h: 60.0, radii: [9.0; 4] },
                gradient(false),
                stroke(3.0, Paint::solid([10, 20, 30, 255])),
            ),
        ),
        ("Back <1>", ShapeLayer::new(Shape::Ellipse { x: 40.5, y: 20.25, w: 60.0, h: 50.0 }, gradient(true), None)),
        (
            "星 & \"star\"",
            ShapeLayer::new(
                Shape::Polygon { cx: 60.0, cy: 45.0, radius: 35.0, sides: 5, rotation: 12.0, ratio: 0.45, corner_radius: 3.0, smooth_indents: false },
                Paint::solid([0, 160, 90, 180]),
                stroke(2.5, gradient(false)),
            ),
        ),
        (
            "ring",
            ShapeLayer::new(
                Shape::Path { path: Path::from_svg("M80 50A20 20 0 1 1 79.9 50Z M75 50A15 15 0 1 0 75 50.1Z").unwrap() },
                Paint::solid([200, 0, 200, 255]),
                None,
            ),
        ),
    ];
    for (name, shape) in shapes {
        add_shape_layer(&mut s, name, shape).unwrap();
    }
    let n = s.doc.layers.len();
    s.doc.layers[n - 2].blend = BlendMode::Multiply;
    s.doc.layers[n - 2].opacity = 200;
    commands::dispatch(&mut s, "paths.new", &json!({"name": "clip", "d": "M60 30C90 20 110 40 100 70L50 80Z"})).unwrap();
    commands::dispatch(&mut s, "layer.vectorMask.fromPath", &json!({})).unwrap();
    s
}

#[test]
fn svg_round_trip() {
    let s = sample();
    for minify in [false, true] {
        let (text, warnings) = svg::export(&s, &svg::Options { precision: 4, minify }).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(text.contains("A &amp; B &lt;&quot;test&quot;&gt;") && !text.contains("id=\"Back <"));
        let mut back = session();
        svg::open(&mut back, "sample.svg", text.as_bytes()).unwrap().unwrap();
        assert_eq!(back.doc.layers.len(), s.doc.layers.len() - 1, "the empty background has no pixels");
        let (most, mean) = difference(&s, &back);
        println!("SVG round trip, minify {minify}: largest difference {most:.2}, mean {mean:.4}");
        assert!(most <= 3.0 && mean < 0.05, "{most} {mean}");
        // The shapes keep their type.
        let kinds: Vec<&str> = back.v5.vector.shapes.values().map(|l| l.items[0].shape.kind()).collect();
        assert!(kinds.iter().any(|k| k.eq_ignore_ascii_case("rectangle")) && kinds.iter().any(|k| k.eq_ignore_ascii_case("ellipse")), "{kinds:?}");
    }
}

#[test]
fn svg_elements() {
    let color = |text: &str, x: usize, y: usize| {
        let mut s = session();
        svg::open(&mut s, "t.svg", text.as_bytes()).unwrap().unwrap();
        let c = composite_doc(&s, &s.doc);
        <[u8; 4]>::try_from(&c.data[(y * c.w as usize + x) * 4..][..4]).unwrap()
    };
    let wrap = |t: &str| {
        format!(
            "<svg xmlns='http://www.w3.org/2000/svg' xmlns:xlink='http://www.w3.org/1999/xlink' width='100' height='50' viewBox='0 0 200 100'>{t}</svg>"
        )
    };
    let (red, clear) = ([255, 0, 0, 255], [0, 0, 0, 0]);
    // The view box has twice the size of the document.
    assert_eq!(color(&wrap("<rect x='20' y='20' width='40' height='40' fill='red'/>"), 20, 20), red);
    assert_eq!(color(&wrap("<rect x='20' y='20' width='40' height='40' fill='red'/>"), 40, 20), clear);
    assert_eq!(
        color(&wrap("<style>.a{fill:red}</style><g transform='translate(100 0)'><circle class='a' cx='40' cy='40' r='20'/></g>"), 70, 20),
        red
    );
    assert_eq!(
        color(
            &wrap(
                "<defs><symbol id='s' viewBox='0 0 10 10'><path d='M0 0h10v10h-10z' fill='red'/></symbol></defs><use xlink:href='#s' x='100' width='20' height='20'/>"
            ),
            55,
            5
        ),
        red
    );
    assert_eq!(
        color(
            &wrap(
                "<defs><clipPath id='c'><circle cx='50' cy='50' r='20'/></clipPath></defs><rect width='200' height='100' fill='red' clip-path='url(#c)'/>"
            ),
            25,
            25
        ),
        red
    );
    assert_eq!(
        color(
            &wrap(
                "<defs><clipPath id='c'><circle cx='50' cy='50' r='20'/></clipPath></defs><rect width='200' height='100' fill='red' clip-path='url(#c)'/>"
            ),
            60,
            25
        ),
        clear
    );
    assert_eq!(
        color(
            &wrap(
                "<defs><mask id='m'><rect width='100' height='100' fill='white'/></mask></defs><rect width='200' height='100' fill='red' mask='url(#m)'/>"
            ),
            25,
            25
        ),
        red
    );
    assert_eq!(
        color(
            &wrap(
                "<defs><mask id='m'><rect width='100' height='100' fill='white'/></mask></defs><rect width='200' height='100' fill='red' mask='url(#m)'/>"
            ),
            75,
            25
        ),
        clear
    );
    assert_eq!(color(&wrap("<line x1='0' y1='50' x2='200' y2='50' stroke='red' stroke-width='8'/>"), 50, 25), red);
    assert_eq!(color(&wrap("<polygon points='0,0 100,0 100,100 0,100' style='fill:#f00'/>"), 25, 25), red);
    assert_eq!(color(&wrap("<svg x='100' width='50' height='50'><rect width='500' height='500' fill='red'/></svg>"), 60, 10), red);
    assert_eq!(color(&wrap("<svg x='100' width='50' height='50'><rect width='500' height='500' fill='red'/></svg>"), 90, 10), clear);
    let g = color(
        &wrap(
            "<defs><linearGradient id='g'><stop offset='0' stop-color='black'/><stop offset='100%' stop-color='white'/></linearGradient></defs><rect width='200' height='100' fill='url(#g)'/>",
        ),
        50,
        25,
    );
    assert!((126..=130).contains(&g[0]), "{g:?}");
    let p = wrap(
        "<defs><pattern id='p' width='20' height='20' patternUnits='userSpaceOnUse'><rect width='10' height='20' fill='red'/></pattern></defs><rect width='200' height='100' fill='url(#p)'/>",
    );
    assert_eq!((color(&p, 2, 25), color(&p, 7, 25), color(&p, 12, 25)), (red, clear, red));
    let mut s = session();
    svg::open(&mut s, "t.svg", wrap("<text x='100' y='60' font-size='40' text-anchor='middle' fill='red'>Hi</text>").as_bytes()).unwrap().unwrap();
    let b = s.v5.vector.shapes.values().next().unwrap().path().unwrap().bounds().unwrap();
    assert!((b.center().x - 50.0).abs() < 2.0 && b.h() > 10.0, "{b:?}");
}

#[test]
fn hostile_svg_files_give_errors_and_no_panic() {
    let text = svg::export(&sample(), &svg::Options { precision: 2, minify: true }).unwrap().0;
    for i in (0..text.len()).step_by(text.len() / 60 + 1).filter(|&i| text.is_char_boundary(i)) {
        assert!(svg::import(text[..i].as_bytes()).is_err());
    }
    let ring = "<svg width='9' height='9'><g id='a'><use href='#b'/><use href='#b'/></g><g id='b'><use href='#a'/><use href='#a'/></g></svg>";
    let _ = svg::import(ring.as_bytes());
    let own = "<svg width='9' height='9'><defs><pattern id='p' width='3' height='3'><rect width='3' height='3' fill='url(#p)'/></pattern><mask id='m'><rect width='3' height='3' mask='url(#m)'/></mask><clipPath id='c' clip-path='url(#c)'><rect width='3' height='3'/></clipPath></defs><rect width='9' height='9' fill='url(#p)' mask='url(#m)' clip-path='url(#c)'/></svg>";
    let _ = svg::import(own.as_bytes());
    assert!(svg::import(b"<svg width='1e9' height='1e9'/>").is_err());
    assert!(svg::import(b"<html/>").is_err());
    let mut s = session();
    assert!(svg::open(&mut s, "a.png", b"\x89PNG").is_none());
    assert!(svg::open(&mut s, "a.svg", b"<svg").unwrap().is_err());
    assert_eq!(s.title, "test");
}

/// Two shapes of the shape tool: an ellipse and above it a rectangle.
fn simple_shapes() -> StudioSession {
    let mut s = StudioSession::new_blank("t", 200, 160, Rgba8::white());
    s.foreground = Rgba8::new(200, 30, 10, 255);
    for (kind, x, y, w, h) in [(ShapeKind::Ellipse, 20, 30, 80, 60), (ShapeKind::Rect, 60, 40, 90, 70)] {
        s.add_shape_layer(kind, x, y, w, h, 0);
        s.doc.layers.last_mut().unwrap().shape.stroke_width = 0;
    }
    s
}

#[test]
fn a_shape_of_the_shape_tool_works_with_all_shape_commands() {
    let mut s = simple_shapes();
    let id = s.doc.layers[2].id;
    let before = s.composite_output();
    let info = s.dispatch("layer.shape.info", &json!({})).unwrap();
    assert_eq!(info["bounds"], json!([60.0, 40.0, 90.0, 70.0]));
    assert_eq!(s.doc.layers[2].kind, LayerKind::Shape, "a question changes nothing");

    // A command makes a complete vector shape, and Undo brings the simple shape back.
    s.dispatch("layer.shape.setStroke", &json!({"width": 4, "color": "#0000ff", "align": "inside"})).unwrap();
    assert!(is_shape_layer(&s, id) && s.doc.layers[2].kind == LayerKind::Raster);
    assert_eq!(s.composite_output().get_pixel(61, 70), Rgba8::new(0, 0, 255, 255));
    assert!(s.undo());
    assert!(!is_shape_layer(&s, id) && s.doc.layers[2].kind == LayerKind::Shape);
    assert!(s.composite_output().data == before.data);

    // Two simple shapes become one layer.
    s.dispatch("layer.shape.combine", &json!({})).unwrap();
    assert_eq!((s.doc.layers.len(), s.v5.vector.shapes[&id].items.len()), (2, 2));
    let after = s.composite_output();
    let far = after.data.iter().zip(&before.data).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(far <= 1, "the same colors give the same picture: {far}");

    // The SVG file has shapes and not pictures.
    let s = simple_shapes();
    let (text, warnings) = svg::export(&s, &svg::Options { precision: 3, minify: true }).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let shapes = ["<ellipse", "<rect", "<path"].iter().map(|t| text.matches(t).count()).sum::<usize>();
    assert!(shapes >= 2 && text.matches("<image").count() <= 1, "{text}");
}

#[test]
fn a_turned_simple_shape_stays_a_shape() {
    let mut s = simple_shapes();
    let id = s.doc.layers[2].id;
    let before = s.composite_output();
    s.dispatch("edit.transform.rotate", &json!({"angle": 30})).unwrap();
    assert!(is_shape_layer(&s, id), "a turned rectangle is a vector shape");
    let turned = s.composite_output();
    assert!(turned.data != before.data);
    s.dispatch("edit.transform.rotate", &json!({"angle": -30})).unwrap();
    let back = s.composite_output();
    let far = back.data.iter().zip(&before.data).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(far <= 2, "two turns give the first picture again: {far}");
    // A quarter turn, a size and a mirror keep the simple style.
    let mut s = simple_shapes();
    for (cmd, p) in [("rotate", json!({"angle": 90})), ("scale", json!({"scaleX": 1.5, "scaleY": 0.5})), ("flipHorizontal", json!({}))] {
        s.dispatch(&format!("edit.transform.{cmd}"), &p).unwrap();
        assert_eq!(s.doc.layers[2].kind, LayerKind::Shape, "{cmd}");
    }
    // The complete document turns.
    let mut s = simple_shapes();
    s.dispatch("image.imageRotation.arbitrary", &json!({"angle": 20})).unwrap();
    let ids: Vec<u32> = s.doc.layers[1..].iter().map(|l| l.id).collect();
    assert!(ids.iter().all(|i| is_shape_layer(&s, *i)));
    let red = |s: &StudioSession| s.composite_output().data.chunks_exact(4).filter(|p| p[0] > 190 && p[1] < 40 && p[3] == 255).count() as f64;
    let (a, b) = (red(&simple_shapes()), red(&s));
    assert!((a - b).abs() < a * 0.05, "{a} and {b} red pixels");
}

#[test]
fn a_mirrored_line_goes_in_the_other_direction() {
    let mut s = StudioSession::new_blank("t", 100, 100, Rgba8::white());
    s.foreground = Rgba8::black();
    s.add_shape_layer(ShapeKind::Line, 20, 30, 60, 40, 0);
    let l = s.doc.layers.last_mut().unwrap();
    (l.shape.stroke, l.shape.stroke_width, l.shape.sides) = (Rgba8::black(), 4, 0);
    let dark = |s: &StudioSession| {
        let c = s.composite_output();
        [(22, 31), (77, 31), (22, 68), (77, 68)].map(|(x, y)| c.get_pixel(x, y).r < 128)
    };
    assert_eq!(dark(&s), [true, false, false, true]);
    s.dispatch("edit.transform.flipVertical", &json!({})).unwrap();
    assert_eq!((dark(&s), s.doc.layers[1].kind), ([false, true, true, false], LayerKind::Shape));
    s.dispatch("edit.transform.flipHorizontal", &json!({})).unwrap();
    assert_eq!(dark(&s), [true, false, false, true]);
}
