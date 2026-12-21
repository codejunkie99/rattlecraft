//! Keyframe timeline, animated images, video files and sound.

pub mod codec;
pub mod eval;
pub mod interp;
pub mod media;
pub mod model;
pub mod style;
pub mod textwarp;
pub mod time;
pub mod transform;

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
        "motion"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn dispatch(&self, _session: &mut StudioSession, id: &str, _params: &Value) -> Result<Value, String> {
        Err(format!("Unknown command: {id}"))
    }
}
