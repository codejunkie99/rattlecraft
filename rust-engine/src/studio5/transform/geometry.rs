//! Applies a matrix to a layer or to a complete document with all of its data.
//!
//! The functions compute the new data first and change the session only after each step
//! succeeded. So a command that fails changes nothing.

use std::collections::HashMap;
use std::sync::Arc;

use super::connect;
use super::matrix::{Mat3, bounds, rect_quad};
use super::resample::{Options, check_size};
use super::warp::{Placed, Window, is_exact, transform_deep, transform_mask, transform_surface};
use crate::pro_tools::TransformParams;
use crate::rt_core::color::{BitDepth, Rgba8};
use crate::rt_core::doc::{FillSpec, Layer, LayerKind, ShapeKind};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::compositor::style::{EffectFill, LayerStyle};
use crate::studio5::deep::{self, DeepBuffer};
use crate::studio5::vector::layer::ShapeLayer;
use crate::studio5::vector::simple;
use crate::text_engine::{TypeLayerSpec, rasterize_type_layer};

/// A change of the complete document.
#[derive(Clone, Copy, Debug)]
pub struct DocumentChange {
    /// Converts positions of the old canvas to positions of the new canvas.
    pub matrix: Mat3,
    pub w: u32,
    pub h: u32,
    pub options: Options,
    /// Scale the lengths of layer styles with the image.
    pub scale_styles: bool,
    /// Keep the layer pixels outside of the new canvas.
    pub keep_outside: bool,
}

impl DocumentChange {
    /// A change that only moves the image, on a canvas of `w` x `h` pixels.
    pub fn new(matrix: Mat3, w: u32, h: u32) -> Self {
        Self { matrix, w, h, options: Options::default(), scale_styles: true, keep_outside: true }
    }
}

/// A function of another area that transforms its own data of one layer. It returns true if the
/// area changed the layer completely: its own data, the pixels and the offset. Then this module
/// changes only the masks and the style of the layer.
pub type LayerHook = fn(&mut StudioSession, u32, &Mat3) -> Result<bool, String>;

/// A function of another area that transforms its own data after a change of the document.
pub type DocumentHook = fn(&mut StudioSession, &DocumentChange) -> Result<(), String>;

/// The other areas for a transform of one layer. The first one that returns true ends the list.
pub const LAYER_HOOKS: &[LayerHook] = &[connect::gradient_layer, connect::vector_layer, connect::smart_layer, connect::type_layer];
/// The other areas for a change of the document. They run after the canvas has its new size. The
/// area `motion` compares the size of the document itself.
pub const DOCUMENT_HOOKS: &[DocumentHook] =
    &[connect::smart_document, connect::vector_document, connect::type_document, connect::gradient_document, connect::layout_document];

pub(super) fn run_layer_hooks(session: &mut StudioSession, id: u32, m: &Mat3) -> Result<(), String> {
    for hook in LAYER_HOOKS {
        if hook(session, id, m)? {
            break;
        }
    }
    Ok(())
}

/// The largest memory for the layers of a result.
const MAX_BYTES: u64 = 8 << 30;

/// The new data of one layer.
pub(super) struct NewLayer {
    pub layer: Layer,
    pub spec: Option<TypeLayerSpec>,
    pub deep: Option<DeepBuffer>,
    pub hdr: Option<Vec<f32>>,
    pub style: Option<LayerStyle>,
    pub fill: Option<EffectFill>,
    pub vector_mask: Option<Mask8>,
    /// The transform that the type or smart object data does not contain.
    pub own_matrix: Option<Mat3>,
    /// The new form of a simple shape that got an angle. Store it after the hooks, because it has the transform already.
    pub shape: Option<ShapeLayer>,
}

/// Which parts of a layer change, and how.
pub(super) struct LayerJob<'a> {
    pub matrix: &'a Mat3,
    /// The limit for pixels.
    pub window: Window,
    /// The new canvas, for masks.
    pub canvas: Window,
    pub options: Options,
    pub scale_styles: bool,
    pub mask: bool,
    pub vector_mask: bool,
}

