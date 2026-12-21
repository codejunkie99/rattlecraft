//! Runs actions.
//!
//! [`Playback`] is a state machine with a stack of step lists. It can stop at a message, at a
//! dialog or after each step, and continue later. Three limits end each playback: the number
//! of steps, the depth of actions that play actions, and the number of passes of a loop.
//!
//! [`execute`] puts a playback into the history: one undo step or many, and the complete
//! original document after an error.

use std::sync::{Arc, LazyLock};

use serde_json::{Value, json};

use super::expr::{Expr, Val, command_exists};
use super::model::{Action, ID_PLAY, Library, Step, StepKind, StepPath, Steps, step_at};
use super::scope::{SessionScope, resolve};
use crate::pro_tools::{BezierNode, VectorPath};
use crate::session::StudioSession;

pub const DEFAULT_MAX_STEPS: u32 = 10_000;
pub const MAX_MAX_STEPS: u32 = 1_000_000;
pub const DEFAULT_MAX_DEPTH: u32 = 16;
pub const MAX_MAX_DEPTH: u32 = 64;
/// A batch inside an action starts new sessions. This limits how deep this can go.
pub const MAX_SESSION_DEPTH: u32 = 4;
/// Notes about skipped steps and errors in one result.
const MAX_NOTES: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnError {
    /// Return to the document before the action.
    Undo,
    /// Keep the result of the steps before the error.
    Stop,
    /// Go on with the next step.
    Continue,
}

pub const ON_ERROR: &[&str] = &["undo", "stop", "continue"];

impl OnError {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "undo" => Ok(Self::Undo),
            "stop" => Ok(Self::Stop),
            "continue" => Ok(Self::Continue),
            _ => Err("`onError` must be undo, stop or continue".into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayOptions {
    pub on_error: OnError,
    /// Pause at a message. False writes the message to the result and goes on.
    pub pause_at_stops: bool,
    /// Pause at a step with a dialog. False uses the parameters of the step.
    pub pause_at_dialogs: bool,
    /// Pause after each command.
    pub single_step: bool,
    /// The complete action is one undo step.
    pub one_undo_step: bool,
    pub max_steps: u32,
    pub max_depth: u32,
}

impl Default for PlayOptions {
    fn default() -> Self {
        Self {
            on_error: OnError::Undo,
            pause_at_stops: true,
            pause_at_dialogs: true,
            single_step: false,
            one_undo_step: true,
            max_steps: DEFAULT_MAX_STEPS,
            max_depth: DEFAULT_MAX_DEPTH,
        }
    }
}

impl PlayOptions {
    /// For a batch: no pause, and the caller throws the session away after an error.
    pub fn unattended(on_error: OnError) -> Self {
        Self { on_error, pause_at_stops: false, pause_at_dialogs: false, ..Self::default() }
    }
}

#[derive(Clone, Debug)]
enum FrameKind {
    Action { set: String, name: String },
    Branch,
    Loop { pass: u32, total: Option<u32>, condition: Option<Expr>, max: u32 },
}

/// One list of steps that runs now.
#[derive(Clone, Debug)]
struct Frame {
    steps: Steps,
    /// The next step.
    pos: usize,
    /// The step that owns this list, and its branch. An action has none.
    parent: Option<(StepPath, usize)>,
    kind: FrameKind,
}

impl Frame {
    fn path(&self, index: usize) -> StepPath {
        match &self.parent {
            None => StepPath(vec![index]),
            Some((p, branch)) => p.child(*branch, index),
        }
    }
}

/// A remark about one step.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub action: String,
    pub path: StepPath,
    pub id: String,
    pub message: String,
}

impl Note {
    pub fn to_json(&self) -> Value {
        json!({"action": self.action, "step": self.path.label(), "path": self.path.to_json(), "id": self.id, "message": self.message})
    }

