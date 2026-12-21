//! The connection between the session and the data blocks of a project file.
//!
//! Each kind of state has its own block, so a damaged block costs only this state. The reader
//! does not trust the content: it checks all sizes, ids and positions, and it repairs or drops
//! values that other parts of the program cannot use.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use rayon::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;

use super::container::{MAX_BASE_LAYERS, MAX_POSITION, read_base, read_layers, read_trailer, repair_ids, write_base, write_layers, write_trailer};
use super::wire::{Cursor, DocumentInfo, LayerInfo, Sidecars, View};
use crate::color_modes::SmartObjectData;
use crate::rt_core::color::PixelFormat;
use crate::rt_core::doc::{AdjustmentParams, Document, Layer, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio_pro3::AlphaChannel;
use crate::studio5::{self, Chunk};

/// The names of the blocks. Names that end with `/` are the start of a name.
const META: &str = "meta";
const DOCUMENT: &str = "document";
const MORE_LAYERS: &str = "moreLayers";
const SIDECARS: &str = "sidecars";
const CURSOR: &str = "cursor";
const VIEW: &str = "view";
const SELECTION: &str = "selection";
const ALPHA: &str = "alpha/";
const VECTOR_MASK: &str = "vectorMask/";
const SMART_OBJECT: &str = "smartObject/";
const HDR: &str = "hdr/";
const AREA: &str = "v5/";
/// Only automatic copies have this block. See [`super::recovery`].
pub(super) const RECOVERY: &str = "recovery";

fn to_json<T: Serialize>(name: &str, v: &T) -> Result<Chunk, String> {
    Ok(Chunk::new(name, serde_json::to_vec(v).map_err(|e| format!("Cannot store {name}: {e}"))?))
}

/// An image buffer with its width and height.
fn plane(name: String, w: u32, h: u32, data: &[u8]) -> Chunk {
    let mut out = Vec::with_capacity(8 + data.len());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.extend_from_slice(data);
    Chunk::new(name, out)
}

fn floats_to_bytes(v: &[f32]) -> Vec<u8> {
    let mut out = vec![0; v.len() * 4];
    out.par_chunks_mut(1 << 16).zip(v.par_chunks(1 << 14)).for_each(|(out, v)| {
        for (o, v) in out.chunks_exact_mut(4).zip(v) {
            o.copy_from_slice(&v.to_le_bytes());
        }
    });
    out
}

/// All blocks for the trailer. `extra` are blocks of the caller.
fn blocks(s: &StudioSession, extra: Vec<Chunk>) -> Result<Vec<Chunk>, String> {
    let doc = &s.doc;
    let info = DocumentInfo {
        mode: doc.mode,
        depth: doc.depth,
        next_layer_id: doc.next_layer_id,
        has_selection: doc.has_selection,
        guides: doc.guides.clone(),
        layers: doc
            .layers
            .iter()
            .map(|l| LayerInfo {
                id: l.id,
                parent_id: l.parent_id,
                flags: l.flags,
                effects: l.effects,
                adjustment: l.adjustment,
                fill: l.fill,
                shape: l.shape,
            })
            .collect(),
    };
    let mut out = vec![
        to_json(META, &json!({"application": "RattleCraft", "version": env!("CARGO_PKG_VERSION")}))?,
        to_json(DOCUMENT, &info)?,
        to_json(SIDECARS, &Sidecars::capture(s))?,
        to_json(CURSOR, &Cursor::capture(s))?,
        to_json(VIEW, &View::capture(s))?,
    ];
    if let Some(more) = doc.layers.get(MAX_BASE_LAYERS..).filter(|l| !l.is_empty()) {
        let mut data = (more.len() as u32).to_le_bytes().to_vec();
        write_layers(&mut data, more);
        out.push(Chunk::new(MORE_LAYERS, data));
    }
    if doc.has_selection {
        out.push(plane(SELECTION.into(), doc.selection.w, doc.selection.h, &doc.selection.data));
    }
    for (i, c) in s.alpha_channels.iter().enumerate() {
        out.push(plane(format!("{ALPHA}{i}"), c.mask.w, c.mask.h, &c.mask.data));
    }
    // The maps have no order. Sorted ids give the same file for the same document.
    let mut masks: Vec<_> = s.vector_masks.iter().collect();
    masks.sort_by_key(|(id, _)| **id);
    out.extend(masks.into_iter().map(|(id, m)| plane(format!("{VECTOR_MASK}{id}"), m.w, m.h, &m.data)));
    let mut objects: Vec<_> = s.smart_objects.iter().collect();
    objects.sort_by_key(|(id, _)| **id);
    out.extend(objects.into_iter().map(|(id, o)| plane(format!("{SMART_OBJECT}{id}"), o.original.w, o.original.h, &o.original.data)));
    let mut hdr: Vec<_> = s.hdr_buffers.iter().collect();
    hdr.sort_by_key(|(id, _)| **id);
    out.extend(hdr.into_iter().map(|(id, v)| Chunk::new(format!("{HDR}{id}"), floats_to_bytes(v))));
    out.extend(s.v5.save_chunks().into_iter().map(|c| Chunk::new(format!("{AREA}{}", c.name), c.data)));
    out.extend(extra);
    let names: HashSet<String> = out.iter().map(|c| c.name.clone()).collect();
    out.extend(s.v5.project.unknown.iter().filter(|c| !names.contains(&c.name)).cloned());
    Ok(out)
}

/// Encodes the complete document as a project file.
pub fn encode(s: &StudioSession, extra: Vec<Chunk>) -> Result<Vec<u8>, String> {
    let blocks = blocks(s, extra)?;
    let mut out = write_base(&s.doc);
    write_trailer(&mut out, &blocks);
    Ok(out)
}

/// The block with the name `name` of a project file, without the other blocks.
pub fn read_block(bytes: &[u8], name: &str) -> Result<Option<Vec<u8>>, String> {
    let (_, used) = read_base(bytes)?;
    Ok(read_trailer(bytes, used, &mut Vec::new()).into_iter().find(|c| c.name == name).map(|c| c.data))
}

/// The blocks of one file. Each access takes a block out, so the blocks that stay are unknown.
struct Blocks {
    map: HashMap<String, Vec<u8>>,
    order: Vec<String>,
    warnings: Vec<String>,
}

impl Blocks {
    fn json<T: DeserializeOwned>(&mut self, name: &str) -> Option<T> {
        let data = self.map.remove(name)?;
        match serde_json::from_slice(&data) {
            Ok(v) => Some(v),
            Err(e) => {
                self.warnings.push(format!("The block \"{name}\" has an unknown content and was not read: {e}"));
                None
            }
        }
    }

    /// An image buffer: width, height and data. All sizes are valid.
    fn plane(&mut self, name: &str, channels: usize) -> Option<(u32, u32, Vec<u8>)> {
        let mut data = self.map.remove(name)?;
        let number = |i: usize| data.get(i..i + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes);
        let (w, h) = (number(0), number(4));
        if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM || data.len() - 8 != w as usize * h as usize * channels {
            self.warnings.push(format!("The block \"{name}\" has a wrong size and was not read."));
            return None;
        }
        data.drain(..8);
        Some((w, h, data))
    }

    fn mask(&mut self, name: &str) -> Option<Mask8> {
        self.plane(name, 1).map(|(w, h, data)| Mask8 { w, h, data })
    }

    fn surface(&mut self, name: &str) -> Option<Surface> {
        self.plane(name, 4).map(|(w, h, data)| Surface { w, h, fmt: PixelFormat::rgba8(), data })
    }

    /// The ids of all blocks with names such as `hdr/12`.
    fn ids(&self, prefix: &str) -> Vec<u32> {
        self.order.iter().filter_map(|n| n.strip_prefix(prefix)?.parse().ok()).collect()
    }

    /// All blocks that no other function took, in the order of the file.
    fn rest(&mut self) -> Vec<Chunk> {
        let map = &mut self.map;
        self.order.iter().filter_map(|n| map.remove(n).map(|data| Chunk { name: n.clone(), data })).collect()
    }
}

/// Opens a project file. Old files without a trailer open too. Problems that do not stop the
/// open are in `session.v5.project.open_warnings`.
pub fn open(s: &mut StudioSession, name: &str, bytes: &[u8]) -> Result<(), String> {
    let (mut doc, used) = read_base(bytes)?;
    let mut warnings = Vec::new();
    let chunks = read_trailer(bytes, used, &mut warnings);
    let order = chunks.iter().map(|c| c.name.clone()).collect();
    let mut b = Blocks { map: chunks.into_iter().map(|c| (c.name, c.data)).collect(), order, warnings };
    b.map.remove(META);
    b.map.remove(RECOVERY);

    if let Some(data) = b.map.remove(MORE_LAYERS) {
        let count = data.get(..4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes);
        match read_layers(&data, 4, count as usize) {
            Ok((more, _)) => doc.layers.extend(more),
            Err(e) => b.warnings.push(format!("Some layers were not read. {e}")),
        }
    }
    if let Some(info) = b.json::<DocumentInfo>(DOCUMENT) {
        apply_info(&mut doc, info, &mut b.warnings);
    }
    if doc.has_selection {
        match b.mask(SELECTION).filter(|m| (m.w, m.h) == (doc.w, doc.h)) {
            Some(m) => doc.selection = m,
            None => {
                doc.has_selection = false;
                b.warnings.push("The selection was not read.".into());
            }
        }
    }
    let ids: HashMap<u32, usize> = doc.layers.iter().map(|l| (l.id, l.pixels.data.len())).collect();
    s.replace_document(doc, name, None);

    if let Some(sidecars) = b.json::<Sidecars>(SIDECARS) {
        apply_sidecars(s, sidecars, &ids, &mut b);
    }
    for id in b.ids(VECTOR_MASK).into_iter().filter(|id| ids.contains_key(id)) {
        if let Some(m) = b.mask(&format!("{VECTOR_MASK}{id}")) {
            s.vector_masks.insert(id, m);
        }
    }
    for id in b.ids(HDR) {
        let Some(&len) = ids.get(&id) else { continue };
        let Some(data) = b.map.remove(&format!("{HDR}{id}")) else { continue };
        if data.len() == len * 4 {
            s.hdr_buffers.insert(id, data.chunks_exact(4).map(|v| f32::from_le_bytes([v[0], v[1], v[2], v[3]])).collect());
        } else {
            b.warnings.push(format!("The block \"{HDR}{id}\" has a wrong size and was not read."));
        }
    }
    if let Some(mut view) = b.json::<View>(VIEW) {
        view.exposure.0 = view.exposure.0.clamp(-32.0, 32.0);
        view.apply(s);
    }
    if let Some(c) = b.json::<Cursor>(CURSOR) {
        let last = |len: usize| len.saturating_sub(1);
        Cursor {
            layer: c.layer.min(last(s.doc.layers.len())),
            path: c.path.min(last(s.paths.len())),
            data_set: c.data_set.min(last(s.data_sets.len())),
            frame: c.frame.min(last(s.timeline.frames.len())),
        }
        .apply(s);
    }
    load_areas(s, &mut b);
    s.v5.project.unknown = Arc::new(b.rest());
    s.v5.project.open_warnings = Arc::new(b.warnings);
    Ok(())
}

/// Gives each Studio v5 area its blocks. A defect in one area must not stop the open.
fn load_areas(s: &mut StudioSession, b: &mut Blocks) {
    let mut unknown = Vec::new();
    let mut by_area: HashMap<String, Vec<Chunk>> = HashMap::new();
    for chunk in b.rest() {
        let area = chunk.name.strip_prefix(AREA).and_then(|n| n.split_once('/')).map(|(area, _)| area.to_string());
        match area.filter(|a| studio5::AREAS.iter().any(|x| x.name() == a)) {
            Some(area) => by_area.entry(area).or_default().push(Chunk::new(&chunk.name[AREA.len()..], chunk.data)),
            None => unknown.push(chunk),
        }
    }
    for area in studio5::AREAS {
        let Some(chunks) = by_area.remove(area.name()) else { continue };
        let before = s.v5.clone();
        let result = catch_unwind(AssertUnwindSafe(|| s.v5.load_chunks(&chunks))).unwrap_or_else(|_| Err("internal error".into()));
        if let Err(e) = result {
            s.v5 = before;
            b.warnings.push(format!("The data of the area \"{}\" was not read: {e}", area.name()));
        }
    }
    b.order = unknown.iter().map(|c| c.name.clone()).collect();
    b.map = unknown.into_iter().map(|c| (c.name, c.data)).collect();
}

fn apply_info(doc: &mut Document, info: DocumentInfo, warnings: &mut Vec<String>) {
    (doc.mode, doc.depth, doc.has_selection) = (info.mode, info.depth, info.has_selection);
    doc.next_layer_id = doc.next_layer_id.max(info.next_layer_id);
    doc.guides = info.guides;
    for g in &mut doc.guides {
        g.pos_px = g.pos_px.clamp(-MAX_POSITION, MAX_POSITION);
    }
    let same_layers = doc.layers.len() == info.layers.len() && doc.layers.iter().zip(&info.layers).all(|(l, i)| l.id == i.id);
    if !same_layers {
        warnings.push("The list of layers does not agree with the layer settings. Some layers have default settings.".into());
    }
    let mut by_id: HashMap<u32, LayerInfo> = info.layers.into_iter().map(|i| (i.id, i)).collect();
    for l in &mut doc.layers {
        let Some(i) = by_id.remove(&l.id) else { continue };
        // The base data also has these two values. Another program can change the base data.
        let (visible, clipped) = (l.flags.visible, l.flags.clipped);
        l.flags = i.flags;
        (l.flags.visible, l.flags.clipped) = (visible, clipped);
        (l.parent_id, l.effects, l.fill) = (i.parent_id, i.effects, i.fill);
        (l.adjustment, l.shape) = (valid_adjustment(i.adjustment), i.shape);
        (l.shape.x, l.shape.y) = (l.shape.x.clamp(-MAX_POSITION, MAX_POSITION), l.shape.y.clamp(-MAX_POSITION, MAX_POSITION));
        (l.shape.w, l.shape.h) = (l.shape.w.min(MAX_POSITION as u32), l.shape.h.min(MAX_POSITION as u32));
    }
    repair_ids(doc);
    if repair_parents(&mut doc.layers) > 0 {
        warnings.push("Some layers were in a group that does not exist. They are outside all groups now.".into());
    }
}

/// Limits values that could divide by zero or overflow in the adjustment functions.
fn valid_adjustment(a: AdjustmentParams) -> AdjustmentParams {
    use AdjustmentParams as A;
    let n = |v: i32| v.clamp(-10_000, 10_000);
    match a {
        A::BrightnessContrast { brightness, contrast } => A::BrightnessContrast { brightness: n(brightness), contrast: n(contrast) },
        A::Levels { in_black, in_white, gamma_x100, out_black, out_white } => {
            A::Levels { in_black: in_black.min(254), in_white: in_white.max(1), gamma_x100: gamma_x100.max(1), out_black, out_white }
        }
        A::Exposure { exposure_x100, offset_x1000, gamma_x100 } => {
            A::Exposure { exposure_x100: n(exposure_x100), offset_x1000: n(offset_x1000), gamma_x100: gamma_x100.max(1) }
        }
        A::Vibrance { vibrance, saturation } => A::Vibrance { vibrance: n(vibrance), saturation: n(saturation) },
        A::HueSaturation { hue, saturation, lightness, colorize } => {
            A::HueSaturation { hue: n(hue), saturation: n(saturation), lightness: n(lightness), colorize }
        }
        A::Posterize { levels } => A::Posterize { levels: levels.max(2) },
        other => other,
    }
}

/// Moves layers out of groups that do not exist, and breaks loops of groups. Returns the number
/// of changed layers.
fn repair_parents(layers: &mut [Layer]) -> usize {
    let groups: HashMap<u32, u32> = layers.iter().filter(|l| l.kind == LayerKind::Group).map(|l| (l.id, l.parent_id)).collect();
    let mut changed = 0;
    for l in layers {
        let mut parent = l.parent_id;
        let mut steps = 0;
        while let Some(&next) = groups.get(&parent).filter(|_| steps < groups.len()) {
            parent = next;
            steps += 1;
        }
        if parent != 0 {
            l.parent_id = 0;
            changed += 1;
        }
    }
    changed
}

fn apply_sidecars(s: &mut StudioSession, mut data: Sidecars, ids: &HashMap<u32, usize>, b: &mut Blocks) {
    data.type_layers.retain(|id, _| ids.contains_key(id));
    data.styles.retain(|id, _| ids.contains_key(id));
    data.smart_objects.retain(|id, _| ids.contains_key(id));
    for t in data.type_layers.values_mut() {
        t.size_px.0 = t.size_px.0.clamp(0.1, 5000.0);
    }
    for f in &mut data.frames {
        f.opacity_pct = f.opacity_pct.min(100);
        f.offset_y = f.offset_y.clamp(-MAX_POSITION, MAX_POSITION);
    }
    let default_frames = s.timeline.frames.clone();
    data.apply(s);
    if s.timeline.frames.is_empty() {
        s.timeline.frames = default_frames;
    }
    for (id, info) in &data.smart_objects {
        let object = match b.surface(&format!("{SMART_OBJECT}{id}")) {
            Some(original) => SmartObjectData { original, transform: info.transform(), filters: info.filters.clone() },
            None => {
                b.warnings.push(format!("The original pixels of the Smart Object in layer {id} are missing. The visible pixels replace them."));
                match s.layer_by_id(*id) {
                    Some(l) => SmartObjectData::from_surface(l.pixels.clone_surface()),
                    None => continue,
                }
            }
        };
        s.smart_objects.insert(*id, object);
    }
    for (i, info) in data.channels.iter().enumerate() {
        match b.mask(&format!("{ALPHA}{i}")) {
            Some(mask) => s.alpha_channels.push(AlphaChannel { name: info.name.clone(), mask, visible: info.visible, tint: info.tint() }),
            None => b.warnings.push(format!("The alpha channel \"{}\" was not read.", info.name)),
        }
    }
}
