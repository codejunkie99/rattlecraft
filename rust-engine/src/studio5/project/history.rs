//! Undo, redo, the list of history states, and named snapshots.
//!
//! The history is a line of states. `past[i]` holds state `i` and the label of the command that
//! ran next. The session itself is state `past.len()`. `future` holds the undone states, and
//! its last entry is the next one to redo. `history_labels[i]` is the label of state `i`.

use std::sync::Arc;

use super::snapshot::Snapshot;
use super::tiles::MemoryMeter;
use super::transaction::{Pending, Preview};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Document, Layer};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;

pub const DEFAULT_MAX_STEPS: usize = 50;
pub const DEFAULT_MEMORY_BUDGET: usize = 1 << 30;
/// The largest number of steps that a caller can set.
pub const MAX_STEPS: usize = 1000;

/// One history step.
#[derive(Clone)]
pub struct HistoryEntry {
    /// The name of the command.
    pub label: String,
    /// In `past`: the state before the command. In `future`: the state after the command.
    pub(super) state: Arc<Snapshot>,
    /// Steps with the same key can become one step.
    pub(super) merge: Option<String>,
}

/// A state that the user keeps with a name. The step limit does not remove it.
#[derive(Clone)]
pub struct NamedSnapshot {
    /// This number stays the same when other snapshots are deleted.
    pub id: u64,
    pub name: String,
    pub(super) state: Arc<Snapshot>,
}

/// Names one state of the document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateRef {
    /// A position in `history_labels`. `past.len()` is the current state.
    Step(usize),
    /// The id of a named snapshot.
    Snapshot(u64),
}

/// Settings and internal data of the history of one session.
pub struct History {
    max_steps: usize,
    memory_budget: usize,
    meter: MemoryMeter,
    /// The last copy of the document. The next copy shares its equal parts.
    head: Option<Arc<Snapshot>>,
    snapshots: Vec<NamedSnapshot>,
    next_snapshot_id: u64,
    revision: u64,
    /// True after `toggle_last_state` went back. The next call goes forward again.
    toggled: bool,
    /// True while a series of merged steps can continue.
    merging: bool,
    /// The command that runs now.
    pub(super) pending: Option<Pending>,
    pub(super) preview: Option<Box<Preview>>,
    /// Source pixels of the art history brush that `replace_document` removed. A command that
    /// fails later puts them back.
    pub(super) replaced_origins: Vec<Surface>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            max_steps: DEFAULT_MAX_STEPS,
            memory_budget: DEFAULT_MEMORY_BUDGET,
            meter: MemoryMeter::default(),
            head: None,
            snapshots: Vec::new(),
            next_snapshot_id: 1,
            revision: 0,
            toggled: false,
            merging: false,
            pending: None,
            preview: None,
            replaced_origins: Vec::new(),
        }
    }
}

impl History {
    /// The largest number of undo steps.
    pub fn max_steps(&self) -> usize {
        self.max_steps
    }

    /// The memory limit for all states, in bytes.
    pub fn memory_budget(&self) -> usize {
        self.memory_budget
    }

    /// The memory that all states use together, in bytes. Shared pixels count one time.
    pub fn memory_used(&self) -> usize {
        self.meter.bytes()
    }

    pub fn snapshots(&self) -> &[NamedSnapshot] {
        &self.snapshots
    }

    pub fn is_previewing(&self) -> bool {
        self.preview.is_some()
    }

    /// Prepares the history for a new document. The settings, the running command and the
    /// revision continue.
    pub(super) fn for_new_document(self) -> Self {
        Self { head: None, snapshots: Vec::new(), toggled: false, merging: false, revision: self.revision + 1, preview: None, ..self }
    }

    pub(super) fn set_snapshots(&mut self, snapshots: Vec<NamedSnapshot>) {
        self.snapshots = snapshots;
    }

    pub(super) fn set_head(&mut self, state: Arc<Snapshot>) {
        self.head = Some(state);
    }

    pub(super) fn bump_revision(&mut self) {
        self.revision += 1;
    }
}

impl StudioSession {
    /// Copies the current state. The copy shares all data that did not change since the last one.
    pub(super) fn capture_state(&mut self) -> Arc<Snapshot> {
        let state = Arc::new(Snapshot::capture(self, self.history.head.as_deref(), &self.history.meter));
        self.history.head = Some(state.clone());
        state
    }

