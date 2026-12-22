//! The session state of the vector area, and the functions that change layers.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::geom::{Matrix, pt};
use super::layer::{Paint, ShapeLayer, VectorMask};
use super::path::{Anchor, FillRule, Path, Subpath};
use crate::pro_tools::{BezierNode, VectorPath};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Document, Layer, LayerKind};
use crate::session::StudioSession;
use crate::studio5::{AreaState, Chunk};

/// The name of the path that is not saved yet.
pub const WORK_PATH: &str = "Work Path";

#[derive(Clone, Debug, PartialEq)]
pub struct NamedPath {
    pub name: String,
    pub path: Arc<Path>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// The paths of the Paths panel. The order is the order of `session.paths`.
    pub paths: Vec<NamedPath>,
    /// The name of the path that clips the document in a page layout program.
    pub clipping_path: Option<String>,
    /// The shape layers by layer id.
    pub shapes: BTreeMap<u32, Arc<ShapeLayer>>,
    /// The vector masks by layer id. `session.vector_masks` has the drawn masks.
    pub masks: BTreeMap<u32, Arc<VectorMask>>,
    /// Shapes that the user added to the library. They are an application setting.
    pub own_shapes: Vec<NamedPath>,
}

/// The form of the state in a project file.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    paths: Vec<(String, Path)>,
    clipping_path: Option<String>,
    shapes: BTreeMap<u32, ShapeLayer>,
    masks: BTreeMap<u32, VectorMask>,
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        *self = State { own_shapes: std::mem::take(&mut self.own_shapes), ..Default::default() };
    }

    fn restore_from(&mut self, snapshot: &Self) {
        *self = State { own_shapes: std::mem::take(&mut self.own_shapes), ..snapshot.clone() };
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        if self.paths.is_empty() && self.shapes.is_empty() && self.masks.is_empty() {
            return Vec::new();
        }
        let saved = Saved {
            paths: self.paths.iter().map(|p| (p.name.clone(), (*p.path).clone())).collect(),
            clipping_path: self.clipping_path.clone(),
            shapes: self.shapes.iter().map(|(k, v)| (*k, (**v).clone())).collect(),
            masks: self.masks.iter().map(|(k, v)| (*k, (**v).clone())).collect(),
        };
        serde_json::to_vec(&saved).map(|data| vec![Chunk::new("state.json", data)]).unwrap_or_default()
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        for c in chunks.iter().filter(|c| c.name == "state.json") {
            let s: Saved = serde_json::from_slice(&c.data).map_err(|e| format!("The vector data of the project is damaged: {e}"))?;
            for p in s.paths.iter().map(|p| &p.1).chain(s.masks.values().map(|m| &m.path)) {
                p.check()?;
            }
            for l in s.shapes.values() {
                l.path()?;
            }
            self.restore_from(&State {
                paths: s.paths.into_iter().map(|(name, path)| NamedPath { name, path: Arc::new(path) }).collect(),
                clipping_path: s.clipping_path,
                shapes: s.shapes.into_iter().map(|(k, v)| (k, Arc::new(v))).collect(),
                masks: s.masks.into_iter().map(|(k, v)| (k, Arc::new(v))).collect(),
                own_shapes: Vec::new(),
            });
        }
        Ok(())
    }
}

/// The path in the form of the old path tools. It has only the first subpath.
pub fn to_legacy(name: &str, path: &Path) -> VectorPath {
    let first = path.subpaths.first();
    let nodes = first.map_or(&[][..], |s| &s.anchors).iter().map(|a| BezierNode {
        x: a.p.x as f32,
        y: a.p.y as f32,
        in_dx: (a.h_in.x - a.p.x) as f32,
        in_dy: (a.h_in.y - a.p.y) as f32,
        out_dx: (a.h_out.x - a.p.x) as f32,
        out_dy: (a.h_out.y - a.p.y) as f32,
    });
    VectorPath { name: name.into(), nodes: nodes.collect(), closed: first.is_some_and(|s| s.closed) }
}

pub fn from_legacy(v: &VectorPath) -> Path {
    let anchors: Vec<Anchor> = v
        .nodes
        .iter()
        .map(|n| {
            let p = pt(n.x as f64, n.y as f64);
            Anchor::with_handles(p, p + pt(n.in_dx as f64, n.in_dy as f64), p + pt(n.out_dx as f64, n.out_dy as f64))
        })
        .collect();
    if anchors.is_empty() { Path::new() } else { Subpath::new(anchors, v.closed).into() }
}

