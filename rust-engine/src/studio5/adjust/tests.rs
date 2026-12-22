//! Tests of the commands through the session.

use std::collections::HashSet;

use serde_json::{Value, json};

use super::auto::{AutoMode, AutoOptions, Histogram};
use super::local::FloatImage;
use super::*;
use crate::rt_core::color::{BitDepth, Rgba8};
use crate::rt_core::doc::LayerKind;
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::deep::DeepBuffer;
use crate::studio5::{AreaState, params::ParamKind};

const W: u32 = 32;
const H: u32 = 16;

/// A document with many colors and one transparent column.
fn session() -> StudioSession {
    let mut s = StudioSession::new_blank("Test", W, H, Rgba8::white());
    let l = &mut s.doc.layers[0];
    l.pixels = Surface::blank(W, H);
    for y in 0..H {
        for x in 0..W {
            let c = Rgba8::new((x * 8) as u8, (y * 16) as u8, ((x * 37 + y * 91) % 256) as u8, if x == W - 1 { 0 } else { 255 });
            l.pixels.set_pixel(x, y, c);
        }
    }
    s.dirty = false;
    s
}

fn flat(c: [u8; 3]) -> StudioSession {
    StudioSession::new_blank("Test", 8, 8, Rgba8::new(c[0], c[1], c[2], 255))
}

