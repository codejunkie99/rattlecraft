//! The local neural network runtime and its models.

use serde_json::Value;

use super::{Area, AreaState};
use crate::session::{CommandSpec, StudioSession};

pub mod control;
pub mod conv;
pub mod graph;
mod kernels;
pub mod layers;
pub mod padding;
mod parallel;
#[cfg(test)]
mod reference;
pub mod tensor;
pub mod tiles;

pub const COMMANDS: &[CommandSpec] = &[];

#[derive(Clone, Default)]
pub struct State {}

impl AreaState for State {}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "neural"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn dispatch(&self, _session: &mut StudioSession, id: &str, _params: &Value) -> Result<Value, String> {
        Err(format!("Unknown command: {id}"))
    }
}
