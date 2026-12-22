//! The Actions panel: sets, actions and steps in one tree, the recorder and the player.
//!
//! The engine area `automate` has the list. The panel shows it and sends commands. The panel remembers only what is open,
//! what kind of line is selected, and why an action waits or stopped.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use rune::time::Instant;

use rattlecraft_engine::session::{StudioSession, command_catalog};
use rattlecraft_engine::studio5;
use rattlecraft_engine::studio5::automate::actions::Speed;
use rattlecraft_engine::studio5::automate::model::{Action, ActionRef, ActionSet, COLORS, Library, Step, StepPath, rows, step_at};
use rattlecraft_engine::studio5::params::{ParamKind, ParamSpec, Unit};
use rune::{Color, Drag, El, Phase, TextEdit, Tx, col, el, icon, row, text};
use serde_json::{Map, Value, json};

use super::W;
use crate::app::AppState;
use crate::dialogs::batch::{Files, Run};
use crate::dialogs::{Dialog, Place};
use crate::ui::kit::alpha;
use crate::ui::tokens::*;
use crate::ui::{Button, Edit, Look, Num, Ui, icons, measure};
use crate::widgets::{adjust, params};

const LINE_H: f32 = 32.0;
/// A longer action shows only its first steps, because each line is an element of the window.
const MAX_LINES: usize = 400;
const MENU: &str = "actions-menu";

/// The kind of the selected line. The engine knows the active action and step, but not that a set is selected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    Set,
    #[default]
    Action,
    Step,
}

#[derive(Default)]
pub struct State {
    /// Names of closed sets, and the set and name of open actions. A name stays correct when the order changes.
    closed: HashSet<String>,
    open: HashSet<(String, String)>,
    level: Level,
    drag: Option<LineDrag>,
    last_press: Option<(Node, Instant)>,
    pause: Option<Pause>,
    problem: Option<Problem>,
    /// The texts of the open window. They are here because a text field needs a place that always exists.
    fields: Vec<TextEdit>,
    /// The folder, the name and the format in the windows that write many files.
    pub files: Files,
    /// The batch that runs beside the window, or its result while nobody saw it.
    pub batch: Option<Rc<Run>>,
}

/// An action that waits for the person.
#[derive(Clone, Debug, PartialEq)]
pub struct Pause {
    pub reason: Reason,
    pub action: String,
    /// The number of the step, for example "4.2".
    pub step: String,
    pub command: String,
    pub message: String,
    pub allow_continue: bool,
    params: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// A message of the action.
    Message,
    /// The step wants its values.
    Values,
    /// The action runs step by step.
    Step,
}

/// A step that failed. The action stopped there.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub action: String,
    pub path: Option<StepPath>,
    /// "Step 2, Gaussian Blur".
    pub title: String,
    pub reason: String,
    /// Steps before the error changed the picture. One undo step removes the change.
    pub ran: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Node {
    Set(usize),
    Action(ActionRef),
    Step(ActionRef, StepPath),
    /// "120 more steps".
    Rest(ActionRef),
}

struct Line {
    node: Node,
    depth: usize,
    /// None for a line without an arrow.
    open: Option<bool>,
    label: String,
    /// Values of a step, the number of actions of a set, or the function key of an action.
    detail: String,
    color: u8,
    enabled: bool,
    /// None if the step can never ask for values.
    dialog: Option<bool>,
    in_else: bool,
}

struct LineDrag {
    node: Node,
    start: [f32; 2],
    /// The place between two lines, and true if the step goes to the deeper list there.
    over: Option<(usize, bool)>,
}

// ---- Data ----

/// The list of the engine. The engine makes it at the first command of the area. Before that, the simple list of the
/// session is the source.
pub fn library(s: &StudioSession) -> Arc<Library> {
    let lib = &s.v5.automate.library;
    if !lib.sets.is_empty() || s.action_sets.is_empty() {
        return lib.clone();
    }
    let action = |a: &rattlecraft_engine::session::NamedAction| {
        let step = |r: &rattlecraft_engine::session::RecordedAction| {
            let mut step = Step::from_parts(&r.id, &r.params).unwrap_or_else(|_| Step::command(r.id.clone(), r.params.clone()));
            step.enabled = r.enabled;
            step
        };
        Action::new(a.name.clone(), a.steps.iter().map(step).collect())
    };
    Arc::new(Library { sets: vec![ActionSet { name: "Default Actions".into(), actions: s.action_sets.iter().map(action).collect() }] })
}

/// Gives a document the actions, the grid settings and the guide presets of another one. Each document has its own
/// session, but these things belong to the person.
/// Call this when a document opens or becomes active.
pub fn carry_over(from: &StudioSession, to: &mut StudioSession) {
    to.v5.automate.library = from.v5.automate.library.clone();
    to.v5.automate.active = from.v5.automate.active;
    to.v5.automate.cursor = from.v5.automate.cursor.clone();
    to.v5.automate.speed = from.v5.automate.speed;
    to.action_sets = from.action_sets.clone();
    to.active_action_idx = from.active_action_idx;
    to.v5.layout.copy_application(&from.v5.layout);
}

fn command_label(id: &str) -> String {
    command_catalog().iter().find(|c| c.id == id).map_or_else(|| id.to_string(), |c| plain_label(c.label))
}

fn plain_label(label: &str) -> String {
    label.trim_end_matches('…').trim_end_matches("...").to_string()
}

