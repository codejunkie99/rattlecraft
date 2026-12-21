//! Tests of the complete tools through commands and strokes.

use serde_json::{Value, json};

use super::canvas::{BYTE, Bounds, layer_bounds};
use super::*;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::Layer;
use crate::rt_core::raster::{Mask8, Surface};

pub fn session(w: u32, h: u32, bg: Rgba8) -> StudioSession {
    let mut s = StudioSession::new_blank("Prüfung", w, h, bg);
    s.dirty = false;
    s
}

/// A picture without repetition: each pixel has its own color.
pub fn fill_unique(s: &mut Surface) {
    for y in 0..s.h {
        for x in 0..s.w {
            let h = noise::hash(x, y, 9);
            s.set_pixel(x, y, Rgba8::new((x * 3 % 256) as u8, (y * 5 % 256) as u8, h as u8, 255));
        }
    }
}

pub fn picture(w: u32, h: u32) -> StudioSession {
    let mut s = session(w, h, Rgba8::white());
    fill_unique(&mut s.doc.layers[0].pixels);
    s
}

pub fn px(s: &StudioSession, layer: usize, x: i32, y: i32) -> Rgba8 {
    let l = &s.doc.layers[layer];
    let (u, v) = (x - l.offset_x, y - l.offset_y);
    if u < 0 || v < 0 { Rgba8::transparent() } else { l.pixels.get_pixel(u as u32, v as u32) }
}

