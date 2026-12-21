//! Tests of the runner: targets, selection, locks, growth, masks, fade, previews and cancel.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use serde_json::{Value, json};

use super::registry::{FilterContext, PROGRESS_DONE};
use super::*;
use crate::rt_core::color::{BitDepth, BlendMode, Rgba8};
use crate::rt_core::geom::Rect;
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio_pro3::AlphaChannel;

/// A picture with soft colors, sharp edges and a few transparent pixels.
pub fn picture(w: u32, h: u32, transparent: bool) -> Surface {
    let mut s = Surface::blank(w, h);
    let mut n = 99u32;
    for y in 0..h {
        for x in 0..w {
            n = n.wrapping_mul(1664525).wrapping_add(1013904223);
            let grain = (n >> 28) as i32;
            let c = |v: i32| (v + grain).clamp(0, 255) as u8;
            let box_ = if (x / 9 + y / 7) % 3 == 0 { 90 } else { 0 };
            let a = if !transparent {
                255
            } else if (x + y) % 11 == 0 {
                0
            } else {
                255 - ((x * 5 + y * 3) % 200) as u8
            };
            s.set_pixel(x, y, Rgba8::new(c((x * 3 % 200) as i32), c(box_ + (y * 2 % 120) as i32), c(180 - box_), a));
        }
    }
    s
}

/// A document with a background and a pixel layer of `w` x `h` at `(x, y)` on top.
fn session(cw: u32, ch: u32, w: u32, h: u32, x: i32, y: i32) -> StudioSession {
    let mut s = StudioSession::new_blank("Test", cw, ch, Rgba8::white());
    let mut l = crate::rt_core::doc::Layer::new_raster(77, b"Top", w, h, Rgba8::transparent());
    l.pixels = picture(w, h, false);
    (l.offset_x, l.offset_y) = (x, y);
    s.doc.layers.push(l);
    s.doc.active_layer = s.doc.layers.len() - 1;
    s
}

fn select(s: &mut StudioSession, x: u32, y: u32, w: u32, h: u32, v: u8) {
    let mut m = Mask8::new(s.doc.w, s.doc.h, 0);
    for j in y..y + h {
        for i in x..x + w {
            m.set(i, j, v);
        }
    }
    s.doc.selection = m;
    s.doc.has_selection = true;
}

fn top(s: &StudioSession) -> &crate::rt_core::doc::Layer {
    &s.doc.layers[s.doc.active_layer]
}

const GAUSS: &str = "filter.blur.gaussianBlur";

#[test]
fn a_filter_runs_through_the_command_and_undo_restores_the_pixels() {
    let mut s = session(80, 60, 80, 60, 0, 0);
    let before = top(&s).pixels.data.clone();
    let out = s.dispatch(GAUSS, &json!({"radius": 3})).unwrap();
    assert_eq!(out["filter"], GAUSS);
    assert_eq!((&out["target"], &out["layer"], &out["area"]), (&json!("layer"), &json!(77), &json!([0, 0, 80, 60])));
    assert!(out["changedPixels"].as_u64().unwrap() > 4000);
    assert_ne!(top(&s).pixels.data, before);
    assert!(s.undo());
    assert_eq!(top(&s).pixels.data, before);
}

#[test]
fn errors_do_not_change_the_document_or_the_history() {
    let mut s = session(40, 40, 40, 40, 0, 0);
    s.dirty = false;
    let (steps, before) = (s.past.len(), top(&s).pixels.data.clone());
    let refuse = |s: &mut StudioSession, p: Value, text: &str| {
        let e = s.dispatch(GAUSS, &p).unwrap_err();
        assert!(e.contains(text), "{p}: {e}");
    };
    refuse(&mut s, json!({"radius": -1}), "radius");
    refuse(&mut s, json!({"radius": "x"}), "radius");
    refuse(&mut s, json!({"target": "nose"}), "target");
    refuse(&mut s, json!({"target": 3}), "target");
    refuse(&mut s, json!({"target": "selection"}), "no selection");
    refuse(&mut s, json!({"target": "alpha:0"}), "alpha channel");
    refuse(&mut s, json!({"filterMask": "layerMask"}), "no mask");
    refuse(&mut s, json!({"edgeMode": "x"}), "edgeMode");
    refuse(&mut s, json!([1]), "object");
    let last = s.dispatch("filter.last", &json!({})).unwrap_err();
    assert!(last.contains("No filter"), "{last}");
    let i = s.doc.active_layer;
    s.doc.layers[i].flags.locked_pixels = true;
    refuse(&mut s, json!({}), "locked");
    s.doc.layers[i].flags.locked_pixels = false;
    s.doc.layers[i].flags.locked_all = true;
    refuse(&mut s, json!({"target": "mask"}), "locked");
    s.doc.layers[i].flags.locked_all = false;
    s.doc.layers[i].flags.alpha_lock = true;
    refuse(&mut s, json!({"target": "transparency"}), "locked");
    assert_eq!((s.past.len(), s.dirty), (steps, false));
    assert_eq!(top(&s).pixels.data, before);
}