fn run(s: &mut StudioSession, id: &str, p: Value) -> Value {
    s.dispatch(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn pixels(s: &StudioSession) -> Vec<u8> {
    s.doc.layers[s.active_layer_idx()].pixels.data.clone()
}

fn first(s: &StudioSession) -> [u8; 3] {
    let p = pixels(s);
    [p[0], p[1], p[2]]
}

fn ids(prefix: &str) -> Vec<&'static str> {
    COMMANDS.iter().map(|c| c.id).chain(OVERRIDES.iter().copied()).filter(|i| i.starts_with(prefix)).collect()
}

/// The values that a dialog sends if the user changes nothing.
fn dialog_values(id: &str) -> Value {
    let list = Module.params(id).iter().filter(|s| !matches!(s.kind, ParamKind::File { .. }));
    Value::Object(list.map(|s| (s.key.to_string(), s.default_json())).collect())
}

#[test]
fn image_commands_have_one_undo_step_and_useful_results() {
    for id in ids("image.") {
        let mut s = session();
        let (before, steps) = (pixels(&s), s.past.len());
        let p = if id.ends_with("replaceColor") { json!({"color": [0, 0, 0], "hue": 90, "saturation": 20, "lightness": 30}) } else { json!({}) };
        let v = run(&mut s, id, p);
        assert!(v["changedPixels"].is_u64() && v["target"] == "pixels", "{id}: {v}");
        assert_eq!(s.past.len(), steps + 1, "{id}");
        assert!(s.dirty, "{id}");
        let after = pixels(&s);
        let changed = before.chunks(4).zip(after.chunks(4)).filter(|(a, b)| a != b).count() as u64;
        assert_eq!(v["changedPixels"], changed, "{id}");
        // The alpha and the transparent pixels do not change.
        for (a, b) in before.chunks(4).zip(after.chunks(4)) {
            assert!(a[3] == b[3] && (a[3] > 0 || a == b), "{id}");
        }
        s.undo();
        assert!(pixels(&s) == before, "{id}");
    }
}

#[test]
fn the_values_of_an_unchanged_dialog_are_the_defaults() {
    for id in ids("image.").into_iter().chain(ids(NEW_LAYER)) {
        if id.ends_with("replaceColor") {
            continue;
        }
        let (mut a, mut b) = (session(), session());
        run(&mut a, id, json!({}));
        run(&mut b, id, dialog_values(id));
        assert!(pixels(&a) == pixels(&b), "{id}");
        let (x, y) = (&a.doc.layers[a.active_layer_idx()], &b.doc.layers[b.active_layer_idx()]);
        assert_eq!(x.adjustment, y.adjustment, "{id}");
        assert_eq!(x.name, y.name, "{id}");
        if x.kind == LayerKind::Adjustment {
            assert_eq!(a.v5.adjust.model(x).to_json(), b.v5.adjust.model(y).to_json(), "{id}");
        }
    }
}

#[test]
fn a_dialog_can_choose_a_photo_filter_by_its_name() {
    let mut p = dialog_values("image.adjustments.photoFilter");
    let (name, color) = model::PHOTO_FILTERS[3];
    p["filter"] = json!(name);
    let v = run(&mut session(), "image.adjustments.photoFilter", p);
    assert_eq!((&v["params"]["filter"], &v["params"]["color"]), (&json!(name), &json!(color)));
}

#[test]
fn neutral_values_keep_all_pixels() {
    let mut tested = 0;
    for (kind, _) in model::TYPES {
        if Adjustment::new(kind).unwrap().is_neutral() {
            let mut s = session();
            let before = pixels(&s);
            let v = run(&mut s, &format!("{IMAGE}{kind}"), json!({}));
            assert!(pixels(&s) == before && v["changedPixels"] == 0 && v["neutral"] == true, "{kind}");
            tested += 1;
        }
    }
    assert!(tested >= 9, "{tested}");
    for (id, p) in [
        ("shadowsHighlights", json!({"shadows": 0, "highlights": 0, "midtoneContrast": 0})),
        ("hdrToning", json!({"method": "exposureAndGamma", "exposure": 0, "gamma": 1, "saturation": 0, "vibrance": 0})),
        ("hdrToning", json!({"exposure": 0, "gamma": 1, "detail": 0, "saturation": 0})),
        ("matchColor", json!({})),
        ("replaceColor", json!({"color": "#808080"})),
        ("colorGrading", json!({"shadowHue": 40, "blending": 80, "balance": -20})),
        ("dehaze", json!({"amount": 0})),
        ("clarity", json!({"amount": 0})),
        ("texture", json!({"amount": 0})),
    ] {
        let mut s = session();
        let before = pixels(&s);
        run(&mut s, &format!("{IMAGE}{id}"), p.clone());
        let worst = before.iter().zip(pixels(&s)).map(|(a, b)| a.abs_diff(b)).max().unwrap();
        assert_eq!(worst, 0, "{id} {p}");
    }
}

#[test]
fn a_selection_limits_every_image_command() {
    for id in ids("image.") {
        let p = match id.rsplit('.').next().unwrap() {
            "replaceColor" => json!({"color": [0, 0, 0], "fuzziness": 200, "lightness": 60}),
            "brightnessContrast" => json!({"brightness": 60}),
            "levels" => json!({"gamma": 2}),
            "curves" => json!({"points": [[0, 40], [255, 200]]}),
            "exposure" => json!({"exposure": 1}),
            "vibrance" => json!({"saturation": -60}),
            "hueSaturation" => json!({"hue": 90}),
            "colorBalance" => json!({"midtonesCyanRed": 80}),
            "channelMixer" => json!({"redRed": 0, "redGreen": 100}),
            "colorLookup" => json!({"look": "Moonlight"}),
            "selectiveColor" => json!({"neutralsBlack": 60, "blacksYellow": 80, "bluesCyan": 100}),
            "colorGrading" => json!({"globalHue": 30, "globalSaturation": 60}),
            "matchColor" => json!({"luminance": 60}),
            _ => json!({}),
        };
        let mut s = session();
        let before = pixels(&s);
        s.doc.has_selection = true;
        s.doc.selection = Mask8::new(W, H, 0);
        for y in 0..H {
            for x in 0..W {
                s.doc.selection.set(
                    x,
                    y,
                    if x < 12 {
                        255
                    } else if x < 16 {
                        128
                    } else {
                        0
                    },
                );
            }
        }
        let v = run(&mut s, id, p);
        let after = pixels(&s);
        for (i, (a, b)) in before.chunks(4).zip(after.chunks(4)).enumerate() {
            assert!(i as u32 % W < 16 || a == b, "{id} changed a pixel outside the selection");
        }
        // The curves of the editor are neutral, and the tones already use the complete range.
        let neutral = id.ends_with("curvesSpline") || id.ends_with("autoContrast");
        assert!(v["changedPixels"].as_u64().unwrap() > 0 || neutral, "{id}: {v}");
        assert!(s.doc.has_selection, "{id}");
    }
}

#[test]
fn failed_commands_change_nothing() {
    let bad: &[(&str, Value, &str)] = &[
        ("image.adjustments.levels", json!({"gamma": 100}), "gamma"),
        ("image.adjustments.levels", json!({"gamma": "x"}), "gamma"),
        ("image.adjustments.levels", json!({"preset": "No such preset"}), "Unknown preset"),
        ("image.adjustments.levels", json!({"auto": "magic"}), "auto"),
        ("image.adjustments.invert", json!(5), "object"),
        ("image.adjustments.colorLookup", json!({"file": "missing.cube"}), ""),
        ("image.adjustments.shadowsHighlights", json!({"shadows": 101}), "shadows"),
        ("image.adjustments.hdrToning", json!({"method": "x"}), "method"),
        ("image.adjustments.replaceColor", json!({}), "color"),
        ("image.adjustments.matchColor", json!({"sourceLayer": 999}), "999"),
        ("image.adjustments.equalize", json!({"scope": "x"}), "scope"),
        ("image.adjustments.dehaze", json!({"amount": 500}), "amount"),
        ("layer.newAdjustmentLayer.curves", json!({"points": [[0, 0]]}), "points"),
        ("layer.adjustment.edit", json!({"params": {"gamma": 2}}), "not an adjustment layer"),
        ("layer.adjustment.get", json!({"id": 999}), "999"),
        ("layer.adjustment.importPresets", json!({}), "path"),
    ];
    for (id, p, text) in bad {
        let mut s = session();
        let (before, steps, layers) = (pixels(&s), s.past.len(), s.doc.layers.len());
        let e = s.dispatch(id, p).unwrap_err();
        assert!(e.contains(text), "{id} {p}: {e}");
        assert!(pixels(&s) == before && s.past.len() == steps && s.doc.layers.len() == layers && !s.dirty, "{id} {p}");
    }
    for id in ids("image.") {
        let mut s = session();
        s.doc.layers[0].flags.locked_all = true;
        let steps = s.past.len();
        assert!(s.dispatch(id, &json!({"color": [1, 2, 3]})).unwrap_err().contains("locked"), "{id}");
        assert!(s.past.len() == steps && !s.dirty, "{id}");
    }
}

#[test]
fn image_commands_have_known_answers() {
    for (id, p, from, want) in [
        ("invert", json!({}), [10, 20, 30], [245, 235, 225]),
        ("desaturate", json!({}), [200, 100, 50], [125; 3]),
        ("threshold", json!({}), [127; 3], [0; 3]),
        ("threshold", json!({}), [128; 3], [255; 3]),
        ("levels", json!({"inputBlack": 50, "inputWhite": 200}), [125, 50, 200], [128, 0, 255]),
        ("replaceColor", json!({"color": [255, 0, 0], "hue": 120}), [255, 0, 0], [0, 255, 0]),
        ("replaceColor", json!({"color": [0, 0, 255], "hue": 120}), [255, 0, 0], [255, 0, 0]),
        ("replaceColor", json!({"color": [255, 0, 0], "lightness": -100}), [255, 0, 0], [0, 0, 0]),
        // One stop in linear light: (2 * 0.21586)^(1/gamma) for the tone 128 is 176.
        ("hdrToning", json!({"method": "exposureAndGamma", "exposure": 1, "saturation": 0}), [128; 3], [176; 3]),
        ("colorGrading", json!({"globalHue": 30, "globalSaturation": 100}), [0; 3], [0; 3]),
        ("colorGrading", json!({"globalHue": 30, "globalSaturation": 100}), [255; 3], [255; 3]),
        ("clarity", json!({"amount": 100}), [90, 120, 60], [90, 120, 60]),
        ("texture", json!({"amount": 100}), [90, 120, 60], [90, 120, 60]),
    ] {
        let mut s = flat(from);
        run(&mut s, &format!("{IMAGE}{id}"), p.clone());
        let got = first(&s);
        assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1), "{id} {p}: {got:?}, not {want:?}");
    }
}

