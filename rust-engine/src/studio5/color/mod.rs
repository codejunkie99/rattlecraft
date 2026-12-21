//! ICC profiles, color conversion, soft proof and gamut warning.

use serde_json::Value;

use super::{Area, AreaState};
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};
use crate::studio_pro3::{ColorProfile, apply_soft_proof};

pub const COMMANDS: &[CommandSpec] = &[];

#[derive(Clone, Default)]
pub struct State {}

impl AreaState for State {}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "color"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn dispatch(&self, _session: &mut StudioSession, id: &str, _params: &Value) -> Result<Value, String> {
        Err(format!("Unknown command: {id}"))
    }
}

/// Applies the soft proof and the gamut warning to the pixels that the canvas shows.
pub fn apply_view(session: &StudioSession, s: Surface) -> Surface {
    if session.proof_profile != ColorProfile::Srgb || session.gamut_warning {
        apply_soft_proof(&s, session.proof_profile, session.gamut_warning)
    } else {
        s
    }
}