#[test]
fn a_selection_limits_the_change_and_its_edge_mixes() {
    let mut s = session(60, 50, 60, 50, 0, 0);
    let before = top(&s).pixels.clone_surface();
    select(&mut s, 10, 12, 20, 15, 255);
    s.doc.selection.set(10, 12, 128);
    let out = s.dispatch(GAUSS, &json!({"radius": 4})).unwrap();
    assert_eq!(out["area"], json!([10, 12, 20, 15]));
    let after = top(&s).pixels.clone_surface();
    let mut full = session(60, 50, 60, 50, 0, 0);
    full.dispatch(GAUSS, &json!({"radius": 4})).unwrap();
    let full = &top(&full).pixels;
    for y in 0..50 {
        for x in 0..60 {
            let (b, a, f) = (before.get_pixel(x, y), after.get_pixel(x, y), full.get_pixel(x, y));
            if (10..30).contains(&x) && (12..27).contains(&y) {
                let want = if (x, y) == (10, 12) { super::super::edit::mix(b, f, 128) } else { f };
                assert_eq!(a, want, "the blur also reads the pixels outside the selection: {x} {y}");
            } else {
                assert_eq!(a, b, "{x} {y}");
            }
        }
    }
}

#[test]
fn a_selection_that_misses_the_layer_gives_an_error() {
    let mut s = session(100, 60, 20, 20, 5, 5);
    select(&mut s, 60, 40, 10, 10, 255);
    assert!(s.dispatch("filter.blur.average", &json!({})).unwrap_err().contains("selection"));
    // A blur grows the layer, so it can reach a selection near the layer.
    select(&mut s, 26, 5, 10, 10, 255);
    let out = s.dispatch(GAUSS, &json!({"radius": 3})).unwrap();
    assert_eq!(out["layerBounds"][0], json!(5));
    assert!(out["layerBounds"][2].as_i64().unwrap() > 20);
}

#[test]
fn a_blur_extends_a_small_layer_and_the_options_stop_it() {
    let mut s = session(100, 80, 20, 16, 30, 32);
    let before = s.composite_output();
    s.dispatch(GAUSS, &json!({"radius": 3})).unwrap();
    let l = top(&s);
    assert!(l.offset_x < 24 && l.offset_y < 26 && l.pixels.w > 32 && l.pixels.h > 28, "{} {} {}", l.offset_x, l.pixels.w, l.pixels.h);
    let edge = l.pixels.opaque_bounds();
    assert_eq!((edge.x, edge.y, edge.w, edge.h), (0, 0, l.pixels.w, l.pixels.h), "no empty border");
    // The blurred edge is half transparent exactly at the old edge of the layer.
    let a = |x: i32| l.pixels.get_pixel((x - l.offset_x) as u32, (40 - l.offset_y) as u32).a as i32;
    assert!((a(29) + a(30) - 255).abs() <= 2, "{} {}", a(29), a(30));
    s.undo();
    assert_eq!((top(&s).pixels.w, top(&s).offset_x), (20, 30), "undo restores the size and the position");
    assert_eq!(s.composite_output().data, before.data);

    s.dispatch(GAUSS, &json!({"radius": 3, "extendBounds": false})).unwrap();
    assert_eq!((top(&s).pixels.w, top(&s).offset_x), (20, 30));
    assert!(top(&s).pixels.get_pixel(0, 8).a < 160, "the edge is still soft");
    s.undo();
    s.dispatch(GAUSS, &json!({"radius": 3, "edgeMode": "repeat"})).unwrap();
    assert!(top(&s).pixels.data.chunks(4).all(|p| p[3] == 255));
    s.undo();
    let i = s.doc.active_layer;
    s.doc.layers[i].flags.alpha_lock = true;
    s.dispatch(GAUSS, &json!({"radius": 3})).unwrap();
    assert!(top(&s).pixels.w == 20 && top(&s).pixels.data.chunks(4).all(|p| p[3] == 255), "the alpha lock keeps the transparency");
}

#[test]
fn a_layer_that_fills_the_canvas_keeps_opaque_edges() {
    let mut s = session(50, 40, 50, 40, 0, 0);
    s.dispatch(GAUSS, &json!({"radius": 5})).unwrap();
    assert!(top(&s).pixels.w == 50 && top(&s).pixels.data.chunks(4).all(|p| p[3] == 255));
    s.undo();
    s.dispatch(GAUSS, &json!({"radius": 5, "edgeMode": "transparent"})).unwrap();
    assert!(top(&s).pixels.w > 50);
}

#[test]
fn an_adjustment_layer_and_the_target_mask_filter_the_mask() {
    let mut s = session(60, 40, 60, 40, 0, 0);
    let i = s.doc.active_layer;
    s.doc.layers[i].has_mask = true;
    s.doc.layers[i].mask = Mask8::new(60, 40, 0);
    for y in 0..40 {
        for x in 30..60 {
            s.doc.layers[i].mask.set(x, y, 255);
        }
    }
    let pixels = top(&s).pixels.data.clone();
    let out = s.dispatch(GAUSS, &json!({"radius": 4, "target": "mask"})).unwrap();
    assert_eq!(out["target"], "mask");
    let m = &top(&s).mask;
    assert!(m.get(28, 20) > 60 && m.get(28, 20) < 128 && m.get(5, 20) == 0 && m.get(55, 20) == 255);
    assert_eq!(top(&s).pixels.data, pixels, "the pixels stay");
    assert!(s.undo());
    assert_eq!(top(&s).mask.get(28, 20), 0);

    s.doc.layers[i].kind = crate::rt_core::doc::LayerKind::Adjustment;
    s.doc.layers[i].has_pixels = false;
    assert_eq!(s.dispatch(GAUSS, &json!({"radius": 4})).unwrap()["target"], "mask");
    s.doc.layers[i].kind = crate::rt_core::doc::LayerKind::Shape;
    assert!(s.dispatch(GAUSS, &json!({"radius": 4})).unwrap_err().contains("no pixels"));
}