pub fn run(s: &mut StudioSession, id: &str, p: Value) -> Value {
    s.dispatch(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// The parts of the session that a failed command must not change.
pub fn fingerprint(s: &StudioSession) -> (Vec<(u32, i32, i32, Vec<u8>, Vec<u8>)>, usize, bool) {
    let layers = s.doc.layers.iter().map(|l| (l.id, l.offset_x, l.offset_y, l.pixels.data.clone(), l.mask.data.clone())).collect();
    (layers, s.past.len(), s.dirty)
}

const HARD: &str = r#"{"size": 9, "hardness": 100}"#;

fn with(base: &str, more: Value) -> Value {
    let mut v: Value = serde_json::from_str(base).unwrap();
    stroke::merge(&mut v, more);
    v
}

#[test]
fn clone_copies_exact_pixels_with_an_offset() {
    let mut s = picture(80, 60);
    let old = s.doc.layers[0].pixels.clone_surface();
    let r = run(&mut s, "retouch.cloneStamp", with(HARD, json!({"points": [[50.5, 30.5], [60.5, 30.5]], "source": [20.5, 15.5]})));
    assert!(r["changedPixels"].as_u64().unwrap() > 120);
    for (x, y) in [(50, 30), (53, 28), (60, 33), (58, 30)] {
        assert_eq!(px(&s, 0, x, y), old.get_pixel(x as u32 - 30, y as u32 - 15), "{x} {y}");
    }
    assert_eq!(px(&s, 0, 40, 30), old.get_pixel(40, 30));
    assert!(s.undo());
    assert_eq!(s.doc.layers[0].pixels.data, old.data);
}

#[test]
fn clone_with_rotation_scale_and_flip_reads_the_known_pixels() {
    let mut s = picture(120, 100);
    let old = s.doc.layers[0].pixels.clone_surface();
    let go = |s: &mut StudioSession, more: Value| {
        s.doc.layers[0].pixels = old.clone_surface();
        let base = json!({"points": [[80.5, 50.5]], "source": [30.5, 40.5], "size": 21, "hardness": 100, "slot": 2, "aligned": false, "reset": true});
        let mut p = base;
        stroke::merge(&mut p, more);
        run(s, "retouch.cloneStamp", p);
    };
    // A clockwise turn by 90 degrees: the source pixel to the right goes below.
    go(&mut s, json!({"rotation": 90}));
    for (dx, dy) in [(0, 0), (3, 0), (0, 4), (-5, 2), (6, -6)] {
        let want = old.get_pixel((30 + dx) as u32, (40 + dy) as u32);
        assert_eq!(px(&s, 0, 80 - dy, 50 + dx), want, "{dx} {dy}");
    }
    go(&mut s, json!({"flipHorizontal": true}));
    assert_eq!(px(&s, 0, 84, 47), old.get_pixel(26, 37));
    go(&mut s, json!({"flipVertical": true, "rotation": 180}));
    // A vertical flip and a half turn are a horizontal flip.
    assert_eq!(px(&s, 0, 84, 47), old.get_pixel(26, 37));
    // At 300 %, each source pixel covers 3 x 3 pixels, and the center shows the exact color.
    go(&mut s, json!({"scaleX": 300, "scaleY": 300}));
    for (dx, dy) in [(0, 0), (1, 0), (-2, 1), (2, -2)] {
        assert_eq!(px(&s, 0, 80 + 3 * dx, 50 + 3 * dy), old.get_pixel((30 + dx) as u32, (40 + dy) as u32), "{dx} {dy}");
    }
}

#[test]
fn a_reduced_clone_shows_the_mean_of_the_source_pixels() {
    let mut s = session(120, 100, Rgba8::white());
    for y in 0..100 {
        for x in 0..60 {
            let v = if (x + y) % 2 == 0 { 0 } else { 200 };
            s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(v, v, v, 255));
        }
    }
    run(&mut s, "retouch.cloneStamp", json!({"points": [[90, 50]], "source": [30, 50], "size": 8, "hardness": 100, "scaleX": 25, "scaleY": 25}));
    assert!((px(&s, 0, 90, 50).r as i32 - 100).abs() <= 1, "{:?}", px(&s, 0, 90, 50));
}

#[test]
fn aligned_strokes_keep_the_offset_and_other_strokes_start_again() {
    for (aligned, want) in [(true, (30, 20)), (false, (20, 15))] {
        let mut s = picture(90, 60);
        let old = s.doc.layers[0].pixels.clone_surface();
        let p = |x: f64, y: f64| json!({"points": [[x, y]], "source": [20.5, 15.5], "size": 5, "hardness": 100, "aligned": aligned});
        run(&mut s, "retouch.cloneStamp", p(60.5, 30.5));
        run(&mut s, "retouch.cloneStamp", p(70.5, 35.5));
        assert_eq!(px(&s, 0, 70, 35), old.get_pixel(want.0, want.1));
    }
}

#[test]
fn clone_reads_other_layers_and_images() {
    let mut s = picture(60, 40);
    let bottom = s.doc.layers[0].id;
    s.doc.add_layer(Layer::new_raster(0, b"top", 60, 40, Rgba8::transparent()));
    let old = s.doc.layers[0].pixels.clone_surface();
    let brush = json!({"points": [[40.5, 20.5]], "source": [10.5, 10.5], "size": 5, "hardness": 100, "aligned": false});
    let go = |s: &mut StudioSession, more: Value| {
        let mut p = brush.clone();
        stroke::merge(&mut p, more);
        run(s, "retouch.cloneStamp", p)
    };
    assert_eq!(go(&mut s, json!({}))["changedPixels"], 0, "the current layer is empty");
    assert_eq!(s.past.len(), 0);
    go(&mut s, json!({"sample": "allLayers"}));
    assert_eq!(px(&s, 1, 40, 20), old.get_pixel(10, 10));
    s.undo();
    go(&mut s, json!({"sourceLayer": bottom}));
    assert_eq!(px(&s, 1, 41, 20), old.get_pixel(11, 10));
    let e = s.dispatch("retouch.cloneStamp", &json!({"points": [[1, 1]], "source": [1, 1], "sourceLayer": 99})).unwrap_err();
    assert!(e.contains("99"), "{e}");
}

#[test]
fn the_overlay_shows_the_pixels_that_the_next_stroke_paints() {
    let mut s = picture(60, 40);
    let old = s.doc.layers[0].pixels.clone_surface();
    run(&mut s, "retouch.setCloneSource", json!({"source": [10.5, 12.5], "slot": 3, "overlayOpacity": 100}));
    assert_eq!(s.v5.retouch.active_source, 2);
    let o = clone_overlay(&mut s, (40.5, 20.5), Bounds::new(35, 15, 46, 26), true, canvas::SampleFrom::Current).unwrap();
    assert_eq!((o.w, o.h), (11, 11));
    assert_eq!(o.get_pixel(5, 5), old.get_pixel(10, 12));
    run(&mut s, "retouch.setCloneSource", json!({"slot": 3, "showOverlay": false}));
    assert!(clone_overlay(&mut s, (40.5, 20.5), Bounds::new(35, 15, 46, 26), true, canvas::SampleFrom::Current).is_none());
}

#[test]
fn opacity_is_the_limit_of_one_stroke_and_flow_adds_up() {
    let paint = |extra: Value| {
        let mut s = session(60, 40, Rgba8::black());
        s.doc.layers[0].pixels.fill_rect(crate::rt_core::geom::Rect::new(0, 0, 20, 40), Rgba8::white());
        let mut p = json!({"source": [8, 20], "size": 9, "hardness": 100, "aligned": false, "spacing": 5});
        stroke::merge(&mut p, extra);
        run(&mut s, "retouch.cloneStamp", p);
        px(&s, 0, 40, 20).r
    };
    let over_and_over = json!([[38, 20], [42, 20], [38, 20], [42, 20], [38, 20]]);
    assert_eq!(paint(json!({"points": over_and_over, "opacity": 50})), 128);
    let once = paint(json!({"points": [[40.5, 20.5]], "flow": 10}));
    let more = paint(json!({"points": over_and_over, "flow": 10}));
    assert!((once as i32 - 26).abs() <= 1 && more > 200, "{once} {more}");
}

#[test]
fn the_number_of_steps_does_not_change_a_stroke() {
    let path = [[5.0, 8.0], [47.0, 30.0], [60.5, 11.25], [71.0, 52.0]];
    let mut whole = picture(90, 60);
    let settings = json!({"source": [12, 40], "size": 13, "hardness": 20, "flow": 40, "opacity": 80, "spacing": 10});
    run(&mut whole, "retouch.cloneStamp", with(&settings.to_string(), json!({"points": path})));
    let mut split = picture(90, 60);
    let mut stroke = Stroke::begin(&mut split, "retouch.cloneStamp", &settings).unwrap();
    for w in path.windows(2) {
        // Points on the line between two points of the path.
        for i in 0..=8 {
            let t = i as f64 / 8.0;
            stroke.add(&mut split, Sample::new(w[0][0] + (w[1][0] - w[0][0]) * t, w[0][1] + (w[1][1] - w[0][1]) * t)).unwrap();
        }
    }
    assert_eq!(split.past.len(), 0, "the undo step comes at the end");
    stroke.finish(&mut split).unwrap();
    assert_eq!(whole.doc.layers[0].pixels.data, split.doc.layers[0].pixels.data);
    assert_eq!((split.past.len(), whole.past.len()), (1, 1));
}

#[test]
fn each_step_returns_the_changed_rectangle() {
    let mut s = picture(90, 60);
    let mut t = Stroke::begin(&mut s, "retouch.cloneStamp", &json!({"source": [70, 40], "size": 10, "hardness": 100})).unwrap();
    let old = s.doc.layers[0].pixels.clone_surface();
    let r = t.add(&mut s, Sample::new(20.0, 20.0)).unwrap().unwrap();
    for y in 0..60 {
        for x in 0..90 {
            let inside = x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h;
            assert!(inside || s.doc.layers[0].pixels.get_pixel(x, y) == old.get_pixel(x, y));
        }
    }
    assert!(r.w <= 12 && r.h <= 12, "{r:?}");
    assert_eq!(t.add(&mut s, Sample::new(20.5, 20.0)).unwrap(), None, "no new tip position");
    t.cancel(&mut s);
    assert_eq!(s.doc.layers[0].pixels.data, old.data);
    assert!(s.past.is_empty() && !s.dirty);
}

#[test]
fn history_brush_paints_the_kept_pixels_back() {
    let mut s = picture(50, 40);
    let old = s.doc.layers[0].pixels.clone_surface();
    run(&mut s, "retouch.setHistorySource", json!({}));
    s.doc.layers[0].pixels.fill_all(Rgba8::black());
    run(&mut s, "retouch.historyBrush", with(HARD, json!({"points": [[25, 20]]})));
    assert_eq!(px(&s, 0, 25, 20), old.get_pixel(25, 20));
    assert_eq!(px(&s, 0, 35, 20), Rgba8::black());
}

#[test]
fn pattern_stamp_repeats_the_pattern_from_the_document_corner() {
    let mut s = session(200, 150, Rgba8::white());
    let p = s.patterns[1].clone();
    let at = |x: u32, y: u32| {
        let i = ((y % p.h * p.w + x % p.w) * 4) as usize;
        Rgba8::new(p.pixels[i], p.pixels[i + 1], p.pixels[i + 2], 255)
    };
    let solid = p.pixels.chunks(4).all(|c| c[3] == 255);
    let r = run(&mut s, "retouch.patternStamp", json!({"points": [[100, 75]], "size": 60, "hardness": 100, "patternName": "Diagonal Stripes"}));
    assert_eq!(r["pattern"], "Diagonal Stripes");
    if solid {
        for (x, y) in [(100, 75), (90, 60), (111, 80)] {
            assert_eq!(px(&s, 0, x as i32, y as i32), at(x, y));
        }
    }
    let r = run(&mut s, "retouch.patternStamp", json!({"points": [[30, 30], [60, 30]], "impressionist": true, "patternScale": 50}));
    assert!(r["changedPixels"].as_u64().unwrap() > 0);
    let e = s.dispatch("retouch.patternStamp", &json!({"points": [[1, 1]], "patternName": "nö"})).unwrap_err();
    assert!(e.contains("nö") && e.contains("Carbon Weave"), "{e}");
}

const RED: &str = "retouch.redEye";

/// Parameters that make each stroke tool change the test picture.
pub fn tool_params(id: &str) -> Value {
    match id {
        "retouch.cloneStamp" | "retouch.healingBrush" => json!({"source": [15, 12]}),
        "retouch.patch" => json!({"region": [[28, 26], [50, 27], [49, 42], [30, 40]]}),
        _ => json!({}),
    }
}

fn stroke_ids() -> impl Iterator<Item = &'static str> {
    ENTRIES.iter().filter(|e| matches!(e.run, Run::Stroke(_))).map(|e| e.id)
}

