//! Tests of the commands on complete documents.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use super::geom::{Homography, rect_quad};
use super::source::{LinkStatus, SourceData};
use super::*;
use crate::color_modes::{SmartFilterEntry, SmartObjectData};
use crate::io_policy::IoPolicy;
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::Layer;
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::deep::{self, DeepBuffer};

const PICTURE: u32 = 2;

fn gradient(w: u32, h: u32) -> Surface {
    let mut s = Surface::blank(w, h);
    for y in 0..h {
        for x in 0..w {
            s.set_pixel(x, y, Rgba8::new((x * 6) as u8, (y * 8) as u8, (x * y) as u8, 255));
        }
    }
    s
}

/// A white background of 64 x 48 pixels and a picture of 40 x 30 pixels at (10, 8).
fn document() -> StudioSession {
    let mut s = StudioSession::new_blank("Test", 64, 48, Rgba8::white());
    let mut l = Layer::new_raster(PICTURE, "Bild Größe".as_bytes(), 1, 1, Rgba8::transparent());
    l.pixels = gradient(40, 30);
    (l.offset_x, l.offset_y) = (10, 8);
    s.doc.add_layer(l);
    s
}

fn run(s: &mut StudioSession, id: &str, p: Value) -> Value {
    s.dispatch(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn smart_document() -> (StudioSession, u32) {
    let mut s = document();
    let v = run(&mut s, "layer.smartObjects.convertToSmartObject", json!({}));
    let id = v["layer"].as_u64().unwrap() as u32;
    (s, id)
}

fn layer(s: &StudioSession, id: u32) -> &Layer {
    s.doc.layers.iter().find(|l| l.id == id).unwrap()
}

/// The complete visible state, for commands that must not change anything.
fn state_of(s: &StudioSession) -> (Vec<u8>, usize, bool, usize, String) {
    (s.composite_output().data, s.past.len(), s.dirty, s.doc.layers.len(), format!("{:?}", s.v5.smart.save_chunks()))
}

fn undo(s: &mut StudioSession, before: &State) {
    assert!(s.undo());
    s.v5.smart.restore_from(before);
}

fn folder(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rc_smart_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::canonicalize(d).unwrap()
}

fn png(s: &Surface) -> Vec<u8> {
    let mut doc = StudioSession::new_blank("png", 1, 1, Rgba8::transparent());
    (doc.doc.w, doc.doc.h) = (s.w, s.h);
    doc.doc.layers[0].pixels = s.clone_surface();
    source::encode(&doc, "png", 100).unwrap()
}

#[test]
fn a_conversion_keeps_the_look_of_the_document_and_undo_brings_the_layer_back() {
    let mut s = document();
    s.doc.layers[1].opacity = 140;
    s.doc.layers[1].blend = BlendMode::Multiply;
    let before = s.composite_output();
    let (snap, count) = (s.v5.smart.clone(), s.past.len());
    let v = run(&mut s, "layer.smartObjects.convertToSmartObject", json!({}));
    let id = v["layer"].as_u64().unwrap() as u32;
    assert_eq!(s.composite_output().data, before.data);
    assert_eq!(s.past.len(), count + 1, "one undo step");
    let l = layer(&s, id);
    assert_eq!((l.kind, l.opacity, l.blend), (LayerKind::SmartObject, 140, BlendMode::Multiply));
    assert_eq!((v["source"]["width"].as_u64(), v["source"]["height"].as_u64()), (Some(40), Some(30)));
    assert_eq!(v["source"]["name"], "Bild Größe.rcraft");
    assert!(s.doc.layers.iter().all(|l| l.id != PICTURE));
    undo(&mut s, &snap);
    assert_eq!(layer(&s, PICTURE).kind, LayerKind::Raster);
    assert!(s.v5.smart.objects.is_empty());
}

#[test]
fn an_object_at_ten_percent_gets_its_pixels_back_at_one_hundred_percent() {
    let (mut s, id) = smart_document();
    let original = layer(&s, id).pixels.clone_surface();
    let v = run(&mut s, "layer.smartObjects.setTransform", json!({"scaleX": 10, "scaleY": 10, "rotate": 33}));
    assert_eq!((v["transform"]["scaleX"].as_f64(), v["transform"]["rotate"].as_f64()), (Some(10.0), Some(33.0)));
    assert!(layer(&s, id).pixels.w < 10);
    let v = run(&mut s, "layer.smartObjects.setTransform", json!({"scaleX": 100, "scaleY": 100, "rotate": 0}));
    let l = layer(&s, id);
    assert_eq!((l.offset_x, l.offset_y), (10, 8), "{v}");
    assert_eq!(l.pixels.data, original.data);
    run(&mut s, "layer.smartObjects.setTransform", json!({"quad": [[0, 0], [60, 5], [50, 40], [4, 44]]}));
    assert_ne!(layer(&s, id).pixels.data, original.data);
    run(&mut s, "layer.smartObjects.resetTransform", json!({}));
    assert_eq!(layer(&s, id).pixels.data, original.data);
}

#[test]
fn wrong_parameters_change_nothing() {
    let (mut s, id) = smart_document();
    s.dirty = false;
    let before = state_of(&s);
    for (cmd, p) in [
        ("layer.smartObjects.setTransform", json!({"scaleX": 0})),
        ("layer.smartObjects.setTransform", json!({"scaleX": "big"})),
        ("layer.smartObjects.setTransform", json!({"quad": [[0, 0], [1, 0], [2, 0], [3, 0]]})),
        ("layer.smartObjects.setTransform", json!({"quad": [[0, 0], [1, 0]]})),
        ("layer.smartObjects.setTransform", json!({"mesh": {"columns": 1, "rows": 1, "points": [[0, 0]]}})),
        ("layer.smartObjects.setTransform", json!({"sampling": "magic"})),
        ("layer.smartObjects.addFilter", json!({"filter": "test.fail"})),
        ("layer.smartObjects.addFilter", json!({"filter": "no.such.filter"})),
        ("layer.smartObjects.addFilter", json!({"filter": "test.add", "values": {"amount": 900}})),
        ("layer.smartObjects.addFilter", json!({"filter": "test.add", "blend": "nothing"})),
        ("layer.smartObjects.toggleFilter", json!({"index": 0})),
        ("layer.smartObjects.removeFilter", json!({"index": 7})),
        ("layer.smartObjects.stackMode", json!({"mode": "average"})),
        ("layer.smartObjects.replaceContents", json!({})),
        ("layer.smartObjects.replaceContents", json!({"path": "/no/such/file.png"})),
        ("layer.smartObjects.embedLinked", json!({})),
        ("layer.smartObjects.commitContents", json!({})),
        ("layer.smartFilters.deleteMask", json!({})),
        ("layer.smartFilters.copyTo", json!({"to": 1})),
        ("layer.smartObjects.rasterize", json!({"layer": 1})),
        ("layer.smartObjects.rasterize", json!({"layer": 999})),
        ("file.placeEmbedded", json!({})),
    ] {
        assert!(s.dispatch(cmd, &p).is_err(), "{cmd} {p}");
        assert!(state_of(&s) == before, "{cmd} {p} changed the document");
    }
    // A filter that fails must not leave a converted layer.
    let mut plain = document();
    let before = state_of(&plain);
    assert!(plain.dispatch("layer.smartObjects.addFilter", &json!({"filter": "test.fail"})).is_err());
    assert!(state_of(&plain) == before);
    for l in s.doc.layers.iter_mut().filter(|l| l.id == id) {
        l.flags.locked_all = true;
    }
    for cmd in ["rasterize", "addFilter", "resetTransform", "convertToSmartObject", "convertToLayers"] {
        assert!(s.dispatch(&format!("layer.smartObjects.{cmd}"), &json!({})).unwrap_err().contains("locked"), "{cmd}");
    }
}

#[test]
fn a_filter_on_a_normal_layer_makes_one_undo_step() {
    let mut s = document();
    let count = s.past.len();
    let v = run(&mut s, "layer.smartObjects.addFilter", json!({"filter": "test.add", "amount": 20, "opacity": 50}));
    let id = v["layer"].as_u64().unwrap() as u32;
    assert_eq!((s.past.len(), v["index"].as_u64()), (count + 1, Some(0)));
    // 0 + 20 at 50 %.
    assert_eq!(layer(&s, id).pixels.get_pixel(0, 0), Rgba8::new(10, 10, 10, 255));
}

#[test]
fn the_order_and_the_state_of_the_filters_decide_the_pixels() {
    let (mut s, id) = smart_document();
    let original = layer(&s, id).pixels.clone_surface();
    run(&mut s, "layer.smartObjects.addFilter", json!({"filter": "test.scale", "values": {"factor": 2.0}}));
    run(&mut s, "layer.smartObjects.addFilter", json!({"filter": "test.add", "values": {"amount": 30}}));
    let first = |s: &StudioSession| layer(s, id).pixels.get_pixel(1, 1);
    let was = original.get_pixel(1, 1);
    assert_eq!(first(&s).r, was.r * 2 + 30);
    run(&mut s, "layer.smartFilters.move", json!({"from": 1, "to": 0}));
    assert_eq!(first(&s).r, (was.r + 30) * 2);
    run(&mut s, "layer.smartFilters.edit", json!({"index": 0, "values": {"amount": 10}}));
    assert_eq!(first(&s).r, (was.r + 10) * 2);
    run(&mut s, "layer.smartObjects.toggleFilter", json!({"index": 1}));
    assert_eq!(first(&s).r, was.r + 10);
    run(&mut s, "layer.smartFilters.blending", json!({"index": 0, "opacity": 0}));
    assert_eq!(first(&s).r, was.r);
    run(&mut s, "layer.smartFilters.blending", json!({"index": 0, "opacity": 100}));
    let snap = s.v5.smart.clone();
    let with = layer(&s, id).pixels.clone_surface();
    run(&mut s, "layer.smartFilters.toggleAll", json!({}));
    assert_eq!(layer(&s, id).pixels.data, original.data);
    undo(&mut s, &snap);
    assert_eq!(layer(&s, id).pixels.data, with.data);
    assert!(s.v5.smart.objects[&id].filters.enabled);
    run(&mut s, "layer.smartObjects.removeFilter", json!({"index": 1}));
    run(&mut s, "layer.smartFilters.clear", json!({}));
    assert_eq!(layer(&s, id).pixels.data, original.data);
}

#[test]
fn a_selection_becomes_the_mask_and_the_mask_can_change() {
    let (mut s, id) = smart_document();
    let original = layer(&s, id).pixels.clone_surface();
    let mut sel = Mask8::new(64, 48, 0);
    for y in 0..48 {
        for x in 0..30 {
            sel.set(x, y, 255);
        }
    }
    s.doc.selection = sel;
    s.doc.has_selection = true;
    run(&mut s, "layer.smartObjects.addFilter", json!({"filter": "test.fill", "values": {"color": "#ff0000"}}));
    // The object starts at x = 10, so the selection covers its first 20 columns.
    let get = |s: &StudioSession, x: u32| layer(s, id).pixels.get_pixel(x, 5);
    assert_eq!(get(&s, 19), Rgba8::new(255, 0, 0, 255));
    assert_eq!(get(&s, 20), original.get_pixel(20, 5));
    s.doc.has_selection = false;
    run(&mut s, "layer.smartFilters.editMask", json!({"operation": "invert"}));
    assert_eq!(get(&s, 20), Rgba8::new(255, 0, 0, 255));
    assert_eq!(get(&s, 19), original.get_pixel(19, 5));
    run(&mut s, "layer.smartFilters.editMask", json!({"operation": "fill", "value": 0}));
    assert_eq!(layer(&s, id).pixels.data, original.data);
    run(&mut s, "layer.smartFilters.editMask", json!({"operation": "paint", "points": [[20.5, 13.5]], "radius": 3, "value": 255}));
    assert_eq!(get(&s, 10), Rgba8::new(255, 0, 0, 255));
    assert_eq!(get(&s, 16), original.get_pixel(16, 5));
    run(&mut s, "layer.smartFilters.toggleMask", json!({}));
    assert_eq!(get(&s, 30), Rgba8::new(255, 0, 0, 255));
    let mask = filter_mask_in_document(&s, id).unwrap();
    assert_eq!((mask.w, mask.h, mask.get(20, 13), mask.get(40, 13)), (64, 48, 255, 0));
    run(&mut s, "layer.smartFilters.deleteMask", json!({}));
    assert!(filter_mask_in_document(&s, id).is_none());
}

#[test]
fn a_copied_layer_shares_the_content_and_new_via_copy_does_not() {
    let (mut s, a) = smart_document();
    // The copy command of another area does not know smart objects.
    let mut copy = layer(&s, a).clone_layer(s.doc.next_layer_id);
    let b = copy.id;
    copy.offset_x += 7;
    s.doc.next_layer_id += 1;
    s.doc.layers.push(copy);
    sync(&mut s);
    assert_eq!(s.v5.smart.objects[&a].source, s.v5.smart.objects[&b].source);
    assert_eq!(s.v5.smart.objects[&b].quad[0], [17.0, 8.0]);
    let v = run(&mut s, "layer.smartObjects.newViaCopy", json!({"layer": a}));
    let c = v["layer"].as_u64().unwrap() as u32;
    assert_ne!(s.v5.smart.objects[&a].source, s.v5.smart.objects[&c].source);

    let dir = folder("replace");
    let file = dir.join("neu ü.png");
    std::fs::write(&file, png(&Surface::new(20, 10, Rgba8::new(9, 200, 30, 255)))).unwrap();
    let old = layer(&s, c).pixels.clone_surface();
    let v = run(&mut s, "layer.smartObjects.replaceContents", json!({"layer": a, "path": file.to_str().unwrap()}));
    assert_eq!(v["updatedLayers"], json!([a, b]));
    for id in [a, b] {
        let l = layer(&s, id);
        assert_eq!((l.pixels.w, l.pixels.h), (20, 10));
        assert_eq!(l.pixels.get_pixel(3, 3), Rgba8::new(9, 200, 30, 255));
    }
    // The center stays: 10 + 40 / 2 = 20 + 20 / 2.
    assert_eq!((layer(&s, a).offset_x, layer(&s, a).offset_y), (20, 18));
    assert_eq!(layer(&s, c).pixels.data, old.data);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn edited_contents_update_each_layer_with_the_same_source() {
    let (mut s, id) = smart_document();
    let before = layer(&s, id).pixels.clone_surface();
    s.foreground = Rgba8::new(1, 2, 3, 255);
    let v = run(&mut s, "layer.smartObjects.editContents", json!({}));
    assert_eq!((v["width"].as_u64(), v["layers"].as_u64()), (Some(40), Some(1)));
    assert_eq!(s.foreground, Rgba8::new(1, 2, 3, 255), "the colors belong to the application");
    s.doc.layers[0].pixels.fill_all(Rgba8::new(50, 60, 70, 255));
    let v = run(&mut s, "layer.smartObjects.commitContents", json!({}));
    assert_eq!((v["updatedLayers"].clone(), s.doc.w), (json!([id]), 64));
    assert_eq!(layer(&s, id).pixels.get_pixel(5, 5), Rgba8::new(50, 60, 70, 255));
    assert!(s.v5.smart.edit.is_none());

    run(&mut s, "layer.smartObjects.editContents", json!({}));
    s.doc.layers[0].pixels.fill_all(Rgba8::white());
    run(&mut s, "layer.smartObjects.cancelContents", json!({}));
    assert_eq!(layer(&s, id).pixels.get_pixel(5, 5), Rgba8::new(50, 60, 70, 255));

    // The functions for an editor with tabs.
    let mut tab = open_contents(&mut s, id).unwrap();
    tab.doc.layers[0].pixels = before.clone_surface();
    assert_eq!(commit_contents(&mut s, &tab), Ok(vec![id]));
    assert_eq!(layer(&s, id).pixels.data, before.data);
    let other = document();
    assert!(commit_contents(&mut s, &other).is_err());
}

#[test]
fn linked_files_report_their_status_and_keep_the_last_image() {
    let dir = folder("links");
    let file = dir.join("foto.png");
    let path = file.to_str().unwrap().to_string();
    let color = |v: u8| Surface::new(30, 20, Rgba8::new(v, v, v, 255));
    std::fs::write(&file, png(&color(100))).unwrap();
    let mut s = document();
    s.io = IoPolicy::confined(&dir, &dir).unwrap();
    let v = run(&mut s, "file.placeLinked", json!({"path": path}));
    let id = v["layer"].as_u64().unwrap() as u32;
    assert_eq!((v["source"]["linked"]["status"].as_str(), v["x"].as_i64()), (Some("ok"), Some(17)));
    let pixel = |s: &StudioSession| layer(s, id).pixels.get_pixel(4, 4).r;
    assert_eq!(pixel(&s), 100);

    std::fs::write(&file, png(&color(180))).unwrap();
    let v = run(&mut s, "layer.smartObjects.info", json!({}));
    assert_eq!((v["source"]["linked"]["status"].as_str(), pixel(&s)), (Some("modified"), 100));
    let v = run(&mut s, "layer.smartObjects.updateAllModified", json!({}));
    assert_eq!((v["updatedLayers"].clone(), pixel(&s)), (json!([id]), 180));

    std::fs::remove_file(&file).unwrap();
    let v = run(&mut s, "layer.smartObjects.updateModified", json!({}));
    assert_eq!((v["missing"].clone(), pixel(&s)), (json!([path]), 180));
    assert_eq!(source_of(&s, id).unwrap().link().unwrap().status, LinkStatus::Missing);
    // The object still works from its last image.
    run(&mut s, "layer.smartObjects.setTransform", json!({"scaleX": 50, "scaleY": 50}));
    assert_eq!(pixel(&s), 180);
    assert!(s.dispatch("layer.smartObjects.embedLinked", &json!({})).unwrap_err().contains("usePreview"));
    run(&mut s, "layer.smartObjects.embedLinked", json!({"usePreview": true}));
    assert!(matches!(source_of(&s, id).unwrap().data, SourceData::Document(_)));

    let v = run(&mut s, "layer.smartObjects.convertToLinked", json!({"path": dir.join("teil.rcraft").to_str().unwrap()}));
    assert!(v["path"].as_str().unwrap().ends_with("teil.rcraft"));
    assert!(s.dispatch("layer.smartObjects.convertToLinked", &json!({})).is_err());
    // The file limits of the session also apply to links.
    for cmd in ["file.placeLinked", "file.placeEmbedded", "layer.smartObjects.relinkToFile"] {
        assert!(s.dispatch(cmd, &json!({"path": "/etc/hostname"})).is_err(), "{cmd}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_placed_file_fits_the_canvas() {
    let dir = folder("place");
    let file = dir.join("gross.png");
    std::fs::write(&file, png(&Surface::new(128, 48, Rgba8::new(7, 8, 9, 255)))).unwrap();
    let path = file.to_str().unwrap();
    for (fit, size) in [("auto", (64, 24)), ("contain", (64, 24)), ("cover", (128, 48)), ("actual", (128, 48))] {
        let mut s = document();
        let v = run(&mut s, "file.placeEmbedded", json!({"path": path, "fit": fit}));
        assert_eq!((v["width"].as_u64(), v["height"].as_u64()), (Some(size.0), Some(size.1)), "{fit}");
        assert_eq!((s.doc.layers.len(), v["name"].as_str()), (3, Some("gross")));
        assert_eq!(v["transform"]["centerX"].as_f64(), Some(32.0));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn exported_contents_are_the_original_file() {
    let dir = folder("export");
    let bytes = png(&gradient(12, 9));
    std::fs::write(dir.join("a.png"), &bytes).unwrap();
    let mut s = document();
    run(&mut s, "file.placeEmbedded", json!({"path": dir.join("a.png").to_str().unwrap()}));
    let out = dir.join("b.png");
    let v = run(&mut s, "layer.smartObjects.exportContents", json!({"path": out.to_str().unwrap()}));
    assert_eq!(v["originalBytes"], true);
    assert_eq!(std::fs::read(&out).unwrap(), bytes);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn convert_to_layers_brings_the_layers_back() {
    let mut s = document();
    let before = s.composite_output();
    let ids: Vec<u32> = s.doc.layers.iter().map(|l| l.id).collect();
    let v = run(&mut s, "layer.smartObjects.convertToSmartObject", json!({"layers": ids}));
    assert_eq!((s.doc.layers.len(), v["width"].as_u64()), (1, Some(64)));
    assert_eq!(s.composite_output().data, before.data);
    let v = run(&mut s, "layer.smartObjects.convertToLayers", json!({}));
    assert_eq!(v["layers"].as_array().unwrap().len(), 3, "two layers and their group");
    assert_eq!(s.composite_output().data, before.data);
    assert!(s.v5.smart.objects.is_empty() && s.v5.smart.sources.is_empty());
    let mut unique: Vec<u32> = s.doc.layers.iter().map(|l| l.id).collect();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), 3);
}

#[test]
fn smart_objects_inside_smart_objects_have_a_depth_limit() {
    let mut s = document();
    let before = s.composite_output();
    for _ in 0..nested::MAX_DEPTH {
        run(&mut s, "layer.smartObjects.convertToSmartObject", json!({}));
    }
    assert_eq!(s.composite_output().data, before.data);
    let e = s.dispatch("layer.smartObjects.convertToSmartObject", &json!({})).unwrap_err();
    assert!(e.contains("depth"), "{e}");
}

#[test]
fn a_stack_mode_combines_the_layers_of_the_content() {
    let mut s = StudioSession::new_blank("Stack", 8, 8, Rgba8::new(10, 10, 10, 255));
    for v in [20u8, 90] {
        s.doc.add_layer(Layer::new_raster(0, b"x", 8, 8, Rgba8::new(v, v, v, 255)));
    }
    let ids: Vec<u32> = s.doc.layers.iter().map(|l| l.id).collect();
    let v = run(&mut s, "layer.smartObjects.convertToSmartObject", json!({"layers": ids}));
    let id = v["layer"].as_u64().unwrap() as u32;
    for (mode, value) in [("mean", 40), ("median", 20), ("maximum", 90), ("minimum", 10), ("range", 80), ("summation", 120), ("none", 90)] {
        let v = run(&mut s, "layer.smartObjects.stackMode", json!({"mode": mode}));
        assert_eq!(layer(&s, id).pixels.get_pixel(3, 3).r, value, "{mode}");
        assert_eq!(v["stackMode"], mode);
    }
}

#[test]
fn an_object_of_version_four_moves_to_the_new_model() {
    let mut s = document();
    let l = &mut s.doc.layers[1];
    let mut old = SmartObjectData::from_surface(l.pixels.clone_surface());
    old.filters.push(SmartFilterEntry { id: "invert".into(), label: "invert".into(), param: 0, enabled: true });
    l.kind = LayerKind::SmartObject;
    l.pixels = old.render();
    let (id, expected) = (l.id, old.render());
    s.smart_objects.insert(id, old);
    render(&mut s, id).unwrap();
    assert!(s.smart_objects.is_empty());
    assert_eq!(layer(&s, id).pixels.data, expected.data);
    run(&mut s, "layer.smartObjects.toggleFilter", json!({"index": 0}));
    assert_eq!(layer(&s, id).pixels.data, gradient(40, 30).data);
}

fn full_state() -> (StudioSession, u32) {
    let (mut s, id) = smart_document();
    run(&mut s, "layer.smartObjects.addFilter", json!({"filter": "test.add", "values": {"amount": 30}, "blend": "screen", "opacity": 40}));
    run(&mut s, "layer.smartFilters.addMask", json!({}));
    run(&mut s, "layer.smartFilters.editMask", json!({"operation": "paint", "points": [[20, 20]], "radius": 9}));
    let points: Vec<[f64; 2]> = (0..16).map(|i| [(i % 4) as f64 * 13.0 + (i / 5) as f64, (i / 4) as f64 * 10.0]).collect();
    let mesh = json!({"columns": 1, "rows": 1, "points": points});
    run(&mut s, "layer.smartObjects.setTransform", json!({"rotate": 20, "sampling": "bilinear", "mesh": mesh}));
    let state = &mut s.v5.smart;
    if let Some(o) = state.objects.get_mut(&id) {
        o.extra = Some(Arc::new(vec![1, 2, 3]));
    }
    (s, id)
}

#[test]
fn the_project_chunks_keep_everything() {
    let (mut s, id) = full_state();
    let chunks = s.v5.smart.save_chunks();
    let mut loaded = State::default();
    loaded.load_chunks(&chunks).unwrap();
    let (a, b) = (&s.v5.smart.objects[&id], &loaded.objects[&id]);
    assert_eq!((a.quad, &a.mesh, a.sampling, &a.extra), (b.quad, &b.mesh, b.sampling, &b.extra));
    assert_eq!(a.filters.filters, b.filters.filters);
    let (ma, mb) = (a.filters.mask.as_ref().unwrap(), b.filters.mask.as_ref().unwrap());
    assert_eq!((&ma.mask.data, ma.quad, ma.outside), (&mb.mask.data, mb.quad, mb.outside));
    let pixels = layer(&s, id).pixels.clone_surface();
    s.v5.smart = loaded;
    if let Some(o) = s.v5.smart.objects.get_mut(&id) {
        o.rendered = None;
    }
    render(&mut s, id).unwrap();
    assert_eq!(layer(&s, id).pixels.data, pixels.data, "the loaded content gives the same pixels");
    // A second object with the same source does not store the content again.
    let blobs = |s: &State| s.save_chunks().len();
    let one = blobs(&s.v5.smart);
    let mut shared = s.v5.smart.clone();
    let mut o = shared.objects[&id].clone();
    (o.filters.mask, o.extra) = (None, None);
    shared.objects.insert(id + 50, o);
    assert_eq!(blobs(&shared), one);
    assert!(State::default().save_chunks().is_empty());
}

#[test]
fn damaged_chunks_give_an_error_and_never_a_panic() {
    let (s, _) = full_state();
    let chunks = s.v5.smart.save_chunks();
    let index = chunks[0].data.clone();
    let load = |c: &[Chunk]| {
        let mut st = State { counter: 77, ..State::default() };
        let r = st.load_chunks(c);
        assert!(r.is_ok() || st.objects.is_empty(), "an error must not leave a part of the data");
        r
    };
    for n in 0..index.len() {
        let mut c = chunks.clone();
        c[0].data.truncate(n);
        assert!(load(&c).is_err(), "{n}");
    }
    for i in 0..index.len() {
        let mut c = chunks.clone();
        c[0].data[i] ^= 0x15;
        let _ = load(&c);
    }
    for part in 1..chunks.len() {
        let mut c = chunks.clone();
        c.remove(part);
        let _ = load(&c);
        for n in [0, 3, 8, chunks[part].data.len() / 2] {
            let mut c = chunks.clone();
            c[part].data.truncate(n);
            let _ = load(&c);
        }
    }
    assert!(load(&[Chunk::new("objects.json", b"{\"version\": 9}".to_vec())]).unwrap_err().contains("version 9"));
    assert_eq!(load(&[Chunk::new("other", vec![1])]), Ok(()));
}

#[test]
fn a_document_transform_moves_and_scales_the_objects() {
    let (mut s, id) = smart_document();
    (s.doc.w, s.doc.h) = (128, 96);
    transform_document(&mut s, &Homography::affine(2.0, 0.0, 0.0, 0.0, 2.0, 0.0)).unwrap();
    let l = layer(&s, id);
    assert_eq!((l.offset_x, l.offset_y, l.pixels.w, l.pixels.h), (20, 16, 80, 60));
    // The move tool changes only the offset of the layer.
    for l in s.doc.layers.iter_mut().filter(|l| l.id == id) {
        l.offset_x += 5;
    }
    let v = run(&mut s, "layer.smartObjects.info", json!({}));
    assert_eq!(v["transform"]["quad"][0], json!([25.0, 16.0]));
    set_transform(&mut s, id, rect_quad(3.0, 4.0, 40.0, 30.0)).unwrap();
    assert_eq!(layer(&s, id).pixels.data, gradient(40, 30).data);
    assert!(set_transform(&mut s, 999, rect_quad(0.0, 0.0, 4.0, 4.0)).is_err());
    assert!(preview_transform(&s, id, &rect_quad(1.5, 1.5, 20.0, 15.0)).is_ok());
}

#[test]
fn neutral_descriptions_go_out_and_in() {
    let (mut s, id) = full_state();
    let (sources, layers) = interchange::export(&mut s).unwrap();
    assert_eq!((sources.len(), layers.len(), layers[0].layer_id), (1, 1, id));
    let (quad, pixels) = (layers[0].quad, layer(&s, id).pixels.clone_surface());
    s.v5.smart = State::default();
    let notes = interchange::import(&mut s, sources, layers).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(s.v5.smart.objects[&id].quad, quad);
    assert_eq!(layer(&s, id).pixels.data, pixels.data, "the import keeps the pixels of the file");
}

#[test]
fn filter_commands_become_smart_filters_only_on_smart_objects() {
    let (mut s, id) = smart_document();
    let v = apply_as_smart_filter(&mut s, "test.add", &json!({"amount": 5})).unwrap().unwrap();
    assert_eq!((v["layer"].as_u64(), v["filters"].as_array().map(Vec::len)), (Some(id as u64), Some(1)));
    assert!(apply_as_smart_filter(&mut s, "file.save", &json!({})).is_none());
    assert!(apply_as_smart_filter(&mut document(), "test.add", &json!({})).is_none());
}

#[test]
fn the_filter_and_adjustment_commands_add_smart_filters() {
    let (mut s, id) = smart_document();
    let source = s.v5.smart.objects[&id].source.clone();
    let commands = [
        ("filter.blur.gaussianBlur", json!({"radius": 2})),
        ("filter.sketch.stamp", json!({})),
        ("filter.blur.average", json!({})),
        ("filter.filterGallery", json!({"entries": [{"id": "filter.artistic.cutout"}]})),
        ("image.adjustments.invert", json!({})),
        ("image.adjustments.dehaze", json!({"amount": 30})),
        ("filter.cameraRaw", json!({"exposure": 1.0})),
    ];
    for (n, (command, p)) in commands.into_iter().enumerate() {
        let past = s.past.len();
        run(&mut s, command, p);
        let o = &s.v5.smart.objects[&id];
        assert_eq!((o.filters.filters.len(), o.filters.filters[n].id.as_str(), &o.source), (n + 1, command, &source));
        assert_eq!((layer(&s, id).kind, s.past.len()), (LayerKind::SmartObject, past + 1), "{command}");
        assert!(o.warnings.is_empty(), "{command}: {:?}", o.warnings);
    }
}

#[test]
fn a_filter_of_the_layer_mask_is_not_a_smart_filter() {
    let (mut s, id) = smart_document();
    run(&mut s, "filter.blur.gaussianBlur", json!({"radius": 2, "target": "mask"}));
    assert!(s.v5.smart.objects[&id].filters.filters.is_empty());
    // One channel would change the pixels.
    let e = s.dispatch("filter.blur.gaussianBlur", &json!({"radius": 2, "target": "red"})).unwrap_err();
    assert!(e.contains("Rasterize Layer"), "{e}");
    run(&mut s, "filter.blur.gaussianBlur", json!({"radius": 3}));
    run(&mut s, "filter.last", json!({}));
    let list = &s.v5.smart.objects[&id].filters.filters;
    assert_eq!((list.len(), &list[1].values["radius"]), (2, &json!(3)));
}

#[test]
fn camera_raw_without_settings_only_opens_the_dialog() {
    let (mut s, id) = smart_document();
    let v = run(&mut s, "filter.cameraRaw", json!({}));
    assert_eq!(v["ui_action"], json!("cameraRaw"));
    assert!(s.v5.smart.objects[&id].filters.filters.is_empty());
}

#[test]
fn the_list_of_filters_has_all_groups() {
    let ids: Vec<&str> = filters::available().iter().filter_map(|v| v["id"].as_str()).collect();
    for f in crate::studio5::filters::all() {
        assert!(ids.contains(&f.id), "{}", f.id);
    }
    assert!(ids.contains(&"filter.cameraRaw") && ids.contains(&"filter.filterGallery"));
    // The Blur Gallery command only opens its window, and `filter.last` stands for another filter.
    assert!(!ids.contains(&"filter.blurGallery") && !ids.contains(&"filter.last"));
}

fn activate(s: &mut StudioSession, id: u32) {
    s.doc.active_layer = s.doc.layers.iter().position(|l| l.id == id).unwrap();
}

/// Switches the first filter off and on, so that the engine draws the object again.
fn draw_again(s: &mut StudioSession) {
    run(s, "layer.smartObjects.toggleFilter", json!({"index": 0}));
    run(s, "layer.smartObjects.toggleFilter", json!({"index": 0}));
}

#[test]
fn a_filter_reads_another_layer_and_keeps_the_last_copy() {
    let (mut s, id) = smart_document();
    let mut l = Layer::new_raster(0, b"Map", 1, 1, Rgba8::transparent());
    l.pixels = Surface::new(40, 30, Rgba8::new(255, 128, 128, 255));
    s.doc.add_layer(l);
    let map = s.doc.layers.last().unwrap().id;
    activate(&mut s, id);
    let before = layer(&s, id).pixels.data.clone();
    run(&mut s, "filter.distort.displace", json!({"horizontalScale": 10, "mapLayer": map}));
    let right = layer(&s, id).pixels.data.clone();
    assert!(right != before);
    let i = s.doc.layers.iter().position(|l| l.id == map).unwrap();
    s.doc.layers[i].pixels = Surface::new(40, 30, Rgba8::new(0, 128, 128, 255));
    render(&mut s, id).unwrap();
    let left = layer(&s, id).pixels.data.clone();
    assert!(left != right, "the filter reads the new pixels of the layer");
    s.doc.layers.remove(i);
    activate(&mut s, id);
    draw_again(&mut s);
    assert!(layer(&s, id).pixels.data == left, "the filter keeps the last copy");
    let mut other = State::default();
    other.load_chunks(&s.v5.smart.save_chunks()).unwrap();
    let image = |state: &State| state.objects[&id].filters.filters[0].image.clone();
    assert!(image(&other).is_some());
    assert_eq!(image(&other), image(&s.v5.smart));
}

#[test]
fn match_color_and_the_gallery_read_a_layer() {
    let (mut s, id) = smart_document();
    let below = s.doc.layers[0].id;
    run(&mut s, "image.adjustments.matchColor", json!({"sourceLayer": below}));
    let entry = json!({"id": "filter.texture.texturizer", "values": {"texture": "Loaded"}});
    run(&mut s, "filter.filterGallery", json!({"entries": [entry], "textureLayer": below}));
    let o = &s.v5.smart.objects[&id];
    assert!(o.warnings.is_empty(), "{:?}", o.warnings);
    assert!(o.filters.filters.len() == 2 && o.filters.filters.iter().all(|f| f.image.is_some()));
    let past = s.past.len();
    assert!(s.dispatch("image.adjustments.matchColor", &json!({"sourceLayer": 999})).is_err());
    assert_eq!(s.past.len(), past);
}

#[test]
fn the_strokes_of_liquify_move_with_the_object() {
    let (mut s, id) = smart_document();
    let before = layer(&s, id).pixels.data.clone();
    run(&mut s, "filter.liquify", json!({"strokes": [{"size": 20, "points": [[20, 20], [30, 20]]}]}));
    let warped = layer(&s, id).pixels.data.clone();
    assert!(warped != before);
    run(&mut s, "layer.smartObjects.setTransform", json!({"x": 34, "y": 26}));
    draw_again(&mut s);
    assert_eq!((layer(&s, id).offset_x, layer(&s, id).offset_y), (14, 11));
    assert!(layer(&s, id).pixels.data == warped);
}

#[test]
fn filters_of_other_areas_are_smart_filters() {
    let (mut s, id) = smart_document();
    let lens = crate::studio5::photo::lens::LensProfile { name: "Lens".into(), ..Default::default() };
    s.v5.photo.lens_profiles.push(lens);
    run(&mut s, "filter.cameraRaw", json!({"exposure": 0.5, "lensProfile": "Lens"}));
    run(&mut s, "filter.deep.gaussianBlur", json!({"radius": 1.5}));
    run(&mut s, "filter.lensCorrection", json!({"removeDistortion": 20}));
    run(&mut s, "filter.shaderPluginRun", json!({"code": "color.rgb = 1.0 - color.rgb;"}));
    // The filter has its own copy of the profile.
    s.v5.photo.lens_profiles.clear();
    draw_again(&mut s);
    let o = &s.v5.smart.objects[&id];
    assert!(o.warnings.is_empty(), "{:?}", o.warnings);
    assert_eq!((o.filters.filters.len(), layer(&s, id).kind), (4, LayerKind::SmartObject));
    assert!(s.dispatch("filter.cameraRaw", &json!({"exposure": 0.5, "lensProfile": "Lens"})).is_err());
}

const RAMP: u32 = 4096;

/// A smart object with a red ramp of 4096 steps from 0 to `top`, in a document with this mode.
fn deep_object(mode: &str, top: f32) -> (StudioSession, u32) {
    let mut s = StudioSession::new_blank("Deep", RAMP, 8, Rgba8::white());
    run(&mut s, mode, json!({}));
    s.doc.add_layer(Layer::new_raster(0, b"Ramp", RAMP, 8, Rgba8::black()));
    let id = s.doc.layers.last().unwrap().id;
    activate(&mut s, id);
    let data = (0..RAMP * 8).flat_map(|i| [(i % RAMP) as f32 / (RAMP - 1) as f32 * top, 0.25, 0.5, 1.0]).collect();
    deep::store(&mut s, id, DeepBuffer::new(RAMP, 8, data).unwrap()).unwrap();
    let v = run(&mut s, "layer.smartObjects.convertToSmartObject", json!({}));
    let id = v["layer"].as_u64().unwrap() as u32;
    (s, id)
}

/// The number of different red values of the opaque pixels.
fn reds(b: &DeepBuffer) -> usize {
    b.rgba.chunks_exact(4).filter(|p| p[3] == 1.0).map(|p| p[0].to_bits()).collect::<HashSet<u32>>().len()
}

#[test]
fn a_smart_object_keeps_16_bits() {
    let (mut s, id) = deep_object("image.mode.16BitsPerChannel", 1.0);
    let object = |s: &StudioSession| deep::resolve(s, id).unwrap();
    assert_eq!(reds(&object(&s)), RAMP as usize, "a copy keeps each value");
    run(&mut s, "layer.smartObjects.setTransform", json!({"scaleX": 50}));
    assert!(reds(&object(&s)) > 1000, "{}", reds(&object(&s)));
    run(&mut s, "layer.smartObjects.setTransform", json!({"rotate": 2}));
    assert!(reds(&object(&s)) > 1000, "{}", reds(&object(&s)));
    run(&mut s, "layer.smartObjects.setTransform", json!({"rotate": 0}));
    run(&mut s, "filter.blur.gaussianBlur", json!({"radius": 1}));
    assert!(reds(&object(&s)) > 1000, "{}", reds(&object(&s)));
    assert!(s.v5.smart.objects[&id].warnings.is_empty(), "{:?}", s.v5.smart.objects[&id].warnings);
    assert!(reds(&crate::studio5::compositor::composite_output_deep(&s)) > 256, "the canvas keeps the values");
    assert!(object(&s).to_surface(deep::pixels::Transfer::Encoded).data == layer(&s, id).pixels.data);
    // A filter without a float version says so.
    run(&mut s, "filter.sketch.stamp", json!({}));
    let warnings = &s.v5.smart.objects[&id].warnings;
    assert!(warnings.len() == 1 && warnings[0].contains("8 bits"), "{warnings:?}");
}

#[test]
fn a_smart_object_keeps_values_above_white() {
    let (mut s, id) = deep_object("image.mode.32BitsPerChannel", 4.0);
    let top = |s: &StudioSession| deep::resolve(s, id).unwrap().rgba.chunks_exact(4).map(|p| p[0]).fold(0.0, f32::max);
    assert!((top(&s) - 4.0).abs() < 1.0e-6);
    run(&mut s, "layer.smartObjects.setTransform", json!({"scaleX": 50}));
    assert!(top(&s) > 3.9, "{}", top(&s));
    run(&mut s, "filter.blur.gaussianBlur", json!({"radius": 1}));
    assert!(top(&s) > 3.5, "{}", top(&s));
}

#[test]
fn an_8_bit_document_has_the_bytes_of_the_8_bit_path() {
    let (mut s, id) = smart_document();
    run(&mut s, "layer.smartObjects.setTransform", json!({"scaleX": 70, "rotate": 10}));
    run(&mut s, "filter.blur.gaussianBlur", json!({"radius": 1.5}));
    let o = s.v5.smart.objects[&id].clone();
    let r = o.rendered.unwrap();
    let area = geom::PixelRect::new(r.x, r.y, r.w, r.h);
    let placed = resample::Placed::new(40, 30, &o.quad, None).unwrap();
    let drawn = placed.draw(&SourceImage::new(gradient(40, 30)), o.sampling, None, resample::Detail::Final).unwrap();
    let io = IoPolicy::unrestricted();
    let stage = filters::Stage { area, quad: &o.quad, io: &io };
    let (want, _) = o.filters.run(&render::embed(drawn, area).pixels, &stage, None).unwrap();
    assert!(layer(&s, id).pixels.data == want.data);
    assert!(s.v5.deep.layers.is_empty() && deep::resolve(&s, id).is_none());
}