#[test]
fn channels_transparency_selection_and_saved_selections_are_targets() {
    let mut s = session(40, 30, 40, 30, 0, 0);
    let before = top(&s).pixels.clone_surface();
    s.dispatch(GAUSS, &json!({"radius": 2, "target": "green"})).unwrap();
    let after = top(&s).pixels.clone_surface();
    let mut all = session(40, 30, 40, 30, 0, 0);
    all.dispatch(GAUSS, &json!({"radius": 2})).unwrap();
    for (i, (b, a)) in before.data.chunks(4).zip(after.data.chunks(4)).enumerate() {
        assert_eq!((b[0], b[2], b[3]), (a[0], a[2], a[3]));
        assert_eq!(a[1], top(&all).pixels.data[i * 4 + 1], "one channel gives the same values as the complete filter");
    }
    s.undo();
    select(&mut s, 10, 10, 10, 10, 255);
    s.dispatch(GAUSS, &json!({"radius": 2, "target": "selection"})).unwrap();
    assert!(s.doc.selection.get(9, 15) > 60 && s.doc.selection.get(9, 15) < 128);
    s.undo();
    assert_eq!(s.doc.selection.get(9, 15), 0);
    s.doc.has_selection = false;
    let mask = s.doc.selection.clone_mask();
    s.alpha_channels.push(AlphaChannel { name: "Edge é".into(), mask, visible: true, tint: Rgba8::black() });
    assert_eq!(s.dispatch(GAUSS, &json!({"radius": 2, "target": "alpha:Edge é"})).unwrap()["target"], "alpha:0");
    assert!(s.alpha_channels[0].mask.get(9, 15) > 60);
    let i = s.doc.active_layer;
    s.doc.layers[i].pixels.set_pixel(5, 5, Rgba8::new(9, 9, 9, 0));
    s.dispatch(GAUSS, &json!({"radius": 1, "target": "transparency"})).unwrap();
    let p = top(&s).pixels.get_pixel(5, 6);
    assert!(p.a < 255 && [p.r, p.g, p.b] == [before.get_pixel(5, 6).r, before.get_pixel(5, 6).g, before.get_pixel(5, 6).b]);
}

#[test]
fn a_filter_mask_weights_the_result() {
    let mut s = session(40, 30, 40, 30, 0, 0);
    let before = top(&s).pixels.clone_surface();
    let mut mask = Mask8::new(40, 30, 0);
    for y in 0..30 {
        for x in 20..40 {
            mask.set(x, y, 255);
        }
    }
    s.alpha_channels.push(AlphaChannel { name: "m".into(), mask, visible: true, tint: Rgba8::black() });
    let changed = |s: &StudioSession, x: u32| (0..30).any(|y| top(s).pixels.get_pixel(x, y) != before.get_pixel(x, y));
    s.dispatch(GAUSS, &json!({"radius": 2, "filterMask": "alpha:0"})).unwrap();
    assert!(!changed(&s, 19) && changed(&s, 20));
    s.undo();
    s.dispatch(GAUSS, &json!({"radius": 2, "filterMask": "alpha:m", "filterMaskInvert": true})).unwrap();
    assert!(changed(&s, 19) && !changed(&s, 20));
}

#[test]
fn the_last_filter_runs_again_with_the_same_values() {
    let mut s = session(40, 30, 40, 30, 0, 0);
    s.dispatch("filter.blur.boxBlur", &json!({"radius": 2, "target": "red"})).unwrap();
    let once = top(&s).pixels.data.clone();
    assert_eq!(s.v5.filters.last_label(), Some("Box Blur"));
    let out = s.dispatch("filter.last", &json!({})).unwrap();
    assert_eq!((&out["filter"], &out["target"], &out["params"]["radius"]), (&json!("filter.blur.boxBlur"), &json!("red"), &json!(2.0)));
    assert_ne!(top(&s).pixels.data, once);
    s.v5.filters.on_document_replaced(&s.doc);
    assert!(s.v5.filters.last.is_some() && s.v5.filters.fade.is_none());
}

