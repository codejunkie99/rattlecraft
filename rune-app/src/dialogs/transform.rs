//! Free Transform. The controls are in the options bar, the handles are on the picture.
//!
//! The dialog keeps a copy of the layers that it changes. Each preview is calculated from this copy, so previews do not
//! add up, and only these layers are copied and not the complete document. The preview changes 8-bit pixels only.
//!
//! The main button runs the command of the engine, which makes one undo step. So type, shapes and smart objects stay
//! editable, and a document with 16 or 32 bits keeps its exact values.
//!
//! The place of the content is a quad (scale, rotate, skew, distort, perspective) and, for a warp, a Bezier patch with
//! 4 x 4 points inside this quad.

use std::time::Duration;

use rune::time::Instant;

use rattlecraft_engine::color_modes::SmartObjectData;
use rattlecraft_engine::doc::{Layer, LayerKind};
use rattlecraft_engine::raster::{Mask8, Surface};
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::deep::DeepBuffer;
use rattlecraft_engine::studio5::vector::is_shape_layer;
use rattlecraft_engine::text_engine::TypeLayerSpec;
use rayon::prelude::*;
use rune::{El, Key, KeyEvent, Mods, Shape, el};
use serde_json::{Value, json};

use super::{Dialog, Place};
use crate::app::AppState;
use crate::geometry::{Rect, ViewXform, distance};
use crate::layers;
use crate::tools::{StageInput, Tool, command, handles, move_};
use crate::ui::{Bar, Edit, Look, Num, Ui, icons};

type P = [f32; 2];
type Quad = [P; 4];
type Patch = [P; 16];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Scale,
    Rotate,
    Skew,
    Distort,
    Perspective,
    Warp,
}

const MODES: [(Mode, &str); 6] = [
    (Mode::Scale, "Scale"),
    (Mode::Rotate, "Rotate"),
    (Mode::Skew, "Skew"),
    (Mode::Distort, "Distort"),
    (Mode::Perspective, "Perspective"),
    (Mode::Warp, "Warp"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Nearest,
    Bilinear,
    Bicubic,
}

/// The method, its label, and its name in the engine.
const METHODS: [(Method, &str, &str); 3] =
    [(Method::Bicubic, "Bicubic", "bicubic"), (Method::Bilinear, "Bilinear", "bilinear"), (Method::Nearest, "Nearest neighbor", "nearest")];

/// What a drag on the stage changes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Handle(usize),
    Move,
    Rotate,
    Pivot,
    /// One point of the warp patch.
    Point(usize),
    /// A place inside the warp patch.
    Surface([f32; 2]),
}

#[derive(Clone, Copy)]
struct Shape4 {
    quad: Quad,
    pivot: P,
    patch: Option<Patch>,
}

/// The state before the transform.
struct Saved {
    layers: Vec<Layer>,
    types: Vec<(u32, TypeLayerSpec)>,
    smart: Vec<(u32, SmartObjectData)>,
    /// The exact pixels of a document with 16 or 32 bits. The preview uses the 8-bit pixels without them.
    deep: Vec<(u32, DeepBuffer)>,
    /// The selection, if the dialog changes the selection and not the layer.
    selection: Option<Mask8>,
    /// The layer that the person transforms. The other layers are in this group.
    top: u32,
    /// Only the selected pixels of one layer change.
    part: bool,
    dirty: bool,
}

pub struct FreeTransform {
    saved: Saved,
    src: Rect,
    now: Shape4,
    pub mode: Mode,
    link: bool,
    method: usize,
    grab: Option<(Grab, Shape4)>,
    targets: [Vec<f32>; 2],
    lines: Vec<[P; 2]>,
    cost: Duration,
    last: Option<Instant>,
}

/// Width and height as factors, rotation and horizontal skew in degrees. A negative width is a mirrored picture.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Parts {
    w: f32,
    h: f32,
    angle: f32,
    skew: f32,
}

pub fn open(st: &mut AppState) {
    let Some(l) = st.active_layer() else { return st.error("The document has no layer.") };
    if l.flags.locked_all || l.flags.locked_position {
        return st.error("The position of the layer is locked. Unlock the layer to transform it.");
    }
    let id = l.id;
    let s = st.session();
    let ids = layers::family(&s.doc, id);
    // With a selection, the selected pixels change. Type, shapes and smart objects have no single pixels.
    let part = s.doc.has_selection && l.kind == LayerKind::Raster && l.has_pixels && !is_shape_layer(s, id);
    let src = if part { selected_bounds(l, &s.doc.selection) } else { layers::bounds(&s.doc, id) };
    let Some(src) = src.filter(|r| r.w >= 1.0 && r.h >= 1.0) else {
        return st.error(if part {
            "The selected area of the layer has no pixels."
        } else {
            "The layer is empty, so there is nothing to transform."
        });
    };
    let saved = Saved {
        layers: s.doc.layers.iter().filter(|l| ids.contains(&l.id)).cloned().collect(),
        types: ids.iter().filter_map(|i| Some((*i, s.type_specs.get(i)?.clone()))).collect(),
        smart: ids.iter().filter_map(|i| Some((*i, s.smart_objects.get(i)?.clone()))).collect(),
        deep: ids.iter().filter_map(|i| Some((*i, s.v5.deep.layers.get(i)?.clone()))).collect(),
        selection: None,
        top: id,
        part,
        dirty: s.dirty,
    };
    let targets = move_::snap_targets(st, &ids);
    st.open_dialog(FreeTransform::new(saved, src, targets));
}

/// The same handles for the border of the selection. The pixels do not change.
pub fn open_selection(st: &mut AppState) {
    let s = st.session();
    let Some(src) = Some(&s.doc).filter(|d| d.has_selection).and_then(|d| mask_bounds(&d.selection)) else {
        return st.error("Nothing is selected. Make a selection first.");
    };
    let saved = Saved {
        layers: Vec::new(),
        types: Vec::new(),
        smart: Vec::new(),
        deep: Vec::new(),
        selection: Some(s.doc.selection.clone_mask()),
        top: 0,
        part: false,
        dirty: s.dirty,
    };
    let targets = move_::snap_targets(st, &[]);
    st.open_dialog(FreeTransform::new(saved, src, targets));
}

/// The value of the selection at a pixel of a layer.
fn selected_at(l: &Layer, selection: &Mask8, x: usize, y: usize) -> u8 {
    let (x, y) = (x as i64 + l.offset_x as i64, y as i64 + l.offset_y as i64);
    if x >= 0 && y >= 0 && x < selection.w as i64 && y < selection.h as i64 { selection.get(x as u32, y as u32) } else { 0 }
}

/// The box around the visible pixels of a layer that the selection contains.
pub fn selected_bounds(l: &Layer, selection: &Mask8) -> Option<Rect> {
    let w = l.pixels.w.max(1) as usize;
    let mut m = Mask8::new(l.pixels.w, l.pixels.h, 0);
    m.data.par_chunks_mut(w).zip(l.pixels.data.par_chunks(w * 4)).enumerate().for_each(|(y, (row, px))| {
        for (x, (v, p)) in row.iter_mut().zip(px.chunks_exact(4)).enumerate() {
            *v = (p[3] > 0 && selected_at(l, selection, x, y) > 0) as u8;
        }
    });
    mask_bounds(&m).map(|r| Rect::new(r.x + l.offset_x as f32, r.y + l.offset_y as f32, r.w, r.h))
}

/// The pixels of a layer inside of the selection, or outside of it.
pub fn part_of(l: &Layer, selection: &Mask8, inside: bool) -> Surface {
    let mut out = l.pixels.clone_surface();
    let w = out.w.max(1) as usize;
    out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            let v = selected_at(l, selection, x, y) as u32;
            p[3] = ((p[3] as u32 * if inside { v } else { 255 - v } + 127) / 255) as u8;
        }
    });
    out
}

/// Draws a picture over another one, with its first pixel at `(x, y)`.
pub fn over(below: &mut Surface, top: &Surface, x: i32, y: i32) {
    let (bw, tw) = (below.w as i64, top.w as i64);
    let (x, y) = (x as i64, y as i64);
    let (from, to) = (x.max(0), (x + tw).min(bw));
    if from >= to {
        return;
    }
    below.data.par_chunks_mut(bw as usize * 4).enumerate().for_each(|(row, line)| {
        let ty = row as i64 - y;
        if ty < 0 || ty >= top.h as i64 {
            return;
        }
        let at = |x: i64, w: i64, y: i64| ((y * w + x) * 4) as usize;
        let source = &top.data[at(from - x, tw, ty)..at(to - x, tw, ty)];
        for (b, t) in line[from as usize * 4..to as usize * 4].chunks_exact_mut(4).zip(source.chunks_exact(4)).filter(|(_, t)| t[3] > 0) {
            if b[3] == 0 || t[3] == 255 {
                b.copy_from_slice(t);
                continue;
            }
            let a = t[3] as f32 / 255.0;
            let k = b[3] as f32 / 255.0 * (1.0 - a);
            for c in 0..3 {
                b[c] = ((t[c] as f32 * a + b[c] as f32 * k) / (a + k)).round() as u8;
            }
            b[3] = ((a + k) * 255.0).round() as u8;
        }
    });
}

