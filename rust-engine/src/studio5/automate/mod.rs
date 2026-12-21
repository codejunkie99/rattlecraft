//! Actions, batch processing, layer comps, data sets and scripts.
//!
//! Two kinds of state live here. Application state stays when the user opens another document:
//! the actions, the recorder and the playback speed. Document state belongs to the project
//! file: the layer comps, the variables and the data sets.

use std::sync::Arc;

use serde_json::Value;

use super::params::{ParamSpec, Params};
use super::{Area, AreaState};
use crate::color_modes::DataSet;
use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};

pub mod actions;
pub mod atn;
pub mod builtin;
pub mod expr;
mod legacy;
pub mod model;
pub mod player;
pub mod scope;
mod specs;
#[cfg(test)]
mod tests;
pub mod variables;

pub use actions::record;

use model::{ActionRef, Library, StepPath};

/// Number of library versions that `actions.undoEdit` can return to.
const MAX_EDITS: usize = 50;

#[derive(Clone)]
pub struct State {
    // Application state.
    pub library: Arc<Library>,
    /// The active action. The action index is not valid for a set without actions.
    pub active: ActionRef,
    /// The active step. "Step forward" starts here.
    pub cursor: StepPath,
    pub speed: actions::Speed,
    /// An action that waits for `actions.resume`.
    pub paused: Option<Arc<player::Playback>>,
    /// The place for the next recorded step. `None` is the end of the action.
    record_at: Option<StepPath>,
    edits: Arc<Vec<Arc<Library>>>,
    mirror: legacy::Mirror,
    /// Number of players and batches around the current command.
    pub(crate) depth: u32,
    /// Increases with each new document, so the player can see that a step opened a file.
    pub(crate) generation: u64,

    // Document state.
    pub variables: Arc<Vec<variables::Variable>>,
    pub data_sets: Arc<Vec<DataSet>>,
    pub active_data_set: usize,
}

impl Default for State {
    fn default() -> Self {
        Self {
            library: Arc::default(),
            active: ActionRef::default(),
            cursor: StepPath(vec![0]),
            speed: actions::Speed::default(),
            paused: None,
            record_at: None,
            edits: Arc::default(),
            mirror: legacy::Mirror::default(),
            depth: 0,
            generation: 0,
            variables: Arc::default(),
            data_sets: Arc::default(),
            active_data_set: 0,
        }
    }
}

impl State {
    fn remember(&mut self, old: Arc<Library>) {
        let edits = Arc::make_mut(&mut self.edits);
        if edits.len() >= MAX_EDITS {
            edits.remove(0);
        }
        edits.push(old);
    }
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        self.generation += 1;
        self.variables = Arc::default();
        self.data_sets = Arc::default();
        self.active_data_set = 0;
        self.mirror.forget_document();
    }

    fn restore_from(&mut self, snapshot: &Self) {
        self.variables = snapshot.variables.clone();
        self.data_sets = snapshot.data_sets.clone();
        self.active_data_set = snapshot.active_data_set;
    }
}

/// A text parameter. A blank text is the same as no parameter, because a dialog sends all fields.
pub(crate) fn text_param<'a>(p: &Params<'a>, key: &str) -> Result<Option<&'a str>, String> {
    Ok(p.str(key)?.filter(|s| !s.trim().is_empty()))
}

/// Commands with the prefix `actions.` that a step can run.
pub(crate) fn can_run_in_action(id: &str) -> bool {
    matches!(id, "actions.play" | "actions.setColors")
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "automate"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        specs::COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        specs::OVERRIDES
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        specs::params(id)
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        legacy::pull(session);
        let p = Params(params);
        let result = actions::dispatch(session, id, &p).unwrap_or_else(|| Err(format!("Unknown command: {id}")));
        legacy::push(session);
        result
    }

    fn after_open(&self, session: &mut StudioSession, _name: &str, _bytes: &[u8]) {
        // The simple lists of the session show the data of a project file at once.
        legacy::pull(session);
        legacy::push(session);
    }
}