#[test]
fn fade_mixes_the_result_with_the_pixels_from_before() {
    let mut s = session(100, 80, 40, 30, 20, 20);
    select(&mut s, 25, 25, 20, 20, 255);
    select_soft(&mut s);
    let before = top(&s).pixels.clone_surface();
    s.dispatch(GAUSS, &json!({"radius": 3})).unwrap();
    let after = top(&s).pixels.clone_surface();
    let keep = s.v5.filters.fade.clone();
    let out = fade(&mut s, 50.0, BlendMode::Normal).unwrap();
    assert_eq!(out["filter"], "Gaussian Blur");
    let half = top(&s).pixels.clone_surface();
    for ((b, a), h) in before.data.iter().zip(&after.data).zip(&half.data) {
        assert!((*h as i32 * 2 - *b as i32 - *a as i32).abs() <= 2, "{b} {a} {h}");
    }
    assert!(fade(&mut s, 50.0, BlendMode::Normal).is_err(), "a filter can fade one time");
    s.undo();
    assert_eq!(top(&s).pixels.data, after.data);
    s.v5.filters.fade = keep.clone();
    fade(&mut s, 0.0, BlendMode::Multiply).unwrap();
    assert_eq!(top(&s).pixels.data, before.data);
    s.undo();
    // Another blend mode changes only the pixels that the filter changed.
    s.v5.filters.fade = keep.clone();
    fade(&mut s, 100.0, BlendMode::Multiply).unwrap();
    let (m, p, q) = (top(&s).pixels.get_pixel(15, 15), before.get_pixel(15, 15), after.get_pixel(15, 15));
    assert!((m.r as i32 - (p.r as i32 * q.r as i32 + 127) / 255).abs() <= 1);
    assert_eq!(top(&s).pixels.get_pixel(1, 1), before.get_pixel(1, 1));
    s.undo();
    // A change after the filter makes the fade impossible.
    s.v5.filters.fade = keep;
    let i = s.doc.active_layer;
    s.doc.layers[i].pixels.set_pixel(0, 0, Rgba8::black());
    assert!(fade(&mut s, 50.0, BlendMode::Normal).unwrap_err().contains("changed"));
}

fn select_soft(s: &mut StudioSession) {
    for y in 25..45 {
        s.doc.selection.set(25, y, 100);
    }
}

#[test]
fn fade_also_works_for_a_layer_that_the_filter_extended() {
    let mut s = session(100, 80, 20, 20, 40, 30);
    let before = s.composite_output();
    s.dispatch(GAUSS, &json!({"radius": 4})).unwrap();
    assert!(top(&s).pixels.w > 20);
    fade(&mut s, 0.0, BlendMode::Normal).unwrap();
    assert_eq!(s.composite_output().data, before.data);
}

#[test]
fn a_preview_of_a_region_is_equal_to_the_final_result() {
    for (id, params) in [
        (GAUSS, json!({"radius": 5})),
        ("filter.blur.motionBlur", json!({"distance": 9, "angle": 30})),
        ("filter.blur.radialBlur", json!({"amount": 12})),
    ] {
        let mut s = session(120, 90, 70, 50, 20, 15);
        select(&mut s, 10, 10, 60, 40, 200);
        let region = Rect { x: 13, y: 9, w: 50, h: 37 };
        let part = preview(&s, id, &params, region, 1.0).unwrap();
        assert_eq!((part.w, part.h), (50, 37));
        s.dispatch(id, &params).unwrap();
        let l = top(&s);
        for y in 0..37 {
            for x in 0..50 {
                let (lx, ly) = (x as i32 + 13 - l.offset_x, y as i32 + 9 - l.offset_y);
                let want = if lx < 0 || ly < 0 { Rgba8::transparent() } else { l.pixels.get_pixel(lx as u32, ly as u32) };
                let p = part.get_pixel(x, y);
                let d = [p.r.abs_diff(want.r), p.g.abs_diff(want.g), p.b.abs_diff(want.b)].into_iter().max().unwrap();
                // The recursive blur and the rounding of pixels with little alpha can differ by 1.
                assert!((d <= 1 || p.a < 40) && p.a.abs_diff(want.a) <= 1, "{id} {x} {y}: {p:?} {want:?}");
            }
        }
    }
}

#[test]
fn a_small_preview_looks_like_the_reduced_result() {
    let mut s = session(200, 160, 200, 160, 0, 0);
    let region = Rect { x: 20, y: 10, w: 120, h: 100 };
    let small = preview(&s, GAUSS, &json!({"radius": 8}), region, 0.5).unwrap();
    assert_eq!((small.w, small.h), (60, 50));
    s.dispatch(GAUSS, &json!({"radius": 8})).unwrap();
    for (x, y) in [(3, 4), (30, 20), (55, 45)] {
        let (a, b) = (small.get_pixel(x, y), top(&s).pixels.get_pixel(20 + x * 2, 10 + y * 2));
        assert!(a.r.abs_diff(b.r) <= 4 && a.g.abs_diff(b.g) <= 4 && a.b.abs_diff(b.b) <= 4, "{a:?} {b:?}");
    }
    assert_eq!(preview(&s, GAUSS, &json!({}), Rect { x: 0, y: 0, w: 7, h: 5 }, 0.3).unwrap().w, 3);
    assert!(preview(&s, GAUSS, &json!({}), region, f32::NAN).is_err());
    assert!(preview(&s, GAUSS, &json!({}), Rect { x: 0, y: 0, w: 0, h: 5 }, 1.0).is_err());
    assert!(preview(&s, "filter.none", &json!({}), region, 1.0).is_err());
    let past_edge = preview(&s, GAUSS, &json!({}), Rect { x: 190, y: 150, w: 40, h: 40 }, 1.0).unwrap();
    assert_eq!((past_edge.w, past_edge.get_pixel(30, 30).a), (40, 0));
}

