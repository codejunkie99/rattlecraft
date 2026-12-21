//! Draws a smart object: source, transform, filters, mask, and then the pixels of the layer.
//!
//! The pixels of the layer are a result, never the source. A key of the complete input tells
//! if the pixels are up to date, so an object that did not change costs no time.

use std::sync::{Arc, Mutex};

use super::filters::Stage;
use super::geom::{PixelRect, Quad, translate_quad};
use super::hash::{Key, surface_key};
use super::nested::Context;
use super::resample::{Detail, Placed, Raster, SourceImage, float};
use super::{SmartObject, State};
use crate::io_policy::IoPolicy;
use crate::rt_core::color::{BitDepth, Rgba8};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::deep::pixels::Transfer;
use crate::studio5::deep::{self, DeepBuffer};

/// A result with more pixels than this has only the part near the canvas.
const LARGE: u64 = 64_000_000;

/// The last result of an object, and its place in the document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rendered {
    pub key: u64,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// Hash of the pixels. It finds the copy of a layer.
    pub pixels: u64,
}

/// The transformed image before the filters, for the last object that was drawn. All copies
/// of the state share it. The key comes from the content, so an old entry does no damage.
#[derive(Clone, Default)]
pub struct BaseCache(Arc<Mutex<Option<(u64, Arc<Raster>)>>>);

impl BaseCache {
    fn get(&self, key: u64) -> Option<Arc<Raster>> {
        let slot = self.0.lock().unwrap_or_else(|p| p.into_inner());
        slot.as_ref().filter(|e| e.0 == key).map(|e| e.1.clone())
    }

    fn put(&self, key: u64, r: Arc<Raster>) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = Some((key, r));
    }
}

pub struct Output {
    pub raster: Raster,
    /// The pixels of a document with more than 8 bits. `raster` is then their 8-bit copy.
    pub fine: Option<DeepBuffer>,
    pub key: u64,
    pub warnings: Vec<String>,
}

/// The area that the result covers.
struct Frame {
    /// The object with the border for the filters.
    outer: PixelRect,
    clip: Option<PixelRect>,
}

fn frame(o: &SmartObject, bounds: PixelRect, doc: PixelRect) -> Frame {
    let border = o.filters.spread();
    // An edge on or outside the canvas gets no transparent border. The filter then continues
    // the edge pixels, and a blur does not make the border of the image transparent.
    let side = |inside: bool| if inside { border } else { 0 };
    let outer = bounds.grow([
        side(bounds.x > doc.x),
        side(bounds.y > doc.y),
        side(bounds.right() < doc.right()),
        side(bounds.bottom() < doc.bottom()),
    ]);
    let large = outer.w > MAX_DIM || outer.h > MAX_DIM || outer.area() > LARGE.max(2 * doc.area());
    if !large {
        return Frame { outer, clip: None };
    }
    let margin = border.saturating_add(64);
    let near = doc.grow([margin; 4]);
    let near = if near.w > MAX_DIM || near.h > MAX_DIM { doc } else { near };
    Frame { outer: outer.intersect(&near), clip: Some(near) }
}

/// The key of all data that has an effect on the pixels. A move by whole pixels does not
/// change it.
fn keys(o: &SmartObject, image: u64, f: &Frame, bounds: PixelRect) -> (u64, u64) {
    let origin = [bounds.x as f64, bounds.y as f64];
    let mut k = Key::new(5).word(image).word(o.sampling as u64);
    for p in o.quad {
        // Round, so that the subtraction gives the same value at each position.
        for (v, start) in p.iter().zip(origin) {
            k = k.number(((v - start) * 65536.0).round());
        }
    }
    if let Some(m) = &o.mesh {
        k = m.x_stops.iter().chain(&m.y_stops).fold(k.word(m.points.len() as u64), |k, v| k.number(*v));
        k = m.points.iter().flatten().fold(k, |k, v| k.number(*v));
    }
    let place = |k: Key, r: PixelRect| {
        k.number(r.x as f64 - origin[0]).number(r.y as f64 - origin[1]).word(r.w as u64).word(r.h as u64)
    };
    k = place(k, f.outer);
    let base = k.finish();
    for (_, s) in o.filters.active() {
        k = k.text(&s.id).text(&s.values.to_string()).text(crate::studio5::blend::name(s.blend));
        k = k.number(s.opacity as f64).word(s.seed as u64).word(s.foreground.pack() as u64).word(s.background.pack() as u64);
        if let Some(i) = &s.image {
            k = k.word(i.key);
            if i.in_document {
                // The image does not move with the object.
                k = k.number(f.outer.x as f64).number(f.outer.y as f64);
            }
        }
    }
    if let Some(m) = o.filters.mask.as_ref().filter(|m| m.enabled && o.filters.has_active()) {
        k = k.word(m.mask.w as u64).bytes(&m.mask.data).word(m.outside as u64).word(m.linked as u64);
        for p in m.quad {
            for (v, start) in p.iter().zip(origin) {
                k = k.number(((v - start) * 65536.0).round());
            }
        }
        k = k.number(m.x as f64 - origin[0]).number(m.y as f64 - origin[1]);
    }
    (base, k.finish())
}