fn tool_session() -> StudioSession {
    let mut s = picture(80, 60);
    run(&mut s, "retouch.setHistorySource", json!({}));
    let old = s.doc.layers[0].pixels.clone_surface();
    for y in 0..60 {
        for x in 0..80 {
            let c = old.get_pixel(79 - x, 59 - y);
            s.doc.layers[0].pixels.set_pixel(x, y, c);
        }
    }
    s
}

fn drawn(id: &str) -> Value {
    with(&tool_params(id).to_string(), json!({"points": [[30, 30], [45, 34]], "size": 16}))
}

#[test]
fn every_tool_changes_pixels_with_one_undo_step() {
    for id in stroke_ids() {
        let mut s = tool_session();
        let old = fingerprint(&s);
        let r = run(&mut s, id, drawn(id));
        assert!(r["changedPixels"].as_u64().unwrap() > 0, "{id}: {r}");
        assert_eq!(s.past.len(), 1, "{id}");
        assert!(s.dirty);
        assert!(s.undo());
        assert_eq!(fingerprint(&s).0, old.0, "{id}");
    }
}

#[test]
fn every_tool_obeys_the_selection() {
    for id in stroke_ids() {
        let mut s = tool_session();
        s.doc.has_selection = true;
        s.doc.selection = Mask8::new(80, 60, 0);
        for y in 0..60 {
            for x in 0..38 {
                s.doc.selection.set(x, y, 255);
            }
        }
        let old = s.doc.layers[0].pixels.clone_surface();
        run(&mut s, id, drawn(id));
        let new = &s.doc.layers[0].pixels;
        for y in 0..60 {
            for x in 38..80 {
                assert_eq!(new.get_pixel(x, y), old.get_pixel(x, y), "{id} {x} {y}");
            }
        }
        assert_ne!(new.data, old.data, "{id}");
    }
}

#[test]
fn every_tool_refuses_locked_layers_and_changes_nothing() {
    for id in stroke_ids() {
        for lock in 0..2 {
            let mut s = tool_session();
            if lock == 0 {
                s.doc.layers[0].flags.locked_all = true
            } else {
                s.doc.layers[0].flags.locked_pixels = true
            }
            let old = fingerprint(&s);
            let e = s.dispatch(id, &drawn(id)).unwrap_err();
            assert!(e.contains("locked"), "{id}: {e}");
            assert_eq!(fingerprint(&s), old, "{id}");
        }
    }
}

#[test]
fn every_tool_keeps_the_alpha_of_a_layer_with_an_alpha_lock() {
    for id in stroke_ids() {
        let mut s = tool_session();
        s.doc.layers[0].flags.alpha_lock = true;
        for y in 0..60 {
            for x in 0..80 {
                let mut c = s.doc.layers[0].pixels.get_pixel(x, y);
                c.a = if x < 36 { 0 } else { 120 + (x as u8) };
                s.doc.layers[0].pixels.set_pixel(x, y, c);
            }
        }
        let old = s.doc.layers[0].pixels.clone_surface();
        run(&mut s, id, drawn(id));
        let new = &s.doc.layers[0].pixels;
        assert!(new.data.chunks(4).zip(old.data.chunks(4)).all(|(a, b)| a[3] == b[3]), "{id}");
    }
}

#[test]
fn every_tool_uses_document_coordinates_on_a_moved_layer() {
    for id in stroke_ids() {
        let mut a = tool_session();
        run(&mut a, id, drawn(id));
        // The same picture on a layer that is larger than the canvas and has an offset.
        let mut b = tool_session();
        let mut wide = Surface::new(100, 90, Rgba8::new(1, 2, 3, 255));
        for y in 0..60 {
            for x in 0..80 {
                wide.set_pixel(x + 7, y + 11, b.doc.layers[0].pixels.get_pixel(x, y));
            }
        }
        b.doc.layers[0].pixels = wide;
        (b.doc.layers[0].offset_x, b.doc.layers[0].offset_y) = (-7, -11);
        run(&mut b, id, drawn(id));
        assert_eq!(layer_bounds(&b.doc.layers[0]), Bounds::new(-7, -11, 93, 79));
        for y in 0..60 {
            for x in 0..80 {
                assert_eq!(px(&a, 0, x, y), px(&b, 0, x, y), "{id} {x} {y}");
            }
        }
    }
}

#[test]
fn points_outside_the_canvas_change_nothing() {
    // A gradient fills the complete layer, so its points can be anywhere.
    for id in stroke_ids().filter(|id| *id != "retouch.gradient") {
        let mut s = tool_session();
        let old = fingerprint(&s);
        let p = with(&drawn(id).to_string(), json!({"points": [[-500, -500], [-400, -900], [99999, -99999]]}));
        let r = run(&mut s, id, p);
        assert_eq!(r["changedPixels"], 0, "{id}");
        assert_eq!(fingerprint(&s), old, "{id}");
    }
}

#[test]
fn wrong_parameters_give_an_error_and_change_nothing() {
    for e in ENTRIES {
        let mut bad = vec![json!([1, 2]), json!("text")];
        for spec in e.params {
            use crate::studio5::params::ParamKind::*;
            let v = match spec.kind {
                Int { max, .. } => vec![json!(max as i64 + 1), json!("ö"), json!(0.5)],
                Float { max, .. } => vec![json!(max as f64 * 2.0 + 1.0), json!([]), json!(1e300)],
                Bool { .. } => vec![json!("yes"), json!(1)],
                Choice { .. } => vec![json!("nö"), json!(3)],
                Color { .. } => vec![json!("#12"), json!([1, 2])],
                Text { .. } | File { .. } => vec![json!(5), json!("../../no/such/file.png")],
            };
            for v in v {
                bad.push(with(&drawn(e.id).to_string(), json!({ spec.key: v })));
            }
        }
        for p in bad {
            let mut s = tool_session();
            let old = fingerprint(&s);
            let r = s.dispatch(e.id, &p);
            assert!(r.is_err(), "{} {p}: {r:?}", e.id);
            assert_eq!(fingerprint(&s), old, "{} {p}", e.id);
        }
    }
}