fn mask_bounds(m: &Mask8) -> Option<Rect> {
    let w = m.w.max(1) as usize;
    let (mut x0, mut x1, mut y0, mut y1) = (usize::MAX, 0, usize::MAX, 0);
    for (y, row) in m.data.chunks_exact(w).enumerate() {
        if let Some(first) = row.iter().position(|v| *v > 0) {
            let last = row.iter().rposition(|v| *v > 0).unwrap_or(first);
            (x0, x1, y0, y1) = (x0.min(first), x1.max(last + 1), y0.min(y), y + 1);
        }
    }
    (x1 > x0 && x0 != usize::MAX).then(|| Rect::new(x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32))
}

// ---- Points ----

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1]]
}

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: P, b: P) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn along(a: P, k: f32) -> P {
    [a[0] * k, a[1] * k]
}

fn unit(a: P) -> P {
    let len = a[0].hypot(a[1]);
    if len > 1e-6 { along(a, 1.0 / len) } else { [0.0, 0.0] }
}

/// A linear map around a fixed point.
fn around(p: P, center: P, m: [f32; 4]) -> P {
    let d = sub(p, center);
    [center[0] + m[0] * d[0] + m[1] * d[1], center[1] + m[2] * d[0] + m[3] * d[1]]
}

/// A projective map: three rows of three numbers.
#[derive(Clone, Copy, Debug)]
struct M3([f64; 9]);

impl M3 {
    /// Maps a rectangle to a quad (Heckbert). None if the quad has no area.
    fn rect_to_quad(r: Rect, q: &Quad) -> Option<M3> {
        let p = q.map(|p| [p[0] as f64, p[1] as f64]);
        let s = [p[0][0] - p[1][0] + p[2][0] - p[3][0], p[0][1] - p[1][1] + p[2][1] - p[3][1]];
        let (d1, d2) = ([p[1][0] - p[2][0], p[1][1] - p[2][1]], [p[3][0] - p[2][0], p[3][1] - p[2][1]]);
        let det = d1[0] * d2[1] - d2[0] * d1[1];
        if det.abs() < 1e-9 {
            return None;
        }
        let (g, h) = ((s[0] * d2[1] - d2[0] * s[1]) / det, (d1[0] * s[1] - s[0] * d1[1]) / det);
        let unit = M3([
            p[1][0] - p[0][0] + g * p[1][0],
            p[3][0] - p[0][0] + h * p[3][0],
            p[0][0],
            p[1][1] - p[0][1] + g * p[1][1],
            p[3][1] - p[0][1] + h * p[3][1],
            p[0][1],
            g,
            h,
            1.0,
        ]);
        let (w, h) = (r.w.max(1e-3) as f64, r.h.max(1e-3) as f64);
        Some(unit.after(&M3([1.0 / w, 0.0, -r.x as f64 / w, 0.0, 1.0 / h, -r.y as f64 / h, 0.0, 0.0, 1.0])))
    }

    /// This map after another one.
    fn after(&self, o: &M3) -> M3 {
        let mut m = [0.0; 9];
        for (i, v) in m.iter_mut().enumerate() {
            *v = (0..3).map(|k| self.0[i / 3 * 3 + k] * o.0[k * 3 + i % 3]).sum();
        }
        M3(m)
    }

    fn inverse(&self) -> Option<M3> {
        let m = &self.0;
        let c = |a: usize, b: usize, c: usize, d: usize| m[a] * m[d] - m[b] * m[c];
        let adj = [
            c(4, 5, 7, 8),
            -c(1, 2, 7, 8),
            c(1, 2, 4, 5),
            -c(3, 5, 6, 8),
            c(0, 2, 6, 8),
            -c(0, 2, 3, 5),
            c(3, 4, 6, 7),
            -c(0, 1, 6, 7),
            c(0, 1, 3, 4),
        ];
        let det = m[0] * adj[0] + m[1] * adj[3] + m[2] * adj[6];
        (det.abs() > 1e-12).then(|| M3(adj.map(|v| v / det)))
    }

    /// None behind the horizon of the perspective.
    fn at(&self, p: [f64; 2]) -> Option<[f64; 2]> {
        let m = &self.0;
        let w = m[6] * p[0] + m[7] * p[1] + m[8];
        (w > 1e-9).then(|| [(m[0] * p[0] + m[1] * p[1] + m[2]) / w, (m[3] * p[0] + m[4] * p[1] + m[5]) / w])
    }

    fn point(&self, p: P) -> P {
        self.at([p[0] as f64, p[1] as f64]).map_or(p, |q| [q[0] as f32, q[1] as f32])
    }
}

// ---- Warp patch ----

fn bernstein(t: f32) -> [f32; 4] {
    let u = 1.0 - t;
    [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t]
}

fn patch_point(c: &Patch, u: f32, v: f32) -> P {
    let (bu, bv) = (bernstein(u), bernstein(v));
    let mut p = [0.0; 2];
    for (i, q) in c.iter().enumerate() {
        let k = bu[i % 4] * bv[i / 4];
        p = add(p, along(*q, k));
    }
    p
}

/// A patch that has the same form as the quad.
fn flat_patch(src: Rect, quad: &Quad) -> Patch {
    let m = M3::rect_to_quad(src, quad);
    std::array::from_fn(|i| {
        let p = [src.x + src.w * (i % 4) as f32 / 3.0, src.y + src.h * (i / 4) as f32 / 3.0];
        m.map_or(p, |m| m.point(p))
    })
}

/// The number of cells on each side of the patch when it is drawn.
const CELLS: usize = 32;

/// For each pixel of an area of the document: the position in the document before the transform.
enum Inverse {
    Matrix(M3),
    Field { area: [i32; 4], at: Vec<P> },
}

impl Inverse {
    fn new(src: Rect, shape: &Shape4, area: [i32; 4]) -> Option<Self> {
        let Some(patch) = &shape.patch else { return Some(Inverse::Matrix(M3::rect_to_quad(src, &shape.quad)?.inverse()?)) };
        let [x0, y0, w, h] = area;
        let mut at = vec![[f32::NAN; 2]; w.max(0) as usize * h.max(0) as usize];
        let grid: Vec<(P, P)> = (0..(CELLS + 1) * (CELLS + 1))
            .map(|i| {
                let (u, v) = ((i % (CELLS + 1)) as f32 / CELLS as f32, (i / (CELLS + 1)) as f32 / CELLS as f32);
                (patch_point(patch, u, v), [src.x + src.w * u, src.y + src.h * v])
            })
            .collect();
        for i in 0..CELLS * CELLS {
            let a = i / CELLS * (CELLS + 1) + i % CELLS;
            let corners = [grid[a], grid[a + 1], grid[a + CELLS + 2], grid[a + CELLS + 1]];
            for t in [[0, 1, 2], [0, 2, 3]] {
                triangle(&mut at, [x0, y0, w, h], t.map(|k| corners[k]));
            }
        }
        Some(Inverse::Field { area, at })
    }

    /// The position before the transform of the center of a pixel.
    fn at(&self, x: i32, y: i32) -> Option<P> {
        match self {
            Inverse::Matrix(m) => m.at([x as f64 + 0.5, y as f64 + 0.5]).map(|p| [p[0] as f32, p[1] as f32]),
            Inverse::Field { area, at } => {
                let (i, k) = (x - area[0], y - area[1]);
                if i < 0 || k < 0 || i >= area[2] || k >= area[3] {
                    return None;
                }
                Some(at[k as usize * area[2] as usize + i as usize]).filter(|p| !p[0].is_nan())
            }
        }
    }
}