/// "pauseSeconds" and "in_black" become "Pause seconds" and "In black".
fn words(key: &str) -> String {
    let mut out = String::new();
    for c in key.chars() {
        if c == '_' || c == '-' {
            out.push(' ');
        } else if c.is_uppercase() && !out.is_empty() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else if out.is_empty() {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The most important values of a step in one short text.
fn values_text(params: &Value) -> String {
    let Some(map) = params.as_object() else { return String::new() };
    let show = |v: &Value| match v {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.is_empty() && s.len() < 40 => Some(s.clone()),
        _ => None,
    };
    map.iter().filter_map(|(k, v)| Some(format!("{} {}", words(k).to_lowercase(), show(v)?))).take(3).collect::<Vec<_>>().join(", ")
}

/// True if the player can ask for values at this step.
fn can_ask(id: &str) -> bool {
    !id.starts_with("actions.") || id == "actions.setColors"
}

fn lines(s: &AppState) -> Vec<Line> {
    let lib = library(s.session());
    let p = &s.panels.actions;
    let mut out = Vec::new();
    let base = |node, depth, open, label: &str| Line {
        node,
        depth,
        open,
        label: label.to_string(),
        detail: String::new(),
        color: 0,
        enabled: true,
        dialog: None,
        in_else: false,
    };
    for (si, set) in lib.sets.iter().enumerate() {
        let open = !p.closed.contains(&set.name);
        out.push(Line { detail: set.actions.len().to_string(), ..base(Node::Set(si), 0, Some(open), &set.name) });
        if !open {
            continue;
        }
        for (ai, a) in set.actions.iter().enumerate() {
            let at = ActionRef { set: si, action: ai };
            let open = p.open.contains(&(set.name.clone(), a.name.clone()));
            out.push(Line {
                detail: a.key.map(|k| k.to_string()).unwrap_or_default(),
                color: a.color,
                ..base(Node::Action(at), 1, Some(open), &a.name)
            });
            if !open {
                continue;
            }
            let steps = rows(&a.steps);
            let hidden = steps.len().saturating_sub(MAX_LINES);
            for r in steps.into_iter().take(MAX_LINES) {
                let detail = step_at(&a.steps, &r.path).filter(|_| can_ask(&r.id)).map(|s| values_text(&s.params_json())).unwrap_or_default();
                out.push(Line {
                    detail,
                    enabled: r.enabled,
                    dialog: can_ask(&r.id).then_some(r.dialog),
                    in_else: r.in_else,
                    ..base(Node::Step(at, r.path), 2 + r.depth, None, &r.label)
                });
            }
            if hidden > 0 {
                out.push(base(Node::Rest(at), 2, None, &format!("{hidden} more steps")));
            }
        }
    }
    out
}

/// The action that a person selected, with its position in the list of all actions.
fn active(s: &AppState) -> Option<(ActionRef, usize)> {
    let lib = library(s.session());
    let auto = &s.session().v5.automate;
    let at = if auto.library.sets.is_empty() { lib.from_flat(s.session().active_action_idx)? } else { auto.active };
    lib.get(at).map(|_| (at, lib.flat_index(at)))
}

/// The position of the active action in the list of all actions.
pub fn active_index(s: &AppState) -> Option<usize> {
    active(s).map(|(_, flat)| flat)
}

/// Set and name of all actions, in the order of [`active_index`].
pub fn names(s: &AppState) -> Vec<(String, String)> {
    library(s.session()).sets.iter().flat_map(|set| set.actions.iter().map(|a| (set.name.clone(), a.name.clone()))).collect()
}

fn active_set(s: &AppState) -> Option<String> {
    let lib = library(s.session());
    lib.sets.get(s.session().v5.automate.active.set).or(lib.sets.first()).map(|x| x.name.clone())
}

fn is_selected(s: &AppState, node: &Node) -> bool {
    let auto = &s.session().v5.automate;
    match (s.panels.actions.level, node) {
        (Level::Set, Node::Set(i)) => *i == auto.active.set,
        (Level::Action, Node::Action(at)) => active(s).is_some_and(|(a, _)| a == *at),
        (Level::Step, Node::Step(at, path)) => *at == auto.active && *path == auto.cursor,
        _ => false,
    }
}

// ---- Commands ----

/// A command that changes only a list of the engine. The canvas does not need a new picture.
pub fn change(st: &mut AppState, id: &str, params: Value) -> Option<Value> {
    match st.session_mut().dispatch(id, &params) {
        Ok(v) => Some(v),
        Err(e) => {
            st.error(e);
            None
        }
    }
}

fn select(st: &mut AppState, node: &Node) {
    let lib = library(st.session());
    let (level, params) = match node {
        Node::Set(i) => (Level::Set, json!({"set": lib.sets.get(*i).map(|x| x.name.clone())})),
        Node::Action(at) | Node::Rest(at) => (Level::Action, json!({"index": lib.flat_index(*at)})),
        Node::Step(at, path) => (Level::Step, json!({"index": lib.flat_index(*at), "step": path.to_json()})),
    };
    if change(st, "actions.select", params).is_some() {
        st.panels.actions.level = level;
    }
}

fn toggle_open(st: &mut AppState, node: &Node) {
    let lib = library(st.session());
    let p = &mut st.panels.actions;
    match node {
        Node::Set(i) => {
            if let Some(set) = lib.sets.get(*i)
                && !p.closed.remove(&set.name)
            {
                p.closed.insert(set.name.clone());
            }
        }
        Node::Action(at) => {
            if let Some(key) = open_key(&lib, *at)
                && !p.open.remove(&key)
            {
                p.open.insert(key);
            }
        }
        _ => {}
    }
}

fn open_key(lib: &Library, at: ActionRef) -> Option<(String, String)> {
    Some((lib.sets.get(at.set)?.name.clone(), lib.get(at)?.name.clone()))
}

/// Opens the line of the active action, so that its steps are visible.
fn show_active(st: &mut AppState) {
    let lib = library(st.session());
    if let Some(key) = active(st).and_then(|(at, _)| open_key(&lib, at)) {
        st.panels.actions.closed.remove(&key.0);
        st.panels.actions.open.insert(key);
    }
}

/// The place for a new step: below the selected step, or the end of the action.
fn insert_at(s: &AppState) -> Option<Value> {
    if s.panels.actions.level != Level::Step {
        return None;
    }
    let mut path = s.session().v5.automate.cursor.clone();
    *path.0.last_mut()? += 1;
    Some(path.to_json())
}

fn new_action(st: &mut AppState) {
    let params = active_set(st).map_or(json!({}), |set| json!({"set": set}));
    if change(st, "actions.new", params).is_some() {
        st.panels.actions.level = Level::Action;
        show_active(st);
        rename(st);
    }
}

fn new_set(st: &mut AppState) {
    if change(st, "actions.newSet", json!({})).is_some() {
        st.panels.actions.level = Level::Set;
        rename(st);
    }
}

/// Turns the name of the selected set or action into a text field.
fn rename(st: &mut AppState) {
    let lib = library(st.session());
    if st.panels.actions.level == Level::Set {
        let i = st.session().v5.automate.active.set;
        let Some(old) = lib.sets.get(i).map(|x| x.name.clone()) else { return };
        st.begin_typing(&node_key(&Node::Set(i)), &old.clone(), move |st, name| {
            if name.trim() != old && change(st, "actions.renameSet", json!({"set": old, "name": name})).is_some() {
                let p = &mut st.panels.actions;
                if p.closed.remove(&old) {
                    p.closed.insert(name.trim().to_string());
                }
                let moved: Vec<_> = p.open.iter().filter(|k| k.0 == old).cloned().collect();
                for (set, action) in moved {
                    p.open.remove(&(set, action.clone()));
                    p.open.insert((name.trim().to_string(), action));
                }
            }
        });
        return;
    }
    let Some((at, flat)) = active(st) else { return };
    let Some((set, old)) = open_key(&lib, at) else { return };
    st.begin_typing(&node_key(&Node::Action(at)), &old.clone(), move |st, name| {
        if name.trim() != old && change(st, "actions.rename", json!({"index": flat, "name": name})).is_some() {
            let p = &mut st.panels.actions;
            if p.open.remove(&(set.clone(), old.clone())) {
                p.open.insert((set.clone(), name.trim().to_string()));
            }
        }
    });
}

fn delete(st: &mut AppState) {
    let Some(what) = (match st.panels.actions.level {
        Level::Set => {
            let set = active_set(st);
            set.and_then(|set| change(st, "actions.deleteSet", json!({"set": set})))
        }
        Level::Action => active(st).and_then(|(_, flat)| change(st, "actions.delete", json!({"index": flat}))),
        Level::Step => {
            let step = st.session().v5.automate.cursor.to_json();
            active(st).and_then(|(_, flat)| change(st, "actions.deleteStep", json!({"index": flat, "step": step})))
        }
    }) else {
        return;
    };
    st.panels.actions.level = Level::Action;
    st.panels.actions.problem = None;
    if let Some(name) = what["name"].as_str().filter(|_| what.get("removed").is_none()) {
        st.info(format!("“{name}” is deleted. “Undo change” in the panel menu brings it back."));
    }
}

/// Starts or stops the recorder. New steps go below the selected step, or to the end of the action.
pub fn toggle_recording(st: &mut AppState) {
    if st.session().recording {
        change(st, "actions.stopRecording", json!({}));
        return;
    }
    if active(st).is_none() && change(st, "actions.new", active_set(st).map_or(json!({}), |set| json!({"set": set}))).is_none() {
        return;
    }
    let mut params = json!({});
    if let Some(at) = insert_at(st) {
        params["at"] = at;
    }
    if change(st, "actions.record", params).is_some() {
        st.panels.actions.level = Level::Action;
        st.panels.actions.problem = None;
        show_active(st);
    }
}

/// Plays the selected action. A selected step is the first step that runs.
pub fn play(st: &mut AppState) {
    let Some((_, flat)) = active(st) else { return };
    let mut params = json!({"index": flat, "onError": "stop"});
    if st.panels.actions.level == Level::Step {
        params["from"] = st.session().v5.automate.cursor.to_json();
    }
    st.commit_typing();
    let result = st.apply("actions.play", &params);
    after_play(st, result);
}

fn resume(st: &mut AppState, params: Value) {
    let result = st.apply("actions.resume", &params);
    after_play(st, result);
}

fn stop(st: &mut AppState) {
    if st.session().recording {
        change(st, "actions.stopRecording", json!({}));
    }
    change(st, "actions.stopPlayback", json!({}));
    st.panels.actions.pause = None;
}

/// Shows why an action waits or stopped.
fn after_play(st: &mut AppState, result: Option<Value>) {
    st.panels.actions.pause = None;
    st.panels.actions.problem = None;
    let Some(v) = result else { return };
    let text = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().to_string();
    if let Some(e) = v.get("error") {
        st.panels.actions.problem = Some(Problem {
            action: text(e, "action"),
            path: StepPath::parse(&e["path"]).ok(),
            title: format!("Step {}, {}", text(e, "step"), command_label(&text(e, "id"))),
            // The parameter is for scripts. The person can only save the document.
            reason: text(e, "message").replace(", or use `replaceChanged`", ""),
            ran: v["stepsRan"].as_u64().unwrap_or(0) > 0,
        });
        show_active(st);
        return;
    }
    if let Some(p) = v.get("paused") {
        let reason = match p["reason"].as_str() {
            Some("stop") => Reason::Message,
            Some("dialog") => Reason::Values,
            _ => Reason::Step,
        };
        st.panels.actions.pause = Some(Pause {
            reason,
            action: text(p, "action"),
            step: text(p, "step"),
            command: text(p, "id"),
            message: text(p, "message"),
            allow_continue: p["allowContinue"].as_bool().unwrap_or(true),
            params: p["params"].clone(),
        });
        // The message is in the panel, so the panel must be visible.
        st.show_panel(super::Panel::Actions);
        if reason == Reason::Values {
            ask_values(st);
        }
        return;
    }
    let skipped = v["skipped"].as_array().map_or(0, Vec::len);
    if skipped > 0 {
        let first = &v["skipped"][0];
        let more = if skipped > 1 { format!(" {} more steps did not run.", skipped - 1) } else { String::new() };
        st.info(format!("Step {} did not run. {}.{more}", text(first, "step"), text(first, "message").trim_end_matches('.')));
    }
}

/// Opens the window for a step that waits for its values.
fn ask_values(st: &mut AppState) {
    let Some(p) = st.panels.actions.pause.clone().filter(|p| p.reason == Reason::Values) else { return };
    if StepWindow::open(st, command_label(&p.command), "actions.resume", json!({}), &p.command, &p.params) {
        return;
    }
    let fields = fields_of(&p.command, &p.params);
    if fields.is_empty() {
        resume(st, json!({}));
        return;
    }
    Form { title: command_label(&p.command), confirm: "Run step", command: "actions.resume", fixed: json!({"params": p.params}), inside: Some("params"), fields, note: None, problem: None }.open(st);
}

/// Opens the window with the values of the selected step.
fn edit_step(st: &mut AppState) {
    let lib = library(st.session());
    let Some((at, flat)) = active(st) else { return };
    let path = st.session().v5.automate.cursor.clone();
    let Some(step) = lib.get(at).and_then(|a| step_at(&a.steps, &path)) else { return };
    let mut params = step.params_json();
    let fixed = json!({"index": flat, "step": path.to_json(), "params": params});
    let title = format!("Step {}, {}", path.label(), step.label());
    let title = measure::fit(&title, 320.0, 13.0, 600.0);
    if StepWindow::open(st, title.clone(), "actions.editStep", fixed.clone(), step.id(), &params) {
        return;
    }
    if let Some(map) = params.as_object_mut() {
        // The lists of a condition or a loop are lines of the tree.
        map.retain(|_, v| !v.is_array());
    }
    let fields = fields_of(step.id(), &params);
    if fields.is_empty() {
        st.info(format!("“{}” has no values to change.", step.label()));
        return;
    }
    Form { title, confirm: "Save", command: "actions.editStep", fixed, inside: Some("params"), fields, note: None, problem: None }.open(st);
}

fn toggle_step(st: &mut AppState, at: ActionRef, path: &StepPath, id: &str) {
    let flat = library(st.session()).flat_index(at);
    change(st, id, json!({"index": flat, "step": path.to_json()}));
}

// ---- Reorder ----

/// The command that moves a line to the place before the line `gap`. None if the place is not possible or not new.
fn drop_command(list: &[Line], lib: &Library, from: &Node, gap: usize, deep: bool) -> Option<(&'static str, Value)> {
    let above = list[..gap.min(list.len())].iter();
    match from {
        Node::Action(at) => {
            let set = above.clone().rev().find_map(|l| match &l.node {
                Node::Set(s) => Some(*s),
                Node::Action(a) | Node::Step(a, _) | Node::Rest(a) => Some(a.set),
            });
            let set = set.unwrap_or(0);
            // The lines of a closed set are not in the list. An action that goes there becomes its last action.
            let closed = list.iter().any(|l| l.node == Node::Set(set) && l.open == Some(false));
            let mut position = if closed { lib.sets.get(set)?.actions.len() } else { above.filter(|l| matches!(&l.node, Node::Action(a) if a.set == set)).count() };
            if set == at.set {
                // The engine counts the position after it removed the action.
                position -= (position > at.action) as usize;
                if position == at.action {
                    return None;
                }
            }
            Some(("actions.move", json!({"index": lib.flat_index(*at), "toSet": lib.sets.get(set)?.name, "position": position})))
        }
        Node::Step(at, path) => {
            let step = |l: Option<&Line>| match l.map(|l| &l.node) {
                Some(Node::Step(a, p)) if a == at => Some(p.clone()),
                _ => None,
            };
            let before = gap.checked_sub(1).and_then(|i| step(list.get(i)));
            let next = step(list.get(gap));
            let after = |p: &StepPath| {
                let mut p = p.clone();
                if let Some(last) = p.0.last_mut() {
                    *last += 1;
                }
                p
            };
            // Below the last step of a condition or a loop there are two places: in the list, and after it.
            let to = match (&before, next) {
                (Some(b), Some(n)) if deep && b.0.len() > n.0.len() => after(b),
                (_, Some(n)) => n,
                (Some(b), None) if deep || b.0.len() == 1 => after(b),
                (Some(b), None) => StepPath(vec![b.0[0] + 1]),
                (None, None) => return None,
            };
            if to == *path || to == after(path) || to.0.starts_with(&path.0) {
                return None;
            }
            Some(("actions.moveStep", json!({"index": lib.flat_index(*at), "step": path.to_json(), "to": to.to_json()})))
        }
        _ => None,
    }
}

fn drop_line(st: &mut AppState, from: &Node, gap: usize, deep: bool) {
    let lib = library(st.session());
    let Some((id, params)) = drop_command(&lines(st), &lib, from, gap, deep) else { return };
    let open = match from {
        Node::Action(at) => open_key(&lib, *at).filter(|k| st.panels.actions.open.contains(k)),
        _ => None,
    };
    let Some(v) = change(st, id, params) else { return };
    if let Some(step) = v.get("step") {
        let step = step.clone();
        change(st, "actions.select", json!({"index": v["index"], "step": step}));
        st.panels.actions.level = Level::Step;
    } else {
        st.panels.actions.level = Level::Action;
        // The key of an open action has the name of its set.
        if open.is_some_and(|k| st.panels.actions.open.remove(&k)) {
            show_active(st);
        }
    }
}

fn line_drag(st: &mut AppState, node: &Node, i: usize, count: usize, d: &Drag) {
    match d.phase {
        Phase::Down => {
            st.commit_typing();
            st.panels.actions.drag = Some(LineDrag { node: node.clone(), start: [d.x, d.y], over: None });
        }
        Phase::Move => {
            let movable = matches!(node, Node::Action(_) | Node::Step(..));
            if let Some(drag) = st.panels.actions.drag.as_mut().filter(|_| movable)
                && (drag.over.is_some() || (d.y - drag.start[1]).abs() >= 5.0)
            {
                let gap = (i as f32 + d.y / LINE_H).round().clamp(0.0, count as f32) as usize;
                drag.over = Some((gap, d.x >= indent(3)));
            }
        }
        Phase::Up => {
            let Some(drag) = st.panels.actions.drag.take() else { return };
            if d.cancelled() {
                return;
            }
            match drag.over {
                Some((gap, deep)) => drop_line(st, &drag.node, gap, deep),
                None => press(st, node),
            }
        }
    }
}

/// One press selects. A second press changes the name of a set or an action, or opens the values of a step.
fn press(st: &mut AppState, node: &Node) {
    let double = st.panels.actions.last_press.take().is_some_and(|(n, t)| n == *node && t.elapsed().as_millis() < 400);
    select(st, node);
    if !double {
        st.panels.actions.last_press = Some((node.clone(), Instant::now()));
    } else if matches!(node, Node::Step(..)) {
        edit_step(st);
    } else {
        rename(st);
    }
}

// ---- View: tree ----

fn indent(depth: usize) -> f32 {
    [0.0, 14.0, 34.0].get(depth).copied().unwrap_or(34.0 + (depth.min(8) as f32 - 2.0) * 14.0)
}

fn node_key(n: &Node) -> String {
    match n {
        Node::Set(s) => format!("act-{s}"),
        Node::Action(a) => format!("act-{}-{}", a.set, a.action),
        Node::Step(a, p) => format!("act-{}-{}-{p}", a.set, a.action),
        Node::Rest(a) => format!("act-{}-{}-rest", a.set, a.action),
    }
}

/// The colors of the buttons in the engine list. They are data of the action, not colors of the interface.
fn action_color(i: u8) -> Color {
    match COLORS.get(i as usize).copied() {
        Some("red") => hex(0xd9605a),
        Some("orange") => hex(0xdc8a45),
        Some("yellow") => hex(0xcfae3c),
        Some("green") => hex(0x5fa974),
        Some("blue") => hex(0x5b8def),
        Some("violet") => hex(0x9a78d8),
        _ => hex(0x949494),
    }
}

fn line_view(ui: &Ui, l: &Line, i: usize, count: usize) -> El {
    let t = ui.t;
    let key = node_key(&l.node);
    let selected = is_selected(ui.s, &l.node);
    let failed = match (&ui.s.panels.actions.problem, &l.node) {
        (Some(p), Node::Step(at, path)) => p.path.as_ref() == Some(path) && library(ui.s.session()).get(*at).is_some_and(|a| a.name == p.action),
        _ => false,
    };
    let x = indent(l.depth);
    let mut room = W - x - 8.0;
    let mut out = row().w(W).h(LINE_H).items_center().child(el().w(x + 4.0).h(1.0));

    if let Some(open) = l.open {
        let node = l.node.clone();
        out = out.child(
            row()
                .key(format!("{key}-arrow"))
                .role("button")
                .help(if open { "Close" } else { "Open" })
                .size(20.0, LINE_H)
                .center()
                .hit()
                .on_press(move |st: &mut AppState| toggle_open(st, &node))
                .child(icon(if open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 14.0).color(t.text3)),
        );
        room -= 20.0;
    }
    if matches!(l.node, Node::Set(_)) {
        out = out.child(ui.icon(&icons::FOLDER, 14.0, t.text2)).child(el().w(6.0).h(1.0));
        room -= 20.0;
    }
    if let Node::Step(at, path) = &l.node {
        let (at, path) = (*at, path.clone());
        let mark = row().size(14.0, 14.0).radius(4.0).center().fill(t.control).border(1.0, t.line_strong);
        let mark = if l.enabled { mark.child(ui.icon(&icons::CHECK, 11.0, t.text)) } else { mark };
        out = out.child(
            row()
                .key(format!("{key}-on"))
                .role("checkbox")
                .help(if l.enabled { "Switch this step off" } else { "Switch this step on" })
                .size(22.0, LINE_H)
                .center()
                .hit()
                .on_press(move |st: &mut AppState| toggle_step(st, at, &path, "actions.toggleStep"))
                .child(mark),
        );
        room -= 22.0;
    }
    if l.dialog.is_some() {
        room -= 24.0;
    }
    if failed {
        room -= 18.0;
    }

    if ui.is_typing(&key) {
        return out.child(ui.input(&format!("{key}-name"), &ui.s.controls.typing_edit.0, "Name", room, |st| &mut st.controls.typing_edit.0));
    }

    let color = if failed {
        t.danger
    } else if !l.enabled || matches!(l.node, Node::Rest(_)) {
        t.text3
    } else if matches!(l.node, Node::Step(..)) && !selected {
        t.text2
    } else {
        t.text
    };
    let (style, weight) = if matches!(l.node, Node::Set(_)) { (TY_MED, 500.0) } else { (TY, 450.0) };
    let label = if l.in_else { format!("Else: {}", l.label) } else { l.label.clone() };
    let right = matches!(l.node, Node::Set(_) | Node::Action(_));
    let dot = if l.color != 0 { 14.0 } else { 0.0 };
    let detail_w = if right { measure::small(&l.detail).ceil() + dot } else { 0.0 };
    let label_text = measure::fit(&label, room - detail_w - 10.0, 12.0, weight);
    let label_w = measure::width(&label_text, 12.0, weight).ceil();
    let mut name = row().w(room).h(LINE_H).gap(8.0).items_center().child(ui.text(label_text, style, color));
    if right {
        name = name.child(ui.spacer());
        if l.color != 0 {
            name = name.child(el().size(8.0, 8.0).radius(4.0).fill(action_color(l.color)));
        }
        if !l.detail.is_empty() {
            name = name.child(ui.hint(l.detail.clone())).child(el().w(0.0).h(1.0));
        }
    } else if room - label_w > 44.0 && !l.detail.is_empty() {
        name = name.child(ui.hint(measure::fit(&l.detail, room - label_w - 14.0, 11.0, 450.0)));
    }
    out = out.child(name);
    if failed {
        out = out.child(ui.icon(&icons::WARNING, 14.0, t.danger)).child(el().w(4.0).h(1.0));
    }
    if let (Some(on), Node::Step(at, path)) = (l.dialog, &l.node) {
        let (at, path) = (*at, path.clone());
        let help = if on { "Asks for values when the action runs" } else { "Uses the saved values when the action runs" };
        out = out.child(
            row()
                .key(format!("{key}-ask"))
                .role("checkbox")
                .help(help)
                .size(24.0, 24.0)
                .radius(size::R_FIELD)
                .center()
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| toggle_step(st, at, &path, "actions.toggleDialog"))
                .child(ui.icon(&icons::SLIDERS, 14.0, if on { t.text } else { alpha(t.text3, 0.5) })),
        );
    }

    let node = l.node.clone();
    let mut line = el()
        .key(key)
        .role("treeitem")
        .size(W, LINE_H)
        .radius(size::R_FIELD)
        .fill(if selected { t.selection } else { Color::TRANSPARENT })
        .hover(if selected { t.selection } else { t.hover })
        .hit()
        .on_drag(move |st: &mut AppState, d: &mut Drag, _| line_drag(st, &node, i, count, d));
    if selected {
        line = line.child(el().absolute(0.0, 8.0).size(2.0, 16.0).radius(1.0).fill(t.accent));
    }
    line.child(out)
}

fn tree(ui: &Ui, list: &[Line]) -> El {
    let mut out = col().w(W).h(list.len() as f32 * LINE_H);
    for (i, l) in list.iter().enumerate() {
        out = out.child(line_view(ui, l, i, list.len()));
    }
    if let Some(drag) = &ui.s.panels.actions.drag
        && let Some((gap, deep)) = drag.over
    {
        let lib = library(ui.s.session());
        if drop_command(list, &lib, &drag.node, gap, deep).is_some() {
            let x = match &drag.node {
                Node::Step(..) if deep => indent(3),
                Node::Step(..) => indent(2),
                _ => indent(1),
            };
            let y = (gap as f32 * LINE_H - 1.0).max(0.0);
            out = out.child(el().absolute(x + 4.0, y).size(W - x - 4.0, 2.0).radius(1.0).fill(ui.t.accent).inert());
        }
    }
    out
}

// ---- View: messages, footer, menu ----

fn note_card(ui: &Ui, key: &str, sign: El, title: &str, body: &str, buttons: El) -> El {
    let t = ui.t;
    col()
        .key(key.to_string())
        .role("status")
        .w(W)
        .padding(size::PAD)
        .gap(8.0)
        .radius(size::R_BUTTON)
        .fill(t.control)
        .child(row().w_full().gap(6.0).items_center().child(sign).child(ui.text(measure::fit(title, W - 50.0, 12.0, 500.0), TY_MED, t.text)))
        .child(ui.paragraph(body, W - 2.0 * size::PAD))
        .child(buttons)
}

/// Why the action waits or stopped, above the footer.
fn message(ui: &Ui) -> Option<El> {
    let (s, t) = (ui.s, ui.t);
    let p = &s.panels.actions;
    if let Some(e) = &p.problem {
        let mut buttons = row().gap(8.0);
        if e.ran && s.session().can_undo() {
            buttons = buttons.child(ui.btn("actions-problem-undo", "Undo action", Button::Secondary).on_press(|st: &mut AppState| {
                st.panels.actions.problem = None;
                st.cmd("edit.undo");
            }));
        }
        buttons = buttons.child(ui.btn("actions-problem-close", "Close", Button::Quiet).on_press(|st: &mut AppState| st.panels.actions.problem = None));
        return Some(note_card(ui, "actions-problem", ui.icon(&icons::WARNING, 14.0, t.danger), &e.title, &e.reason, buttons));
    }
    if let Some(w) = p.pause.as_ref().filter(|_| s.session().v5.automate.paused.is_some()) {
        let name = command_label(&w.command);
        let (title, body, go) = match w.reason {
            Reason::Message => (format!("Message of “{}”", w.action), w.message.clone(), "Continue"),
            Reason::Values => (format!("Step {}, {name}", w.step), "The step waits for its values.".to_string(), "Set values"),
            Reason::Step => (format!("Step {} is done", w.step), format!("{name}. The next step waits."), "Next step"),
        };
        let mut buttons = row().gap(8.0);
        if w.allow_continue {
            let values = w.reason == Reason::Values;
            buttons = buttons.child(
                ui.btn("actions-continue", go, Button::Primary).on_press(move |st: &mut AppState| if values { ask_values(st) } else { resume(st, json!({})) }),
            );
        }
        if w.reason == Reason::Values {
            buttons = buttons.child(ui.btn("actions-skip", "Skip", Button::Secondary).on_press(|st: &mut AppState| resume(st, json!({"skip": true}))));
        }
        buttons = buttons.child(ui.btn("actions-cancel", "Stop", Button::Secondary).on_press(stop));
        return Some(note_card(ui, "actions-pause", ui.icon(&icons::PAUSE, 14.0, t.text2), &title, &body, buttons));
    }
    if s.session().recording {
        let name = active(s).and_then(|(at, _)| library(s.session()).get(at).map(|a| a.name.clone())).unwrap_or_default();
        return Some(
            row()
                .key("actions-recording")
                .role("status")
                .w(W)
                .h(28.0)
                .gap(8.0)
                .items_center()
                .child(el().size(8.0, 8.0).radius(4.0).fill(t.danger))
                .child(ui.label2(measure::fit(&format!("Recording to “{name}”"), W - 24.0, 12.0, 450.0))),
        );
    }
    None
}

fn footer(ui: &Ui) -> El {
    let (s, t) = (ui.s, ui.t);
    let recording = s.session().recording;
    let level = s.panels.actions.level;
    let has_action = active(s).is_some();
    let button = |key: &str, ic: &'static rune::Icon, name: &str, on: bool, f: fn(&mut AppState)| {
        let b = ui.icon_btn(key, ic, name, Look::enabled(on));
        if on { b.on_press(f) } else { b }
    };
    let record = row()
        .key("actions-record")
        .role("button")
        .help(if recording { "Stop recording" } else { "Record" })
        .size(28.0, 28.0)
        .radius(size::R_BUTTON)
        .center()
        .fill(if recording { t.press } else { Color::TRANSPARENT })
        .hover(if recording { t.press } else { t.hover })
        .hit()
        .on_press(toggle_recording)
        .child(icon(&icons::RECORD, 16.0).color(if recording { t.danger } else { t.text2 }));
    let can_play = has_action && !recording && level != Level::Set;
    let can_delete = !recording && if level == Level::Set { active_set(s).is_some() } else { has_action };
    let delete_name = match level {
        Level::Set => "Delete set",
        Level::Action => "Delete action",
        Level::Step => "Delete step",
    };
    row()
        .w(W)
        .h(size::HEADER_H)
        .gap(2.0)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], t.line)
        .child(button("actions-stop", &icons::STOP, "Stop", recording || s.session().v5.automate.paused.is_some(), stop))
        .child(record)
        .child(button("actions-play", &icons::PLAY, if level == Level::Step { "Play from the selected step" } else { "Play action" }, can_play, play))
        .child(ui.spacer())
        .child(button("actions-new-set", &icons::FOLDER, "New set", !recording, new_set))
        .child(button("actions-new", &icons::PLUS, "New action", !recording, new_action))
        .child(button("actions-delete", &icons::TRASH, delete_name, can_delete, delete))
}

