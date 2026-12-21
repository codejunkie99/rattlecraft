//! Pen telemetry and the brush engine.

pub mod bristle;
pub mod brush;
pub mod curve;
pub mod dabs;
pub mod erodible;
pub mod library;
pub mod mixer;
pub mod painter;
pub mod pen;
pub mod stamp;
pub mod stroke;
pub mod symmetry;
pub mod tip;
pub mod util;

use serde_json::Value;

use super::{Area, AreaState};
use crate::session::{CommandSpec, StudioSession};

pub const COMMANDS: &[CommandSpec] = &[];

#[derive(Clone, Default)]
pub struct State {
    /// The shape of worn erodible tips, by the name of the brush.
    pub wear: std::collections::HashMap<String, erodible::Wear>,
}

impl AreaState for State {}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "stylus"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn dispatch(&self, _session: &mut StudioSession, id: &str, _params: &Value) -> Result<Value, String> {
        Err(format!("Unknown command: {id}"))
    }
}