/// Reads changes that the pen tool of the UI made in `session.paths`. A path without a change
/// keeps its complete data, for example more subpaths and exact coordinates.
pub fn sync_in(session: &mut StudioSession) {
    let old = std::mem::take(&mut session.v5.vector.paths);
    let same = |v: &VectorPath, p: &NamedPath| {
        let m = to_legacy(&p.name, &p.path);
        m.name == v.name && m.nodes == v.nodes && (m.closed == v.closed || m.nodes.is_empty())
    };
    session.v5.vector.paths = session
        .paths
        .iter()
        .enumerate()
        .map(|(i, v)| {
            old.get(i).filter(|p| same(v, p)).or_else(|| old.iter().find(|p| same(v, p))).cloned().unwrap_or_else(|| {
                let mut path = from_legacy(v);
                // The user moved points of the first subpath. The other subpaths stay.
                if let Some(p) = old.get(i).filter(|p| p.name == v.name && p.path.subpaths.len() > 1 && !path.is_empty()) {
                    path.subpaths.extend_from_slice(&p.path.subpaths[1..]);
                    path.rule = p.path.rule;
                }
                NamedPath { name: v.name.clone(), path: Arc::new(path) }
            })
        })
        .collect();
}

pub fn sync_out(session: &mut StudioSession) {
    session.paths = session.v5.vector.paths.iter().map(|p| to_legacy(&p.name, &p.path)).collect();
    if session.active_path_idx > session.paths.len() {
        session.active_path_idx = session.paths.len().saturating_sub(1);
    }
}

/// True when the layer is an editable shape layer.
pub fn is_shape_layer(session: &StudioSession, id: u32) -> bool {
    session.v5.vector.shapes.contains_key(&id)
}

/// The shape data of a layer in document coordinates. A simple shape of the base engine gives its vector form.
pub fn shape_data(session: &StudioSession, l: &Layer) -> Option<Arc<ShapeLayer>> {
    let simple = || (l.kind == LayerKind::Shape).then(|| Arc::new(super::simple::of_layer(l)));
    session.v5.vector.shapes.get(&l.id).cloned().or_else(simple)
}

/// Adds a shape layer above the active layer and draws it. The caller adds the undo step.
pub fn add_shape_layer(session: &mut StudioSession, name: &str, shape: ShapeLayer) -> Result<u32, String> {
    let mut l = Layer::new_raster(session.doc.next_layer_id, name.as_bytes(), 1, 1, Rgba8::transparent());
    let (pixels, x, y) = shape.render(session.doc.w, session.doc.h)?;
    (l.pixels, l.offset_x, l.offset_y) = (pixels, x, y);
    l.parent_id = session.doc.layers.get(session.active_layer_idx()).map_or(0, |l| l.parent_id);
    session.doc.add_layer(l);
    let id = session.doc.layers.last().map_or(0, |l| l.id);
    session.v5.vector.shapes.insert(id, Arc::new(ShapeLayer { offset: (x, y), ..shape }));
    session.dirty = true;
    Ok(id)
}

/// Draws a shape layer again after its data changed.
pub fn redraw(session: &mut StudioSession, id: u32) -> Result<(), String> {
    let Some(shape) = session.v5.vector.shapes.get(&id).cloned() else { return Ok(()) };
    let (pixels, x, y) = shape.render(session.doc.w, session.doc.h)?;
    let layer = session.doc.layers.iter_mut().find(|l| l.id == id).ok_or("The shape layer does not exist")?;
    (layer.pixels, layer.offset_x, layer.offset_y) = (pixels, x, y);
    layer.has_pixels = true;
    if layer.kind == LayerKind::Shape {
        // A simple shape got settings that only a vector shape can have.
        layer.kind = LayerKind::Raster;
    }
    session.v5.vector.shapes.insert(id, Arc::new(ShapeLayer { offset: (x, y), ..(*shape).clone() }));
    session.dirty = true;
    Ok(())
}