#[test]
fn automatic_commands_use_the_tones_of_the_layer() {
    let tones = |list: &[[u8; 3]]| {
        let mut s = StudioSession::new_blank("Test", list.len() as u32, 1, Rgba8::white());
        list.iter().enumerate().for_each(|(x, c)| s.doc.layers[0].pixels.set_pixel(x as u32, 0, Rgba8::new(c[0], c[1], c[2], 255)));
        s
    };
    let list = [[50, 60, 70], [100, 100, 100], [200, 180, 220]];
    let get = |s: &StudioSession, i: usize| -> [u8; 3] { pixels(s)[i * 4..i * 4 + 3].try_into().unwrap() };
    // Each channel gets its complete range.
    let mut s = tones(&list);
    let v = run(&mut s, "image.autoTone", json!({}));
    assert_eq!((get(&s, 0), get(&s, 2)), ([0; 3], [255; 3]), "{v}");
    assert_eq!(get(&s, 1), [85, 85, 51]);
    // The same change for all channels: 50 becomes 0 and 220 becomes 255.
    let mut s = tones(&list);
    run(&mut s, "image.adjustments.autoContrast", json!({}));
    assert_eq!((get(&s, 0), get(&s, 2)), ([0, 15, 30], [225, 195, 255]));
    // The dark color becomes black and the light color becomes white.
    let mut s = tones(&list);
    run(&mut s, "image.adjustments.autoColor", json!({"snapMidtones": false}));
    assert_eq!((get(&s, 0), get(&s, 2)), ([0; 3], [255; 3]));
    // Four tones with the same number of pixels have equal distances after Equalize.
    let mut s = tones(&[[10; 3], [11; 3], [12; 3], [200; 3]]);
    run(&mut s, "image.adjustments.equalize", json!({}));
    assert_eq!([0, 1, 2, 3].map(|i| get(&s, i)[0]), [0, 85, 170, 255]);
    // An image with one tone does not change. Equalize counts the tones of the three channels together, so for Equalize
    // only a gray image has one tone.
    let one_color = [90, 100, 110];
    for (id, color) in [
        ("image.autoTone", one_color),
        ("image.adjustments.autoContrast", one_color),
        ("image.adjustments.autoColor", one_color),
        ("image.adjustments.equalize", [100; 3]),
    ] {
        let mut s = flat(color);
        run(&mut s, id, if id.ends_with("autoColor") { json!({"snapMidtones": false}) } else { json!({}) });
        assert_eq!(first(&s), color, "{id}");
    }
}

