//! The complete state of a document at one moment.
//!
//! A [`Snapshot`] contains the document, all session fields that belong to the document, and the
//! state of all Studio v5 areas. It does not contain application settings, for example colors,
//! presets and actions, and it does not contain the view settings.
//!
//! A new snapshot shares all equal data with the previous one: complete layers through one
//! `Arc`, and the tiles of a changed layer through [`super::tiles`].

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use rayon::prelude::*;

use super::tiles::{MemoryMeter, Plane};
use super::wire::{Cursor, Sidecars};
use crate::color_modes::SmartObjectData;
use crate::rt_core::color::{BitDepth, ColorMode, PixelFormat, Rgba8};
use crate::rt_core::doc::{Document, Guide, Layer};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::{AreaState, Chunk, Studio5State};
use crate::studio_pro3::AlphaChannel;

/// What is different between a snapshot and the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    None,
    /// Only a position in a list, for example the active layer.
    Cursor,
    Document,
}

#[derive(Clone)]
struct SurfaceCopy {
    w: u32,
    h: u32,
    fmt: PixelFormat,
    data: Arc<Plane<u8>>,
}

impl SurfaceCopy {
    fn capture(s: &Surface, previous: Option<&Self>, meter: &MemoryMeter) -> Self {
        let Surface { w, h, fmt, data } = s;
        Self { w: *w, h: *h, fmt: *fmt, data: Plane::capture(data, *w as usize * 4, previous.map(|p| &p.data), meter) }
    }

    fn equals(&self, s: &Surface) -> bool {
        (self.w, self.h, self.fmt) == (s.w, s.h, s.fmt) && self.data.equals(&s.data)
    }

    fn restore(&self, out: &mut Surface, live: Option<&Self>) {
        (out.w, out.h, out.fmt) = (self.w, self.h, self.fmt);
        self.data.restore(&mut out.data, live.map(|l| &*l.data));
    }

    fn to_surface(&self) -> Surface {
        Surface { w: self.w, h: self.h, fmt: self.fmt, data: self.data.to_vec() }
    }
}

#[derive(Clone)]
struct MaskCopy {
    w: u32,
    h: u32,
    data: Arc<Plane<u8>>,
}

impl MaskCopy {
    fn capture(m: &Mask8, previous: Option<&Self>, meter: &MemoryMeter) -> Self {
        let Mask8 { w, h, data } = m;
        Self { w: *w, h: *h, data: Plane::capture(data, *w as usize, previous.map(|p| &p.data), meter) }
    }

    fn equals(&self, m: &Mask8) -> bool {
        (self.w, self.h) == (m.w, m.h) && self.data.equals(&m.data)
    }

    fn restore(&self, out: &mut Mask8, live: Option<&Self>) {
        (out.w, out.h) = (self.w, self.h);
        self.data.restore(&mut out.data, live.map(|l| &*l.data));
    }

    fn to_mask(&self) -> Mask8 {
        Mask8 { w: self.w, h: self.h, data: self.data.to_vec() }
    }
}

struct LayerCopy {
    /// The layer with empty pixel and mask buffers.
    meta: Layer,
    pixels: SurfaceCopy,
    mask: MaskCopy,
}

fn empty_surface() -> Surface {
    Surface { w: 0, h: 0, fmt: PixelFormat::rgba8(), data: Vec::new() }
}

fn empty_mask() -> Mask8 {
    Mask8 { w: 0, h: 0, data: Vec::new() }
}

fn meta_of(layer: &Layer) -> Layer {
    let Layer {
        id,
        parent_id,
        name,
        kind,
        blend,
        opacity,
        fill_opacity,
        offset_x,
        offset_y,
        flags,
        effects,
        adjustment,
        fill,
        shape,
        has_pixels,
        pixels: _,
        has_mask,
        mask: _,
    } = layer;
    Layer {
        id: *id,
        parent_id: *parent_id,
        name: name.clone(),
        kind: *kind,
        blend: *blend,
        opacity: *opacity,
        fill_opacity: *fill_opacity,
        offset_x: *offset_x,
        offset_y: *offset_y,
        flags: *flags,
        effects: *effects,
        adjustment: *adjustment,
        fill: *fill,
        shape: *shape,
        has_pixels: *has_pixels,
        pixels: empty_surface(),
        has_mask: *has_mask,
        mask: empty_mask(),
    }
}

