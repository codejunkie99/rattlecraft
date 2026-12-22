//! Free Transform for layers, groups, selected pixels, masks, paths and the selection outline.

use std::collections::HashMap;
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{Value, json};

use super::connect;
use super::geometry::{LayerJob, border_value, change_layer, params_matrix, run_layer_hooks, store_layer};
use super::matrix::{Mat3, Quad, bounds, rect_quad};
use super::resample::{Method, Options};
use super::warp::{Window, is_exact, transform_deep, transform_mask, transform_surface};
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::deep::{self, DeepBuffer};
use crate::studio5::vector::layer::ShapeLayer;
use crate::studio5::vector::state::{NamedPath, redraw_mask, sync_in, sync_out};

/// What a transform changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Target {
    /// The selected pixels if there is a selection, or else the layers.
    #[default]
    Auto,
    /// The layers, the children of groups and the linked masks.
    Layers,
    /// The selected pixels of the active layer.
    SelectedPixels,
    /// The mask of the active layer without its pixels.
    LayerMask,
    VectorMask,
    /// The active path.
    Path,
    /// The outline of the selection without the pixels.
    SelectionOutline,
}

impl Target {
    pub const NAMES: &'static [&'static str] = &["auto", "layers", "selectedPixels", "layerMask", "vectorMask", "path", "selectionOutline"];
    const ALL: [Target; 7] =
        [Target::Auto, Target::Layers, Target::SelectedPixels, Target::LayerMask, Target::VectorMask, Target::Path, Target::SelectionOutline];

    pub fn parse(name: &str) -> Option<Target> {
        Self::NAMES.iter().position(|n| *n == name).map(|i| Self::ALL[i])
    }

    pub fn name(self) -> &'static str {
        Self::NAMES[Self::ALL.iter().position(|t| *t == self).unwrap_or(0)]
    }

    /// Replaces [`Target::Auto`] with the target for the current document.
    pub fn resolve(self, session: &StudioSession) -> Target {
        match self {
            Target::Auto if session.doc.has_selection && active(session).is_ok_and(|l| l.has_pixels) => Target::SelectedPixels,
            Target::Auto => Target::Layers,
            t => t,
        }
    }
}

/// One free transform.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub target: Target,
    /// The ids of the layers. Empty: the selected layers, or else the active layer. The layers that
    /// are linked with them follow.
    pub layers: Vec<u32>,
    pub options: Options,
    /// Transform a copy and keep the original.
    pub copy: bool,
}

fn active(session: &StudioSession) -> Result<&Layer, String> {
    session.doc.layers.get(session.active_layer_idx()).ok_or_else(|| "The document has no layer".to_string())
}

/// The positions of the target layers, of the layers that are linked with them, and of all layers
/// in target groups. An empty list means the selected layers, or else the active layer.
pub fn target_layers(session: &StudioSession, ids: &[u32]) -> Result<Vec<usize>, String> {
    let c = &session.v5.compositor;
    let mut ids = ids.to_vec();
    if ids.is_empty() {
        let id = active(session)?.id;
        // An old list without the active layer is not the selection of the user.
        ids = if c.selected.contains(&id) { c.selected.clone() } else { vec![id] };
        ids.retain(|id| session.doc.find_layer_index(*id).is_some());
    }
    if let Some(id) = ids.iter().find(|id| session.doc.find_layer_index(**id).is_none()) {
        return Err(format!("There is no layer with the id {id}"));
    }
    for group in &c.links {
        if group.iter().any(|id| ids.contains(id)) {
            ids.extend(group.iter().copied());
        }
    }
    let parents: HashMap<u32, u32> = session.doc.layers.iter().map(|l| (l.id, l.parent_id)).collect();
    let inside = |mut id: u32| {
        // The limit stops a loop in a damaged file.
        for _ in 0..=parents.len() {
            if ids.contains(&id) {
                return true;
            }
            match parents.get(&id) {
                Some(p) if *p != 0 => id = *p,
                _ => return false,
            }
        }
        false
    };
    Ok(session.doc.layers.iter().enumerate().filter(|(_, l)| inside(l.id)).map(|(i, _)| i).collect())
}

type Box4 = (f64, f64, f64, f64);

fn join(a: Option<Box4>, b: Option<Box4>) -> Option<Box4> {
    match (a, b) {
        (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))),
        (a, b) => a.or(b),
    }
}

