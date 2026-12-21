//! Smart objects and smart filters.
//!
//! A smart object is a layer that shows the content of a source: an embedded file, an embedded
//! document, or a linked file. The four corner points of the object, an optional warp mesh and
//! the smart filters make the pixels of the layer. The source never changes, so an object that
//! was very small gets its original pixels back at 100 %.
//!
//! Commands and functions that change an object work on a copy of the [`State`]. A
//! [`render::Plan`] draws the new pixels, and only then the session changes. Thus an error
//! leaves the document, the history and the state as they were.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use super::params::ParamSpec;
use super::{Area, AreaState, Chunk};
use crate::rt_core::doc::{Document, LayerKind};
use crate::session::{CommandSpec, StudioSession};

mod commands;
mod contents;
mod filter_commands;
pub mod filters;
pub mod geom;
mod hash;
pub mod interchange;
mod legacy;
pub mod nested;
mod persist;
pub mod render;
pub mod resample;
pub mod source;
pub mod stack;
#[cfg(test)]
mod test_filters;
#[cfg(test)]
mod tests;

pub use commands::COMMANDS;
pub use contents::{commit_contents, open_contents};
pub use filter_commands::{apply_as_smart_filter, bounds, filter_mask_in_document, filter_params, set_filter_mask};
use filters::{FilterMask, FilterStack};
use geom::{Quad, WarpMesh, check_quad, rect_quad};
use nested::Context;
use render::{BaseCache, Plan, Rendered};
use resample::{Raster, Sampling, SourceImage};
use source::{Content, SmartSource, SourceData};
use stack::StackMode;

/// One smart object layer.
#[derive(Clone)]
pub struct SmartObject {
    /// The id of the source in [`State::sources`]. Objects with the same id share the content.
    pub source: String,
    /// The corner points of the source rectangle in document coordinates.
    pub quad: Quad,
    pub mesh: Option<WarpMesh>,
    pub sampling: Sampling,
    pub stack_mode: Option<StackMode>,
    pub filters: FilterStack,
    /// Problems of the last drawing, for example a filter that this engine does not have.
    pub warnings: Vec<String>,
    /// Data of the placed layer from another file format, for a complete round trip.
    pub extra: Option<Arc<Vec<u8>>>,
    rendered: Option<Rendered>,
    stacked: Option<(StackMode, u64, Arc<SourceImage>)>,
}

impl SmartObject {
    pub fn new(source: String, quad: Quad) -> Self {
        Self {
            source,
            quad,
            mesh: None,
            sampling: Sampling::default(),
            stack_mode: None,
            filters: FilterStack::default(),
            warnings: Vec::new(),
            extra: None,
            rendered: None,
            stacked: None,
        }
    }

    fn moved(&mut self, dx: i32, dy: i32) {
        render::moved(self, dx, dy);
    }
}

/// The connection of an open content document with the document around it.
#[derive(Clone)]
pub struct EditLink {
    /// The id of the source that the user edits.
    pub source: String,
    /// The layer from which the user opened the content.
    pub layer: u32,
    /// The outer document, when one session shows both documents one after the other.
    parent: Option<Arc<Mutex<Option<Box<StudioSession>>>>>,
}

#[derive(Clone, Default)]
pub struct State {
    /// Smart objects by layer id.
    pub objects: HashMap<u32, SmartObject>,
    pub sources: BTreeMap<String, SmartSource>,
    /// This document is the content of a smart object.
    pub edit: Option<EditLink>,
    /// Number of documents around this document.
    depth: u32,
    skip_link_check: bool,
    counter: u64,
    cache: BaseCache,
}

impl State {
    pub fn object(&self, layer: u32) -> Result<&SmartObject, String> {
        self.objects.get(&layer).ok_or_else(|| not_smart(layer))
    }

    pub fn object_mut(&mut self, layer: u32) -> Result<&mut SmartObject, String> {
        self.objects.get_mut(&layer).ok_or_else(|| not_smart(layer))
    }

    pub fn source_of(&self, layer: u32) -> Option<&SmartSource> {
        self.sources.get(&self.objects.get(&layer)?.source)
    }

    /// The layers that show a source, in ascending order.
    pub fn layers_of(&self, source: &str) -> Vec<u32> {
        let mut v: Vec<u32> = self.objects.iter().filter(|(_, o)| o.source == source).map(|(id, _)| *id).collect();
        v.sort_unstable();
        v
    }

    fn add_source(&mut self, content: Content) -> String {
        let id = loop {
            self.counter += 1;
            let id = hash::content_uuid(content.image.key, self.counter);
            if !self.sources.contains_key(&id) {
                break id;
            }
        };
        self.sources.insert(id.clone(), SmartSource::new(id.clone(), content));
        id
    }