#[test]
fn commands_without_parameters_work_or_name_the_missing_parameter() {
    for e in ENTRIES {
        let mut s = tool_session();
        let old = fingerprint(&s);
        match s.dispatch(e.id, &json!({})) {
            Ok(v) => assert!(v.as_object().is_some_and(|o| !o.is_empty()), "{}: {v}", e.id),
            Err(m) => {
                assert!(m.contains("Missing `"), "{}: {m}", e.id);
                assert_eq!(fingerprint(&s), old);
            }
        }
    }
}

#[test]
fn strokes_on_a_layer_mask_change_only_the_mask() {
    for e in ENTRIES.iter().filter(|e| e.params.iter().any(|p| p.key == "target") && matches!(e.run, Run::Stroke(_))) {
        let mut s = tool_session();
        let l = &mut s.doc.layers[0];
        l.has_mask = true;
        l.mask = Mask8::new(80, 60, 0);
        for y in 0..60 {
            for x in 0..80 {
                l.mask.set(x, y, (x * 3 + y * 7 % 90) as u8);
            }
        }
        let old = fingerprint(&s);
        let r = run(&mut s, e.id, with(&drawn(e.id).to_string(), json!({"target": "mask"})));
        assert!(r["changedPixels"].as_u64().unwrap() > 0, "{}", e.id);
        assert_eq!(fingerprint(&s).0[0].3, old.0[0].3, "{}", e.id);
        assert!(s.undo());
        assert_eq!(fingerprint(&s).0, old.0);
    }
    let mut s = tool_session();
    let e = s.dispatch("retouch.historyBrush", &json!({"points": [[5, 5]], "target": "mask"})).unwrap_err();
    assert!(e.contains("mask"));
    assert_eq!(BYTE[255], 1.0);
}

/// A gradient that is different in each channel, with a bad spot.
fn spotted(w: u32, h: u32, spot: impl Fn(f32, f32) -> bool) -> (StudioSession, Surface) {
    let mut s = session(w, h, Rgba8::white());
    let p = &mut s.doc.layers[0].pixels;
    for y in 0..h {
        for x in 0..w {
            let c = Rgba8::new((60 + x) as u8, (200 - y) as u8, (90 + x / 2 + y / 2) as u8, 255);
            p.set_pixel(x, y, c);
        }
    }
    let clean = p.clone_surface();
    for y in 0..h {
        for x in 0..w {
            if spot(x as f32 + 0.5, y as f32 + 0.5) {
                p.set_pixel(x, y, Rgba8::new(20, 10, 200, 255));
            }
        }
    }
    (s, clean)
}

fn largest_error(a: &Surface, b: &Surface) -> (u8, u64) {
    a.data.iter().zip(&b.data).fold((0, 0), |(m, n), (a, b)| (m.max(a.abs_diff(*b)), n + a.abs_diff(*b) as u64))
}

#[test]
fn healing_a_spot_on_a_gradient_gives_the_gradient_back() {
    let spot = |x: f32, y: f32| (x - 60.0).hypot(y - 50.0) < 7.0;
    for diffusion in [5, 7] {
        let (mut s, clean) = spotted(120, 100, spot);
        run(&mut s, "retouch.healingBrush", json!({"points": [[60, 50]], "source": [92, 30], "size": 22, "hardness": 100, "diffusion": diffusion}));
        let (max, sum) = largest_error(&s.doc.layers[0].pixels, &clean);
        println!("healing brush, diffusion {diffusion}: largest error {max}, sum {sum}");
        assert!(max <= 1, "{diffusion}: {max}");
    }
    for kind in ["proximityMatch", "contentAware", "createTexture"] {
        let (mut s, clean) = spotted(120, 100, spot);
        run(&mut s, "retouch.spotHealing", json!({"points": [[60, 50]], "size": 22, "hardness": 100, "type": kind}));
        let (max, sum) = largest_error(&s.doc.layers[0].pixels, &clean);
        println!("spot healing, {kind}: largest error {max}, sum {sum}");
        assert!(max <= 3, "{kind}: {max}");
    }
}

#[test]
fn healing_at_the_canvas_corner_and_beside_an_edge_stays_clean() {
    let (mut s, clean) = spotted(120, 100, |x, y| x < 9.0 && y < 8.0);
    run(&mut s, "retouch.healingBrush", json!({"points": [[4, 4]], "source": [60, 50], "size": 26, "hardness": 100, "diffusion": 7}));
    let (max, _) = largest_error(&s.doc.layers[0].pixels, &clean);
    assert!(max <= 1, "corner: {max}");
    // A black object touches the healed area.
    let heal = |protect: bool| {
        let (mut s, mut clean) = spotted(120, 100, |x, y| (x - 60.0).hypot(y - 50.0) < 5.0);
        for y in 0..100 {
            for x in 68..72 {
                s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::black());
                clean.set_pixel(x, y, Rgba8::black());
            }
        }
        run(&mut s, "retouch.healingBrush", json!({"points": [[60, 50]], "source": [30, 30], "size": 18, "hardness": 100, "protectEdges": protect}));
        let mut max = 0;
        for y in 45..55 {
            for x in 55..65 {
                let (a, b) = (px(&s, 0, x, y), clean.get_pixel(x as u32, y as u32));
                max = max.max(a.r.abs_diff(b.r)).max(a.g.abs_diff(b.g));
            }
        }
        max
    };
    let (with, without) = (heal(true), heal(false));
    println!("healing beside a black edge: error {with} with protection, {without} without");
    assert!(with <= 4 && without > with, "{with} {without}");
}

#[test]
fn patch_replaces_the_region_and_joins_the_border() {
    for p in [json!({"offset": [35, -12]}), json!({"offset": [30, 5], "patch": "contentAware", "color": 10, "structure": 5})] {
        let (mut s, clean) = spotted(140, 110, |x, y| (x - 50.0).abs() < 8.0 && (y - 50.0).abs() < 6.0);
        let base = json!({"region": [[36, 38], [64, 38], [64, 62], [36, 62]], "diffusion": 7});
        let r = run(&mut s, "retouch.patch", with(&base.to_string(), p.clone()));
        let (max, _) = largest_error(&s.doc.layers[0].pixels, &clean);
        assert!(max <= 3, "{p}: {max} {r}");
    }
    // The destination mode copies the region to another place.
    let (mut s, _) = spotted(140, 110, |x, y| (x - 50.0).abs() < 3.0 && (y - 50.0).abs() < 3.0);
    run(
        &mut s,
        "retouch.patch",
        json!({"region": [[40, 40], [60, 40], [60, 60], [40, 60]], "offset": [50, 10], "mode": "destination", "diffusion": 7}),
    );
    let c = px(&s, 0, 100, 60);
    assert!(c.r < 90 && c.b > 200, "{c:?}");
    let e = s.dispatch("retouch.patch", &json!({"offset": [5, 5]})).unwrap_err();
    assert!(e.contains("Missing `region`"), "{e}");
}