/// The box around the pixels that are not equal to `empty`.
pub(super) fn mask_bounds(m: &Mask8, empty: u8) -> Option<Box4> {
    let w = m.w as usize;
    let rows: Vec<Option<(usize, usize)>> =
        m.data.par_chunks(w.max(1)).map(|r| Some((r.iter().position(|v| *v != empty)?, r.iter().rposition(|v| *v != empty)?))).collect();
    let y0 = rows.iter().position(|r| r.is_some())?;
    let y1 = rows.iter().rposition(|r| r.is_some())?;
    let (x0, x1) = rows.iter().flatten().fold((w, 0), |b, r| (b.0.min(r.0), b.1.max(r.1)));
    Some((x0 as f64, y0 as f64, x1 as f64 + 1.0, y1 as f64 + 1.0))
}

/// The box around the visible pixels of a layer, in document coordinates.
pub fn layer_bounds(l: &Layer) -> Option<Box4> {
    let (ox, oy) = (l.offset_x as f64, l.offset_y as f64);
    if l.kind == LayerKind::Shape {
        let s = l.shape;
        let (x, y) = (s.x as f64 + ox, s.y as f64 + oy);
        return Some((x, y, x + s.w as f64, y + s.h as f64));
    }
    if !l.has_pixels {
        return None;
    }
    let r = l.pixels.opaque_bounds();
    let (x, y) = (r.x as f64 + ox, r.y as f64 + oy);
    (!r.is_empty()).then_some((x, y, x + r.w as f64, y + r.h as f64))
}

/// The bounding box of the target: `(x0, y0, x1, y1)` in document coordinates.
pub fn target_bounds(session: &StudioSession, r: &Request) -> Result<Box4, String> {
    let empty = || "The target of the transform is empty".to_string();
    match r.target.resolve(session) {
        Target::Layers | Target::Auto => {
            let list = target_layers(session, &r.layers)?;
            list.iter().fold(None, |b, i| join(b, layer_bounds(&session.doc.layers[*i]))).ok_or_else(empty)
        }
        Target::SelectedPixels | Target::SelectionOutline => {
            if !session.doc.has_selection {
                return Err("There is no selection".into());
            }
            mask_bounds(&session.doc.selection, 0).ok_or_else(empty)
        }
        Target::LayerMask => {
            let l = active(session)?;
            if !l.has_mask {
                return Err("The active layer has no mask".into());
            }
            mask_bounds(&l.mask, border_value(&l.mask)).ok_or_else(empty)
        }
        Target::VectorMask => {
            let m = session.vector_masks.get(&active(session)?.id).ok_or("The active layer has no vector mask")?;
            mask_bounds(m, border_value(m)).ok_or_else(empty)
        }
        Target::Path => {
            let p = session.paths.get(session.active_path_idx).ok_or("There is no path")?;
            let points: Vec<(f64, f64)> = p.flatten(24).iter().map(|q| (q.0 as f64, q.1 as f64)).collect();
            if points.is_empty() { Err(empty()) } else { Ok(bounds(&points)) }
        }
    }
}

/// The centre of the pixel rectangle of the target. The base transform uses this point.
fn pixel_centre(session: &StudioSession, r: &Request, b: &Box4) -> (f64, f64) {
    let list = if r.target.resolve(session) == Target::Layers { target_layers(session, &r.layers).unwrap_or_default() } else { Vec::new() };
    if let [i] = list[..] {
        let l = &session.doc.layers[i];
        if l.has_pixels && l.kind != LayerKind::Shape {
            return (l.offset_x as f64 + l.pixels.w as f64 / 2.0, l.offset_y as f64 + l.pixels.h as f64 / 2.0);
        }
    }
    ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0)
}

/// Names of the reference point. The first name is the centre of the layer pixels.
pub const REFERENCES: &[&str] = &["layer", "center", "topLeft", "top", "topRight", "right", "bottomRight", "bottom", "bottomLeft", "left"];

/// The reference point of a transform.
pub fn reference_point(session: &StudioSession, r: &Request, b: &Box4, name: &str) -> Result<(f64, f64), String> {
    let (cx, cy) = ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
    Ok(match name {
        "layer" => pixel_centre(session, r, b),
        "center" => (cx, cy),
        "topLeft" => (b.0, b.1),
        "top" => (cx, b.1),
        "topRight" => (b.2, b.1),
        "right" => (b.2, cy),
        "bottomRight" => (b.2, b.3),
        "bottom" => (cx, b.3),
        "bottomLeft" => (b.0, b.3),
        "left" => (b.0, cy),
        _ => return Err(format!("`reference` must be one of: {}", REFERENCES.join(", "))),
    })
}