#[test]
fn equalize_can_use_the_selection_for_the_complete_layer() {
    let mut s = session();
    s.doc.has_selection = true;
    s.doc.selection = Mask8::new(W, H, 0);
    (0..H).for_each(|y| (4..9).for_each(|x| s.doc.selection.set(x, y, 255)));
    let before = pixels(&s);
    let v = run(&mut s, "image.adjustments.equalize", json!({"scope": "entireImage"}));
    assert!(v["changedPixels"].as_u64().unwrap() > (5 * H) as u64, "{v}");
    s.undo();
    assert!(pixels(&s) == before && s.doc.has_selection);
}

#[test]
fn the_mask_of_a_layer_without_pixels_changes() {
    let mut s = session();
    run(&mut s, "layer.newAdjustmentLayer.invert", json!({}));
    let steps = s.past.len();
    let v = run(&mut s, "image.adjustments.invert", json!({}));
    let l = &s.doc.layers[s.active_layer_idx()];
    assert!(v["target"] == "mask" && l.has_mask && l.mask.data.iter().all(|m| *m == 0), "{v}");
    assert_eq!(s.past.len(), steps + 1);
    s.undo();
    assert!(!s.doc.layers[s.active_layer_idx()].has_mask);
}

#[test]
fn layers_store_the_complete_model() {
    for (kind, label) in model::TYPES {
        let mut s = session();
        let id = format!("{NEW_LAYER}{kind}");
        let v = run(&mut s, &id, json!({}));
        assert!(v["type"] == kind && v["name"] == label && v["masked"] == false, "{v}");
        let l = &s.doc.layers[s.active_layer_idx()];
        assert_eq!((s.doc.layers.len(), l.kind, l.id as u64), (2, LayerKind::Adjustment, v["layerId"].as_u64().unwrap()));
        // The compositor gets the prepared model, and old readers get simplified values.
        let p = s.v5.adjust.adjustment_for(l.id).unwrap();
        assert_eq!(p.apply([0.2, 0.5, 0.7]), prepare(&Adjustment::new(kind).unwrap()).apply([0.2, 0.5, 0.7]), "{kind}");
        assert_eq!(l.adjustment, simple::to_simple(&Adjustment::new(kind).unwrap()), "{kind}");
        let get = run(&mut s, "layer.adjustment.get", json!({}));
        assert!(get["specs"].is_array() && get["model"]["type"] == kind, "{get}");
        s.undo();
        assert_eq!(s.doc.layers.len(), 1);
    }
}

#[test]
fn an_adjustment_layer_can_change_reset_and_show_its_last_state() {
    let mut s = session();
    let id = run(&mut s, "layer.newAdjustmentLayer.levels", json!({"gamma": 1.5, "name": "My Levels", "clip": true}))["layerId"].clone();
    s.doc.active_layer = 0;
    let layer = |s: &StudioSession| s.doc.layers[1].id;
    let n = s.past.len();
    let v = run(&mut s, "layer.adjustment.edit", json!({"id": id, "params": {"redInputBlack": 20, "unknown": 1}}));
    assert_eq!((v["params"]["gamma"].as_f64(), v["params"]["redInputBlack"].as_i64()), (Some(1.5), Some(20)), "{v}");
    assert_eq!((&v["ignored"], &v["clipped"], &v["name"]), (&json!(["unknown"]), &json!(true), &json!("My Levels")));
    assert_eq!(s.past.len(), n + 1);
    let look = |s: &StudioSession| s.v5.adjust.adjustment_for(layer(s)).unwrap().apply([0.4; 3]);
    let before = look(&s);
    // The session has an undo step for each change. A complete drag is one step.
    for gamma in [2.0, 2.5, 3.0] {
        run(&mut s, "layer.adjustment.edit", json!({"id": id, "params": {"gamma": gamma}, "history": false}));
        assert_eq!(s.past.len(), n + 2, "gamma {gamma}");
    }
    let now = look(&s);
    assert_ne!(now, before);
    s.undo();
    assert_eq!((s.past.len(), look(&s)), (n + 1, before), "undo removes the complete drag");
    s.redo();
    assert_eq!((s.past.len(), look(&s)), (n + 2, now));
    assert_eq!(run(&mut s, "layer.adjustment.viewPrevious", json!({"id": id}))["showsPrevious"], true);
    assert_ne!(look(&s), now);
    run(&mut s, "layer.adjustment.viewPrevious", json!({"id": id}));
    assert_eq!(look(&s), now);
    assert_eq!(run(&mut s, "layer.adjustment.clip", json!({"id": id}))["clipped"], false);
    assert_eq!(run(&mut s, "layer.adjustment.reset", json!({"id": id}))["neutral"], true);
    assert!(s.dispatch("layer.adjustment.edit", &json!({"id": id})).unwrap_err().contains("params"));
    // Other code can change the simplified values. The new values then win.
    s.doc.layers[1].adjustment = simple::to_simple(&Adjustment::new("invert").unwrap());
    assert!(s.v5.adjust.adjustment_for_layer(&s.doc.layers[1]).is_none());
    assert_eq!(s.v5.adjust.model(&s.doc.layers[1]).key(), "invert");
}