    /// Removes the sources that no object uses.
    fn drop_unused(&mut self) {
        let used: HashSet<&str> = self.objects.values().map(|o| o.source.as_str()).collect();
        self.sources.retain(|id, _| used.contains(id.as_str()));
    }

    /// Keeps only the objects of some layers.
    pub fn retain_layers(&mut self, keep: impl Fn(u32) -> bool) {
        self.objects.retain(|id, _| keep(*id));
        self.drop_unused();
    }

    /// Copies objects with their sources from another document. `ids` has the new id for each
    /// old id. Both documents then have the same source ids.
    pub fn adopt(&mut self, from: &State, ids: &HashMap<u32, u32>) {
        for (old, new) in ids {
            let Some(o) = from.objects.get(old) else { continue };
            let mut o = o.clone();
            if let Some(s) = from.sources.get(&o.source) {
                match self.sources.get(&o.source) {
                    Some(mine) if !same_content(mine, s) => {
                        // The other document changed its copy of the source.
                        self.counter += 1;
                        let id = hash::content_uuid(self.counter, *new as u64);
                        self.sources.insert(id.clone(), SmartSource { id: id.clone(), ..s.clone() });
                        o.source = id;
                    }
                    Some(_) => {}
                    None => {
                        self.sources.insert(s.id.clone(), s.clone());
                    }
                }
            }
            self.objects.insert(*new, o);
        }
    }

    /// Levels of smart objects inside this document: 0 for a document without smart objects.
    pub fn levels(&self) -> u32 {
        self.objects.values().filter_map(|o| self.sources.get(&o.source)).map(|s| s.levels).max().unwrap_or(0)
    }

    /// The image that an object transforms: the content, or the result of its stack mode.
    fn image_of(&mut self, layer: u32, ctx: &Context, project: Option<&Path>) -> Result<Arc<SourceImage>, String> {
        let o = self.objects.get_mut(&layer).ok_or_else(|| not_smart(layer))?;
        let source = self.sources.get_mut(&o.source).ok_or("The content of this smart object is missing")?;
        let img = source.load(ctx, project)?;
        let Some(mode) = o.stack_mode else { return Ok(img) };
        if let Some((_, _, s)) = o.stacked.as_ref().filter(|s| s.0 == mode && s.1 == img.key) {
            return Ok(s.clone());
        }
        let s = Arc::new(SourceImage::new(stack::combine(&source.open(ctx, project)?, mode)?));
        o.stacked = Some((mode, img.key, s.clone()));
        Ok(s)
    }
}

fn not_smart(layer: u32) -> String {
    format!("The layer {layer} is not a smart object")
}

fn same_content(a: &SmartSource, b: &SmartSource) -> bool {
    match (&a.data, &b.data) {
        (SourceData::File(x), SourceData::File(y)) => Arc::ptr_eq(x, y) || x == y,
        (SourceData::Document(x), SourceData::Document(y)) => x.same_as(y),
        (SourceData::Linked(x), SourceData::Linked(y)) => x == y,
        _ => false,
    }
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        *self = Self { depth: self.depth, skip_link_check: self.skip_link_check, ..Self::default() };
    }

    fn restore_from(&mut self, snapshot: &Self) {
        // The link to the outer document belongs to the session, not to one undo step. New
        // source ids must not repeat the ids of the steps after the snapshot.
        *self = Self {
            edit: self.edit.take(),
            depth: self.depth,
            skip_link_check: self.skip_link_check,
            counter: self.counter.max(snapshot.counter),
            ..snapshot.clone()
        };
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        persist::save(self)
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        persist::load(self, chunks)
    }
}

