//! Local image analysis: segmentation, inpainting, matting and noise reduction.

use serde_json::Value;

pub mod gmm;
pub mod img;
pub mod maxflow;
pub mod progress;
pub mod segment;
pub mod slic;
pub mod subject;
#[cfg(test)]
mod testimg;

use super::{Area, AreaState};
use crate::session::{CommandSpec, StudioSession};

pub const COMMANDS: &[CommandSpec] = &[];

#[derive(Clone, Default)]
pub struct State {}

impl AreaState for State {}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "ai"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn dispatch(&self, _session: &mut StudioSession, id: &str, _params: &Value) -> Result<Value, String> {
        Err(format!("Unknown command: {id}"))
    }
}
