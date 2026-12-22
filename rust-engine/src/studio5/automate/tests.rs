//! Tests of the commands through the session.

use serde_json::{Value, json};

use super::actions::record;
use super::model::{ActionRef, Step};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::Layer;
use crate::rt_core::geom::Rect;
use crate::session::StudioSession;

/// A folder for the files of one test. The folder and its files go away at the end.
pub(super) struct TempDir(pub std::path::PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("rc_automate_{name}_{}_{}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&dir).unwrap();
        Self(std::fs::canonicalize(dir).unwrap())
    }

    pub fn path(&self, name: &str) -> String {
        self.0.join(name).display().to_string()
    }

    /// The names of all files below the folder, sorted, with `/` between folders.
    pub fn files(&self) -> Vec<String> {
        fn walk(dir: &std::path::Path, base: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    walk(&p, base, out);
                } else {
                    out.push(p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/"));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.0, &self.0, &mut out);
        out.sort();
        out
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A document with a gradient background and one small layer. `seed` changes the pixels.
pub(super) fn sample(w: u32, h: u32, seed: u32) -> StudioSession {
    let mut s = StudioSession::new_blank("sample.png", w, h, Rgba8::white());
    let px = &mut s.doc.layers[0].pixels;
    for y in 0..h {
        for x in 0..w {
            let v = |m: u32| ((x * 255 / w.max(1) + y * m + seed * 13) % 256) as u8;
            px.set_pixel(x, y, Rgba8::new(v(1), v(2), v(3), 255));
        }
    }
    let mut l = Layer::new_raster(0, b"Mark", w, h, Rgba8::transparent());
    l.pixels.fill_rect(Rect::new(w / 4, h / 4, w / 3, h / 3), Rgba8::new(200, 40, 60, 200));
    s.doc.add_layer(l);
    s.dirty = false;
    s
}

/// Runs a command as the application does: the recorder sees the command and its result.
pub(super) fn user(s: &mut StudioSession, id: &str, p: Value) -> Result<Value, String> {
    let recording = std::mem::replace(&mut s.recording, false);
    let result = s.dispatch(id, &p);
    // A command such as `actions.record` can change the flag.
    if !matches!(id, "actions.record" | "actions.stopRecording") {
        s.recording = recording;
    }
    record(s, id, &p, &result);
    result
}

pub(super) fn run(s: &mut StudioSession, id: &str, p: Value) -> Value {
    s.dispatch(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

pub(super) fn fail(s: &mut StudioSession, id: &str, p: Value) -> String {
    match s.dispatch(id, &p) {
        Ok(v) => panic!("{id} {p} must fail, but it gives {v}"),
        Err(e) => e,
    }
}

/// Everything that a failed command must not change.
#[derive(PartialEq, Debug)]
pub(super) struct Print {
    pixels: Vec<u8>,
    layers: Vec<(u32, Vec<u8>, bool, u8, i32, i32, Vec<u8>)>,
    selection: Option<Vec<u8>>,
    size: (u32, u32),
    history: (usize, usize, Vec<String>),
    dirty: bool,
    paths: usize,
    title: String,
    active: usize,
    colors: (Rgba8, Rgba8),
    text: Vec<(u32, String)>,
}

pub(super) fn print(s: &StudioSession) -> Print {
    let mut text: Vec<(u32, String)> = s.type_specs.iter().map(|(k, v)| (*k, v.text.clone())).collect();
    text.sort();
    Print {
        pixels: s.composite_output().data,
        layers: s
            .doc
            .layers
            .iter()
            .map(|l| (l.id, l.name.clone(), l.flags.visible, l.opacity, l.offset_x, l.offset_y, l.pixels.data.clone()))
            .collect(),
        selection: s.doc.has_selection.then(|| s.doc.selection.data.clone()),
        size: (s.doc.w, s.doc.h),
        history: (s.past.len(), s.future.len(), s.history_labels.clone()),
        dirty: s.dirty,
        paths: s.paths.len(),
        title: s.title.clone(),
        active: s.doc.active_layer,
        colors: (s.foreground, s.background),
        text,
    }
}

fn cmd(id: &str, params: Value) -> Value {
    json!({"id": id, "params": params})
}

/// A step that always fails.
fn bad() -> Value {
    cmd("file.open", json!({"path": "/this/file/does/not/exist.png"}))
}

fn stop(message: &str) -> Value {
    cmd("actions.step.stop", json!({"message": message}))
}

fn new_action(s: &mut StudioSession, name: &str, steps: Vec<Value>) {
    run(s, "actions.new", json!({"name": name, "steps": steps}));
}

#[test]
fn a_recorded_action_gives_the_same_result_on_another_document() {
    let mut s = sample(64, 48, 1);
    user(&mut s, "actions.record", json!({"name": "Look"})).unwrap();
    assert!(s.recording);
    let work = |s: &mut StudioSession, f: &mut dyn FnMut(&mut StudioSession, &str, Value)| {
        f(s, "layer.duplicateLayer", json!({}));
        f(s, "filter.blur.gaussianBlur", json!({"radius": 3}));
        f(s, "layer.setBlendMode", json!({"mode": 9}));
        f(s, "layer.setOpacity", json!({"opacity": 120}));
        f(s, "select.rect", json!({"x": 4, "y": 4, "w": 20, "h": 30}));
        f(s, "layer.flattenImage", json!({}));
        f(s, "image.adjustments.levels", json!({"in_black": 20, "in_white": 230, "direct": true}));
        f(s, "image.imageRotation.90CW", json!({}));
    };
    work(&mut s, &mut |s, id, p| {
        user(s, id, p).unwrap();
    });
    // A failed command and a view command are not in the action.
    assert!(user(&mut s, "file.open", json!({"path": "/missing.png"})).is_err());
    user(&mut s, "edit.undo", json!({})).unwrap();
    user(&mut s, "edit.redo", json!({})).unwrap();
    user(&mut s, "window.timeline", json!({})).unwrap();
    let end = user(&mut s, "actions.stopRecording", json!({})).unwrap();
    assert_eq!((end["steps"].clone(), end["recorded"].clone()), (json!(8), json!(8)));
    assert_eq!(s.action_sets[4].steps.len(), 8);

    // The same work by hand on another document gives the same pixels as the action.
    let mut by_hand = sample(50, 70, 9);
    work(&mut by_hand, &mut |s, id, p| {
        run(s, id, p);
    });
    let mut played = sample(50, 70, 9);
    played.v5.automate.library = s.v5.automate.library.clone();
    super::legacy::push(&mut played);
    let out = run(&mut played, "actions.play", json!({"name": "Look"}));
    assert_eq!((out["stepsRan"].clone(), out["ok"].clone(), out["finished"].clone()), (json!(8), json!(true), json!(true)));
    assert_eq!(print(&played).layers, print(&by_hand).layers);
    assert_eq!((played.doc.w, played.doc.h), (70, 50));
    // The complete action is one undo step.
    assert_eq!(played.past.len(), 1);
    let before = sample(50, 70, 9);
    assert!(played.undo());
    assert_eq!(print(&played).layers, print(&before).layers);
}

#[test]
fn the_recorder_can_insert_and_writes_names_for_played_actions() {
    let mut s = sample(8, 8, 1);
    new_action(&mut s, "A", vec![cmd("image.trim", json!({})), cmd("image.autoTone", json!({}))]);
    user(&mut s, "actions.record", json!({"at": 1})).unwrap();
    user(&mut s, "image.adjustments.invert", json!({"direct": true})).unwrap();
    user(&mut s, "actions.play", json!({"index": 1})).unwrap();
    user(&mut s, "actions.setColors", json!({"foreground": "#102030"})).unwrap();
    user(&mut s, "actions.rename", json!({"name": "B"})).unwrap();
    user(&mut s, "actions.stopRecording", json!({})).unwrap();
    user(&mut s, "image.trim", json!({})).unwrap();
    let a = s.v5.automate.library.get(s.v5.automate.active).unwrap();
    assert_eq!(a.name, "B");
    let ids: Vec<&str> = a.steps.iter().map(Step::id).collect();
    assert_eq!(ids, ["image.trim", "image.adjustments.invert", "actions.play", "actions.setColors", "image.autoTone"]);
    assert_eq!(a.steps[2].params_json(), json!({"name": "Crisp Web Prep", "set": "Default Actions"}));
    // Without any action, the recorder makes one.
    let mut s = sample(8, 8, 1);
    s.action_sets.clear();
    s.recording = true;
    user(&mut s, "image.trim", json!({})).unwrap();
    assert_eq!((s.action_sets.len(), s.action_sets[0].steps.len(), s.recorded_actions.len()), (1, 1, 1));
}

#[test]
fn a_failing_step_restores_the_document() {
    let mut s = sample(40, 30, 2);
    run(&mut s, "type.new", json!({"text": "Before", "x": 2, "y": 2, "size": 10}));
    run(&mut s, "select.rect", json!({"x": 1, "y": 1, "w": 9, "h": 9}));
    run(&mut s, "image.adjustments.invert", json!({"direct": true}));
    s.undo();
    s.dirty = false;
    let steps = vec![
        cmd("actions.setColors", json!({"foreground": "#ff0000", "background": "#00ff00"})),
        cmd("select.all", json!({})),
        cmd("image.adjustments.posterize", json!({"levels": 3, "direct": true})),
        cmd("actions.step.path", json!({"nodes": [[1, 1], [5, 5]]})),
        cmd("layer.setOpacity", json!({"opacity": 10})),
        cmd("image.imageRotation.90CW", json!({})),
        cmd("layer.delete.layer", json!({})),
        bad(),
        cmd("image.trim", json!({})),
    ];
    new_action(&mut s, "Fails", steps);
    let before = print(&s);
    assert_eq!(before.history.1, 1, "one redo step exists");
    for undo_steps in ["one", "each"] {
        let e = fail(&mut s, "actions.play", json!({"name": "Fails", "undoSteps": undo_steps, "replaceChanged": true}));
        assert!(e.starts_with("Step 8 (file.open): Cannot read"), "{e}");
        assert_eq!(print(&s), before);
    }
    // The option "stop" keeps the first seven steps and names the failed one.
    let out = run(&mut s, "actions.play", json!({"name": "Fails", "onError": "stop"}));
    assert_eq!((out["ok"].clone(), out["stepsRan"].clone(), out["error"]["step"].clone()), (json!(false), json!(7), json!("8")));
    assert_eq!((s.doc.w, s.doc.h, s.paths.len()), (30, 40, 1));
    assert_eq!(s.foreground, Rgba8::new(255, 0, 0, 255));
    s.undo();
    assert_eq!(print(&s).layers, before.layers);
    // The option "continue" runs the step after the error.
    let out = run(&mut s, "actions.play", json!({"name": "Fails", "onError": "continue"}));
    assert_eq!((out["ok"].clone(), out["stepsRan"].clone(), out["errors"].as_array().unwrap().len()), (json!(false), json!(8), 1));
}

#[test]
fn a_document_that_a_step_opens_goes_away_after_an_error() {
    let dir = TempDir::new("replace");
    let mut other = sample(12, 10, 5);
    let path = dir.path("other.rcraft");
    run(&mut other, "file.save", json!({"path": path}));
    let mut s = sample(40, 30, 2);
    s.title = "mine.psd".into();
    s.path = Some("/x/mine.psd".into());
    run(&mut s, "image.adjustments.invert", json!({"direct": true}));
    run(&mut s, "image.variables.define", json!({"name": "v", "visibility": true}));
    new_action(
        &mut s,
        "Open",
        vec![
            cmd("image.autoTone", json!({})),
            cmd("file.open", json!({"path": path})),
            cmd("image.adjustments.invert", json!({"direct": true})),
            bad(),
        ],
    );
    let before = print(&s);
    let library = s.v5.automate.library.clone();
    fail(&mut s, "actions.play", json!({"name": "Open", "replaceChanged": true}));
    assert_eq!(print(&s), before);
    assert_eq!(s.path.as_deref(), Some(std::path::Path::new("/x/mine.psd")));
    assert_eq!((s.variables.len(), s.v5.automate.variables.len()), (1, 1));
    assert_eq!(s.v5.automate.library, library);
    // Without the error, the history starts with the new document.
    run(&mut s, "actions.deleteStep", json!({"step": 3}));
    let out = run(&mut s, "actions.play", json!({"name": "Open", "replaceChanged": true}));
    assert_eq!(out["stepsRan"], json!(3));
    assert_eq!((s.doc.w, s.doc.h, s.past.len(), s.dirty), (12, 10, 1, true));
    assert_eq!(s.history_labels, ["Open other.rcraft", "Open"]);
    s.undo();
    assert_eq!(s.composite_output().data, other.composite_output().data);
}

#[test]
fn an_action_does_not_replace_a_document_with_unsaved_changes() {
    let dir = TempDir::new("replace");
    let mut s = sample(8, 8, 1);
    let new = cmd("file.new", json!({"width": 3, "height": 3}));
    let save = cmd("file.save", json!({"path": dir.path("saved.rcraft")}));
    let invert = cmd("image.adjustments.invert", json!({}));
    new_action(&mut s, "Lose", vec![invert.clone(), new.clone()]);
    new_action(&mut s, "Keep", vec![invert, save, new]);
    s.dirty = false;
    let before = print(&s);
    let e = s.dispatch("actions.play", &json!({"name": "Lose"})).unwrap_err();
    assert!(e.contains("changes that are not saved"), "{e}");
    assert!(print(&s).layers == before.layers && s.doc.w == 8);
    // After a step that saves the document, nothing can be lost.
    run(&mut s, "actions.play", json!({"name": "Keep"}));
    assert_eq!((s.doc.w, dir.files()), (3, vec!["saved.rcraft".to_string()]));
}

#[test]
fn recursion_and_endless_loops_stop_with_an_error() {
    let mut s = sample(8, 8, 3);
    let invert = || cmd("image.adjustments.invert", json!({"direct": true}));
    new_action(&mut s, "Self", vec![invert(), cmd("actions.play", json!({"name": "Self"}))]);
    new_action(&mut s, "Ping", vec![cmd("actions.play", json!({"name": "Pong"}))]);
    new_action(&mut s, "Pong", vec![cmd("actions.play", json!({"name": "ping"}))]);
    let play_self = || cmd("actions.play", json!({"name": "Twice"}));
    new_action(&mut s, "Twice", vec![play_self(), play_self(), play_self()]);
    new_action(&mut s, "Forever", vec![cmd("actions.step.loop", json!({"while": "doc.width > 0", "steps": [invert()]}))]);
    new_action(&mut s, "Empty", vec![cmd("actions.step.loop", json!({"while": "true", "max": 1000000, "steps": []}))]);
    new_action(
        &mut s,
        "Many",
        vec![cmd(
            "actions.step.loop",
            json!({"count": 100, "steps": [cmd("actions.step.loop", json!({"count": 200, "steps": [cmd("actions.setColors", json!({}))]}))]}),
        )],
    );
    let before = print(&s);
    for (name, part) in [
        ("Self", "more than 16 levels"),
        ("Ping", "more than 16 levels"),
        ("Twice", "more than 16 levels"),
        ("Forever", "limit of 1000 passes"),
        ("Empty", "limit of 10000 steps"),
        ("Many", "limit of 10000 steps"),
    ] {
        for mode in ["undo", "continue"] {
            let result = s.dispatch("actions.play", &json!({"name": name, "onError": mode}));
            let e = match result {
                Err(e) => e,
                Ok(v) => v["error"]["message"].as_str().unwrap_or("").to_string(),
            };
            assert!(e.contains(part), "{name} {mode}: {e}");
            if mode == "undo" {
                assert_eq!(print(&s), before, "{name}");
            } else if s.past.len() > before_len(&before) {
                s.undo();
                s.future.clear();
                s.history_labels.truncate(s.past.len() + 1);
                s.dirty = false;
            }
        }
    }
    let e = fail(&mut s, "actions.play", json!({"name": "Self", "maxDepth": 3}));
    assert!(e.contains("Step 2 (actions.play)") && e.contains("3 levels"), "{e}");
    assert_eq!(run(&mut s, "actions.play", json!({"name": "Many", "maxSteps": 100000}))["stepsRan"], json!(20000));
    let e = fail(&mut s, "actions.play", json!({"name": "Many", "maxSteps": 0}));
    assert!(e.contains("maxSteps"), "{e}");
}

fn before_len(p: &Print) -> usize {
    p.history.0
}

#[test]
fn conditions_and_loops_use_the_document() {
    let mut s = sample(40, 30, 4);
    let turn = || cmd("image.imageRotation.90CW", json!({}));
    let steps = vec![
        cmd("actions.step.if", json!({"condition": "doc.orientation = 'landscape'", "then": [turn()], "else": [bad()]})),
        cmd("actions.step.if", json!({"condition": "doc.width > doc.height", "then": [bad()], "else": []})),
        cmd(
            "actions.step.loop",
            json!({"count": "doc.layers", "steps": [cmd("layer.new.layer", json!({"name": {"expr": "'L' + loop.index + ' of ' + loop.count"}}))]}),
        ),
        cmd(
            "actions.step.loop",
            json!({"while": "doc.width > 10", "steps": [cmd("image.imageSize", json!({"width": {"int": "doc.width / 2"}, "height": {"int": "doc.height / 2"}}))]}),
        ),
        cmd("actions.step.loop", json!({"count": 0, "steps": [bad()]})),
        cmd("actions.step.loop", json!({"count": 9, "while": "loop.index < 3", "steps": [cmd("layer.duplicateLayer", json!({}))]})),
    ];
    new_action(&mut s, "Logic", steps);
    let out = run(&mut s, "actions.play", json!({"name": "Logic"}));
    assert_eq!((s.doc.w, s.doc.h), (8, 10));
    assert_eq!(out["stepsRan"], json!(1 + 2 + 2 + 2));
    let names: Vec<String> = s.doc.layers.iter().map(|l| String::from_utf8_lossy(&l.name).into_owned()).collect();
    assert_eq!((names.len(), names[2].as_str(), names[3].as_str()), (6, "L1 of 2", "L2 of 2"));
    // A wrong condition names the step.
    new_action(
        &mut s,
        "Wrong",
        vec![cmd("image.trim", json!({})), cmd("actions.step.if", json!({"condition": "doc.width", "then": [cmd("image.trim", json!({}))]}))],
    );
    let e = fail(&mut s, "actions.play", json!({"name": "Wrong"}));
    assert!(e.starts_with("Step 2 (actions.step.if): The condition must give true or false"), "{e}");
    new_action(
        &mut s,
        "Inner",
        vec![cmd(
            "actions.step.loop",
            json!({"count": 1, "steps": [cmd("image.trim", json!({})), cmd("image.imageSize", json!({"width": {"expr": "1/0"}}))]}),
        )],
    );
    let e = fail(&mut s, "actions.play", json!({"name": "Inner"}));
    assert!(e.starts_with("Step 1.2 (image.imageSize): `width`: Division by zero"), "{e}");
    new_action(&mut s, "Outer", vec![cmd("actions.play", json!({"name": "Inner"}))]);
    let e = fail(&mut s, "actions.play", json!({"name": "Outer"}));
    assert!(e.starts_with("Action \"Inner\", step 1.2 (image.imageSize)"), "{e}");
    for (count, part) in [(json!("2.5"), "whole number"), (json!("0 - 1"), "whole number"), (json!(5000), "its limit is 1000")] {
        new_action(&mut s, "Count", vec![cmd("actions.step.loop", json!({"count": count, "steps": []}))]);
        let e = fail(&mut s, "actions.play", json!({}));
        assert!(e.contains(part), "{e}");
    }
}

#[test]
fn messages_dialogs_and_single_steps_pause() {
    let mut s = sample(20, 20, 5);
    let mut size = cmd("image.imageSize", json!({"width": {"expr": "doc.width * 2"}, "height": 40}));
    size["dialog"] = json!(true);
    new_action(
        &mut s,
        "Pause",
        vec![cmd("image.imageRotation.180", json!({})), stop("Look at the image"), size, cmd("image.imageRotation.180", json!({}))],
    );
    let start = print(&s);
    let out = run(&mut s, "actions.play", json!({}));
    assert_eq!(out["paused"]["reason"], json!("stop"));
    assert_eq!(
        (out["paused"]["message"].clone(), out["paused"]["step"].clone(), out["paused"]["next"].clone()),
        (json!("Look at the image"), json!("2"), json!(2))
    );
    assert_eq!((s.past.len(), out["finished"].clone()), (1, json!(false)));
    let out = run(&mut s, "actions.resume", json!({}));
    assert_eq!((out["paused"]["reason"].clone(), out["paused"]["params"].clone()), (json!("dialog"), json!({"width": 40, "height": 40})));
    assert_eq!(s.doc.w, 20, "the step waits");
    assert!(fail(&mut s, "actions.resume", json!({"params": 5})).contains("object"));
    let out = run(&mut s, "actions.resume", json!({"params": {"width": 10, "height": 10}}));
    assert_eq!((out["finished"].clone(), out["stepsRan"].clone(), s.doc.w), (json!(true), json!(3), 10));
    assert!(fail(&mut s, "actions.resume", json!({})).contains("No action is paused"));
    // Skip the dialog step.
    while s.undo() {}
    run(&mut s, "actions.play", json!({"from": 2}));
    let out = run(&mut s, "actions.resume", json!({"skip": true}));
    assert_eq!((out["finished"].clone(), out["skipped"][0]["id"].clone(), s.doc.w), (json!(true), json!("image.imageSize"), 20));
    // A batch does not pause. The message is in the result.
    let out = run(&mut s, "actions.play", json!({"stops": "skip"}));
    assert_eq!((out["finished"].clone(), out["messages"][0]["message"].clone(), s.doc.w), (json!(true), json!("Look at the image"), 40));
    // Cancel keeps the document.
    while s.undo() {}
    s.dirty = false;
    s.future.clear();
    s.history_labels.truncate(1);
    run(&mut s, "actions.play", json!({}));
    assert_eq!(run(&mut s, "actions.stopPlayback", json!({}))["stopped"], json!(true));
    assert_eq!(run(&mut s, "actions.stopPlayback", json!({}))["stopped"], json!(false));
    s.undo();
    s.future.clear();
    assert_eq!(print(&s).layers, start.layers);

    // The step mode of the panel.
    run(&mut s, "actions.setPlayback", json!({"speed": "pause", "pauseSeconds": 0.25}));
    let out = run(&mut s, "actions.play", json!({"stops": "skip"}));
    assert_eq!((out["paused"]["reason"].clone(), out["paused"]["delayMs"].clone(), out["stepsRan"].clone()), (json!("step"), json!(250), json!(1)));
    let out = run(&mut s, "actions.resume", json!({}));
    assert_eq!((out["paused"]["next"].clone(), s.doc.w), (json!(3), 40));
    let out = run(&mut s, "actions.resume", json!({}));
    assert_eq!(out["finished"], json!(true));
    run(&mut s, "actions.setPlayback", json!({"speed": "accelerated"}));
    assert!(fail(&mut s, "actions.setPlayback", json!({"speed": "fast"})).contains("stepByStep"));

    // "Play next step" walks through the action and starts again.
    let mut seen = Vec::new();
    for _ in 0..3 {
        let out = run(&mut s, "actions.stepForward", json!({"stops": "skip"}));
        seen.push((out["stepsRan"].clone(), s.v5.automate.cursor.to_string()));
    }
    assert_eq!(seen, [(json!(1), "1".to_string()), (json!(2), "3".to_string()), (json!(3), "0".to_string())]);
}

#[test]
fn playback_starts_inside_a_condition_or_a_loop() {
    let mut s = sample(8, 8, 6);
    let layer = |n: &str| cmd("layer.new.layer", json!({"name": n}));
    let inner = cmd("actions.step.loop", json!({"count": 2, "steps": [layer("a"), layer("b")]}));
    new_action(
        &mut s,
        "Nest",
        vec![layer("first"), cmd("actions.step.if", json!({"condition": "false", "then": [layer("x"), inner, layer("c")]})), layer("d")],
    );
    let out = run(&mut s, "actions.play", json!({"from": "1.0.1.0.1"}));
    let names: Vec<String> = s.doc.layers[2..].iter().map(|l| String::from_utf8_lossy(&l.name).into_owned()).collect();
    assert_eq!(names, ["b", "a", "b", "c", "d"]);
    assert_eq!(out["stepsRan"], json!(5));
    assert!(fail(&mut s, "actions.play", json!({"from": "1.1.0"})).contains("no step 2.else.1"));
    assert!(fail(&mut s, "actions.play", json!({"from": 3})).contains("no step 4"));
}

#[test]
fn unknown_steps_and_windows_do_not_stop_an_action() {
    let mut s = sample(8, 8, 7);
    let mut off = bad();
    off["enabled"] = json!(false);
    let event = cmd("actions.step.event", json!({"event": "Set Something", "code": "xyz", "descriptor": ""}));
    new_action(
        &mut s,
        "Skips",
        vec![
            cmd("filter.of.the.future", json!({})),
            off,
            event,
            cmd("help.shortcuts", json!({})),
            cmd("actions.new", json!({"name": "X"})),
            cmd("image.trim", json!({})),
        ],
    );
    let count = s.action_sets.len();
    let out = run(&mut s, "actions.play", json!({}));
    assert_eq!((out["ok"].clone(), out["stepsRan"].clone()), (json!(true), json!(1)));
    let ids: Vec<&str> = out["skipped"].as_array().unwrap().iter().map(|n| n["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["filter.of.the.future", "actions.step.event", "help.shortcuts", "actions.new"]);
    assert_eq!(s.action_sets.len(), count);
    new_action(&mut s, "No", vec![cmd("actions.play", json!({"name": "Missing"}))]);
    assert!(fail(&mut s, "actions.play", json!({})).contains("\"Missing\" does not exist"));
}

#[test]
fn one_undo_step_or_one_for_each_command() {
    let mut s = sample(16, 16, 8);
    // More commands than the history keeps, so it is full before the action starts.
    for i in 0..60 {
        run(&mut s, "image.adjustments.posterize", json!({"levels": 2 + i, "direct": true}));
    }
    let limit = s.past.len();
    let before = print(&s);
    let steps: Vec<Value> = (0..5).map(|_| cmd("image.adjustments.invert", json!({"direct": true}))).collect();
    new_action(&mut s, "Five", steps);
    run(&mut s, "actions.play", json!({"undoSteps": "each"}));
    assert_eq!((s.past.len(), s.history_labels.len()), (limit, limit + 1), "the limit of the history stays");
    assert_eq!(s.history_labels.last().map(String::as_str), Some("Invert"));
    for _ in 0..5 {
        s.undo();
    }
    assert_eq!(print(&s).layers, before.layers);
    run(&mut s, "actions.play", json!({}));
    assert_eq!(s.history_labels.last().map(String::as_str), Some("Five"));
    assert_eq!(s.history_labels.len(), s.past.len() + 1);
    s.undo();
    assert_eq!(print(&s).layers, before.layers);
    // An action that changes nothing adds no undo step and keeps the redo step.
    new_action(&mut s, "Nothing", vec![cmd("actions.step.if", json!({"condition": "false", "then": [bad()]})), cmd("help.shortcuts", json!({}))]);
    let before = print(&s);
    run(&mut s, "actions.play", json!({}));
    assert_eq!(print(&s), before);
    // `file.save` in an action makes the document clean.
    let dir = TempDir::new("save");
    new_action(
        &mut s,
        "Save",
        vec![cmd("image.adjustments.invert", json!({"direct": true})), cmd("file.save", json!({"path": dir.path("a.rcraft")}))],
    );
    run(&mut s, "actions.play", json!({}));
    assert!(!s.dirty);
    // A flat copy does not have the layers, so the changes stay unsaved.
    run(&mut s, "image.adjustments.invert", json!({"direct": true}));
    new_action(&mut s, "Flat Copy", vec![cmd("file.save", json!({"path": dir.path("a.png")}))]);
    run(&mut s, "actions.play", json!({}));
    assert!(s.dirty && dir.files().contains(&"a.png".to_string()));
}

#[test]
fn the_panel_edits_sets_actions_and_steps() {
    let mut s = sample(8, 8, 9);
    run(&mut s, "actions.newSet", json!({"name": "Mine"}));
    assert!(fail(&mut s, "actions.newSet", json!({"name": "Mine"})).contains("already exists"));
    let out = run(&mut s, "actions.new", json!({"name": "One", "functionKey": "Shift+F2", "color": "red"}));
    assert_eq!((out["index"].clone(), out["set"].clone(), out["count"].clone()), (json!(4), json!("Mine"), json!(5)));
    for id in ["image.trim", "image.autoTone", "image.imageRotation.180"] {
        run(&mut s, "actions.addStep", json!({"command": id}));
    }
    run(&mut s, "actions.addStep", json!({"command": "image.crop", "params": {"x": 1}, "at": 1}));
    run(&mut s, "actions.insertCondition", json!({"test": "widthMoreThan", "value": 100, "wrap": 2, "at": 1, "elseAction": "Crisp Web Prep"}));
    run(&mut s, "actions.insertLoop", json!({"count": 3, "wrap": 1, "at": "1.0.1"}));
    run(&mut s, "actions.insertStop", json!({"message": "Halt", "allowContinue": false, "at": "1.1.0"}));
    let shape = |s: &StudioSession| -> Vec<String> {
        let a = s.v5.automate.library.get(s.v5.automate.active).unwrap();
        super::model::rows(&a.steps).iter().map(|r| format!("{}:{}", r.path, r.id)).collect()
    };
    let expected = [
        "0:image.trim",
        "1:actions.step.if",
        "1.0.0:image.crop",
        "1.0.1:actions.step.loop",
        "1.0.1.0.0:image.autoTone",
        "1.1.0:actions.step.stop",
        "1.1.1:actions.play",
        "2:image.imageRotation.180",
    ];
    assert_eq!(shape(&s), expected);
    // Move a step out of the loop, and the last step into the condition.
    run(&mut s, "actions.moveStep", json!({"step": "1.0.1.0.0", "to": 0}));
    assert_eq!(shape(&s)[0..2], ["0:image.autoTone", "1:image.trim"]);
    run(&mut s, "actions.moveStep", json!({"step": 0, "to": "2.0.1"}));
    assert_eq!(shape(&s)[1..4], ["1:actions.step.if", "1.0.0:image.crop", "1.0.1:image.autoTone"]);
    assert!(fail(&mut s, "actions.moveStep", json!({"step": 1, "to": "1.0.0"})).contains("into itself"));
    assert!(fail(&mut s, "actions.moveStep", json!({"step": 0, "up": true})).contains("first"));
    assert!(fail(&mut s, "actions.moveStep", json!({"step": 2, "up": false})).contains("no place"));
    run(&mut s, "actions.moveStep", json!({"step": 0, "up": false}));
    assert_eq!(shape(&s)[0], "0:actions.step.if");
    run(&mut s, "actions.moveStep", json!({"step": 1}));
    assert_eq!(shape(&s)[0], "0:image.trim");
    // Edit, duplicate, toggle and delete.
    run(&mut s, "actions.editStep", json!({"step": 1, "params": {"condition": "doc.height < 5"}}));
    let a = s.v5.automate.library.get(s.v5.automate.active).unwrap();
    assert!(a.steps[1].branch(0).unwrap().len() == 3 && a.steps[1].label().contains("doc.height < 5"));
    assert!(fail(&mut s, "actions.editStep", json!({"step": 1, "params": {"condition": "doc.height <"}})).contains("a value"));
    run(&mut s, "actions.editStep", json!({"step": 0, "command": "image.crop", "params": {"w": 4}}));
    run(&mut s, "actions.duplicateStep", json!({"step": 0}));
    assert_eq!(run(&mut s, "actions.toggleStep", json!({"step": 1}))["enabled"], json!(false));
    assert_eq!(run(&mut s, "actions.toggleStep", json!({"step": 1, "enabled": false}))["enabled"], json!(false));
    assert_eq!(run(&mut s, "actions.toggleDialog", json!({"step": 1}))["dialog"], json!(true));
    let a = s.v5.automate.library.get(s.v5.automate.active).unwrap();
    assert_eq!((a.steps[0].params_json(), a.steps[1].enabled, a.steps[1].dialog), (json!({"w": 4}), false, true));
    assert_eq!(run(&mut s, "actions.deleteStep", json!({"step": 1}))["removed"], json!("image.crop"));
    run(&mut s, "actions.undoEdit", json!({}));
    assert_eq!(shape(&s)[1], "1:image.crop");
    // Menu items open a dialog when they need one.
    run(&mut s, "actions.insertMenuItem", json!({"command": "actions.load"}));
    run(&mut s, "actions.insertMenuItem", json!({"command": "layer.flattenImage"}));
    let a = s.v5.automate.library.get(s.v5.automate.active).unwrap();
    let n = a.steps.len();
    assert_eq!((a.steps[n - 2].dialog, a.steps[n - 1].dialog), (true, false));
    assert!(fail(&mut s, "actions.insertMenuItem", json!({"command": "no.such"})).contains("no command"));
    assert!(fail(&mut s, "actions.insertPath", json!({})).contains("no active path"));

    // Actions and sets.
    let out = run(&mut s, "actions.duplicate", json!({}));
    assert_eq!((out["name"].clone(), out["index"].clone()), (json!("One Copy"), json!(5)));
    let out = run(&mut s, "actions.setOptions", json!({"functionKey": "shift+f2", "color": "blue", "name": "Two"}));
    assert_eq!((out["keyRemovedFrom"].clone(), out["functionKey"].clone()), (json!("One"), json!("Shift+F2")));
    run(&mut s, "actions.move", json!({"toSet": "Default Actions", "position": 0}));
    assert_eq!((s.action_sets[0].name.as_str(), s.active_action_idx), ("Two", 0));
    run(&mut s, "actions.select", json!({"action": "One", "step": 1}));
    assert_eq!(s.v5.automate.active, ActionRef { set: 1, action: 0 });
    run(&mut s, "actions.rename", json!({"name": "Première"}));
    run(&mut s, "actions.renameSet", json!({"name": "Eigene"}));
    assert_eq!(s.action_sets[5].name, "Première");
    assert_eq!(run(&mut s, "actions.delete", json!({"index": 0}))["count"], json!(5));
    assert_eq!(s.active_action_idx, 4, "the active action is still the same one");
    assert!(fail(&mut s, "actions.delete", json!({"index": 77})).contains("no action 77"));
    assert_eq!(run(&mut s, "actions.deleteSet", json!({"set": "Default Actions"}))["count"], json!(1));
    let list = run(&mut s, "actions.list", json!({"steps": true}));
    assert_eq!(list["actions"][0]["name"], json!("Première"));
    assert!(list["builtIn"].as_array().unwrap().len() >= 25);
    assert_eq!(run(&mut s, "actions.play", json!({"onError": "stop"}))["set"], json!("Eigene"));
}

#[test]
fn files_with_actions() {
    let dir = TempDir::new("actions");
    let mut s = sample(8, 8, 9);
    new_action(&mut s, "Mine", vec![stop("m"), cmd("image.trim", json!({}))]);
    // The old commands: export, delete and import.
    let path = dir.path("a.json");
    let out = run(&mut s, "actions.exportJson", json!({"path": path}));
    assert_eq!(out["bytes"].as_u64().unwrap(), std::fs::metadata(&path).unwrap().len());
    run(&mut s, "actions.delete", json!({"index": 4}));
    assert_eq!(s.action_sets.len(), 4);
    assert_eq!(run(&mut s, "actions.importJson", json!({"path": path}))["actions"], json!(5));
    assert_eq!((s.action_sets.len(), s.active_action_idx), (5, 0));
    // The first version of the program can read the file, and its files are readable here.
    let old: Vec<crate::session::NamedAction> = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(old.len(), 5);
    std::fs::write(dir.path("old.json"), serde_json::to_vec(&crate::session::default_action_sets()).unwrap()).unwrap();
    let out = run(&mut s, "actions.load", json!({"path": dir.path("old.json")}));
    assert_eq!((out["actions"].clone(), out["count"].clone()), (json!(4), json!(9)));
    assert_eq!(s.v5.automate.library.sets.last().unwrap().name, "old");
    run(&mut s, "actions.load", json!({"path": dir.path("old.json")}));
    assert_eq!(s.v5.automate.library.sets.last().unwrap().name, "old 2");
    run(&mut s, "actions.save", json!({"path": dir.path("set.json"), "set": "old"}));
    assert_eq!(run(&mut s, "actions.load", json!({"path": dir.path("set.json"), "replace": true}))["count"], json!(4));
    std::fs::write(dir.path("bad.json"), b"{").unwrap();
    let before = s.v5.automate.library.clone();
    assert!(fail(&mut s, "actions.importJson", json!({"path": dir.path("bad.json")})).contains("not JSON"));
    assert!(fail(&mut s, "actions.load", json!({})).contains("Missing `path`"));
    assert_eq!(s.v5.automate.library, before);
    // Built-in sets.
    let out = run(&mut s, "actions.loadBuiltIn", json!({"set": "Black and White"}));
    assert_eq!(out["sets"], json!(["Black and White"]));
    assert_eq!(run(&mut s, "actions.loadBuiltIn", json!({}))["sets"].as_array().unwrap().len(), super::builtin::library().sets.len() - 1);
}

#[test]
fn the_action_list_stays_on_a_new_document_and_after_undo() {
    let mut s = sample(8, 8, 9);
    new_action(&mut s, "Mine", vec![cmd("image.trim", json!({}))]);
    run(&mut s, "actions.setPlayback", json!({"speed": "stepByStep"}));
    run(&mut s, "file.new", json!({"width": 5, "height": 5}));
    assert_eq!((s.v5.automate.library.len(), s.v5.automate.speed.name()), (5, "stepByStep"));
    let snapshot = s.v5.clone();
    new_action(&mut s, "Later", vec![]);
    s.v5.restore_from(&snapshot);
    assert_eq!(s.v5.automate.library.len(), 6);
}

#[test]
fn the_expression_test_command_shows_names_and_values() {
    let mut s = sample(30, 10, 1);
    assert_eq!(run(&mut s, "actions.evaluate", json!({"expression": "doc.width / doc.height"}))["value"], json!(3));
    assert!(fail(&mut s, "actions.evaluate", json!({"expression": "doc.width /"})).contains("a value"));
    let all = run(&mut s, "actions.evaluate", json!({}));
    assert!(all["names"].as_array().unwrap().iter().any(|n| n["name"] == "doc.width" && n["value"] == 30));
    assert!(all["functions"].as_array().unwrap().len() > 15);
}