/// The value for the new area around a mask: the value that most border pixels have.
pub(super) fn border_value(m: &Mask8) -> u8 {
    let (w, h) = (m.w, m.h);
    let row = (0..w).flat_map(|x| [m.get(x, 0), m.get(x, h - 1)]);
    let column = (0..h).flat_map(|y| [m.get(0, y), m.get(w - 1, y)]);
    let (n, light) = row.chain(column).fold((0u32, 0u32), |c, v| (c.0 + 1, c.1 + (v >= 128) as u32));
    if light * 2 > n { 255 } else { 0 }
}

/// The matrix of the base transform parameters around the centre of a `w` x `h` image.
pub(super) fn params_matrix(t: &TransformParams, w: f64, h: f64) -> Mat3 {
    let size = |v: f32| if v.is_finite() && v.abs() >= 0.01 { v as f64 } else { 1.0 };
    let flip = |f: bool| if f { -1.0 } else { 1.0 };
    Mat3::translate(-w / 2.0, -h / 2.0)
        .then(&Mat3::scale(size(t.scale_x) * flip(t.flip_h), size(t.scale_y) * flip(t.flip_v)))
        .then(&Mat3::skew_deg(t.skew_x_deg as f64, 0.0))
        .then(&Mat3::rotate_deg(t.rotate_deg as f64))
        .then(&Mat3::translate(w / 2.0 + t.tx as f64, h / 2.0 + t.ty as f64))
}

/// `Some(scale)` for a matrix that only moves and enlarges in the same way on both axes.
fn uniform_scale(m: &Mat3) -> Option<f64> {
    let (a, d) = (m.0[0][0], m.0[1][1]);
    (m.is_affine() && m.0[0][1] == 0.0 && m.0[1][0] == 0.0 && a > 0.0 && (a - d).abs() < a * 0.005).then_some((a * d).sqrt())
}

/// The new shape if its style can describe the result.
fn move_shape(l: &Layer, m: &Mat3) -> Option<crate::rt_core::doc::ShapeStyle> {
    let s = l.shape;
    let n = &m.0;
    let turned = n[0][0] == 0.0 && n[1][1] == 0.0;
    if !m.is_affine() || !(turned || n[0][1] == 0.0 && n[1][0] == 0.0) {
        return None;
    }
    let same = match s.kind {
        ShapeKind::Rect | ShapeKind::RoundedRect | ShapeKind::Ellipse => true,
        ShapeKind::Triangle | ShapeKind::Polygon | ShapeKind::Star => !turned && n[1][1] > 0.0,
        ShapeKind::Line => true,
    };
    if !same {
        return None;
    }
    let (x, y) = (s.x as f64 + l.offset_x as f64, s.y as f64 + l.offset_y as f64);
    let b = bounds(&rect_quad(x, y, x + s.w as f64, y + s.h as f64).map(|p| m.apply(p.0, p.1)));
    let k = m.mean_scale_at(0.0, 0.0);
    let length = |v: u16| if v == 0 { 0 } else { (v as f64 * k).round().clamp(1.0, 65535.0) as u16 };
    let mut out = s;
    (out.x, out.y) = (b.0.round() as i32, b.1.round() as i32);
    (out.w, out.h) = ((b.2 - b.0).round().max(1.0) as u32, (b.3 - b.1).round().max(1.0) as u32);
    (out.stroke_width, out.corner_radius) = (length(s.stroke_width), length(s.corner_radius));
    if s.kind == ShapeKind::Line {
        // A quarter turn or a mirror changes the direction of a line.
        let (dx, dy) = simple::Direction::of(&s).vector();
        out.sides = simple::Direction::to(n[0][0] * dx + n[0][1] * dy, n[1][0] * dx + n[1][1] * dy) as u8;
    }
    Some(out)
}

