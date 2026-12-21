//! Preset files of other editors, OpenRaster, SVG and image metadata.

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
        "formats"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn dispatch(&self, _session: &mut StudioSession, id: &str, _params: &Value) -> Result<Value, String> {
        Err(format!("Unknown command: {id}"))
    }
}