#[test]
fn cancel_stops_a_job_and_a_job_works_on_another_thread() {
    let mut s = session(90, 70, 90, 70, 0, 0);
    let before = top(&s).pixels.data.clone();
    let spec = find(GAUSS).unwrap();
    let params = json!({"radius": 7});
    let cancel = AtomicBool::new(true);
    let control = Control { cancel: Some(&cancel), progress: None };
    assert_eq!(run_with(&mut s, spec, &params, &control).unwrap_err(), registry::CANCELLED);
    assert_eq!((top(&s).pixels.data == before, s.past.len()), (true, 0));

    let job = Job::prepare(&s, spec, &params).unwrap().into_owned();
    let (output, progress) = std::thread::spawn(move || {
        let progress = AtomicU32::new(0);
        let out = job.compute(&Control { cancel: None, progress: Some(&progress) }).unwrap();
        (out, progress.load(Ordering::Relaxed))
    })
    .join()
    .unwrap();
    assert_eq!(progress, PROGRESS_DONE);
    output.commit(&mut s, &params).unwrap();
    let threaded = top(&s).pixels.data.clone();
    s.undo();
    s.dispatch(GAUSS, &params).unwrap();
    assert_eq!(top(&s).pixels.data, threaded);

    // A result for old pixels must not replace newer ones.
    let output = Job::prepare(&s, spec, &params).unwrap().into_owned().compute(&Control::default()).unwrap();
    let i = s.doc.active_layer;
    s.doc.layers[i].pixels.set_pixel(3, 3, Rgba8::black());
    assert!(output.commit(&mut s, &params).unwrap_err().contains("changed"));
}

#[test]
fn deep_layers_keep_values_that_eight_bits_cannot_hold() {
    let mut s = session(64, 40, 64, 40, 0, 0);
    s.bit_depth = BitDepth::U16;
    // A ramp with 1/4 of an 8-bit step for each pixel.
    let deep: Vec<f32> = (0..64 * 40).flat_map(|i| [(i % 64) as f32 / 1020.0, 0.5, 0.5, 1.0]).collect();
    let i = s.doc.active_layer;
    s.v5.deep.layers.insert(77, DeepBuffer { w: 64, h: 40, rgba: Arc::new(deep.clone()) });
    s.doc.layers[i].pixels.data = deep.iter().map(|v| (v * 255.0 + 0.5) as u8).collect();
    let out = s.dispatch(GAUSS, &json!({"radius": 2})).unwrap();
    assert_eq!(out["precision"], "32-bit float");
    let d = s.v5.deep.layer(77).unwrap();
    for x in 12..52 {
        let v = d.rgba[(20 * 64 + x) * 4];
        assert!((v - x as f32 / 1020.0).abs() < 1e-5, "a ramp stays a ramp: {x} {v}");
        assert_eq!(top(&s).pixels.data[(20 * 64 + x) * 4], (v * 255.0 + 0.5) as u8);
    }
    // A filter without a deep version keeps the exact values where nothing changed.
    select(&mut s, 0, 0, 10, 10, 255);
    let out = s.dispatch("filter.blur.average", &json!({})).unwrap();
    assert_eq!(out["precision"], "8-bit");
    let e = s.v5.deep.layer(77).unwrap();
    assert_eq!(e.rgba[(20 * 64 + 30) * 4], s.v5.deep.layer(77).unwrap().rgba[(20 * 64 + 30) * 4]);
    assert!((e.rgba[(20 * 64 + 31) * 4] - 31.0 / 1020.0).abs() < 1e-5);
}

#[test]
fn a_fade_keeps_sixteen_bits() {
    let mut s = session(64, 40, 64, 40, 0, 0);
    s.bit_depth = BitDepth::U16;
    let deep: Vec<f32> = (0..64 * 40).flat_map(|i| [(i % 64) as f32 / 1020.0, 0.5, 0.5, 1.0]).collect();
    let i = s.doc.active_layer;
    s.doc.layers[i].pixels.data = deep.iter().map(|v| (v * 255.0 + 0.5) as u8).collect();
    s.v5.deep.layers.insert(77, DeepBuffer { w: 64, h: 40, rgba: Arc::new(deep) });
    s.dispatch(GAUSS, &json!({"radius": 2})).unwrap();
    fade(&mut s, 50.0, BlendMode::Normal).unwrap();
    let d = s.v5.deep.layer(77).unwrap();
    for x in 12..52 {
        let v = d.rgba[(20 * 64 + x) * 4];
        assert!((v - x as f32 / 1020.0).abs() < 2e-5, "a mix of two equal ramps is the same ramp: {x} {v}");
    }
}

#[test]
fn a_preview_of_deep_pixels_starts_at_the_right_position() {
    let mut s = session(64, 40, 64, 40, 0, 0);
    s.bit_depth = BitDepth::U16;
    let params = json!({"radius": 2});
    let part = preview(&s, GAUSS, &params, Rect { x: 10, y: 12, w: 20, h: 16 }, 1.0).unwrap();
    s.dispatch(GAUSS, &params).unwrap();
    for y in 0..16 {
        for x in 0..20 {
            let (a, b) = (part.get_pixel(x, y), top(&s).pixels.get_pixel(x + 10, y + 12));
            assert!(a.r.abs_diff(b.r) <= 1 && a.g.abs_diff(b.g) <= 1 && a.b.abs_diff(b.b) <= 1, "{x} {y}: {a:?} {b:?}");
        }
    }
}

