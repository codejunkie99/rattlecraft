//! The layer compositor: groups, clipping, masks, effects and blend modes.

use std::collections::HashMap;

use serde_json::Value;

use super::deep::DeepBuffer;
use super::{Area, AreaState};
use crate::color_modes::{apply_channel_view, hdr_to_surface};
use crate::rt_core::color::BitDepth;
use crate::rt_core::doc::Document;
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};

mod buffer;
mod cache;
mod effects;
mod field;
mod hash;
mod legacy;
pub mod math;
pub mod options;
mod paint;
mod render;
mod scene;
mod sources;
pub mod style;

use std::sync::Arc;

use buffer::Rect;
pub use cache::{Cache, CacheStats};
use options::{BlendOptions, GlobalLight, MaskOptions};
use style::{EffectFill, LayerStyle};

pub const COMMANDS: &[CommandSpec] = &[];

#[derive(Clone, Default)]
pub struct State {
    /// Layer styles by layer id. A layer without an entry uses the effects of the base format.
    pub styles: HashMap<u32, LayerStyle>,
    /// Complete parameters of fill layers by layer id. A fill layer without an entry uses the
    /// parameters in `Layer.fill`.
    pub fills: HashMap<u32, EffectFill>,
    /// Blending options by layer id. A layer without an entry has the default options.
    pub options: HashMap<u32, BlendOptions>,
    /// Density, feather and link of the masks by layer id.
    pub masks: HashMap<u32, MaskOptions>,
    /// Groups of linked layers. The commands that move layers use them.
    pub links: Vec<Vec<u32>>,
    /// The layers that a command without a list of layers uses. Empty: the active layer.
    pub selected: Vec<u32>,
    pub global_light: GlobalLight,
    /// The style that "Copy Layer Style" stored.
    pub copied: Option<(LayerStyle, BlendOptions)>,
    /// Finished tiles, groups and effects. All undo steps share the cache.
    pub cache: Arc<Cache>,
}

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
    composite_doc(session, &session.doc)
}

/// Flattens another version of the document with the styles and masks of the session. The
/// timeline uses this function to draw one frame.
pub fn composite_doc(session: &StudioSession, doc: &Document) -> Surface {
    render::surface(session, doc, Rect::new(0, 0, i32::MAX, i32::MAX))
}

/// Flattens the document in 32-bit floating point. Documents with 16 or 32 bits per channel
/// use this function for export and color conversion.
pub fn composite_output_deep(session: &StudioSession) -> DeepBuffer {
    render::deep(session, &session.doc)
}

/// Flattens a part of the document without the view settings. The result has the size of the
/// part that is inside the document, and its pixels are equal to the ones of
/// [`composite_output`].
pub fn composite_region(session: &StudioSession, x: i32, y: i32, w: u32, h: u32) -> Surface {
    let end = |a: i32, n: u32| a.saturating_add(n.min(i32::MAX as u32) as i32);
    render::surface(session, &session.doc, Rect::new(x, y, end(x, w), end(y, h)))
}

/// Flattens the document for the canvas and applies the view settings.
pub fn composite_view(session: &StudioSession) -> Surface {
    let mut s = if session.bit_depth == BitDepth::F32 && session.hdr_ev_stops.abs() > 0.01 {
        // The float pixels keep the highlights that the exposure makes visible.
        let d = composite_output_deep(session);
        hdr_to_surface(&d.rgba, d.w, d.h, session.hdr_ev_stops, session.hdr_aces)
    } else {
        composite_output(session)
    };
    s = super::color::apply_view(session, s);
    apply_channel_view(&mut s, session.color_mode, session.channel_vis, session.solo_channel);
    s
}
