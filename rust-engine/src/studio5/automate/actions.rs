//! The commands of the Actions panel: play, record, edit, load and save.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};

use super::builtin;
use super::expr::{Expr, FUNCTIONS, command_exists};
use super::model::{
    Action, ActionRef, ActionSet, COLORS, FunctionKey, ID_IF, ID_LOOP, ID_PATH, ID_PLAY, ID_STOP, Library, MAX_ACTIONS, MAX_LOOP, MAX_NESTING,
    MAX_STEPS, Step, StepPath, check_name, color_index, count_steps, library_from_json, library_to_array, list_at, list_at_mut, nesting, rows,
    step_at, steps_json,
};
use super::player::{
    DEFAULT_MAX_DEPTH, DEFAULT_MAX_STEPS, MAX_MAX_DEPTH, MAX_MAX_STEPS, OnError, Outcome, PlayOptions, Playback, find_action, report, run_steps,
};
use super::scope::{NAMES, SessionScope};
use super::text_param;
use crate::session::{RecordedAction, StudioSession};
use crate::studio5::params::Params;

/// How fast the program plays an action. The engine has no clock. With another value than
/// `Accelerated`, `actions.play` runs one step and pauses, and the UI resumes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Speed {
    #[default]
    Accelerated,
    /// The UI draws the document after each step.
    StepByStep,
    /// The UI waits this time in milliseconds after each step.
    Pause(u32),
}

pub const SPEEDS: &[&str] = &["accelerated", "stepByStep", "pause"];

impl Speed {
    pub fn name(self) -> &'static str {
        match self {
            Speed::Accelerated => SPEEDS[0],
            Speed::StepByStep => SPEEDS[1],
            Speed::Pause(_) => SPEEDS[2],
        }
    }

    pub fn delay_ms(self) -> u32 {
        match self {
            Speed::Pause(ms) => ms,
            _ => 0,
        }
    }

    /// Reads the name and the pause from the application settings.
    pub fn from_settings(name: &str, pause_ms: u64) -> Self {
        match name {
            "stepByStep" => Self::StepByStep,
            "pause" => Self::Pause(pause_ms.clamp(100, 60_000) as u32),
            _ => Self::Accelerated,
        }
    }

    fn read(p: &Params, default: Speed) -> Result<Self, String> {
        let name = p.str_or("speed", default.name())?;
        let old = if default.delay_ms() > 0 { default.delay_ms() as f32 / 1000.0 } else { 1.0 };
        let seconds = p.f32("pauseSeconds", old, 0.1..=60.0)?;
        match name {
            "accelerated" => Ok(Speed::Accelerated),
            "stepByStep" => Ok(Speed::StepByStep),
            "pause" => Ok(Speed::Pause((seconds * 1000.0).round() as u32)),
            _ => Err(format!("`speed` must be {}", SPEEDS.join(", "))),
        }
    }
}

/// The tests that the dialog of a condition offers. `@` is the place of the value.
pub const TESTS: &[(&str, &str)] = &[
    ("landscape", "doc.orientation = 'landscape'"),
    ("portrait", "doc.orientation = 'portrait'"),
    ("square", "doc.orientation = 'square'"),
    ("widthMoreThan", "doc.width > @"),
    ("widthLessThan", "doc.width < @"),
    ("heightMoreThan", "doc.height > @"),
    ("heightLessThan", "doc.height < @"),
    ("mode", "doc.mode = '@'"),
    ("depth", "doc.depth = @"),
    ("hasSelection", "doc.hasSelection"),
    ("hasAlpha", "doc.hasAlpha"),
    ("unsaved", "not doc.saved"),
    ("moreThanOneLayer", "doc.layers > 1"),
    ("layerKind", "layer.kind = '@'"),
    ("layerMask", "layer.hasMask"),
    ("vectorMask", "layer.hasVectorMask"),
    ("layerEffects", "layer.hasEffects"),
    ("background", "layer.isBackground"),
    ("layerVisible", "layer.visible"),
    ("layerLocked", "layer.locked"),
    ("hasCommand", "hasCommand('@')"),
    ("custom", "@"),
];

pub const TEST_NAMES: &[&str] = &{
    let mut names = [""; TESTS.len()];
    let mut i = 0;
    while i < TESTS.len() {
        names[i] = TESTS[i].0;
        i += 1;
    }
    names
};