#[test]
fn red_eye_makes_the_pupil_neutral_and_keeps_the_rest() {
    let mut s = session(80, 60, Rgba8::new(224, 172, 140, 255));
    let p = &mut s.doc.layers[0].pixels;
    for y in 0..60 {
        for x in 0..80 {
            let r = (x as f32 - 40.0).hypot(y as f32 - 30.0);
            if r < 7.0 {
                p.set_pixel(x, y, Rgba8::new(190, 30, 40, 255));
            }
            if (x as f32 - 38.0).hypot(y as f32 - 28.0) < 1.5 {
                p.set_pixel(x, y, Rgba8::new(250, 245, 245, 255));
            }
        }
    }
    let r = run(&mut s, RED, json!({"points": [[47, 33]]}));
    assert_eq!(r["eyes"].as_array().unwrap().len(), 1);
    let c = px(&s, 0, 42, 32);
    assert!(c.r == c.g && c.g == c.b && c.r < 30, "{c:?}");
    assert!(px(&s, 0, 38, 28).r > 230, "the reflection stays");
    assert_eq!(px(&s, 0, 60, 30), Rgba8::new(224, 172, 140, 255));
    let old = fingerprint(&s);
    let e = s.dispatch(RED, &json!({"points": [[5, 5]], "searchRadius": 10})).unwrap_err();
    assert!(e.contains("no red eye"), "{e}");
    assert_eq!(fingerprint(&s), old);
}

#[test]
fn smudge_and_blur_on_a_constant_color_change_nothing() {
    for id in ["retouch.smudge", "retouch.blur", "retouch.sharpen"] {
        let mut s = session(90, 60, Rgba8::new(77, 130, 201, 255));
        let r = run(&mut s, id, json!({"points": [[-10, 20], [50, 30], [95, 70]], "size": 24, "strength": 90}));
        assert_eq!(r["changedPixels"], 0, "{id}");
        assert!(s.past.is_empty() && !s.dirty);
    }
}

#[test]
fn smudge_moves_color_in_the_direction_of_the_stroke() {
    let mut s = session(100, 40, Rgba8::white());
    s.doc.layers[0].pixels.fill_rect(crate::rt_core::geom::Rect::new(0, 0, 40, 40), Rgba8::black());
    run(&mut s, "retouch.smudge", json!({"points": [[30, 20], [60, 20]], "size": 12, "strength": 90}));
    let row: Vec<u8> = (38..70).map(|x| px(&s, 0, x, 20).r).collect();
    assert!(row[4] < 80 && row[14] < 220 && row[31] == 255, "{row:?}");
    assert_eq!(px(&s, 0, 45, 35), Rgba8::white());
}

#[test]
fn dodge_and_burn_strokes_change_the_tones() {
    let paint = |id: &str, c: Rgba8, p: Value| {
        let mut s = session(40, 40, c);
        run(&mut s, id, with(&p.to_string(), json!({"points": [[20, 20]], "size": 20, "hardness": 100})));
        px(&s, 0, 20, 20)
    };
    let gray = Rgba8::new(128, 128, 128, 255);
    assert!(paint("retouch.dodge", gray, json!({})).r > 140 && paint("retouch.burn", gray, json!({})).r < 116);
    for range in ["shadows", "midtones", "highlights"] {
        for id in ["retouch.dodge", "retouch.burn"] {
            for c in [Rgba8::black(), Rgba8::white()] {
                assert_eq!(paint(id, c, json!({"range": range, "exposure": 100})), c, "{id} {range}");
            }
        }
    }
}

#[test]
fn the_bucket_fills_exactly_the_connected_region() {
    // Two white areas that touch only at a corner, and a third one apart.
    let map = ["....####", "....####", "####....", "###.....", "########", "..######"];
    let mut s = session(8, 6, Rgba8::black());
    for (y, row) in map.iter().enumerate() {
        for (x, c) in row.chars().enumerate() {
            if c == '.' {
                s.doc.layers[0].pixels.set_pixel(x as u32, y as u32, Rgba8::white());
            }
        }
    }
    let red = Rgba8::new(255, 0, 0, 255);
    let r = run(&mut s, "retouch.paintBucket", json!({"x": 1, "y": 0, "color": "#ff0000"}));
    assert_eq!((r["regionPixels"].as_u64(), r["changedPixels"].as_u64()), (Some(8), Some(8)));
    for (y, row) in map.iter().enumerate() {
        for (x, c) in row.chars().enumerate() {
            let want = if c == '#' {
                Rgba8::black()
            } else if y < 2 {
                red
            } else {
                Rgba8::white()
            };
            assert_eq!(px(&s, 0, x as i32, y as i32), want, "{x} {y}");
        }
    }
    run(&mut s, "retouch.paintBucket", json!({"x": 6, "y": 2, "color": "#00ff00", "contiguous": false}));
    assert_eq!(px(&s, 0, 0, 5), Rgba8::new(0, 255, 0, 255));
    assert_eq!(px(&s, 0, 0, 0), red);
}

#[test]
fn the_bucket_has_a_tolerance_and_smooth_edges() {
    let mut s = session(9, 1, Rgba8::white());
    for (x, v) in [100, 110, 120, 131, 200, 200, 0, 0, 0].into_iter().enumerate() {
        s.doc.layers[0].pixels.set_pixel(x as u32, 0, Rgba8::new(v, v, v, 255));
    }
    let old = s.doc.layers[0].pixels.clone_surface();
    let blue = json!({"x": 0, "y": 0, "tolerance": 30, "antiAlias": false, "color": [0, 0, 255]});
    assert_eq!(run(&mut s, "retouch.paintBucket", blue)["changedPixels"], 3);
    // A gray pixel between black and white is half black.
    s.doc.layers[0].pixels = old;
    for (x, v) in [0, 0, 128, 255, 255, 255, 255, 255, 255].into_iter().enumerate() {
        s.doc.layers[0].pixels.set_pixel(x as u32, 0, Rgba8::new(v, v, v, 255));
    }
    run(&mut s, "retouch.paintBucket", json!({"x": 0, "y": 0, "color": [255, 0, 0]}));
    let c = px(&s, 0, 2, 0);
    assert!((c.r as i32 - 191).abs() < 4 && (c.g as i32 - 64).abs() < 4, "{c:?}");
    assert_eq!(px(&s, 0, 3, 0), Rgba8::white());
}

#[test]
fn the_magic_eraser_clears_the_region_and_keeps_the_rest() {
    let mut s = session(20, 10, Rgba8::white());
    s.doc.layers[0].pixels.fill_rect(crate::rt_core::geom::Rect::new(10, 0, 10, 10), Rgba8::black());
    run(&mut s, "retouch.magicEraser", json!({"x": 2, "y": 2}));
    assert_eq!(s.doc.layers[0].pixels.data.chunks(4).filter(|c| c[3] == 0).count(), 100);
    assert_eq!(px(&s, 0, 10, 5), Rgba8::black());
    s.undo();
    s.doc.layers[0].flags.alpha_lock = true;
    s.background = Rgba8::new(9, 8, 7, 255);
    run(&mut s, "retouch.magicEraser", json!({"x": 2, "y": 2}));
    assert_eq!(px(&s, 0, 2, 2), Rgba8::new(9, 8, 7, 255));
}

