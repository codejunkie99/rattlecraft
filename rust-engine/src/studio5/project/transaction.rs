//! Commands as transactions, and the live preview for dialogs.
//!
//! A command either succeeds and adds at most one undo step, or it fails and changes nothing.
//! The session copies the state before each command. When the command fails, the session
//! restores this copy. When the command succeeds, the copy becomes the undo step. Commands can
//! run other commands, for example an action that plays recorded steps. Then the outer command
//! makes one step for all of them.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use super::clipboard::Clipboard;
use super::history::{HistoryEntry, NamedSnapshot};
use super::snapshot::{Change, Snapshot, undo_changes_area};
use super::wire::View;
use crate::rt_core::color::Rgba8;
use crate::session::{StudioSession, command_catalog};
use crate::studio5;

/// The largest number of commands that run inside each other. An action that plays itself
/// stops here with an error.
const MAX_DEPTH: u32 = 16;
/// The largest number of commands inside one command. Two actions that play each other several
/// times reach this limit long before they end.
const MAX_COMMANDS: u32 = 100_000;

/// The start of the error text when a command stops because of a defect in the program.
pub const INTERNAL_ERROR: &str = "Internal error";

/// Data of the command that runs now.
#[derive(Clone)]
pub struct Pending {
    depth: u32,
    /// The state before the undo step. `None` after the command replaced the document: then the
    /// history starts again, and the state is copied when the command asks for a step.
    base: Option<Arc<Snapshot>>,
    /// The command called `push_history`.
    requested: bool,
    /// The label from `push_history` of the outermost command.
    label: Option<String>,
    merge: Option<String>,
    /// The document can be different from `base`.
    maybe_changed: bool,
    /// The command is a history command that has not changed anything yet, so `base` is an exact
    /// copy of the document. Undo then does not compare the pixels again.
    untouched: bool,
    /// The last command inside this command saved the document, so the document is equal to its file.
    clean: bool,
    /// The document at the last save inside this command.
    saved: Option<Arc<Snapshot>>,
    /// The number of commands that ran inside the outermost command.
    commands: u32,
}

/// Everything that a command can change in the document and in its history.
pub(super) struct Rollback {
    state: Arc<Snapshot>,
    view: View,
    title: String,
    path: Option<PathBuf>,
    dirty: bool,
    past: Vec<HistoryEntry>,
    future: Vec<HistoryEntry>,
    labels: Vec<String>,
    snapshots: Vec<NamedSnapshot>,
    pending: Option<Pending>,
    origins: usize,
    clipboard: Option<Clipboard>,
    colors: (Rgba8, Rgba8),
    timeline_playing: bool,
    timeline_output: String,
    recording: bool,
    curves: [Vec<(u8, u8)>; 4],
}

impl Rollback {
    fn capture(s: &mut StudioSession) -> Self {
        Self {
            state: s.capture_state(),
            view: View::capture(s),
            title: s.title.clone(),
            path: s.path.clone(),
            dirty: s.dirty,
            past: s.past.clone(),
            future: s.future.clone(),
            labels: s.history_labels.clone(),
            snapshots: s.history.snapshots().to_vec(),
            pending: s.history.pending.clone(),
            origins: s.history.replaced_origins.len(),
            clipboard: s.clipboard.clone(),
            colors: (s.foreground, s.background),
            timeline_playing: s.timeline.playing,
            timeline_output: s.timeline.out_path.clone(),
            recording: s.recording,
            curves: s.curves_pts.clone(),
        }
    }

    fn restore(&self, s: &mut StudioSession) {
        self.state.restore_exactly(s);
        self.view.apply(s);
        s.title = self.title.clone();
        s.path = self.path.clone();
        s.dirty = self.dirty;
        self.restore_history(s);
        s.history.pending = self.pending.clone();
        while s.history.replaced_origins.len() > self.origins {
            if let Some(origin) = s.history.replaced_origins.pop() {
                s.art_history_snap = origin;
            }
        }
        s.clipboard = self.clipboard.clone();
        (s.foreground, s.background) = self.colors;
        s.timeline.playing = self.timeline_playing;
        s.timeline.out_path = self.timeline_output.clone();
        s.recording = self.recording;
        s.curves_pts = self.curves.clone();
        s.history.set_head(self.state.clone());
    }

    fn restore_history(&self, s: &mut StudioSession) {
        s.past = self.past.clone();
        s.future = self.future.clone();
        s.history_labels = self.labels.clone();
        s.history.set_snapshots(self.snapshots.clone());
    }
}

/// The state before a dialog opened, and the last command that the dialog showed.
pub struct Preview {
    start: Rollback,
    applied: Option<Applied>,
}

struct Applied {
    id: String,
    params: Value,
    result: Value,
}