/// The mean difference between the fast picture of a part and the complete result in the same size.
fn quick_difference(mut s: StudioSession, id: &str, params: &Value, step: u32, part: Rect) -> f64 {
    use crate::studio5::project::history::StateRef;
    assert!(quick::is_quick(&s, id, params), "{id}");
    let copy = s.session_from_state(StateRef::Step(s.past.len())).unwrap();
    let (small, at) = quick::Quick::new(copy, step).unwrap().picture(&s, id, params, part).unwrap();
    assert!(at.x <= part.x && at.y <= part.y && at.x + at.w >= part.x + part.w && at.y + at.h >= part.y + part.h);
    s.dispatch(id, params).unwrap();
    let full = s.composite_rgba();
    let (mut sum, mut count) = (0.0, 0.0);
    for y in 0..small.h {
        for x in 0..small.w {
            let (mut mean, mut n) = ([0f64; 4], 0.0);
            for (px, py) in (0..step * step).map(|i| (at.x + x * step + i % step, at.y + y * step + i / step)) {
                if px < full.w && py < full.h {
                    let p = full.get_pixel(px, py);
                    mean.iter_mut().zip([p.r, p.g, p.b, p.a]).for_each(|(m, v)| *m += v as f64);
                    n += 1.0;
                }
            }
            let p = small.get_pixel(x, y);
            for (m, v) in mean.iter().zip([p.r, p.g, p.b, p.a]) {
                sum += (m / n - v as f64).abs();
                count += 1.0;
            }
        }
    }
    sum / count
}

#[test]
fn a_fast_picture_is_near_the_complete_result() {
    use crate::studio5::adjust::model::Adjustment;
    let mut levels = Adjustment::new("levels").unwrap();
    if let Adjustment::Levels(l) = &mut levels {
        (l.channels[0].input_black, l.channels[0].gamma, l.channels[0].input_white) = (12, 1.3, 240);
    }
    let levels = json!({"model": levels.to_json(), "direct": true});
    for (id, params) in [(GAUSS, json!({"radius": 8})), ("image.adjustments.levels", levels)] {
        for step in [1, 2, 4] {
            // The layer has its own position, blend mode, opacity and mask, and a selection limits the command.
            let mut s = session(240, 160, 200, 140, 12, 8);
            select(&mut s, 40, 20, 150, 100, 255);
            let l = &mut s.doc.layers[1];
            (l.blend, l.opacity, l.has_mask) = (BlendMode::Multiply, 180, true);
            l.mask = Mask8::new(240, 160, 255);
            (0..160 * 240).for_each(|i| l.mask.set(i % 240, i / 240, (i % 240) as u8));
            let d = quick_difference(s, id, &params, step, Rect { x: 16, y: 12, w: 176, h: 120 });
            assert!(d < 2.0, "{id}, 1:{step}: {d}");
        }
    }
}

#[test]
fn the_gallery_command_opens_the_window_or_applies_a_list() {
    let mut s = session(48, 36, 48, 36, 0, 0);
    let (before, steps) = (top(&s).pixels.data.clone(), s.past.len());
    let out = s.dispatch("filter.filterGallery", &json!({})).unwrap();
    assert_eq!(out["ui_action"], "filterGallery");
    assert!(s.past.len() == steps && top(&s).pixels.data == before, "the window changes nothing");
    let out = s.dispatch("filter.filterGallery", &json!({"entries": [{"id": "filter.sketch.stamp"}]})).unwrap();
    assert_eq!(out["applied"], json!(["filter.sketch.stamp"]));
    assert!(s.past.len() == steps + 1 && top(&s).pixels.data != before);
}

#[test]
fn a_loaded_texture_comes_from_a_layer() {
    let mut s = session(48, 48, 48, 48, 0, 0);
    let i = s.doc.active_layer;
    s.doc.layers[i].pixels = Surface::new(48, 48, Rgba8::new(128, 128, 128, 255));
    let mut l = crate::rt_core::doc::Layer::new_raster(78, b"Stripes", 48, 48, Rgba8::white());
    for y in 0..48 {
        for x in (0..48u32).filter(|x| x / 6 % 2 == 0) {
            l.pixels.set_pixel(x, y, Rgba8::black());
        }
    }
    s.doc.layers.insert(0, l);
    s.doc.active_layer += 1;
    let run = |s: &mut StudioSession, params: &Value| {
        let out = s.dispatch("filter.texture.texturizer", params).unwrap();
        assert!(out.get("ignored").is_none(), "{out}");
        let data = top(s).pixels.data.clone();
        s.undo();
        data
    };
    let flat = |px: &[u8]| px.chunks(4).all(|p| p == &px[..4]);
    // Without an id, the texture is the white background, which has no structure.
    assert!(flat(&run(&mut s, &json!({"texture": "Loaded", "relief": 20}))));
    assert!(!flat(&run(&mut s, &json!({"texture": "Loaded", "relief": 20, "textureLayer": 78}))));
    assert!(s.dispatch("filter.texture.texturizer", &json!({"texture": "Loaded", "textureLayer": 999})).is_err());
}

