//! Adjustment layers and image adjustments with the complete Photoshop parameters.

use std::sync::Arc;

use serde_json::Value;

use super::{Area, AreaState};
use crate::session::{CommandSpec, StudioSession};

pub mod curve;
pub mod gradient;
pub mod lut;
pub mod tone;

pub const COMMANDS: &[CommandSpec] = &[];

/// The prepared form of one adjustment: tables and constants that are ready for fast use.
pub trait PixelAdjustment: Send + Sync {
    /// Changes one straight RGB color. The values use the transfer curve of the document.
    /// The range 0..1 is nominal, and a 32-bit document can contain larger values.
    fn apply(&self, rgb: [f32; 3]) -> [f32; 3];
}

#[derive(Clone, Default)]
pub struct State {}

impl State {
    /// Returns the prepared adjustment of a layer. `None` means that the layer uses the
    /// parameters in `Layer.adjustment`.
    pub fn adjustment_for(&self, _layer_id: u32) -> Option<Arc<dyn PixelAdjustment>> {
        None
    }
}

impl AreaState for State {}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "adjust"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn dispatch(&self, _session: &mut StudioSession, id: &str, _params: &Value) -> Result<Value, String> {
        Err(format!("Unknown command: {id}"))
    }
}
