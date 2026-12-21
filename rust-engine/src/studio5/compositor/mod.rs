//! The layer compositor: groups, clipping, masks, effects and blend modes.

use std::collections::HashMap;

use rayon::prelude::*;
use serde_json::Value;

use super::deep::DeepBuffer;
use super::layout::artboards;
use super::params::ParamSpec;
use super::{Area, AreaState, Chunk};
use crate::color_modes::{apply_channel_view, hdr_to_surface};
use crate::rt_core::color::BitDepth;
use crate::rt_core::doc::Document;
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};

mod buffer;
mod cache;
pub mod commands;
mod effects;
mod field;
mod hash;
mod legacy;
pub mod library;
pub mod math;
pub mod options;
mod paint;
mod persist;
mod render;
mod scene;
mod sources;
pub mod style;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use buffer::Rect;
pub use cache::{Cache, CacheStats};
use options::{BlendOptions, GlobalLight, MaskOptions};
use style::{EffectFill, LayerStyle};

pub use commands::COMMANDS;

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
    /// The styles that the user saved. They are an application setting and not a part of the
    /// document.
    pub user_styles: Arc<Vec<library::UserStyle>>,
    /// The style that "Copy Layer Style" stored.
    pub copied: Option<(LayerStyle, BlendOptions)>,
    /// Finished tiles, groups and effects. All undo steps share the cache.
    pub cache: Arc<Cache>,
}

impl State {
    /// Removes all entries of one layer.
    pub fn forget(&mut self, id: u32) {
        self.styles.remove(&id);
        self.fills.remove(&id);
        self.options.remove(&id);
        self.masks.remove(&id);
        self.links.iter_mut().for_each(|g| g.retain(|i| *i != id));
        self.links.retain(|g| g.len() > 1);
        self.selected.retain(|i| *i != id);
    }

    /// Removes the entries of layers that are not in the document.
    pub fn prune(&mut self, doc: &Document) {
        let has = |id: &u32| doc.layers.iter().any(|l| l.id == *id);
        self.styles.retain(|k, _| has(k));
        self.fills.retain(|k, _| has(k));
        self.options.retain(|k, _| has(k));
        self.masks.retain(|k, _| has(k));
        self.links.iter_mut().for_each(|g| g.retain(&has));
        self.links.retain(|g| g.len() > 1);
        self.selected.retain(&has);
    }
}

impl AreaState for State {
    /// A new document starts without entries. The cache and the copied style stay.
    fn on_document_replaced(&mut self, _doc: &Document) {
        let user_styles = std::mem::take(&mut self.user_styles);
        *self = State { cache: self.cache.clone(), copied: self.copied.take(), user_styles, ..State::default() };
    }

    /// Undo changes the document settings. The copied style is not a part of the document.
    fn restore_from(&mut self, snapshot: &Self) {
        let (copied, cache) = (self.copied.take(), self.cache.clone());
        let user_styles = std::mem::take(&mut self.user_styles);
        *self = State { copied, cache, user_styles, ..snapshot.clone() };
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        persist::save(self)
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        persist::load(self, chunks)
    }
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "compositor"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        commands::OVERRIDES
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        commands::params(id)
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        commands::run(session, id, params)
    }

    fn after_open(&self, session: &mut StudioSession, _name: &str, _bytes: &[u8]) {
        session.v5.compositor.prune(&session.doc);
    }
}

/// The layers that move and change size together with a layer: the layer itself and all layers
/// of its link, in document order.
pub fn linked(session: &StudioSession, id: u32) -> Vec<u32> {
    linked_all(session, &[id])
}

/// The same as [`linked`] for a list of layers. No id is in the result two times.
pub fn linked_all(session: &StudioSession, ids: &[u32]) -> Vec<u32> {
    let links = &session.v5.compositor.links;
    let has = |id: &u32| ids.contains(id) || links.iter().any(|g| g.contains(id) && g.iter().any(|i| ids.contains(i)));
    session.doc.layers.iter().map(|l| l.id).filter(has).collect()
}

/// Flattens the document for export. The result has all layer content and effects, and no
/// setting that only changes the view: soft proof, gamut warning, channel view, exposure.
pub fn composite_output(session: &StudioSession) -> Surface {
    composite_doc(session, &session.doc)
}

/// Flattens another version of the document with the styles and masks of the session. The
/// timeline uses this function to draw one frame.
///
/// The rectangle of an artboard cuts its content. The function that draws the artboards gives
/// each part of the document back to the renderer, without the group of the artboard.
pub fn composite_doc(session: &StudioSession, doc: &Document) -> Surface {
    artboards::composite(session, doc, |d| render::surface(session, d, Rect::new(0, 0, i32::MAX, i32::MAX)))
}

