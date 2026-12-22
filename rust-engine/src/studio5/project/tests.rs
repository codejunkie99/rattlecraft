//! Tests of the session as a whole: undo, transactions, preview, clipboard and files.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use super::history::StateRef;
use super::snapshot::{Change, Snapshot, same_area_state, same_chunks, undo_changes_area};
use super::tiles::MemoryMeter;
use super::transaction::INTERNAL_ERROR;
use crate::color_modes::SmartObjectData;
use crate::io_policy::IoPolicy;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::LayerKind;
use crate::rt_core::raster::Mask8;
use crate::session::{NamedAction, RecordedAction, StudioSession};
use crate::studio5::Chunk;

/// A directory that is deleted at the end of the test.
pub(super) struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("rattlecraft-{name}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }

    pub fn confine(&self, s: &mut StudioSession) {
        s.io = IoPolicy::confined(&self.0, &self.0).unwrap();
        s.autosave_path = self.0.join("autosave.rcraft").display().to_string();
        s.timeline.out_path = self.0.join("timeline.gif").display().to_string();
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn blank(w: u32, h: u32) -> StudioSession {
    StudioSession::new_blank("Test.rcraft", w, h, Rgba8::new(200, 100, 50, 255))
}

fn copy_of(s: &StudioSession) -> Snapshot {
    Snapshot::capture(s, None, &MemoryMeter::default())
}

#[track_caller]
fn assert_state(s: &StudioSession, want: &Snapshot, what: &str) {
    let change = want.change_in(s);
    assert!(change == Change::None, "{what}: the state is different ({change:?})");
    let (a, b) = (want.v5().save_chunks(), s.v5.save_chunks());
    if let Some(name) = different_chunk(&a, &b) {
        let text =
            |list: &[Chunk]| list.iter().find(|c| c.name == name).map(|c| String::from_utf8_lossy(&c.data).chars().take(600).collect::<String>());
        panic!("{what}: the area block {name} is different: {:?} and {:?}", text(&a), text(&b));
    }
}

/// The name of the first area block that is not the same in both lists.
fn different_chunk(a: &[Chunk], b: &[Chunk]) -> Option<String> {
    let names: BTreeSet<&str> = a.iter().chain(b).map(|c| c.name.as_str()).collect();
    let only = |list: &[Chunk], name: &str| list.iter().filter(|c| c.name == name).cloned().collect::<Vec<_>>();
    names.into_iter().find(|&n| !same_chunks(only(a, n), only(b, n))).map(str::to_string)
}

fn run(s: &mut StudioSession, id: &str, params: Value) -> Value {
    s.dispatch(id, &params).unwrap_or_else(|e| panic!("{id}: {e}"))
}

/// A document with data in every sidecar field.
pub(super) fn full_session() -> StudioSession {
    let mut s = StudioSession::new_showcase_doc();
    for i in 0..s.doc.layers.len() {
        let l = &mut s.doc.layers[i];
        if l.has_pixels {
            // Small pixels make the test fast.
            l.pixels = l.pixels.resample_bilinear(48, 30);
        }
    }
    (s.doc.w, s.doc.h) = (48, 30);
    s.doc.selection = Mask8::new(48, 30, 0);
    for x in 5..20 {
        s.doc.selection.set(x, 7, (x * 12) as u8);
    }
    s.doc.has_selection = true;
    s.doc.active_layer = 1;
    s.doc.layers[1].name = "Wolken – 雲".as_bytes().to_vec();
    s.ext_styles.insert(3, Default::default());
    s.vector_masks.insert(2, Mask8::new(48, 30, 77));
    s.alpha_channels.push(crate::studio_pro3::AlphaChannel {
        name: "Kanal é".into(),
        mask: Mask8::new(48, 30, 9),
        visible: false,
        tint: Rgba8::new(255, 0, 9, 80),
    });
    let smart = SmartObjectData { original: s.doc.layers[0].pixels.clone_surface(), transform: Default::default(), filters: Vec::new() };
    s.smart_objects.insert(1, smart);
    s.hdr_buffers.insert(1, vec![1.5; 48 * 30 * 4]);
    s.timeline.frames[1].duration_ms = 777;
    s.art_history_snap = s.composite_output();
    s
}

#[test]
fn a_cancelled_step_leaves_no_step_for_redo() {
    let mut s = full_session();
    let before = copy_of(&s);
    let (steps, labels) = (s.past.len(), s.history_labels.clone());
    s.push_history("Drag");
    s.doc.layers[0].offset_x += 9;
    assert!(s.cancel_step());
    assert_state(&s, &before, "cancel");
    assert_eq!((s.past.len(), s.future.len(), &s.history_labels), (steps, 0, &labels));
    // The steps before it stay, and Redo of an older step continues to work.
    s.push_history("First");
    s.push_history("Second");
    assert!(s.undo() && s.cancel_step());
    assert_eq!((s.past.len(), s.future.len()), (steps, 1));
}

#[test]
fn undo_restores_the_document_and_all_sidecar_data() {
    let mut s = full_session();
    let before = copy_of(&s);
    s.push_history("Change everything");
    s.doc.layers[0].pixels.set_pixel(3, 3, Rgba8::new(1, 2, 3, 4));
    s.doc.layers[2].opacity = 9;
    s.doc.layers.remove(4);
    s.doc.has_selection = false;
    s.color_mode = crate::rt_core::color::ColorMode::Cmyk;
    s.bit_depth = crate::rt_core::color::BitDepth::U16;
    s.type_specs.clear();
    s.ext_styles.clear();
    s.vector_masks.get_mut(&2).unwrap().set(1, 1, 3);
    s.alpha_channels[0].name = "x".into();
    s.smart_objects.clear();
    s.hdr_buffers.get_mut(&1).unwrap()[5] = -2.0;
    s.paths.clear();
    s.timeline.frames[1].duration_ms = 5;
    s.web_slices.clear();
    s.data_sets.clear();
    // Each command ends with this call. It brings the pixels into the new color mode.
    s.update_areas();
    let after = copy_of(&s);
    assert_eq!(before.change_in(&s), Change::Document);
    assert!(s.undo());
    assert_state(&s, &before, "undo");
    assert!(s.redo());
    assert_state(&s, &after, "redo");
    assert!(!s.redo());
    assert!(s.undo() && !s.undo());
    assert_eq!(s.history_labels, ["Open Sierra Dusk.rcraft", "Change everything"]);
}

#[test]
fn a_setting_that_undo_keeps_makes_no_step() {
    // The three columns of the guide preset need space for their gutters.
    let mut s = blank(400, 300);
    run(&mut s, "image.adjustments.invert", json!({"direct": true}));
    let start = copy_of(&s);
    for (id, params) in [
        ("file.pageSetup", json!({"paper": "a4", "orientation": "landscape", "units": "mm", "scaleMode": "fit", "marginLeft": 20})),
        ("paint.symmetry", json!({"angle": 30})),
        ("view.rulerSettings", json!({"originX": 20})),
        ("view.saveGuidePreset", json!({"name": "mine", "columns": 3})),
    ] {
        run(&mut s, id, params);
        assert_eq!(s.past.len(), 1, "{id}");
    }
    // The project file stores these settings, but undo does not change them.
    for area in ["print", "stylus"] {
        assert!(!same_area_state(area, start.v5(), &s.v5), "{area}: the setting changed");
        assert!(!undo_changes_area(area, start.v5(), &s.v5), "{area}: undo keeps the setting");
    }
    // A guide has a command in the same menu, but it belongs to the document.
    run(&mut s, "view.newGuide", json!({"position": 5}));
    assert_eq!(s.past.len(), 2);
}

#[test]
fn a_command_makes_one_step_and_a_failed_command_changes_nothing() {
    let mut s = blank(32, 32);
    let before = copy_of(&s);
    run(&mut s, "image.adjustments.invert", json!({"direct": true}));
    assert_eq!((s.past.len(), s.dirty), (1, true));
    let revision = s.revision();
    let after = copy_of(&s);
    s.dirty = false;
    // The step limit and the labels also stay when an action fails in the middle. An action skips
    // a command that does not exist, so the second step is a command that fails: nothing was copied.
    assert!(s.clipboard.is_none());
    let step = |id: &str| RecordedAction { id: id.into(), params: json!({}), enabled: true };
    s.action_sets = vec![NamedAction { name: "Bad".into(), steps: vec![step("layer.new.layer"), step("edit.paste")] }];
    let e = s.dispatch("actions.play", &json!({"index": 0})).unwrap_err();
    assert!(e.contains("edit.paste") && e.contains("clipboard is empty"), "{e}");
    assert_state(&s, &after, "failed action");
    assert_eq!((s.past.len(), s.dirty, s.revision()), (1, false, revision));
    assert!(s.undo());
    assert_state(&s, &before, "undo");
}

#[test]
fn an_action_is_one_step_and_cannot_play_itself() {
    let mut s = blank(32, 32);
    let before = copy_of(&s);
    let step = |id: &str| RecordedAction { id: id.into(), params: json!({"direct": true}), enabled: true };
    s.action_sets = vec![
        NamedAction { name: "Two".into(), steps: vec![step("image.adjustments.invert"), step("layer.new.layer")] },
        NamedAction { name: "Loop".into(), steps: vec![RecordedAction { id: "actions.play".into(), params: json!({"index": 1}), enabled: true }] },
    ];
    run(&mut s, "actions.play", json!({"index": 0}));
    assert_eq!((s.past.len(), s.doc.layers.len()), (1, 2));
    // An action that plays itself stops with an error and changes nothing.
    let played = copy_of(&s);
    let e = s.dispatch("actions.play", &json!({"index": 1})).unwrap_err();
    assert!(e.contains("more than 16 levels deep"), "{e}");
    assert_state(&s, &played, "an action that plays itself");
    assert_eq!(s.past.len(), 1);
    // All other nested commands have a depth limit too.
    fn nest(s: &mut StudioSession) -> Result<(), String> {
        s.transaction("Nest", nest)
    }
    let e = nest(&mut s).unwrap_err();
    assert!(e.contains("plays itself"), "{e}");
    assert_eq!(s.past.len(), 1);
    assert!(s.undo());
    assert_state(&s, &before, "undo of the action");
}

#[test]
fn a_transaction_restores_the_state_after_an_error_and_after_a_panic() {
    let mut s = full_session();
    let before = copy_of(&s);
    for panics in [false, true] {
        let e = s
            .transaction("Test", |s| -> Result<(), String> {
                s.push_history("inner");
                s.doc.layers.clear();
                s.paths.clear();
                s.curves_pts[1].clear();
                if panics {
                    panic!("a defect")
                }
                Err("stop".into())
            })
            .unwrap_err();
        assert_eq!(e.starts_with(INTERNAL_ERROR), panics, "{e}");
        assert_state(&s, &before, "rollback");
        assert_eq!((s.past.len(), s.dirty, s.curves_pts[1].len()), (0, false, 2));
    }
}

#[test]
fn merged_steps_are_one_step_until_the_series_ends() {
    let mut s = blank(16, 16);
    let before = copy_of(&s);
    for v in [200u8, 150, 100] {
        s.push_history_merged("Opacity", "opacity");
        s.doc.layers[0].opacity = v;
    }
    assert_eq!(s.past.len(), 1);
    s.end_merge();
    s.push_history_merged("Opacity", "opacity");
    s.doc.layers[0].opacity = 50;
    assert_eq!(s.past.len(), 2);
    s.push_history_merged("Nudge", "nudge");
    s.doc.layers[0].offset_x += 1;
    assert_eq!(s.past.len(), 3, "a different key starts a new step");
    assert!(s.undo() && s.undo());
    assert_eq!(s.doc.layers[0].opacity, 100);
    assert!(s.undo());
    assert_state(&s, &before, "undo of the series");
    for i in 1..=3 {
        s.dispatch_merged("image.adjustments.invert", &json!({"direct": true}), "drag").unwrap();
        assert_eq!(s.past.len(), 1, "call {i}");
    }
}

#[test]
fn the_history_can_go_to_each_state_and_has_limits() {
    let mut s = blank(64, 64);
    let mut states = vec![copy_of(&s)];
    for i in 0..6u8 {
        s.push_history(format!("Step {i}"));
        s.doc.layers[0].pixels.set_pixel(i as u32, 0, Rgba8::new(i, i, i, 255));
        states.push(copy_of(&s));
    }
    for target in [0, 6, 3, 5, 1, 2, 6] {
        let r = run(&mut s, "history.goto", json!({"index": target}));
        assert_eq!(r["index"], target);
        assert_state(&s, &states[target], "goto");
        assert_eq!((s.past.len(), s.future.len(), s.history_labels.len()), (target, 6 - target, 7));
    }
    assert!(s.dispatch("history.goto", &json!({"index": 7})).is_err());
    s.set_history_limits(3, usize::MAX);
    assert_eq!((s.past.len(), s.history_labels[0].as_str()), (3, "Step 2"));
    while s.undo() {}
    assert_state(&s, &states[3], "the oldest state that is left");
    s.set_history_limits(1000, 0);
    assert_eq!(s.past.len() + s.future.len(), 1, "one step always stays");
}

#[test]
fn equal_pixels_use_memory_only_one_time() {
    let mut s = blank(512, 512);
    s.push_history("1");
    let first = s.history.memory_used();
    assert!(first <= 512 * 512 * 4 + 4096, "{first}");
    for i in 0..20u32 {
        s.push_history("dot");
        s.doc.layers[0].pixels.set_pixel(i, 5, Rgba8::black());
    }
    s.push_history("last");
    let used = s.history.memory_used() - first;
    assert!(used <= 21 * 64 * 256 * 4, "{used} bytes for 20 dots");
    s.clear_history();
    s.push_history("again");
    assert!(s.history.memory_used() <= first + 64 * 256 * 4, "the memory of removed steps is free");
}

#[test]
fn named_snapshots_and_new_documents_from_states() {
    let mut s = blank(20, 20);
    let first = copy_of(&s);
    let id = run(&mut s, "history.newSnapshot", json!({"name": "Début"}))["id"].as_u64().unwrap();
    run(&mut s, "image.adjustments.invert", json!({"direct": true}));
    let second = copy_of(&s);
    run(&mut s, "history.restoreSnapshot", json!({"id": id}));
    assert_state(&s, &first, "restore");
    assert_eq!(s.past.len(), 2);
    assert!(s.undo());
    assert_state(&s, &second, "undo of the restore");
    let copy = s.session_from_state(StateRef::Step(0)).unwrap();
    assert_state(&copy, &first, "new session");
    assert_eq!(s.state_composite(StateRef::Snapshot(id)).unwrap().data, copy.composite_output().data);
    let layer = s.doc.layers[0].id;
    assert_eq!(s.state_layer_pixels(StateRef::Step(0), layer).unwrap().get_pixel(3, 3), Rgba8::new(200, 100, 50, 255));
    assert!(s.state_layer_pixels(StateRef::Step(9), layer).is_err());
    run(&mut s, "history.newDocumentFromState", json!({"index": 0}));
    assert_state(&s, &first, "new document");
    assert_eq!((s.past.len(), s.path.is_none()), (0, true));
    assert!(s.dispatch("history.restoreSnapshot", &json!({"id": id})).is_err(), "snapshots belong to the old document");
}

#[test]
fn history_pixels_follow_a_moved_layer() {
    let mut s = blank(4, 4);
    let id = s.doc.layers[0].id;
    s.push_history("Move");
    s.doc.layers[0].offset_x = 2;
    let old = s.state_layer_pixels(StateRef::Step(0), id).unwrap();
    // The layer starts at document column 2 now, and the old pixels end at column 3.
    assert_eq!([0, 1, 2, 3].map(|x| old.get_pixel(x, 0).a), [255, 255, 0, 0]);
}

#[test]
fn a_preview_makes_no_step_until_commit() {
    // Commands of several areas and of the base.
    let commands = [
        ("image.adjustments.invert", json!({"direct": true})),
        ("filter.blur.gaussianBlur", json!({"radius": 3})),
        ("layer.new.layer", json!({})),
        ("edit.clear", json!({})),
        ("image.imageRotation.90CW", json!({})),
        ("select.all", json!({})),
    ];
    let mut s = full_session();
    s.dirty = false;
    let before = copy_of(&s);
    for (id, params) in &commands {
        s.begin_preview();
        for _ in 0..2 {
            s.preview(id, params).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!((s.past.len(), s.history_labels.len(), s.dirty), (0, 1, false), "{id}");
        }
        assert!(s.cancel_preview() && !s.cancel_preview());
        assert_state(&s, &before, id);
        assert!(!s.dirty);
    }
    for (id, params) in &commands {
        let mut direct = full_session();
        direct.dispatch(id, params).unwrap();
        s.begin_preview();
        s.preview("image.adjustments.invert", &json!({"direct": true})).unwrap();
        s.preview(id, params).unwrap();
        assert!(s.commit_preview("My Label"));
        assert_state(&s, &copy_of(&direct), id);
        assert_eq!((s.past.len(), s.past[0].label.as_str(), s.dirty), (1, "My Label", true), "{id}");
        assert!(s.undo());
        assert_state(&s, &before, id);
        s.clear_history();
    }
}

#[test]
fn a_preview_that_fails_or_that_another_command_stops() {
    let mut s = blank(16, 16);
    let before = copy_of(&s);
    assert!(s.preview("image.adjustments.invert", &json!({})).is_err(), "no preview is open");
    s.begin_preview();
    s.preview("image.adjustments.invert", &json!({"direct": true})).unwrap();
    assert!(s.preview("no.such.command", &json!({})).is_err());
    assert_state(&s, &before, "failed preview");
    assert!(!s.commit_preview("x"), "nothing to commit");
    assert!(s.past.is_empty());
    s.begin_preview();
    s.preview("image.adjustments.invert", &json!({"direct": true})).unwrap();
    run(&mut s, "layer.new.layer", json!({}));
    assert_eq!((s.past.len(), s.history.is_previewing()), (1, false));
    assert!(s.undo());
    assert_state(&s, &before, "the preview is not a part of the next step");
    s.begin_preview();
    s.preview("image.adjustments.invert", &json!({"direct": true})).unwrap();
    assert!(s.undo(), "undo only stops the preview");
    assert_state(&s, &before, "undo in a preview");
    assert_eq!(s.future.len(), 1);
}

#[test]
fn the_revision_changes_with_each_change() {
    let mut s = blank(8, 8);
    let mut last = s.revision();
    let mut changed = |s: &StudioSession, what: &str| {
        assert!(s.changed_since(last), "{what}");
        last = s.revision();
        assert!(!s.changed_since(last));
    };
    run(&mut s, "image.adjustments.invert", json!({"direct": true}));
    changed(&s, "command");
    s.undo();
    changed(&s, "undo");
    s.redo();
    changed(&s, "redo");
    s.begin_preview();
    s.preview("layer.new.layer", &json!({})).unwrap();
    changed(&s, "preview");
    s.cancel_preview();
    changed(&s, "cancel");
    s.touch();
    changed(&s, "touch");
    run(&mut s, "file.new", json!({"width": 5, "height": 5}));
    changed(&s, "new document");
    let revision = s.revision();
    run(&mut s, "history.list", json!({}));
    assert!(!s.changed_since(revision), "a query changes nothing");
    let id = s.doc.layers[0].id;
    assert!(s.layer_by_id(id).is_some() && s.layer_by_id(id + 99).is_none());
}

#[test]
fn copy_uses_the_soft_selection_and_the_layer_position() {
    let mut s = blank(20, 20);
    s.doc.layers[0].offset_x = 3;
    s.doc.selection = Mask8::new(20, 20, 0);
    for (x, m) in [(5, 64u8), (6, 128), (7, 255)] {
        s.doc.selection.set(x, 4, m);
    }
    s.doc.has_selection = true;
    let r = run(&mut s, "edit.copy", json!({}));
    assert_eq!((&r["x"], &r["y"], &r["width"], &r["height"]), (&json!(5), &json!(4), &json!(3), &json!(1)));
    let c = s.clipboard.clone().unwrap();
    assert_eq!([0, 1, 2].map(|x| c.pixels.get_pixel(x, 0).a), [64, 128, 255]);
    let before = copy_of(&s);
    run(&mut s, "edit.cut", json!({}));
    assert_eq!([2, 3, 4].map(|x| s.doc.layers[0].pixels.get_pixel(x, 4).a), [191, 127, 0]);
    assert!(s.undo());
    assert_state(&s, &before, "undo of cut");
    run(&mut s, "select.deselect", json!({}));
    let r = run(&mut s, "edit.pasteInPlace", json!({}));
    assert_eq!((&r["x"], &r["y"]), (&json!(5), &json!(4)));
    assert_eq!(s.doc.layers.len(), 2);
    assert!(s.undo());
    assert_eq!(s.doc.layers.len(), 1);
}

#[test]
fn paste_into_and_outside_make_a_mask() {
    let mut s = blank(20, 20);
    run(&mut s, "edit.copy", json!({}));
    assert!(s.dispatch("edit.pasteInto", &json!({})).is_err(), "no selection");
    s.doc.selection = Mask8::new(20, 20, 0);
    s.doc.selection.set(4, 4, 200);
    s.doc.has_selection = true;
    for (id, inside, outside) in [("edit.pasteInto", 200, 0), ("edit.pasteOutside", 55, 255)] {
        let r = run(&mut s, id, json!({}));
        let l = s.layer_by_id(r["layerId"].as_u64().unwrap() as u32).unwrap();
        assert!(l.has_mask, "{id}");
        let flat = s.composite_output();
        assert_eq!(flat.w, 20);
        let at = |x: i32, y: i32| {
            let (mx, my) = if (l.mask.w, l.mask.h) == (20, 20) { (x, y) } else { (x - l.offset_x, y - l.offset_y) };
            l.mask.get(mx as u32, my as u32)
        };
        assert_eq!((at(4, 4), at(5, 5)), (inside, outside), "{id}");
        s.undo();
    }
}

#[test]
fn locked_layers_and_empty_areas_give_errors() {
    let mut s = blank(10, 10);
    assert!(s.dispatch("edit.paste", &json!({})).unwrap_err().contains("clipboard"));
    s.doc.layers[0].flags.locked_all = true;
    let before = copy_of(&s);
    for id in ["edit.cut", "edit.clear"] {
        assert!(s.dispatch(id, &json!({})).unwrap_err().contains("locked"), "{id}");
        assert_state(&s, &before, id);
        assert!(s.clipboard.is_none() && s.past.is_empty() && !s.dirty);
    }
    run(&mut s, "edit.copy", json!({}));
    s.doc.selection = Mask8::new(10, 10, 0);
    s.doc.has_selection = true;
    assert!(s.dispatch("edit.copy", &json!({})).unwrap_err().contains("no visible pixels"));
    assert!(s.clipboard.is_some(), "the old clipboard stays");
}

#[test]
fn fade_mixes_the_last_step() {
    let mut s = blank(8, 8);
    assert!(s.dispatch("edit.fade", &json!({})).is_err());
    run(&mut s, "image.adjustments.invert", json!({"direct": true}));
    assert_eq!(s.doc.layers[0].pixels.get_pixel(1, 1), Rgba8::new(55, 155, 205, 255));
    run(&mut s, "edit.fade", json!({"opacity": 0}));
    assert_eq!(s.doc.layers[0].pixels.get_pixel(1, 1), Rgba8::new(200, 100, 50, 255));
    s.undo();
    let r = run(&mut s, "edit.fade", json!({"opacity": 100, "mode": "Multiply"}));
    assert_eq!(r["step"], s.past[0].label.as_str());
    let p = s.doc.layers[0].pixels.get_pixel(1, 1);
    for (got, want) in [(p.r, 200 * 55 / 255), (p.g, 100 * 155 / 255), (p.b, 50 * 205 / 255)] {
        assert!((got as i32 - want).abs() <= 1, "{p:?}");
    }
    assert_eq!(s.past.len(), 2);
    s.undo();
    assert_eq!(s.doc.layers[0].pixels.get_pixel(1, 1), Rgba8::new(55, 155, 205, 255));
    run(&mut s, "layer.new.layer", json!({}));
    assert!(s.dispatch("edit.fade", &json!({})).is_err(), "the last step did not change these pixels");
    assert!(s.dispatch("edit.fade", &json!({"mode": "magic"})).is_err());
}

#[test]
fn a_project_file_keeps_the_complete_session() {
    let dir = TempDir::new("project");
    let mut s = full_session();
    dir.confine(&mut s);
    // Two areas own data of the session: the content of smart object layers, and the data sets. They take the data from the
    // old lists when a file opens, so they must have this data before the comparison too.
    run(&mut s, "image.variables.list", json!({}));
    s.doc.layers.iter_mut().find(|l| l.id == 1).unwrap().kind = LayerKind::SmartObject;
    crate::studio5::smart::sync(&mut s);
    assert!(s.smart_objects.is_empty() && s.v5.smart.objects.contains_key(&1));
    s.push_history("x");
    let before = copy_of(&s);
    let r = run(&mut s, "file.save", json!({"path": dir.0.join("Größe 1").display().to_string()}));
    assert_eq!((&r["format"], &r["complete"]), (&json!("rcraft"), &json!(true)));
    assert_eq!((s.title.as_str(), s.dirty), ("Größe 1.rcraft", false));
    let bytes = std::fs::read(s.path.as_ref().unwrap()).unwrap();
    let mut t = blank(3, 3);
    dir.confine(&mut t);
    let r = run(&mut t, "file.open", json!({"path": s.path.as_ref().unwrap().display().to_string()}));
    assert_eq!(r["warnings"], json!([]));
    assert_state(&t, &before, "open");
    assert_eq!((t.past.len(), t.dirty, t.title.as_str()), (0, false, "Größe 1.rcraft"));
    // The reader of the first format version ignores the new blocks.
    let old = crate::rt_core::format::decode_rcraft(&bytes).unwrap();
    assert_eq!((old.w, old.h, old.layers.len()), (48, 30, s.doc.layers.len()));
    assert_eq!(old.layers[0].pixels.data, s.doc.layers[0].pixels.data);
    // A file without the new blocks opens too.
    t.open_bytes("old.rcraft", &crate::rt_core::format::encode_rcraft(&s.doc), None).unwrap();
    assert_eq!(t.doc.layers.len(), s.doc.layers.len());
}

#[test]
fn a_file_is_complete_only_if_it_keeps_all_data() {
    let dir = TempDir::new("complete");
    let save = |s: &mut StudioSession, name: &str, mut params: Value| {
        s.dirty = true;
        let before = (s.path.clone(), s.title.clone());
        params["path"] = json!(dir.0.join(name).display().to_string());
        let r = run(s, "file.save", params);
        let complete = r["complete"] == json!(true);
        assert_eq!((s.dirty, r["warning"].is_string()), (!complete, !complete), "{name}");
        if !complete {
            assert_eq!((s.path.clone(), s.title.clone()), before, "{name}: a copy does not become the document");
        }
        complete
    };
    // The formats that are complete for a document, out of all these.
    let all = ["png", "tiff", "jpg", "webp", "bmp", "tga", "qoi", "ppm", "gif", "pdf", "svg", "ora"];
    let complete = |change: &dyn Fn(&mut StudioSession)| -> Vec<&str> {
        let check = |ext: &&str| {
            let mut s = blank(12, 8);
            change(&mut s);
            save(&mut s, &format!("a.{ext}"), json!({}))
        };
        all.into_iter().filter(check).collect()
    };
    let flat = ["png", "tiff", "jpg", "webp", "bmp", "tga", "qoi", "ppm", "ora"];
    assert_eq!(complete(&|_| ()), flat);
    // JPEG, BMP and PPM files have no transparency.
    let hole = |s: &mut StudioSession| s.doc.layers[0].pixels.set_pixel(3, 3, Rgba8::transparent());
    assert_eq!(complete(&hole), ["png", "tiff", "webp", "tga", "qoi", "ora"]);
    let mode = |id: &'static str| move |s: &mut StudioSession| drop(run(s, id, json!({})));
    assert_eq!(complete(&mode("image.mode.16BitsPerChannel")), ["png", "tiff", "ppm"]);
    assert_eq!(complete(&mode("image.mode.32BitsPerChannel")), ["tiff"]);
    assert_eq!(complete(&mode("image.mode.cmyk")), ["tiff"]);
    assert_eq!(complete(&mode("image.mode.grayscale")), ["png", "tiff"]);
    // The picture does not show a mask that is off, or a second layer without pixels.
    let mask = |s: &mut StudioSession| {
        run(s, "layer.layerMask.revealAll", json!({}));
        run(s, "layer.layerMask.toggleEnabled", json!({"enabled": false}));
    };
    assert!(complete(&mask).is_empty());
    assert!(complete(&mode("layer.new.layer")).is_empty());
    // The options can remove data too.
    let mut s = blank(12, 8);
    assert!(!save(&mut s, "half.png", json!({"scale": 50})) && !save(&mut s, "half.jpg", json!({"scale": 50})));
    assert!(save(&mut s, "same.png", json!({"scale": 100})));
    run(&mut s, "image.mode.16BitsPerChannel", json!({}));
    assert!(!save(&mut s, "less.tiff", json!({"bits": 8})) && save(&mut s, "same.tiff", json!({"bits": 16})));
}

#[test]
fn a_damaged_project_file_never_stops_the_program() {
    let mut s = full_session();
    s.doc.layers.truncate(2);
    s.hdr_buffers.clear();
    let good = super::project_file::encode(&s, Vec::new()).unwrap();
    let base = crate::rt_core::format::encode_rcraft(&s.doc).len();
    let mut t = blank(2, 2);
    // Truncation: the base document is complete, so the file must open, with a warning.
    for cut in (base..good.len()).step_by(7) {
        t.open_bytes("cut.rcraft", &good[..cut], None).unwrap_or_else(|e| panic!("{cut}: {e}"));
        assert_eq!(t.doc.layers.len(), 2);
        assert_eq!(cut > base, !t.v5.project.open_warnings.is_empty(), "{cut} of {}", good.len());
    }
    // Damaged bytes in the new part.
    for at in (base..good.len()).step_by(5) {
        let mut bad = good.clone();
        bad[at] ^= 0x41;
        t.open_bytes("bad.rcraft", &bad, None).unwrap_or_else(|e| panic!("{at}: {e}"));
        assert_eq!(t.doc.layers[0].pixels.data, s.doc.layers[0].pixels.data);
        assert!(!t.v5.project.open_warnings.is_empty(), "the damage at {at} gives no warning");
    }
    // A damaged base document gives an error, and the open document stays.
    let before = copy_of(&t);
    let e = t.open_bytes("bad.rcraft", &good[..base / 2], None).unwrap_err();
    assert!(!e.starts_with(INTERNAL_ERROR), "{e}");
    assert_state(&t, &before, "failed open");
}

#[test]
fn save_as_a_flat_file_is_a_copy() {
    let dir = TempDir::new("flat");
    let mut s = full_session();
    dir.confine(&mut s);
    assert!(s.dispatch("file.save", &json!({})).unwrap_err().contains("path"));
    s.dirty = true;
    let r = run(&mut s, "file.save", json!({"path": dir.0.join("a.png").display().to_string()}));
    assert!(r["warning"].is_string() && s.dirty && s.path.is_none());
    let e = s.dispatch("file.save", &json!({"path": dir.0.join("a.xyz").display().to_string()})).unwrap_err();
    assert!(e.contains(".xyz"), "{e}");
    assert!(s.dispatch("file.save", &json!({"path": "/etc/passwd.rcraft"})).is_err());
    // A document with one flat layer is complete in a flat file.
    let mut one = blank(6, 6);
    dir.confine(&mut one);
    one.dirty = true;
    run(&mut one, "file.save", json!({"path": dir.0.join("b.png").display().to_string()}));
    assert!(!one.dirty && one.title == "b.png");
    run(&mut one, "image.adjustments.invert", json!({"direct": true}));
    let changed = copy_of(&one);
    run(&mut one, "file.revert", json!({}));
    assert_eq!(one.doc.layers[0].pixels.get_pixel(1, 1), Rgba8::new(200, 100, 50, 255));
    assert_eq!((one.dirty, one.past.len()), (false, 2));
    assert!(one.undo() && one.dirty);
    assert_state(&one, &changed, "undo of revert");
}

#[test]
fn export_as_checks_its_parameters() {
    let dir = TempDir::new("export");
    let mut s = full_session();
    dir.confine(&mut s);
    let before = copy_of(&s);
    for format in super::file::FORMATS {
        let r = run(&mut s, "file.export.exportAs", json!({"format": format}));
        let path = PathBuf::from(r["path"].as_str().unwrap());
        assert_eq!(path, dir.0.join(format!("Sierra Dusk.{format}")));
        assert!(std::fs::metadata(&path).unwrap().len() as i64 == r["bytes"].as_i64().unwrap());
    }
    let r = run(&mut s, "file.export.exportAs", json!({"format": "jpg", "scale": 50, "path": dir.0.join("half").display().to_string()}));
    assert_eq!((&r["width"], &r["height"]), (&json!(24), &json!(15)));
    assert!(dir.0.join("half.jpg").exists());
    for bad in [
        json!({"format": "xyz"}),
        json!({"scale": 0}),
        json!({"quality": 900}),
        json!({"format": "psd", "scale": 50}),
        json!({"format": "png", "path": "a.jpg"}),
    ] {
        assert!(s.dispatch("file.export.exportAs", &bad).is_err(), "{bad}");
    }
    run(&mut s, "file.export.quickExportAsPng", json!({}));
    assert_state(&s, &before, "export");
    assert!(s.past.is_empty() && !s.dirty && s.path.is_none());
}

#[test]
fn recovery_files_can_be_listed_restored_and_deleted() {
    let dir = TempDir::new("recovery");
    let mut s = full_session();
    dir.confine(&mut s);
    s.path = Some(dir.0.join("original.rcraft"));
    s.dirty = true;
    let before = copy_of(&s);
    let first = s.autosave().unwrap();
    assert_eq!(s.autosave().unwrap(), first, "one file for each document");
    assert!(s.dirty && s.past.is_empty());
    std::fs::write(dir.0.join("rattlecraft-recovery-9-9.rcraft"), b"damaged").unwrap();
    std::fs::write(dir.0.join("photo.rcraft"), b"RCRF").unwrap();

    let mut t = blank(2, 2);
    dir.confine(&mut t);
    let other = t.autosave().unwrap();
    assert_ne!(other, first);
    let files = t.recovery_files();
    assert_eq!(files.len(), 2);
    let entry = files.iter().find(|f| f.file == first).unwrap();
    assert_eq!((entry.title.as_str(), entry.own, entry.original_path.is_some()), ("Sierra Dusk.rcraft", false, true));
    t.restore_recovery(&first).unwrap();
    assert_state(&t, &before, "recovery");
    assert_eq!((t.title.as_str(), t.dirty, &t.path), ("Sierra Dusk.rcraft", true, &s.path));
    // The copy has the number of this process now, so another window does not offer it.
    let own = t.recovery_files().into_iter().find(|f| f.own).unwrap().file;
    assert!(own != first && !first.exists());
    // A normal save deletes the recovery file.
    run(&mut t, "file.save", json!({}));
    assert!(!own.exists() && other.exists());
    assert!(t.discard_recovery(&dir.0.join("original.rcraft")).is_err(), "not a recovery file");
    run(&mut t, "file.recovery.discard", json!({"path": other.display().to_string()}));
    assert!(!other.exists());
    s.begin_preview();
    assert!(s.autosave().is_err(), "a preview is not saved");
}

#[test]
fn restore_autosave_is_an_undo_step() {
    let dir = TempDir::new("autosave");
    let mut s = blank(12, 12);
    dir.confine(&mut s);
    let saved = copy_of(&s);
    run(&mut s, "file.autosave", json!({}));
    run(&mut s, "image.adjustments.invert", json!({"direct": true}));
    let changed = copy_of(&s);
    run(&mut s, "file.restoreAutosave", json!({}));
    assert_state(&s, &saved, "restore");
    assert!(s.dirty && s.past.len() == 2);
    assert!(s.undo());
    assert_state(&s, &changed, "undo of the restore");
}

#[test]
fn revert_keeps_the_recovery_file_of_the_document() {
    let dir = TempDir::new("revert-copy");
    let mut s = blank(6, 6);
    dir.confine(&mut s);
    run(&mut s, "file.save", json!({"path": dir.0.join("a.rcraft").display().to_string()}));
    run(&mut s, "image.adjustments.invert", json!({"direct": true}));
    let copy = s.autosave().unwrap();
    run(&mut s, "file.revert", json!({}));
    assert!(copy.exists());
    run(&mut s, "file.save", json!({}));
    assert!(!copy.exists(), "the next start must not offer this copy");
}

#[test]
fn open_contents_do_not_replace_the_copy_of_the_outer_document() {
    let dir = TempDir::new("contents-copy");
    let mut s = blank(20, 10);
    dir.confine(&mut s);
    run(&mut s, "layer.smartObjects.convertToSmartObject", json!({}));
    let outer = s.autosave().unwrap();
    let bytes = std::fs::read(&outer).unwrap();
    run(&mut s, "layer.smartObjects.editContents", json!({}));
    run(&mut s, "image.adjustments.invert", json!({"direct": true}));
    let contents = s.autosave().unwrap();
    assert_ne!(contents, outer);
    assert_eq!(s.autosave().unwrap(), contents);
    assert_eq!(std::fs::read(&outer).unwrap(), bytes);
    run(&mut s, "layer.smartObjects.commitContents", json!({}));
    assert_eq!(s.autosave().unwrap(), outer);
    assert!(!contents.exists());
    s.discard_own_recovery().unwrap();
    assert!(s.recovery_files().is_empty());
}
