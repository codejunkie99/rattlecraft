//! Connects the geometry commands with the data of the other areas.
//!
//! Smart objects, shape layers and type layers have exact data. Their area draws them again, so
//! this module does not resample their pixels. Each area changes its data one time for each
//! command: a layer hook runs for a transform of a layer, and a document hook runs for a change
//! of the complete document.

use std::sync::Arc;

use serde_json::json;

use super::geometry::DocumentChange;
use super::matrix::Mat3;
use crate::rt_core::doc::Layer;
use crate::session::StudioSession;
use crate::studio5::Area;
use crate::studio5::layout::canvas::{CanvasMap, canvas_changed};
use crate::studio5::smart::geom::Homography;
use crate::studio5::vector::geom::{Matrix, pt};
use crate::studio5::vector::path::Path;
use crate::studio5::{layout, motion, smart, typography, vector};

pub(super) fn homography(m: &Mat3) -> Homography {
    let [a, b, c] = m.0;
    Homography([a[0], a[1], a[2], b[0], b[1], b[2], c[0], c[1], c[2]])
}

/// The matrix in the form of the vector area. `None` for a perspective.
fn affine(m: &Mat3) -> Option<Matrix> {
    let n = &m.0;
    let w = n[2][2];
    m.is_affine().then(|| Matrix::new(n[0][0] / w, n[1][0] / w, n[0][1] / w, n[1][1] / w, n[0][2] / w, n[1][2] / w))
}

/// Brings the data of the other areas up to date before a transform. The image does not change.
pub fn prepare(session: &mut StudioSession) -> Result<(), String> {
    motion::prepare(session);
    smart::sync(session);
    layout::guides::sync(session);
    let shapes: Vec<u32> = session.v5.vector.shapes.keys().copied().collect();
    shapes.into_iter().try_for_each(|id| vector::state::adopt_offset(session, id))
}

/// True if another area draws the layer after the transform `m`.
pub fn is_drawn_elsewhere(session: &StudioSession, l: &Layer, m: &Mat3) -> bool {
    session.v5.smart.object(l.id).is_ok()
        || m.is_affine() && (vector::is_shape_layer(session, l.id) || typography::model_of(session, l.id).is_ok())
}

/// The old high-precision pixels of a layer are not valid after its area drew it again.
fn drop_buffers(session: &mut StudioSession, id: u32) {
    session.v5.deep.layers.remove(&id);
    session.hdr_buffers.remove(&id);
}

/// All points and handles of a path after a transform.
pub fn map_path(p: &Path, m: &Mat3) -> Path {
    p.map(|q| {
        let (x, y) = m.apply(q.x, q.y);
        if x.is_finite() && y.is_finite() { pt(x, y) } else { q }
    })
}

pub fn smart_layer(session: &mut StudioSession, id: u32, m: &Mat3) -> Result<bool, String> {
    // A copy of a smart object gets its data here.
    smart::sync(session);
    let Ok(old) = session.v5.smart.object(id).map(|o| o.quad) else { return Ok(false) };
    let quad = homography(m).map_quad(&old).ok_or("The transform moves a smart object out of the valid range")?;
    smart::set_transform(session, id, quad)?;
    motion::transform_layer(session, id, m)?;
    Ok(true)
}

pub fn vector_layer(session: &mut StudioSession, id: u32, m: &Mat3) -> Result<bool, String> {
    let shape = vector::is_shape_layer(session, id);
    // The mask link of this area and of the area `layout` can also be open. Then the mask stays.
    let open = session.v5.transform.unlinked_masks.contains(&id) || session.v5.layout.content.unlinked_vector_masks.contains(&id);
    let keep = open && session.v5.vector.masks.get(&id).is_some_and(|k| k.linked);
    let set_link = |session: &mut StudioSession, on: bool| {
        if let Some(k) = session.v5.vector.masks.get_mut(&id) {
            Arc::make_mut(k).linked = on;
        }
    };
    if keep {
        set_link(session, false);
    }
    let Some(a) = affine(m) else {
        // A shape cannot have a perspective, so it becomes a pixel layer. Its mask stays a path.
        session.v5.vector.shapes.remove(&id);
        if let Some(k) = session.v5.vector.masks.get_mut(&id).filter(|k| k.linked) {
            let k = Arc::make_mut(k);
            k.path = map_path(&k.path, m);
            vector::state::redraw_mask(session, id);
        }
        if keep {
            set_link(session, true);
        }
        return Ok(false);
    };
    let result = vector::transform_layer(session, id, a);
    if keep {
        set_link(session, true);
    }
    result?;
    if shape {
        drop_buffers(session, id);
        motion::transform_layer(session, id, m)?;
    }
    Ok(shape)
}