/// Flattens the document in 32-bit floating point. Documents with 16 or 32 bits per channel
/// use this function for export and color conversion.
///
/// A document with artboards has the precision of 8 bits per channel here, because the
/// artboards are drawn with 8 bits.
pub fn composite_output_deep(session: &StudioSession) -> DeepBuffer {
    if artboards::live(session, &session.doc).is_empty() {
        return render::deep(session, &session.doc);
    }
    let flat = composite_output(session);
    // An 8-bit channel has only 256 values, so two tables replace the work for each pixel.
    // The float pixels of a 32-bit document are linear light.
    let linear = super::deep::is_linear(session.bit_depth);
    let alpha: [f32; 256] = std::array::from_fn(|i| i as f32 / 255.0);
    let color = alpha.map(|v| if linear { paint::decode(v) } else { v });
    let mut rgba = vec![0f32; flat.data.len()];
    rgba.par_chunks_mut(1 << 14).zip(flat.data.par_chunks(1 << 14)).for_each(|(o, i)| {
        for (o, i) in o.chunks_exact_mut(4).zip(i.chunks_exact(4)) {
            o.copy_from_slice(&[color[i[0] as usize], color[i[1] as usize], color[i[2] as usize], alpha[i[3] as usize]]);
        }
    });
    DeepBuffer { w: flat.w, h: flat.h, rgba: Arc::new(rgba) }
}

/// Flattens a part of the document without the view settings. The result has the size of the
/// part that is inside the document, and its pixels are equal to the ones of
/// [`composite_output`].
pub fn composite_region(session: &StudioSession, x: i32, y: i32, w: u32, h: u32) -> Surface {
    let end = |a: i32, n: u32| a.saturating_add(n.min(i32::MAX as u32) as i32);
    let part = Rect::new(x, y, end(x, w), end(y, h));
    if artboards::live(session, &session.doc).is_empty() {
        return render::surface(session, &session.doc, part);
    }
    // The artboards need the complete canvas. The tiles below them come from the cache.
    let full = composite_output(session);
    let part = part.intersect(&Rect::new(0, 0, full.w as i32, full.h as i32));
    let mut out = Surface::blank(part.w().max(1) as u32, part.h().max(1) as u32);
    for (i, row) in out.data.chunks_exact_mut(part.w().max(1) * 4).enumerate().take(part.h()) {
        let from = ((part.y0 as usize + i) * full.w as usize + part.x0 as usize) * 4;
        if let Some(src) = full.data.get(from..from + part.w() * 4) {
            row[..src.len()].copy_from_slice(src);
        }
    }
    out
}

/// Brings a picture of [`composite_view`] up to date after a change of pixels in the active
/// layer or in its masks, for example one dab of a brush. The change is inside a rectangle of
/// the document. The function draws only the tiles of this rectangle, and it reads only these
/// tiles of the layers. The exception is another layer with an effect or a soft mask: the
/// limits of its pixels, or its complete mask, are read each time.
///
/// The result is false when the change can be visible at other positions too: a layer effect, a
/// soft mask, artboards, spot channels, an exposure for the view. The picture did not change
/// then, and the caller needs a new one from [`composite_view`].
///
/// The caller must know that nothing else changed after the picture was made. The tests of this
/// crate compare each result with a complete picture.
pub fn update_view(session: &StudioSession, view: &mut Surface, x: i32, y: i32, w: u32, h: u32) -> bool {
    let doc = &session.doc;
    let exposure = super::deep::is_linear(session.bit_depth) && session.hdr_ev_stops.abs() > 0.01;
    if (view.w, view.h) != (doc.w, doc.h)
        || view.data.len() != doc.w as usize * doc.h as usize * 4
        || exposure
        || !session.v5.select.spots.is_empty()
        || !artboards::live(session, doc).is_empty()
        || !scene::edit_stays_local(session, doc, session.active_layer_idx())
    {
        return false;
    }
    let end = |a: i32, n: u32| a.saturating_add(n.min(i32::MAX as u32) as i32);
    let part = Rect::new(x, y, end(x, w), end(y, h)).intersect(&Rect::new(0, 0, doc.w as i32, doc.h as i32));
    if !part.is_empty() {
        let mut s = super::color::apply_view(session, render::surface(session, doc, part));
        apply_channel_view(&mut s, session.color_mode, session.channel_vis, session.solo_channel);
        let line = part.w() * 4;
        for (i, row) in s.data.chunks_exact(line).enumerate() {
            let at = ((part.y0 as usize + i) * view.w as usize + part.x0 as usize) * 4;
            view.data[at..at + line].copy_from_slice(row);
        }
    }
    if cfg!(test) {
        assert!(view.data == composite_view(session).data, "a change outside the rectangle ({x}, {y}, {w}, {h})");
    }
    true
}

/// Flattens the document for the canvas and applies the view settings.
pub fn composite_view(session: &StudioSession) -> Surface {
    let mut s = if super::deep::is_linear(session.bit_depth) && session.hdr_ev_stops.abs() > 0.01 {
        // The float pixels keep the highlights that the exposure makes visible.
        let d = composite_output_deep(session);
        hdr_to_surface(&d.rgba, d.w, d.h, session.hdr_ev_stops, session.hdr_aces)
    } else {
        composite_output(session)
    };
    s = super::color::apply_view(session, s);
    apply_channel_view(&mut s, session.color_mode, session.channel_vis, session.solo_channel);
    // The inks of the spot channels are not a part of the export. A single channel shows alone.
    if session.solo_channel.is_none() {
        super::select::channels::draw_spots(session, &mut s);
    }
    s
}
