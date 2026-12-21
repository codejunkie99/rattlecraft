//! ICC profiles, color conversion, soft proof and gamut warning.

use std::sync::Arc;

use serde_json::Value;

use super::{Area, AreaState};
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};
use crate::studio_pro3::{ColorProfile, apply_soft_proof};

pub const COMMANDS: &[CommandSpec] = &[];

#[derive(Clone, Default)]
pub struct State {
    /// ICC bytes of the document profile. `None` means sRGB.
    pub document_profile: Option<Arc<Vec<u8>>>,
    /// ICC bytes of the press profile for CMYK output. `None` means the built-in ink model.
    pub press_profile: Option<Arc<Vec<u8>>>,
}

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

/// Converts straight-alpha pixels to 4 ink channels for print: cyan, magenta, yellow, black.
/// 0 is no ink and 255 is full ink. Transparent pixels become paper white.
pub fn to_press_cmyk(_session: &StudioSession, s: &Surface) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(s.w as usize * s.h as usize * 4);
    for p in s.data.chunks_exact(4) {
        let on_paper = |c: u8| ((c as u32 * p[3] as u32 + 255 * (255 - p[3] as u32) + 127) / 255) as u8;
        let ink = crate::rt_core::color::rgb_to_cmyk(on_paper(p[0]), on_paper(p[1]), on_paper(p[2]));
        out.extend_from_slice(&[ink.c, ink.m, ink.y, ink.k]);
    }
    Ok(out)
}

/// Applies the soft proof and the gamut warning to the pixels that the canvas shows.
pub fn apply_view(session: &StudioSession, s: Surface) -> Surface {
    if session.proof_profile != ColorProfile::Srgb || session.gamut_warning {
        apply_soft_proof(&s, session.proof_profile, session.gamut_warning)
    } else {
        s
    }
}