/// Name, whether the entry has an effect now, a check mark, and the function.
type Entry = (&'static str, bool, bool, fn(&mut AppState));

fn menu_entries(s: &AppState) -> Vec<Entry> {
    let level = s.panels.actions.level;
    let action = active(s).is_some();
    let step = action && level == Level::Step;
    let by_step = s.session().v5.automate.speed != Speed::Accelerated;
    const LINE: Entry = ("", false, false, |_| {});
    vec![
        ("Play next step", action, false, |st| {
            let result = st.apply("actions.stepForward", &json!({}));
            after_play(st, result);
            if st.panels.actions.problem.is_none() {
                show_active(st);
                st.panels.actions.level = Level::Step;
            }
        }),
        ("Play step by step", true, by_step, |st| {
            let by_step = st.session().v5.automate.speed != Speed::Accelerated;
            change(st, "actions.setPlayback", json!({"speed": if by_step { "accelerated" } else { "stepByStep" }}));
        }),
        ("Batch…", true, false, |st| crate::dialogs::batch::open(st)),
        LINE,
        ("Rename", action || level == Level::Set, false, rename),
        ("Action options…", action, false, action_options),
        ("Duplicate", action && level != Level::Set, false, duplicate),
        ("Change values of step…", step, false, edit_step),
        ("Undo change", true, false, |st| {
            change(st, "actions.undoEdit", json!({}));
        }),
        LINE,
        ("Insert menu item…", true, false, |st| {
            st.panels.actions.fields = vec![TextEdit::new("")];
            st.open_dialog(PickCommand { selected: 0 });
        }),
        ("Insert stop…", true, false, |st| insert(st, "actions.insertStop", "Insert stop")),
        ("Insert path", !s.session().paths.is_empty(), false, |st| {
            let at = insert_at(st);
            after_insert(st, "actions.insertPath", at.map_or(json!({}), |at| json!({"at": at})));
        }),
        ("Insert condition…", true, false, |st| insert(st, "actions.insertCondition", "Insert condition")),
        ("Insert loop…", true, false, |st| insert(st, "actions.insertLoop", "Insert loop")),
        LINE,
        ("Load actions…", true, false, |st| {
            st.pick_file(|st, path| {
                let result = change(st, "actions.load", json!({"path": path.display().to_string()}));
                if let Some(n) = result.as_ref().and_then(|v| v["actions"].as_u64()) {
                    st.info(format!("Loaded {n} actions."));
                }
            });
        }),
        ("Load built-in actions", true, false, |st| {
            change(st, "actions.loadBuiltIn", json!({}));
        }),
        ("Save actions…", true, false, save_window),
    ]
}

fn duplicate(st: &mut AppState) {
    let Some((_, flat)) = active(st) else { return };
    if st.panels.actions.level == Level::Step {
        let step = st.session().v5.automate.cursor.to_json();
        if let Some(v) = change(st, "actions.duplicateStep", json!({"index": flat, "step": step})) {
            change(st, "actions.select", json!({"index": flat, "step": v["step"]}));
        }
    } else {
        change(st, "actions.duplicate", json!({"index": flat}));
    }
}

fn after_insert(st: &mut AppState, id: &str, params: Value) -> bool {
    let Some(v) = change(st, id, params) else { return false };
    show_active(st);
    if let Some(step) = v.get("step") {
        change(st, "actions.select", json!({"index": v["index"], "step": step}));
        st.panels.actions.level = Level::Step;
    }
    true
}

fn insert(st: &mut AppState, id: &'static str, title: &str) {
    let fields = studio5::params(id).iter().filter(|p| p.key != "at").map(|p| Field::from_spec(p, None)).collect();
    let fixed = insert_at(st).map_or(json!({}), |at| json!({"at": at}));
    let note = (id != "actions.insertStop").then(|| "The step uses values of the document, for example doc.width or layer.name.".to_string());
    Form { title: title.into(), confirm: "Insert", command: id, fixed, inside: None, fields, note, problem: None }.open(st);
}

fn action_options(st: &mut AppState) {
    let lib = library(st.session());
    let Some((at, flat)) = active(st) else { return };
    let Some(a) = lib.get(at) else { return };
    let now = json!({"name": a.name, "functionKey": a.key.map(|k| k.to_string()).unwrap_or_default(), "color": COLORS[a.color as usize % COLORS.len()]});
    let fields = studio5::params("actions.setOptions").iter().filter(|p| !matches!(p.key, "action" | "set")).map(|p| Field::from_spec(p, now.get(p.key))).collect();
    let note = Some("A function key is F1 to F15, also with Shift or Ctrl.".to_string());
    Form { title: "Action options".into(), confirm: "Save", command: "actions.setOptions", fixed: json!({"index": flat}), inside: None, fields, note, problem: None }.open(st);
}

fn save_window(st: &mut AppState) {
    ask_path(st, "Save actions", "actions.save", "actions.json", "The file has all sets in JSON. An older version of the program can also read it.");
}

/// A window with the path of a new file, for a command with the parameter `path`.
pub fn ask_path(st: &mut AppState, title: &str, command: &'static str, file_name: &str, note: &str) {
    let path = st.session().io.default_output(file_name).display().to_string();
    let field = Field { key: "path".into(), label: "File".into(), kind: Kind::Text, value: json!(path) };
    Form { title: title.into(), confirm: "Save", command, fixed: json!({}), inside: None, fields: vec![field], note: Some(note.into()), problem: None }.open(st);
}

pub fn header(ui: &Ui) -> Option<El> {
    let open = ui.is_open(MENU);
    if open {
        menu(ui);
    }
    Some(ui.icon_btn_sm(MENU, &icons::MORE, "Actions menu", Look::on(open)).on_press(move |st: &mut AppState| {
        st.commit_typing();
        st.controls.open_select = (!open).then(|| MENU.to_string());
    }))
}

fn menu(ui: &Ui) {
    const MENU_W: f32 = 212.0;
    let t = ui.t;
    let entries = menu_entries(ui.s);
    let mut list = col().w(MENU_W - 10.0);
    let mut h = 10.0;
    for (i, (name, on, checked, f)) in entries.into_iter().enumerate() {
        if name.is_empty() {
            list = list.child(el().w(MENU_W - 10.0).h(9.0).child(el().absolute(4.0, 4.0).size(MENU_W - 18.0, 1.0).fill(t.line)));
            h += 9.0;
            continue;
        }
        h += size::MENU_ROW_H;
        list = list.child(if on {
            ui.check_row(format!("{MENU}-{i}"), name, checked, MENU_W - 10.0).on_press(move |st: &mut AppState, tx: &mut Tx| {
                st.controls.open_select = None;
                f(st);
                st.flush(tx);
            })
        } else {
            row().w(MENU_W - 10.0).h(size::MENU_ROW_H).px(8.0).gap(8.0).items_center().child(el().size(14.0, 14.0)).child(ui.text(name, TY, alpha(t.text3, 0.55)))
        });
    }
    let at = [ui.win[0] - size::RAIL_W - 8.0 - MENU_W, size::TITLE_H + size::OPTIONS_H + size::HEADER_H];
    ui.popover("actions-menu-list", at, [MENU_W, h.min(ui.win[1] - at[1] - 12.0)], list, |st| st.controls.open_select = None);
}

pub fn view(ui: &Ui) -> El {
    let list = lines(ui.s);
    let body = if list.is_empty() {
        ui.empty(
            "No actions",
            "An action records commands and repeats them on other pictures.",
            Some(ui.btn("actions-first", "Record an action", Button::Secondary).on_press(toggle_recording)),
        )
    } else {
        tree(ui, &list)
    };
    // The dock gives the panel a scroll area. A panel with exactly this height does not scroll, so the footer stays in its
    // place and only the tree moves.
    let main_h = ui.win[1] - size::TITLE_H - size::OPTIONS_H - size::STATUS_H;
    let h = crate::shell::dock::upper_height(main_h) - size::HEADER_H - 12.0;
    let mut out = col().w(W).h(h).child(ui.panel_body("actions-tree", body));
    if let Some(m) = message(ui) {
        out = out.child(m).child(ui.gap(8.0));
    }
    out.child(footer(ui))
}

// ---- Window: values ----

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Number { min: f32, max: f32, step: f32, decimals: u8, unit: &'static str },
    Bool,
    Choice(Vec<String>),
    Text,
}

#[derive(Clone, Debug)]
struct Field {
    key: String,
    label: String,
    kind: Kind,
    value: Value,
}

impl Field {
    fn from_spec(p: &ParamSpec, now: Option<&Value>) -> Self {
        let unit = match p.unit {
            Unit::Pixels => "px",
            Unit::Percent => "%",
            Unit::Degrees => "°",
            Unit::None => "",
        };
        let kind = match p.kind {
            ParamKind::Int { min, max, .. } => Kind::Number { min: min as f32, max: max as f32, step: 1.0, decimals: 0, unit },
            ParamKind::Float { min, max, .. } => Kind::Number { min, max, step: 0.1, decimals: 2, unit },
            ParamKind::Bool { .. } => Kind::Bool,
            ParamKind::Choice { options, .. } => Kind::Choice(options.iter().map(|o| o.to_string()).collect()),
            ParamKind::Color { .. } | ParamKind::Text { .. } | ParamKind::File { .. } => Kind::Text,
        };
        Self { key: p.key.into(), label: p.label.into(), kind, value: now.filter(|v| !v.is_null()).cloned().unwrap_or_else(|| p.default_json()) }
    }

    /// A field for a value without a description. None for a list or an object.
    fn from_value(key: &str, v: &Value) -> Option<Self> {
        let kind = match v {
            Value::Bool(_) => Kind::Bool,
            Value::String(_) => Kind::Text,
            Value::Number(n) => {
                let whole = n.is_i64() || n.is_u64();
                Kind::Number { min: -100_000.0, max: 100_000.0, step: if whole { 1.0 } else { 0.1 }, decimals: if whole { 0 } else { 2 }, unit: "" }
            }
            _ => return None,
        };
        Some(Self { key: key.into(), label: words(key), kind, value: v.clone() })
    }

    /// The text for a text field. A color is a list of numbers in the engine and `#rrggbb` here.
    fn text(&self) -> String {
        match &self.value {
            Value::String(s) => s.clone(),
            Value::Array(a) if a.len() >= 3 => a.iter().take(3).fold("#".to_string(), |s, v| format!("{s}{:02x}", v.as_u64().unwrap_or(0).min(255))),
            Value::Null => String::new(),
            v => v.to_string(),
        }
    }
}

/// The values of a command that a person can change: first the described ones, then the others that the step has.
fn fields_of(id: &str, params: &Value) -> Vec<Field> {
    let specs = studio5::params(id);
    let mut out: Vec<Field> = specs.iter().map(|p| Field::from_spec(p, params.get(p.key))).collect();
    for (k, v) in params.as_object().into_iter().flatten() {
        if specs.iter().all(|p| p.key != k) {
            out.extend(Field::from_value(k, v));
        }
    }
    out
}

/// A window with the values of a command. It has no preview, because the command does not run on the picture now.
struct Form {
    title: String,
    confirm: &'static str,
    command: &'static str,
    /// Parameters that the person does not see.
    fixed: Value,
    /// The values go into the object with this name. None puts them next to the fixed parameters.
    inside: Option<&'static str>,
    fields: Vec<Field>,
    note: Option<String>,
    problem: Option<String>,
}

const FORM_W: f32 = 340.0;

impl Form {
    fn open(self, st: &mut AppState) {
        st.panels.actions.fields = self.fields.iter().map(|f| TextEdit::new(f.text())).collect();
        st.open_dialog(self);
    }

    fn set(st: &mut AppState, i: usize, v: Value) {
        st.with_dialog::<Form>(|d, _| {
            if let Some(f) = d.fields.get_mut(i) {
                f.value = v;
            }
        });
    }

    fn params(&self, st: &AppState) -> Value {
        let mut values = Map::new();
        for (i, f) in self.fields.iter().enumerate() {
            let v = match f.kind {
                Kind::Text => json!(st.panels.actions.fields.get(i).map_or("", |t| t.text.as_str())),
                _ => f.value.clone(),
            };
            values.insert(f.key.clone(), v);
        }
        let mut out = self.fixed.clone();
        match self.inside {
            // The engine replaces all values of a step, so the values without a control go back unchanged.
            Some(key) => {
                let mut all = out[key].as_object().cloned().unwrap_or_default();
                all.extend(values);
                out[key] = Value::Object(all);
            }
            None => {
                for (k, v) in values {
                    out[k] = v;
                }
            }
        }
        out
    }
}

fn text_field(ui: &Ui, i: usize, w: f32, placeholder: &str) -> El {
    let empty = TextEdit::new("");
    let edit = ui.s.panels.actions.fields.get(i).unwrap_or(&empty);
    ui.input(&format!("form-text-{i}"), edit, placeholder, w, move |st| {
        let f = &mut st.panels.actions.fields;
        while f.len() <= i {
            f.push(TextEdit::new(""));
        }
        &mut f[i]
    })
}

impl Dialog for Form {
    fn title(&self, _st: &AppState) -> String {
        self.title.clone()
    }

    fn place(&self, _st: &AppState) -> Place {
        let rows: f32 = self.fields.iter().map(|f| if f.kind == Kind::Text { 56.0 } else { 36.0 }).sum();
        let note = if self.note.is_some() { 40.0 } else { 0.0 };
        Place::Modal { w: FORM_W, h: (rows + note + 28.0).clamp(120.0, 420.0) }
    }

    fn confirm_label(&self) -> &str {
        self.confirm
    }

    fn view(&self, ui: &Ui) -> El {
        let t = ui.t;
        let mut out = col().w(FORM_W);
        for (i, f) in self.fields.iter().enumerate() {
            let key = format!("form-{}", f.key);
            out = out.child(match &f.kind {
                Kind::Number { min, max, step, decimals, unit } => {
                    let n = Num::new(f.value.as_f64().unwrap_or(0.0) as f32, *min, *max, unit).step(*step, *decimals);
                    let whole = *decimals == 0;
                    let field = ui.num_field(&key, "", n, 88.0, move |st, v, phase| {
                        if phase != Edit::Begin {
                            Form::set(st, i, if whole { json!(v.round() as i64) } else { json!((v as f64 * 1e4).round() / 1e4) });
                        }
                    });
                    ui.prop_row(&f.label, field)
                }
                Kind::Bool => ui.switch_row(key, &f.label, f.value.as_bool().unwrap_or(false), move |st, on| Form::set(st, i, json!(on))),
                Kind::Choice(options) => {
                    let names: Vec<String> = options.iter().map(|o| words(o)).collect();
                    let now = options.iter().position(|o| f.value.as_str() == Some(o.as_str()));
                    let options = options.clone();
                    row()
                        .w(FORM_W)
                        .justify_between()
                        .child(row().h(32.0).items_center().child(ui.label2(f.label.clone())))
                        .child(col().py(4.0).child(ui.select_inline(&key, &names, now, 176.0, move |st, k| Form::set(st, i, json!(options[k])))))
                }
                Kind::Text => col().w(FORM_W).h(56.0).gap(4.0).child(ui.label2(f.label.clone())).child(text_field(ui, i, FORM_W, "")),
            });
        }
        if let Some(e) = &self.problem {
            out = out.child(ui.gap(8.0)).child(row().gap(6.0).items_center().child(ui.icon(&icons::WARNING, 14.0, t.danger)).child(ui.text(measure::fit(e, FORM_W - 24.0, 11.0, 450.0), TY_SMALL, t.danger)));
        } else if let Some(n) = &self.note {
            out = out.child(ui.gap(8.0)).child(ui.paragraph(n, FORM_W));
        }
        out
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let params = self.params(st);
        if self.command == "actions.resume" {
            // The window closes first, because the next step can open it again.
            resume(st, params);
            return true;
        }
        match st.session_mut().dispatch(self.command, &params) {
            Ok(v) => {
                if self.command.starts_with("actions.insert") {
                    show_active(st);
                    change(st, "actions.select", json!({"index": v["index"], "step": v["step"]}));
                    st.panels.actions.level = Level::Step;
                } else if let Some(path) = v["path"].as_str() {
                    st.info(format!("Saved {path}"));
                }
                true
            }
            Err(e) => {
                self.problem = Some(e);
                false
            }
        }
    }
}

/// The values of a step while its window is open. The controls keep a reference to them, because the color picker takes the
/// place of the window while it is open.
struct StepValues {
    map: Map<String, Value>,
    /// The complete parameters of an image adjustment. They replace `map`.
    model: Option<adjust::Model>,
}

/// The controls of a command for one step of an action. There is no preview, because the command does not run on the
/// picture now.
struct StepWindow {
    title: String,
    command: &'static str,
    /// Parameters that the person does not see.
    fixed: Value,
    specs: &'static [ParamSpec],
    values: Rc<RefCell<StepValues>>,
    problem: Option<String>,
}

impl StepWindow {
    const W: f32 = 320.0;

    /// The result is false if the command `id` has no controls of its own.
    fn open(st: &mut AppState, title: String, command: &'static str, fixed: Value, id: &str, given: &Value) -> bool {
        let specs = studio5::params(id);
        let model = adjust::kind_of_command(id).and_then(|_| adjust::from_command_params(given));
        if id.starts_with("actions.") || (specs.is_empty() && model.is_none()) {
            return false;
        }
        let map = given.as_object().cloned().unwrap_or_default();
        st.open_dialog(Self { title, command, fixed, specs, values: Rc::new(RefCell::new(StepValues { map, model })), problem: None });
        true
    }
}

impl Dialog for StepWindow {
    fn title(&self, _st: &AppState) -> String {
        self.title.clone()
    }

    fn place(&self, st: &AppState) -> Place {
        let content = match &self.values.borrow().model {
            Some(m) => adjust::height(st, m, false),
            None => params::height(self.specs, Self::W),
        };
        let room = (st.win.get()[1] - 260.0).max(160.0);
        Place::Inspector { w: Self::W, h: (content + if self.problem.is_some() { 48.0 } else { 0.0 }).clamp(36.0, 520.0).min(room) }
    }

    fn confirm_label(&self) -> &str {
        if self.command == "actions.resume" { "Run step" } else { "Save" }
    }

    fn view(&self, ui: &Ui) -> El {
        let v = self.values.borrow();
        let values = self.values.clone();
        let mut out = col().w(Self::W).gap(12.0);
        if let Some(e) = &self.problem {
            out = out.child(ui.paragraph(e, Self::W));
        }
        out.child(match &v.model {
            Some(m) => adjust::editor(ui, "step", m, Self::W, None, move |_, phase, change| {
                if phase != Edit::Begin
                    && let Some(m) = &mut values.borrow_mut().model
                {
                    change(m);
                }
            }),
            None => {
                // A value that the step does not name has the default of the command. The step stays without it.
                let mut shown = params::defaults(self.specs);
                shown.extend(v.map.clone());
                params::controls(ui, "step", self.specs, &Value::Object(shown), Self::W, move |_, key, v, phase| {
                    if phase != Edit::Begin {
                        values.borrow_mut().map.insert(key.to_string(), v);
                    }
                })
            }
        })
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let mut given = self.fixed.clone();
        given["params"] = match &*self.values.borrow() {
            StepValues { model: Some(m), .. } => adjust::command_params(m),
            StepValues { map, .. } => Value::Object(map.clone()),
        };
        if self.command == "actions.resume" {
            // The window closes first, because the next step can open it again.
            resume(st, given);
            return true;
        }
        match st.session_mut().dispatch(self.command, &given) {
            Ok(_) => true,
            Err(e) => {
                self.problem = Some(e);
                false
            }
        }
    }
}

// ---- Window: menu item ----

/// A search field with the commands of the engine, for "Insert menu item".
struct PickCommand {
    selected: usize,
}

const PICK_H: f32 = 340.0;

impl PickCommand {
    fn hits(st: &AppState) -> Vec<(&'static str, String, &'static str)> {
        let query = st.panels.actions.fields.first().map(|f| f.text.to_lowercase()).unwrap_or_default();
        command_catalog()
            .iter()
            .filter(|c| can_ask(c.id) && !c.id.starts_with("window.") && !c.id.starts_with("help."))
            .filter(|c| query.split_whitespace().all(|q| c.label.to_lowercase().contains(q) || c.menu.to_lowercase().contains(q)))
            .take(40)
            .map(|c| (c.id, plain_label(c.label), c.menu))
            .collect()
    }
}

impl Dialog for PickCommand {
    fn title(&self, _st: &AppState) -> String {
        "Insert menu item".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Modal { w: 380.0, h: PICK_H }
    }

    fn confirm_label(&self) -> &str {
        "Insert"
    }

    fn can_confirm(&self, st: &AppState) -> bool {
        !Self::hits(st).is_empty()
    }

    fn view(&self, ui: &Ui) -> El {
        const LIST_W: f32 = 380.0;
        let t = ui.t;
        let hits = Self::hits(ui.s);
        let mut list = col().w(LIST_W);
        if hits.is_empty() {
            list = list.child(ui.empty("No command", "Type a part of a menu name, for example “blur”.", None));
        }
        for (i, (_, name, menu)) in hits.iter().enumerate() {
            let on = i == self.selected.min(hits.len() - 1);
            list = list.child(
                row()
                    .key(format!("pick-{i}"))
                    .role("option")
                    .w(LIST_W)
                    .h(size::MENU_ROW_H)
                    .px(8.0)
                    .radius(size::R_FIELD)
                    .items_center()
                    .justify_between()
                    .fill(if on { t.selection } else { Color::TRANSPARENT })
                    .hover(if on { t.selection } else { t.hover })
                    .hit()
                    .on_press(move |st: &mut AppState| st.with_dialog::<PickCommand>(|d, _| d.selected = i))
                    .child(text(measure::fit(name, LIST_W - 90.0, 12.0, 450.0)).font(TY).color(t.text))
                    .child(ui.hint(*menu)),
            );
        }
        col()
            .w(LIST_W)
            .h(PICK_H)
            .gap(8.0)
            .child(text_field(ui, 0, LIST_W, "Search commands"))
            .child(ui.panel_body("pick-list", list))
            .child(ui.hint("The command opens its window when the action runs."))
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let hits = Self::hits(st);
        let Some((id, ..)) = hits.get(self.selected.min(hits.len().saturating_sub(1))) else { return false };
        let mut params = json!({"command": id});
        if let Some(at) = insert_at(st) {
            params["at"] = at;
        }
        after_insert(st, "actions.insertMenuItem", params)
    }
}

// ---- Scenes ----

/// States of the panel for screenshots.
pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![
        ("actions", scene_recorded),
        ("actions-recording", scene_recording),
        ("actions-error", scene_error),
        ("actions-menu", scene_menu),
        ("actions-step", scene_step),
    ]
}