/// Moves the geometry of a shape layer to the position of its pixels. Call it before an edit,
/// because the move tool changes only the layer offset.
pub fn adopt_offset(session: &mut StudioSession, id: u32) -> Result<(), String> {
    let Some(shape) = session.v5.vector.shapes.get(&id).cloned() else { return Ok(()) };
    let Some(l) = session.doc.layers.iter().find(|l| l.id == id) else { return Ok(()) };
    let d = (l.offset_x - shape.offset.0, l.offset_y - shape.offset.1);
    if d != (0, 0) {
        let mut s = (*shape).clone();
        s.transform(Matrix::translate(d.0 as f64, d.1 as f64))?;
        s.offset = (l.offset_x, l.offset_y);
        session.v5.vector.shapes.insert(id, Arc::new(s));
    }
    Ok(())
}

/// Draws the vector mask of a layer into `session.vector_masks`.
pub fn redraw_mask(session: &mut StudioSession, id: u32) {
    match session.v5.vector.masks.get(&id) {
        Some(m) if m.enabled => {
            let mask = m.render(session.doc.w, session.doc.h);
            session.vector_masks.insert(id, mask);
        }
        _ => {
            session.vector_masks.remove(&id);
        }
    }
    session.dirty = true;
}

/// Changes the vector data of one layer: its shape and its linked mask. The transform tool
/// calls this function after it changed the layer. Shape layers are drawn again, so they stay
/// sharp.
pub fn transform_layer(session: &mut StudioSession, id: u32, m: Matrix) -> Result<(), String> {
    if !m.is_finite() || m.det().abs() < 1e-12 {
        return Err("The matrix is not valid".into());
    }
    if let Some(s) = session.v5.vector.shapes.get(&id) {
        let mut s = (**s).clone();
        s.transform(m)?;
        session.v5.vector.shapes.insert(id, Arc::new(s));
        redraw(session, id)?;
    }
    if let Some(mask) = session.v5.vector.masks.get(&id).filter(|m| m.linked).cloned() {
        let k = m.mean_scale();
        let mask = VectorMask { path: mask.path.transform(m), feather: mask.feather * k, ..(*mask).clone() };
        session.v5.vector.masks.insert(id, Arc::new(mask));
        redraw_mask(session, id);
    }
    Ok(())
}

/// Changes all vector data. Call it after the document changed, for example after a crop, a
/// new image size or a rotation. `m` maps old document coordinates to new ones.
pub fn transform_all(session: &mut StudioSession, m: Matrix) -> Result<(), String> {
    if !m.is_finite() || m.det().abs() < 1e-12 {
        return Err("The matrix is not valid".into());
    }
    sync_in(session);
    for p in &mut session.v5.vector.paths {
        p.path = Arc::new(p.path.transform(m));
    }
    sync_out(session);
    let ids: Vec<u32> = session.v5.vector.shapes.keys().chain(session.v5.vector.masks.keys()).copied().collect();
    let mut unique = ids;
    unique.sort_unstable();
    unique.dedup();
    for id in unique {
        // In a change of the complete document also a mask without a link moves.
        let linked = session.v5.vector.masks.get(&id).map(|k| k.linked);
        if let Some(k) = session.v5.vector.masks.get_mut(&id) {
            Arc::make_mut(k).linked = true;
        }
        transform_layer(session, id, m)?;
        if let (Some(l), Some(k)) = (linked, session.v5.vector.masks.get_mut(&id)) {
            Arc::make_mut(k).linked = l;
        }
    }
    Ok(())
}

/// Removes the data of deleted layers and draws all masks again. Call it after undo, redo or
/// after a project file is open.
pub fn refresh(session: &mut StudioSession) {
    let ids: Vec<u32> = session.doc.layers.iter().map(|l| l.id).collect();
    let v = &mut session.v5.vector;
    v.shapes.retain(|id, _| ids.contains(id));
    v.masks.retain(|id, _| ids.contains(id));
    let masks: Vec<u32> = v.masks.keys().copied().collect();
    session.vector_masks.retain(|id, _| ids.contains(id));
    let dirty = session.dirty;
    for id in masks {
        redraw_mask(session, id);
    }
    session.dirty = dirty;
}

/// Adds a shape layer from an outline of another module, for example text.
pub fn add_outline_layer(
    session: &mut StudioSession,
    name: &str,
    outline: &crate::studio5::outline::Outline,
    color: Rgba8,
    rule: FillRule,
) -> Result<u32, String> {
    let path = Path::from_outline(outline, rule);
    path.check()?;
    let fill = Paint::solid([color.r, color.g, color.b, color.a]);
    add_shape_layer(session, name, ShapeLayer::new(super::shapes::Shape::Path { path }, fill, None))
}