/// Compares all fields except the two pixel buffers.
fn same_meta(a: &Layer, b: &Layer) -> bool {
    let Layer {
        id,
        parent_id,
        name,
        kind,
        blend,
        opacity,
        fill_opacity,
        offset_x,
        offset_y,
        flags,
        effects,
        adjustment,
        fill,
        shape,
        has_pixels,
        pixels: _,
        has_mask,
        mask: _,
    } = a;
    *id == b.id
        && *parent_id == b.parent_id
        && *name == b.name
        && *kind == b.kind
        && *blend == b.blend
        && *opacity == b.opacity
        && *fill_opacity == b.fill_opacity
        && *offset_x == b.offset_x
        && *offset_y == b.offset_y
        && *flags == b.flags
        && *effects == b.effects
        && *adjustment == b.adjustment
        && *fill == b.fill
        && *shape == b.shape
        && *has_pixels == b.has_pixels
        && *has_mask == b.has_mask
}

impl LayerCopy {
    fn capture(layer: &Layer, previous: Option<&Arc<LayerCopy>>, meter: &MemoryMeter) -> Arc<LayerCopy> {
        let pixels = SurfaceCopy::capture(&layer.pixels, previous.map(|p| &p.pixels), meter);
        let mask = MaskCopy::capture(&layer.mask, previous.map(|p| &p.mask), meter);
        if let Some(p) = previous
            && Arc::ptr_eq(&p.pixels.data, &pixels.data)
            && Arc::ptr_eq(&p.mask.data, &mask.data)
            && (p.pixels.w, p.pixels.h, p.pixels.fmt) == (pixels.w, pixels.h, pixels.fmt)
            && (p.mask.w, p.mask.h) == (mask.w, mask.h)
            && same_meta(&p.meta, layer)
        {
            return p.clone();
        }
        Arc::new(LayerCopy { meta: meta_of(layer), pixels, mask })
    }

    /// Makes a layer from this copy. `source` gives its buffers, so an unchanged layer does not
    /// copy any pixels. `live` is the exact copy of `source`, if the caller has one.
    fn build(self: &Arc<Self>, source: Option<Layer>, live: Option<&Arc<LayerCopy>>) -> Layer {
        let Some(old) = source else {
            let mut out = meta_of(&self.meta);
            out.pixels = self.pixels.to_surface();
            out.mask = self.mask.to_mask();
            return out;
        };
        if live.is_some_and(|l| Arc::ptr_eq(l, self)) {
            return old;
        }
        let mut out = meta_of(&self.meta);
        (out.pixels, out.mask) = (old.pixels, old.mask);
        self.pixels.restore(&mut out.pixels, live.map(|l| &l.pixels));
        self.mask.restore(&mut out.mask, live.map(|l| &l.mask));
        out
    }
}

fn find_copy(layers: &[Arc<LayerCopy>], id: u32, position: usize) -> Option<&Arc<LayerCopy>> {
    layers.get(position).filter(|l| l.meta.id == id).or_else(|| layers.iter().find(|l| l.meta.id == id))
}

/// The fields of `Document` outside the layers, the selection mask and the active layer.
#[derive(Clone, PartialEq)]
struct DocumentMeta {
    w: u32,
    h: u32,
    ppi: u32,
    mode: ColorMode,
    depth: BitDepth,
    next_layer_id: u32,
    has_selection: bool,
    guides: Vec<Guide>,
}

impl DocumentMeta {
    fn capture(doc: &Document) -> Self {
        let Document { w, h, ppi, mode, depth, next_layer_id, active_layer: _, layers: _, has_selection, selection: _, guides } = doc;
        Self {
            w: *w,
            h: *h,
            ppi: *ppi,
            mode: *mode,
            depth: *depth,
            next_layer_id: *next_layer_id,
            has_selection: *has_selection,
            guides: guides.clone(),
        }
    }