/// Brings the state and the layers together. Other areas can add, copy, move and delete layers
/// without a call to this area, so each command and each public function starts here.
pub fn sync(session: &mut StudioSession) {
    let ctx = Context::of(session);
    let mut state = std::mem::take(&mut session.v5.smart);
    let old = std::mem::take(&mut session.smart_objects);
    let mut smart = HashSet::new();
    for l in session.doc.layers.iter().filter(|l| l.kind == LayerKind::SmartObject) {
        smart.insert(l.id);
        if let Some(o) = state.objects.get_mut(&l.id) {
            if let Some(r) = o.rendered {
                if (l.offset_x, l.offset_y) != (r.x, r.y) && (l.pixels.w, l.pixels.h) == (r.w, r.h) {
                    o.moved(l.offset_x.saturating_sub(r.x), l.offset_y.saturating_sub(r.y));
                }
            }
            continue;
        }
        let name = nested::layer_name(l);
        if let Some(data) = old.get(&l.id) {
            let (pixels, quad, filters) = legacy::import(data, l.offset_x, l.offset_y);
            if let Ok(id) = contents::pixels_as_source(&mut state, &name, pixels, &ctx) {
                state.objects.insert(l.id, SmartObject { filters, ..SmartObject::new(id, quad) });
            }
            continue;
        }
        // Another area copied the layer: the copy shares the content with the original.
        let key = hash::surface_key(&l.pixels);
        let original = state
            .objects
            .iter()
            .filter(|(_, o)| o.rendered.is_some_and(|r| r.pixels == key && (r.w, r.h) == (l.pixels.w, l.pixels.h)))
            .min_by_key(|(id, _)| **id)
            .map(|(_, o)| o.clone());
        if let Some(mut o) = original {
            if let Some(r) = o.rendered {
                o.moved(l.offset_x.saturating_sub(r.x), l.offset_y.saturating_sub(r.y));
            }
            state.objects.insert(l.id, o);
            continue;
        }
        // The layer comes from a file without the content. Its pixels are all that exists.
        let (w, h) = (l.pixels.w as f64, l.pixels.h as f64);
        if let Ok(id) = contents::pixels_as_source(&mut state, &name, l.pixels.clone_surface(), &ctx) {
            state.objects.insert(l.id, SmartObject::new(id, rect_quad(l.offset_x as f64, l.offset_y as f64, w, h)));
        }
    }
    state.retain_layers(|id| smart.contains(&id));
    session.v5.smart = state;
}

/// Draws a smart object again when its content changed. Returns warnings of the filters. The
/// caller adds the undo step before.
pub fn render(session: &mut StudioSession, layer: u32) -> Result<Vec<String>, String> {
    sync(session);
    let plan = Plan::new(session, session.v5.smart.clone(), &[layer], None)?;
    Ok(plan.apply(session))
}

/// The source of a smart object layer.
pub fn source_of(session: &StudioSession, layer: u32) -> Option<&SmartSource> {
    session.v5.smart.source_of(layer)
}

/// Puts the object on new corner points and draws it. This function adds no undo step.
pub fn set_transform(session: &mut StudioSession, layer: u32, quad: Quad) -> Result<Vec<String>, String> {
    check_quad(&quad)?;
    sync(session);
    let mut state = session.v5.smart.clone();
    state.object_mut(layer)?.quad = quad;
    let plan = Plan::new(session, state, &[layer], None)?;
    Ok(plan.apply(session))
}

/// Quick pixels of the object at other corner points, for a transform that the user drags. The
/// result covers only the canvas.
pub fn preview_transform(session: &StudioSession, layer: u32, quad: &Quad) -> Result<Raster, String> {
    render::preview(session, layer, quad)
}

/// Applies a map of the complete document to all smart objects, for a new image size, a crop
/// or a rotation of the canvas. Call it after the document has its new size. The function
/// draws the objects from their sources, so the image quality stays. It adds no undo step.
pub fn transform_document(session: &mut StudioSession, map: &geom::Homography) -> Result<Vec<String>, String> {
    let mut state = session.v5.smart.clone();
    let canvas = render::doc_rect(session);
    for o in state.objects.values_mut() {
        let bad = "The transform moves a smart object out of the valid range";
        let old = o.quad;
        o.quad = map.map_quad(&old).filter(|q| check_quad(q).is_ok()).ok_or(bad)?;
        if let Some(m) = o.filters.mask.as_mut().filter(|m| !m.linked) {
            // A mask that is not linked to the object still follows the document.
            let follow = FilterMask { linked: true, quad: old, ..m.clone() };
            let (outside, enabled) = (m.outside, m.enabled);
            *m = FilterMask { linked: false, enabled, outside, ..FilterMask::new(follow.draw(canvas, &o.quad), 0, 0, o.quad) };
        }
    }
    let ids: Vec<u32> = session.doc.layers.iter().map(|l| l.id).filter(|id| state.objects.contains_key(id)).collect();
    let plan = Plan::new(session, state, &ids, None)?;
    Ok(plan.apply(session))
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "smart"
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
        commands::dispatch(session, id, params)
    }

    fn after_open(&self, session: &mut StudioSession, _name: &str, _bytes: &[u8]) {
        sync(session);
        if session.v5.smart.skip_link_check {
            return;
        }
        let (io, path) = (session.io.clone(), session.path.clone());
        for s in session.v5.smart.sources.values_mut() {
            if let SourceData::Linked(l) = &mut s.data {
                l.check(&io, path.as_deref());
            }
        }
    }
}