/// The direction of a gradient after the turn and the mirror of a matrix. The angle is
/// clockwise from the x axis.
fn turn_angle(deg: f64, m: &Mat3) -> f64 {
    let Some(p) = m.decompose() else { return deg };
    let (s, c) = deg.to_radians().sin_cos();
    let (rs, rc) = p.angle.to_radians().sin_cos();
    let s = if p.scale_y < 0.0 { -s } else { s };
    (rs * c + rc * s).atan2(rc * c - rs * s).to_degrees().rem_euclid(360.0)
}

fn turns(m: &Mat3) -> bool {
    m.decompose().is_some_and(|p| p.angle.abs() > 1e-9 || p.scale_y < 0.0)
}

fn turn_fill(f: &EffectFill, m: &Mat3) -> EffectFill {
    match f {
        EffectFill::Gradient(g) if turns(m) => {
            let mut g = g.clone();
            g.angle_deg = (360.0 - turn_angle(-g.angle_deg as f64, m)).rem_euclid(360.0) as f32;
            EffectFill::Gradient(g)
        }
        EffectFill::Pattern(p) => {
            let mut p = p.clone();
            p.scale *= m.mean_scale_at(0.0, 0.0) as f32;
            let o = m.apply_vector(p.offset.0 as f64, p.offset.1 as f64);
            p.offset = (o.0 as f32, o.1 as f32);
            EffectFill::Pattern(p)
        }
        other => other.clone(),
    }
}

/// Multiplies all lengths of a layer style.
pub(super) fn scale_style(s: &LayerStyle, k: f32) -> LayerStyle {
    let mut s = s.clone();
    let fill = |f: &mut EffectFill| {
        if let EffectFill::Pattern(p) = f {
            p.scale *= k;
            p.offset = (p.offset.0 * k, p.offset.1 * k);
        }
    };
    for v in s.drop_shadows.iter_mut().chain(&mut s.inner_shadows) {
        v.distance *= k;
        v.size *= k;
    }
    for g in s.outer_glow.iter_mut().chain(&mut s.inner_glow) {
        g.size *= k;
        fill(&mut g.fill);
    }
    if let Some(b) = &mut s.bevel {
        b.size *= k;
        b.soften *= k;
    }
    if let Some(v) = &mut s.satin {
        v.distance *= k;
        v.size *= k;
    }
    for v in &mut s.strokes {
        v.size *= k;
        fill(&mut v.fill);
    }
    s.overlays.iter_mut().for_each(|v| fill(&mut v.fill));
    s
}

fn scale_effects(l: &mut Layer, k: f64) {
    let e = &mut l.effects;
    let signed = |v: i16| (v as f64 * k).round().clamp(-32768.0, 32767.0) as i16;
    let length = |v: u8| if v == 0 { 0 } else { (v as f64 * k).round().clamp(1.0, 255.0) as u8 };
    (e.drop_shadow_dx, e.drop_shadow_dy) = (signed(e.drop_shadow_dx), signed(e.drop_shadow_dy));
    e.drop_shadow_blur = length(e.drop_shadow_blur);
    e.outer_glow_radius = length(e.outer_glow_radius);
    e.stroke_width = length(e.stroke_width);
}

/// A copy of a layer without its pixels and its mask, which can be large.
fn outline_of(l: &Layer) -> Layer {
    let mut n = Layer::new_raster(l.id, &l.name, 1, 1, Rgba8::transparent());
    n.parent_id = l.parent_id;
    n.kind = l.kind;
    n.blend = l.blend;
    n.opacity = l.opacity;
    n.fill_opacity = l.fill_opacity;
    n.offset_x = l.offset_x;
    n.offset_y = l.offset_y;
    n.flags = l.flags;
    n.effects = l.effects;
    n.adjustment = l.adjustment;
    n.fill = l.fill;
    n.shape = l.shape;
    n.has_pixels = l.has_pixels;
    n.has_mask = l.has_mask;
    n
}