    fn apply(&self, doc: &mut Document) {
        let Self { w, h, ppi, mode, depth, next_layer_id, has_selection, guides } = self;
        (doc.w, doc.h, doc.ppi) = (*w, *h, *ppi);
        (doc.mode, doc.depth, doc.next_layer_id) = (*mode, *depth, *next_layer_id);
        doc.has_selection = *has_selection;
        doc.guides = guides.clone();
    }
}

pub struct Snapshot {
    meta: DocumentMeta,
    layers: Vec<Arc<LayerCopy>>,
    selection: MaskCopy,
    cursor: Cursor,
    sidecars: Arc<Sidecars>,
    /// Source pixels of the Smart Objects by layer id.
    originals: BTreeMap<u32, SurfaceCopy>,
    vector_masks: BTreeMap<u32, MaskCopy>,
    /// Masks of the alpha channels, in the order of the channels.
    channels: Vec<MaskCopy>,
    hdr: BTreeMap<u32, Arc<Plane<f32>>>,
    v5: Studio5State,
}

impl Snapshot {
    /// Copies the state of `s`. All data that is equal to `previous` is shared with it.
    pub fn capture(s: &StudioSession, previous: Option<&Snapshot>, meter: &MemoryMeter) -> Self {
        // The threads need only the layers. The state of an area can be a type that threads
        // cannot share.
        let copies: &[Arc<LayerCopy>] = previous.map_or(&[], |p| p.layers.as_slice());
        let layers = s
            .doc
            .layers
            .par_iter()
            .enumerate()
            .map(|(i, layer)| LayerCopy::capture(layer, find_copy(copies, layer.id, i), meter))
            .collect();
        let sidecars = Sidecars::capture(s);
        Self {
            meta: DocumentMeta::capture(&s.doc),
            layers,
            selection: MaskCopy::capture(&s.doc.selection, previous.map(|p| &p.selection), meter),
            cursor: Cursor::capture(s),
            sidecars: match previous {
                Some(p) if *p.sidecars == sidecars => p.sidecars.clone(),
                _ => Arc::new(sidecars),
            },
            originals: s
                .smart_objects
                .iter()
                .map(|(&id, o)| (id, SurfaceCopy::capture(&o.original, previous.and_then(|p| p.originals.get(&id)), meter)))
                .collect(),
            vector_masks: s
                .vector_masks
                .iter()
                .map(|(&id, m)| (id, MaskCopy::capture(m, previous.and_then(|p| p.vector_masks.get(&id)), meter)))
                .collect(),
            channels: s
                .alpha_channels
                .iter()
                .enumerate()
                .map(|(i, c)| MaskCopy::capture(&c.mask, previous.and_then(|p| p.channels.get(i)), meter))
                .collect(),
            hdr: s
                .hdr_buffers
                .iter()
                .map(|(&id, v)| {
                    let row = s.doc.find_layer_index(id).map_or(0, |i| s.doc.layers[i].pixels.w as usize * 4);
                    (id, Plane::capture(v, row, previous.and_then(|p| p.hdr.get(&id)), meter))
                })
                .collect(),
            v5: s.v5.clone(),
        }
    }

    /// Makes the document in `s` equal to this snapshot. Application settings and view settings
    /// stay. `live` is an exact snapshot of the current state of `s`, if the caller has one.
    /// It makes the function faster, because then the function does not read equal pixels.
    pub fn restore(&self, s: &mut StudioSession, live: Option<&Snapshot>) {
        self.restore_document(s, live);
        s.v5.restore_from(&self.v5);
    }

    /// The same as [`Self::restore`], but it also restores the application settings of the
    /// Studio v5 areas. A command that fails must not change them.
    pub fn restore_exactly(&self, s: &mut StudioSession) {
        self.restore_document(s, None);
        s.v5 = self.v5.clone();
    }