#[test]
fn the_background_eraser_removes_the_background_from_an_edge() {
    let (sky, tree) = (Rgba8::new(100, 160, 240, 255), Rgba8::new(40, 60, 20, 255));
    let mut s = session(60, 40, sky);
    for y in 0..40 {
        s.doc.layers[0].pixels.set_pixel(30, y, Rgba8::new(70, 110, 130, 255));
        for x in 31..60 {
            s.doc.layers[0].pixels.set_pixel(x, y, tree);
        }
    }
    // The edge pixel is half sky and half tree. Its distance to the sky color is 43 %.
    run(&mut s, "retouch.backgroundEraser", json!({"points": [[24, 10], [24, 30]], "size": 24, "tolerance": 43, "spacing": 10}));
    assert_eq!(px(&s, 0, 25, 20).a, 0);
    assert_eq!(px(&s, 0, 33, 20), tree);
    let edge = px(&s, 0, 30, 20);
    assert!((edge.a as i32 - 128).abs() <= 4, "half of the edge pixel stays: {edge:?}");
    assert!(edge.r.abs_diff(tree.r) <= 3 && edge.g.abs_diff(tree.g) <= 3 && edge.b.abs_diff(tree.b) <= 4, "the sky color goes away: {edge:?}");
}

#[test]
fn color_replacement_changes_the_color_and_keeps_the_light() {
    let mut s = session(40, 40, Rgba8::new(180, 60, 60, 255));
    s.doc.layers[0].pixels.fill_rect(crate::rt_core::geom::Rect::new(20, 0, 20, 40), Rgba8::new(30, 200, 30, 255));
    run(&mut s, "retouch.colorReplacement", json!({"points": [[10, 20]], "size": 30, "color": "#2040ff"}));
    let c = px(&s, 0, 12, 20);
    assert!(c.b > c.r && c.b > c.g, "{c:?}");
    let y = |c: Rgba8| crate::rt_core::color::luma_u8(c.r, c.g, c.b) as i32;
    assert!((y(c) - y(Rgba8::new(180, 60, 60, 255))).abs() <= 1);
    assert_eq!(px(&s, 0, 22, 20), Rgba8::new(30, 200, 30, 255));
}

#[test]
fn a_gradient_has_the_known_color_at_each_position() {
    let mut s = session(101, 8, Rgba8::white());
    let stops = json!([[0, "#000000"], [1, "#ffffff"]]);
    let line = json!({"points": [[0.5, 0], [100.5, 0]], "stops": stops, "method": "classic", "dither": false});
    run(&mut s, "retouch.gradient", line.clone());
    for x in 0..=100 {
        let c = px(&s, 0, x, 5);
        assert!((c.r as f64 - 2.55 * x as f64).abs() <= 0.51 && c.r == c.g && c.g == c.b, "{x}: {c:?}");
    }
    assert_eq!(px(&s, 0, 20, 3).r, 51);
    run(&mut s, "retouch.gradient", with(&line.to_string(), json!({"reverse": true})));
    assert_eq!(px(&s, 0, 20, 3).r, 204);
    // Half of the opacity in the middle, over white.
    run(&mut s, "retouch.gradient", with(&line.to_string(), json!({"stops": [[0, "#ffffff"]]})));
    run(&mut s, "retouch.gradient", with(&line.to_string(), json!({"stops": [[0, "#000000"]], "opacityStops": [[0, 100], [1, 0]]})));
    assert!(px(&s, 0, 50, 3).r.abs_diff(128) <= 1 && px(&s, 0, 0, 3).r == 0 && px(&s, 0, 100, 3).r == 255);
    // The dither changes a channel by one level at most, and the mean stays.
    run(&mut s, "retouch.gradient", with(&line.to_string(), json!({"dither": true})));
    let sum: i32 = (0..=100).flat_map(|x| (0..8).map(move |y| (x, y))).map(|(x, y)| px(&s, 0, x, y).r as i32).sum();
    assert!((sum as f64 / 808.0 - 127.5).abs() < 0.2, "{sum}");
    let e = s.dispatch("retouch.gradient", &json!({"points": [[5, 5]]})).unwrap_err();
    assert!(e.contains("`points`"), "{e}");
    let e = s.dispatch("retouch.gradient", &json!({"points": [[5, 5], [9, 9]], "preset": "nö"})).unwrap_err();
    assert!(e.contains("`preset`"), "{e}");
}

#[test]
fn a_gradient_layer_shows_the_same_pixels_and_goes_into_the_project_file() {
    let p = json!({"points": [[10, 8], [60, 40]], "style": "diamond", "stops": [[0, "#102030", 0.3], [0.6, "#ff8800"], [1, "#00ff44"]], "opacityStops": [[0, 100], [1, 40]]});
    let mut s = session(80, 60, Rgba8::transparent());
    let r = run(&mut s, "retouch.gradientLayer", p.clone());
    let id = r["layer"].as_u64().unwrap() as u32;
    assert_eq!((s.doc.layers.len(), s.doc.layers[1].id, s.doc.active_layer), (2, id, 1));
    let live = s.v5.retouch.live_gradients[&id].surface(Bounds::new(0, 0, 80, 60));
    let mut painted = session(80, 60, Rgba8::transparent());
    run(&mut painted, "retouch.gradient", p);
    assert!(largest_error(&live, &painted.doc.layers[0].pixels).0 <= 1);
    // The colors are in the file, also if the session colors change.
    let mut loaded = State::default();
    loaded.load_chunks(&s.v5.retouch.save_chunks()).unwrap();
    assert_eq!(loaded.live_gradients[&id].surface(Bounds::new(0, 0, 80, 60)).data, live.data);
    assert!(State::default().load_chunks(&[crate::studio5::Chunk::new("gradients.json", vec![1, 2, 3])]).is_err());
    // A second call changes the same layer.
    run(&mut s, "retouch.gradientLayer", json!({"layer": id, "style": "radial"}));
    assert_eq!(s.doc.layers.len(), 2);
    s.undo();
    assert_eq!(s.v5.retouch.live_gradients[&id].surface(Bounds::new(0, 0, 80, 60)).data, live.data);
    s.undo();
    assert!(s.doc.layers.len() == 1 && s.v5.retouch.live_gradients.is_empty());
    assert!(s.dispatch("retouch.gradientLayer", &json!({"layer": 9999})).unwrap_err().contains("`layer`"));
}