/// Writes the old position of each pixel in a triangle.
fn triangle(at: &mut [P], [x0, y0, w, h]: [i32; 4], t: [(P, P); 3]) {
    let [a, b, c] = t.map(|v| v.0);
    let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    if area.abs() < 1e-6 || !area.is_finite() {
        return;
    }
    let low = |k: usize| a[k].min(b[k]).min(c[k]).floor() as i32;
    let high = |k: usize| a[k].max(b[k]).max(c[k]).ceil() as i32;
    for y in low(1).max(y0)..=high(1).min(y0 + h - 1) {
        for x in low(0).max(x0)..=high(0).min(x0 + w - 1) {
            let p = [x as f32 + 0.5, y as f32 + 0.5];
            let k1 = ((p[0] - a[0]) * (c[1] - a[1]) - (p[1] - a[1]) * (c[0] - a[0])) / area;
            let k2 = ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) / area;
            let k0 = 1.0 - k1 - k2;
            // A small tolerance closes the gaps between two triangles.
            if k0 >= -1e-3 && k1 >= -1e-3 && k2 >= -1e-3 {
                let s = |i: usize| k0 * t[0].1[i] + k1 * t[1].1[i] + k2 * t[2].1[i];
                at[(y - y0) as usize * w as usize + (x - x0) as usize] = [s(0), s(1)];
            }
        }
    }
}

// ---- Pixels ----

/// The four or sixteen neighbors of a position and their weights on one axis.
fn taps(v: f32, method: Method) -> ([i32; 4], [f32; 4]) {
    let c = v - 0.5;
    let i = c.floor();
    let t = c - i;
    let i = i as i32;
    match method {
        Method::Nearest => ([v.floor() as i32, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]),
        Method::Bilinear => ([i, i + 1, 0, 0], [1.0 - t, t, 0.0, 0.0]),
        // Catmull-Rom.
        Method::Bicubic => (
            [i - 1, i, i + 1, i + 2],
            [((-0.5 * t + 1.0) * t - 0.5) * t, (1.5 * t - 2.5) * t * t + 1.0, ((-1.5 * t + 2.0) * t + 0.5) * t, (0.5 * t - 0.5) * t * t],
        ),
    }
}

/// The color at a position in a surface. Outside, the surface is transparent. Transparent pixels add no color.
fn sample(s: &Surface, p: P, method: Method) -> [u8; 4] {
    let ((xs, wx), (ys, wy)) = (taps(p[0], method), taps(p[1], method));
    let mut sum = [0.0f32; 4];
    for (y, ky) in ys.iter().zip(wy).filter(|(y, k)| *k != 0.0 && **y >= 0 && **y < s.h as i32) {
        for (x, kx) in xs.iter().zip(wx).filter(|(x, k)| *k != 0.0 && **x >= 0 && **x < s.w as i32) {
            let i = (*y as usize * s.w as usize + *x as usize) * 4;
            let c = &s.data[i..i + 4];
            let a = c[3] as f32 * kx * ky;
            for k in 0..3 {
                sum[k] += c[k] as f32 * a;
            }
            sum[3] += a;
        }
    }
    if sum[3] < 0.5 {
        return [0; 4];
    }
    let v = |k: usize| (sum[k] / sum[3]).round().clamp(0.0, 255.0) as u8;
    [v(0), v(1), v(2), sum[3].round().clamp(0.0, 255.0) as u8]
}

/// The mean of squares of `k` x `k` pixels, so that a much smaller picture has no broken lines.
fn shrink(s: &Surface, k: u32) -> Surface {
    let (w, h) = (s.w.div_ceil(k).max(1), s.h.div_ceil(k).max(1));
    let mut out = Surface::blank(w, h);
    out.data.par_chunks_exact_mut(w as usize * 4).enumerate().for_each(|(y, row)| {
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            let mut sum = [0u64; 4];
            for sy in (y as u32 * k)..((y as u32 + 1) * k).min(s.h) {
                for sx in (x as u32 * k)..((x as u32 + 1) * k).min(s.w) {
                    let i = (sy as usize * s.w as usize + sx as usize) * 4;
                    let a = s.data[i + 3] as u64;
                    for c in 0..3 {
                        sum[c] += s.data[i + c] as u64 * a;
                    }
                    sum[3] += a;
                }
            }
            if sum[3] > 0 {
                for c in 0..3 {
                    p[c] = ((sum[c] + sum[3] / 2) / sum[3]) as u8;
                }
                p[3] = ((sum[3] + (k * k) as u64 / 2) / (k * k) as u64).min(255) as u8;
            }
        }
    });
    out
}

/// Draws a surface with the offset `from` into a new surface that covers `area` (x, y, width, height).
fn warp_surface(s: &Surface, from: [i32; 2], inv: &Inverse, area: [i32; 4], scale: f32, method: Method) -> Surface {
    let k = if method == Method::Nearest || scale >= 0.5 { 1 } else { ((1.0 / scale.max(1e-3)) as u32).clamp(1, 64) };
    let small = (k > 1).then(|| shrink(s, k));
    let s = small.as_ref().unwrap_or(s);
    let mut out = Surface::blank(area[2].max(1) as u32, area[3].max(1) as u32);
    let w = out.w as usize;
    out.data.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, row)| {
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            if let Some(q) = inv.at(area[0] + x as i32, area[1] + y as i32) {
                let q = [(q[0] - from[0] as f32) / k as f32, (q[1] - from[1] as f32) / k as f32];
                p.copy_from_slice(&sample(s, q, method));
            }
        }
    });
    out
}

/// A mask has the size of the document. `outside` is the value where the old mask has no pixel.
fn warp_mask(m: &Mask8, inv: &Inverse, outside: u8) -> Mask8 {
    let mut out = Mask8::new(m.w, m.h, outside);
    let (w, h) = (m.w as i32, m.h as i32);
    let get = |x: i32, y: i32| if x >= 0 && y >= 0 && x < w && y < h { m.data[y as usize * w as usize + x as usize] as f32 } else { outside as f32 };
    out.data.par_chunks_exact_mut(w.max(1) as usize).enumerate().for_each(|(y, row)| {
        for (x, v) in row.iter_mut().enumerate() {
            let Some(p) = inv.at(x as i32, y as i32) else { continue };
            let ((xs, wx), (ys, wy)) = (taps(p[0], Method::Bilinear), taps(p[1], Method::Bilinear));
            let line = |k: usize| get(xs[0], ys[k]) * wx[0] + get(xs[1], ys[k]) * wx[1];
            *v = (line(0) * wy[0] + line(1) * wy[1]).round().clamp(0.0, 255.0) as u8;
        }
    });
    out
}

// ---- The transform ----

impl FreeTransform {
    fn new(saved: Saved, src: Rect, targets: [Vec<f32>; 2]) -> Self {
        let now = Shape4 { quad: src.corners(), pivot: src.center(), patch: None };
        Self { saved, src, now, mode: Mode::Scale, link: true, method: 0, grab: None, targets, lines: Vec::new(), cost: Duration::ZERO, last: None }
    }

    fn unchanged(&self) -> bool {
        let same = |a: &[P], b: &[P]| a.iter().zip(b).all(|(p, q)| distance(*p, *q) < 1e-3);
        same(&self.now.quad, &self.src.corners()) && self.now.patch.is_none_or(|p| same(&p, &flat_patch(self.src, &self.src.corners())))
    }

    fn parts(&self) -> Parts {
        let q = &self.now.quad;
        let u = along(sub(q[1], q[0]), 1.0 / self.src.w);
        let v = along(sub(q[3], q[0]), 1.0 / self.src.h);
        // A mirrored picture has a negative width or a negative height. The smaller rotation decides which one.
        let mirrored = u[0] * v[1] - u[1] * v[0] < 0.0 && u[0] < 0.0;
        let x = if mirrored { along(u, -1.0) } else { u };
        let angle = x[1].atan2(x[0]);
        let (sin, cos) = angle.sin_cos();
        let (vx, vy) = (v[0] * cos + v[1] * sin, v[1] * cos - v[0] * sin);
        let len = u[0].hypot(u[1]);
        let skew = if vy.abs() < 1e-6 { 0.0 } else { (vx / vy).atan() };
        Parts { w: if mirrored { -len } else { len }, h: vy, angle: angle.to_degrees(), skew: skew.to_degrees() }
    }

    /// Changes size, rotation and skew around the pivot. A perspective or a warp keeps its form.
    fn set_parts(&mut self, change: impl FnOnce(&mut Parts)) {
        let old = self.parts();
        let mut new = old;
        change(&mut new);
        let keep = |v: f32| if v.abs() < 1e-3 { 1e-3f32.copysign(v) } else { v };
        (new.w, new.h, new.skew) = (keep(new.w), keep(new.h), new.skew.clamp(-85.0, 85.0));
        let linear = |p: Parts| {
            let (sin, cos) = p.angle.to_radians().sin_cos();
            let k = p.h * p.skew.to_radians().tan();
            [cos * p.w, cos * k - sin * p.h, sin * p.w, sin * k + cos * p.h]
        };
        let (a, b) = (linear(new), linear(Parts { w: keep(old.w), h: keep(old.h), ..old }));
        let det = b[0] * b[3] - b[1] * b[2];
        if det.abs() < 1e-9 {
            return;
        }
        let inv = [b[3] / det, -b[1] / det, -b[2] / det, b[0] / det];
        let m = [a[0] * inv[0] + a[1] * inv[2], a[0] * inv[1] + a[1] * inv[3], a[2] * inv[0] + a[3] * inv[2], a[2] * inv[1] + a[3] * inv[3]];
        let c = self.now.pivot;
        self.map_points(|p| around(p, c, m));
    }