    /// Starts one undo step. Call this function before the change.
    ///
    /// Inside a command, the function only marks the step: when the command ends, the session
    /// adds exactly one step with the state before the command, also when the command calls this
    /// function many times.
    pub fn push_history(&mut self, label: impl Into<String>) {
        self.begin_step(label.into(), None);
    }

    /// Starts an undo step that continues the last step when that step has the same `key`, the
    /// same active layer, and no other step came between. Use it for a series of small changes
    /// that the user sees as one change: a nudge with the arrow keys, or a drag of a slider.
    /// [`Self::end_merge`] ends the series.
    pub fn push_history_merged(&mut self, label: impl Into<String>, key: &str) {
        let key = self.merge_key(key);
        self.begin_step(label.into(), Some(key));
    }

    /// Ends a series of merged steps, for example when the user releases the mouse button. The
    /// next step with the same key is a new undo step.
    pub fn end_merge(&mut self) {
        self.history.merging = false;
    }

    pub(super) fn merge_key(&self, key: &str) -> String {
        let layer = self.doc.layers.get(self.doc.active_layer).map_or(0, |l| l.id);
        format!("{key}#{layer}")
    }

    fn begin_step(&mut self, label: String, merge: Option<String>) {
        self.dirty = true;
        if self.history.pending.is_some() {
            self.request_step(label, merge);
            return;
        }
        // The caller changes the document next, so a preview that is still open is not valid.
        self.cancel_preview();
        let state = self.capture_state();
        self.push_entry(label, state, merge);
    }

    /// Adds a step. `state` is the state before the step.
    pub(super) fn push_entry(&mut self, label: String, state: Arc<Snapshot>, merge: Option<String>) {
        self.history.toggled = false;
        self.history.revision += 1;
        let continues = merge.is_some() && self.history.merging && self.future.is_empty() && self.past.last().is_some_and(|e| e.merge == merge);
        if continues {
            return;
        }
        self.history.merging = merge.is_some();
        self.past.push(HistoryEntry { label, state, merge });
        self.future.clear();
        self.rebuild_history_labels();
        self.enforce_history_limits();
    }

    /// Sets the largest number of steps (1 to 1000) and the memory limit in bytes. The session
    /// removes the oldest steps when one limit is exceeded, but it always keeps one step.
    pub fn set_history_limits(&mut self, max_steps: usize, memory_budget: usize) {
        self.history.max_steps = max_steps.clamp(1, MAX_STEPS);
        self.history.memory_budget = memory_budget;
        self.enforce_history_limits();
    }

    /// Removes the oldest steps until the history is inside its limits. While a command or a
    /// preview runs, a second copy of the history keeps the memory in use. Then the memory
    /// count would not go down, so the function waits until the end of the command.
    pub(super) fn enforce_history_limits(&mut self) {
        if self.history.pending.is_some() || self.history.is_previewing() {
            return;
        }
        let steps = self.past.len() + self.future.len();
        while self.past.len() > self.history.max_steps || (self.past.len() > 1 && self.history.meter.bytes() > self.history.memory_budget) {
            let oldest = self.past.remove(0);
            // State 1 becomes the first state, and its label is the label of this step.
            self.set_base_label(oldest.label);
        }
        while self.future.len() > self.history.max_steps
            || (self.past.len() + self.future.len() > 1 && self.history.meter.bytes() > self.history.memory_budget && !self.future.is_empty())
        {
            self.future.remove(0);
        }
        if self.past.len() + self.future.len() != steps {
            self.rebuild_history_labels();
        }
    }

    fn set_base_label(&mut self, label: String) {
        match self.history_labels.first_mut() {
            Some(first) => *first = label,
            None => self.history_labels.push(label),
        }
    }

