//! Actions, batch processing, layer comps, data sets and scripts.
//!
//! Two kinds of state live here. Application state stays when the user opens another document:
//! the actions, the recorder and the playback speed. Document state belongs to the project
//! file: the layer comps, the variables and the data sets.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

use super::params::{ParamSpec, Params};
use super::{Area, AreaState, Chunk};
use crate::color_modes::DataSet;
use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};

pub mod actions;
pub mod atn;
pub mod batch;
pub mod builtin;
pub mod comps;
pub mod csv;
pub mod expr;
pub mod images;
mod legacy;
mod metadata;
pub mod model;
pub mod output;
pub mod player;
pub mod resample;
pub mod scope;
pub mod scripts;
pub mod sheets;
mod specs;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_files;
pub mod variables;
mod watermark;

pub use actions::record;

use model::{ActionRef, Library, StepPath};

/// x, y, width and height.
type Box4 = (i32, i32, u32, u32);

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

    /// The progress of the last batch. Another thread can read it and cancel the batch.
    pub progress: Arc<batch::Progress>,

    // Document state.
    pub variables: Arc<Vec<variables::Variable>>,
    pub data_sets: Arc<Vec<DataSet>>,
    pub active_data_set: usize,
    pub comps: Arc<comps::Comps>,
    /// The file and the rows of the data sets.
    pub origin: Arc<variables::Origin>,
    /// The template box and the result box of each layer with a picture variable.
    pub(crate) placed: Arc<HashMap<u32, (Box4, Box4)>>,
    /// The document state before a data set preview.
    pub preview: Option<Arc<variables::Preview>>,
    /// Layer ids from "Select Layers by Filter".
    pub selected_layers: Arc<Vec<u32>>,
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
            progress: Arc::default(),
            variables: Arc::default(),
            data_sets: Arc::default(),
            active_data_set: 0,
            comps: Arc::default(),
            origin: Arc::default(),
            placed: Arc::default(),
            preview: None,
            selected_layers: Arc::default(),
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
        self.comps = Arc::default();
        self.origin = Arc::default();
        self.placed = Arc::default();
        self.preview = None;
        self.selected_layers = Arc::default();
        self.mirror.forget_document();
    }

    fn restore_from(&mut self, snapshot: &Self) {
        self.variables = snapshot.variables.clone();
        self.data_sets = snapshot.data_sets.clone();
        self.active_data_set = snapshot.active_data_set;
        self.comps = snapshot.comps.clone();
        self.origin = snapshot.origin.clone();
        self.placed = snapshot.placed.clone();
        self.preview = snapshot.preview.clone();
        self.selected_layers = snapshot.selected_layers.clone();
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        let mut out = Vec::new();
        if !self.variables.is_empty() || !self.data_sets.is_empty() {
            out.push(Chunk::new("variables", variables::to_json(self).to_string().into_bytes()));
        }
        if !self.comps.list.is_empty() {
            out.push(Chunk::new("comps", comps::to_json(&self.comps).to_string().into_bytes()));
        }
        out
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        let mut next = self.clone();
        for c in chunks {
            let json = || serde_json::from_slice::<Value>(&c.data).map_err(|e| format!("The project data \"{}\" is damaged: {e}", c.name));
            match c.name.as_str() {
                "variables" => variables::from_json(&mut next, &json()?)?,
                "comps" => next.comps = Arc::new(comps::from_json(&json()?)?),
                _ => {}
            }
        }
        *self = next;
        Ok(())
    }
}

impl State {
    /// The actions and the playback speed as JSON, for the settings file of the application.
    pub fn save_application(&self) -> Value {
        json!({"actions": model::library_to_sets(&self.library), "speed": self.speed.name(), "pauseMs": self.speed.delay_ms()})
    }

    /// Reads the result of [`State::save_application`].
    pub fn load_application(&mut self, v: &Value) -> Result<(), String> {
        let library = model::library_from_json(v.get("actions").ok_or("The settings have no `actions`")?, "Actions")?;
        self.speed = actions::Speed::from_settings(
            v.get("speed").and_then(Value::as_str).unwrap_or(""),
            v.get("pauseMs").and_then(Value::as_u64).unwrap_or(0),
        );
        self.library = Arc::new(library);
        (self.active, self.cursor, self.paused, self.record_at) = (ActionRef::default(), StepPath(vec![0]), None, None);
        Ok(())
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
        let result = actions::dispatch(session, id, &p)
            .or_else(|| scripts::dispatch(session, id, &p))
            .or_else(|| variables::dispatch(session, id, &p))
            .or_else(|| comps::dispatch(session, id, &p))
            .or_else(|| batch::dispatch(session, id, &p))
            .or_else(|| sheets::dispatch(session, id, &p))
            .unwrap_or_else(|| match id {
                "file.automate.watermark" => watermark::watermark(session, &p),
                _ => Err(format!("Unknown command: {id}")),
            });
        legacy::push(session);
        result
    }

    fn after_open(&self, session: &mut StudioSession, _name: &str, _bytes: &[u8]) {
        // The simple lists of the session show the data of a project file at once.
        legacy::pull(session);
        legacy::push(session);
    }
}