#[test]
fn hdr_values_above_one_survive_in_32_bit_documents() {
    let mut s = session(40, 40, 40, 40, 0, 0);
    s.bit_depth = BitDepth::F32;
    let i = s.doc.active_layer;
    let mut px = vec![0.0f32; 40 * 40 * 4];
    for (n, p) in px.chunks_mut(4).enumerate() {
        p.copy_from_slice(&[if n == 20 * 40 + 20 { 100.0 } else { 0.0 }, 0.2, 0.2, 1.0]);
    }
    s.doc.layers[i].pixels = Surface::new(40, 40, Rgba8::new(0, 124, 124, 255));
    // The 8-bit copy must agree with the float pixels, or its values are a newer change.
    s.doc.layers[i].pixels.set_pixel(20, 20, Rgba8::new(255, 124, 124, 255));
    s.v5.deep.layers.insert(77, DeepBuffer { w: 40, h: 40, rgba: Arc::new(px) });
    s.dispatch(GAUSS, &json!({"radius": 1})).unwrap();
    let d = s.v5.deep.layer(77).unwrap();
    let v = d.rgba[(20 * 40 + 20) * 4];
    assert!(v > 14.0 && v < 18.0, "the peak of the Gaussian is 1 / (2 pi): {v}");
    // The 8-bit copy uses the sRGB curve.
    let p = top(&s).pixels.get_pixel(20, 20);
    assert_eq!((p.r, p.g), (255, 124));
}

#[test]
fn bands_give_the_same_result_as_the_complete_image() {
    let s = session(90, 400, 90, 400, 0, 0);
    for (id, params) in [
        ("filter.blur.boxBlur", json!({"radius": 3})),
        (GAUSS, json!({"radius": 7})),
        ("filter.blur.motionBlur", json!({"angle": 60, "distance": 20})),
    ] {
        let job = Job::prepare(&s, find(id).unwrap(), &params).unwrap();
        let progress = AtomicU32::new(0);
        let control = Control { cancel: None, progress: Some(&progress) };
        let bands = job.compute_in_bands(&control, 9000).unwrap();
        let whole = job.compute(&Control::default()).unwrap();
        assert!(bands.differs_by_at_most(&whole, 1), "{id}");
        assert_eq!(progress.load(Ordering::Relaxed), PROGRESS_DONE);
    }
}

/// The default values, the smallest and the largest values, and each value of each choice.
fn variants(f: &FilterSpec) -> Vec<Value> {
    use crate::studio5::params::ParamKind;
    let all = |pick: &dyn Fn(&ParamKind) -> Option<Value>| -> Value {
        Value::Object(f.params.iter().filter_map(|p| Some((p.key.to_string(), pick(&p.kind)?))).collect())
    };
    let mut out = vec![
        json!({}),
        all(&|k| match *k {
            ParamKind::Int { min, .. } => Some(json!(min)),
            ParamKind::Float { min, .. } => Some(json!(min)),
            ParamKind::Bool { .. } => Some(json!(false)),
            _ => None,
        }),
        all(&|k| match *k {
            ParamKind::Int { max, .. } => Some(json!(max)),
            ParamKind::Float { max, .. } => Some(json!(max)),
            ParamKind::Bool { .. } => Some(json!(true)),
            _ => None,
        }),
    ];
    for p in f.params {
        if let ParamKind::Choice { options, .. } = p.kind {
            out.extend(options.iter().map(|o| Value::Object([(p.key.to_string(), json!(o))].into_iter().collect())));
        }
    }
    out
}

#[test]
fn every_filter_accepts_all_its_values_and_small_images() {
    use rayon::prelude::*;
    let list: Vec<&FilterSpec> = all().collect();
    assert!(list.len() >= 69, "{} filters", list.len());
    list.par_iter().for_each(|f| {
        for p in variants(f) {
            let v = f.values(&p).unwrap_or_else(|e| panic!("{} {p}: {e}", f.id));
            for (w, h) in [(1, 1), (1, 40), (40, 1), (64, 48)] {
                for transparent in [false, true] {
                    let s = picture(w, h, transparent);
                    let map = picture(w, h, false);
                    let ctx = FilterContext { map: Some(&map), ..Default::default() };
                    match (f.run)(&s, &v, &ctx) {
                        Ok(out) => assert_eq!((out.w, out.h, out.data.len()), (w, h, s.data.len()), "{} {p}", f.id),
                        // Only a picture without any visible pixel can be a reason to refuse.
                        Err(e) => assert!(s.data.chunks(4).all(|p| p[3] == 0), "{} {p} {w}x{h}: {e}", f.id),
                    }
                    if let Some(deep) = f.run_deep() {
                        let d = DeepBuffer::from_surface(&s);
                        if let Ok(out) = deep(&d, &v, &ctx) {
                            assert_eq!((out.w, out.h, out.rgba.len()), (w, h, s.data.len()), "{} {p}", f.id);
                            assert!(out.rgba.iter().all(|v| v.is_finite()), "{} {p}", f.id);
                        }
                    }
                }
            }
        }
    });
}