pub fn type_layer(session: &mut StudioSession, id: u32, m: &Mat3) -> Result<bool, String> {
    let drawn = draw_type(session, id, m)?;
    if drawn {
        motion::transform_layer(session, id, m)?;
    }
    Ok(drawn)
}

/// Type stays type: the command of the type area gets the parts of the matrix.
fn draw_type(session: &mut StudioSession, id: u32, m: &Mat3) -> Result<bool, String> {
    let Some(a) = affine(m) else { return Ok(false) };
    let Ok((model, layout)) = typography::layout_of(session, id) else { return Ok(false) };
    let Some(index) = session.doc.find_layer_index(id) else { return Ok(false) };
    // The command uses the centre of the text as the fixed point.
    let t = model.transform;
    let b = layout.bounds().map_or([t[4], t[5], t[4], t[5]], |b| {
        let corners = [(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])].map(|(x, y)| typography::to_document(&model, x, y));
        corners.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])])
    });
    let c = pt((b[0] + b[2]) as f64 / 2.0, (b[1] + b[3]) as f64 / 2.0);
    let to = a.apply(c);
    // The matrix is a scale, then a horizontal skew, then a turn.
    let sx = a.a.hypot(a.b);
    let (sin, cos) = (a.b / sx, a.a / sx);
    let sy = a.d * cos - a.c * sin;
    let skew = (-(a.c * cos + a.d * sin) / sy).atan().to_degrees();
    let params = json!({
        "layerId": id,
        "scaleX": sx * 100.0,
        "scaleY": sy * 100.0,
        "rotate": sin.atan2(cos).to_degrees(),
        "skew": skew,
        "moveX": to.x - c.x,
        "moveY": to.y - c.y,
    });
    // A change of the document also moves locked layers, and the layer keeps its own name.
    let l = &mut session.doc.layers[index];
    let (flags, name) = (l.flags, l.name.clone());
    (l.flags.locked_all, l.flags.locked_pixels) = (false, false);
    let result = typography::Module.dispatch(session, "type.transform", &params);
    if let Some(l) = session.doc.layers.get_mut(index) {
        (l.flags, l.name) = (flags, name);
    }
    result?;
    drop_buffers(session, id);
    Ok(true)
}

/// The first hook of each layer. A pixel layer has its final offset here, so the timeline follows
/// now. The other hooks call the timeline after they drew their layer.
pub fn gradient_layer(session: &mut StudioSession, id: u32, m: &Mat3) -> Result<bool, String> {
    if !session.doc.layers.iter().any(|l| l.id == id && is_drawn_elsewhere(session, l, m)) {
        motion::transform_layer(session, id, m)?;
    }
    move_gradient(session, id, m);
    Ok(false)
}

/// Moves the end points of a gradient layer that stays editable.
fn move_gradient(session: &mut StudioSession, id: u32, m: &Mat3) {
    if let Some(g) = session.v5.retouch.live_gradients.get_mut(&id) {
        let (a, b) = (m.apply(g.from.0, g.from.1), m.apply(g.to.0, g.to.1));
        if [a.0, a.1, b.0, b.1].iter().all(|v| v.is_finite()) && a != b {
            (g.from, g.to) = (a, b);
            g.params["points"] = json!([[a.0, a.1], [b.0, b.1]]);
        }
    }
}

pub fn smart_document(session: &mut StudioSession, c: &DocumentChange) -> Result<(), String> {
    if session.doc.layers.iter().any(|l| session.v5.smart.object(l.id).is_ok()) {
        smart::transform_document(session, &homography(&c.matrix))?;
    }
    Ok(())
}