/// Moves a quarter turn to whole pixels, so it copies the pixels without blur. The direction of
/// the half pixel depends on the shape of the box. So four turns return to the same position.
fn snap_turn(m: &Mat3, b: &Box4) -> Mat3 {
    let n = &m.0;
    let quarter = m.is_affine() && n[0][0] == 0.0 && n[1][1] == 0.0 && n[0][1].abs() == 1.0 && n[1][0].abs() == 1.0;
    let half = |v: f64| ((v - v.floor()) - 0.5).abs() < 1e-6;
    if quarter && half(n[0][2]) && half(n[1][2]) {
        let d = if b.2 - b.0 > b.3 - b.1 { 0.5 } else { -0.5 };
        return m.then(&Mat3::translate(-d, d));
    }
    *m
}

fn check_locks(l: &Layer, moves_only: bool) -> Result<(), String> {
    let name = String::from_utf8_lossy(&l.name).into_owned();
    if l.flags.locked_all || l.flags.locked_position {
        return Err(format!("The position of the layer \"{name}\" is locked"));
    }
    if l.flags.locked_pixels && !moves_only {
        return Err(format!("The pixels of the layer \"{name}\" are locked"));
    }
    Ok(())
}

/// Checks that the result has a valid size.
fn check_result(b: &Box4, m: &Mat3) -> Result<(), String> {
    if !m.is_finite() || m.inverse().is_none() {
        return Err("The transform makes the image flat".into());
    }
    let q = rect_quad(b.0, b.1, b.2, b.3);
    if q.iter().any(|p| m.w_at(p.0, p.1) <= 0.0) {
        return Err("A part of the image would be behind the horizon".into());
    }
    let r = bounds(&m.apply_quad(&q));
    if r.2 - r.0 > MAX_DIM as f64 || r.3 - r.1 > MAX_DIM as f64 {
        return Err(format!("The result has {:.0} x {:.0} pixels. The limit is {MAX_DIM} for each side", r.2 - r.0, r.3 - r.1));
    }
    Ok(())
}

/// Transforms the target and adds one undo step. The result describes the new bounding box.
pub fn apply(session: &mut StudioSession, label: &str, m: &Mat3, r: &Request) -> Result<Value, String> {
    let target = r.target.resolve(session);
    let before = target_bounds(session, r)?;
    check_result(&before, m)?;
    let m = &snap_turn(m, &before);
    let result = |layers: Vec<u32>| {
        let q = m.apply_quad(&rect_quad(before.0, before.1, before.2, before.3));
        let b = bounds(&q);
        json!({"ok": true, "changed": *m != Mat3::IDENTITY, "target": target.name(), "layers": layers, "exact": is_exact(m),
            "x": b.0, "y": b.1, "width": b.2 - b.0, "height": b.3 - b.1, "corners": q.map(|p| [p.0, p.1])})
    };
    if *m == Mat3::IDENTITY && !r.copy {
        return Ok(result(Vec::new()));
    }
    let canvas = Window::canvas(session.doc.w, session.doc.h);
    let mut ids = Vec::new();
    match target {
        Target::Layers | Target::Auto => ids = transform_layers(session, label, m, r)?,
        Target::SelectedPixels => {
            ids.push(active(session)?.id);
            transform_pixels(session, label, m, r)?;
        }
        Target::LayerMask => {
            let i = session.active_layer_idx();
            check_locks(&session.doc.layers[i], false)?;
            let mask = &session.doc.layers[i].mask;
            let new = transform_mask(mask, m, &canvas, border_value(mask), &r.options)?;
            session.push_history(label);
            session.doc.layers[i].mask = new;
        }
        Target::VectorMask => {
            let l = active(session)?;
            check_locks(l, false)?;
            let id = l.id;
            let mask = &session.vector_masks[&id];
            let new = transform_mask(mask, m, &canvas, border_value(mask), &r.options)?;
            session.push_history(label);
            session.vector_masks.insert(id, new);
            if let Some(k) = session.v5.vector.masks.get_mut(&id) {
                // The mask has a path, so draw it again and keep it sharp.
                let k = Arc::make_mut(k);
                k.path = connect::map_path(&k.path, m);
                redraw_mask(session, id);
            }
        }
        Target::Path => {
            sync_in(session);
            let i = session.active_path_idx;
            let old = session.v5.vector.paths.get(i).ok_or("There is no path")?;
            let new = NamedPath { name: old.name.clone(), path: Arc::new(connect::map_path(&old.path, m)) };
            session.push_history(label);
            if r.copy {
                session.v5.vector.paths.push(new);
                session.active_path_idx = session.v5.vector.paths.len() - 1;
            } else {
                session.v5.vector.paths[i] = new;
            }
            sync_out(session);
        }
        Target::SelectionOutline => {
            let new = transform_mask(&session.doc.selection, m, &canvas, 0, &r.options)?;
            session.push_history(label);
            session.doc.has_selection = new.data.iter().any(|v| *v > 0);
            session.doc.selection = if session.doc.has_selection { new } else { Mask8::new(1, 1, 0) };
        }
    }
    session.dirty = true;
    session.v5.transform.last = Some(super::Last { matrix: *m, options: r.options });
    Ok(result(ids))
}

