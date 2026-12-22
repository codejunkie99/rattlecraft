//! Tests of complete strokes, commands and brush files.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use super::brush::*;
use super::commands::read_brushes;
use super::pen::PenSample;
use super::stroke::{Stroke, StrokeOptions, Tool, paint_stroke};
use super::symmetry::{Symmetry, SymmetryMode};
use super::tip::{Pattern, TipImage};
use super::{abr, library, preview};
use crate::io_policy::IoPolicy;
use crate::rt_core::color::{BitDepth, BlendMode, Rgba8};
use crate::rt_core::doc::Document;
use crate::rt_core::raster::Mask8;
use crate::session::StudioSession;
use crate::studio5::compositor::composite_output;
use crate::studio5::deep::{self, DeepBuffer};
use crate::studio5::descriptor::{Descriptor, Item};

fn session(w: u32, h: u32, color: Rgba8) -> StudioSession {
    StudioSession::new_blank("Test", w, h, color)
}

fn empty(w: u32, h: u32) -> StudioSession {
    session(w, h, Rgba8::transparent())
}

/// A session that can use only its own new folder.
fn with_files(name: &str, w: u32, h: u32) -> (StudioSession, PathBuf) {
    let dir = std::env::temp_dir().join(format!("rattlecraft-stylus-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = empty(w, h);
    s.io = IoPolicy::confined(&dir, &dir).unwrap();
    (s, dir)
}

fn run(s: &mut StudioSession, id: &str, params: Value) -> Value {
    s.dispatch(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn line(points: &[(f32, f32)]) -> Vec<PenSample> {
    points.iter().enumerate().map(|(i, p)| PenSample::pen(p.0, p.1, 1.0, i as f64 * 8.0)).collect()
}

fn pixels(s: &StudioSession) -> Vec<u8> {
    let l = &s.doc.layers[s.active_layer_idx()];
    assert_eq!((l.offset_x, l.offset_y, l.pixels.w, l.pixels.h), (0, 0, s.doc.w, s.doc.h));
    l.pixels.data.clone()
}

fn alpha(s: &StudioSession) -> Vec<u8> {
    pixels(s).chunks_exact(4).map(|p| p[3]).collect()
}

fn paint(s: &mut StudioSession, brush: Brush, options: StrokeOptions, points: &[(f32, f32)]) {
    paint_stroke(s, Arc::new(brush), options, &line(points)).unwrap();
}

#[test]
fn a_hard_dab_covers_the_area_of_a_circle() {
    for (size, x) in [(40.0f32, 50.0f32), (9.0, 50.3), (61.5, 49.77)] {
        let mut s = empty(100, 100);
        paint(&mut s, Brush::round(size, 100.0), StrokeOptions::default(), &[(x, 50.0)]);
        let area: f32 = alpha(&s).iter().map(|a| *a as f32 / 255.0).sum();
        let exact = std::f32::consts::PI * size * size / 4.0;
        assert!((area - exact).abs() < exact * 0.01 + 0.5, "{size}: {area} instead of {exact}");
    }
}

#[test]
fn opacity_limits_the_stroke_and_flow_limits_a_dab() {
    let middle = |opacity: f32, flow: f32| {
        let mut s = empty(100, 60);
        let b = Brush { opacity, flow, ..Brush::round(20.0, 100.0) };
        let o = StrokeOptions { linear: true, ..StrokeOptions::default() };
        paint(&mut s, b, o, &[(20.0, 30.0), (80.0, 30.0), (20.0, 30.0), (80.0, 30.0), (20.0, 30.0)]);
        alpha(&s)[30 * 100 + 50]
    };
    assert_eq!(middle(100.0, 100.0), 255);
    let full = middle(50.0, 100.0);
    assert!((127..=128).contains(&full), "{full}");
    let (low, high) = (middle(50.0, 3.0), middle(50.0, 30.0));
    assert!(low > 10 && low < high && high <= 128, "{low} {high}");
}

#[test]
fn the_pixels_do_not_depend_on_the_split_into_calls() {
    let lib = library::built_in();
    let samples: Vec<PenSample> = (0..60)
        .map(|i| {
            let t = i as f32 / 59.0;
            PenSample::pen(15.0 + 130.0 * t, 50.0 + 25.0 * (t * 9.0).sin(), 0.2 + 0.8 * t, i as f64 * 7.0)
        })
        .collect();
    for name in ["Hard Round Pressure Size", "Grunge", "Oil Flat", "Oil Mixer", "Watercolor Round", "Airbrush Fine", "Leaves", "Brush Pen"] {
        let brush = lib.get(name).unwrap().clone();
        let run = |sizes: &[usize], live: bool| {
            let mut s = session(160, 100, Rgba8::new(200, 180, 90, 255));
            let o =
                StrokeOptions { live, predict_ms: if live { 20.0 } else { 0.0 }, color: Rgba8::new(20, 60, 160, 255), ..StrokeOptions::default() };
            let mut stroke = Stroke::begin(&mut s, brush.clone(), o).unwrap();
            let (mut at, mut i) = (0, 0);
            while at < samples.len() {
                let n = sizes[i % sizes.len()].min(samples.len() - at);
                stroke.add(&mut s, &samples[at..at + n]).unwrap();
                at += n;
                i += 1;
            }
            let report = stroke.finish(&mut s).unwrap();
            (pixels(&s), report)
        };
        let whole = run(&[60], false);
        assert!(whole.1.changed, "{name}");
        assert!(whole == run(&[1], false), "{name}: single samples");
        assert!(whole == run(&[7, 2, 19], true), "{name}: with a live preview");
    }
}

#[test]
fn a_stroke_is_one_undo_step_and_cancel_restores_the_document() {
    let mut s = session(80, 60, Rgba8::new(90, 120, 30, 255));
    let original = pixels(&s);
    let brush = Arc::new(Brush::round(16.0, 50.0));
    let mut stroke = Stroke::begin(&mut s, brush.clone(), StrokeOptions { live: true, ..StrokeOptions::default() }).unwrap();
    stroke.add(&mut s, &line(&[(10.0, 10.0), (40.0, 30.0), (70.0, 50.0)])).unwrap();
    assert_ne!(pixels(&s), original);
    stroke.cancel(&mut s);
    assert_eq!(pixels(&s), original);
    assert!(!s.undo(), "a cancelled stroke has no history step");

    paint_stroke(&mut s, brush, StrokeOptions::default(), &line(&[(10.0, 10.0), (70.0, 50.0)])).unwrap();
    let painted = pixels(&s);
    assert_ne!(painted, original);
    assert!(s.undo());
    assert_eq!(pixels(&s), original);
    assert!(s.redo());
    assert_eq!(pixels(&s), painted);
    assert!(s.undo() && !s.undo());
}

#[test]
fn selection_and_locks_protect_the_pixels() {
    let mut s = empty(80, 60);
    s.doc.has_selection = true;
    s.doc.selection = Mask8::new(80, 60, 0);
    for y in 0..60 {
        for x in 0..40 {
            s.doc.selection.set(x, y, 255);
        }
    }
    let across = [(5.0, 30.0), (75.0, 30.0)];
    paint(&mut s, Brush::round(20.0, 60.0), StrokeOptions::default(), &across);
    let a = alpha(&s);
    assert!((0..60).all(|y| a[y * 80 + 40..y * 80 + 80].iter().all(|v| *v == 0)));
    assert_eq!(a[30 * 80 + 20], 255);

    s.doc.has_selection = false;
    let i = s.active_layer_idx();
    s.doc.layers[i].flags.alpha_lock = true;
    let red = StrokeOptions { color: Rgba8::new(255, 0, 0, 255), ..StrokeOptions::default() };
    paint(&mut s, Brush::round(30.0, 100.0), red.clone(), &across);
    assert_eq!(alpha(&s), a);
    let p = pixels(&s);
    assert_eq!(p[(30 * 80 + 20) * 4..][..4], [255, 0, 0, 255]);

    s.doc.layers[i].flags.alpha_lock = false;
    s.doc.layers[i].flags.locked_all = true;
    let e = paint_stroke(&mut s, Arc::new(Brush::default()), red, &line(&across)).unwrap_err();
    assert!(e.contains("locked"), "{e}");
    assert_eq!(pixels(&s), p);
}

#[test]
fn tools_and_modes_change_the_expected_pixels() {
    let across = [(5.0, 30.0), (75.0, 30.0)];
    let at = |s: &StudioSession, x: usize, y: usize| <[u8; 4]>::try_from(&pixels(s)[(y * 80 + x) * 4..][..4]).unwrap();
    let mut s = empty(80, 60);
    let color = |r, g, b| StrokeOptions { color: Rgba8::new(r, g, b, 255), ..StrokeOptions::default() };
    paint(&mut s, Brush::round(15.0, 0.0), StrokeOptions { tool: Tool::Pencil, ..color(200, 10, 10) }, &across);
    assert!(alpha(&s).iter().all(|a| *a == 0 || *a == 255));
    assert_eq!(at(&s, 40, 30), [200, 10, 10, 255]);

    let behind = Brush { mode: PaintMode::Behind, ..Brush::round(40.0, 100.0) };
    paint(&mut s, behind, color(0, 0, 250), &across);
    assert_eq!((at(&s, 40, 30), at(&s, 40, 14)), ([200, 10, 10, 255], [0, 0, 250, 255]));

    paint(&mut s, Brush { mode: PaintMode::Blend(BlendMode::Multiply), ..Brush::round(20.0, 100.0) }, color(0, 255, 255), &across);
    assert_eq!(at(&s, 40, 30), [0, 10, 10, 255]);

    paint(&mut s, Brush::round(20.0, 100.0), StrokeOptions { tool: Tool::Eraser, ..color(0, 0, 0) }, &across);
    assert_eq!((at(&s, 40, 30)[3], at(&s, 40, 14)[3]), (0, 255));
    paint(&mut s, Brush { mode: PaintMode::Clear, opacity: 50.0, ..Brush::round(60.0, 100.0) }, color(0, 0, 0), &across);
    let half = at(&s, 40, 14);
    assert!((127..=128).contains(&half[3]) && half[2] == 250, "{half:?}");
}

#[test]
fn symmetry_paints_exact_copies() {
    let mut s = empty(120, 80);
    let o = StrokeOptions { symmetry: Symmetry { mode: SymmetryMode::Dual, ..Symmetry::default() }, ..StrokeOptions::default() };
    paint(&mut s, Brush::round(9.0, 80.0), o, &[(15.3, 12.1), (40.0, 30.0), (20.0, 35.0)]);
    let a = alpha(&s);
    for y in 0..80 {
        for x in 0..120 {
            let v = a[y * 120 + x];
            assert!(v.abs_diff(a[y * 120 + 119 - x]) <= 1 && v.abs_diff(a[(79 - y) * 120 + x]) <= 1, "{x} {y}");
        }
    }
    assert!(a.contains(&255));

    let area = |mode, count| {
        let mut s = empty(200, 200);
        let symmetry = Symmetry { mode, count, ..Symmetry::default() };
        paint(&mut s, Brush::round(10.0, 100.0), StrokeOptions { symmetry, ..StrokeOptions::default() }, &[(150.0, 112.0)]);
        alpha(&s).iter().map(|v| *v as f32).sum::<f32>()
    };
    let one = area(SymmetryMode::Off, 6);
    for (mode, count, copies) in [
        (SymmetryMode::Vertical, 6, 2.0),
        (SymmetryMode::Horizontal, 6, 2.0),
        (SymmetryMode::Dual, 6, 4.0),
        (SymmetryMode::Radial, 2, 2.0),
        (SymmetryMode::Radial, 5, 5.0),
        (SymmetryMode::Radial, 12, 12.0),
        (SymmetryMode::Mandala, 3, 6.0),
        (SymmetryMode::Mandala, 4, 8.0),
    ] {
        let n = area(mode, count) / one;
        assert!((n - copies).abs() < 0.02 * copies, "{mode:?} {count}: {n} copies");
    }
}

#[test]
fn masks_channels_and_the_selection_are_targets() {
    let mut s = session(80, 60, Rgba8::new(10, 20, 30, 255));
    let points = json!([[10, 30], [70, 30]]);
    run(&mut s, "paint.stroke", json!({"points": points, "size": 20, "target": "selection", "color": "#ffffff"}));
    assert!(s.doc.has_selection);
    assert_eq!((s.doc.selection.get(40, 30), s.doc.selection.get(40, 5)), (255, 0));
    assert!(s.undo());
    assert!(!s.doc.has_selection);

    run(&mut s, "paint.stroke", json!({"points": points, "size": 20, "target": "red", "color": "#ffffff"}));
    assert_eq!(pixels(&s)[(30 * 80 + 40) * 4..][..4], [255, 20, 30, 255]);

    let e = s.dispatch("paint.stroke", &json!({"points": points, "target": "layerMask"})).unwrap_err();
    assert!(e.contains("mask"), "{e}");
    let i = s.active_layer_idx();
    s.doc.layers[i].has_mask = true;
    s.doc.layers[i].mask = Mask8::new(80, 60, 255);
    run(&mut s, "paint.stroke", json!({"points": points, "size": 20, "target": "layerMask", "color": "#000000"}));
    assert_eq!((s.doc.layers[i].mask.get(40, 30), s.doc.layers[i].mask.get(40, 5)), (0, 255));

    s.alpha_channels.push(crate::studio_pro3::AlphaChannel { name: "Spot".into(), mask: Mask8::new(80, 60, 0), visible: true, tint: Rgba8::black() });
    let n = s.alpha_channels.len() - 1;
    run(&mut s, "paint.stroke", json!({"points": points, "size": 20, "target": "channel", "channel": n, "color": "#ffffff"}));
    assert_eq!((s.alpha_channels[n].mask.get(40, 30), s.alpha_channels[n].mask.get(40, 5)), (255, 0));
    assert!(s.dispatch("paint.stroke", &json!({"points": points, "target": "channel", "channel": 900})).is_err());
}

#[test]
fn a_command_with_an_error_changes_nothing() {
    let mut s = empty(50, 50);
    let before = pixels(&s);
    let count = s.v5.stylus.library().len();
    for (id, p, word) in [
        ("paint.stroke", json!({}), "points"),
        ("paint.stroke", json!({"points": []}), "empty"),
        ("paint.stroke", json!({"points": [[1, 2, 7]]}), "pressure"),
        ("paint.stroke", json!({"points": [[1, 2]], "brush": "No such brush"}), "No such brush"),
        ("paint.stroke", json!({"points": [[1, 2]], "size": 0}), "size"),
        ("paint.stroke", json!({"points": [[1, 2]], "tool": "spoon"}), "tool"),
        ("paint.symmetry", json!({"mode": "radial", "count": 1}), "count"),
        ("paint.pressureCurve", json!({"points": [[0, 1], [1, 0]]}), "decrease"),
        ("brush.select", json!({}), "brush"),
        ("brush.delete", json!({"brush": "No such brush"}), "No such brush"),
        ("brush.rename", json!({"brush": "Chalk", "name": "Leaves"}), "exists"),
        ("brush.settings", json!({"unknown": 1}), "unknown"),
        ("brush.import", json!({}), "path"),
        ("paint.replay", json!({}), "path"),
    ] {
        let e = s.dispatch(id, &p).unwrap_err();
        assert!(e.contains(word), "{id}: {e}");
    }
    assert_eq!(pixels(&s), before);
    assert_eq!(s.v5.stylus.library().len(), count);
    assert!(!s.undo());
}

#[test]
fn presets_stay_on_undo_and_on_a_new_document() {
    let mut s = empty(40, 40);
    run(&mut s, "brush.select", json!({"brush": "Chalk"}));
    run(&mut s, "brush.settings", json!({"size": 21, "scatter": {"amount": 50}}));
    run(&mut s, "brush.new", json!({"name": "Kreide é", "group": "Eigene"}));
    run(&mut s, "paint.pressureCurve", json!({"preset": "firm"}));
    run(&mut s, "paint.symmetry", json!({"mode": "mandala", "count": 5, "center": [3, 4]}));
    run(&mut s, "paint.stroke", json!({"points": "5,5 30,30,0.5"}));
    let check = |s: &StudioSession| {
        let st = &s.v5.stylus;
        let b = st.library().get("Kreide é").cloned().unwrap();
        assert_eq!((b.size, b.scatter.enabled, b.scatter.amount), (21.0, true, 50.0));
        assert_eq!((st.brush().name.as_str(), st.curve().name(), st.symmetry.mode), ("Kreide é", "firm", SymmetryMode::Mandala));
    };
    assert!(s.undo());
    check(&s);
    assert_eq!(s.v5.stylus.symmetry.center, Some((3.0, 4.0)));
    s.replace_document(Document::new(20, 20, Rgba8::white()), "New", None);
    check(&s);
    assert_eq!(s.v5.stylus.symmetry.center, None);
}

#[test]
fn preset_commands_change_the_library() {
    let mut s = empty(40, 40);
    let count = run(&mut s, "brush.list", json!({}))["count"].as_u64().unwrap();
    run(&mut s, "brush.newGroup", json!({"group": "A"}));
    run(&mut s, "brush.move", json!({"brush": "Chalk", "group": "A"}));
    run(&mut s, "brush.rename", json!({"brush": "Chalk", "name": "Chalk B"}));
    run(&mut s, "brush.renameGroup", json!({"group": "A", "name": "B"}));
    let lib = s.v5.stylus.library();
    assert_eq!(lib.iter().find(|(_, b)| b.name == "Chalk B").unwrap().0, "B");
    assert_eq!(run(&mut s, "brush.deleteGroup", json!({"group": "B"}))["deleted"], 1);
    run(&mut s, "brush.delete", json!({"brush": "Leaves"}));
    assert_eq!(s.v5.stylus.library().len() as u64, count - 2);
    assert_eq!(run(&mut s, "brush.reset", json!({}))["count"], count);

    // A brush from the dark pixels of the layer.
    run(&mut s, "paint.stroke", json!({"points": [[20, 12]], "size": 10, "color": "#000000"}));
    let d = run(&mut s, "brush.define", json!({"name": "Dot"}));
    assert_eq!(d["brush"]["tip"]["type"], "sampled");
    assert_eq!(d["brush"]["size"], 10.0);
}

#[test]
fn the_old_commands_keep_their_results() {
    let mut s = empty(20, 20);
    assert_eq!(run(&mut s, "view.cycleSymmetry", json!({}))["mode"], "Sym: V");
    assert_eq!(s.v5.stylus.symmetry.mode, SymmetryMode::Vertical);
    for _ in 0..4 {
        run(&mut s, "view.cycleSymmetry", json!({}));
    }
    assert_eq!((s.v5.stylus.symmetry.mode, s.v5.stylus.symmetry.count), (SymmetryMode::Radial, 8));
    assert_eq!(run(&mut s, "view.cyclePressureCurve", json!({}))["mode"], "Pen: Firm");
    assert_eq!(s.v5.stylus.curve().name(), "firm");
    run(&mut s, "paint.symmetry", json!({"mode": "off"}));
    assert_eq!(s.symmetry_mode.label(), "Sym: Off");
}

#[test]
fn a_recording_paints_the_same_pixels_again() {
    let (mut s, dir) = with_files("replay", 120, 80);
    run(&mut s, "paint.record", json!({"action": "start"}));
    run(&mut s, "brush.select", json!({"brush": "Ink Splatter"}));
    s.foreground = Rgba8::new(40, 80, 200, 255);
    run(&mut s, "paint.stroke", json!({"points": [[10, 10, 0.2, 0], [60, 40, 0.9, 30], [100, 70, 0.5, 55]], "size": 30, "seed": 9}));
    run(&mut s, "paint.stroke", json!({"points": [[100, 10], [20, 70]], "brush": "Nib Pen", "symmetry": "vertical"}));
    let saved = run(&mut s, "paint.saveRecording", json!({"path": "pen.jsonl"}));
    assert_eq!((&saved["strokes"], &saved["samples"]), (&json!(2), &json!(5)));
    let info = run(&mut s, "paint.penInfo", json!({}));
    assert_eq!(info["total"]["samples"], 5);

    let mut t = empty(120, 80);
    t.io = IoPolicy::confined(&dir, &dir).unwrap();
    run(&mut t, "paint.replay", json!({"path": "pen.jsonl"}));
    assert_eq!(pixels(&t), pixels(&s));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn files_go_through_import_and_export() {
    let (mut s, dir) = with_files("files", 40, 40);
    let r = run(&mut s, "presets.exportAbr", json!({}));
    assert_eq!((&r["ok"], &r["brushes"]), (&json!(true), &json!(s.v5.stylus.library().len())));
    assert!(dir.join("rattlecraft.abr").is_file());
    run(&mut s, "brush.export", json!({"path": "all.json"}));
    let original = s.v5.stylus.library();
    for file in ["rattlecraft.abr", "all.json"] {
        run(&mut s, "brush.deleteGroup", json!({"group": "Inks"}));
        let r = run(&mut s, "brush.import", json!({"path": file, "group": "Copies"}));
        assert_eq!(r["imported"].as_u64().unwrap() as usize, original.len(), "{file}");
        run(&mut s, "brush.reset", json!({}));
    }
    // The JSON file has all settings and all images.
    let bytes = std::fs::read(dir.join("all.json")).unwrap();
    let back = read_brushes(&bytes, "all").unwrap();
    for ((group, a), (g, b)) in original.iter().zip(&back.brushes) {
        assert!(Some(group) == g.as_deref() && **a == *b, "{}", a.name);
    }
    let p = run(&mut s, "brush.preview", json!({"brush": "Oil Flat"}));
    assert_eq!((&p["width"], &p["height"]), (&json!(320), &json!(96)));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_abr_file_keeps_the_settings_of_all_built_in_brushes() {
    let lib = library::built_in();
    let list: Vec<(&str, &Arc<Brush>)> = lib.iter().collect();
    let (bytes, _) = abr::write(&list).unwrap();
    let back = abr::read(&bytes, "x").unwrap();
    assert_eq!(back.warnings, Vec::<String>::new());
    assert_eq!(back.brushes.len(), list.len());
    for ((_, a), (_, b)) in list.iter().zip(&back.brushes) {
        let n = &a.name;
        assert_eq!((n, a.size, a.angle, a.roundness, a.spacing), (&b.name, b.size, b.angle, b.roundness, b.spacing));
        assert_eq!((a.opacity, a.flow, a.mode), (b.opacity, b.flow, b.mode), "{n}");
        assert_eq!((a.shape, a.scatter, a.color, a.transfer), (b.shape, b.scatter, b.color, b.transfer), "{n}");
        assert_eq!((a.wet_edges, a.noise, a.build_up), (b.wet_edges, b.noise, b.build_up), "{n}");
        assert!((a.smoothing.amount - b.smoothing.amount).abs() < 0.3, "{n}");
        assert!(a.texture == b.texture && a.dual == b.dual, "{n}");
        match (&a.tip, &b.tip) {
            (Tip::Sampled(x), Tip::Sampled(y)) => assert!(*x.images[0] == *y.images[0], "{n}"),
            (Tip::Round { hardness: x }, Tip::Round { hardness: y }) => assert_eq!(x, y),
            (Tip::Bristle(_) | Tip::Erodible(_), Tip::Sampled(_)) => {}
            t => panic!("{n}: {} became {}", t.0.kind(), t.1.kind()),
        }
    }
}

/// A small file with a round tip, a bitmap with 16 bits, a texture and a second tip.
fn small_abr() -> Vec<u8> {
    let image = |bits: u8| {
        let v: Vec<u16> = (0..120u32).map(|i| (i * 547 % 65536) as u16).collect();
        let image = if bits == 16 { TipImage::new16(12, 10, v) } else { TipImage::new8(12, 10, v.iter().map(|v| (v >> 8) as u8).collect()) };
        image.unwrap()
    };
    let sampled = |i| Tip::Sampled(SampledTip { images: vec![Arc::new(i)], ranks: Vec::new() });
    let pattern = Pattern::new("Näpfe", 5, 4, (0..20).map(|i| i * 12).collect()).unwrap();
    let a = Arc::new(Brush { name: "Rund".into(), ..Brush::round(12.0, 40.0) });
    let b = Arc::new(Brush {
        name: "Körnung 筆".into(),
        tip: sampled(image(16)),
        texture: Texture { enabled: true, pattern: Some(Arc::new(pattern)), ..Texture::default() },
        dual: DualBrush { enabled: true, tip: sampled(image(8)), ..DualBrush::default() },
        ..Brush::default()
    });
    abr::write(&[("", &a), ("", &b)]).unwrap().0
}

#[test]
fn damaged_abr_files_do_not_stop_the_program() {
    let bytes = small_abr();
    let full = abr::read(&bytes, "x").unwrap();
    assert_eq!(full.brushes[1].1.name, "Körnung 筆");
    assert_eq!(full.brushes[1].1.texture.pattern.as_ref().unwrap().name, "Näpfe");
    let check = |d: &[u8]| {
        if let Ok(r) = abr::read(d, "x") {
            assert!(!r.brushes.is_empty());
            r.brushes.iter().for_each(|b| b.1.validate().unwrap());
        }
    };
    for n in 0..bytes.len() {
        check(&bytes[..n]);
    }
    let mut d = bytes.clone();
    for i in 0..bytes.len() {
        for mask in [0xff, 0x01, 0x80] {
            d[i] ^= mask;
            check(&d);
            d[i] = bytes[i];
        }
    }
}

fn words(v: &[i32]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_be_bytes()).collect()
}

fn shorts(v: &[i16]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_be_bytes()).collect()
}

#[test]
fn old_abr_versions_have_the_expected_tips() {
    let round = [shorts(&[1, 1, 1]), words(&[14, 0]), shorts(&[25, 37, 60, -30, 45])].concat();
    let r = abr::read(&round, "alt").unwrap();
    let b = &r.brushes[0].1;
    assert_eq!((b.size, b.roundness, b.angle, b.spacing, &b.tip), (37.0, 60.0, -30.0, 25.0, &Tip::Round { hardness: 45.0 }));

    let name: Vec<u8> = "Fleck\0".encode_utf16().flat_map(u16::to_be_bytes).collect();
    let body = [
        words(&[0]),
        shorts(&[40]),
        words(&[6]),
        name,
        vec![1],
        shorts(&[0, 0, 2, 3]),
        words(&[0, 0, 2, 3]),
        shorts(&[8]),
        vec![1],
        // Two rows: three times 200, then 1, 2, 3.
        shorts(&[2, 4]),
        vec![0xfe, 200, 2, 1, 2, 3],
    ]
    .concat();
    let file = [shorts(&[2, 1, 2]), words(&[body.len() as i32]), body].concat();
    let r = abr::read(&file, "alt").unwrap();
    let b = &r.brushes[0].1;
    let Tip::Sampled(t) = &b.tip else { panic!("{:?}", b.tip) };
    assert_eq!((b.name.as_str(), b.spacing, b.size), ("Fleck", 40.0, 3.0));
    assert_eq!((t.images[0].width(), t.images[0].height(), t.images[0].to_vec8()), (3, 2, vec![200, 200, 200, 1, 2, 3]));
    for n in 0..file.len() {
        assert!(abr::read(&file[..n], "alt").is_err(), "{n}");
    }
}

#[test]
fn the_early_block_format_and_groups_are_readable() {
    let id = b"$12345678-1234-1234-1234-123456789abc".to_vec();
    let item = [id, vec![0; 10], words(&[0, 0, 2, 2]), shorts(&[16]), vec![0], shorts(&[0x0102, 0x0304, 0x0506, 0x7fff])].concat();
    let mut samp = [words(&[item.len() as i32]), item].concat();
    samp.resize(samp.len().next_multiple_of(4), 0);
    let file = [shorts(&[6, 1]), b"8BIMsamp".to_vec(), words(&[samp.len() as i32]), samp].concat();
    let r = abr::read(&file, "Satz").unwrap();
    let Tip::Sampled(t) = &r.brushes[0].1.tip else { panic!() };
    assert_eq!((r.brushes[0].1.name.as_str(), t.images[0].bits(), t.images[0].values()), ("Satz 1", 16, &[0x0102, 0x0304, 0x0506, 0x7fff][..]));

    let entry = |class: &str| Item::Descriptor(Descriptor::new(class));
    let group = Item::Descriptor(Descriptor::new("Grup").with("Nm  ", Item::Text("Tusche".into())));
    let tree = Descriptor::new("null").with("hierarchy", Item::List(vec![group, entry("preset"), entry("groupEnd"), entry("preset")]));
    let mut data = Vec::new();
    tree.write_versioned(&mut data);
    let mut file = small_abr();
    file[1] = 10;
    file.extend_from_slice(b"8BIMphry");
    file.extend(words(&[data.len() as i32]));
    file.extend(data);
    let r = abr::read(&file, "x").unwrap();
    assert_eq!(r.brushes.iter().map(|b| b.0.as_deref()).collect::<Vec<_>>(), [Some("Tusche"), None]);
}

#[test]
fn a_file_without_brushes_gives_an_error() {
    for d in [vec![], shorts(&[1, 0]), shorts(&[6, 2]), shorts(&[3, 1]), shorts(&[99]), b"8BPS".to_vec(), b"hello world".to_vec(), b"{}".to_vec()] {
        assert!(read_brushes(&d, "x").is_err(), "{d:?}");
    }
}

#[test]
fn gimp_brushes_have_the_expected_tips() {
    let gbr = |name: &str, w: i32, h: i32, depth: i32, data: &[u8]| {
        let name = [name.as_bytes(), &[0]].concat();
        [words(&[28 + name.len() as i32, 2, w, h, depth]), b"GIMP".to_vec(), words(&[20]), name, data.to_vec()].concat()
    };
    let gray = gbr("Punkt ä", 3, 2, 1, &[0, 100, 255, 7, 8, 9]);
    let r = read_brushes(&gray, "x").unwrap();
    let b = &r.brushes[0].1;
    let Tip::Sampled(t) = &b.tip else { panic!() };
    assert_eq!((b.name.as_str(), b.size, b.spacing, t.images[0].to_vec8()), ("Punkt ä", 3.0, 20.0, vec![0, 100, 255, 7, 8, 9]));
    for n in 0..gray.len() {
        assert!(read_brushes(&gray[..n], "x").is_err(), "{n}");
    }
    let color = read_brushes(&gbr("Bunt", 1, 2, 4, &[1, 2, 3, 40, 5, 6, 7, 80]), "x").unwrap();
    let Tip::Sampled(t) = &color.brushes[0].1.tip else { panic!() };
    assert_eq!((t.images[0].to_vec8(), color.warnings.len()), (vec![40, 80], 1));

    let pipe = [b"Pfeile\n2 ncells:2 dim:1 rank0:2 sel0:angular\n".to_vec(), gbr("a", 1, 1, 1, &[9]), gbr("b", 3, 3, 1, &[5; 9])].concat();
    let r = read_brushes(&pipe, "x").unwrap();
    let Tip::Sampled(t) = &r.brushes[0].1.tip else { panic!() };
    assert_eq!((t.images.len(), t.ranks.as_slice()), (2, &[TipRank { count: 2, select: TipSelect::Angular }][..]));
    assert_eq!(t.images[0].to_vec8(), [0, 0, 0, 0, 9, 0, 0, 0, 0]);

    let round = read_brushes(b"GIMP-VBR\n1.0\nWeich\n10\n25\n0.5\n1\n0\n", "x").unwrap();
    let star = read_brushes(b"GIMP-VBR\n1.5\nStern\nsquare\n10\n25\n5\n1.0\n4.0\n30\n", "x").unwrap();
    let (a, b) = (&round.brushes[0].1, &star.brushes[0].1);
    assert_eq!((a.name.as_str(), a.size, a.spacing, b.name.as_str(), b.angle), ("Weich", 50.0, 10.0, "Stern", 30.0));
    let Tip::Sampled(t) = &a.tip else { panic!() };
    let (w, v) = (t.images[0].width() as usize, t.images[0].to_vec8());
    assert!(v[w * (w / 2) + w / 2] > 250 && v[0] == 0);
    assert!(read_brushes(b"GIMP-VBR\n1.5\nStern\nheart\n", "x").is_err());
}

#[test]
fn every_built_in_brush_has_a_visible_preview() {
    for (_, b) in library::built_in().iter() {
        let p = preview::stroke_preview(b, 160, 48, Rgba8::black(), Rgba8::white());
        let ink: f32 = p.data.chunks_exact(4).map(|p| 1.0 - (p[0] as f32 + p[1] as f32 + p[2] as f32) / 765.0).sum();
        assert!(ink > 40.0, "{}: {ink}", b.name);
        let t = preview::tip_preview(b, 48);
        assert!(t.data.chunks_exact(4).any(|p| p[3] > 8), "{}", b.name);
    }
}

/// Writes a picture of all built-in brushes to the file in `STYLUS_SHEET`.
#[test]
#[ignore = "writes a file for a visual check"]
fn contact_sheet() {
    let path = std::env::var("STYLUS_SHEET").expect("set STYLUS_SHEET to a PNG file");
    let lib = library::built_in();
    let (cols, w, h) = (4u32, 320u32, 96u32);
    let rows = (lib.len() as u32).div_ceil(cols);
    let mut sheet = crate::rt_core::raster::Surface::new(cols * (w + 8), rows * (h + 8), Rgba8::new(90, 90, 90, 255));
    for (i, (group, b)) in lib.iter().enumerate() {
        println!("{:2}: row {} column {}: {group} / {}", i, i / 4 + 1, i % 4 + 1, b.name);
        let p = preview::stroke_preview(b, w, h, Rgba8::new(20, 40, 90, 255), Rgba8::white());
        let (x0, y0) = ((i as u32 % cols * (w + 8) + 4) as usize, (i as u32 / cols * (h + 8) + 4) as usize);
        for y in 0..h as usize {
            let to = ((y0 + y) * sheet.w as usize + x0) * 4;
            let from = y * w as usize * 4;
            sheet.data[to..to + w as usize * 4].copy_from_slice(&p.data[from..from + w as usize * 4]);
        }
    }
    std::fs::write(path, crate::rt_core::format::encode_png_rgba(&sheet)).unwrap();
}

/// Time for each input batch of 8 ms. Run it with `--release`.
#[test]
#[ignore = "measures the time"]
fn stroke_speed() {
    for (name, brush) in
        [("60 px round", Brush { spacing: 10.0, ..Brush::round(60.0, 100.0) }), ("500 px soft", Brush { spacing: 10.0, ..Brush::round(500.0, 0.0) })]
    {
        let mut s = session(1920, 1080, Rgba8::white());
        let mut stroke = Stroke::begin(&mut s, Arc::new(brush), StrokeOptions { live: true, ..StrokeOptions::default() }).unwrap();
        let mut times = Vec::new();
        for i in 0..250 {
            let t = i as f32 / 249.0;
            // About 2000 px/s.
            let p = PenSample::pen(300.0 + 1300.0 * (0.5 - 0.5 * (t * 9.0).cos()), 540.0 + 300.0 * (t * 7.0).sin(), 1.0, i as f64 * 8.0);
            let start = std::time::Instant::now();
            stroke.add(&mut s, &[p]).unwrap();
            times.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        stroke.finish(&mut s).unwrap();
        let mean = times.iter().sum::<f64>() / times.len() as f64;
        times.sort_by(f64::total_cmp);
        println!("{name}: mean {mean:.3} ms, median {:.3} ms, 95 percent {:.3} ms, maximum {:.3} ms", times[125], times[237], times[249]);
    }
}

/// A document with more than 8 bits, with a gradient that needs this precision.
fn deep_session(depth: BitDepth) -> (StudioSession, u32, DeepBuffer) {
    let (w, h) = (120, 80);
    let mut s = session(w, h, Rgba8::white());
    s.bit_depth = depth;
    let id = s.doc.layers[s.active_layer_idx()].id;
    let mut v = Vec::new();
    for y in 0..h {
        for x in 0..w {
            v.extend([9000 + x * 37 + y * 11, 30000 + x * 13, 50000 - y * 29, 65535].map(|v| v as f32 / 65535.0));
        }
    }
    deep::store(&mut s, id, DeepBuffer::new(w, h, v).unwrap()).unwrap();
    let before = s.v5.deep.layers[&id].clone();
    (s, id, before)
}

fn bits(b: &DeepBuffer) -> Vec<u32> {
    b.rgba.iter().map(|v| v.to_bits()).collect()
}

fn red() -> StrokeOptions {
    StrokeOptions { color: Rgba8::new(255, 0, 0, 255), ..StrokeOptions::default() }
}

#[test]
fn a_deep_layer_shows_the_paint_before_the_stroke_ends() {
    for depth in [BitDepth::U16, BitDepth::F16, BitDepth::F32] {
        let (mut s, id, before) = deep_session(depth);
        let (image, copy) = (composite_output(&s), pixels(&s));
        let mut stroke = Stroke::begin(&mut s, Arc::new(Brush::round(20.0, 100.0)), red()).unwrap();
        stroke.add(&mut s, &line(&[(30.0, 40.0), (60.0, 40.0), (90.0, 40.0)])).unwrap();
        let shown = composite_output(&s);
        let at = (40 * 120 + 45) * 4;
        assert_eq!(shown.data[at..at + 4], [255, 0, 0, 255], "{depth:?}");
        assert_eq!(shown.data[..120 * 4], image.data[..120 * 4], "{depth:?}");
        stroke.cancel(&mut s);
        assert_eq!(bits(&s.v5.deep.layers[&id]), bits(&before), "{depth:?}");
        assert_eq!(pixels(&s), copy, "{depth:?}");
        assert_eq!(composite_output(&s).data, image.data, "{depth:?}");
    }
}

#[test]
fn a_stroke_keeps_the_exact_deep_values_outside_the_paint() {
    let blend = |m| (PaintMode::Blend(m), false);
    let modes = [
        blend(BlendMode::Normal),
        blend(BlendMode::Multiply),
        blend(BlendMode::Dissolve),
        (PaintMode::Clear, false),
        (blend(BlendMode::Normal).0, true),
    ];
    for depth in [BitDepth::U16, BitDepth::F32] {
        for (mode, mixer) in modes {
            let name = format!("{depth:?} {mode:?} {mixer}");
            let (mut s, id, before) = deep_session(depth);
            let copy = pixels(&s);
            let mut b = Brush::round(20.0, 50.0);
            b.mode = mode;
            b.mixer.enabled = mixer;
            paint(&mut s, b, red(), &[(30.0, 40.0), (90.0, 40.0)]);
            let (old, new) = (bits(&before), bits(&s.v5.deep.layers[&id]));
            assert_ne!(old, new, "{name}");
            // The soft edge of a tip with the hardness 50 % ends at 1.5 times the radius, so
            // the paint ends 15 pixels from the line of the pen.
            let mut outside = 0;
            for (i, (o, n)) in old.chunks_exact(4).zip(new.chunks_exact(4)).enumerate() {
                let (x, y) = ((i % 120) as f32 + 0.5, (i / 120) as f32 + 0.5);
                if (x - x.clamp(30.0, 90.0)).hypot(y - 40.0) > 15.5 {
                    outside += 1;
                    assert_eq!(o, n, "{name}: {x} {y}");
                }
            }
            assert!(outside > 6000, "{outside}");
            assert!(s.undo(), "{name}");
            assert_eq!(bits(&s.v5.deep.layers[&id]), old, "{name}");
            assert_eq!(pixels(&s), copy, "{name}");
            assert!(s.redo(), "{name}");
            assert_eq!(bits(&s.v5.deep.layers[&id]), new, "{name}");
        }
    }
}

#[test]
fn a_weak_stroke_on_a_16_bit_gradient_has_no_8_bit_steps() {
    let (mut s, id, before) = deep_session(BitDepth::U16);
    let mut b = Brush::round(60.0, 0.0);
    b.flow = 5.0;
    let black = StrokeOptions { color: Rgba8::black(), ..StrokeOptions::default() };
    paint(&mut s, b, black, &[(60.0, 40.0)]);
    let after = &s.v5.deep.layers[&id];
    // The change of the red channel in the row through the middle, in steps of 8 bits.
    let change: Vec<f32> = (0..120).map(|x| (before.get(x, 40)[0] - after.get(x, 40)[0]) * 255.0).collect();
    assert!(change[60] > 1.0, "{change:?}");
    assert!(change.windows(2).all(|w| (w[0] - w[1]).abs() < 0.4), "{change:?}");
    assert!(change.iter().filter(|c| **c > 0.0 && **c < 0.5).count() >= 6, "{change:?}");
}