/// An action that the recorder made from three commands.
pub fn scene_recorded(st: &mut AppState) {
    scene_recording(st);
    toggle_recording(st);
    let at = st.session().v5.automate.active;
    toggle_step(st, at, &StepPath(vec![1]), "actions.toggleDialog");
    select(st, &Node::Step(at, StepPath(vec![1])));
}

fn scene_recording(st: &mut AppState) {
    st.panel = Some(super::Panel::Actions);
    change(st, "actions.new", json!({"name": "Web portrait", "functionKey": "F4", "color": "blue"}));
    toggle_recording(st);
    st.select_layer(0);
    for (id, params) in [
        ("image.adjustments.vibrance", json!({"vibrance": 24, "saturation": 6, "direct": true})),
        ("filter.blur.gaussianBlur", json!({"radius": 3})),
        ("select.all", json!({})),
    ] {
        st.apply(id, &params);
    }
}

fn scene_error(st: &mut AppState) {
    scene_recorded(st);
    let steps = json!([
        {"id": "image.adjustments.vibrance", "params": {"vibrance": 12, "direct": true}},
        {"id": "file.open", "params": {"path": "missing.psd"}},
        {"id": "image.autoTone"},
    ]);
    change(st, "actions.new", json!({"name": "Open and tone", "steps": steps}));
    st.panels.actions.level = Level::Action;
    play(st);
}

