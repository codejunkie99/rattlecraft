//! Photoshop PSD and PSB files with groups, masks, effects and preserved unknown blocks.

pub mod bytes;
pub mod codec;
pub mod color;
pub mod effects;
pub mod gradient;
pub mod mask;
pub mod model;
pub mod path;
pub mod pattern;
#[cfg(test)]
mod tests;

use serde_json::Value;

use super::{Area, AreaState};
use crate::session::{CommandSpec, StudioSession};

pub const COMMANDS: &[CommandSpec] = &[];

#[derive(Clone, Default)]
pub struct State {}

impl AreaState for State {}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "psd"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn dispatch(&self, _session: &mut StudioSession, id: &str, _params: &Value) -> Result<Value, String> {
        Err(format!("Unknown command: {id}"))
    }
}