    fn restore_document(&self, s: &mut StudioSession, live: Option<&Snapshot>) {
        self.restore_layers(&mut s.doc, live);
        self.meta.apply(&mut s.doc);
        self.selection.restore(&mut s.doc.selection, live.map(|l| &l.selection));
        self.sidecars.apply(s);
        self.cursor.apply(s);

        let mut old = std::mem::take(&mut s.smart_objects);
        for (id, copy) in &self.originals {
            let Some(info) = self.sidecars.smart_objects.get(id) else { continue };
            let mut original = old.remove(id).map_or_else(empty_surface, |o| o.original);
            copy.restore(&mut original, live.and_then(|l| l.originals.get(id)));
            s.smart_objects.insert(*id, SmartObjectData { original, transform: info.transform(), filters: info.filters.clone() });
        }

        let mut old = std::mem::take(&mut s.vector_masks);
        for (id, copy) in &self.vector_masks {
            let mut mask = old.remove(id).unwrap_or_else(empty_mask);
            copy.restore(&mut mask, live.and_then(|l| l.vector_masks.get(id)));
            s.vector_masks.insert(*id, mask);
        }

        let mut old = std::mem::take(&mut s.alpha_channels).into_iter();
        s.alpha_channels = self
            .sidecars
            .channels
            .iter()
            .zip(&self.channels)
            .enumerate()
            .map(|(i, (info, copy))| {
                let mut mask = old.next().map_or_else(empty_mask, |c| c.mask);
                copy.restore(&mut mask, live.and_then(|l| l.channels.get(i)));
                AlphaChannel { name: info.name.clone(), mask, visible: info.visible, tint: info.tint() }
            })
            .collect();

        let mut old = std::mem::take(&mut s.hdr_buffers);
        for (id, plane) in &self.hdr {
            let mut data = old.remove(id).unwrap_or_default();
            plane.restore(&mut data, live.and_then(|l| l.hdr.get(id)).map(|p| &**p));
            s.hdr_buffers.insert(*id, data);
        }
    }

    fn restore_layers(&self, doc: &mut Document, live: Option<&Snapshot>) {
        let old = std::mem::take(&mut doc.layers);
        // A live snapshot of another document state must not describe these layers.
        let live = live.filter(|l| l.layers.len() == old.len());
        let mut positions: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, layer) in old.iter().enumerate().rev() {
            positions.entry(layer.id).or_default().push(i);
        }
        let mut old: Vec<Option<Layer>> = old.into_iter().map(Some).collect();
        let sources: Vec<(Option<Layer>, Option<&Arc<LayerCopy>>)> = self
            .layers
            .iter()
            .map(|copy| match positions.get_mut(&copy.meta.id).and_then(Vec::pop) {
                Some(i) => (old[i].take(), live.map(|l| &l.layers[i])),
                None => (None, None),
            })
            .collect();
        doc.layers = self.layers.par_iter().zip(sources).map(|(copy, (source, live))| copy.build(source, live)).collect();
    }

    /// Compares the snapshot with the current state. The state of the Studio v5 areas has no
    /// equality, so this function does not compare it. See [`same_area_state`].
    pub fn change_in(&self, s: &StudioSession) -> Change {
        if self.document_equals(s) {
            if self.cursor == Cursor::capture(s) { Change::None } else { Change::Cursor }
        } else {
            Change::Document
        }
    }

    fn document_equals(&self, s: &StudioSession) -> bool {
        // The cheap comparisons come first.
        self.layers.len() == s.doc.layers.len()
            && self.meta == DocumentMeta::capture(&s.doc)
            && self.layers.iter().zip(&s.doc.layers).all(|(a, b)| same_meta(&a.meta, b))
            && *self.sidecars == Sidecars::capture(s)
            && self.originals.len() == s.smart_objects.len()
            && self.vector_masks.len() == s.vector_masks.len()
            && self.channels.len() == s.alpha_channels.len()
            && self.hdr.len() == s.hdr_buffers.len()
            && self.selection.equals(&s.doc.selection)
            && self.layers.par_iter().zip(&s.doc.layers).all(|(a, b)| a.pixels.equals(&b.pixels) && a.mask.equals(&b.mask))
            && self.originals.iter().all(|(id, c)| s.smart_objects.get(id).is_some_and(|o| c.equals(&o.original)))
            && self.vector_masks.iter().all(|(id, c)| s.vector_masks.get(id).is_some_and(|m| c.equals(m)))
            && self.channels.iter().zip(&s.alpha_channels).all(|(c, a)| c.equals(&a.mask))
            && self.hdr.iter().all(|(id, p)| s.hdr_buffers.get(id).is_some_and(|v| p.equals(v)))
    }

    pub fn size(&self) -> (u32, u32) {
        (self.meta.w, self.meta.h)
    }

    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    pub fn v5(&self) -> &Studio5State {
        &self.v5
    }

    /// The pixels of a layer and their position in the document. `None` when the layer did not
    /// exist or had no pixels.
    pub fn layer_pixels(&self, layer_id: u32) -> Option<(Surface, i32, i32)> {
        let l = self.layers.iter().find(|l| l.meta.id == layer_id && l.meta.has_pixels)?;
        Some((l.pixels.to_surface(), l.meta.offset_x, l.meta.offset_y))
    }

    /// A new session with this state, for example to flatten it.
    pub fn to_session(&self, title: impl Into<String>) -> StudioSession {
        let mut s = StudioSession::new_blank(title, 1, 1, Rgba8::transparent());
        self.restore(&mut s, None);
        s
    }
}