    fn map_points(&mut self, f: impl Fn(P) -> P) {
        self.now.quad = self.now.quad.map(&f);
        self.now.patch = self.now.patch.map(|p| p.map(&f));
    }

    fn move_by(&mut self, d: P) {
        self.map_points(|p| add(p, d));
        self.now.pivot = add(self.now.pivot, d);
    }

    pub fn flip(&mut self, horizontal: bool) {
        self.set_parts(|p| if horizontal { p.w = -p.w } else { p.h = -p.h });
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        if mode == Mode::Warp && self.now.patch.is_none() {
            self.now.patch = Some(flat_patch(self.src, &self.now.quad));
        }
    }

    /// The mode for a handle with the keys that are down. Cmd or Ctrl distorts. With Shift too, a side skews. With Shift and
    /// Alt too, a corner gives a perspective.
    fn mode_of(&self, handle: usize, k: Mods) -> Mode {
        match (command(k), k.shift, k.alt) {
            (true, true, _) if handle % 2 == 1 => Mode::Skew,
            (true, true, true) => Mode::Perspective,
            (true, ..) => Mode::Distort,
            _ => self.mode,
        }
    }

    /// The new quad for a drag of one handle. When it scales, Shift changes the option for the proportions, and Alt keeps
    /// the center in place.
    fn drag_handle(&self, from: &Shape4, i: usize, start: P, to: P, k: Mods) -> Shape4 {
        let mode = self.mode_of(i, k);
        let d = sub(to, start);
        let mut q = from.quad;
        let side = |i: usize| [i / 2, (i / 2 + 1) % 4];
        match mode {
            Mode::Scale | Mode::Rotate | Mode::Warp => {
                let r = self.src;
                let Some((m, back)) = M3::rect_to_quad(r, &q).and_then(|m| Some((m, m.inverse()?))) else { return *from };
                let grip = handles::frame_handles(&r.corners())[i];
                let to = add(grip, sub(back.point(to), back.point(start)));
                let link = self.link != k.shift;
                let [mut x0, mut y0, mut x1, mut y1] = handles::drag_sides(r, i, to, link.then(|| r.w / r.h.max(1e-3)));
                if k.alt {
                    let (a, b) = (x0 - r.x - (x1 - r.right()), y0 - r.y - (y1 - r.bottom()));
                    (x0, x1, y0, y1) = (r.x + a, r.right() - a, r.y + b, r.bottom() - b);
                }
                let far = |a: f32, b: f32| if (b - a).abs() < 0.5 { a + 0.5f32.copysign(b - a) } else { b };
                let (x1, y1) = (far(x0, x1), far(y0, y1));
                let new = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(|p| m.point(p));
                let p = back.point(from.pivot);
                let p = [x0 + (p[0] - r.x) / r.w * (x1 - x0), y0 + (p[1] - r.y) / r.h * (y1 - y0)];
                return self.follow(from, new, m.point(p));
            }
            Mode::Distort => {
                let list: &[usize] = &if i % 2 == 0 { [i / 2, i / 2] } else { side(i) };
                q[list[0]] = add(q[list[0]], d);
                if list[1] != list[0] {
                    q[list[1]] = add(q[list[1]], d);
                }
            }
            _ if i % 2 == 1 => {
                let [a, b] = side(i);
                let dir = unit(sub(q[b], q[a]));
                let step = along(dir, dot(d, dir));
                (q[a], q[b]) = (add(q[a], step), add(q[b], step));
            }
            _ => {
                // The corner moves on one of its two sides. In perspective mode the other end of the side mirrors the move.
                let c = i / 2;
                let (x, y) = (unit(sub(q[1], q[0])), unit(sub(q[3], q[0])));
                let (dx, dy) = (dot(d, x), dot(d, y));
                let (step, other) = if dx.abs() >= dy.abs() { (along(x, dx), [1, 0, 3, 2][c]) } else { (along(y, dy), [3, 2, 1, 0][c]) };
                q[c] = add(q[c], step);
                if mode == Mode::Perspective {
                    q[other] = sub(q[other], step);
                }
            }
        }
        self.follow(from, q, from.pivot)
    }

    /// A warp patch moves together with its quad.
    fn follow(&self, from: &Shape4, quad: Quad, pivot: P) -> Shape4 {
        let map =
            M3::rect_to_quad(self.src, &from.quad).and_then(|m| m.inverse()).zip(M3::rect_to_quad(self.src, &quad)).map(|(back, m)| m.after(&back));
        Shape4 { quad, pivot, patch: from.patch.map(|p| map.map_or(p, |m| p.map(|c| m.point(c)))) }
    }

    fn grab_at(&self, e: &StageInput) -> Option<Grab> {
        let on_stage = self.now.quad.map(|p| e.xf.to_stage(p));
        let inside = contains(&self.now.quad, e.doc);
        if self.mode == Mode::Warp
            && let Some(patch) = &self.now.patch
        {
            let points: Vec<P> = patch.iter().map(|p| e.xf.to_stage(*p)).collect();
            if let Some(i) = handles::caught(&points, e.at) {
                return Some(Grab::Point(i));
            }
            let near = (0..=20 * 21 + 20).map(|i| [(i % 21) as f32 / 20.0, (i / 21) as f32 / 20.0]);
            let best = near.map(|uv| (distance(patch_point(patch, uv[0], uv[1]), e.doc), uv)).min_by(|a, b| a.0.total_cmp(&b.0))?;
            let reach = (self.src.w.max(self.src.h) / 12.0).max(handles::CATCH / e.xf.zoom);
            return (best.0 <= reach).then_some(Grab::Surface(best.1));
        }
        if distance(e.xf.to_stage(self.now.pivot), e.at) <= handles::CATCH * 0.8 {
            return Some(Grab::Pivot);
        }
        if let Some(i) = handles::caught(&handles::frame_handles(&on_stage), e.at).filter(|_| self.mode != Mode::Rotate) {
            return Some(Grab::Handle(i));
        }
        Some(if inside && self.mode != Mode::Rotate { Grab::Move } else { Grab::Rotate })
    }

    fn drag(&mut self, grab: Grab, from: Shape4, e: &StageInput, k: Mods, snap: bool) {
        self.lines.clear();
        let d = e.delta();
        self.now = from;
        match grab {
            Grab::Handle(i) => self.now = self.drag_handle(&from, i, e.start, e.doc, k),
            Grab::Pivot => self.now.pivot = add(from.pivot, d),
            Grab::Move => {
                // Shift moves along a line with steps of 45 degrees.
                let d = if k.shift { handles::snap_angle([0.0, 0.0], d, 45.0) } else { d };
                let mut d = [d[0].round(), d[1].round()];
                if snap
                    && !k.shift
                    && let Some(b) = Rect::around(&from.quad)
                {
                    let reach = move_::SNAP / e.xf.zoom;
                    let x = move_::stick([b.x + d[0], b.center()[0] + d[0], b.right() + d[0]], &self.targets[0], reach);
                    let y = move_::stick([b.y + d[1], b.center()[1] + d[1], b.bottom() + d[1]], &self.targets[1], reach);
                    d = [d[0] + x.map_or(0.0, |s| s.0), d[1] + y.map_or(0.0, |s| s.0)];
                    self.lines.extend(x.map(|(_, at)| [[at, -1e4], [at, 1e4]]));
                    self.lines.extend(y.map(|(_, at)| [[-1e4, at], [1e4, at]]));
                }
                self.move_by(d);
            }
            Grab::Rotate => {
                let c = from.pivot;
                let angle = |p: P| (p[1] - c[1]).atan2(p[0] - c[0]).to_degrees();
                let before = self.parts().angle;
                let mut turned = before + angle(e.doc) - angle(e.start);
                // Close to a multiple of 45 degrees, the angle is exact. Shift gives steps of 15 degrees.
                let step = if k.shift { 15.0 } else { 45.0 };
                let exact = (turned / step).round() * step;
                if k.shift || (turned - exact).abs() < 1.5 {
                    turned = exact;
                }
                self.set_parts(|p| p.angle = turned);
            }
            Grab::Point(i) => {
                if let Some(p) = &mut self.now.patch {
                    p[i] = add(p[i], d);
                }
            }
            Grab::Surface([u, v]) => {
                let (bu, bv) = (bernstein(u), bernstein(v));
                let k: [f32; 16] = std::array::from_fn(|i| bu[i % 4] * bv[i / 4]);
                let sum = k.iter().map(|k| k * k).sum::<f32>().max(1e-6);
                if let Some(p) = &mut self.now.patch {
                    for (p, k) in p.iter_mut().zip(k) {
                        *p = add(*p, along(d, k / sum));
                    }
                }
            }
        }
    }

