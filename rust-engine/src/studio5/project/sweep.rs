//! Runs each command of the catalog with empty parameters on several documents.
//!
//! The test takes the commands from `command_catalog()`, so it finds new commands of all areas
//! without a change here. It checks four rules:
//! - no command panics,
//! - a command that fails changes nothing,
//! - a command that changes the document makes exactly one undo step,
//! - undo and redo restore the exact states.

use rayon::prelude::*;
use serde_json::json;

use super::snapshot::{Change, Snapshot, same_area_state, same_chunks, undo_changes_area};
use super::tests::{TempDir, full_session};
use super::tiles::MemoryMeter;
use super::transaction::INTERNAL_ERROR;
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::raster::Mask8;
use crate::session::{StudioSession, command_catalog};

/// Commands that change the state but make no normal undo step, with the reason.
const NO_UNDO_STEP: &[(&str, &str)] = &[
    ("edit.undo", "moves in the history"),
    ("edit.redo", "moves in the history"),
    ("edit.toggleLastState", "moves in the history"),
    ("history.goto", "moves in the history"),
    ("history.clear", "removes the history"),
    ("history.newDocumentFromState", "makes a new document, and its history starts again"),
    ("file.new", "makes a new document, and its history starts again"),
];

/// The showcase takes much time to draw, so each thread draws it only one time.
fn showcase() -> StudioSession {
    thread_local! {
        static STATE: Snapshot = Snapshot::capture(&full_session(), None, &MemoryMeter::default());
    }
    let mut s = STATE.with(|state| state.to_session("Sierra Dusk.rcraft"));
    s.art_history_snap = s.composite_output();
    s
}

fn row_selection(w: u32, h: u32) -> Mask8 {
    let mut m = Mask8::new(w, h, 0);
    for y in h / 4..h / 2 {
        for x in w / 4..w * 3 / 4 {
            m.set(x, y, 60 + (x % 4) as u8 * 65);
        }
    }
    m
}