    /// The text for an error, with the number of the step. `outer` is the action that the user
    /// started. The text names the action of the step when it is another one.
    pub fn error(&self, outer: &str) -> String {
        let inside = if self.action == outer { String::new() } else { format!("Action \"{}\", step", self.action) };
        let start = if inside.is_empty() { "Step" } else { &inside };
        format!("{start} {} ({}): {}", self.path.label(), self.id, self.message)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseReason {
    /// A message of the action.
    Stop,
    /// The step wants its dialog.
    Dialog,
    /// One step ran in the step mode.
    Step,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pause {
    pub reason: PauseReason,
    pub note: Note,
    pub params: Value,
    pub allow_continue: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Finished,
    Paused(Pause),
    /// An error ended the playback, and the option is `Stop`.
    Failed(Note),
}

/// The limits end the playback also when the option is `Continue`.
enum Fault {
    Step(String),
    Limit(String),
}

impl From<String> for Fault {
    fn from(s: String) -> Self {
        Fault::Step(s)
    }
}

#[derive(Clone, Debug)]
pub struct Playback {
    frames: Vec<Frame>,
    pub options: PlayOptions,
    pub set: String,
    pub action: String,
    /// Commands that ran.
    pub ran: u32,
    ticks: u32,
    pub skipped: Vec<Note>,
    pub errors: Vec<Note>,
    /// Messages of stop steps that did not pause.
    pub messages: Vec<Note>,
    /// The step with a dialog that waits for its parameters.
    waiting: Option<(Step, StepPath)>,
    library: Arc<Library>,
}

impl Playback {
    pub fn new(library: Arc<Library>, set: &str, action: &Action, options: PlayOptions) -> Self {
        Self {
            frames: vec![Frame {
                steps: action.steps.clone(),
                pos: 0,
                parent: None,
                kind: FrameKind::Action { set: set.to_string(), name: action.name.clone() },
            }],
            options,
            set: set.to_string(),
            action: action.name.clone(),
            ran: 0,
            ticks: 0,
            skipped: Vec::new(),
            errors: Vec::new(),
            messages: Vec::new(),
            waiting: None,
            library,
        }
    }

    /// Starts at a step. The steps before it do not run. A start inside a loop is in its first pass.
    pub fn start_at(&mut self, session: &StudioSession, from: &StepPath) -> Result<(), String> {
        let missing = || format!("The action has no step {}", from.label());
        let steps = self.frames.first().ok_or_else(missing)?.steps.clone();
        step_at(&steps, from).ok_or_else(missing)?;
        self.frames[0].pos = from.0[0];
        let mut path = StepPath(vec![from.0[0]]);
        for pair in from.0[1..].chunks_exact(2) {
            let parent = step_at(&steps, &path).ok_or_else(missing)?.clone();
            let list = parent.branch(pair[0]).ok_or_else(missing)?.clone();
            if let Some(f) = self.frames.last_mut() {
                f.pos += 1;
            }
            let kind = match &parent.kind {
                StepKind::Loop { count, condition, max, .. } => {
                    let (total, condition) = self.loop_limits(session, count.as_deref(), condition.as_deref(), *max)?;
                    FrameKind::Loop { pass: 1, total, condition, max: *max }
                }
                _ => FrameKind::Branch,
            };
            self.frames.push(Frame { steps: list, pos: pair[1], parent: Some((path.clone(), pair[0])), kind });
            path = path.child(pair[0], pair[1]);
        }
        Ok(())
    }

    /// The address of the step that runs next. `None` after the last step.
    pub fn next_path(&self) -> Option<StepPath> {
        if let Some((_, p)) = &self.waiting {
            return Some(p.clone());
        }
        self.frames.iter().rev().find(|f| f.pos < f.steps.len()).map(|f| f.path(f.pos))
    }

    /// True when no list has another step. A loop can still have another pass.
    fn at_end(&self) -> bool {
        self.waiting.is_none() && self.frames.iter().all(|f| f.pos >= f.steps.len() && !matches!(f.kind, FrameKind::Loop { .. }))
    }

    /// Gives the parameters of the step that waits for its dialog.
    pub fn answer_dialog(&mut self, params: Option<Value>) -> Result<(), String> {
        let Some((step, _)) = &mut self.waiting else {
            return Err("No step waits for parameters".into());
        };
        if let (StepKind::Command { params: old, .. }, Some(new)) = (&mut step.kind, params) {
            *old = new;
        }
        Ok(())
    }

    /// Removes the step that waits for its dialog.
    pub fn skip_dialog(&mut self) {
        if let Some((step, path)) = self.waiting.take() {
            let note = self.note(&path, step.id(), "The user skipped this step");
            push_note(&mut self.skipped, note);
        }
    }

    fn action_name(&self) -> &str {
        self.frames
            .iter()
            .rev()
            .find_map(|f| match &f.kind {
                FrameKind::Action { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .unwrap_or(&self.action)
    }

    fn note(&self, path: &StepPath, id: &str, message: impl Into<String>) -> Note {
        Note { action: self.action_name().to_string(), path: path.clone(), id: id.to_string(), message: message.into() }
    }

    fn tick(&mut self) -> Result<(), Fault> {
        self.ticks += 1;
        if self.ticks > self.options.max_steps {
            return Err(Fault::Limit(format!("The action reached the limit of {} steps", self.options.max_steps)));
        }
        Ok(())
    }

    fn scope<'a>(&self, session: &'a StudioSession) -> SessionScope<'a> {
        let mut scope = SessionScope::new(session);
        for f in self.frames.iter().rev() {
            if let FrameKind::Loop { pass, total, max, .. } = &f.kind {
                scope = scope.with("loop.index", Val::num(*pass)).with("loop.count", Val::num(total.unwrap_or(*max)));
                break;
            }
        }
        scope
    }

    fn loop_limits(&self, session: &StudioSession, count: Option<&str>, condition: Option<&str>, max: u32) -> Result<(Option<u32>, Option<Expr>), String> {
        let total = match count {
            None => None,
            Some(c) => {
                let n = Expr::parse(c)?.number(&self.scope(session))?;
                if n < 0.0 || n.fract() != 0.0 {
                    return Err(format!("The number of passes must be a whole number from 0, not {n}"));
                }
                if n > max as f64 {
                    return Err(format!("The loop wants {n} passes, but its limit is {max}"));
                }
                Some(n as u32)
            }
        };
        Ok((total, condition.map(Expr::parse).transpose()?))
    }

    /// Starts the next pass of the loop on top of the stack, or removes the loop.
    fn next_pass(&mut self, session: &StudioSession) -> Result<(), Fault> {
        self.tick()?;
        let Some(Frame { kind: FrameKind::Loop { pass, total, condition, max }, .. }) = self.frames.last_mut() else {
            return Ok(());
        };
        if total.is_some_and(|t| *pass >= t) {
            self.frames.pop();
            return Ok(());
        }
        *pass += 1;
        let (pass, max, condition) = (*pass, *max, condition.clone());
        if let Some(c) = condition {
            if !c.test(&self.scope(session))? {
                self.frames.pop();
                return Ok(());
            }
        }
        if pass > max {
            return Err(Fault::Limit(format!("The loop reached its limit of {max} passes")));
        }
        if let Some(f) = self.frames.last_mut() {
            f.pos = 0;
        }
        Ok(())
    }

    /// Runs until the end, a pause or an error. `after` runs after each command.
    fn run(&mut self, session: &mut StudioSession, after: &mut dyn FnMut(&mut StudioSession, &str)) -> Result<Outcome, Note> {
        loop {
            let (step, path, answered) = if let Some((step, path)) = self.waiting.take() {
                (step, path, true)
            } else {
                let Some(frame) = self.frames.last_mut() else { return Ok(Outcome::Finished) };
                if frame.pos >= frame.steps.len() {
                    let parent = frame.parent.clone();
                    if matches!(frame.kind, FrameKind::Loop { .. }) {
                        if let Err(f) = self.next_pass(session) {
                            let path = parent.map_or_else(StepPath::default, |p| p.0);
                            let limit = matches!(f, Fault::Limit(_));
                            let note = self.note(&path, super::model::ID_LOOP, fault_text(f));
                            self.frames.pop();
                            if limit || self.options.on_error != OnError::Continue {
                                return Err(note);
                            }
                            push_note(&mut self.errors, note);
                        }
                    } else {
                        self.frames.pop();
                    }
                    continue;
                }
                let index = frame.pos;
                frame.pos += 1;
                (frame.steps[index].clone(), frame.path(index), false)
            };
            if !step.enabled {
                continue;
            }
            match self.run_step(session, &step, &path, answered, after) {
                Ok(None) => {}
                Ok(Some(pause)) => {
                    return Ok(if pause.reason == PauseReason::Step && self.at_end() { Outcome::Finished } else { Outcome::Paused(pause) });
                }
                Err(fault) => {
                    let limit = matches!(fault, Fault::Limit(_));
                    let note = self.note(&path, step.id(), fault_text(fault));
                    if limit || self.options.on_error != OnError::Continue {
                        return Err(note);
                    }
                    push_note(&mut self.errors, note);
                }
            }
        }
    }

    fn run_step(
        &mut self,
        session: &mut StudioSession,
        step: &Step,
        path: &StepPath,
        answered: bool,
        after: &mut dyn FnMut(&mut StudioSession, &str),
    ) -> Result<Option<Pause>, Fault> {
        self.tick()?;
        match &step.kind {
            StepKind::Stop { message, allow_continue } => {
                let note = self.note(path, step.id(), message.clone());
                if self.options.pause_at_stops {
                    return Ok(Some(Pause { reason: PauseReason::Stop, note, params: Value::Null, allow_continue: *allow_continue }));
                }
                push_note(&mut self.messages, note);
            }
            StepKind::If { condition, then, otherwise } => {
                let test = Expr::parse(condition)?.test(&self.scope(session))?;
                let (branch, steps) = if test { (0, then) } else { (1, otherwise) };
                if !steps.is_empty() {
                    self.frames.push(Frame { steps: steps.clone(), pos: 0, parent: Some((path.clone(), branch)), kind: FrameKind::Branch });
                }
            }
            StepKind::Loop { count, condition, max, body } => {
                let (total, condition) = self.loop_limits(session, count.as_deref(), condition.as_deref(), *max)?;
                // The position at the end makes `next_pass` start the first pass.
                self.frames.push(Frame {
                    steps: body.clone(),
                    pos: body.len(),
                    parent: Some((path.clone(), 0)),
                    kind: FrameKind::Loop { pass: 0, total, condition, max: *max },
                });
            }
            StepKind::Path(p) => {
                if session.paths.len() >= 1000 {
                    return Err(Fault::Step("The document has 1000 paths".into()));
                }
                session.push_history("Insert Path");
                let nodes = p.nodes.iter().map(|n| BezierNode { x: n[0], y: n[1], in_dx: n[2], in_dy: n[3], out_dx: n[4], out_dy: n[5] }).collect();
                session.paths.push(VectorPath { name: p.name.clone(), nodes, closed: p.closed });
                session.active_path_idx = session.paths.len() - 1;
                self.ran += 1;
                after(session, step.id());
                return Ok(self.step_pause(step, path));
            }
            StepKind::Event(e) => {
                let note = self.note(path, step.id(), format!("The Photoshop event \"{}\" has no equal command", e.name));
                push_note(&mut self.skipped, note);
            }
            StepKind::Command { id, params } if id == ID_PLAY => {
                let params = resolve(params, &self.scope(session))?;
                self.call(&params)?;
            }
            StepKind::Command { id, .. } if id.starts_with("actions.") && !super::can_run_in_action(id) => {
                let note = self.note(path, id, "A step cannot change the actions");
                push_note(&mut self.skipped, note);
            }
            StepKind::Command { id, params } => {
                if !command_exists(id) {
                    let note = self.note(path, id, "This command does not exist in this version");
                    push_note(&mut self.skipped, note);
                    return Ok(None);
                }
                if step.dialog && self.options.pause_at_dialogs && !answered {
                    let params = resolve(params, &self.scope(session)).unwrap_or_else(|_| params.clone());
                    self.waiting = Some((step.clone(), path.clone()));
                    let note = self.note(path, id, "Set the parameters of this step");
                    return Ok(Some(Pause { reason: PauseReason::Dialog, note, params, allow_continue: true }));
                }
                let params = resolve(params, &self.scope(session))?;
                let result = session.dispatch(id, &params);
                after(session, id);
                match result {
                    Ok(v) if v.get("ui_action").is_some() => {
                        let note = self.note(path, id, "This command only opens a window. Add parameters to run it in an action.");
                        push_note(&mut self.skipped, note);
                    }
                    Ok(_) => {
                        self.ran += 1;
                        return Ok(self.step_pause(step, path));
                    }
                    Err(e) => return Err(Fault::Step(e)),
                }
            }
        }
        Ok(None)
    }

    fn step_pause(&self, step: &Step, path: &StepPath) -> Option<Pause> {
        self.options.single_step.then(|| Pause {
            reason: PauseReason::Step,
            note: self.note(path, step.id(), step.label()),
            params: Value::Null,
            allow_continue: true,
        })
    }

    /// Plays another action. The set of the caller has priority for a name without a set.
    fn call(&mut self, params: &Value) -> Result<(), Fault> {
        let name = params.get("name").and_then(|v| v.as_str());
        let set = params.get("set").and_then(|v| v.as_str());
        let index = params.get("index").and_then(|v| v.as_u64());
        let own_set = self.frames.iter().rev().find_map(|f| match &f.kind {
            FrameKind::Action { set, .. } => Some(set.clone()),
            _ => None,
        });
        let found = match (name, index) {
            (Some(n), _) => {
                let own = if set.is_none() { own_set.as_deref().and_then(|s| find_action(&self.library, Some(s), n)) } else { None };
                own.or_else(|| find_action(&self.library, set, n))
            }
            (None, Some(i)) => self.library.from_flat(i.min(u32::MAX as u64) as usize).map(|at| (self.library.sets[at.set].name.clone(), self.library.sets[at.set].actions[at.action].clone())),
            (None, None) => return Err(Fault::Step("Missing `name` of the action to play".into())),
        };
        let Some((set, action)) = found else {
            return Err(Fault::Step(format!("The action \"{}\" does not exist", name.unwrap_or("?"))));
        };
        let depth = self.frames.iter().filter(|f| matches!(f.kind, FrameKind::Action { .. })).count();
        if depth >= self.options.max_depth as usize {
            return Err(Fault::Limit(format!("Actions play other actions more than {} levels deep", self.options.max_depth)));
        }
        self.frames.push(Frame { steps: action.steps.clone(), pos: 0, parent: None, kind: FrameKind::Action { set, name: action.name } });
        Ok(())
    }
}

/// Finds an action in the library of the user, then in the built-in sets.
pub fn find_action(library: &Library, set: Option<&str>, name: &str) -> Option<(String, Action)> {
    [library, super::builtin::library()].into_iter().find_map(|lib| {
        let at = lib.find(set, name)?;
        Some((lib.sets[at.set].name.clone(), lib.get(at)?.clone()))
    })
}

fn fault_text(f: Fault) -> String {
    match f {
        Fault::Step(s) | Fault::Limit(s) => s,
    }
}

fn push_note(list: &mut Vec<Note>, note: Note) {
    if list.len() < MAX_NOTES {
        list.push(note);
    }
}

/// The parts of the session that belong to the document and are not in each undo step.
struct DocumentState {
    path: Option<std::path::PathBuf>,
    title: String,
    foreground: crate::rt_core::color::Rgba8,
    background: crate::rt_core::color::Rgba8,
    restore: Box<dyn FnOnce(&mut StudioSession)>,
}

macro_rules! capture {
    ($session:expr, $($field:ident),+ $(,)?) => {{
        $(let $field = $session.$field.clone();)+
        move |s: &mut StudioSession| { $(s.$field = $field;)+ }
    }};
}

impl DocumentState {
    fn capture(s: &StudioSession) -> Self {
        let fields = capture!(
            s, color_mode, bit_depth, hdr_ev_stops, hdr_aces, hdr_buffers, indexed_palette, channel_vis, solo_channel, smart_objects, paths,
            active_path_idx, variables, data_sets, active_data_set, curves_pts, ext_styles, vector_masks, alpha_channels, web_slices,
            proof_profile, gamut_warning, timeline, scene_3d,
        );
        let snapshot = s.art_history_snap.clone_surface();
        let v5 = s.v5.clone();
        Self {
            path: s.path.clone(),
            title: s.title.clone(),
            foreground: s.foreground,
            background: s.background,
            restore: Box::new(move |s| {
                fields(s);
                s.art_history_snap = snapshot;
                s.v5.restore_from(&v5);
            }),
        }
    }

    fn restore(self, s: &mut StudioSession) {
        s.path = self.path;
        s.title = self.title;
        s.foreground = self.foreground;
        s.background = self.background;
        (self.restore)(s);
    }
}

/// The number of undo steps that the session keeps.
static HISTORY_LIMIT: LazyLock<usize> = LazyLock::new(|| {
    let mut s = StudioSession::new_blank("", 1, 1, crate::rt_core::color::Rgba8::transparent());
    for _ in 0..300 {
        s.push_history("");
    }
    s.past.len().max(1)
});

/// Runs a playback and writes its result into the history.
///
/// The steps run with an empty history. At the end, the function adds one entry, or the entries
/// of all steps, to the old history. With `OnError::Undo` an error gives `Err`, and the session
/// is the same as before. A file that a step wrote stays.
pub fn execute(session: &mut StudioSession, playback: &mut Playback) -> Result<Outcome, String> {
    if session.v5.automate.depth >= MAX_SESSION_DEPTH {
        return Err(format!("Batches in actions are more than {MAX_SESSION_DEPTH} levels deep"));
    }
    let label = playback.action.clone();
    let recording = std::mem::replace(&mut session.recording, false);
    let backup = (playback.options.on_error == OnError::Undo).then(|| DocumentState::capture(session));

    let old_dirty = session.dirty;
    let mut old = OldHistory {
        past: std::mem::take(&mut session.past),
        labels: std::mem::take(&mut session.history_labels),
        future: std::mem::take(&mut session.future),
    };
    // This entry is the state before the action.
    session.push_history(label.clone());
    let mut entry = session.past.pop();
    session.history_labels = vec![label.clone()];
    // After a new document, the first entry is still necessary for an error.
    let mut first_entry = None;
    let mut new_document: Option<String> = None;
    let mut generation = session.v5.automate.generation;
    let mut dirty = old_dirty;
    let mut changed = false;
    session.dirty = false;
    session.v5.automate.depth += 1;

    let one = playback.options.one_undo_step;
    let result = playback.run(session, &mut |s, id| {
        if s.v5.automate.generation != generation {
            generation = s.v5.automate.generation;
            new_document = Some(s.history_labels.first().cloned().unwrap_or_else(|| label.clone()));
            changed = false;
            dirty = s.dirty;
            // The new document has its own history. It starts with the state after this step.
            let own_past = std::mem::take(&mut s.past);
            let own_labels = std::mem::take(&mut s.history_labels);
            s.push_history(label.clone());
            let before = std::mem::replace(&mut entry, s.past.pop());
            if first_entry.is_none() {
                first_entry = before;
            }
            s.past = own_past;
            s.history_labels = own_labels;
        } else {
            changed |= s.dirty || !s.past.is_empty();
            // A save command makes the document clean. All other commands can only make it dirty.
            dirty = if id.starts_with("file.save") { s.dirty } else { dirty || s.dirty };
        }
        s.dirty = false;
        if one {
            // A command such as Fade reads the last entry, so one entry stays.
            let extra = s.past.len().saturating_sub(1);
            s.past.drain(..extra);
        }
    });

    session.recording = recording;
    session.v5.automate.depth = session.v5.automate.depth.saturating_sub(1);
    let outcome = match result {
        Err(note) if playback.options.on_error == OnError::Undo => {
            session.past = first_entry.or(entry).into_iter().collect();
            session.undo();
            if let Some(b) = backup {
                b.restore(session);
            }
            session.past = old.past;
            session.history_labels = old.labels;
            session.future = old.future;
            session.dirty = old_dirty;
            return Err(note.error(&playback.action));
        }
        Err(note) => Outcome::Failed(note),
        Ok(outcome) => outcome,
    };
    session.dirty = dirty;
    if let Some(label) = new_document {
        // The entries of the old document do not belong to the new one.
        old = OldHistory { past: Vec::new(), labels: vec![label], future: Vec::new() };
    }
    if changed {
        old.labels.truncate(old.past.len() + 1);
        if one {
            if let Some(e) = entry {
                old.past.push(e);
                old.labels.push(label);
            }
        } else {
            let first = session.history_labels.len().saturating_sub(session.past.len());
            old.labels.extend(session.history_labels.drain(..).skip(first));
            old.past.append(&mut session.past);
        }
        old.future.clear();
        while old.past.len() > *HISTORY_LIMIT {
            old.past.remove(0);
            if old.labels.len() > 1 {
                old.labels.remove(1);
            }
        }
    }
    session.past = old.past;
    session.history_labels = old.labels;
    session.future = old.future;
    Ok(outcome)
}

/// What happens with the changes of [`run_apart`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum After {
    Keep,
    Forget,
}

/// Runs `f` with an empty history and puts the result into one undo step, or forgets it.
fn run_apart<T>(session: &mut StudioSession, label: &str, after: After, f: impl FnOnce(&mut StudioSession) -> Result<T, String>) -> Result<T, String> {
    let backup = DocumentState::capture(session);
    let recording = std::mem::replace(&mut session.recording, false);
    let generation = session.v5.automate.generation;
    let old_dirty = session.dirty;
    let old = OldHistory {
        past: std::mem::take(&mut session.past),
        labels: std::mem::take(&mut session.history_labels),
        future: std::mem::take(&mut session.future),
    };
    session.push_history(label);
    let entry = session.past.pop();
    session.history_labels = vec![label.to_string()];
    session.dirty = false;
    let result = f(session);
    session.recording = recording;
    let changed = session.dirty || !session.past.is_empty();
    if result.is_ok() && after == After::Keep && session.v5.automate.generation != generation {
        // `f` opened another document. The old history does not belong to it.
        return result;
    }
    if result.is_ok() && after == After::Keep && changed {
        session.past = old.past;
        session.history_labels = old.labels;
        session.history_labels.truncate(session.past.len() + 1);
        session.past.extend(entry);
        session.history_labels.push(label.to_string());
        while session.past.len() > *HISTORY_LIMIT {
            session.past.remove(0);
            if session.history_labels.len() > 1 {
                session.history_labels.remove(1);
            }
        }
        session.future.clear();
        session.dirty = true;
        return result;
    }
    if result.is_err() || after == After::Forget {
        session.past = entry.into_iter().collect();
        session.undo();
        backup.restore(session);
    }
    session.past = old.past;
    session.history_labels = old.labels;
    session.future = old.future;
    session.dirty = old_dirty;
    result
}

/// Runs several commands as one undo step. After an error, the session is the same as before.
/// When `f` changes nothing, the history does not get an entry.
pub fn transaction<T>(session: &mut StudioSession, label: &str, f: impl FnOnce(&mut StudioSession) -> Result<T, String>) -> Result<T, String> {
    run_apart(session, label, After::Keep, f)
}

/// Runs `f` and then returns to the document before it, for example to write a smaller copy.
pub fn without_change<T>(session: &mut StudioSession, f: impl FnOnce(&mut StudioSession) -> Result<T, String>) -> Result<T, String> {
    run_apart(session, "Temporary", After::Forget, f)
}

/// The history lists of the session before the action. The entry type is generic, so this file
/// does not depend on the contents of an undo step.
struct OldHistory<E> {
    past: Vec<E>,
    labels: Vec<String>,
    future: Vec<E>,
}

/// The result of a playback for the caller.
pub fn report(p: &Playback, outcome: &Outcome) -> Value {
    let list = |notes: &[Note]| Value::Array(notes.iter().map(Note::to_json).collect());
    let failed = match outcome {
        Outcome::Failed(n) => Some(n),
        _ => None,
    };
    let mut v = json!({
        "ok": failed.is_none() && p.errors.is_empty(),
        "action": p.action,
        "set": p.set,
        "stepsRan": p.ran,
        "finished": *outcome == Outcome::Finished,
        "skipped": list(&p.skipped),
        "errors": list(&p.errors),
        "messages": list(&p.messages),
    });
    if let Some(n) = failed {
        v["error"] = n.to_json();
    }
    if let Outcome::Paused(pause) = outcome {
        let mut w = pause.note.to_json();
        w["reason"] = json!(match pause.reason {
            PauseReason::Stop => "stop",
            PauseReason::Dialog => "dialog",
            PauseReason::Step => "step",
        });
        w["allowContinue"] = json!(pause.allow_continue);
        if pause.reason == PauseReason::Dialog {
            w["params"] = pause.params.clone();
        }
        if let Some(next) = p.next_path() {
            w["next"] = next.to_json();
        }
        v["paused"] = w;
    }
    v
}