/// The name of a command in the history: the menu label without the dots.
fn step_label(id: &str) -> String {
    let label = command_catalog().iter().find(|c| c.id == id).map_or(id, |c| c.label);
    label.trim_end_matches('…').trim_end_matches("...").to_string()
}

/// Commands that change only the user interface. They can run while a preview is open. The
/// commands that add and remove guides are different, because guides belong to the document.
fn is_view_command(id: &str) -> bool {
    let changes_guides = id.contains("Guide") && !id.contains("toggle");
    ["view.", "window.", "help."].iter().any(|p| id.starts_with(p)) && !changes_guides
}

fn is_history_command(id: &str) -> bool {
    id.starts_with("history.") || matches!(id, "edit.undo" | "edit.redo" | "edit.toggleLastState")
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> &str {
    payload.downcast_ref::<String>().map(String::as_str).or_else(|| payload.downcast_ref::<&str>().copied()).unwrap_or("unknown cause")
}

/// Runs `f`. On an error, and also on a panic, the session goes back to `start`. The caller
/// must drop `start` before it adds the undo step, because `start` keeps the memory of the
/// oldest steps in use.
fn attempt<T>(s: &mut StudioSession, start: &Rollback, f: impl FnOnce(&mut StudioSession) -> Result<T, String>) -> Result<T, String> {
    let depth = start.pending.as_ref().map_or(0, |p| p.depth);
    if depth >= MAX_DEPTH {
        return Err(format!("The commands call each other more than {MAX_DEPTH} times. Check for an action that plays itself."));
    }
    let commands = start.pending.as_ref().map_or(0, |p| p.commands) + 1;
    if commands > MAX_COMMANDS {
        return Err(format!("The command runs more than {MAX_COMMANDS} other commands. Check for an action that plays itself."));
    }
    s.history.pending = Some(match &start.pending {
        Some(p) => Pending {
            depth: depth + 1,
            // An earlier command of this action replaced the document.
            base: p.base.clone().or_else(|| Some(start.state.clone())),
            maybe_changed: true,
            untouched: false,
            clean: false,
            commands,
            ..p.clone()
        },
        None => Pending {
            depth: 1,
            base: Some(start.state.clone()),
            requested: false,
            label: None,
            merge: None,
            maybe_changed: true,
            untouched: false,
            clean: false,
            saved: None,
            commands,
        },
    });
    // A defect in one filter must not destroy the work of the user, so a panic is an error.
    let result = catch_unwind(AssertUnwindSafe(|| f(s)))
        .unwrap_or_else(|p| Err(format!("{INTERNAL_ERROR}: {}. The document did not change.", panic_text(&*p))));
    match &result {
        Ok(_) => {
            if let Some(p) = &mut s.history.pending {
                p.depth -= 1;
            }
        }
        Err(_) => start.restore(s),
    }
    result
}

/// Runs the work of another area after a command is complete. A defect there must not end the
/// program, so a panic only stops this work.
fn guarded(s: &mut StudioSession, work: impl FnOnce(&mut StudioSession)) {
    let _ = catch_unwind(AssertUnwindSafe(|| work(s)));
}

/// Ends the outermost command and adds its undo step. `area` is the Studio v5 area of the
/// command: when the document fields did not change, the state of this area can have changed.
fn commit(s: &mut StudioSession, label: &str, merge: Option<String>, area: Option<&str>, view: View) {
    let Some(p) = s.history.pending.take() else { return };
    s.history.replaced_origins.clear();
    let changed = p.requested
        || match &p.base {
            Some(base) if p.maybe_changed => match base.change_in(s) {
                Change::Document => true,
                change => {
                    let area_changed = area.is_some_and(|a| undo_changes_area(a, base.v5(), &s.v5));
                    if !area_changed && (change == Change::Cursor || view != View::capture(s)) {
                        s.history.bump_revision();
                    }
                    area_changed
                }
            },
            _ => false,
        };
    if changed {
        s.update_areas();
    }
    match (changed, p.base) {
        (true, Some(base)) => {
            s.dirty = !p.clean && p.saved.is_none_or(|saved| saved.change_in(s) == Change::Document);
            s.push_entry(p.label.unwrap_or_else(|| label.to_string()), base, p.merge.or(merge));
        }
        _ => s.enforce_history_limits(),
    }
}

impl StudioSession {
    /// Runs a command with JSON parameters. A command that fails changes nothing. A command
    /// that changes the document adds exactly one undo step.
    pub fn dispatch(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        self.run_command(id, params, None)
    }

    /// Runs a command as a part of a series, for example one step of a slider drag. The series
    /// makes one undo step. See [`Self::push_history_merged`].
    pub fn dispatch_merged(&mut self, id: &str, params: &Value, key: &str) -> Result<Value, String> {
        let key = self.merge_key(key);
        self.run_command(id, params, Some(key))
    }

    fn run_command(&mut self, id: &str, params: &Value, merge: Option<String>) -> Result<Value, String> {
        let outermost = self.history.pending.is_none();
        if outermost && self.history.is_previewing() && !is_view_command(id) {
            self.cancel_preview();
            if id == "edit.undo" {
                return Ok(json!({"ok": true, "previewCanceled": true}));
            }
        }
        let start = Rollback::capture(self);
        let result = attempt(self, &start, |s| {
            if let Some(p) = &mut s.history.pending {
                p.untouched = outermost && is_history_command(id);
            }
            s.execute(id, params)
        })?;
        if outermost {
            let view = start.view;
            drop(start);
            commit(self, &step_label(id), merge, studio5::area_of(id).map(|a| a.name()), view);
            let result = Ok(result);
            // An action must not go back in the history of another document.
            if !is_history_command(id) {
                studio5::automate::record(self, id, params, &result);
            }
            return result;
        }
        Ok(result)
    }

    /// Brings the data that areas keep next to the layers up to date after a change of the
    /// document. Undo, redo and open also call this function. A command that changed nothing
    /// does not, because the work costs time in a document with more than 8 bits.
    pub(super) fn update_areas(&mut self) {
        // An error means that a color profile cannot convert the pixels. The 8-bit pixels of the
        // command are correct, and the next change tries again, so the command does not fail.
        guarded(self, |s| drop(studio5::deep::sync(s)));
        // This draws all vector masks, so it runs only for a deleted layer or a missing mask.
        let gone = |id: &u32| self.doc.find_layer_index(*id).is_none();
        let vector = &self.v5.vector;
        let stale = vector.shapes.keys().any(gone)
            || vector.masks.keys().any(|id| gone(id) || !self.vector_masks.contains_key(id))
            || self.vector_masks.keys().any(gone);
        if stale {
            guarded(self, studio5::vector::refresh);
        }
    }

    /// Runs `f` as one undo step with the name `label`. When `f` returns an error, the document
    /// and the history do not change. Areas and the user interface use this function to combine
    /// several changes.
    pub fn transaction<T>(&mut self, label: &str, f: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        let outermost = self.history.pending.is_none();
        if outermost {
            self.cancel_preview();
        }
        let start = Rollback::capture(self);
        let result = attempt(self, &start, f)?;
        if outermost {
            let view = start.view;
            drop(start);
            commit(self, label, None, None, view);
        }
        Ok(result)
    }

    /// Runs `f` and then restores the state before it, also when `f` succeeds. Use it to
    /// export variants of the document.
    pub fn without_change<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        if self.history.pending.is_none() {
            self.cancel_preview();
        }
        let start = Rollback::capture(self);
        let result = attempt(self, &start, f);
        start.restore(self);
        result
    }

    /// Runs `f`, which replaces the document, as a normal undo step. The history stays.
    pub(super) fn replace_as_step(&mut self, label: &str, f: impl FnOnce(&mut Self) -> Result<(), String>) -> Result<(), String> {
        self.transaction(label, |s| {
            let start = Rollback::capture(s);
            let base = s.history.pending.as_ref().and_then(|p| p.base.clone());
            // The open contents of a smart object have the only link to the outer document.
            let edit = s.v5.smart.edit.clone();
            f(s)?;
            s.v5.smart.edit = edit;
            start.restore_history(s);
            s.history.set_head(start.state.clone());
            s.rebase_pending(base.or(Some(start.state)));
            s.request_step(label.to_string(), None);
            Ok(())
        })
    }

    /// Reports that the document is equal to its file.
    pub(super) fn mark_clean(&mut self) {
        self.dirty = false;
        if self.history.pending.is_some() {
            let state = self.capture_state();
            if let Some(p) = &mut self.history.pending {
                (p.clean, p.saved) = (true, Some(state));
            }
        }
    }

    /// True when the document has changes that are not in its file. `dirty` gets its value at the end of the outermost
    /// command, so an action must ask this function between its steps.
    pub(in crate::studio5) fn has_unsaved_changes(&self) -> bool {
        let Some(p) = &self.history.pending else { return self.dirty };
        let differs = |state: &Arc<Snapshot>| state.change_in(self) == Change::Document;
        match &p.saved {
            _ if p.clean => false,
            Some(saved) => differs(saved),
            None => self.dirty || p.requested || p.base.as_ref().is_some_and(differs),
        }
    }

    /// True when the last command inside the running command saved the complete document. A flat
    /// copy of a document with layers does not count.
    pub(in crate::studio5) fn saved_by_command(&self) -> bool {
        self.history.pending.as_ref().is_some_and(|p| p.clean)
    }

    fn execute(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        match studio5::dispatch(self, id, params) {
            Some(result) => result,
            None => self.dispatch_base(id, params),
        }
    }

    /// Marks the undo step of the running command.
    pub(super) fn request_step(&mut self, label: String, merge: Option<String>) {
        if self.history.pending.as_ref().is_some_and(|p| p.base.is_none()) {
            let base = self.capture_state();
            self.rebase_pending(Some(base));
        }
        if let Some(p) = &mut self.history.pending {
            p.requested = true;
            p.untouched = false;
            (p.clean, p.saved) = (false, None);
            // The name of a nested command is not the name of the complete step.
            if p.depth == 1 && p.label.is_none() {
                p.label = Some(label);
            }
            if p.merge.is_none() {
                p.merge = merge;
            }
        }
    }

    /// Undo inside a command, after the command asked for a step: the state before the step
    /// comes back and the command makes no step.
    pub(super) fn take_back_requested_step(&mut self) -> bool {
        let Some(p) = &mut self.history.pending else { return false };
        if !p.requested {
            return false;
        }
        let Some(base) = p.base.clone() else { return false };
        (p.requested, p.label, p.maybe_changed) = (false, None, false);
        base.restore(self, None);
        true
    }

    /// An exact copy of the current state, if the running command knows one.
    pub(super) fn untouched_command_state(&self) -> Option<Arc<Snapshot>> {
        self.history.pending.as_ref().filter(|p| p.untouched).and_then(|p| p.base.clone())
    }

    /// The running command went to another state of the history, or it replaced the document.
    pub(super) fn rebase_pending(&mut self, base: Option<Arc<Snapshot>>) {
        if let Some(p) = &mut self.history.pending {
            if base.is_none() {
                p.saved = None;
            }
            (p.base, p.requested, p.label) = (base, false, None);
            (p.maybe_changed, p.untouched) = (false, false);
        }
    }

    /// Starts the live preview of a dialog. The current state becomes the state that
    /// [`Self::preview`] starts from. A preview that is still open is canceled first.
    pub fn begin_preview(&mut self) {
        if self.history.pending.is_some() {
            return;
        }
        self.cancel_preview();
        let start = Rollback::capture(self);
        self.history.preview = Some(Box::new(Preview { start, applied: None }));
    }

    /// Runs a command from the state at [`Self::begin_preview`] and shows the result. The
    /// history does not change. When the command fails, the start state comes back.
    pub fn preview(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        if self.history.pending.is_some() {
            return Err("A command cannot open a preview".into());
        }
        let Some(mut p) = self.history.preview.take() else {
            return Err("No preview is open. Call begin_preview first.".into());
        };
        p.start.restore(self);
        let result = attempt(self, &p.start, |s| {
            let result = s.execute(id, params)?;
            s.update_areas();
            Ok(result)
        });
        self.history.pending = None;
        // Undo and other history commands also run in a preview, but they must not change the
        // history of the document.
        p.start.restore_history(self);
        self.dirty = p.start.dirty;
        self.history.bump_revision();
        p.applied = result.as_ref().ok().map(|r| Applied { id: id.to_string(), params: params.clone(), result: r.clone() });
        self.history.preview = Some(p);
        result
    }

    /// The flat image of the state at [`Self::begin_preview`], if a preview is open.
    pub fn preview_start_picture(&self) -> Option<crate::rt_core::raster::Surface> {
        self.history.preview.as_ref().map(|p| p.start.state.to_session("state").composite_output())
    }

    /// Ends the preview and keeps the result as exactly one undo step. An empty label gives the
    /// name of the command. Returns false when no preview is open or when the last preview
    /// failed: then the start state comes back and the history does not change.
    pub fn commit_preview(&mut self, label: &str) -> bool {
        let Some(p) = self.history.preview.take() else { return false };
        let Preview { start, applied } = *p;
        let Some(Applied { id, params, result }) = applied else {
            start.restore(self);
            self.history.bump_revision();
            return false;
        };
        let state = start.state.clone();
        drop(start);
        self.history.replaced_origins.clear();
        self.dirty = true;
        let label = if label.trim().is_empty() { step_label(&id) } else { label.to_string() };
        self.push_entry(label, state, None);
        if !is_history_command(&id) {
            studio5::automate::record(self, &id, &params, &Ok(result));
        }
        true
    }

    /// Ends the preview and restores the exact state at [`Self::begin_preview`]. Returns false
    /// when no preview is open.
    pub fn cancel_preview(&mut self) -> bool {
        let Some(p) = self.history.preview.take() else { return false };
        p.start.restore(self);
        self.history.bump_revision();
        true
    }
}