/// Compares the document state of one area through its project file chunks. An area that has no
/// chunks for a value declares that the value is not part of the document.
pub fn same_area_state(area: &str, a: &Studio5State, b: &Studio5State) -> bool {
    macro_rules! compare {
        ($($field:ident),+ $(,)?) => {
            match area {
                $(stringify!($field) => same_chunks(a.$field.save_chunks(), b.$field.save_chunks()),)+
                _ => same_chunks(a.save_chunks(), b.save_chunks()),
            }
        };
    }
    compare!(
        project, psd, deep, formats, color, print, compositor, adjust, filters, smart, select, transform, warp, layout, stylus,
        retouch, typography, vector, motion, scene3d, shader, ai, neural, photo, automate,
    )
}

/// True when undo would change the document data of one area.
///
/// Some areas store settings of the application in the project file, for example the page setup
/// or the units of the rulers. `AreaState::restore_from` keeps these settings, so an undo step
/// for them would do nothing. An unknown name compares all areas.
pub fn undo_changes_area(area: &str, before: &Studio5State, now: &Studio5State) -> bool {
    macro_rules! compare {
        ($($field:ident),+ $(,)?) => {
            match area {
                $(stringify!($field) => {
                    let mut undone = now.$field.clone();
                    undone.restore_from(&before.$field);
                    !same_chunks(undone.save_chunks(), now.$field.save_chunks())
                })+
                _ => {
                    let mut undone = now.clone();
                    undone.restore_from(before);
                    !same_chunks(undone.save_chunks(), now.save_chunks())
                }
            }
        };
    }
    compare!(
        project, psd, deep, formats, color, print, compositor, adjust, filters, smart, select, transform, warp, layout, stylus,
        retouch, typography, vector, motion, scene3d, shader, ai, neural, photo, automate,
    )
}

/// Compares chunks without the order of the chunks and without the order of keys in JSON data,
/// because areas write hash maps.
pub fn same_chunks(mut a: Vec<Chunk>, mut b: Vec<Chunk>) -> bool {
    if a == b {
        return true;
    }
    a.sort_by(|x, y| x.name.cmp(&y.name));
    b.sort_by(|x, y| x.name.cmp(&y.name));
    let json = |data: &[u8]| serde_json::from_slice::<serde_json::Value>(data).ok();
    a.len() == b.len()
        && a.iter().zip(&b).all(|(x, y)| {
            x.name == y.name && (x.data == y.data || matches!((json(&x.data), json(&y.data)), (Some(p), Some(q)) if p == q))
        })
}