#[test]
fn the_two_frequency_layers_give_exactly_the_original() {
    use crate::rt_core::color::{BlendMode, blend_channel};
    for method in ["gaussian", "median", "edgePreserving"] {
        let mut s = picture(90, 70);
        let old = s.doc.layers[0].pixels.clone_surface();
        let r = run(&mut s, "retouch.frequencySeparation", json!({"radius": 9, "method": method}));
        assert_eq!(s.doc.layers.len(), 3);
        assert_eq!(r["highLayer"], s.doc.layers[2].id);
        assert!(!s.doc.layers[0].flags.visible && s.doc.layers[2].blend == BlendMode::LinearLight);
        let (low, high) = (&s.doc.layers[1].pixels.data, &s.doc.layers[2].pixels.data);
        for (i, o) in old.data.iter().enumerate() {
            let sum = if i % 4 == 3 { low[i] } else { blend_channel(BlendMode::LinearLight, low[i], high[i]) };
            assert_eq!(sum, *o, "{method} {i}");
        }
        // The low layer is soft: two neighbors have almost the same color.
        let step = (10..60).map(|x| px(&s, 1, x, 30).b.abs_diff(px(&s, 1, x + 1, 30).b)).max().unwrap();
        assert!(method == "edgePreserving" || step < 40, "{method}: {step}");
        assert!(s.undo());
        assert_eq!((s.doc.layers.len(), s.doc.layers[0].flags.visible), (1, true));
    }
    let e = picture(9, 9).dispatch("retouch.frequencySeparation", &json!({"radius": 200, "method": "median"})).unwrap_err();
    assert!(e.contains("`radius`"), "{e}");
}

#[test]
fn the_dodge_and_burn_layers_do_not_change_the_picture() {
    use crate::rt_core::color::{BlendMode, blend_channel};
    for d in 0..=255 {
        assert_eq!(blend_channel(BlendMode::Overlay, d, 128), d);
        assert_eq!(blend_channel(BlendMode::SoftLight, d, 127), d);
    }
    let mut s = picture(20, 10);
    run(&mut s, "retouch.dodgeBurnLayers", json!({}));
    assert_eq!((s.doc.layers[1].blend, s.doc.layers[1].pixels.get_pixel(3, 3).r), (BlendMode::Overlay, 128));
    run(&mut s, "retouch.dodgeBurnLayers", json!({"method": "curves"}));
    assert_eq!(s.doc.layers.len(), 4);
    assert!(s.doc.layers[2..].iter().all(|l| l.has_mask && l.flags.mask_enabled && l.mask.data.iter().all(|m| *m == 0)));
    s.undo();
    s.undo();
    assert_eq!(s.doc.layers.len(), 1);
}

#[test]
fn skin_smoothing_removes_a_blotch_and_keeps_the_texture() {
    let mut s = session(120, 100, Rgba8::white());
    let value = |x: u32, y: u32| {
        let d = (x as f32 - 60.0).hypot(y as f32 - 50.0);
        let grain = if (x + y) % 2 == 0 { 4.0 } else { -4.0 };
        (14.0 * (-d * d / 60.0).exp(), grain)
    };
    for y in 0..100 {
        for x in 0..120 {
            let (blotch, grain) = value(x, y);
            let c = |v: f32| (v - blotch + grain) as u8;
            s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(c(214.0), c(164.0), c(136.0), 255));
        }
    }
    let old = s.doc.layers[0].pixels.clone_surface();
    let mean = |p: &Surface, x: u32, y: u32| (0..36).map(|i| p.get_pixel(x + i % 6, y + i / 6).g as f32).sum::<f32>() / 36.0;
    let grain = |p: &Surface| (30..90).map(|x| p.get_pixel(x, 50).g.abs_diff(p.get_pixel(x + 1, 50).g) as f32).sum::<f32>();
    run(&mut s, "retouch.skinSmoothing", json!({"amount": 100, "radius": 20, "edge": 20}));
    let new = &s.doc.layers[0].pixels;
    let (before, after) = (mean(&old, 5, 5) - mean(&old, 57, 47), mean(new, 5, 5) - mean(new, 57, 47));
    println!("skin smoothing: blotch {before} -> {after}, texture {} -> {}", grain(&old), grain(new));
    assert!(before > 10.0 && after < 0.5 * before, "{before} {after}");
    assert!(grain(new) > 0.9 * grain(&old));
    // A color that is not skin stays.
    let mut s = picture(40, 40);
    s.doc.layers[0].pixels.fill_rect(crate::rt_core::geom::Rect::new(0, 0, 40, 40), Rgba8::new(20, 60, 220, 255));
    s.doc.layers[0].pixels.set_pixel(20, 20, Rgba8::new(40, 80, 240, 255));
    assert_eq!(run(&mut s, "retouch.skinSmoothing", json!({"amount": 100}))["changedPixels"], 0);
}

#[test]
fn dust_removal_heals_small_spots_and_keeps_large_shapes() {
    let dust = [(20.0, 20.0, 2.0), (70.0, 30.0, 3.0), (110.0, 80.0, 1.0), (30.0, 90.0, 2.5)];
    let (mut s, mut clean) = spotted(140, 110, |x, y| dust.iter().any(|(u, v, r)| (x - u).hypot(y - v) <= *r));
    for p in [&mut s.doc.layers[0].pixels, &mut clean] {
        p.fill_rect(crate::rt_core::geom::Rect::new(80, 50, 20, 20), Rgba8::black());
    }
    let r = run(&mut s, "retouch.removeDust", json!({"maxSize": 8}));
    assert_eq!(r["spots"], 4);
    let (max, sum) = largest_error(&s.doc.layers[0].pixels, &clean);
    println!("dust removal: largest error {max}, sum {sum}");
    assert!(max <= 3, "{max}");
    let r = run(&mut s, "retouch.removeDust", json!({"maxSize": 8}));
    assert_eq!((r["spots"].as_u64(), r["changedPixels"].as_u64()), (Some(0), Some(0)));
}

#[test]
fn line_removal_gives_the_gradient_back() {
    let on_line = |x: f32, y: f32| x > 20.0 && x < 120.0 && ((y - 30.0) - 0.4 * (x - 20.0)).abs() < 1.5;
    let (mut s, clean) = spotted(140, 110, on_line);
    let r = run(&mut s, "retouch.removeLine", json!({"points": [[17, 28.8], [123, 71.2]], "width": 8, "diffusion": 7}));
    let (max, sum) = largest_error(&s.doc.layers[0].pixels, &clean);
    println!("line removal: largest error {max}, sum {sum}, {r}");
    assert!(max <= 4, "{max}");
    assert!(s.dispatch("retouch.removeLine", &json!({"points": [[5, 5]]})).unwrap_err().contains("`points`"));
}