/// Computes the new data of one layer. The session does not change.
pub(super) fn change_layer(session: &StudioSession, l: &Layer, job: &LayerJob) -> Result<NewLayer, String> {
    let m = job.matrix;
    let mut n = NewLayer {
        layer: outline_of(l),
        spec: session.type_specs.get(&l.id).cloned(),
        deep: None,
        hdr: None,
        style: session.v5.compositor.styles.get(&l.id).cloned(),
        fill: session.v5.compositor.fills.get(&l.id).map(|f| turn_fill(f, m)),
        vector_mask: session.vector_masks.get(&l.id).cloned(),
        own_matrix: super::layer_matrix(session, l),
        shape: None,
    };
    let place = Mat3::translate(l.offset_x as f64, l.offset_y as f64).then(m);
    let surface = |s: &Surface, m: &Mat3| transform_surface(s, m, &job.window, &job.options);
    let put = |n: &mut NewLayer, p: Placed<Surface>| {
        (n.layer.pixels, n.layer.offset_x, n.layer.offset_y) = (p.image, p.x, p.y);
    };
    let moves_only = is_exact(m) && m.0[0][0] == 1.0 && m.0[1][1] == 1.0;
    if connect::is_drawn_elsewhere(session, l, m) {
        // The hook of the other area needs the layer without a change.
        n.layer.pixels = l.pixels.clone_surface();
        n.own_matrix = None;
    } else if l.kind == LayerKind::Shape {
        match move_shape(l, m) {
            Some(s) => {
                n.layer.shape = s;
                (n.layer.offset_x, n.layer.offset_y) = (0, 0);
                if l.has_pixels {
                    // The style and the pixel copy use the same offset, so keep it at zero.
                    let mut image = Surface::blank((job.canvas.x1 - job.canvas.x0) as u32, (job.canvas.y1 - job.canvas.y0) as u32);
                    paste(&mut image, &surface(&l.pixels, &place)?);
                    n.layer.pixels = image;
                }
            }
            None => {
                if let Some(a) = connect::affine(m) {
                    // The style has no angle, but a vector shape can have each angle. Its edges stay sharp.
                    let mut shape = simple::of_layer(l);
                    shape.transform(a)?;
                    let size = |a: i64, b: i64| (b - a).max(1) as u32;
                    let canvas = &job.canvas;
                    let (pixels, x, y) = shape.render(size(canvas.x0 as i64, canvas.x1 as i64), size(canvas.y0 as i64, canvas.y1 as i64))?;
                    (n.layer.pixels, n.layer.offset_x, n.layer.offset_y) = (pixels, x, y);
                    shape.offset = (x, y);
                    n.shape = Some(shape);
                } else {
                    // Only pixels can have a perspective.
                    let d = simple::draw(&l.shape, session.doc.w, session.doc.h);
                    put(&mut n, surface(&d.pixels, &Mat3::translate(d.x as f64, d.y as f64).then(&place))?);
                }
                n.layer.kind = LayerKind::Raster;
                n.layer.has_pixels = true;
            }
        }
    } else if l.has_pixels {
        let k = uniform_scale(m).filter(|k| (k - 1.0).abs() > 1e-9);
        let retype = match (&n.spec, k, n.own_matrix) {
            (Some(s), Some(k), None) if (6.0..=400.0).contains(&(s.size_px as f64 * k)) => Some((s.clone(), k)),
            _ => None,
        };
        let redrawn = retype.is_some();
        if let Some((mut s, k)) = retype {
            // Type has an exact form at each size. Draw it again and do not resample it.
            let p = m.apply(s.x as f64 + l.offset_x as f64, s.y as f64 + l.offset_y as f64);
            (s.x, s.y) = (p.0.round() as i32, p.1.round() as i32);
            s.size_px = (s.size_px as f64 * k) as f32;
            s.tracking = (s.tracking as f64 * k) as f32;
            let mut image = Surface::blank((job.canvas.x1 - job.canvas.x0) as u32, (job.canvas.y1 - job.canvas.y0) as u32);
            rasterize_type_layer(&mut image, &s);
            put(&mut n, Placed { image, x: 0, y: 0 });
            n.spec = Some(s);
        } else {
            put(&mut n, surface(&l.pixels, &place)?);
            if n.spec.is_some() && l.kind == LayerKind::Text && !m.is_affine() {
                // Type has no perspective, so it becomes a pixel layer.
                (n.spec, n.own_matrix, n.layer.kind) = (None, None, LayerKind::Raster);
            } else if n.spec.is_some() && (!moves_only || n.own_matrix.is_some()) {
                n.own_matrix = Some(n.own_matrix.unwrap_or_default().then(m));
            }
        }
        // A 32-bit document stores light, so its pixels need no conversion.
        let deep_options = Options { linear: job.options.linear && !matches!(session.doc.depth, BitDepth::F16 | BitDepth::F32), ..job.options };
        // Type that was drawn again has a new size, so its old buffers are not valid.
        // The deep area stores no float pixels for a layer that has only 8-bit values. An
        // interpolation makes values between them, so it needs the float pixels of such a layer
        // too. An exact copy makes no new values.
        let stored = session.v5.deep.layers.get(&l.id);
        if !redrawn && (stored.is_some() || !is_exact(&place)) {
            // The resolved buffer has the changes that an 8-bit command made.
            if let Some(d) = deep::resolve(session, l.id).or_else(|| stored.cloned()) {
                n.deep = Some(transform_deep(&d, &place, &job.window, &deep_options)?.image);
            }
        }
        if let Some(v) = session.hdr_buffers.get(&l.id).filter(|_| !redrawn) {
            if v.len() >= l.pixels.w as usize * l.pixels.h as usize * 4 {
                let d = DeepBuffer { w: l.pixels.w, h: l.pixels.h, rgba: Arc::new(v.clone()) };
                let out = transform_deep(&d, &place, &job.window, &Options { linear: false, ..job.options })?.image;
                n.hdr = Some(Arc::unwrap_or_clone(out.rgba));
            }
        }
    }
    if let FillSpec::LinearGradient { start, end, angle_deg } = l.fill {
        if turns(m) {
            n.layer.fill = FillSpec::LinearGradient { start, end, angle_deg: turn_angle(angle_deg as f64, m).round() as i32 % 360 };
        }
    }
    let mask = |k: &Mask8, on: bool| {
        if on { transform_mask(k, m, &job.canvas, border_value(k), &job.options) } else { Ok(k.clone_mask()) }
    };
    if l.has_mask {
        n.layer.mask = mask(&l.mask, job.mask)?;
    }
    if let Some(v) = &n.vector_mask {
        // The vector area draws a mask with a path again.
        n.vector_mask = Some(mask(v, job.vector_mask && !session.v5.vector.masks.contains_key(&l.id))?);
    }
    let k = m.mean_scale_at(l.offset_x as f64 + l.pixels.w as f64 / 2.0, l.offset_y as f64 + l.pixels.h as f64 / 2.0);
    if job.scale_styles && (k - 1.0).abs() > 1e-6 && k.is_finite() {
        scale_effects(&mut n.layer, k);
        n.style = n.style.map(|s| scale_style(&s, k as f32));
    }
    Ok(n)
}

