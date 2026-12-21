//! Adjustments with complete parameters, for adjustment layers and for pixels.

use std::sync::Arc;

use serde_json::Value;

use super::{Area, AreaState};
use crate::session::{CommandSpec, StudioSession};

pub const COMMANDS: &[CommandSpec] = &[];

/// One adjustment that is ready to run. The compositor calls it for each pixel.
pub trait PixelAdjustment: Send + Sync {
    /// Changes one straight RGB color. The values use the transfer curve of the document.
    /// The range 0..1 is nominal, and a 32-bit document can contain larger values.
    fn apply(&self, rgb: [f32; 3]) -> [f32; 3];
}

#[derive(Clone, Default)]
pub struct State {}

impl State {
    /// The complete adjustment of an adjustment layer. `None` means that the layer uses only
    /// the parameters in `Layer.adjustment`.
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