fn transform_layers(session: &mut StudioSession, label: &str, m: &Mat3, r: &Request) -> Result<Vec<u32>, String> {
    connect::prepare(session)?;
    let list = target_layers(session, &r.layers)?;
    let moves_only = is_exact(m) && m.0[0][0] == 1.0 && m.0[1][1] == 1.0;
    if !r.copy {
        for i in &list {
            check_locks(&session.doc.layers[*i], moves_only)?;
        }
    }
    let (w, h) = (session.doc.w, session.doc.h);
    let unlinked = &session.v5.transform.unlinked_masks;
    let mut new = Vec::new();
    for i in &list {
        let l = &session.doc.layers[*i];
        let layout = &session.v5.layout.content;
        let linked = !unlinked.contains(&l.id) && !layout.unlinked_masks.contains(&l.id);
        let vector_linked = !unlinked.contains(&l.id) && !layout.unlinked_vector_masks.contains(&l.id);
        let job = LayerJob {
            matrix: m,
            window: Window::around(w, h),
            canvas: Window::canvas(w, h),
            options: r.options,
            scale_styles: false,
            mask: linked,
            vector_mask: vector_linked,
        };
        new.push(change_layer(session, l, &job)?);
    }
    session.push_history(label);
    let shapes: Vec<(u32, Arc<ShapeLayer>)> = new.iter_mut().filter_map(|n| Some((n.layer.id, Arc::new(n.shape.take()?)))).collect();
    if !r.copy {
        let ids: Vec<u32> = new.iter().map(|n| n.layer.id).collect();
        for (i, n) in list.iter().zip(new) {
            store_layer(session, *i, n)?;
        }
        for id in &ids {
            run_layer_hooks(session, *id, m)?;
        }
        session.v5.vector.shapes.extend(shapes);
        return Ok(ids);
    }
    // The copies go above the highest original layer. Children keep their new parent.
    let mut position = list.last().map_or(0, |i| i + 1);
    let first = session.doc.next_layer_id;
    let fresh: HashMap<u32, u32> = new.iter().enumerate().map(|(k, n)| (n.layer.id, first + k as u32)).collect();
    session.doc.next_layer_id += new.len() as u32;
    let mut ids = Vec::new();
    for mut n in new {
        let old = n.layer.id;
        n.layer.id = fresh[&old];
        // The copy has its own smart object data and its own extended style.
        if let Some(v) = session.smart_objects.get(&old).cloned() {
            session.smart_objects.insert(n.layer.id, v);
        }
        if let Some(v) = session.ext_styles.get(&old).cloned() {
            session.ext_styles.insert(n.layer.id, v);
        }
        let (vector, gradients) = (&mut session.v5.vector, &mut session.v5.retouch.live_gradients);
        if let Some(v) = vector.shapes.get(&old).cloned() {
            vector.shapes.insert(n.layer.id, v);
        }
        if let Some(v) = vector.masks.get(&old).cloned() {
            vector.masks.insert(n.layer.id, v);
        }
        if let Some(v) = gradients.get(&old).cloned() {
            gradients.insert(n.layer.id, v);
        }
        crate::studio5::layout::frames::copy(&mut session.v5.layout.content, old, n.layer.id);
        n.layer.parent_id = fresh.get(&n.layer.parent_id).copied().unwrap_or(n.layer.parent_id);
        n.layer.name.extend_from_slice(b" copy");
        ids.push(n.layer.id);
        let empty = Layer::new_raster(n.layer.id, b"", 1, 1, crate::rt_core::color::Rgba8::transparent());
        session.doc.layers.insert(position, empty);
        store_layer(session, position, n)?;
        position += 1;
    }
    for id in &ids {
        run_layer_hooks(session, *id, m)?;
    }
    session.v5.vector.shapes.extend(shapes.into_iter().map(|(id, s)| (fresh[&id], s)));
    session.doc.active_layer = position - 1;
    for f in &mut session.timeline.frames {
        // New layers are visible in each frame, as in the base commands.
        f.layer_vis.resize(session.doc.layers.len(), true);
    }
    Ok(ids)
}