    // ---- Document ----

    fn restore(&self, s: &mut StudioSession) {
        for (id, d) in &self.saved.deep {
            s.v5.deep.layers.insert(*id, d.clone());
        }
        for l in &self.saved.layers {
            if let Some(i) = s.doc.find_layer_index(l.id) {
                s.doc.layers[i] = l.clone();
            }
        }
        for (id, t) in &self.saved.types {
            s.type_specs.insert(*id, t.clone());
        }
        for (id, o) in &self.saved.smart {
            s.smart_objects.insert(*id, o.clone());
        }
        if let Some(m) = &self.saved.selection {
            s.doc.selection = m.clone_mask();
            s.doc.has_selection = true;
        }
        s.dirty = self.saved.dirty;
    }

    /// Only a move and a scale with positive factors. A type layer and a shape layer can stay editable then.
    fn plain(&self) -> bool {
        let p = self.parts();
        let [a, b, c, d] = self.now.quad;
        let parallel = distance(sub(b, a), sub(c, d)) < 1e-2;
        self.now.patch.is_none() && parallel && p.w > 0.0 && p.h > 0.0 && p.angle.abs() < 1e-3 && p.skew.abs() < 1e-3
    }

    /// The transform as a matrix of the engine. The points have small errors, and these errors must not blur a move or a
    /// quarter turn.
    fn matrix(&self) -> Option<[f64; 9]> {
        let q = self.now.quad.map(|p| p.map(f64::from));
        if (0..2).any(|k| (q[0][k] - q[1][k] + q[2][k] - q[3][k]).abs() > 1e-3) {
            return M3::rect_to_quad(self.src, &self.now.quad).map(|m| m.0);
        }
        let (w, h) = (self.src.w as f64, self.src.h as f64);
        let near = |v: f64, side: f64| [-1.0, 0.0, 1.0].into_iter().find(|t| (v - t).abs() * side < 5e-3).unwrap_or(v);
        let (a, b) = (near((q[1][0] - q[0][0]) / w, w), near((q[1][1] - q[0][1]) / w, w));
        let (c, d) = (near((q[3][0] - q[0][0]) / h, h), near((q[3][1] - q[0][1]) / h, h));
        // Whole and half pixels.
        let place = |v: f64| if (v * 2.0 - (v * 2.0).round()).abs() < 1e-2 { (v * 2.0).round() / 2.0 } else { v };
        let (x, y) = (self.src.x as f64, self.src.y as f64);
        Some([a, c, place(q[0][0] - a * x - c * y), b, d, place(q[0][1] - b * x - d * y), 0.0, 0.0, 1.0])
    }

    /// The command of the engine for this transform. `None`: the engine has no warp for a group or for the box of a simple
    /// shape.
    fn command(&self, selected: bool) -> Option<(&'static str, Value)> {
        if let Some(patch) = &self.now.patch {
            let [l] = &self.saved.layers[..] else { return None };
            let pixels = l.has_pixels && l.kind != LayerKind::Shape && (self.saved.part || !selected);
            return pixels.then(|| ("edit.warpCage", json!({"columns": 1, "rows": 1, "points": patch.to_vec(), "rasterize": true})));
        }
        let target = match (&self.saved.selection, self.saved.part) {
            (Some(_), _) => "selectionOutline",
            (_, true) => "selectedPixels",
            _ => "layers",
        };
        let mut p = json!({"matrix": self.matrix()?.to_vec(), "target": target, "method": METHODS[self.method].2});
        if target == "layers" {
            p["layers"] = json!([self.saved.top]);
        }
        Some(("edit.freeTransform", p))
    }

    /// Writes the new layers into the document. The text tells which layers are pixels now.
    fn write(&self, s: &mut StudioSession, method: Method) {
        let (w, h) = (s.doc.w as i32, s.doc.h as i32);
        let canvas = [0, 0, w, h];
        if let Some(m) = &self.saved.selection {
            let Some(inv) = Inverse::new(self.src, &self.now, canvas) else { return };
            s.doc.selection = warp_mask(m, &inv, 0);
            s.doc.has_selection = s.doc.selection.data.iter().any(|v| *v > 0);
            return;
        }
        // The new content can be larger than the canvas. It stays, up to one canvas size on each side.
        let points: Vec<P> = self.now.quad.iter().copied().chain(self.now.patch.iter().flatten().copied()).collect();
        let Some(b) = Rect::around(&points) else { return };
        let b = b.intersect(&Rect::new(-w as f32, -h as f32, 3.0 * w as f32, 3.0 * h as f32)).unwrap_or(Rect::new(0.0, 0.0, 1.0, 1.0));
        let (x0, y0) = ((b.x.floor() as i32 - 1).min(0), (b.y.floor() as i32 - 1).min(0));
        let (x1, y1) = ((b.right().ceil() as i32 + 1).max(w), (b.bottom().ceil() as i32 + 1).max(h));
        // Content that is inside the canvas gets a layer with the size of the canvas.
        let area = [if x0 < -1 { x0 } else { 0 }, if y0 < -1 { y0 } else { 0 }, x1, y1];
        let area = [area[0], area[1], (if x1 > w + 1 { x1 } else { w }) - area[0], (if y1 > h + 1 { y1 } else { h }) - area[1]];
        let Some(inv) = Inverse::new(self.src, &self.now, area) else { return };
        let p = self.parts();
        let scale = (p.w.abs() * p.h.abs()).sqrt();
        let Some(to) = M3::rect_to_quad(self.src, &self.now.quad) else { return };
        let plain = self.plain();
        for l in &self.saved.layers {
            let Some(i) = s.doc.find_layer_index(l.id) else { continue };
            let mut new = l.clone();
            s.v5.deep.layers.remove(&l.id);
            if self.saved.part {
                let still = Inverse::Matrix(M3([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]));
                let at = [l.offset_x, l.offset_y];
                let mut rest = warp_surface(&part_of(l, &s.doc.selection, false), at, &still, area, 1.0, Method::Nearest);
                over(&mut rest, &warp_surface(&part_of(l, &s.doc.selection, true), at, &inv, area, scale, method), 0, 0);
                (new.pixels, new.offset_x, new.offset_y) = (rest, area[0], area[1]);
                s.doc.layers[i] = new;
                continue;
            }
            if l.has_mask {
                // The border of the mask tells if the mask shows or hides what is outside of it.
                new.mask = warp_mask(&l.mask, &inv, l.mask.data.first().copied().unwrap_or(255));
            }
            let type_spec = self.saved.types.iter().find(|(id, _)| *id == l.id).map(|(_, t)| t);
            match l.kind {
                LayerKind::Shape if plain => {
                    let a = to.point([l.shape.x as f32, l.shape.y as f32]);
                    let c = to.point([l.shape.x as f32 + l.shape.w as f32, l.shape.y as f32 + l.shape.h as f32]);
                    (new.shape.x, new.shape.y) = (a[0].round() as i32, a[1].round() as i32);
                    (new.shape.w, new.shape.h) = ((c[0] - a[0]).round().max(1.0) as u32, (c[1] - a[1]).round().max(1.0) as u32);
                    new.shape.corner_radius = (l.shape.corner_radius as f32 * scale).round().clamp(0.0, 65535.0) as u16;
                }
                LayerKind::Shape => {
                    new.pixels = warp_surface(&shape_pixels(s, l), [0, 0], &inv, area, scale, method);
                    (new.offset_x, new.offset_y, new.has_pixels, new.kind) = (area[0], area[1], true, LayerKind::Raster);
                }
                LayerKind::Text if plain && (p.w - p.h).abs() < 1e-3 && type_spec.is_some() => {
                    if let Some(t) = type_spec {
                        let mut t = t.clone();
                        let at = to.point([t.x as f32, t.y as f32]);
                        (t.x, t.y) = (at[0].round() as i32, at[1].round() as i32);
                        t.size_px = (t.size_px * p.w).clamp(1.0, 5000.0);
                        t.tracking *= p.w;
                        s.type_specs.insert(l.id, t);
                        s.doc.layers[i] = new;
                        s.rerasterize_type_layer(l.id);
                        s.doc.layers[i].name = l.name.clone();
                        continue;
                    }
                }
                _ if l.has_pixels => {
                    if l.kind == LayerKind::Text {
                        s.type_specs.remove(&l.id);
                        new.kind = LayerKind::Raster;
                    }
                    new.pixels = warp_surface(&l.pixels, [l.offset_x, l.offset_y], &inv, area, scale, method);
                    (new.offset_x, new.offset_y) = (area[0], area[1]);
                    if let Some((_, o)) = self.saved.smart.iter().find(|(id, _)| *id == l.id)
                        && area == canvas
                        && let Some(live) = s.smart_objects.get_mut(&l.id)
                    {
                        // The smart filters stay live: the source gets the transform, and the filters run again on it.
                        let mut base = o.clone();
                        base.filters.clear();
                        live.original = warp_surface(&base.render(), [0, 0], &inv, area, scale, method);
                        live.transform = Default::default();
                        new.pixels = live.render();
                    }
                }
                _ => {}
            }
            s.doc.layers[i] = new;
        }
    }

