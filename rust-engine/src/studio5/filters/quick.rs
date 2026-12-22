//! The fast preview of a slider: a copy of the document with the resolution of the screen.
//!
//! A filter reads the pixels of the original layer with [`preview`], which scales its sizes. An
//! adjustment changes each pixel alone, so it works on the pixels of the copy. The compositor
//! draws the copy, so the blend mode, the opacity, the masks, the effects and the other layers
//! are correct.

use serde_json::{Value, json};

use super::{find, preview};
use crate::color_modes::apply_channel_view;
use crate::rt_core::color::{BitDepth, Rgba8};
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::geom::Rect;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::compositor::composite_region;
use crate::studio5::layout::artboards;
use crate::studio5::project::history::StateRef;

/// True if [`Quick`] can show the command. The active layer must have pixels of its own.
pub fn is_quick(session: &StudioSession, id: &str, params: &Value) -> bool {
    let layer = session.doc.layers.get(session.active_layer_idx());
    let pixels = layer.is_some_and(|l| l.kind == LayerKind::Raster && l.has_pixels);
    // A filter on a mask or on one channel has another picture.
    let filter = find(id).is_some() && params.get("target").and_then(Value::as_str).is_none_or(|t| matches!(t, "auto" | "layer"));
    // An adjustment with a model changes each pixel alone. Other adjustments read the complete layer.
    let adjustment = id.starts_with("image.adjustments.") && params.get("model").is_some();
    pixels
        && (filter || adjustment)
        // The copy has 8 bits for each channel, and a 32-bit document mixes the colors as light.
        && session.bit_depth != BitDepth::F32
        && session.v5.select.spots.is_empty()
        && artboards::live(session, &session.doc).is_empty()
}

/// The copy of the document that the previews of one dialog use.
pub struct Quick {
    small: StudioSession,
    /// One pixel of the copy shows `step` x `step` pixels of the document.
    step: u32,
    /// The pixels of the active layer before the command, on the complete canvas of the copy.
    base: Surface,
    /// The part of the layer in the copy that has the result of the last command.
    changed: Option<Rect>,
}

impl Quick {
    /// Makes the copy. The caller gives a session that this object can change, so another
    /// thread can do this work.
    pub fn new(mut session: StudioSession, step: u32) -> Result<Quick, String> {
        let step = step.clamp(1, 64);
        session.bit_depth = BitDepth::U8;
        session.v5.deep = Default::default();
        if step > 1 {
            let size = json!({"width": session.doc.w.div_ceil(step), "height": session.doc.h.div_ceil(step), "constrain": false, "method": "area"});
            session.dispatch("image.imageSize", &size)?;
            // The history has the large pixels.
            session = session.session_from_state(StateRef::Step(session.past.len()))?;
        }
        let (w, h, at) = (session.doc.w, session.doc.h, session.active_layer_idx());
        let l = session.doc.layers.get_mut(at).ok_or("The document has no layer")?;
        // The result of a filter can go outside the old pixels of the layer.
        let mut base = Surface::blank(w, h);
        let (dx, dy) = (l.offset_x as i64, l.offset_y as i64);
        for y in 0..l.pixels.h as i64 {
            let (x0, x1) = ((-dx).max(0), (l.pixels.w as i64).min(w as i64 - dx));
            if (0..h as i64).contains(&(y + dy)) && x0 < x1 {
                let from = (y * l.pixels.w as i64 + x0) as usize * 4;
                let to = ((y + dy) * w as i64 + x0 + dx) as usize * 4;
                let n = (x1 - x0) as usize * 4;
                base.data[to..to + n].copy_from_slice(&l.pixels.data[from..from + n]);
            }
        }
        l.pixels = base.clone();
        (l.offset_x, l.offset_y) = (0, 0);
        Ok(Quick { small: session, step, base, changed: None })
    }

    /// The picture of a part of the document with the result of the command, and the place of
    /// the picture in the document. `source` is the document without the command.
    pub fn picture(&mut self, source: &StudioSession, id: &str, params: &Value, region: Rect) -> Result<(Surface, Rect), String> {
        let n = self.step;
        // Only complete pixels of the copy.
        let (x0, y0) = (region.x / n, region.y / n);
        let x1 = region.x.saturating_add(region.w).div_ceil(n).min(self.small.doc.w);
        let y1 = region.y.saturating_add(region.h).div_ceil(n).min(self.small.doc.h);
        if x0 >= x1 || y0 >= y1 {
            return Err("The preview region is empty".into());
        }
        let part = Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
        let place = Rect { x: x0 * n, y: y0 * n, w: part.w * n, h: part.h * n };
        let new = if find(id).is_some() { preview(source, id, params, place, 1.0 / n as f32)? } else { self.adjusted(id, params, part)? };
        let at = self.small.active_layer_idx();
        let l = self.small.doc.layers.get_mut(at).ok_or("The document has no layer")?;
        if let Some(old) = self.changed.replace(part) {
            copy(&self.base, [old.x, old.y], &mut l.pixels, old);
        }
        copy(&new, [0, 0], &mut l.pixels, part);
        self.small.touch();
        let picture = composite_region(&self.small, part.x as i32, part.y as i32, part.w, part.h);
        let mut picture = crate::studio5::color::apply_view(source, picture);
        apply_channel_view(&mut picture, source.color_mode, source.channel_vis, source.solo_channel);
        Ok((picture, place))
    }

    /// The pixels of a part of the layer after an adjustment.
    fn adjusted(&self, id: &str, params: &Value, part: Rect) -> Result<Surface, String> {
        let mut l = Layer::new_raster(1, b"Preview", part.w, part.h, Rgba8::transparent());
        let whole = Rect { x: 0, y: 0, w: part.w, h: part.h };
        copy(&self.base, [part.x, part.y], &mut l.pixels, whole);
        let mut s = StudioSession::new_blank("Preview", part.w, part.h, Rgba8::transparent());
        (s.color_mode, s.io) = (self.small.color_mode, self.small.io.clone());
        let doc = &self.small.doc;
        if doc.has_selection {
            let mut m = Mask8::new(part.w, part.h, 0);
            for (y, row) in m.data.chunks_exact_mut(part.w as usize).enumerate() {
                let from = (part.y as usize + y) * doc.selection.w as usize + part.x as usize;
                if let Some(line) = doc.selection.data.get(from..from + row.len()) {
                    row.copy_from_slice(line);
                }
            }
            if m.data.iter().all(|v| *v == 0) {
                return Ok(l.pixels);
            }
            (s.doc.selection, s.doc.has_selection) = (m, true);
        }
        s.doc.layers = vec![l];
        s.doc.active_layer = 0;
        s.dispatch(id, params)?;
        s.doc.layers.pop().map(|l| l.pixels).ok_or_else(|| "The command removed the layer".into())
    }
}

/// Copies the pixels from the position `from` of `src` into the rectangle `to` of `dst`. Pixels
/// outside the pictures do not count.
fn copy(src: &Surface, from: [u32; 2], dst: &mut Surface, to: Rect) {
    let w = to.w.min(src.w.saturating_sub(from[0])).min(dst.w.saturating_sub(to.x)) as usize * 4;
    let h = to.h.min(src.h.saturating_sub(from[1])).min(dst.h.saturating_sub(to.y)) as usize;
    let (sw, dw) = (src.w as usize, dst.w as usize);
    for y in 0..h {
        let a = ((from[1] as usize + y) * sw + from[0] as usize) * 4;
        let b = ((to.y as usize + y) * dw + to.x as usize) * 4;
        dst.data[b..b + w].copy_from_slice(&src.data[a..a + w]);
    }
}