/// One color channel as a byte or a floating point number.
trait Channel: Copy + Send + Sync + Default {
    const FULL: f32;
    fn read(self) -> f32;
    fn write(v: f32) -> Self;
}

impl Channel for u8 {
    const FULL: f32 = 255.0;
    fn read(self) -> f32 {
        self as f32
    }
    fn write(v: f32) -> Self {
        (v + 0.5) as u8
    }
}

impl Channel for f32 {
    const FULL: f32 = 1.0;
    fn read(self) -> f32 {
        self
    }
    fn write(v: f32) -> Self {
        v
    }
}

/// Multiplies the alpha of an image at `(ox, oy)` with the selection, or with its inverse.
fn select_alpha<C: Channel>(data: &[C], w: usize, ox: i32, oy: i32, selection: &Mask8, inverse: bool) -> Vec<C> {
    let mut out = data.to_vec();
    out.par_chunks_mut((w * 4).max(4)).enumerate().for_each(|(y, row)| {
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            let (dx, dy) = (x as i64 + ox as i64, y as i64 + oy as i64);
            let s = if dx < 0 || dy < 0 { 0 } else { selection.get(dx.min(1 << 20) as u32, dy.min(1 << 20) as u32) };
            let k = if inverse { 255 - s } else { s };
            if k < 255 {
                p[3] = C::write(p[3].read() * k as f32 / 255.0);
            }
        }
    });
    out
}

struct Part<'a, C> {
    data: &'a [C],
    w: usize,
    h: usize,
    x: i32,
    y: i32,
}

/// Puts `top` over `bottom` on an area of `w` x `h` pixels at `(x, y)`.
fn stack<C: Channel>(bottom: &Part<C>, top: &Part<C>, x: i32, y: i32, w: usize, h: usize) -> Vec<C> {
    let mut out = vec![C::default(); w * h * 4];
    out.par_chunks_mut((w * 4).max(4)).enumerate().for_each(|(r, row)| {
        let at = |p: &Part<C>, c: usize| -> [f32; 4] {
            let (px, py) = (c as i64 + x as i64 - p.x as i64, r as i64 + y as i64 - p.y as i64);
            if px < 0 || py < 0 || px >= p.w as i64 || py >= p.h as i64 {
                return [0.0; 4];
            }
            let i = (py as usize * p.w + px as usize) * 4;
            std::array::from_fn(|k| p.data[i + k].read())
        };
        for (c, o) in row.chunks_exact_mut(4).enumerate() {
            let (b, t) = (at(bottom, c), at(top, c));
            let (ab, at) = (b[3] / C::FULL, t[3] / C::FULL);
            let a = at + ab * (1.0 - at);
            if a > 0.0 {
                for k in 0..3 {
                    o[k] = C::write((t[k] * at + b[k] * ab * (1.0 - at)) / a);
                }
                o[3] = C::write(a * C::FULL);
            }
        }
    });
    out
}