/// Draws the object when its content changed. `None` means that the pixels are up to date.
pub fn draw(
    o: &SmartObject,
    img: &SourceImage,
    doc: PixelRect,
    io: &IoPolicy,
    cache: &BaseCache,
    strict: Option<usize>,
) -> Result<Option<Output>, String> {
    let placed = Placed::new(img.w(), img.h(), &o.quad, o.mesh.as_ref())?;
    let f = frame(o, placed.bounds, doc);
    let (base_key, key) = keys(o, img.key, &f, placed.bounds);
    if strict.is_none() && o.rendered.is_some_and(|r| r.key == key) {
        return Ok(None);
    }
    if f.outer.is_empty() {
        let raster = Raster { pixels: Surface::blank(1, 1), x: placed.bounds.x, y: placed.bounds.y };
        return Ok(Some(Output { raster, fine: None, key, warnings: Vec::new() }));
    }
    let base = match cache.get(base_key) {
        Some(b) => b,
        None => {
            let r = Arc::new(embed(placed.draw(img, o.sampling, f.clip, Detail::Final)?, f.outer));
            cache.put(base_key, r.clone());
            r
        }
    };
    let stage = Stage { area: f.outer, quad: &o.quad, io };
    let (pixels, warnings) = o.filters.run(&base.pixels, &stage, strict)?;
    Ok(Some(Output { raster: Raster { pixels, x: f.outer.x, y: f.outer.y }, fine: None, key, warnings }))
}

/// The same as [`draw`] for a document with 16 or 32 bits per channel. The float pixels of the
/// content and of the transform exist only during this call. No cache keeps them.
fn draw_float(
    o: &SmartObject,
    img: &SourceImage,
    doc: PixelRect,
    io: &IoPolicy,
    strict: Option<usize>,
    (depth, revision): (BitDepth, u64),
    content: impl FnOnce() -> DeepBuffer,
) -> Result<Option<Output>, String> {
    let placed = Placed::new(img.w(), img.h(), &o.quad, o.mesh.as_ref())?;
    let f = frame(o, placed.bounds, doc);
    // Another number at the start, so that an 8-bit result is never up to date here.
    let key = Key::new(6).word(keys(o, img.key, &f, placed.bounds).1).word(depth as u64).word(revision).finish();
    if strict.is_none() && o.rendered.is_some_and(|r| r.key == key) {
        return Ok(None);
    }
    if f.outer.is_empty() {
        let raster = Raster { pixels: Surface::blank(1, 1), x: placed.bounds.x, y: placed.bounds.y };
        return Ok(Some(Output { raster, fine: None, key, warnings: Vec::new() }));
    }
    let (pixels, area) = placed.draw_float(img, &content(), o.sampling, f.clip)?;
    let base = float::embed(pixels, area, f.outer);
    let stage = Stage { area: f.outer, quad: &o.quad, io };
    let (fine, warnings) = o.filters.run_float(&base, &stage, depth, strict)?;
    let raster = Raster { pixels: fine.to_surface(Transfer::of(depth)), x: f.outer.x, y: f.outer.y };
    Ok(Some(Output { raster, fine: Some(fine), key, warnings }))
}

/// Puts the image into a larger transparent image that covers `outer`.
pub(super) fn embed(r: Raster, outer: PixelRect) -> Raster {
    if (r.x, r.y, r.pixels.w, r.pixels.h) == (outer.x, outer.y, outer.w, outer.h) {
        return r;
    }
    let mut out = Surface::blank(outer.w, outer.h);
    let (dx, dy) = (r.x as i64 - outer.x as i64, r.y as i64 - outer.y as i64);
    let (w, ow) = (r.pixels.w as usize, outer.w as usize);
    for y in 0..r.pixels.h as i64 {
        let ty = y + dy;
        if ty < 0 || ty >= outer.h as i64 {
            continue;
        }
        let first = (-dx).clamp(0, w as i64) as usize;
        let last = (ow as i64 - dx).clamp(0, w as i64) as usize;
        if first < last {
            let from = (y as usize * w + first) * 4;
            let to = (ty as usize * ow + (first as i64 + dx) as usize) * 4;
            let len = (last - first) * 4;
            out.data[to..to + len].copy_from_slice(&r.pixels.data[from..from + len]);
        }
    }
    Raster { pixels: out, x: outer.x, y: outer.y }
}

/// Quick pixels for a transform that the user drags. The document does not change.
pub fn preview(session: &StudioSession, layer: u32, quad: &Quad) -> Result<Raster, String> {
    let mut state = session.v5.smart.clone();
    let img = state.image_of(layer, &Context::of(session), session.path.as_deref())?;
    let o = state.object(layer)?;
    let doc = doc_rect(session);
    let placed = Placed::new(img.w(), img.h(), quad, o.mesh.as_ref())?;
    placed.draw(&img, o.sampling, Some(doc), Detail::Draft)
}

