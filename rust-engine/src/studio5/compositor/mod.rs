//! The layer compositor: groups, clipping, masks, effects and blend modes.

use serde_json::Value;

use super::{Area, AreaState};
use crate::color_modes::{apply_channel_view, hdr_to_surface, surface_to_hdr};
use crate::rt_core::color::BitDepth;
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};

pub const COMMANDS: &[CommandSpec] = &[];

#[derive(Clone, Default)]
pub struct State {}

impl AreaState for State {}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "compositor"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn dispatch(&self, _session: &mut StudioSession, id: &str, _params: &Value) -> Result<Value, String> {
        Err(format!("Unknown command: {id}"))
    }
}

/// Flattens the document for export. The result has all layer content and effects, and no
/// setting that only changes the view: soft proof, gamut warning, channel view, exposure.
pub fn composite_output(session: &StudioSession) -> Surface {
    crate::studio_pro3::composite_document_fast(&session.doc, &session.ext_styles, &session.vector_masks)
}

/// Flattens the document for the canvas and applies the view settings.
pub fn composite_view(session: &StudioSession) -> Surface {
    let mut s = composite_output(session);
    if session.bit_depth == BitDepth::F32 && session.hdr_ev_stops.abs() > 0.01 {
        let hdr = surface_to_hdr(&s);
        s = hdr_to_surface(&hdr, s.w, s.h, session.hdr_ev_stops, session.hdr_aces);
    }
    s = super::color::apply_view(session, s);
    apply_channel_view(&mut s, session.color_mode, session.channel_vis, session.solo_channel);
    s
}