/// Cuts the selected pixels out, transforms them and puts them back over the layer.
fn transform_pixels(session: &mut StudioSession, label: &str, m: &Mat3, r: &Request) -> Result<(), String> {
    let index = session.active_layer_idx();
    let l = active(session)?;
    if !l.has_pixels || l.kind != LayerKind::Raster {
        return Err("The active layer has no pixels to cut. Rasterize the layer or remove the selection".into());
    }
    if l.flags.locked_all || l.flags.locked_pixels {
        return Err("The active layer is locked".into());
    }
    let (w, h, ox, oy) = (l.pixels.w as usize, l.pixels.h as usize, l.offset_x, l.offset_y);
    let selection = &session.doc.selection;
    let window = Window::around(session.doc.w, session.doc.h);
    let place = Mat3::translate(ox as f64, oy as f64).then(m);
    let float = Surface { data: select_alpha(&l.pixels.data, w, ox, oy, selection, false), ..l.pixels };
    let moved = transform_surface(&float, &place, &window, &r.options)?;
    // The new layer contains the old layer and the moved pixels.
    let seen = moved.image.opaque_bounds();
    let (mut x0, mut y0, mut x1, mut y1) = (ox as i64, oy as i64, ox as i64 + w as i64, oy as i64 + h as i64);
    if !seen.is_empty() {
        let (sx, sy) = (moved.x as i64 + seen.x as i64, moved.y as i64 + seen.y as i64);
        (x0, y0, x1, y1) = (x0.min(sx), y0.min(sy), x1.max(sx + seen.w as i64), y1.max(sy + seen.h as i64));
    }
    if x1 - x0 > MAX_DIM as i64 {
        (x0, x1) = (x0.max(window.x0), x1.min(window.x1));
    }
    if y1 - y0 > MAX_DIM as i64 {
        (y0, y1) = (y0.max(window.y0), y1.min(window.y1));
    }
    let (nw, nh, nx, ny) = ((x1 - x0) as usize, (y1 - y0) as usize, x0 as i32, y0 as i32);
    let rest = if r.copy { l.pixels.data.clone() } else { select_alpha(&l.pixels.data, w, ox, oy, selection, true) };
    let pixels = stack(
        &Part { data: &rest, w, h, x: ox, y: oy },
        &Part { data: &moved.image.data, w: moved.image.w as usize, h: moved.image.h as usize, x: moved.x, y: moved.y },
        nx,
        ny,
        nw,
        nh,
    );
    // A layer with only 8-bit values has no stored float pixels. The soft edge and the
    // interpolation make values between them, so the float pixels are necessary here too.
    let high = deep::resolve(session, l.id).or_else(|| session.v5.deep.layers.get(&l.id).cloned());
    let new_deep = match &high {
        Some(d) if d.w as usize == w && d.h as usize == h && d.rgba.len() >= w * h * 4 => {
            let float = DeepBuffer { w: d.w, h: d.h, rgba: Arc::new(select_alpha(&d.rgba, w, ox, oy, selection, false)) };
            let moved = transform_deep(&float, &place, &window, &Options { linear: false, ..r.options })?;
            let rest = if r.copy { d.rgba.to_vec() } else { select_alpha(&d.rgba, w, ox, oy, selection, true) };
            let data = stack(
                &Part { data: &rest, w, h, x: ox, y: oy },
                &Part { data: &moved.image.rgba, w: moved.image.w as usize, h: moved.image.h as usize, x: moved.x, y: moved.y },
                nx,
                ny,
                nw,
                nh,
            );
            Some(DeepBuffer { w: nw as u32, h: nh as u32, rgba: Arc::new(data) })
        }
        _ => None,
    };
    let outline = transform_mask(selection, m, &Window::canvas(session.doc.w, session.doc.h), 0, &r.options)?;
    let id = l.id;
    session.push_history(label);
    let l = &mut session.doc.layers[index];
    l.pixels = super::resample::surface(nw, nh, pixels);
    (l.offset_x, l.offset_y) = (nx, ny);
    session.v5.deep.layers.remove(&id);
    if let Some(d) = new_deep {
        deep::store(session, id, d)?;
    }
    // The old high dynamic range copy does not agree with the new pixels.
    session.hdr_buffers.remove(&id);
    session.doc.has_selection = outline.data.iter().any(|v| *v > 0);
    session.doc.selection = if session.doc.has_selection { outline } else { Mask8::new(1, 1, 0) };
    Ok(())
}