fn scene_menu(st: &mut AppState) {
    scene_recorded(st);
    st.controls.open_select = Some(MENU.into());
}

fn scene_step(st: &mut AppState) {
    scene_recorded(st);
    edit_step(st);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(scene: fn(&mut AppState)) -> AppState {
        let mut st = AppState::new(true);
        scene(&mut st);
        st
    }

    fn action(st: &AppState) -> Action {
        let at = active(st).expect("an action is active").0;
        library(st.session()).get(at).expect("the action exists").clone()
    }

    fn ids(st: &AppState) -> Vec<String> {
        rows(&action(st).steps).into_iter().map(|r| r.id).collect()
    }

    #[test]
    fn the_recorder_adds_the_commands_to_the_active_action() {
        let st = state(scene_recorded);
        assert!(!st.session().recording);
        assert_eq!(action(&st).name, "Web portrait");
        assert_eq!(ids(&st), ["image.adjustments.vibrance", "filter.blur.gaussianBlur", "select.all"]);
        // The action is open, so its steps are lines of the tree.
        assert_eq!(lines(&st).iter().filter(|l| matches!(l.node, Node::Step(..))).count(), 3);
    }

    #[test]
    fn check_box_and_dialog_sign_change_one_step() {
        let mut st = state(scene_recorded);
        let at = active(&st).expect("an action is active").0;
        let row = |st: &AppState, i: usize| rows(&action(st).steps)[i].clone();
        assert!(row(&st, 1).dialog && row(&st, 0).enabled);
        toggle_step(&mut st, at, &StepPath(vec![0]), "actions.toggleStep");
        toggle_step(&mut st, at, &StepPath(vec![1]), "actions.toggleDialog");
        assert!(!row(&st, 0).enabled && !row(&st, 1).dialog && row(&st, 1).enabled);
    }

    #[test]
    fn a_drag_moves_a_step_and_a_drop_at_the_same_place_does_nothing() {
        let mut st = state(scene_recorded);
        let at = active(&st).expect("an action is active").0;
        let first = Node::Step(at, StepPath(vec![0]));
        let i = lines(&st).iter().position(|l| l.node == first).expect("the step has a line");
        let lib = library(st.session());
        assert!(drop_command(&lines(&st), &lib, &first, i, false).is_none());
        assert!(drop_command(&lines(&st), &lib, &first, i + 1, false).is_none());
        drop_line(&mut st, &first, i + 2, false);
        assert_eq!(ids(&st), ["filter.blur.gaussianBlur", "image.adjustments.vibrance", "select.all"]);
    }

    #[test]
    fn an_error_stops_the_action_and_names_the_step() {
        let mut st = state(scene_recorded);
        let before = st.session().past.len();
        scene_error(&mut st);
        let p = st.panels.actions.problem.clone().expect("the panel shows the problem");
        assert_eq!(p.path, Some(StepPath(vec![1])));
        assert!(p.title.starts_with("Step 2") && !p.reason.is_empty() && p.ran);
        assert!(st.session().past.len() > before);
    }

    #[test]
    fn the_values_window_changes_the_step_only_after_save() {
        let radius = |st: &AppState| step_at(&action(st).steps, &StepPath(vec![1])).and_then(|s| s.params_json()["radius"].as_f64());
        let mut st = state(scene_step);
        let steps = st.session().past.len();
        let set = |st: &mut AppState| {
            assert!(st.dialog_ref::<StepWindow>().is_some_and(|d| d.specs.iter().any(|p| p.key == "radius")), "the window has the controls of the command");
            st.with_dialog::<StepWindow>(|d, _| {
                d.values.borrow_mut().map.insert("radius".into(), json!(8));
            });
        };
        set(&mut st);
        st.cancel_dialog();
        assert_eq!(radius(&st), Some(3.0));
        edit_step(&mut st);
        set(&mut st);
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        assert_eq!(radius(&st), Some(8.0));
        // The list of actions is not a part of the document.
        assert_eq!(st.session().past.len(), steps);
    }

    #[test]
    fn sets_and_actions_get_names_and_can_be_deleted() {
        let mut st = AppState::new(true);
        new_set(&mut st);
        st.controls.typing_edit.0 = TextEdit::new("Portraits");
        st.commit_typing();
        assert_eq!(active_set(&st).as_deref(), Some("Portraits"));
        new_action(&mut st);
        st.controls.typing_edit.0 = TextEdit::new("Soft skin");
        st.commit_typing();
        assert_eq!(action(&st).name, "Soft skin");
        delete(&mut st);
        assert!(names(&st).iter().all(|(_, a)| a != "Soft skin"));
        let set = Node::Set(library(st.session()).find_set("Portraits").expect("the set exists"));
        select(&mut st, &set);
        delete(&mut st);
        assert!(library(st.session()).find_set("Portraits").is_none());
    }

    #[test]
    fn a_name_with_capital_letters_becomes_words() {
        assert_eq!(words("pauseSeconds"), "Pause seconds");
        assert_eq!(words("in_black"), "In black");
        assert_eq!(words(""), "");
    }
}