#[test]
fn whitening_changes_yellow_teeth_and_not_the_lips() {
    let (tooth, lip) = (Rgba8::new(226, 208, 160, 255), Rgba8::new(176, 60, 66, 255));
    let mut s = session(60, 40, tooth);
    s.doc.layers[0].pixels.fill_rect(crate::rt_core::geom::Rect::new(0, 20, 60, 20), lip);
    run(&mut s, "retouch.whiten", json!({"region": [[10, 5], [50, 5], [50, 35], [10, 35]], "amount": 80, "feather": 0}));
    let c = px(&s, 0, 30, 12);
    assert!((c.r as i32 - c.b as i32) < 40 && c.b > 185, "{c:?}");
    let l = px(&s, 0, 30, 30);
    assert!(l.r.abs_diff(lip.r) <= 2 && l.g.abs_diff(lip.g) <= 2 && l.b.abs_diff(lip.b) <= 2, "{l:?}");
    assert_eq!(px(&s, 0, 5, 12), tooth);
}

#[test]
fn content_aware_move_moves_the_object_and_fills_the_old_place() {
    let ball = |x: f32, y: f32| (x - 45.0).hypot(y - 50.0) < 8.0;
    let region = json!({"region": [[33, 38], [57, 38], [57, 62], [33, 62]], "offset": [60, 0], "diffusion": 7});
    let (mut s, clean) = spotted(150, 110, ball);
    run(&mut s, "retouch.contentAwareMove", region.clone());
    let blue = px(&s, 0, 105, 50);
    assert!(blue.b > 180 && blue.r < 120, "the object is at the new place: {blue:?}");
    let (a, b) = (px(&s, 0, 45, 50), clean.get_pixel(45, 50));
    assert!(a.r.abs_diff(b.r) <= 6 && a.g.abs_diff(b.g) <= 6 && a.b.abs_diff(b.b) <= 6, "{a:?} {b:?}");
    let (mut s, _) = spotted(150, 110, ball);
    run(&mut s, "retouch.contentAwareMove", with(&region.to_string(), json!({"mode": "extend"})));
    assert_eq!(px(&s, 0, 45, 50), Rgba8::new(20, 10, 200, 255));
    assert!(px(&s, 0, 105, 50).b > 180);
}

#[test]
fn the_mixer_brush_lays_paint_and_mixes_it_with_the_canvas() {
    let stroke = json!({"points": [[20, 20], [60, 20]], "size": 16, "hardness": 100, "color": "#fadc28"});
    let blue = Rgba8::new(30, 60, 200, 255);
    // A dry canvas and a full brush give the color of the paint.
    let mut s = session(100, 40, blue);
    let r = run(&mut s, "retouch.mixerBrush", with(&stroke.to_string(), json!({"wet": 0, "load": 100})));
    let c = px(&s, 0, 22, 20);
    assert!(c.r.abs_diff(250) <= 3 && c.g.abs_diff(220) <= 3 && c.b.abs_diff(40) <= 6, "{c:?}");
    assert!(r["reservoir"].as_f64().unwrap() > 95.0);
    // Wet blue paint and yellow paint give green.
    let mut s = session(100, 40, blue);
    run(&mut s, "retouch.mixerBrush", with(&stroke.to_string(), json!({"points": [[40, 20]], "wet": 50, "mix": 50, "load": 100})));
    // One dab with the mix 50 % is the paint of both colors in equal parts.
    let c = px(&s, 0, 40, 20);
    assert!(c.r.abs_diff(106) <= 2 && c.g.abs_diff(157) <= 2 && c.b.abs_diff(76) <= 2, "{c:?}");
    // A small load ends before the stroke does.
    let mut s = session(100, 40, blue);
    let r = run(&mut s, "retouch.mixerBrush", with(&stroke.to_string(), json!({"wet": 0, "load": 10})));
    assert_eq!(r["reservoir"], 0.0);
    assert_eq!(px(&s, 0, 62, 20), blue);
    // Paint with the color of the canvas changes nothing.
    let mut s = session(100, 40, blue);
    assert_eq!(run(&mut s, "retouch.mixerBrush", with(&stroke.to_string(), json!({"color": "#1e3cc8"})))["changedPixels"], 0);
}

#[test]
fn the_art_history_brush_paints_only_colors_of_the_source() {
    for style in mixer::ART_STYLES {
        let mut s = session(90, 70, Rgba8::new(200, 30, 60, 255));
        run(&mut s, "retouch.setHistorySource", json!({}));
        s.doc.layers[0].pixels.fill_rect(crate::rt_core::geom::Rect::new(0, 0, 90, 70), Rgba8::white());
        let p = json!({"points": [[30, 30], [60, 40]], "size": 6, "hardness": 100, "area": 20, "style": style});
        let r = run(&mut s, "retouch.artHistoryBrush", p.clone());
        assert!(r["changedPixels"].as_u64().unwrap() > 50, "{style}: {r}");
        // Each pixel is a mix of white and the color of the source.
        for c in s.doc.layers[0].pixels.data.chunks(4) {
            let t = (255 - c[1] as i32) as f32 / 225.0;
            assert!((255.0 - 55.0 * t - c[0] as f32).abs() <= 2.0 && (255.0 - 195.0 * t - c[2] as f32).abs() <= 2.0, "{style}: {c:?}");
        }
        let first = s.doc.layers[0].pixels.data.clone();
        s.undo();
        run(&mut s, "retouch.artHistoryBrush", p);
        assert_eq!(s.doc.layers[0].pixels.data, first, "{style}: a second run gives the same result");
    }
}

/// Time of one update of each tool on a layer with 1920 x 1080 pixels and a brush with 100 px.
/// Run it with `cargo test --release --lib studio5::retouch -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, not a check"]
fn measure_all_tools() {
    for e in ENTRIES.iter().filter(|e| matches!(e.run, Run::Stroke(_))) {
        let mut s = picture(1920, 1080);
        run(&mut s, "retouch.setHistorySource", json!({}));
        let c = s.doc.layers[0].pixels.data.clone();
        s.doc.layers[0].pixels.data.copy_from_slice(&c.iter().rev().copied().collect::<Vec<_>>());
        s.doc.layers[0].pixels.data.chunks_exact_mut(4).for_each(|p| p[3] = 255);
        let region = json!({"size": 100, "source": [400, 300], "region": [[600, 500], [700, 500], [700, 600], [600, 600]]});
        let start = std::time::Instant::now();
        let mut stroke = Stroke::begin(&mut s, e.id, &region).unwrap();
        let begin = start.elapsed();
        let (mut worst, start, n) = (std::time::Duration::ZERO, std::time::Instant::now(), 60);
        for i in 0..n {
            let t = std::time::Instant::now();
            // 16 pixels for each update is a fast movement: 960 pixels in one second.
            stroke.add(&mut s, Sample::new(600.0 + 16.0 * i as f64, 540.0 + 60.0 * (i as f64 * 0.2).sin())).unwrap();
            worst = worst.max(t.elapsed());
        }
        let mean = start.elapsed() / n;
        let start = std::time::Instant::now();
        stroke.finish(&mut s).unwrap();
        println!("{:28} begin {:7.2?}  mean {:7.2?}  worst {:7.2?}  finish {:7.2?}", e.id, begin, mean, worst, start.elapsed());
    }
}