pub fn doc_rect(s: &StudioSession) -> PixelRect {
    PixelRect::new(0, 0, s.doc.w, s.doc.h)
}

/// New state with the new pixels of the objects that changed. Nothing in the session changes
/// before [`Plan::apply`], so a command that fails has no effect.
pub struct Plan {
    pub state: State,
    outputs: Vec<(u32, Output)>,
}

impl Plan {
    /// Draws the given objects of `state`. `strict` has the layer and the filter whose
    /// failure is an error.
    pub fn new(session: &StudioSession, mut state: State, layers: &[u32], strict: Option<(u32, usize)>) -> Result<Self, String> {
        let ctx = Context::of(session);
        let doc = doc_rect(session);
        let mut outputs = Vec::new();
        for &id in layers {
            let img = state.image_of(id, &ctx, session.path.as_deref())?;
            state.object_mut(id)?.filters.filters.iter_mut().for_each(|f| f.refresh(session, id));
            let strict = strict.filter(|s| s.0 == id).map(|s| s.1);
            let o = state.object(id)?;
            let depth = deep::depth_of(session);
            let drawn = if depth == BitDepth::U8 {
                draw(o, &img, doc, &session.io, &state.cache, strict)?
            } else {
                // A stack mode has only an 8-bit result.
                let source = state.source_of(id).filter(|_| o.stack_mode.is_none());
                let content = || match source {
                    Some(s) => s.float_pixels(&img, &ctx, session.path.as_deref(), depth),
                    None => DeepBuffer::from_surface_as(&img.surface, Transfer::of(depth)),
                };
                draw_float(o, &img, doc, &session.io, strict, (depth, source.map_or(0, |s| s.revision())), content)?
            };
            if let Some(out) = drawn {
                outputs.push((id, out));
            } else if let Some(r) = o.rendered {
                // Only the position changed.
                let placed = Placed::new(img.w(), img.h(), &o.quad, o.mesh.as_ref())?;
                let f = frame(o, placed.bounds, doc);
                let o = state.object_mut(id)?;
                o.rendered = Some(Rendered { x: f.outer.x, y: f.outer.y, ..r });
            }
        }
        Ok(Self { state, outputs })
    }

    /// Writes the new state and the new pixels. The caller adds the undo step before.
    pub fn apply(self, session: &mut StudioSession) -> Vec<String> {
        let Plan { mut state, outputs } = self;
        let mut warnings = Vec::new();
        for (id, out) in outputs {
            let r = out.raster;
            if let Some(o) = state.objects.get_mut(&id) {
                o.rendered =
                    Some(Rendered { key: out.key, x: r.x, y: r.y, w: r.pixels.w, h: r.pixels.h, pixels: surface_key(&r.pixels) });
                o.warnings.clone_from(&out.warnings);
            }
            warnings.extend(out.warnings);
            if let Some(l) = session.doc.layers.iter_mut().find(|l| l.id == id) {
                (l.offset_x, l.offset_y) = (r.x, r.y);
                l.pixels = r.pixels;
                l.has_pixels = true;
            }
            if out.fine.is_some_and(|d| deep::store(session, id, d).is_ok()) {
                // `store` wrote the 8-bit copy again, in the colors of the document mode.
                let copy = session.doc.layers.iter().find(|l| l.id == id).map(|l| surface_key(&l.pixels));
                if let Some(r) = state.objects.get_mut(&id).and_then(|o| o.rendered.as_mut()) {
                    r.pixels = copy.unwrap_or(r.pixels);
                }
            } else {
                session.v5.deep.layers.remove(&id);
            }
            session.hdr_buffers.remove(&id);
        }
        for l in &mut session.doc.layers {
            if let Some(r) = state.objects.get(&l.id).and_then(|o| o.rendered) {
                (l.offset_x, l.offset_y) = (r.x, r.y);
            }
        }
        session.v5.smart = state;
        session.dirty = true;
        warnings
    }
}

/// Follows a layer that moved by whole pixels.
pub fn moved(o: &mut SmartObject, dx: i32, dy: i32) {
    o.quad = translate_quad(&o.quad, dx as f64, dy as f64);
    if let Some(r) = &mut o.rendered {
        r.x = r.x.saturating_add(dx);
        r.y = r.y.saturating_add(dy);
    }
    if let Some(m) = &mut o.filters.mask {
        if m.linked {
            m.quad = translate_quad(&m.quad, dx as f64, dy as f64);
            m.x = m.x.saturating_add(dx);
            m.y = m.y.saturating_add(dy);
        }
    }
}

trait Pack {
    fn pack(&self) -> u32;
}

impl Pack for Rgba8 {
    fn pack(&self) -> u32 {
        u32::from_le_bytes([self.r, self.g, self.b, self.a])
    }
}