    pub(super) fn rebuild_history_labels(&mut self) {
        let base = self.history_labels.first().cloned().unwrap_or_else(|| "Document".into());
        self.history_labels =
            std::iter::once(base).chain(self.past.iter().map(|e| e.label.clone())).chain(self.future.iter().rev().map(|e| e.label.clone())).collect();
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// Goes one step back. When a preview is open, the function only cancels the preview.
    pub fn undo(&mut self) -> bool {
        if self.take_back_requested_step() || (self.history.pending.is_none() && self.cancel_preview()) {
            return true;
        }
        self.can_undo() && self.jump_to_history(self.past.len() - 1)
    }

    /// Goes one step back and removes this step, so Redo does not bring it back. Use it when the user cancels a change that
    /// is not complete, or when a better result replaces the step.
    pub fn cancel_step(&mut self) -> bool {
        let steps = self.past.len();
        let done = self.undo();
        if self.past.len() < steps {
            self.future.pop();
            self.rebuild_history_labels();
        }
        done
    }

    /// Goes one step forward.
    pub fn redo(&mut self) -> bool {
        self.can_redo() && self.jump_to_history(self.past.len() + 1)
    }

    /// Goes to a state in `history_labels` (0 is the oldest state). The other states stay, so
    /// the user can go back and forward until the next change. Returns false when the index is
    /// too large.
    pub fn jump_to_history(&mut self, target: usize) -> bool {
        let current = self.past.len();
        if target > current + self.future.len() {
            return false;
        }
        if target == current {
            return true;
        }
        if self.history.pending.is_none() {
            self.cancel_preview();
        }
        let live = self.live_state();
        // All states in order, and the label of each step between two states.
        let mut labels = Vec::with_capacity(current + self.future.len());
        let mut states = Vec::with_capacity(labels.capacity() + 1);
        for e in std::mem::take(&mut self.past) {
            labels.push(e.label);
            states.push(e.state);
        }
        states.push(live.clone());
        for e in std::mem::take(&mut self.future).into_iter().rev() {
            labels.push(e.label);
            states.push(e.state);
        }
        let entry = |label: String, state: &Arc<Snapshot>| HistoryEntry { label, state: state.clone(), merge: None };
        let after = labels.split_off(target);
        self.past = labels.into_iter().zip(&states).map(|(l, s)| entry(l, s)).collect();
        self.future = after.into_iter().zip(&states[target + 1..]).map(|(l, s)| entry(l, s)).rev().collect();
        let state = states[target].clone();
        state.restore(self, Some(&live));
        self.after_move(state);
        self.update_areas();
        self.rebuild_history_labels();
        self.enforce_history_limits();
        true
    }

    /// The current state for undo. A command starts with a copy of the state, and undo runs
    /// before any change, so this copy is still exact.
    fn live_state(&mut self) -> Arc<Snapshot> {
        match self.untouched_command_state() {
            Some(state) => state,
            None => self.capture_state(),
        }
    }

    /// Updates the bookkeeping after the session went to another state.
    fn after_move(&mut self, state: Arc<Snapshot>) {
        self.dirty = true;
        self.history.toggled = false;
        self.history.merging = false;
        self.history.revision += 1;
        self.history.head = Some(state.clone());
        self.rebase_pending(Some(state));
    }

    /// Changes between the last two states: the first call goes back, the next call goes
    /// forward again. Returns false when the history is empty.
    pub fn toggle_last_state(&mut self) -> bool {
        let back = if self.history.toggled && self.can_redo() { false } else { self.can_undo() };
        let done = if back { self.undo() } else { self.redo() };
        self.history.toggled = done && back;
        done
    }

    /// Removes all steps. The document and the named snapshots stay.
    pub fn clear_history(&mut self) {
        let label = self.history_labels.get(self.past.len()).cloned().unwrap_or_else(|| "Document".into());
        self.past.clear();
        self.future.clear();
        self.history.toggled = false;
        self.history.merging = false;
        self.history_labels = vec![label];
    }

    /// Keeps the current state with a name and returns its id. An empty name gives "Snapshot N".
    pub fn new_snapshot(&mut self, name: &str) -> u64 {
        let state = self.live_state();
        let id = self.history.next_snapshot_id;
        self.history.next_snapshot_id += 1;
        let name = if name.trim().is_empty() { format!("Snapshot {id}") } else { name.trim().to_string() };
        self.history.snapshots.push(NamedSnapshot { id, name, state });
        self.enforce_history_limits();
        id
    }

    pub fn delete_snapshot(&mut self, id: u64) -> Result<(), String> {
        let i = self.history.snapshots.iter().position(|s| s.id == id).ok_or_else(|| format!("There is no snapshot {id}"))?;
        self.history.snapshots.remove(i);
        Ok(())
    }

    /// Returns to a named snapshot. This is a normal undo step.
    pub fn restore_snapshot(&mut self, id: u64) -> Result<(), String> {
        let snapshot = self.history.snapshots.iter().find(|s| s.id == id).ok_or_else(|| format!("There is no snapshot {id}"))?;
        let (label, state) = (format!("Snapshot: {}", snapshot.name), snapshot.state.clone());
        self.push_history(label);
        state.restore(self, None);
        self.update_areas();
        self.dirty = true;
        Ok(())
    }

    fn state(&self, state: StateRef) -> Result<Option<&Arc<Snapshot>>, String> {
        match state {
            StateRef::Snapshot(id) => {
                let s = self.history.snapshots.iter().find(|s| s.id == id);
                s.map(|s| Some(&s.state)).ok_or_else(|| format!("There is no snapshot {id}"))
            }
            StateRef::Step(i) if i < self.past.len() => Ok(Some(&self.past[i].state)),
            StateRef::Step(i) if i == self.past.len() => Ok(None),
            StateRef::Step(i) => {
                let back = i - self.past.len();
                let at = self.future.len().checked_sub(back).ok_or_else(|| format!("There is no history state {i}"))?;
                Ok(Some(&self.future[at].state))
            }
        }
    }

    /// The pixels of a layer in an old state, with the size and the position of the layer now.
    /// So a history brush can copy pixels with the same coordinates. Areas that the old layer
    /// did not cover are transparent.
    pub fn state_layer_pixels(&self, state: StateRef, layer_id: u32) -> Result<Surface, String> {
        let layer = self.layer_by_id(layer_id).filter(|l| l.has_pixels).ok_or("The layer has no pixels")?;
        let Some(snapshot) = self.state(state)? else { return Ok(layer.pixels.clone_surface()) };
        let (old, x, y) = snapshot.layer_pixels(layer_id).ok_or("The layer has no pixels in this history state")?;
        if (old.w, old.h, x, y) == (layer.pixels.w, layer.pixels.h, layer.offset_x, layer.offset_y) {
            return Ok(old);
        }
        let mut out = Surface::blank(layer.pixels.w, layer.pixels.h);
        super::clipboard::copy_rect(&old, x, y, &mut out, layer.offset_x, layer.offset_y);
        Ok(out)
    }

    /// The flat image of an old state.
    pub fn state_composite(&self, state: StateRef) -> Result<Surface, String> {
        Ok(match self.state(state)? {
            None => self.composite_output(),
            Some(s) => s.to_session("state").composite_output(),
        })
    }

    /// A new session with the document of an old state, for a new tab. It has the colors and
    /// the file limits of this session, and an empty history.
    pub fn session_from_state(&self, state: StateRef) -> Result<StudioSession, String> {
        let title = format!("{} copy", self.title);
        let mut s = match self.state(state)? {
            Some(snapshot) => snapshot.to_session(title),
            None => Snapshot::capture(self, None, &MemoryMeter::default()).to_session(title),
        };
        (s.foreground, s.background, s.io) = (self.foreground, self.background, self.io.clone());
        s.autosave_path = self.autosave_path.clone();
        s.history_labels = vec!["New Document from State".into()];
        s.dirty = true;
        Ok(s)
    }

    /// Replaces the document with an old state as a new document without a file.
    pub fn replace_with_state(&mut self, state: StateRef) -> Result<(), String> {
        let snapshot = match self.state(state)? {
            Some(s) => s.clone(),
            None => self.capture_state(),
        };
        let title = format!("{} copy", self.title);
        self.replace_document(Document::new(1, 1, Rgba8::transparent()), title, None);
        snapshot.restore(self, None);
        self.update_areas();
        self.history_labels = vec!["New Document from State".into()];
        self.dirty = true;
        Ok(())
    }

    /// A number that changes with each change of the document. It never goes back, also not with
    /// undo or when a new document replaces the old one.
    pub fn revision(&self) -> u64 {
        self.history.revision
    }

    /// True when the document changed after the caller read `revision`.
    pub fn changed_since(&self, revision: u64) -> bool {
        self.history.revision != revision
    }

    /// Reports a direct change of the public fields. Commands and tool functions do this
    /// themselves.
    pub fn touch(&mut self) {
        self.dirty = true;
        self.history.revision += 1;
    }

    pub fn layer_by_id(&self, id: u32) -> Option<&Layer> {
        self.doc.layers.iter().find(|l| l.id == id)
    }

    pub fn layer_by_id_mut(&mut self, id: u32) -> Option<&mut Layer> {
        self.doc.layers.iter_mut().find(|l| l.id == id)
    }
}