/// Writes the new data of one layer into the session.
pub(super) fn store_layer(session: &mut StudioSession, index: usize, n: NewLayer) -> Result<(), String> {
    let id = n.layer.id;
    fn put<T>(map: &mut HashMap<u32, T>, id: u32, v: Option<T>) {
        match v {
            Some(v) => map.insert(id, v),
            None => map.remove(&id),
        };
    }
    put(&mut session.type_specs, id, n.spec);
    put(&mut session.v5.deep.layers, id, None);
    put(&mut session.hdr_buffers, id, n.hdr);
    put(&mut session.v5.compositor.styles, id, n.style);
    put(&mut session.v5.compositor.fills, id, n.fill);
    put(&mut session.vector_masks, id, n.vector_mask);
    let (x, y, w, h) = (n.layer.offset_x, n.layer.offset_y, n.layer.pixels.w, n.layer.pixels.h);
    put(&mut session.v5.transform.layer_matrices, id, n.own_matrix.map(|matrix| super::OwnMatrix { matrix, x, y, w, h }));
    if let Some(l) = session.doc.layers.get_mut(index) {
        *l = n.layer;
    }
    n.deep.map_or(Ok(()), |d| deep::store(session, id, d))
}

/// Changes the canvas and moves all data of the document: layers, masks, vector masks, type,
/// smart objects, layer styles, selection, channels, paths, guides, slices and timeline offsets.
/// The function adds one undo step with `label`.
pub fn change_document(session: &mut StudioSession, label: &str, c: &DocumentChange) -> Result<(), String> {
    check_size(c.w, c.h)?;
    connect::prepare(session)?;
    let m = &c.matrix;
    if !m.is_finite() || m.inverse().is_none() {
        return Err("The transform makes the image flat".into());
    }
    let canvas = Window::canvas(c.w, c.h);
    let window = if c.keep_outside { Window::around(c.w, c.h) } else { canvas };
    // Check the memory first. An allocation that is too large would stop the program.
    let bytes: f64 = session
        .doc
        .layers
        .iter()
        .filter(|l| l.has_pixels)
        .map(|l| {
            let k = m.mean_scale_at(session.doc.w as f64 / 2.0, session.doc.h as f64 / 2.0).powi(2);
            let high = session.v5.deep.layers.contains_key(&l.id) || deep::depth_of(session) != BitDepth::U8;
            let depth = if high { 20.0 } else { 4.0 };
            (l.pixels.w as f64 * l.pixels.h as f64 * k * depth).min(16384.0 * 16384.0 * depth)
        })
        .sum();
    if bytes > MAX_BYTES as f64 {
        return Err(format!("The result needs {:.1} GB for its layers. The limit is {} GB", bytes / 1e9, MAX_BYTES >> 30));
    }
    let job = LayerJob { matrix: m, window, canvas, options: c.options, scale_styles: c.scale_styles, mask: true, vector_mask: true };
    let mut layers = session.doc.layers.iter().map(|l| change_layer(session, l, &job)).collect::<Result<Vec<_>, _>>()?;
    let shapes: Vec<(u32, ShapeLayer)> = layers.iter_mut().filter_map(|n| Some((n.layer.id, n.shape.take()?))).collect();
    let mask = |s: &Mask8| transform_mask(s, m, &canvas, 0, &c.options);
    let selection = if session.doc.has_selection { Some(mask(&session.doc.selection)?) } else { None };
    let channels = session.alpha_channels.iter().map(|a| mask(&a.mask)).collect::<Result<Vec<_>, _>>()?;
    let same = |s: &Mask8| (s.w, s.h) == (session.doc.w, session.doc.h);
    let last = match &session.v5.select.last {
        Some(s) if same(s) => Some(Arc::new(mask(s)?)),
        _ => None,
    };
    let snapshot = transform_surface(&session.art_history_snap, m, &canvas, &c.options)?;
    let mut history = Surface::blank(c.w, c.h);
    paste(&mut history, &snapshot);

    session.push_history(label);
    for (i, n) in layers.into_iter().enumerate() {
        store_layer(session, i, n)?;
    }
    (session.doc.w, session.doc.h) = (c.w, c.h);
    if let Some(s) = selection {
        session.doc.has_selection = s.data.iter().any(|v| *v > 0);
        session.doc.selection = if session.doc.has_selection { s } else { Mask8::new(1, 1, 0) };
    }
    for (a, n) in session.alpha_channels.iter_mut().zip(channels) {
        a.mask = n;
    }
    session.art_history_snap = history;
    // The last selection, for the command Reselect. The regions of Quick Selection are not valid.
    (session.v5.select.last, session.v5.select.quick, session.v5.select.stroke) = (last, None, None);
    session.web_slices.retain_mut(|s| {
        let b = bounds(&rect_quad(s.x as f64, s.y as f64, s.x as f64 + s.w as f64, s.y as f64 + s.h as f64).map(|p| m.apply(p.0, p.1)));
        let (x0, y0) = (b.0.round().clamp(0.0, c.w as f64) as u32, b.1.round().clamp(0.0, c.h as f64) as u32);
        let (x1, y1) = (b.2.round().clamp(0.0, c.w as f64) as u32, b.3.round().clamp(0.0, c.h as f64) as u32);
        (s.x, s.y, s.w, s.h) = (x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0));
        s.w > 0 && s.h > 0
    });
    let down = m.apply_vector(0.0, 1.0).1;
    if m.is_affine() && down != 0.0 {
        for f in &mut session.timeline.frames {
            f.offset_y = (f.offset_y as f64 * down).round().clamp(-1e6, 1e6) as i32;
        }
    }
    for hook in DOCUMENT_HOOKS {
        hook(session, c)?;
    }
    session.v5.vector.shapes.extend(shapes.into_iter().map(|(id, s)| (id, Arc::new(s))));
    session.dirty = true;
    Ok(())
}