/// Paths, shape layers and vector masks.
pub fn vector_document(session: &mut StudioSession, c: &DocumentChange) -> Result<(), String> {
    let shapes: Vec<u32> = session.v5.vector.shapes.keys().copied().collect();
    if let Some(a) = affine(&c.matrix) {
        vector::transform_all(session, a)?;
        shapes.into_iter().for_each(|id| drop_buffers(session, id));
        return Ok(());
    }
    vector::state::sync_in(session);
    for p in &mut session.v5.vector.paths {
        p.path = Arc::new(map_path(&p.path, &c.matrix));
    }
    vector::state::sync_out(session);
    let masks: Vec<u32> = session.v5.vector.masks.keys().copied().collect();
    for id in masks {
        if let Some(k) = session.v5.vector.masks.get_mut(&id) {
            let k = Arc::make_mut(k);
            k.path = map_path(&k.path, &c.matrix);
        }
        vector::state::redraw_mask(session, id);
    }
    // A shape cannot have a perspective. Its pixels are the result.
    session.v5.vector.shapes.clear();
    Ok(())
}

pub fn type_document(session: &mut StudioSession, c: &DocumentChange) -> Result<(), String> {
    let ids: Vec<u32> = session.type_specs.keys().copied().collect();
    ids.into_iter().try_for_each(|id| draw_type(session, id, &c.matrix).map(|_| ()))
}

pub fn gradient_document(session: &mut StudioSession, c: &DocumentChange) -> Result<(), String> {
    let ids: Vec<u32> = session.v5.retouch.live_gradients.keys().copied().collect();
    ids.into_iter().for_each(|id| move_gradient(session, id, &c.matrix));
    Ok(())
}

/// The steps that together give an upright matrix: a quarter turn, mirrors, a scale and a move.
/// `None` for other angles and for a perspective.
pub(super) fn canvas_steps(m: &Mat3) -> Option<Vec<CanvasMap>> {
    let a = affine(m)?;
    let mut steps = Vec::new();
    let (x, y) = if a.b == 0.0 && a.c == 0.0 {
        (a.a, a.d)
    } else if a.a == 0.0 && a.d == 0.0 {
        // This turn gives (-y, x).
        steps.push(CanvasMap::RotateCw { w: 0, h: 0 });
        (-a.c, a.b)
    } else {
        return None;
    };
    if x < 0.0 {
        steps.push(CanvasMap::FlipHorizontal { w: 0 });
    }
    if y < 0.0 {
        steps.push(CanvasMap::FlipVertical { h: 0 });
    }
    if (x.abs(), y.abs()) != (1.0, 1.0) {
        steps.push(CanvasMap::Scale { sx: x.abs(), sy: y.abs() });
    }
    if (a.e, a.f) != (0.0, 0.0) {
        steps.push(CanvasMap::Offset { dx: a.e, dy: a.f });
    }
    Some(steps)
}

/// Guides, artboards, frames, notes, counts and the rulers. Guides and artboards are upright, so
/// only the notes and the count marks follow a turn that is not a multiple of 90 degrees.
pub fn layout_document(session: &mut StudioSession, c: &DocumentChange) -> Result<(), String> {
    // This is the last hook, so all layers have their final offsets for the timeline.
    motion::transform_document(session, &c.matrix)?;
    if let Some(steps) = canvas_steps(&c.matrix) {
        steps.into_iter().for_each(|s| canvas_changed(session, s));
        return Ok(());
    }
    let content = &mut session.v5.layout.content;
    let at = |x: f64, y: f64| {
        let p = c.matrix.apply(x, y);
        if p.0.is_finite() && p.1.is_finite() { p } else { (x, y) }
    };
    for n in &mut content.notes {
        (n.x, n.y) = at(n.x, n.y);
    }
    for k in content.counts.iter_mut().flat_map(|g| &mut g.marks) {
        (k.x, k.y) = at(k.x, k.y);
    }
    Ok(())
}