    /// Shows the transform on the canvas. A slow preview skips steps, but the last one always runs.
    fn preview(&mut self, st: &mut AppState, last: bool) {
        let slow = self.cost > Duration::from_millis(80);
        if !last && slow && self.last.is_some_and(|t| t.elapsed() < self.cost * 2) {
            return;
        }
        let t = Instant::now();
        if self.unchanged() {
            self.restore(st.session_mut());
        } else {
            self.write(st.session_mut(), if METHODS[self.method].0 == Method::Nearest { Method::Nearest } else { Method::Bilinear });
        }
        self.cost = t.elapsed();
        self.last = Some(Instant::now());
        st.touch();
    }
}

/// The pixels of one shape layer with the size of the canvas.
fn shape_pixels(s: &StudioSession, l: &Layer) -> Surface {
    let mut doc = s.doc.clone_doc();
    let mut only = l.clone();
    (only.opacity, only.fill_opacity, only.has_mask, only.parent_id, only.flags.visible, only.flags.clipped) = (255, 255, false, 0, true, false);
    only.effects = Layer::new_raster(0, b"", 1, 1, rattlecraft_engine::color::Rgba8::transparent()).effects;
    only.blend = rattlecraft_engine::color::BlendMode::Normal;
    doc.layers = vec![only];
    rattlecraft_engine::studio5::compositor::composite_doc(s, &doc)
}