#[test]
fn the_number_of_threads_has_no_effect() {
    let pool = |n| rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap();
    let (one, many) = (pool(1), pool(5));
    let s = picture(150, 110, true);
    for f in all() {
        let v = f.values(&json!({})).unwrap();
        let ctx = FilterContext { map: Some(&s), ..Default::default() };
        let go = || (f.run)(&s, &v, &ctx).map(|o| o.data);
        assert!(one.install(go) == many.install(go), "{}", f.id);
        if let Some(deep) = f.run_deep() {
            let d = DeepBuffer::from_surface(&s);
            let go = || deep(&d, &v, &ctx).map(|o| o.rgba);
            assert!(one.install(go) == many.install(go), "{} (float)", f.id);
        }
    }
}

#[test]
fn neutral_values_do_not_change_a_pixel() {
    let s = picture(64, 48, true);
    let map = picture(64, 48, false);
    for (id, p) in [
        ("filter.blur.gaussianBlur", json!({"radius": 0})),
        ("filter.blur.lensBlur", json!({"radius": 0})),
        ("filter.blur.tiltShift", json!({"radius": 0})),
        ("filter.blur.irisBlur", json!({"radius": 0})),
        ("filter.blur.fieldBlur", json!({"radius": 0})),
        ("filter.blur.pathBlur", json!({"speed": 0})),
        ("filter.blur.spinBlur", json!({"angle": 0})),
        ("filter.sharpen.unsharpMask", json!({"amount": 0})),
        ("filter.sharpen.smartSharpen", json!({"amount": 0})),
        ("filter.noise.addNoise", json!({"amount": 0})),
        ("filter.distort.displace", json!({"horizontalScale": 0, "verticalScale": 0})),
        ("filter.distort.pinch", json!({"amount": 0})),
        ("filter.distort.ripple", json!({"amount": 0})),
        ("filter.distort.shear", json!({"top": 0, "middle": 0, "bottom": 0})),
        ("filter.distort.spherize", json!({"amount": 0})),
        ("filter.distort.twirl", json!({"angle": 0})),
        ("filter.distort.wave", json!({"amplitudeMin": 0, "amplitudeMax": 0})),
        ("filter.distort.zigZag", json!({"amount": 0})),
        ("filter.distort.lensDistortion", json!({"amount": 0})),
        ("filter.pixelate.mosaic", json!({"cell": 1})),
        ("filter.other.offset", json!({"horizontal": 0, "vertical": 0})),
        ("filter.other.hsbHsl", json!({"output": "rgb"})),
        ("filter.lens.vignette", json!({"amount": 0})),
        ("filter.lens.chromaticAberration", json!({"strength": 0})),
        ("filter.lens.lensCorrection", json!({})),
    ] {
        let f = find(id).unwrap_or_else(|| panic!("{id} is not in the list"));
        let ctx = FilterContext { map: Some(&map), ..Default::default() };
        let out = (f.run)(&s, &f.values(&p).unwrap(), &ctx).unwrap();
        // The color of a transparent pixel is not visible, so it can change.
        let same = out.data.chunks(4).zip(s.data.chunks(4)).all(|(a, b)| a == b || (a[3] == 0 && b[3] == 0));
        assert!(same, "{id}");
    }
}

/// Filters that average or move pixels must not mix the hidden color of transparent pixels
/// into visible ones.
#[test]
fn trace_contour_ignores_the_color_of_transparent_pixels() {
    let f = all().find(|f| f.id == "filter.stylize.traceContour").unwrap();
    let [dark, light] = [0, 255].map(|hidden| {
        let mut s = Surface::new(16, 16, Rgba8::new(hidden, hidden, hidden, 0));
        (4..12).for_each(|y| (4..12).for_each(|x| s.set_pixel(x, y, Rgba8::new(if x < 8 { 40 } else { 220 }, 90, 200, 255))));
        let out = (f.run)(&s, &f.values(&json!({})).unwrap(), &FilterContext::default()).unwrap();
        out.data.chunks(4).filter(|p| p[3] > 0).flatten().copied().collect::<Vec<u8>>()
    });
    assert!(dark == light && dark.contains(&0), "the contour in the square stays");
}

#[test]
fn hidden_colors_do_not_become_visible() {
    let mut s = Surface::new(48, 48, Rgba8::new(0, 255, 0, 0));
    for y in 12..36 {
        for x in 12..36 {
            s.set_pixel(x, y, Rgba8::new(200, 40, 90, 255));
        }
    }
    let averages = all().filter(|f| ["Blur", "Blur Gallery", "Distort", "Pixelate"].contains(&f.category));
    // These filters give new colors to the visible pixels: ink colors, or a glow in the background color.
    let skip = ["filter.pixelate.pointillize", "filter.pixelate.mezzotint", "filter.pixelate.colorHalftone", "filter.distort.diffuseGlow"];
    for f in averages.filter(|f| f.id.starts_with("filter.") && !skip.contains(&f.id)) {
        let ctx = FilterContext { map: Some(&s), ..Default::default() };
        let out = (f.run)(&s, &f.values(&json!({})).unwrap(), &ctx).unwrap();
        for p in out.data.chunks(4).filter(|p| p[3] > 16) {
            let near = [200, 40, 90].iter().zip(p).all(|(a, b)| b.abs_diff(*a) <= 16);
            assert!(near, "{}: {p:?}", f.id);
        }
    }
}
