//! Local image analysis: segmentation, inpainting, matting and noise reduction.
//!
//! All methods are classical algorithms. No neural network and no network connection is in use.
//! The user interface can use the functions directly: [`segment::Object`] for interactive
//! selection, [`subject::find`] for the subject candidates, [`fill::fill_near`] for the fill, and
//! [`progress::Progress`] to show the progress of a command and to stop it.

use std::sync::Arc;

use serde_json::Value;

pub mod commands;
pub mod denoise;
pub mod fill;
pub mod gmm;
pub mod img;
pub mod matting;
pub mod maxflow;
pub mod progress;
pub mod restore;
pub mod scene;
pub mod seam;
pub mod segment;
pub mod slic;
pub mod subject;
pub mod tone;
#[cfg(test)]
mod testimg;

use super::params::ParamSpec;
use super::{Area, AreaState};
use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};

/// The state of this area. An undo step keeps references, not copies, of the large data.
#[derive(Clone, Default)]
pub struct State {
    /// The object that the last selection command found. Corrections start from it.
    pub object: Option<Arc<segment::Object>>,
    /// The candidates of the last Select Subject command, the best first.
    pub candidates: Arc<Vec<subject::Candidate>>,
    /// The progress of the command that runs now. A clone works on another thread.
    pub progress: progress::Progress,
    /// The last analyzed image with its check value.
    model: Option<(u64, Arc<segment::ImageModel>)>,
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        *self = State { progress: self.progress.clone(), ..Default::default() };
    }

    fn restore_from(&mut self, snapshot: &Self) {
        // The progress handle belongs to the application, not to the document.
        *self = State { progress: self.progress.clone(), ..snapshot.clone() };
    }
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "ai"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        commands::COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        commands::OVERRIDES
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        commands::params(id)
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        commands::dispatch(session, id, params)
    }
}