/// A fast image of the result for a drag on the canvas: the layer pixels in a size that has at
/// most `max_side` pixels, with bilinear interpolation. A smart object comes from its source, as
/// in the result. The matrix converts preview pixels to document positions. The session does not
/// change.
pub fn preview(session: &StudioSession, m: &Mat3, r: &Request, max_side: u32) -> Result<(Surface, Mat3), String> {
    let (w, h) = (session.doc.w, session.doc.h);
    let k = (max_side.clamp(16, MAX_DIM) as f64 / w.max(h) as f64).min(1.0);
    let (pw, ph) = (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1));
    let small = Mat3::scale(k, k);
    let window = Window::canvas(pw, ph);
    let options = Options { linear: false, noise: 0.0, method: if r.options.method == Method::Nearest { Method::Nearest } else { Method::Bilinear } };
    let mut out = Surface::blank(pw, ph);
    let pixels_only = r.target.resolve(session) == Target::SelectedPixels;
    let list = if pixels_only { vec![session.active_layer_idx()] } else { target_layers(session, &r.layers)? };
    let mut put = |image: &Surface, ox: i32, oy: i32, m: &Mat3| -> Result<(), String> {
        let p = transform_surface(image, &Mat3::translate(ox as f64, oy as f64).then(m).then(&small), &window, &options)?;
        for y in 0..p.image.h {
            for x in 0..p.image.w {
                let c = p.image.get_pixel(x, y);
                if c.a > 0 {
                    let (tx, ty) = (x as i32 + p.x, y as i32 + p.y);
                    if tx >= 0 && ty >= 0 {
                        out.blend_pixel_over(tx as u32, ty as u32, c, 255);
                    }
                }
            }
        }
        Ok(())
    };
    for i in list {
        let l = &session.doc.layers[i];
        if let Some(o) = session.v5.smart.object(l.id).ok().filter(|_| !pixels_only) {
            // The result draws a smart object from its source, so the preview does the same.
            let quad = super::connect::homography(m).map_quad(&o.quad);
            let quad = quad.ok_or("The transform moves a smart object out of the valid range")?;
            let r = crate::studio5::smart::preview_transform(session, l.id, &quad)?;
            put(&r.pixels, r.x, r.y, &Mat3::IDENTITY)?;
        } else if l.kind == LayerKind::Shape {
            let d = crate::studio5::vector::simple::draw(&l.shape, w, h);
            put(&d.pixels, d.x.saturating_add(l.offset_x), d.y.saturating_add(l.offset_y), m)?;
        } else if pixels_only && l.has_pixels {
            let cut = |inverse| Surface {
                data: select_alpha(&l.pixels.data, l.pixels.w as usize, l.offset_x, l.offset_y, &session.doc.selection, inverse),
                ..l.pixels
            };
            put(&cut(true), l.offset_x, l.offset_y, &Mat3::IDENTITY)?;
            put(&cut(false), l.offset_x, l.offset_y, m)?;
        } else if l.has_pixels {
            put(&l.pixels, l.offset_x, l.offset_y, m)?;
        }
    }
    Ok((out, Mat3::scale(1.0 / k, 1.0 / k)))
}

/// The matrix of the old transform parameters around a point.
pub(super) fn params_about(t: &crate::pro_tools::TransformParams, v_skew: f64, x: f64, y: f64) -> Mat3 {
    if v_skew == 0.0 {
        return params_matrix(t, 2.0 * x, 2.0 * y);
    }
    let mut p = super::matrix::Placement::at(x, y);
    let sign = |f: bool| if f { -1.0 } else { 1.0 };
    (p.scale_x, p.scale_y) = (t.scale_x as f64 * sign(t.flip_h), t.scale_y as f64 * sign(t.flip_v));
    (p.angle, p.h_skew, p.v_skew) = (t.rotate_deg as f64, t.skew_x_deg as f64, v_skew);
    (p.x, p.y) = (x + t.tx as f64, y + t.ty as f64);
    p.matrix()
}

/// The corners of a box after a perspective change. `horizontal` and `vertical` are -100 to 100
/// percent: a positive value makes the right side or the top side shorter.
pub fn perspective_quad(b: &Box4, horizontal: f64, vertical: f64) -> Quad {
    let (w, h) = (b.2 - b.0, b.3 - b.1);
    let (dx, dy) = (vertical.abs() / 100.0 * w / 2.0, horizontal.abs() / 100.0 * h / 2.0);
    let mut q = rect_quad(b.0, b.1, b.2, b.3);
    let (l, r) = if vertical >= 0.0 { (0, 1) } else { (3, 2) };
    q[l].0 += dx;
    q[r].0 -= dx;
    let (t, u) = if horizontal >= 0.0 { (1, 2) } else { (0, 3) };
    q[t].1 += dy;
    q[u].1 -= dy;
    q
}