#[test]
fn a_selection_becomes_the_mask_of_a_new_layer() {
    let mut s = session();
    s.doc.has_selection = true;
    s.doc.selection = Mask8::new(W, H, 77);
    assert_eq!(run(&mut s, "layer.newAdjustmentLayer.curves", json!({}))["masked"], true);
    let l = &s.doc.layers[1];
    assert!(l.has_mask && l.mask.data == vec![77; (W * H) as usize] && !s.doc.has_selection);
    s.undo();
    assert!(s.doc.has_selection && s.doc.selection.get(3, 3) == 77);
}

#[test]
fn points_and_auto_use_the_image_below_the_layer() {
    let mut s = flat([60, 120, 180]);
    run(&mut s, "layer.newAdjustmentLayer.levels", json!({}));
    for (point, want) in [("white", [255; 3]), ("black", [0; 3])] {
        run(&mut s, "layer.adjustment.reset", json!({}));
        assert_eq!(run(&mut s, "layer.adjustment.sample", json!({"point": point, "x": 2, "y": 2}))["result"], json!(want));
    }
    run(&mut s, "layer.adjustment.reset", json!({}));
    let v = run(&mut s, "layer.adjustment.sample", json!({"point": "gray", "color": [100, 120, 140]}));
    let gray: Vec<i64> = v["result"].as_array().unwrap().iter().map(|n| n.as_i64().unwrap()).collect();
    assert!(gray.iter().all(|g| (g - gray[0]).abs() <= 1), "{v}");
    let h = run(&mut s, "layer.adjustment.histogram", json!({}));
    assert_eq!((h["pixels"].as_u64(), h["red"][60].as_u64()), (Some(64), Some(64)));

    let mut s = session();
    run(&mut s, "layer.newAdjustmentLayer.curves", json!({"auto": "perChannel"}));
    assert_eq!(run(&mut s, "layer.adjustment.get", json!({}))["neutral"], false);
    run(&mut s, "layer.newAdjustmentLayer.blackAndWhite", json!({"auto": true}));
    run(&mut s, "layer.newAdjustmentLayer.brightnessContrast", json!({"auto": true}));
    run(&mut s, "layer.adjustment.auto", json!({}));
}