fn contains(q: &Quad, p: P) -> bool {
    let mut inside = false;
    for i in 0..4 {
        let (a, b) = (q[i], q[(i + 3) % 4]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
    }
    inside
}

/// Changes the open dialog from a control and shows the result.
fn change(st: &mut AppState, phase: Edit, f: impl FnOnce(&mut FreeTransform)) {
    st.with_dialog::<FreeTransform>(|d, st| {
        if phase != Edit::Begin {
            f(d);
            d.preview(st, phase == Edit::End);
        }
    });
}

impl Dialog for FreeTransform {
    fn title(&self, _st: &AppState) -> String {
        if self.saved.selection.is_some() { "Transform selection".into() } else { "Free transform".into() }
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Bar
    }

    fn view(&self, _ui: &Ui) -> El {
        el()
    }

    fn bar(&self, ui: &Ui, bar: Bar) -> El {
        let p = self.parts();
        let percent = |v: f32| Num::new(v * 100.0, -10000.0, 10000.0, "%").step(1.0, 1);
        let percent = |v: f32| Num { signed: false, ..percent(v) };
        let place = |v: f32| Num { signed: false, ..Num::new(v, -30000.0, 30000.0, "px").step(1.0, 1) };
        let mode = MODES.iter().position(|m| m.0 == self.mode).unwrap_or(0);
        let modes = ui.segmented("tf-mode", &MODES.map(|m| m.1), mode, 456.0, |st, i| change(st, Edit::End, |d| d.set_mode(MODES[i].0)));
        let mut bar = bar
            .item(456.0, modes)
            .num("tf-w", "W", percent(p.w), "1000.0%", |st, v, phase| change(st, phase, |d| d.set_size(Some(v / 100.0), None)))
            .toggle("tf-link", &icons::LINK, "Keep the proportions", self.link, |st, on| change(st, Edit::End, |d| d.link = on))
            .num("tf-h", "H", percent(p.h), "1000.0%", |st, v, phase| change(st, phase, |d| d.set_size(None, Some(v / 100.0))))
            .num("tf-angle", "Angle", Num::new(p.angle, -180.0, 180.0, "°").step(1.0, 1), "+180.0°", |st, v, phase| {
                change(st, phase, |d| d.set_parts(|p| p.angle = v))
            })
            .icon_button("tf-flip-h", &icons::SYMMETRY, "Flip horizontal", Look::Idle, |st| change(st, Edit::End, |d| d.flip(true)))
            .icon_button("tf-flip-v", &icons::DISTRIBUTE_V, "Flip vertical", Look::Idle, |st| change(st, Edit::End, |d| d.flip(false)))
            .num("tf-x", "X", place(self.now.pivot[0]), "10000.0 px", |st, v, phase| change(st, phase, |d| d.move_by([v - d.now.pivot[0], 0.0])))
            .num("tf-y", "Y", place(self.now.pivot[1]), "10000.0 px", |st, v, phase| change(st, phase, |d| d.move_by([0.0, v - d.now.pivot[1]])))
            .num("tf-skew", "Skew", Num::new(p.skew, -85.0, 85.0, "°").step(1.0, 1), "+85.0°", |st, v, phase| {
                change(st, phase, |d| d.set_parts(|p| p.skew = v))
            });
        if self.saved.selection.is_none() {
            bar = bar.choice("tf-method", "Quality", &METHODS.map(|m| m.1), self.method, |st, i| change(st, Edit::End, |d| d.method = i));
        }
        bar.finish()
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        M3::rect_to_quad(self.src, &self.now.quad).is_some()
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        self.restore(st.session_mut());
        st.touch();
        if self.unchanged() {
            return true;
        }
        let live = |s: &StudioSession, id: u32| {
            is_shape_layer(s, id) || s.doc.layers.iter().any(|l| l.id == id && !matches!(l.kind, LayerKind::Raster | LayerKind::Group))
        };
        let before: Vec<u32> = self.saved.layers.iter().map(|l| l.id).filter(|id| live(st.session(), *id)).collect();
        match self.command(st.session().doc.has_selection) {
            Some((id, params)) => {
                if st.apply(id, &params).is_none() {
                    // The message of the engine is visible, and the person can change the transform.
                    self.preview(st, true);
                    return false;
                }
            }
            None => {
                let method = METHODS[self.method].0;
                st.edit_once("Free Transform", |s| {
                    self.write(s, method);
                    // The layers have only pixels now.
                    for l in &self.saved.layers {
                        s.v5.vector.shapes.remove(&l.id);
                        s.v5.smart.objects.remove(&l.id);
                        s.smart_objects.remove(&l.id);
                        if let Some(l) = s.doc.layers.iter_mut().find(|n| n.id == l.id && n.kind == LayerKind::SmartObject) {
                            l.kind = LayerKind::Raster;
                        }
                    }
                });
                st.session_mut().dirty = true;
            }
        }
        if before.iter().any(|id| !live(st.session(), *id)) {
            st.info("The layer is a pixel layer now, because its type cannot hold this transform.");
        }
        true
    }

    fn cancel(&mut self, st: &mut AppState) {
        self.restore(st.session_mut());
        st.touch();
    }

    fn stage_input(&mut self, st: &mut AppState, e: &StageInput) -> bool {
        if matches!(st.tools.tool, Tool::Hand | Tool::Zoom) {
            return false;
        }
        if e.down() {
            self.grab = self.grab_at(e).map(|g| (g, self.now));
        }
        let Some((grab, from)) = self.grab else { return true };
        if e.cancelled {
            self.now = from;
        } else if e.moved {
            self.drag(grab, from, e, st.tools.keys.now, st.view.snap);
        }
        if e.up() {
            self.grab = None;
            self.lines.clear();
            // A double press inside confirms.
            st.tools.confirm_dialog = st.tools.keys.double() && !e.moved && !e.cancelled && contains(&self.now.quad, e.doc);
        }
        if (e.moved || e.cancelled) && grab != Grab::Pivot {
            self.preview(st, e.up());
        }
        true
    }

    fn overlay(&self, _ui: &Ui, xf: &ViewXform, mut shape: Shape) -> Shape {
        for l in &self.lines {
            shape = handles::line(shape, xf.to_stage(l[0]), xf.to_stage(l[1]), handles::GUIDE);
        }
        if let Some(patch) = &self.now.patch {
            for i in 0..4 {
                let k = i as f32 / 3.0;
                let curve = |f: &dyn Fn(f32) -> P| (0..=24).map(|t| xf.to_stage(f(t as f32 / 24.0))).collect::<Vec<_>>();
                shape = handles::frame(shape, &curve(&|t| patch_point(patch, t, k)), false);
                shape = handles::frame(shape, &curve(&|t| patch_point(patch, k, t)), false);
            }
            if self.mode == Mode::Warp {
                for (i, p) in patch.iter().enumerate() {
                    let corner = matches!(i, 0 | 3 | 12 | 15);
                    let on = matches!(self.grab, Some((Grab::Point(k), _)) if k == i);
                    let at = xf.to_stage(*p);
                    shape = if corner { handles::handle(shape, at, on) } else { handles::knob(shape, at, on) };
                }
                return shape;
            }
        }
        let q = self.now.quad.map(|p| xf.to_stage(p));
        shape = handles::frame(shape, &q, true);
        for (i, p) in handles::frame_handles(&q).into_iter().enumerate() {
            shape = handles::handle(shape, p, matches!(self.grab, Some((Grab::Handle(k), _)) if k == i));
        }
        let c = xf.to_stage(self.now.pivot);
        shape = handles::clear_line(shape, &[[c[0] - 7.0, c[1]], [c[0] + 7.0, c[1]]], false);
        shape = handles::clear_line(shape, &[[c[0], c[1] - 7.0], [c[0], c[1] + 7.0]], false);
        handles::clear_line(shape, &handles::circle(c, 4.0, 16), true)
    }

    /// The arrow keys move the content by one pixel.
    fn key(&mut self, st: &mut AppState, ev: &KeyEvent) -> bool {
        let k = if ev.mods.shift { 10.0 } else { 1.0 };
        let d = match ev.key {
            Key::Left => [-k, 0.0],
            Key::Right => [k, 0.0],
            Key::Up => [0.0, -k],
            Key::Down => [0.0, k],
            _ => return false,
        };
        self.move_by(d);
        self.preview(st, true);
        true
    }
}

impl FreeTransform {
    /// Sets the width, the height or both. With linked proportions, both change by the same factor.
    fn set_size(&mut self, w: Option<f32>, h: Option<f32>) {
        let link = self.link;
        self.set_parts(|p| {
            let k = match (w, h) {
                (Some(w), _) if p.w.abs() > 1e-6 => w / p.w,
                (_, Some(h)) if p.h.abs() > 1e-6 => h / p.h,
                _ => 1.0,
            };
            if link {
                (p.w, p.h) = (p.w * k, p.h * k);
            } else {
                (p.w, p.h) = (w.unwrap_or(p.w), h.unwrap_or(p.h));
            }
        });
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn begin(s: &mut AppState, mode: Mode, f: impl FnOnce(&mut FreeTransform)) {
        if let Some(i) = (0..s.session().doc.layers.len()).rev().find(|i| {
            let l = &s.session().doc.layers[*i];
            l.kind == LayerKind::Shape && !l.flags.locked_all && !l.flags.locked_position
        }) {
            s.select_layer(i);
        }
        open(s);
        change(s, Edit::End, |d| {
            d.set_mode(mode);
            f(d);
        });
    }
    vec![
        ("transform", |s| begin(s, Mode::Scale, |_| {})),
        ("transform_rotated", |s| begin(s, Mode::Rotate, |d| d.set_parts(|p| (p.angle, p.w) = (18.0, 1.2)))),
        ("transform_perspective", |s| {
            begin(s, Mode::Perspective, |d| (d.now.quad[0][0], d.now.quad[1][0]) = (d.now.quad[0][0] + 30.0, d.now.quad[1][0] - 30.0))
        }),
        ("transform_warp", |s| {
            begin(s, Mode::Warp, |d| {
                if let Some(p) = &mut d.now.patch {
                    (p[1][1], p[2][1], p[13][1], p[14][1]) = (p[1][1] - 40.0, p[2][1] - 40.0, p[13][1] - 40.0, p[14][1] - 40.0);
                }
            })
        }),
        ("transform_selection", |s| {
            s.apply("select.ellipse", &serde_json::json!({"x": 200, "y": 120, "w": 360, "h": 240}));
            open_selection(s);
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattlecraft_engine::color::Rgba8;
    use rattlecraft_engine::doc::LayerFlags;

    /// A document with one layer that has a red rectangle of 40 x 20 pixels at (30, 40).
    fn state() -> AppState {
        let mut s = AppState::new(true);
        s.add_doc(StudioSession::new_blank("T", 200, 160, Rgba8::transparent()));
        let l = &mut s.session_mut().doc.layers[0];
        l.flags.locked_all = false;
        l.flags.locked_position = false;
        l.flags.locked_pixels = false;
        for y in 40..60 {
            for x in 30..70 {
                l.pixels.set_pixel(x, y, Rgba8::new(255, 0, 0, 255));
            }
        }
        s.touch();
        s
    }

    fn drag(s: &mut AppState, from: P, to: P) {
        let xf = s.xform();
        for (phase, p) in [(rune::Phase::Down, from), (rune::Phase::Move, to), (rune::Phase::Up, to)] {
            let e = StageInput {
                doc: p,
                at: xf.to_stage(p),
                last: from,
                start: from,
                start_at: xf.to_stage(from),
                phase,
                moved: phase != rune::Phase::Down,
                cancelled: false,
                pen: Default::default(),
                time: Instant::now(),
                xf,
            };
            s.with_dialog::<FreeTransform>(|d, st| assert!(d.stage_input(st, &e)));
        }
    }

    fn bounds(s: &AppState) -> Rect {
        let doc = &s.session().doc;
        layers::bounds(doc, doc.layers[0].id).unwrap()
    }

    fn pixels(s: &AppState) -> Vec<u8> {
        s.session().doc.layers[0].pixels.data.clone()
    }

    #[test]
    fn a_corner_scales_and_makes_one_undo_step() {
        let mut s = state();
        let (before, steps) = (pixels(&s), s.session().past.len());
        open(&mut s);
        change(&mut s, Edit::End, |d| d.link = false);
        drag(&mut s, [70.0, 60.0], [110.0, 80.0]);
        assert_eq!(s.session().past.len(), steps, "a preview makes no undo step");
        assert!(s.confirm_dialog());
        // The cubic filter at a scale of 2 makes a soft edge, so the box can be two pixels wider on each side.
        let b = bounds(&s);
        assert!(
            (b.x - 30.0).abs() <= 2.0 && (b.y - 40.0).abs() <= 2.0 && (b.right() - 110.0).abs() <= 2.0 && (b.bottom() - 80.0).abs() <= 2.0,
            "{b:?}"
        );
        assert_eq!(s.session().past.len(), steps + 1);
        s.cmd("edit.undo");
        assert_eq!(pixels(&s), before);
    }

    #[test]
    fn cancel_and_no_change_leave_the_document_alone() {
        let mut s = state();
        let (before, steps) = (pixels(&s), s.session().past.len());
        open(&mut s);
        drag(&mut s, [40.0, 45.0], [80.0, 75.0]);
        assert_ne!(pixels(&s), before, "the preview is visible");
        assert!(s.cancel_dialog());
        assert_eq!(pixels(&s), before);
        open(&mut s);
        assert!(s.confirm_dialog());
        assert_eq!((pixels(&s) == before, s.session().past.len()), (true, steps));
    }

    #[test]
    fn a_move_by_whole_pixels_is_exact() {
        let mut s = state();
        s.view.snap = false;
        open(&mut s);
        drag(&mut s, [40.0, 45.0], [51.0, 52.0]);
        s.confirm_dialog();
        assert_eq!(bounds(&s), Rect::new(41.0, 47.0, 40.0, 20.0));
        let l = &s.session().doc.layers[0];
        assert_eq!(l.pixels.get_pixel(41, 47), Rgba8::new(255, 0, 0, 255));
    }

    #[test]
    fn a_quarter_turn_changes_width_and_height() {
        let mut s = state();
        open(&mut s);
        change(&mut s, Edit::End, |d| d.set_parts(|p| p.angle = 90.0));
        s.confirm_dialog();
        let b = bounds(&s);
        assert!((b.w - 20.0).abs() <= 1.0 && (b.h - 40.0).abs() <= 1.0, "{b:?}");
        assert_eq!(b.center(), [50.0, 50.0]);
    }

    #[test]
    fn the_parts_of_a_transform_can_be_read_back() {
        let mut s = state();
        open(&mut s);
        change(&mut s, Edit::End, |d| d.set_parts(|p| *p = Parts { w: 1.5, h: 0.5, angle: 30.0, skew: 12.0 }));
        let p = s.dialog_ref::<FreeTransform>().unwrap().parts();
        for (a, b) in [(p.w, 1.5), (p.h, 0.5), (p.angle, 30.0), (p.skew, 12.0)] {
            assert!((a - b).abs() < 1e-2, "{p:?}");
        }
        change(&mut s, Edit::End, |d| d.flip(true));
        assert!(s.dialog_ref::<FreeTransform>().unwrap().parts().w < 0.0);
    }

    #[test]
    fn distort_perspective_and_warp_move_their_points() {
        for (mode, from, to) in
            [(Mode::Distort, [30.0, 40.0], [20.0, 25.0]), (Mode::Perspective, [30.0, 40.0], [40.0, 40.0]), (Mode::Warp, [30.0, 40.0], [15.0, 20.0])]
        {
            let mut s = state();
            let before = pixels(&s);
            open(&mut s);
            change(&mut s, Edit::End, |d| d.set_mode(mode));
            assert_eq!(pixels(&s), before, "{mode:?} alone changes nothing");
            drag(&mut s, from, to);
            s.confirm_dialog();
            assert_ne!(pixels(&s), before, "{mode:?}");
            s.cmd("edit.undo");
            assert_eq!(pixels(&s), before, "{mode:?}");
        }
    }

    #[test]
    fn a_shape_type_and_a_smart_object_stay_editable() {
        let mut s = state();
        s.session_mut().add_shape_layer(rattlecraft_engine::doc::ShapeKind::Ellipse, 40, 30, 80, 60, 0);
        let id = s.active_layer().unwrap().id;
        let turn = |s: &mut AppState, angle: f32| {
            open(s);
            change(s, Edit::End, |d| d.set_parts(|p| p.angle = angle));
            assert!(s.confirm_dialog());
        };
        turn(&mut s, 30.0);
        assert!(is_shape_layer(s.session(), id), "a turned ellipse is a vector shape");
        // The second transform starts with the vector shape and not with its pixels.
        turn(&mut s, -30.0);
        let b = s.session().v5.vector.shapes[&id].path().unwrap().bounds().unwrap();
        assert!((b.x0 - 40.0).abs() < 0.6 && (b.w() - 80.0).abs() < 0.6, "{b:?}");

        let text = s.session_mut().add_type_layer("Turn".into(), 40, 80, 30.0);
        turn(&mut s, 20.0);
        assert_eq!(s.active_layer().map(|l| (l.id, l.kind)), Some((text, LayerKind::Text)));

        s.select_layer(0);
        assert!(s.run_now("layer.smartObjects.convertToSmartObject", serde_json::json!({})));
        let smart = s.active_layer().unwrap().id;
        turn(&mut s, 45.0);
        assert!(s.session().v5.smart.object(smart).is_ok(), "the smart object keeps its contents");
    }

    #[test]
    fn with_a_selection_only_the_selected_pixels_move() {
        let mut s = state();
        s.view.snap = false;
        // The right half of the red rectangle.
        s.apply("select.rect", &serde_json::json!({"x": 50, "y": 30, "w": 60, "h": 60}));
        let steps = s.session().past.len();
        open(&mut s);
        assert_eq!(s.dialog_ref::<FreeTransform>().unwrap().src, Rect::new(50.0, 40.0, 20.0, 20.0));
        change(&mut s, Edit::End, |d| d.move_by([60.0, 40.0]));
        let red = |s: &AppState, x: u32, y: u32| s.session().composite_output().get_pixel(x, y) == Rgba8::new(255, 0, 0, 255);
        let check = |s: &AppState| assert_eq!([red(s, 35, 50), red(s, 60, 50), red(s, 120, 90)], [true, false, true]);
        check(&s);
        assert!(s.confirm_dialog());
        check(&s);
        assert_eq!(s.session().past.len(), steps + 1);
        assert!(s.session().doc.selection.get(120, 90) > 200, "the selection moves with the pixels");
    }

    #[test]
    fn a_document_with_16_bits_keeps_its_exact_values() {
        let mut s = state();
        s.view.snap = false;
        assert!(s.run_now("image.mode.16BitsPerChannel", serde_json::json!({})));
        // The blur makes values between two 8-bit levels.
        assert!(s.run_now("filter.blur.gaussianBlur", serde_json::json!({"radius": 2})));
        let id = s.active_layer().unwrap().id;
        let exact = |s: &AppState| s.session().v5.deep.layers.get(&id).is_some_and(|d| d.rgba.chunks_exact(4).any(|p| p[3] > 0.0));
        assert!(exact(&s));
        let before = s.session().composite_output().data;
        open(&mut s);
        drag(&mut s, [40.0, 45.0], [80.0, 75.0]);
        assert_ne!(s.session().composite_output().data, before, "the preview shows the change");
        assert!(s.confirm_dialog());
        assert!(exact(&s), "the layer has its 16-bit values");
        assert_ne!(s.session().composite_output().data, before);
        s.cmd("edit.undo");
        assert_eq!(s.session().composite_output().data, before);
    }

    #[test]
    fn the_selection_moves_and_the_pixels_stay() {
        let mut s = state();
        s.apply("select.rect", &serde_json::json!({"x": 10, "y": 10, "w": 60, "h": 60}));
        s.view.snap = false;
        let before = pixels(&s);
        open_selection(&mut s);
        drag(&mut s, [25.0, 25.0], [75.0, 45.0]);
        s.confirm_dialog();
        let m = &s.session().doc.selection;
        assert_eq!((m.get(15, 15), m.get(65, 35)), (0, 255));
        assert_eq!(pixels(&s), before);
    }

    /// A drag with keys, and the corners after it.
    fn with_keys(shift: bool, alt: bool, ctrl: bool, from: P, to: P) -> (Quad, Parts) {
        let mut s = state();
        s.view.snap = false;
        open(&mut s);
        s.tools.keys = crate::tools::Keys::new(Mods { shift, alt, ctrl, ..Mods::NONE }, 1);
        drag(&mut s, from, to);
        let d = s.dialog_ref::<FreeTransform>().unwrap();
        (d.now.quad, d.parts())
    }

    fn near(a: Quad, b: Quad) -> bool {
        a.iter().zip(&b).all(|(p, q)| distance(*p, *q) < 0.01)
    }

    #[test]
    fn the_keys_change_what_a_handle_does() {
        let corner = [70.0, 60.0];
        // The proportions stay the same. Shift switches this off for the drag.
        let (q, _) = with_keys(false, false, false, corner, [110.0, 60.0]);
        assert!(near(q, Rect::new(30.0, 40.0, 80.0, 40.0).corners()), "{q:?}");
        let (q, _) = with_keys(true, false, false, corner, [110.0, 60.0]);
        assert!(near(q, Rect::new(30.0, 40.0, 80.0, 20.0).corners()), "{q:?}");
        // Alt keeps the center.
        let (q, _) = with_keys(false, true, false, corner, [80.0, 65.0]);
        assert!(near(q, Rect::new(20.0, 35.0, 60.0, 30.0).corners()), "{q:?}");
        // Ctrl moves only the corner.
        let (q, _) = with_keys(false, false, true, corner, [85.0, 70.0]);
        assert!(near(q, [[30.0, 40.0], [70.0, 40.0], [85.0, 70.0], [30.0, 60.0]]), "{q:?}");
        // Ctrl and Shift on a side skew.
        let (q, _) = with_keys(true, false, true, [50.0, 40.0], [60.0, 48.0]);
        assert!(near(q, [[40.0, 40.0], [80.0, 40.0], [70.0, 60.0], [30.0, 60.0]]), "{q:?}");
    }

    #[test]
    fn shift_gives_steps_for_rotation_and_movement() {
        let (_, p) = with_keys(true, false, false, [100.0, 50.0], [98.0, 65.0]);
        assert!((p.angle - 15.0).abs() < 0.01, "{p:?}");
        let (q, _) = with_keys(true, false, false, [40.0, 45.0], [90.0, 52.0]);
        assert!((q[0][1] - 40.0).abs() < 0.01 && q[0][0] > 70.0, "{q:?}");
    }

    #[test]
    fn a_locked_or_empty_layer_gives_a_reason() {
        let mut s = state();
        s.session_mut().doc.layers[0].flags.locked_position = true;
        open(&mut s);
        assert!(s.dialog.is_none() && s.toasts.len() == 1);
        let mut s = AppState::new(true);
        s.add_doc(StudioSession::new_blank("E", 1, 1, Rgba8::transparent()));
        s.session_mut().doc.layers[0].flags = LayerFlags::default_flags();
        open(&mut s);
        assert!(s.dialog.is_none());
    }
}