/// Runs a command of this file. `None` means that the id belongs to another file.
pub fn dispatch(s: &mut StudioSession, id: &str, p: &Params) -> Option<Result<Value, String>> {
    Some(match id {
        "actions.play" => play(s, p),
        "actions.resume" => resume(s, p),
        "actions.stopPlayback" => stop_playback(s),
        "actions.stepForward" => step_forward(s, p),
        "actions.setPlayback" => set_playback(s, p),
        "actions.record" => start_recording(s, p),
        "actions.stopRecording" => stop_recording(s),
        "actions.new" => new_action(s, p),
        "actions.newSet" => new_set(s, p),
        "actions.delete" => delete_action(s, p),
        "actions.deleteSet" => delete_set(s, p),
        "actions.rename" => rename_action(s, p),
        "actions.renameSet" => rename_set(s, p),
        "actions.duplicate" => duplicate_action(s, p),
        "actions.move" => move_action(s, p),
        "actions.select" => select_action(s, p),
        "actions.setOptions" => set_options(s, p),
        "actions.addStep" => add_step(s, p),
        "actions.insertMenuItem" => insert_menu_item(s, p),
        "actions.insertStop" => insert_stop(s, p),
        "actions.insertPath" => insert_path(s, p),
        "actions.insertCondition" => insert_condition(s, p),
        "actions.insertLoop" => insert_loop(s, p),
        "actions.editStep" => edit_step(s, p),
        "actions.deleteStep" => delete_step(s, p),
        "actions.duplicateStep" => duplicate_step(s, p),
        "actions.moveStep" => move_step(s, p),
        "actions.toggleStep" => toggle(s, p, false),
        "actions.toggleDialog" => toggle(s, p, true),
        "actions.undoEdit" => undo_edit(s),
        "actions.loadBuiltIn" => load_built_in(s, p),
        "actions.load" => load(s, p),
        "actions.save" => save(s, p),
        "actions.exportJson" => export_json(s, p),
        "actions.importJson" => import_json(s, p),
        "actions.list" => list(s, p),
        "actions.evaluate" => evaluate(s, p),
        "actions.setColors" => set_colors(s, p),
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Targets
// ---------------------------------------------------------------------------

/// A step address. A blank text is the same as no parameter.
fn step_param(p: &Params, key: &str) -> Result<Option<StepPath>, String> {
    match p.get(key) {
        None => Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(None),
        Some(v) => StepPath::parse(v).map(Some),
    }
}

/// The action of a command: `index` in the list of all actions, or `action` with an optional
/// `set`, or the active action.
fn target(s: &StudioSession, p: &Params) -> Result<ActionRef, String> {
    let state = &s.v5.automate;
    if let Some(name) = text_param(p, "action")? {
        let set = text_param(p, "set")?;
        return state.library.find(set, name).ok_or_else(|| match set {
            Some(set) => format!("The set \"{set}\" has no action \"{name}\""),
            None => format!("There is no action \"{name}\""),
        });
    }
    if p.has("index") {
        let i = p.u32("index", 0, 0..=MAX_ACTIONS as u32)? as usize;
        return state.library.from_flat(i).ok_or_else(|| format!("There is no action {i}. The list has {} actions.", state.library.len()));
    }
    if state.library.get(state.active).is_some() { Ok(state.active) } else { Err("No action is active. Make an action or select one.".into()) }
}

/// True when the caller names an action.
fn has_target(p: &Params) -> bool {
    p.has("index") || matches!(text_param(p, "action"), Ok(Some(_)))
}

/// The set of a command: `set` by name, or the active set.
fn target_set(s: &StudioSession, p: &Params) -> Result<usize, String> {
    let state = &s.v5.automate;
    match text_param(p, "set")? {
        Some(name) => state.library.find_set(name).ok_or_else(|| format!("There is no set \"{name}\"")),
        None if state.active.set < state.library.sets.len() => Ok(state.active.set),
        None => Err("There is no set. Make a set first.".into()),
    }
}

fn target_step(s: &StudioSession, p: &Params) -> Result<(ActionRef, StepPath), String> {
    let at = target(s, p)?;
    let path = step_param(p, "step")?.unwrap_or_else(|| s.v5.automate.cursor.clone());
    let steps = &s.v5.automate.library.get(at).ok_or("No action")?.steps;
    if step_at(steps, &path).is_none() {
        return Err(format!("The action has no step {}", path.label()));
    }
    Ok((at, path))
}

/// Changes the library. An error leaves it as it was. `actions.undoEdit` returns to the old one.
fn edit<T>(s: &mut StudioSession, f: impl FnOnce(&mut Library) -> Result<T, String>) -> Result<T, String> {
    let state = &mut s.v5.automate;
    let mut next = (*state.library).clone();
    let out = f(&mut next)?;
    if next.len() > MAX_ACTIONS || next.sets.len() > MAX_ACTIONS {
        return Err(format!("The list can have {MAX_ACTIONS} actions"));
    }
    let old = std::mem::replace(&mut state.library, Arc::new(next));
    state.remember(old);
    Ok(out)
}

fn edit_action<T>(s: &mut StudioSession, at: ActionRef, f: impl FnOnce(&mut Action) -> Result<T, String>) -> Result<T, String> {
    edit(s, |lib| {
        let a = lib.get_mut(at).ok_or("The action does not exist")?;
        let out = f(a)?;
        if count_steps(&a.steps) > MAX_STEPS {
            return Err(format!("An action can have {MAX_STEPS} steps"));
        }
        if nesting(&a.steps) > MAX_NESTING {
            return Err(format!("An action can have {MAX_NESTING} levels of conditions and loops"));
        }
        Ok(out)
    })
}

fn action_info(s: &StudioSession, at: ActionRef) -> Value {
    let state = &s.v5.automate;
    match (state.library.sets.get(at.set), state.library.get(at)) {
        (Some(set), Some(a)) => json!({
            "ok": true,
            "index": state.library.flat_index(at),
            "set": set.name,
            "name": a.name,
            "steps": count_steps(&a.steps),
            "count": state.library.len(),
        }),
        _ => json!({"ok": true, "count": state.library.len()}),
    }
}

// ---------------------------------------------------------------------------
// Play
// ---------------------------------------------------------------------------

fn play_options(s: &StudioSession, p: &Params) -> Result<(PlayOptions, Speed), String> {
    let speed = Speed::read(p, s.v5.automate.speed)?;
    let pause = match p.str_or("stops", "pause")? {
        "pause" => true,
        "skip" => false,
        _ => return Err("`stops` must be pause or skip".into()),
    };
    let one = match p.str_or("undoSteps", "one")? {
        "one" => true,
        "each" => false,
        _ => return Err("`undoSteps` must be one or each".into()),
    };
    let options = PlayOptions {
        on_error: OnError::parse(p.str_or("onError", "undo")?)?,
        pause_at_stops: pause,
        pause_at_dialogs: pause,
        single_step: speed != Speed::Accelerated,
        one_undo_step: one,
        replace_changed: p.bool("replaceChanged", false)?,
        max_steps: p.u32("maxSteps", DEFAULT_MAX_STEPS, 1..=MAX_MAX_STEPS)?,
        max_depth: p.u32("maxDepth", DEFAULT_MAX_DEPTH, 1..=MAX_MAX_DEPTH)?,
    };
    Ok((options, speed))
}

/// The action that a play or batch command names. The built-in sets are also available.
pub fn action_to_play(s: &StudioSession, p: &Params) -> Result<(String, Action), String> {
    let state = &s.v5.automate;
    if let Some(key) = text_param(p, "key")? {
        let key = FunctionKey::parse(key)?;
        let hit = state.library.iter().find(|(_, _, a)| a.key == Some(key));
        return hit.map(|(_, set, a)| (set.name.clone(), a.clone())).ok_or_else(|| format!("No action has the key {key}"));
    }
    if let Some(name) = text_param(p, "action")?.or(text_param(p, "name")?) {
        let set = text_param(p, "set")?;
        return find_action(&state.library, set, name).ok_or_else(|| match set {
            Some(set) => format!("The set \"{set}\" has no action \"{name}\""),
            None => format!("There is no action \"{name}\""),
        });
    }
    let at = target(s, p)?;
    let set = state.library.sets.get(at.set).ok_or("The action does not exist")?;
    Ok((set.name.clone(), set.actions[at.action].clone()))
}

fn play(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let (options, speed) = play_options(s, p)?;
    let (set, action) = action_to_play(s, p)?;
    let mut playback = Playback::new(s.v5.automate.library.clone(), &set, &action, options);
    if let Some(from) = step_param(p, "from")? {
        playback.start_at(s, &from)?;
    }
    run(s, playback, speed)
}

fn run(s: &mut StudioSession, mut playback: Playback, speed: Speed) -> Result<Value, String> {
    s.v5.automate.paused = None;
    let outcome = run_steps(s, &mut playback)?;
    let mut out = report(&playback, &outcome);
    if let Outcome::Paused(_) = &outcome {
        out["paused"]["delayMs"] = json!(if playback.options.single_step { speed.delay_ms() } else { 0 });
        s.v5.automate.paused = Some(Arc::new(playback));
    }
    Ok(out)
}

fn resume(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let skip = p.bool("skip", false)?;
    let params = p.get("params").cloned();
    if params.as_ref().is_some_and(|v| !v.is_object()) {
        return Err("`params` must be an object".into());
    }
    let paused = s.v5.automate.paused.as_ref().ok_or("No action is paused")?;
    let mut playback = (**paused).clone();
    if skip {
        playback.skip_dialog();
    } else if params.is_some() {
        playback.answer_dialog(params)?;
    }
    let speed = s.v5.automate.speed;
    run(s, playback, speed)
}

fn stop_playback(s: &mut StudioSession) -> Result<Value, String> {
    let old = s.v5.automate.paused.take();
    Ok(match old {
        Some(p) => json!({"ok": true, "stopped": true, "action": p.action, "stepsRan": p.ran}),
        None => json!({"ok": true, "stopped": false}),
    })
}

/// Runs the next step of the active action. After the last step, the next call starts again.
fn step_forward(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let (mut options, _) = play_options(s, p)?;
    options.single_step = true;
    let playback = match &s.v5.automate.paused {
        Some(paused) => {
            let mut pb = (**paused).clone();
            pb.options.single_step = true;
            pb
        }
        None => {
            let at = target(s, p)?;
            let state = &s.v5.automate;
            let set = state.library.sets[at.set].name.clone();
            let action = state.library.sets[at.set].actions[at.action].clone();
            if action.steps.is_empty() {
                return Err(format!("The action \"{}\" has no steps", action.name));
            }
            let from = if step_at(&action.steps, &state.cursor).is_some() { state.cursor.clone() } else { StepPath(vec![0]) };
            let mut pb = Playback::new(state.library.clone(), &set, &action, options);
            pb.start_at(s, &from)?;
            pb
        }
    };
    let out = run(s, playback, Speed::StepByStep)?;
    let next = s.v5.automate.paused.as_ref().and_then(|p| p.next_path());
    s.v5.automate.cursor = next.unwrap_or_else(|| StepPath(vec![0]));
    Ok(out)
}

fn set_playback(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let speed = Speed::read(p, s.v5.automate.speed)?;
    s.v5.automate.speed = speed;
    Ok(json!({"ok": true, "speed": speed.name(), "delayMs": speed.delay_ms()}))
}

// ---------------------------------------------------------------------------
// Record
// ---------------------------------------------------------------------------

/// Commands that an action does not record: undo, the view and the action list itself.
fn is_recordable(id: &str) -> bool {
    if id == ID_PLAY || id == "actions.setColors" {
        return true;
    }
    let skipped = ["actions.", "window.", "help.", "edit.undo", "edit.redo", "edit.toggleLastState", "edit.search", "edit.colorPicker"];
    // The guides belong to the document. All other view commands only change the screen.
    let view = id.starts_with("view.") && !id.contains("uide");
    !view && !skipped.iter().any(|p| id.starts_with(p))
}

/// Adds a command to the active action while the recorder is on.
///
/// The session calls this function after each command that did not come from another command.
/// The recorder ignores a command that failed or that only opened a window.
pub fn record(s: &mut StudioSession, id: &str, params: &Value, result: &Result<Value, String>) {
    let Ok(value) = result else { return };
    if !s.recording || !is_recordable(id) || value.get("ui_action").is_some() {
        return;
    }
    super::legacy::pull(s);
    let mut params = if params.is_object() { params.clone() } else { json!({}) };
    if id == ID_PLAY {
        // An index changes when the user sorts the list. The name stays.
        params = json!({"name": value["action"], "set": value["set"]});
    }
    s.recorded_actions.push(RecordedAction { id: id.to_string(), params: params.clone(), enabled: true });
    if s.v5.automate.library.get(s.v5.automate.active).is_none() {
        let _ = add_action(s, None, Action::new("Action 1", Vec::new()));
    }
    let state = &mut s.v5.automate;
    let at = state.active;
    let path = state.record_at.clone();
    let lib = Arc::make_mut(&mut state.library);
    if let Some(a) = lib.get_mut(at) {
        let end = StepPath(vec![a.steps.len()]);
        let path = path.filter(|p| list_at(&a.steps, p).is_some()).unwrap_or(end);
        if count_steps(&a.steps) < MAX_STEPS {
            if let Some((list, i)) = list_at_mut(&mut a.steps, &path) {
                list.insert(i, Step::command(id, params));
            }
            if state.record_at.is_some() {
                let mut next = path;
                if let Some(last) = next.0.last_mut() {
                    *last += 1;
                }
                state.record_at = Some(next);
            }
        }
    }
    super::legacy::push(s);
}

fn start_recording(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let at = step_param(p, "at")?;
    let active = if let Some(name) = text_param(p, "name")? {
        let name = check_name(name)?;
        let set = text_param(p, "set")?.map(str::to_string);
        add_action(s, set.as_deref(), Action::new(name, Vec::new()))?
    } else if s.v5.automate.library.is_empty() && !has_target(p) {
        add_action(s, None, Action::new("Action 1", Vec::new()))?
    } else {
        target(s, p)?
    };
    if let Some(path) = &at {
        let steps = &s.v5.automate.library.get(active).ok_or("The action does not exist")?.steps;
        list_at(steps, path).ok_or_else(|| format!("The action has no step {}", path.label()))?;
    }
    s.v5.automate.active = active;
    s.v5.automate.record_at = at;
    s.recording = true;
    s.recorded_actions.clear();
    let mut out = action_info(s, active);
    out["recording"] = json!(true);
    Ok(out)
}

fn stop_recording(s: &mut StudioSession) -> Result<Value, String> {
    let was = std::mem::replace(&mut s.recording, false);
    s.v5.automate.record_at = None;
    let mut out = action_info(s, s.v5.automate.active);
    out["recording"] = json!(false);
    out["wasRecording"] = json!(was);
    out["recorded"] = json!(s.recorded_actions.len());
    Ok(out)
}

// ---------------------------------------------------------------------------
// Sets and actions
// ---------------------------------------------------------------------------

/// Adds an action to a set and makes it active. A set that does not exist is made.
fn add_action(s: &mut StudioSession, set: Option<&str>, a: Action) -> Result<ActionRef, String> {
    let active = s.v5.automate.active;
    let at = edit(s, |lib| {
        let set = match set {
            Some(name) => lib.find_set(name).map_or_else(
                || {
                    lib.sets.push(ActionSet { name: check_name(name)?, actions: Vec::new() });
                    Ok::<usize, String>(lib.sets.len() - 1)
                },
                Ok,
            )?,
            None => {
                if lib.sets.is_empty() {
                    lib.sets.push(ActionSet { name: "Actions".into(), actions: Vec::new() });
                }
                active.set.min(lib.sets.len() - 1)
            }
        };
        lib.sets[set].actions.push(a);
        Ok(ActionRef { set, action: lib.sets[set].actions.len() - 1 })
    })?;
    s.v5.automate.active = at;
    s.v5.automate.cursor = StepPath(vec![0]);
    Ok(at)
}

fn read_key_and_color(p: &Params, a: &mut Action) -> Result<(), String> {
    if let Some(k) = p.str("functionKey")? {
        a.key = if matches!(k.trim(), "" | "none") { None } else { Some(FunctionKey::parse(k)?) };
    }
    if let Some(c) = p.str("color")? {
        a.color = color_index(c)?;
    }
    Ok(())
}

/// Removes a key from all other actions, because one key starts one action.
fn free_key(lib: &mut Library, key: Option<FunctionKey>, keep: Option<ActionRef>) -> Option<String> {
    let key = key?;
    let mut old = None;
    for (set, group) in lib.sets.iter_mut().enumerate() {
        for (action, a) in group.actions.iter_mut().enumerate() {
            if a.key == Some(key) && keep != Some(ActionRef { set, action }) {
                a.key = None;
                old = Some(a.name.clone());
            }
        }
    }
    old
}

fn new_action(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let default = format!("Action {}", s.v5.automate.library.len() + 1);
    let mut a = Action::new(check_name(text_param(p, "name")?.unwrap_or(&default))?, Vec::new());
    if let Some(steps) = p.array("steps")? {
        let parsed: Vec<Step> = steps.iter().map(Step::from_json).collect::<Result<_, _>>()?;
        a.steps = Arc::new(parsed);
    }
    read_key_and_color(p, &mut a)?;
    let set = text_param(p, "set")?.map(str::to_string);
    let key = a.key;
    let at = add_action(s, set.as_deref(), a)?;
    free_key(Arc::make_mut(&mut s.v5.automate.library), key, Some(at));
    Ok(action_info(s, at))
}

fn new_set(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let default = format!("Set {}", s.v5.automate.library.sets.len() + 1);
    let name = check_name(text_param(p, "name")?.unwrap_or(&default))?;
    let set = edit(s, |lib| {
        if lib.sets.iter().any(|x| x.name == name) {
            return Err(format!("The set \"{name}\" already exists"));
        }
        lib.sets.push(ActionSet { name: name.clone(), actions: Vec::new() });
        Ok(lib.sets.len() - 1)
    })?;
    s.v5.automate.active = ActionRef { set, action: 0 };
    Ok(json!({"ok": true, "name": name, "sets": set + 1}))
}

/// Keeps the active action after a change of the list.
fn clamp_active(s: &mut StudioSession, flat: usize) {
    let state = &mut s.v5.automate;
    if state.library.get(state.active).is_none() {
        let last = state.library.len().saturating_sub(1);
        state.active = state.library.from_flat(flat.min(last)).unwrap_or_default();
    }
    state.cursor = StepPath(vec![0]);
}

fn delete_action(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let at = target(s, p)?;
    let flat = s.v5.automate.active_flat();
    let removed_flat = s.v5.automate.library.flat_index(at);
    let name = edit(s, |lib| Ok(lib.sets[at.set].actions.remove(at.action).name))?;
    let next = if removed_flat < flat { flat - 1 } else { flat };
    let state = &mut s.v5.automate;
    state.active = state.library.from_flat(next).unwrap_or(ActionRef { set: usize::MAX, action: 0 });
    clamp_active(s, next);
    Ok(json!({"ok": true, "name": name, "count": s.v5.automate.library.len()}))
}

fn delete_set(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let set = target_set(s, p)?;
    let flat = s.v5.automate.active_flat();
    let removed = edit(s, |lib| Ok(lib.sets.remove(set)))?;
    s.v5.automate.active = ActionRef { set: usize::MAX, action: 0 };
    clamp_active(s, flat);
    let lib = &s.v5.automate.library;
    Ok(json!({"ok": true, "name": removed.name, "removedActions": removed.actions.len(), "sets": lib.sets.len(), "count": lib.len()}))
}

fn rename_action(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let at = target(s, p)?;
    let name = check_name(p.required_str("name")?)?;
    edit_action(s, at, |a| {
        a.name = name;
        Ok(())
    })?;
    Ok(action_info(s, at))
}

fn rename_set(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let set = target_set(s, p)?;
    let name = check_name(p.required_str("name")?)?;
    edit(s, |lib| {
        if lib.sets.iter().enumerate().any(|(i, x)| i != set && x.name == name) {
            return Err(format!("The set \"{name}\" already exists"));
        }
        lib.sets[set].name = name.clone();
        Ok(())
    })?;
    Ok(json!({"ok": true, "name": name, "set": set}))
}

fn duplicate_action(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let at = target(s, p)?;
    let new = edit(s, |lib| {
        let set = &mut lib.sets[at.set];
        let mut copy = set.actions[at.action].clone();
        copy.name = check_name(&format!("{} Copy", copy.name.chars().take(240).collect::<String>()))?;
        copy.key = None;
        // The first version put the copy at the end of the list, so the end of the set is right.
        set.actions.push(copy);
        Ok(ActionRef { set: at.set, action: set.actions.len() - 1 })
    })?;
    s.v5.automate.active = new;
    s.v5.automate.cursor = StepPath(vec![0]);
    Ok(action_info(s, new))
}

fn move_action(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let at = target(s, p)?;
    let to_set = match text_param(p, "toSet")? {
        Some(name) => s.v5.automate.library.find_set(name).ok_or_else(|| format!("There is no set \"{name}\""))?,
        None => at.set,
    };
    let position = p.u32("position", 0, 0..=MAX_ACTIONS as u32)? as usize;
    let new = edit(s, |lib| {
        let a = lib.sets[at.set].actions.remove(at.action);
        let list = &mut lib.sets[to_set].actions;
        let i = position.min(list.len());
        list.insert(i, a);
        Ok(ActionRef { set: to_set, action: i })
    })?;
    s.v5.automate.active = new;
    Ok(action_info(s, new))
}

fn select_action(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    if !has_target(p) && text_param(p, "set")?.is_some() {
        let set = target_set(s, p)?;
        s.v5.automate.active = ActionRef { set, action: 0 };
    } else {
        s.v5.automate.active = target(s, p)?;
    }
    let at = s.v5.automate.active;
    let steps = s.v5.automate.library.get(at).map(|a| a.steps.clone()).unwrap_or_default();
    s.v5.automate.cursor = match step_param(p, "step")? {
        Some(path) => {
            step_at(&steps, &path).ok_or_else(|| format!("The action has no step {}", path.label()))?;
            path
        }
        None => StepPath(vec![0]),
    };
    Ok(action_info(s, at))
}

fn set_options(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let at = target(s, p)?;
    let name = text_param(p, "name")?.map(check_name).transpose()?;
    let freed = edit(s, |lib| {
        let a = lib.get_mut(at).ok_or("The action does not exist")?;
        if let Some(n) = name {
            a.name = n;
        }
        read_key_and_color(p, a)?;
        let key = a.key;
        Ok(free_key(lib, key, Some(at)))
    })?;
    let mut out = action_info(s, at);
    if let Some(a) = s.v5.automate.library.get(at) {
        out["functionKey"] = json!(a.key.map(|k| k.to_string()));
        out["color"] = json!(COLORS[a.color as usize % COLORS.len()]);
    }
    if let Some(old) = freed {
        out["keyRemovedFrom"] = json!(old);
    }
    Ok(out)
}

fn undo_edit(s: &mut StudioSession) -> Result<Value, String> {
    let state = &mut s.v5.automate;
    let old = Arc::make_mut(&mut state.edits).pop().ok_or("There is no change in the actions to undo")?;
    let flat = state.active_flat();
    state.library = old;
    clamp_active(s, flat);
    Ok(json!({"ok": true, "count": s.v5.automate.library.len(), "changesLeft": s.v5.automate.edits.len()}))
}

// ---------------------------------------------------------------------------
// Steps
// ---------------------------------------------------------------------------

/// Inserts a step at `at`, or at the end. `wrap` moves this number of steps at the position
/// into the first list of the new step.
fn insert(s: &mut StudioSession, p: &Params, mut step: Step, wrap: usize) -> Result<Value, String> {
    if s.v5.automate.library.is_empty() && !has_target(p) {
        add_action(s, None, Action::new("Action 1", Vec::new()))?;
    }
    let at = target(s, p)?;
    let wanted = step_param(p, "at")?;
    step.enabled = p.bool("enabled", step.enabled)?;
    step.dialog = p.bool("dialog", step.dialog)?;
    let id = step.id().to_string();
    let path = edit_action(s, at, |a| {
        let path = wanted.unwrap_or_else(|| StepPath(vec![a.steps.len().saturating_sub(wrap)]));
        let (list, i) = list_at_mut(&mut a.steps, &path).ok_or_else(|| format!("The action has no step {}", path.label()))?;
        if wrap > 0 {
            if i + wrap > list.len() {
                return Err(format!("Only {} steps follow this position", list.len() - i));
            }
            let moved: Vec<Step> = list.drain(i..i + wrap).collect();
            let inner = step.branch_mut(0).ok_or("Only a condition or a loop can take steps")?;
            Arc::make_mut(inner).splice(0..0, moved);
        }
        list.insert(i, step);
        Ok(path)
    })?;
    let mut out = action_info(s, at);
    out["command"] = json!(id);
    out["step"] = path.to_json();
    Ok(out)
}

fn add_step(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let id = p.str_or("command", "image.autoTone")?.to_string();
    let empty = json!({});
    let params = p.get("params").unwrap_or(&empty);
    let step = Step::from_parts(&id, params)?;
    let mut out = insert(s, p, step, 0)?;
    out["available"] = json!(id.starts_with("actions.step.") || command_exists(&id));
    Ok(out)
}

fn insert_menu_item(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let id = p.required_str("command")?;
    let spec = crate::session::command_catalog().iter().find(|c| c.id == id).ok_or_else(|| format!("There is no command `{id}`"))?;
    let mut step = Step::command(id, json!({}));
    // A menu item has no parameters, so the player opens its dialog.
    step.dialog = spec.label.ends_with('…') || spec.label.ends_with("...") || !crate::studio5::params(id).is_empty();
    let mut out = insert(s, p, step, 0)?;
    out["label"] = json!(spec.label);
    Ok(out)
}

fn insert_stop(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let message = p.str_or("message", "Continue when you are ready.")?;
    let step = Step::from_parts(ID_STOP, &json!({"message": message, "allowContinue": p.bool("allowContinue", true)?}))?;
    insert(s, p, step, 0)
}

fn insert_path(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let i = p.u32("path", s.active_path_idx.min(9999) as u32, 0..=9999)? as usize;
    let path = s.paths.get(i).ok_or("The document has no active path")?;
    let nodes: Vec<[f32; 6]> = path.nodes.iter().map(|n| [n.x, n.y, n.in_dx, n.in_dy, n.out_dx, n.out_dy]).collect();
    let step = Step::from_parts(ID_PATH, &json!({"name": path.name, "closed": path.closed, "nodes": nodes}))?;
    insert(s, p, step, 0)
}

/// Reads a list of steps, or the name of an action to play.
fn branch(p: &Params, steps: &str, action: &str) -> Result<Vec<Value>, String> {
    let mut out: Vec<Value> = p.array(steps)?.map(|a| a.to_vec()).unwrap_or_default();
    if let Some(name) = text_param(p, action)? {
        out.push(json!({"id": ID_PLAY, "params": {"name": name}}));
    }
    Ok(out)
}

fn insert_condition(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let condition = match text_param(p, "condition")? {
        Some(c) => c.to_string(),
        None => {
            let test = p.str_or("test", "landscape")?;
            let (_, pattern) = TESTS.iter().find(|t| t.0 == test).ok_or_else(|| format!("`test` must be one of {}", TEST_NAMES.join(", ")))?;
            let value = match p.get("value") {
                None => String::new(),
                Some(Value::String(v)) => v.clone(),
                Some(v @ Value::Number(_)) => v.to_string(),
                Some(_) => return Err("`value` must be a text or a number".into()),
            };
            if pattern.contains('@') && value.trim().is_empty() {
                return Err(format!("The test `{test}` needs a `value`"));
            }
            if pattern.contains("'@'") {
                pattern.replace('@', &value.replace('\\', "\\\\").replace('\'', "\\'"))
            } else {
                if test != "custom" && value.trim().parse::<f64>().is_err() {
                    return Err("`value` must be a number".into());
                }
                pattern.replace('@', &value)
            }
        }
    };
    Expr::parse(&condition)?;
    let step = Step::from_parts(
        ID_IF,
        &json!({"condition": condition, "then": branch(p, "then", "thenAction")?, "else": branch(p, "else", "elseAction")?}),
    )?;
    let mut out = insert(s, p, step, p.u32("wrap", 0, 0..=MAX_STEPS as u32)? as usize)?;
    out["condition"] = json!(condition);
    Ok(out)
}

fn insert_loop(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let mut data = json!({"max": p.u32("max", 1000, 1..=MAX_LOOP)?, "steps": branch(p, "steps", "loopAction")?});
    if let Some(w) = text_param(p, "while")? {
        data["while"] = json!(w);
    }
    match p.get("count") {
        Some(Value::String(c)) if c.trim().is_empty() && data.get("while").is_some() => {}
        Some(c @ (Value::Number(_) | Value::String(_))) => data["count"] = c.clone(),
        Some(_) => return Err("`count` must be a number or an expression".into()),
        None if data.get("while").is_none() => data["count"] = json!(2),
        None => {}
    }
    let step = Step::from_parts(ID_LOOP, &data)?;
    insert(s, p, step, p.u32("wrap", 0, 0..=MAX_STEPS as u32)? as usize)
}

fn edit_step(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let (at, path) = target_step(s, p)?;
    let new_params = p.get("params").cloned();
    if new_params.as_ref().is_some_and(|v| !v.is_object()) {
        return Err("`params` must be an object".into());
    }
    let command = text_param(p, "command")?.map(str::to_string);
    let shown = edit_action(s, at, |a| {
        let (list, i) = list_at_mut(&mut a.steps, &path).ok_or("The step does not exist")?;
        let old = &list[i];
        let id = command.unwrap_or_else(|| old.id().to_string());
        let params = match new_params {
            None => old.params_json(),
            // A control step keeps the values that the caller does not name, for example its steps.
            Some(Value::Object(new)) if id == old.id() && id.starts_with("actions.step.") => {
                let mut all = old.params_json();
                for (k, v) in new {
                    all[k] = v;
                }
                all
            }
            Some(v) => v,
        };
        let mut step = Step::from_parts(&id, &params)?;
        step.enabled = p.bool("enabled", old.enabled)?;
        step.dialog = p.bool("dialog", old.dialog)?;
        let shown = step.to_json();
        list[i] = step;
        Ok(shown)
    })?;
    let mut out = action_info(s, at);
    out["step"] = path.to_json();
    out["value"] = shown;
    Ok(out)
}

fn delete_step(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let (at, path) = target_step(s, p)?;
    let removed = edit_action(s, at, |a| {
        let (list, i) = list_at_mut(&mut a.steps, &path).ok_or("The step does not exist")?;
        Ok(list.remove(i))
    })?;
    let steps = s.v5.automate.library.get(at).map(|a| a.steps.clone()).unwrap_or_default();
    if step_at(&steps, &s.v5.automate.cursor).is_none() {
        s.v5.automate.cursor = StepPath(vec![0]);
    }
    let mut out = action_info(s, at);
    out["removed"] = json!(removed.id());
    Ok(out)
}

fn duplicate_step(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let (at, path) = target_step(s, p)?;
    edit_action(s, at, |a| {
        let (list, i) = list_at_mut(&mut a.steps, &path).ok_or("The step does not exist")?;
        let copy = list[i].clone();
        list.insert(i + 1, copy);
        Ok(())
    })?;
    let mut new = path;
    if let Some(last) = new.0.last_mut() {
        *last += 1;
    }
    let mut out = action_info(s, at);
    out["step"] = new.to_json();
    Ok(out)
}

/// The address `to` after the removal of the step at `from`.
fn after_removal(from: &StepPath, to: &StepPath) -> Result<StepPath, String> {
    let level = from.0.len() - 1;
    let mut out = to.clone();
    if to.0.len() > level && to.0[..level] == from.0[..level] {
        if to.0[level] == from.0[level] && to.0.len() > from.0.len() {
            return Err("A step cannot move into itself".into());
        }
        if to.0[level] > from.0[level] {
            out.0[level] -= 1;
        }
    }
    Ok(out)
}

fn move_step(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let (at, from) = target_step(s, p)?;
    let to = match step_param(p, "to")? {
        Some(to) => to,
        None => {
            let mut to = from.clone();
            let last = to.0.last_mut().ok_or("The step does not exist")?;
            if p.bool("up", true)? {
                *last = last.checked_sub(1).ok_or("The step is already the first step")?;
            } else {
                // The position counts before the removal, so the next place is two steps away.
                *last += 2;
            }
            to
        }
    };
    let new = edit_action(s, at, |a| {
        let missing = || "There is no place for the step there".to_string();
        list_at(&a.steps, &to).ok_or_else(missing)?;
        let to = after_removal(&from, &to)?;
        let (list, i) = list_at_mut(&mut a.steps, &from).ok_or_else(missing)?;
        let step = list.remove(i);
        let (list, i) = list_at_mut(&mut a.steps, &to).ok_or_else(missing)?;
        list.insert(i, step);
        Ok(to)
    })?;
    let mut out = action_info(s, at);
    out["step"] = new.to_json();
    Ok(out)
}

fn toggle(s: &mut StudioSession, p: &Params, dialog: bool) -> Result<Value, String> {
    let (at, path) = target_step(s, p)?;
    let key = if dialog { "dialog" } else { "enabled" };
    let wanted = if p.has(key) { Some(p.bool(key, true)?) } else { None };
    let now = edit_action(s, at, |a| {
        let (list, i) = list_at_mut(&mut a.steps, &path).ok_or("The step does not exist")?;
        let flag = if dialog { &mut list[i].dialog } else { &mut list[i].enabled };
        *flag = wanted.unwrap_or(!*flag);
        Ok(*flag)
    })?;
    let mut out = action_info(s, at);
    out["step"] = path.to_json();
    out[key] = json!(now);
    Ok(out)
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

fn load_built_in(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let source = builtin::library();
    let wanted = p.str_or("set", "all")?;
    let sets: Vec<&ActionSet> = if wanted.eq_ignore_ascii_case("all") {
        source.sets.iter().collect()
    } else {
        let names: Vec<&str> = source.sets.iter().map(|s| s.name.as_str()).collect();
        vec![
            source
                .find_set(wanted)
                .map(|i| &source.sets[i])
                .ok_or_else(|| format!("There is no built-in set \"{wanted}\". The sets are {}", names.join(", ")))?,
        ]
    };
    let mut added = Vec::new();
    edit(s, |lib| {
        for set in sets {
            if lib.sets.iter().all(|x| x.name != set.name) {
                lib.sets.push(set.clone());
                added.push(set.name.clone());
            }
        }
        Ok(())
    })?;
    Ok(json!({"ok": true, "sets": added, "count": s.v5.automate.library.len()}))
}

/// The name of a file without folder and extension.
pub fn file_stem(path: &Path) -> String {
    path.file_stem().and_then(|n| n.to_str()).unwrap_or("Actions").to_string()
}

/// Reads actions from a file. The first bytes give the format.
pub fn read_file(s: &StudioSession, path: &Path) -> Result<(Library, Vec<String>), String> {
    let bytes = s.io.read(path)?;
    if super::atn::is_atn(&bytes) {
        let (lib, notes) = super::atn::read(&bytes)?;
        return Ok((lib, notes));
    }
    let v: Value = serde_json::from_slice(&bytes).map_err(|e| format!("The file {} is not an ATN file and not JSON: {e}", path.display()))?;
    Ok((library_from_json(&v, &file_stem(path))?, Vec::new()))
}

fn load(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let path = p.required_str("path")?.to_string();
    let replace = p.bool("replace", false)?;
    let (new, notes) = read_file(s, Path::new(&path))?;
    let (sets, actions) = (new.sets.len(), new.len());
    let first = edit(s, |lib| {
        if replace {
            lib.sets.clear();
        }
        let first = lib.sets.len();
        for mut set in new.sets {
            // Two sets with one name are hard to tell apart, so the new one gets a number.
            let base = set.name.clone();
            let mut n = 2;
            while lib.sets.iter().any(|x| x.name == set.name) {
                set.name = format!("{base} {n}");
                n += 1;
            }
            lib.sets.push(set);
        }
        Ok(first)
    })?;
    s.v5.automate.active = ActionRef { set: first, action: 0 };
    s.v5.automate.cursor = StepPath(vec![0]);
    Ok(json!({"ok": true, "path": path, "sets": sets, "actions": actions, "count": s.v5.automate.library.len(), "notes": notes}))
}

fn save(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let format = p.str_or("format", "json")?;
    if !matches!(format, "json" | "atn") {
        return Err("`format` must be json or atn".into());
    }
    let path = s.output_path(p.0, if format == "atn" { "actions.atn" } else { "actions.json" });
    let atn = path.extension().and_then(|e| e.to_str()).map_or(format == "atn", |e| e.eq_ignore_ascii_case("atn"));
    let mut notes = Vec::new();
    let (bytes, count) = if atn || text_param(p, "set")?.is_some() {
        let set = &s.v5.automate.library.sets[target_set(s, p)?];
        if atn {
            let (bytes, n) = super::atn::write(set)?;
            notes = n;
            (bytes, set.actions.len())
        } else {
            let one = Library { sets: vec![set.clone()] };
            (serde_json::to_vec_pretty(&library_to_array(&one)).map_err(|e| e.to_string())?, set.actions.len())
        }
    } else {
        let lib = &s.v5.automate.library;
        (serde_json::to_vec_pretty(&library_to_array(lib)).map_err(|e| e.to_string())?, lib.len())
    };
    let written = s.io.write(&path, &bytes)?;
    Ok(json!({"ok": true, "path": written.display().to_string(), "bytes": bytes.len(), "actions": count, "notes": notes}))
}

fn export_json(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let path = s.output_path(p.0, "rattlecraft_actions.json");
    let lib = &s.v5.automate.library;
    let bytes = serde_json::to_vec_pretty(&library_to_array(lib)).map_err(|e| e.to_string())?;
    let written = s.io.write(&path, &bytes)?;
    Ok(json!({"ok": true, "path": written.display().to_string(), "bytes": bytes.len(), "actions": lib.len()}))
}

fn import_json(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let path = s.output_path(p.0, "rattlecraft_actions.json");
    let (new, notes) = read_file(s, &path)?;
    let count = new.len();
    // The first version kept the old list when the file was empty.
    if count > 0 {
        edit(s, |lib| {
            *lib = new;
            Ok(())
        })?;
        s.v5.automate.active = s.v5.automate.library.from_flat(0).unwrap_or_default();
        s.v5.automate.cursor = StepPath(vec![0]);
    }
    Ok(json!({"ok": true, "path": path.display().to_string(), "actions": count, "notes": notes}))
}

// ---------------------------------------------------------------------------
// Information
// ---------------------------------------------------------------------------

fn list_json(lib: &Library, steps: bool, built_in: bool) -> Vec<Value> {
    lib.iter()
        .map(|(at, set, a)| {
            let mut v = json!({
                "set": set.name,
                "name": a.name,
                "steps": count_steps(&a.steps),
                "functionKey": a.key.map(|k| k.to_string()),
                "color": COLORS[a.color as usize % COLORS.len()],
            });
            if !built_in {
                v["index"] = json!(lib.flat_index(at));
            }
            if steps {
                v["rows"] = rows(&a.steps)
                    .iter()
                    .map(|r| json!({"step": r.path.to_json(), "depth": r.depth, "id": r.id, "label": r.label, "enabled": r.enabled, "dialog": r.dialog, "else": r.in_else}))
                    .collect();
                v["data"] = steps_json(&a.steps);
            }
            v
        })
        .collect()
}

fn list(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let steps = p.bool("steps", false)?;
    let state = &s.v5.automate;
    let mut out = json!({
        "ok": true,
        "actions": list_json(&state.library, steps, false),
        "sets": state.library.sets.iter().map(|x| json!({"name": x.name, "actions": x.actions.len()})).collect::<Vec<_>>(),
        "active": state.active_flat(),
        "recording": s.recording,
        "speed": state.speed.name(),
        "delayMs": state.speed.delay_ms(),
    });
    if p.bool("builtIn", true)? {
        out["builtIn"] = json!(list_json(builtin::library(), steps, true));
    }
    if let Some(pb) = &state.paused {
        out["paused"] = json!({"action": pb.action, "set": pb.set, "next": pb.next_path().map(|p| p.to_json())});
    }
    Ok(out)
}

/// Without an expression, the result is a list of all names with their values and all functions.
fn evaluate(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let scope = SessionScope::new(s);
    if let Some(e) = text_param(p, "expression")? {
        let v = Expr::parse(e)?.eval(&scope)?;
        return Ok(json!({"ok": true, "value": v.to_json(), "text": v.show()}));
    }
    let names: Vec<Value> = NAMES
        .iter()
        .map(|(n, help)| {
            let value = Expr::parse(n).and_then(|e| e.eval(&scope)).map(|v| v.to_json()).unwrap_or(Value::Null);
            json!({"name": n, "help": help, "value": value})
        })
        .collect();
    let functions: Vec<Value> = FUNCTIONS.iter().map(|(n, help)| json!({"name": n, "help": help})).collect();
    Ok(json!({"ok": true, "names": names, "functions": functions}))
}

fn set_colors(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let foreground = p.color("foreground", s.foreground)?;
    let background = p.color("background", s.background)?;
    s.foreground = foreground;
    s.background = background;
    let hex = |c: crate::rt_core::color::Rgba8| format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b);
    Ok(json!({"ok": true, "foreground": hex(foreground), "background": hex(background)}))
}