/// Copies an image to its position. Pixels outside of the target are not copied.
pub(super) fn paste(target: &mut Surface, p: &Placed<Surface>) {
    let (tw, w) = (target.w as i64, p.image.w as i64);
    let (x0, x1) = ((p.x as i64).max(0), (p.x as i64 + w).min(tw));
    if x0 >= x1 {
        return;
    }
    for y in 0..p.image.h as i64 {
        let ty = y + p.y as i64;
        if ty < 0 || ty >= target.h as i64 {
            continue;
        }
        let s = ((y * w + x0 - p.x as i64) * 4) as usize;
        let t = ((ty * tw + x0) * 4) as usize;
        let n = ((x1 - x0) * 4) as usize;
        target.data[t..t + n].copy_from_slice(&p.image.data[s..s + n]);
    }
}

/// The matrix that resizes a document from `old` to `new`.
pub fn resize_matrix(old: (u32, u32), new: (u32, u32)) -> Mat3 {
    Mat3::scale(new.0 as f64 / old.0.max(1) as f64, new.1 as f64 / old.1.max(1) as f64)
}

/// The matrix and the canvas size for a turn of the document. With `grow` the canvas contains
/// all corners, without it the canvas keeps its size.
pub fn turn_matrix(w: u32, h: u32, deg: f64, grow: bool) -> (Mat3, u32, u32) {
    let (fw, fh) = (w as f64, h as f64);
    let r = Mat3::rotate_deg(deg).about(fw / 2.0, fh / 2.0);
    if !grow {
        return (r, w, h);
    }
    let b = bounds(&r.apply_quad(&rect_quad(0.0, 0.0, fw, fh)));
    let (nw, nh) = ((b.2 - b.0 - 1e-6).ceil().max(1.0), (b.3 - b.1 - 1e-6).ceil().max(1.0));
    let m = Mat3::rotate_deg(deg);
    let c = m.apply(fw / 2.0, fh / 2.0);
    (m.then(&Mat3::translate(nw / 2.0 - c.0, nh / 2.0 - c.1)), nw as u32, nh as u32)
}

/// The name of the method that a matrix uses. A move and a quarter turn copy the pixels.
pub fn method_name(o: &Options, m: &Mat3) -> &'static str {
    if is_exact(m) { "copy" } else { o.method.resolve(m.mean_scale_at(0.0, 0.0)).name() }
}