#[test]
fn presets_go_through_a_file() {
    let dir = std::env::temp_dir().join(format!("rattlecraft-adjust-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("presets.json");
    let mut s = session();
    run(&mut s, "layer.newAdjustmentLayer.curves", json!({"points": [[0, 10], [90, 60], [255, 250]]}));
    let model = s.v5.adjust.model(&s.doc.layers[1]).to_json();
    run(&mut s, "layer.adjustment.savePreset", json!({"name": "Mine"}));
    assert_eq!(run(&mut s, "layer.adjustment.exportPresets", json!({"path": path}))["count"], 1);
    let mut t = session();
    assert_eq!(run(&mut t, "layer.adjustment.importPresets", json!({"path": path}))["imported"], json!(["Mine"]));
    run(&mut t, "layer.newAdjustmentLayer.curves", json!({"preset": "Mine"}));
    assert_eq!(t.v5.adjust.model(&t.doc.layers[1]).to_json(), model);
    assert_eq!(run(&mut t, "layer.adjustment.presets", json!({"type": "curves"}))["presets"]["curves"]["user"], json!(["Mine"]));
    run(&mut t, "layer.adjustment.deletePreset", json!({"name": "Mine", "type": "curves"}));
    assert!(t.dispatch("layer.adjustment.deletePreset", &json!({"name": "Mine", "type": "curves"})).is_err());
    for text in ["", "{}", "[1]", "{\"version\": 1, \"presets\": [{\"name\": 1}]}"] {
        std::fs::write(&path, text).unwrap();
        assert!(t.dispatch("layer.adjustment.importPresets", &json!({"path": path})).is_err(), "{text}");
    }
    // An adjustment that goes through a lookup table keeps its look.
    let lut = dir.join("look.cube");
    run(&mut s, "layer.adjustment.exportLut", json!({"path": lut, "size": 65}));
    let (mut a, mut b) = (session(), session());
    run(&mut a, "image.adjustments.curves", json!({"points": [[0, 10], [90, 60], [255, 250]]}));
    run(&mut b, "image.adjustments.colorLookup", json!({"file": lut}));
    let worst = pixels(&a).iter().zip(pixels(&b)).map(|(x, y)| x.abs_diff(y)).max().unwrap();
    assert!(worst <= 1, "{worst}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn every_built_in_preset_is_valid_and_different() {
    for (kind, _) in model::TYPES {
        let mut seen = HashSet::new();
        for name in presets::names(kind) {
            let a = presets::builtin(kind, name).unwrap_or_else(|| panic!("{kind} {name}"));
            assert!(seen.insert(a.to_json().to_string()), "{kind} {name}");
            fields::check_ranges(&a).unwrap();
        }
    }
}

#[test]
fn the_state_goes_through_the_project_chunks() {
    let mut s = session();
    for (kind, _) in model::TYPES {
        run(&mut s, &format!("{NEW_LAYER}{kind}"), json!({}));
    }
    run(&mut s, "layer.adjustment.edit", json!({"params": {"redsCyan": 40, "method": "absolute"}}));
    let chunks = s.v5.adjust.save_chunks();
    let mut t = State::default();
    t.load_chunks(&chunks).unwrap();
    for l in &s.doc.layers[1..] {
        assert_eq!(t.model(l).to_json(), s.v5.adjust.model(l).to_json());
        let c = [0.3, 0.6, 0.1];
        assert_eq!(t.adjustment_for_layer(l).unwrap().apply(c), s.v5.adjust.adjustment_for(l.id).unwrap().apply(c));
    }
    for bad in [&b"{"[..], b"{}", b"{\"layers\":[{\"id\":1}]}", b"\xff\x00"] {
        let mut u = t.clone();
        assert!(u.load_chunks(&[crate::studio5::Chunk::new("layers.json", bad.to_vec())]).is_err());
        assert!(u.adjustment_for(s.doc.layers[1].id).is_some(), "a damaged chunk must not remove the models");
    }
    t.on_document_replaced(&s.doc);
    assert!(t.adjustment_for(s.doc.layers[1].id).is_none());
}

#[test]
fn high_precision_pixels_keep_their_precision() {
    for (depth, tone) in [(BitDepth::U16, 0.123_45f32), (BitDepth::F32, 2.5)] {
        let mut s = flat([100; 3]);
        s.bit_depth = depth;
        let id = s.doc.layers[0].id;
        let mut b = DeepBuffer::from_surface(&s.doc.layers[0].pixels);
        b.rgba = std::sync::Arc::new([tone, tone * 0.5, tone * 0.25, 1.0].repeat(64));
        // This function also writes the 8-bit copy. Without it, the pixels of the layer do not
        // agree, and the deep area takes them as a later change.
        crate::studio5::deep::store(&mut s, id, b).unwrap();
        let before = s.v5.deep.layer(id).unwrap().rgba.clone();
        assert!((before[0] - tone).abs() < 1e-5 && (before[2] - tone * 0.25).abs() < 1e-5, "{:?}", &before[..4]);
        s.doc.has_selection = true;
        s.doc.selection = Mask8::new(8, 8, 255);
        s.doc.selection.set(0, 0, 0);
        run(&mut s, "image.adjustments.exposure", json!({"exposure": 1}));
        let got = s.v5.deep.layer(id).unwrap().rgba.clone();
        assert_eq!(got[..4], before[..4]);
        let t = tone::transfer();
        for c in 0..3 {
            let v = [tone, tone * 0.5, tone * 0.25][c];
            let want = if depth == BitDepth::F32 { v * 2.0 } else { t.encode(t.decode(v) * 2.0) };
            assert!((got[4 + c] - want).abs() < 2e-3 * want.max(1.0), "{depth:?} {c}: {} {want}", got[4 + c]);
        }
        // The commands for complete images also use the high-precision pixels.
        run(&mut s, "image.adjustments.shadowsHighlights", json!({}));
        let after = s.v5.deep.layer(id).unwrap().rgba.clone();
        assert!(after[..4] == got[..4] && after.iter().all(|v| v.is_finite()));
    }
}

#[test]
fn simplified_values_survive_a_round_trip() {
    let mut s = session();
    for (kind, _) in model::TYPES {
        run(&mut s, &format!("{NEW_LAYER}{kind}"), json!({}));
        let l = &s.doc.layers[s.active_layer_idx()];
        let again = simple::to_simple(&simple::from_simple(l.adjustment));
        assert_eq!(again, l.adjustment, "{kind}");
    }
}

#[test]
fn match_color_gives_the_statistics_of_the_source() {
    let mut s = session();
    let mut other = s.doc.layers[0].pixels.clone_surface();
    other.data.chunks_exact_mut(4).for_each(|p| [p[0], p[1], p[2]] = [90 + p[0] / 4, 60 + p[1] / 5, 40 + p[2] / 6]);
    let want = local::color_stats(&FloatImage::from_surface(&other), |_| true).unwrap();
    let id = s.doc.next_layer_id;
    s.doc.next_layer_id += 1;
    let mut l = crate::rt_core::doc::Layer::new_raster(id, b"Source", W, H, Rgba8::transparent());
    l.pixels = other;
    s.doc.layers.push(l);
    s.doc.active_layer = 0;
    let v = run(&mut s, "image.adjustments.matchColor", json!({"sourceLayer": id}));
    assert_eq!(v["source"], "Source");
    let got = local::color_stats(&FloatImage::from_surface(&s.doc.layers[0].pixels), |_| true).unwrap();
    for (a, b) in got.iter().flatten().zip(want.iter().flatten()) {
        assert!((a - b).abs() < 0.01, "{got:?} {want:?}");
    }
    // Neutralize removes the color cast.
    let mut s = flat([200, 150, 100]);
    run(&mut s, "image.adjustments.matchColor", json!({"neutralize": true}));
    let c = first(&s);
    assert!(c.iter().max().unwrap() - c.iter().min().unwrap() <= 1, "{c:?}");
}

#[test]
fn local_commands_change_the_correct_tones() {
    let get = |id: &str, p: Value| {
        let mut s = StudioSession::new_blank("Test", 64, 64, Rgba8::white());
        // The left half is dark and the right half is light, with a small pattern.
        for y in 0..64 {
            for x in 0..64 {
                let v = if x < 32 { 40 } else { 210 } + if (x / 4 + y / 4) % 2 == 0 { 12 } else { 0 };
                s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(v, v, v, 255));
            }
        }
        let before = pixels(&s);
        run(&mut s, &format!("{IMAGE}{id}"), p);
        let after = pixels(&s);
        let side = |p: &[u8], dark: bool| -> Vec<f32> {
            p.chunks(4).enumerate().filter(|(i, _)| ((i % 64) < 32) == dark).map(|(_, c)| c[0] as f32).collect()
        };
        let stats = |v: Vec<f32>| {
            let m = v.iter().sum::<f32>() / v.len() as f32;
            (m, (v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / v.len() as f32).sqrt())
        };
        let s = [(true, &before), (true, &after), (false, &before), (false, &after)].map(|(d, p)| stats(side(p, d)));
        (s[1].0 - s[0].0, s[3].0 - s[2].0, s[1].1 / s[0].1, s[3].1 / s[2].1)
    };
    let (dark, light, ..) = get("shadowsHighlights", json!({"shadows": 60, "shadowRadius": 8}));
    assert!(dark > 15.0 && light.abs() < 1.0, "{dark} {light}");
    let (dark, light, ..) = get("shadowsHighlights", json!({"shadows": 0, "highlights": 60, "highlightRadius": 8}));
    assert!(light < -15.0 && dark.abs() < 1.0, "{dark} {light}");
    let (dark, light, a, b) = get("clarity", json!({"amount": 100}));
    assert!(dark.abs() < 6.0 && light.abs() < 6.0 && a > 1.1 && b > 1.1, "{dark} {light} {a} {b}");
    let (.., a, b) = get("clarity", json!({"amount": -100}));
    assert!(a < 0.9 && b < 0.9, "{a} {b}");
    let (.., a, b) = get("texture", json!({"amount": 100}));
    assert!(a > 1.1 && b > 1.1, "{a} {b}");
    let (.., a, b) = get("hdrToning", json!({"detail": 200, "saturation": 0}));
    assert!(a > 1.1 && b > 1.1, "{a} {b}");
}

#[test]
fn dehaze_comes_near_the_image_without_haze() {
    let clean = |x: u32, y: u32| [(x * 13 + y * 7) % 200, (x * 5 + y * 23) % 180, (x * 29 + y) % 160].map(|v| v as f32);
    let mut s = StudioSession::new_blank("Test", 96, 64, Rgba8::white());
    for y in 0..64 {
        for x in 0..96 {
            // The haze is a mixture with the light of the air: 50 percent.
            let c = clean(x, y).map(|v| (v * 0.5 + 240.0 * 0.5) as u8);
            // A bright area gives the color of the air.
            let c = if y < 6 { [240; 3] } else { c };
            s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(c[0], c[1], c[2], 255));
        }
    }
    let error = |s: &StudioSession| {
        let p = &s.doc.layers[0].pixels;
        (20..64).flat_map(|y| (0..96).map(move |x| (x, y))).map(|(x, y)| (p.get_pixel(x, y).g as f32 - clean(x, y)[1]).abs()).sum::<f32>()
            / (44.0 * 96.0)
    };
    let before = error(&s);
    run(&mut s, "image.adjustments.dehaze", json!({"amount": 100}));
    let after = error(&s);
    assert!(after < before * 0.35, "{before} {after}");
}

#[test]
fn the_histogram_counts_visible_and_selected_pixels() {
    let s = session();
    let h = Histogram::new(&s.doc.layers[0].pixels, |x, _| x >= 1);
    assert_eq!(h.total, ((W - 2) * H) as u64);
    assert!(h.counts.iter().all(|c| c.iter().sum::<u64>() == h.total));
    assert_eq!((h.counts[1][0], h.counts[1][8], h.counts[2][16]), (0, H as u64, (W - 2) as u64));
    let empty = Histogram::new(&Surface::blank(4, 4), |_, _| true);
    for mode in [AutoMode::Monochromatic, AutoMode::PerChannel, AutoMode::DarkLight, AutoMode::BrightnessContrast] {
        let o = AutoOptions { mode, clip_shadows: 0.1, clip_highlights: 0.1, snap_midtones: true };
        assert!(Adjustment::Levels(auto::levels(&empty, o)).is_neutral());
        // The automatic values are always valid.
        let mut a = Adjustment::Levels(auto::levels(&h, o));
        let copy = a.to_json();
        a.validate().unwrap();
        assert_eq!(a.to_json(), copy);
    }
}

#[test]
#[ignore = "time measurement: use --release"]
fn performance_1920x1080() {
    let (w, h) = (1920u32, 1080u32);
    let mut px = Surface::blank(w, h);
    let mut seed = 1u32;
    px.data.chunks_exact_mut(4).enumerate().for_each(|(i, p)| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let (x, y) = (i as u32 % w, i as u32 / w);
        p.copy_from_slice(&[(x * 255 / w) as u8, (y * 255 / h) as u8, (seed >> 24) as u8, 255]);
    });
    let mut s = StudioSession::new_blank("Test", w, h, Rgba8::white());
    s.doc.layers[0].pixels = px;
    let values = |kind: &str| match kind {
        "brightnessContrast" => json!({"brightness": 30, "contrast": 20}),
        "levels" => json!({"gamma": 1.3, "redInputBlack": 10}),
        "curves" => json!({"shadows": -20, "highlights": 20}),
        "exposure" => json!({"exposure": 0.5, "gamma": 1.1}),
        "vibrance" => json!({"vibrance": 40, "saturation": 10}),
        "hueSaturation" => json!({"hue": 20, "redsSaturation": 30}),
        "colorBalance" => json!({"midtonesCyanRed": 30, "shadowsYellowBlue": 20}),
        "channelMixer" => json!({"redRed": 80, "redGreen": 20}),
        "colorLookup" => json!({"look": "Teal and Orange"}),
        "selectiveColor" => json!({"redsCyan": 30, "neutralsBlack": 10}),
        "blackAndWhite" => json!({"tint": true}),
        _ => json!({}),
    };
    for (kind, _) in model::TYPES {
        let mut a = Adjustment::new(kind).unwrap();
        fields::apply(&mut a, &values(kind), &s.io, Default::default()).unwrap();
        let p = prepare(&a);
        let mut out = s.doc.layers[0].pixels.clone_surface();
        let time = |f: &mut dyn FnMut()| {
            let mut best = f64::MAX;
            for _ in 0..7 {
                let t = std::time::Instant::now();
                f();
                best = best.min(t.elapsed().as_secs_f64() * 1e3);
            }
            best
        };
        use rayon::prelude::*;
        let bytes = time(&mut || out.data.par_chunks_exact_mut(w as usize * 4).enumerate().for_each(|(y, r)| p.apply_row_u8(r, 0, y as u32)));
        let mut float: Vec<f32> = s.doc.layers[0].pixels.data.iter().map(|v| *v as f32 / 255.0).collect();
        let floats = time(&mut || float.par_chunks_exact_mut(w as usize * 4).for_each(|r| p.apply_row(r)));
        println!("{kind:20} bytes {bytes:6.1} ms   float {floats:6.1} ms");
    }
    for id in ids("image.") {
        if model::TYPES.iter().any(|t| id.ends_with(t.0)) {
            continue;
        }
        let t = std::time::Instant::now();
        run(&mut s, id, json!({"color": [100, 100, 100], "hue": 30}));
        println!("{id:40} {:7.1} ms", t.elapsed().as_secs_f64() * 1e3);
        s.undo();
    }
}