fn documents() -> Vec<(&'static str, fn() -> StudioSession)> {
    fn small() -> StudioSession {
        let mut s = StudioSession::new_blank("Small.rcraft", 24, 16, Rgba8::new(180, 90, 30, 255));
        for i in 0..24 {
            s.doc.layers[0].pixels.set_pixel(i, i % 16, Rgba8::new(10 * i as u8, 200, 7, 128));
        }
        s
    }
    let all: [(&'static str, fn() -> StudioSession); 7] = [
        ("showcase", showcase),
        ("1x1", || StudioSession::new_blank("One.rcraft", 1, 1, Rgba8::new(9, 8, 7, 200))),
        ("one empty layer", || StudioSession::new_blank("Empty.rcraft", 20, 10, Rgba8::transparent())),
        ("only a group", || {
            let mut s = StudioSession::new_blank("Group.rcraft", 20, 10, Rgba8::transparent());
            let mut l = Layer::new_raster(1, b"Group", 1, 1, Rgba8::transparent());
            (l.kind, l.has_pixels) = (LayerKind::Group, false);
            s.doc.layers = vec![l];
            s
        }),
        ("locked layer", || {
            let mut s = small();
            s.doc.layers[0].flags.locked_all = true;
            s
        }),
        ("active selection", || {
            let mut s = small();
            s.doc.selection = row_selection(24, 16);
            s.doc.has_selection = true;
            s
        }),
        ("non-ASCII names", || {
            let mut s = small();
            s.doc.layers[0].name = "Ebene ä 雲 🎨".as_bytes().to_vec();
            let mut l = Layer::new_raster(2, "\u{202e}شكل".as_bytes(), 24, 16, Rgba8::new(0, 0, 255, 90));
            (l.offset_x, l.offset_y) = (-5, 3);
            s.doc.add_layer(l);
            // Bytes that are not valid UTF-8.
            s.doc.layers[1].name.extend([0xff, 0xc3]);
            s
        }),
    ];
    all.to_vec()
}

/// The application data that a failed command must not change.
fn settings(s: &StudioSession) -> String {
    format!(
        "{:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
        (s.dirty, &s.title, &s.path, s.past.len(), s.future.len(), &s.history_labels, s.history.snapshots().len()),
        (s.foreground, s.background, s.clipboard.is_some(), s.recording, s.recorded_actions.len()),
        (&s.swatches, s.gradients.len(), s.patterns.len(), s.brushes.len(), s.plugins.len()),
        s.action_sets,
        (s.active_action_idx, s.action_step_cursor, &s.curves_pts, &s.lut_preset, &s.shader_code),
        (s.channel_vis, s.solo_channel, s.hdr_ev_stops, s.hdr_aces, s.gamut_warning, s.proof_profile.label()),
        (s.symmetry_mode.label(), s.pressure_curve.label(), &s.autosave_path, s.timeline.playing, &s.timeline.out_path),
        (s.copied_style.is_some(), s.mixer_reservoir),
    )
}

/// Areas that store settings of the application in the project file. Undo keeps these settings,
/// so the test compares only the data that undo restores. In all other areas each difference
/// counts, so the test finds an area that forgets to restore something.
const AREAS_WITH_SETTINGS: [(&str, &str); 3] = [
    ("layout", "rulers, grid, measurement log and guide presets"),
    ("print", "page setup and output options"),
    ("stylus", "paint symmetry"),
];

fn differs(a: &Snapshot, s: &StudioSession) -> bool {
    let area_differs = |name: &str| {
        if AREAS_WITH_SETTINGS.iter().any(|(n, _)| *n == name) {
            undo_changes_area(name, a.v5(), &s.v5)
        } else {
            !same_area_state(name, a.v5(), &s.v5)
        }
    };
    a.change_in(s) == Change::Document || crate::studio5::AREAS.iter().any(|x| area_differs(x.name()))
}

fn check(id: &str, make: fn() -> StudioSession, fails: &mut Vec<String>) {
    let dir = TempDir::new("sweep");
    let mut s = make();
    dir.confine(&mut s);
    // One step in the history, so that history commands have an effect.
    s.push_history("First");
    s.doc.layers[0].opacity = 201;
    s.dirty = false;
    let copy = |s: &StudioSession| Snapshot::capture(s, None, &MemoryMeter::default());
    let (before, settings_before) = (copy(&s), settings(&s));
    let steps = s.past.len();
    match s.dispatch(id, &json!({})) {
        Err(e) => {
            if e.starts_with(INTERNAL_ERROR) {
                fails.push(e);
            }
            if before.change_in(&s) != Change::None || !same_chunks(before.v5().save_chunks(), s.v5.save_chunks()) {
                fails.push("the command failed, but the document changed".into());
            }
            if settings(&s) != settings_before {
                fails.push(format!("the command failed, but the session changed:\n  {settings_before}\n  {}", settings(&s)));
            }
        }
        Ok(result) => {
            if result.is_null() {
                fails.push("the command returned no data".into());
            }
            if NO_UNDO_STEP.iter().any(|(e, _)| *e == id) {
                return;
            }
            if !differs(&before, &s) {
                if s.past.len() > steps + 1 {
                    fails.push(format!("{} undo steps for one command", s.past.len() - steps));
                }
                return;
            }
            if s.past.len() != steps + 1 {
                fails.push(format!("{} undo steps for one change", s.past.len() as i64 - steps as i64));
                return;
            }
            let after = copy(&s);
            s.dispatch("edit.undo", &json!({})).unwrap();
            if differs(&before, &s) {
                fails.push("undo did not restore the state".into());
            }
            s.dispatch("edit.redo", &json!({})).unwrap();
            if differs(&after, &s) {
                fails.push("redo did not restore the state".into());
            }
        }
    }
}

#[test]
fn every_command_is_safe_and_can_be_undone() {
    let commands = command_catalog();
    for (id, _) in NO_UNDO_STEP {
        assert!(commands.iter().any(|c| c.id == *id), "the exception {id} is not a command");
    }
    let documents = documents();
    let work: Vec<_> = commands.iter().flat_map(|c| documents.iter().map(move |d| (c.id, d.0, d.1))).collect();
    let mut fails: Vec<String> = work
        .par_iter()
        .flat_map_iter(|(id, name, make)| {
            let mut fails = Vec::new();
            check(id, *make, &mut fails);
            fails.into_iter().map(move |f| format!("{id} on \"{name}\": {f}"))
        })
        .collect();
    fails.sort();
    assert!(fails.is_empty(), "{} problems in {} runs:\n{}", fails.len(), work.len(), fails.join("\n"));
}
