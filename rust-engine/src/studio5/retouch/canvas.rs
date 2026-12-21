//! Pixels in document coordinates: rectangles, readable images, sparse work buffers, and the
//! layer that a tool changes.
//!
//! All tools compute with straight-alpha RGBA in `f32`, where 0..1 covers the range of an
//! 8-bit channel and the color channels use the sRGB curve. 32-bit documents store linear
//! light. This module converts their values, so that a tool gives the same result in each depth.

use std::collections::HashMap;
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::{Value, json};

use crate::rt_core::color::BitDepth;
use crate::rt_core::doc::{Document, Layer, LayerKind};
use crate::rt_core::geom::{MAX_DIM, Rect};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::deep::DeepBuffer;

use super::mix::luma;

/// One straight-alpha pixel.
pub type Px = [f32; 4];

pub const CLEAR: Px = [0.0; 4];

/// A layer grows by this margin more than necessary, so that a stroke does not copy the
/// layer for each dab. The end of the stroke removes the margin.
const GROW_MARGIN: i32 = 96;

const fn byte_table() -> [f32; 256] {
    let mut t = [0.0; 256];
    let mut i = 0;
    while i < 256 {
        t[i] = i as f32 / 255.0;
        i += 1;
    }
    t
}

/// The channel value of each byte.
pub static BYTE: [f32; 256] = byte_table();

pub fn to_byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// The sRGB curve from linear light to encoded values. It continues above 1 and below 0.
pub fn encode(v: f32) -> f32 {
    let a = v.abs();
    let e = if a <= 0.003_130_8 { a * 12.92 } else { 1.055 * a.powf(1.0 / 2.4) - 0.055 };
    e.copysign(v)
}

/// The inverse of [`encode`].
pub fn decode(v: f32) -> f32 {
    let a = v.abs();
    let d = if a <= 0.040_45 { a / 12.92 } else { ((a + 0.055) / 1.055).powf(2.4) };
    d.copysign(v)
}

/// A rectangle of pixels in document coordinates. `x1` and `y1` are not part of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bounds {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Bounds {
    pub const EMPTY: Bounds = Bounds { x0: 0, y0: 0, x1: 0, y1: 0 };

    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }

    pub fn sized(x: i32, y: i32, w: u32, h: u32) -> Self {
        let (w, h) = (w.min(i32::MAX as u32) as i32, h.min(i32::MAX as u32) as i32);
        Self { x0: x, y0: y, x1: x.saturating_add(w), y1: y.saturating_add(h) }
    }

    pub fn is_empty(self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub fn w(self) -> usize {
        (self.x1 as i64 - self.x0 as i64).max(0) as usize
    }

    pub fn h(self) -> usize {
        (self.y1 as i64 - self.y0 as i64).max(0) as usize
    }

    pub fn area(self) -> usize {
        self.w() * self.h()
    }

    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }

    /// True if `o` is empty or completely inside.
    pub fn covers(self, o: Bounds) -> bool {
        o.is_empty() || (o.x0 >= self.x0 && o.y0 >= self.y0 && o.x1 <= self.x1 && o.y1 <= self.y1)
    }

    pub fn intersect(self, o: Bounds) -> Bounds {
        let b = Bounds::new(self.x0.max(o.x0), self.y0.max(o.y0), self.x1.min(o.x1), self.y1.min(o.y1));
        if b.is_empty() { Bounds::EMPTY } else { b }
    }

    pub fn union(self, o: Bounds) -> Bounds {
        if self.is_empty() {
            return o;
        }
        if o.is_empty() {
            return self;
        }
        Bounds::new(self.x0.min(o.x0), self.y0.min(o.y0), self.x1.max(o.x1), self.y1.max(o.y1))
    }

    pub fn grow(self, n: i32) -> Bounds {
        if self.is_empty() {
            return self;
        }
        Bounds::new(self.x0.saturating_sub(n), self.y0.saturating_sub(n), self.x1.saturating_add(n), self.y1.saturating_add(n))
    }

    pub fn shift(self, dx: i32, dy: i32) -> Bounds {
        Bounds::new(self.x0.saturating_add(dx), self.y0.saturating_add(dy), self.x1.saturating_add(dx), self.y1.saturating_add(dy))
    }

    /// The part on the canvas as an unsigned rectangle. `None` if nothing is on the canvas.
    pub fn to_rect(self) -> Option<Rect> {
        let b = Bounds::new(self.x0.max(0), self.y0.max(0), self.x1, self.y1);
        (!b.is_empty()).then(|| Rect { x: b.x0 as u32, y: b.y0 as u32, w: b.w() as u32, h: b.h() as u32 })
    }

    pub fn json(self) -> Value {
        if self.is_empty() { Value::Null } else { json!({"x": self.x0, "y": self.y0, "w": self.w(), "h": self.h()}) }
    }
}

pub fn canvas_bounds(doc: &Document) -> Bounds {
    Bounds::sized(0, 0, doc.w, doc.h)
}

pub fn layer_bounds(layer: &Layer) -> Bounds {
    Bounds::sized(layer.offset_x, layer.offset_y, layer.pixels.w, layer.pixels.h)
}

#[derive(Clone)]
enum Store {
    Bytes(Arc<Surface>),
    /// `linear`: the values are linear light and need the sRGB curve.
    Deep {
        buf: DeepBuffer,
        linear: bool,
    },
    Gray(Arc<Mask8>),
}

/// A readable image at a position in the document. Pixels outside are transparent.
#[derive(Clone)]
pub struct Image {
    pub x: i32,
    pub y: i32,
    store: Store,
}

impl Image {
    pub fn bytes(x: i32, y: i32, s: Arc<Surface>) -> Self {
        Self { x, y, store: Store::Bytes(s) }
    }

    pub fn deep(x: i32, y: i32, buf: DeepBuffer, linear: bool) -> Self {
        Self { x, y, store: Store::Deep { buf, linear } }
    }

    /// A mask as an opaque gray image.
    pub fn gray(m: Arc<Mask8>) -> Self {
        Self { x: 0, y: 0, store: Store::Gray(m) }
    }

    pub fn from_pixels(area: Bounds, px: Vec<Px>) -> Self {
        let buf = DeepBuffer { w: area.w() as u32, h: area.h() as u32, rgba: Arc::new(px.into_iter().flatten().collect()) };
        Self::deep(area.x0, area.y0, buf, false)
    }

    /// The same image with its linear values. The result is `None` for an image that needs no curve.
    fn without_curve(&self) -> Option<Image> {
        match &self.store {
            Store::Deep { buf, linear: true } => Some(Self::deep(self.x, self.y, buf.clone(), false)),
            _ => None,
        }
    }

    pub fn bounds(&self) -> Bounds {
        let (w, h) = match &self.store {
            Store::Bytes(s) => (s.w, s.h),
            Store::Deep { buf, .. } => (buf.w, buf.h),
            Store::Gray(m) => (m.w, m.h),
        };
        Bounds::sized(self.x, self.y, w, h)
    }

    pub fn px(&self, x: i32, y: i32) -> Px {
        let mut one = [CLEAR];
        self.read_row(y, x, &mut one);
        one[0]
    }

    /// Reads the pixels `(x0, y)`, `(x0 + 1, y)`, and so on.
    pub fn read_row(&self, y: i32, x0: i32, out: &mut [Px]) {
        let b = self.bounds();
        let x1 = x0.saturating_add(out.len() as i32);
        let (a, z) = (x0.max(b.x0), x1.min(b.x1));
        if y < b.y0 || y >= b.y1 || a >= z {
            out.fill(CLEAR);
            return;
        }
        let (lead, end) = ((a - x0) as usize, (z - x0) as usize);
        out[..lead].fill(CLEAR);
        out[end..].fill(CLEAR);
        let out = &mut out[lead..end];
        let start = (y - b.y0) as usize * b.w() + (a - b.x0) as usize;
        let n = out.len();
        match &self.store {
            Store::Bytes(s) => {
                let Some(src) = s.data.get(start * 4..(start + n) * 4) else { return out.fill(CLEAR) };
                for (o, c) in out.iter_mut().zip(src.chunks_exact(4)) {
                    *o = [BYTE[c[0] as usize], BYTE[c[1] as usize], BYTE[c[2] as usize], BYTE[c[3] as usize]];
                }
            }
            Store::Deep { buf, linear } => {
                let Some(src) = buf.rgba.get(start * 4..(start + n) * 4) else { return out.fill(CLEAR) };
                for (o, c) in out.iter_mut().zip(src.chunks_exact(4)) {
                    *o = [c[0], c[1], c[2], c[3]];
                    if *linear {
                        for v in &mut o[..3] {
                            *v = encode(*v);
                        }
                    }
                }
            }
            Store::Gray(m) => {
                let Some(src) = m.data.get(start..start + n) else { return out.fill(CLEAR) };
                for (o, &c) in out.iter_mut().zip(src) {
                    let v = BYTE[c as usize];
                    *o = [v, v, v, 1.0];
                }
            }
        }
    }

    pub fn read(&self, area: Bounds) -> Vec<Px> {
        let w = area.w();
        let mut out = vec![CLEAR; area.area()];
        if w > 0 {
            out.par_chunks_mut(w).enumerate().for_each(|(j, row)| self.read_row(area.y0 + j as i32, area.x0, row));
        }
        out
    }

    /// The image at half the size. Pixel `(i, j)` covers the document pixels `2i..2i+2`.
    fn halved(&self) -> Image {
        let b = self.bounds();
        let area = Bounds::new(b.x0.div_euclid(2), b.y0.div_euclid(2), (b.x1 + 1).div_euclid(2), (b.y1 + 1).div_euclid(2));
        let w = area.w();
        let mut out = vec![CLEAR; area.area()];
        out.par_chunks_mut(w.max(1)).enumerate().for_each(|(j, row)| {
            let y = (area.y0 + j as i32) * 2;
            let mut rows = [vec![CLEAR; w * 2], vec![CLEAR; w * 2]];
            self.read_row(y, area.x0 * 2, &mut rows[0]);
            self.read_row(y + 1, area.x0 * 2, &mut rows[1]);
            for (i, o) in row.iter_mut().enumerate() {
                let mut sum = [0.0f32; 4];
                for p in [rows[0][2 * i], rows[0][2 * i + 1], rows[1][2 * i], rows[1][2 * i + 1]] {
                    add_premul(&mut sum, p, 0.25);
                }
                *o = unpremul(sum);
            }
        });
        Image::from_pixels(area, out)
    }

    /// The color at a position between pixels, with a Catmull-Rom filter. The center of
    /// pixel `(i, j)` is at `(i + 0.5, j + 0.5)`, and there the filter gives the exact pixel.
    fn cubic(&self, x: f64, y: f64) -> Px {
        let (fx, fy) = (x - 0.5, y - 0.5);
        let (ix, iy) = (fx.floor(), fy.floor());
        let (wx, wy) = (catmull((fx - ix) as f32), catmull((fy - iy) as f32));
        let (ix, iy) = (ix as i32, iy as i32);
        let mut sum = [0.0f32; 4];
        let mut row = [CLEAR; 4];
        for (j, wy) in wy.iter().enumerate() {
            if *wy == 0.0 {
                continue;
            }
            self.read_row(iy - 1 + j as i32, ix - 1, &mut row);
            for (p, wx) in row.iter().zip(wx) {
                add_premul(&mut sum, *p, wx * wy);
            }
        }
        unpremul(sum)
    }
}

fn catmull(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [0.5 * (-t + 2.0 * t2 - t3), 0.5 * (2.0 - 5.0 * t2 + 3.0 * t3), 0.5 * (t + 4.0 * t2 - 3.0 * t3), 0.5 * (t3 - t2)]
}

pub fn add_premul(sum: &mut [f32; 4], p: Px, w: f32) {
    let a = p[3] * w;
    for (s, v) in sum.iter_mut().zip([p[0] * a, p[1] * a, p[2] * a, a]) {
        *s += v;
    }
}

pub fn unpremul(s: [f32; 4]) -> Px {
    if s[3] <= 1e-6 {
        return CLEAR;
    }
    [(s[0] / s[3]).max(0.0), (s[1] / s[3]).max(0.0), (s[2] / s[3]).max(0.0), s[3].min(1.0)]
}

/// Reads an image through an affine map from the document to the image.
///
/// A translation by whole pixels copies the pixels. All other maps use a bicubic filter, and
/// a reduction reads a smaller version of the image first, so that it gives no aliasing.
#[derive(Clone)]
pub struct Sampler {
    image: Image,
    /// `u = m[0] x + m[1] y + m[2]`, `v = m[3] x + m[4] y + m[5]`
    m: [f64; 6],
    shift: Option<(i32, i32)>,
    fine: bool,
}

impl Sampler {
    pub fn shifted(image: Image, dx: i32, dy: i32) -> Self {
        Self { image, m: [1.0, 0.0, dx as f64, 0.0, 1.0, dy as f64], shift: Some((dx, dy)), fine: false }
    }

    pub fn affine(image: Image, m: [f64; 6]) -> Self {
        let near = |v: f64| (v - v.round()).abs() < 1e-7 && v.abs() < 1e9;
        if (m[0] - 1.0).abs() < 1e-9 && m[1].abs() < 1e-9 && m[3].abs() < 1e-9 && (m[4] - 1.0).abs() < 1e-9 && near(m[2]) && near(m[5]) {
            return Self::shifted(image, m[2].round() as i32, m[5].round() as i32);
        }
        // The largest number of image pixels for one step in the document.
        let step = m[0].hypot(m[3]).max(m[1].hypot(m[4]));
        let (mut image, mut m, mut step) = (image, m, step);
        while step >= 2.0 && image.bounds().w() > 1 && image.bounds().h() > 1 {
            image = image.halved();
            m.iter_mut().for_each(|v| *v *= 0.5);
            step *= 0.5;
        }
        Self { image, m, shift: None, fine: step > 1.01 }
    }

    pub fn read_row(&self, y: i32, x0: i32, out: &mut [Px]) {
        if let Some((dx, dy)) = self.shift {
            return self.image.read_row(y.saturating_add(dy), x0.saturating_add(dx), out);
        }
        for (i, o) in out.iter_mut().enumerate() {
            let (cx, cy) = (x0 as f64 + i as f64 + 0.5, y as f64 + 0.5);
            *o = if self.fine {
                let mut sum = [0.0f32; 4];
                for (sx, sy) in [(-0.25, -0.25), (0.25, -0.25), (-0.25, 0.25), (0.25, 0.25)] {
                    add_premul(&mut sum, self.at(cx + sx, cy + sy), 0.25);
                }
                unpremul(sum)
            } else {
                self.at(cx, cy)
            };
        }
    }

    fn at(&self, x: f64, y: f64) -> Px {
        let m = &self.m;
        let (u, v) = (m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5]);
        let b = self.image.bounds();
        // The filter reads two pixels around the position. This test also stops NaN.
        if !(u > b.x0 as f64 - 2.0 && u < b.x1 as f64 + 2.0 && v > b.y0 as f64 - 2.0 && v < b.y1 as f64 + 2.0) {
            return CLEAR;
        }
        self.image.cubic(u, v)
    }

    pub fn px(&self, x: i32, y: i32) -> Px {
        let mut one = [CLEAR];
        self.read_row(y, x, &mut one);
        one[0]
    }

    pub fn read(&self, area: Bounds) -> Vec<Px> {
        let w = area.w();
        let mut out = vec![CLEAR; area.area()];
        if w > 0 {
            out.par_chunks_mut(w).enumerate().for_each(|(j, row)| self.read_row(area.y0 + j as i32, area.x0, row));
        }
        out
    }
}

const TILE: i32 = 128;

/// A sparse buffer with `ch` values for each pixel. A tile that has no data reads as zero.
#[derive(Clone)]
pub struct Tiles {
    ch: usize,
    map: HashMap<(i32, i32), Box<[f32]>>,
}

impl Tiles {
    pub fn new(ch: usize) -> Self {
        Self { ch, map: HashMap::new() }
    }

    pub fn channels(&self) -> usize {
        self.ch
    }

    /// Reads one row. `out` has `ch` values for each pixel.
    pub fn read_row(&self, y: i32, x0: i32, out: &mut [f32]) {
        let n = (out.len() / self.ch) as i32;
        let ty = y.div_euclid(TILE);
        let mut x = x0;
        while x < x0 + n {
            let tx = x.div_euclid(TILE);
            let end = ((tx + 1) * TILE).min(x0 + n);
            let span = &mut out[(x - x0) as usize * self.ch..(end - x0) as usize * self.ch];
            match self.map.get(&(tx, ty)) {
                Some(t) => {
                    let at = ((y - ty * TILE) * TILE + x - tx * TILE) as usize * self.ch;
                    span.copy_from_slice(&t[at..at + span.len()]);
                }
                None => span.fill(0.0),
            }
            x = end;
        }
    }

    /// Copies the pixels of the existing tiles over a row. Only for buffers with four values.
    pub fn overlay_row(&self, y: i32, x0: i32, out: &mut [Px]) {
        let n = out.len() as i32;
        let ty = y.div_euclid(TILE);
        let mut x = x0;
        while x < x0 + n {
            let tx = x.div_euclid(TILE);
            let end = ((tx + 1) * TILE).min(x0 + n);
            if let Some(t) = self.map.get(&(tx, ty)) {
                let at = ((y - ty * TILE) * TILE + x - tx * TILE) as usize * 4;
                let span = &mut out[(x - x0) as usize..(end - x0) as usize];
                for (o, v) in span.iter_mut().zip(t[at..].chunks_exact(4)) {
                    o.copy_from_slice(v);
                }
            }
            x = end;
        }
    }

    pub fn load(&self, area: Bounds) -> Vec<f32> {
        let stride = area.w() * self.ch;
        let mut out = vec![0.0; area.h() * stride];
        for (j, row) in out.chunks_exact_mut(stride.max(1)).enumerate() {
            self.read_row(area.y0 + j as i32, area.x0, row);
        }
        out
    }

    /// Writes the values of `area`. `init` fills a tile that has no data yet.
    pub fn store(&mut self, area: Bounds, data: &[f32], init: impl Fn(Bounds, &mut [f32])) {
        if area.is_empty() {
            return;
        }
        let (ch, stride) = (self.ch, area.w() * self.ch);
        for ty in area.y0.div_euclid(TILE)..=(area.y1 - 1).div_euclid(TILE) {
            for tx in area.x0.div_euclid(TILE)..=(area.x1 - 1).div_euclid(TILE) {
                let tile = Bounds::new(tx * TILE, ty * TILE, (tx + 1) * TILE, (ty + 1) * TILE);
                let part = tile.intersect(area);
                let t = self.map.entry((tx, ty)).or_insert_with(|| {
                    let mut t = vec![0.0; (TILE * TILE) as usize * ch].into_boxed_slice();
                    if part != tile {
                        init(tile, &mut t);
                    }
                    t
                });
                for y in part.y0..part.y1 {
                    let from = (y - area.y0) as usize * stride + (part.x0 - area.x0) as usize * ch;
                    let to = ((y - tile.y0) * TILE + part.x0 - tile.x0) as usize * ch;
                    let n = part.w() * ch;
                    t[to..to + n].copy_from_slice(&data[from..from + n]);
                }
            }
        }
    }
}

/// The part of the layer that a tool changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plane {
    Pixels,
    Mask,
}

/// The layer content before the tool ran.
enum Old {
    Pixels { surface: Arc<Surface>, x: i32, y: i32, deep: Option<DeepBuffer> },
    Mask { mask: Arc<Mask8> },
}

/// What a tool changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub pixels: u64,
    /// The changed area in document coordinates.
    pub area: Bounds,
}

/// The layer that a tool changes.
///
/// `open` checks the locks and keeps the old content. `render` writes new pixels at once, so
/// that the canvas shows the stroke while the pointer moves. `commit` puts the old content
/// back for one moment, adds one undo step, and sets the new content. `cancel` sets the old
/// content without an undo step.
pub struct Target {
    pub layer_id: u32,
    pub plane: Plane,
    pub canvas: Bounds,
    /// The content before the tool ran.
    pub before: Image,
    pub alpha_lock: bool,
    selection: Option<Arc<Mask8>>,
    deep: bool,
    linear: bool,
    old: Old,
    written: Bounds,
}

impl Target {
    pub fn open(session: &mut StudioSession, plane: Plane) -> Result<Target, String> {
        let idx = session.active_layer_idx();
        let canvas = canvas_bounds(&session.doc);
        // In a document with more than 8 bits, the tool works with the float pixels. A layer that has only an 8-bit
        // image gets them here, so the paint has the full precision too.
        let id = session.doc.layers.get(idx).filter(|_| plane == Plane::Pixels).map(|l| l.id);
        let fine = id.and_then(|id| crate::studio5::deep::resolve(session, id));
        let selection = session.doc.has_selection.then(|| Arc::new(session.doc.selection.clone_mask()));
        let linear = crate::studio5::deep::is_linear(session.bit_depth);
        let layer = session.doc.layers.get_mut(idx).ok_or("The document has no layer")?;
        if layer.flags.locked_all || (plane == Plane::Pixels && layer.flags.locked_pixels) {
            return Err("The active layer is locked".into());
        }
        let layer_id = layer.id;
        match plane {
            Plane::Pixels => {
                if layer.kind != LayerKind::Raster {
                    return Err(format!("A {} layer has no pixels to paint. Rasterize the layer or select a pixel layer.", kind_name(layer.kind)));
                }
                if !layer.has_pixels {
                    return Err("The active layer has no pixels. Select a pixel layer or rasterize this layer.".into());
                }
                let stored = session.v5.deep.layers.get(&layer_id).cloned();
                let deep = fine.filter(|d| d.w == layer.pixels.w && d.h == layer.pixels.h && d.rgba.len() == d.w as usize * d.h as usize * 4);
                if let Some(d) = &deep {
                    session.v5.deep.layers.insert(layer_id, d.clone());
                }
                let (x, y) = (layer.offset_x, layer.offset_y);
                let surface = Arc::new(std::mem::replace(&mut layer.pixels, Surface::blank(1, 1)));
                layer.pixels = surface.clone_surface();
                let before = match &deep {
                    Some(d) => Image::deep(x, y, d.clone(), linear),
                    None => Image::bytes(x, y, surface.clone()),
                };
                Ok(Target {
                    layer_id,
                    plane,
                    canvas,
                    before,
                    alpha_lock: layer.flags.alpha_lock,
                    selection,
                    deep: deep.is_some(),
                    linear,
                    old: Old::Pixels { surface, x, y, deep: stored },
                    written: Bounds::EMPTY,
                })
            }
            Plane::Mask => {
                if !layer.has_mask {
                    return Err("The active layer has no layer mask. Add a layer mask first.".into());
                }
                let mask = Arc::new(std::mem::replace(&mut layer.mask, Mask8::new(1, 1, 0)));
                // A mask can be smaller than the canvas. The missing part hides the layer.
                layer.mask = if mask.w == session.doc.w && mask.h == session.doc.h && mask.data.len() == canvas.area() {
                    mask.clone_mask()
                } else {
                    let mut m = Mask8::new(session.doc.w, session.doc.h, 0);
                    for y in 0..m.h.min(mask.h) {
                        for x in 0..m.w.min(mask.w) {
                            m.set(x, y, mask.get(x, y));
                        }
                    }
                    m
                };
                Ok(Target {
                    layer_id,
                    plane,
                    canvas,
                    before: Image::gray(Arc::new(layer.mask.clone_mask())),
                    alpha_lock: true,
                    selection,
                    deep: false,
                    linear: false,
                    old: Old::Mask { mask },
                    written: Bounds::EMPTY,
                })
            }
        }
    }

    /// True if the tool changes the layer mask.
    pub fn is_mask(&self) -> bool {
        self.plane == Plane::Mask
    }

    fn index(&self, session: &StudioSession) -> Result<usize, String> {
        session.doc.find_layer_index(self.layer_id).ok_or_else(|| "The layer of this stroke does not exist any more".to_string())
    }

    /// The weight of the selection for a row of pixels: 1 inside, 0 outside.
    pub fn selection_row(&self, y: i32, x0: i32, out: &mut [f32]) {
        let Some(m) = &self.selection else { return out.fill(1.0) };
        for (i, o) in out.iter_mut().enumerate() {
            let x = x0 + i as i32;
            *o = if x >= 0 && y >= 0 { BYTE[m.get(x as u32, y as u32) as usize] } else { 0.0 };
        }
    }

    pub fn selection(&self) -> Option<&Arc<Mask8>> {
        self.selection.as_ref()
    }

    /// Computes new pixels for `area` and writes them. `f(y, x0, row)` gives the new pixels
    /// `(x0, y)`, `(x0 + 1, y)`, and so on. The function runs in parallel and can run two
    /// times for one row. A layer grows when `f` gives visible pixels outside.
    pub fn render(&mut self, session: &mut StudioSession, area: Bounds, f: &(dyn Fn(i32, i32, &mut [Px]) + Sync)) -> Result<(), String> {
        let area = area.intersect(self.canvas);
        if area.is_empty() {
            return Ok(());
        }
        let idx = self.index(session)?;
        if self.plane == Plane::Mask {
            let mask = &mut session.doc.layers[idx].mask;
            if mask.w as usize != self.canvas.w() || mask.h as usize != self.canvas.h() {
                return Err("The layer mask changed during the stroke".into());
            }
            let w = mask.w as usize;
            mask.data[area.y0 as usize * w..area.y1 as usize * w].par_chunks_mut(w).enumerate().for_each(|(j, row)| {
                let mut px = vec![CLEAR; area.w()];
                f(area.y0 + j as i32, area.x0, &mut px);
                for (o, p) in row[area.x0 as usize..area.x1 as usize].iter_mut().zip(px) {
                    *o = to_byte(luma([p[0], p[1], p[2]]));
                }
            });
            self.written = self.written.union(area);
            return Ok(());
        }
        let mut b = layer_bounds(&session.doc.layers[idx]);
        if !b.covers(area) && !self.alpha_lock {
            let least = if self.deep { f32::MIN_POSITIVE } else { 0.5 / 255.0 };
            let visible = (area.y0..area.y1).into_par_iter().any(|y| {
                let mut px = vec![CLEAR; area.w()];
                f(y, area.x0, &mut px);
                px.iter().enumerate().any(|(i, p)| p[3] >= least && !b.contains(area.x0 + i as i32, y))
            });
            if visible {
                self.grow(session, idx, b.union(area.grow(GROW_MARGIN).intersect(self.canvas)))?;
                b = layer_bounds(&session.doc.layers[idx]);
            }
        }
        let area = area.intersect(b);
        if area.is_empty() {
            return Ok(());
        }
        let stride = b.w() * 4;
        let (top, bottom) = ((area.y0 - b.y0) as usize * stride, (area.y1 - b.y0) as usize * stride);
        let (left, right) = ((area.x0 - b.x0) as usize * 4, (area.x1 - b.x0) as usize * 4);
        let bytes = session.doc.layers[idx].pixels.data.get_mut(top..bottom).ok_or("The layer has not enough pixel data")?;
        let row = |j: usize| {
            let mut px = vec![CLEAR; area.w()];
            f(area.y0 + j as i32, area.x0, &mut px);
            px
        };
        let set_bytes = |line: &mut [u8], px: &[Px]| {
            for (o, p) in line[left..right].chunks_exact_mut(4).zip(px) {
                o.copy_from_slice(&[to_byte(p[0]), to_byte(p[1]), to_byte(p[2]), to_byte(p[3])]);
            }
        };
        if self.deep {
            let deep = session.v5.deep.layers.get_mut(&self.layer_id).ok_or("The layer has no high-precision pixels any more")?;
            let values = Arc::make_mut(&mut deep.rgba).get_mut(top..bottom).ok_or("The layer has not enough pixel data")?;
            // The curve and its inverse do not give the same bits. A value that the tool did not change thus comes from
            // the old pixels.
            let (before, light) = (&self.before, self.before.without_curve());
            bytes.par_chunks_mut(stride).zip(values.par_chunks_mut(stride)).enumerate().for_each(|(j, (line, deep_line))| {
                let px = row(j);
                set_bytes(line, &px);
                let (mut old, mut exact) = (Vec::new(), Vec::new());
                if let Some(light) = &light {
                    (old, exact) = (vec![CLEAR; px.len()], vec![CLEAR; px.len()]);
                    before.read_row(area.y0 + j as i32, area.x0, &mut old);
                    light.read_row(area.y0 + j as i32, area.x0, &mut exact);
                }
                for (i, (o, p)) in deep_line[left..right].chunks_exact_mut(4).zip(&px).enumerate() {
                    let c = match (old.get(i), exact.get(i)) {
                        (Some(old), Some(exact)) => {
                            let v = |k: usize| if p[k] == old[k] { exact[k] } else { decode(p[k]) };
                            [v(0), v(1), v(2), p[3]]
                        }
                        // A 16-bit channel has no values above 1.
                        _ => p.map(|v| v.clamp(0.0, 1.0)),
                    };
                    o.copy_from_slice(&c.map(|v| if v.is_finite() { v } else { 0.0 }));
                }
            });
        } else {
            bytes.par_chunks_mut(stride).enumerate().for_each(|(j, line)| set_bytes(line, &row(j)));
        }
        self.written = self.written.union(area);
        Ok(())
    }

    fn grow(&mut self, session: &mut StudioSession, idx: usize, to: Bounds) -> Result<(), String> {
        let layer = &mut session.doc.layers[idx];
        let from = layer_bounds(layer);
        if to.w() > MAX_DIM as usize || to.h() > MAX_DIM as usize {
            return Err(format!("The layer cannot grow to {} x {} pixels. The maximum is {MAX_DIM}.", to.w(), to.h()));
        }
        layer.pixels = moved(&layer.pixels, from, to);
        layer.offset_x = to.x0;
        layer.offset_y = to.y0;
        if self.deep
            && let Some(d) = session.v5.deep.layers.get_mut(&self.layer_id)
        {
            *d = moved_deep(d, from, to);
        }
        Ok(())
    }

    /// Ends the tool. If pixels changed, adds one undo step.
    pub fn commit(self, session: &mut StudioSession, label: &str) -> Result<Change, String> {
        let idx = self.index(session)?;
        match &self.old {
            Old::Mask { mask } => {
                let old_view = &self.before;
                let new = std::mem::replace(&mut session.doc.layers[idx].mask, mask.clone_mask());
                let change = count_changes(
                    self.written,
                    |y, row| old_view.read_row(y, self.written.x0, row),
                    |y, row| {
                        for (i, o) in row.iter_mut().enumerate() {
                            let v = BYTE[new.get((self.written.x0 + i as i32) as u32, y as u32) as usize];
                            *o = [v, v, v, 1.0];
                        }
                    },
                );
                if change.pixels > 0 {
                    session.push_history(label);
                    session.doc.layers[idx].mask = new;
                    session.dirty = true;
                }
                Ok(change)
            }
            Old::Pixels { surface, x, y, deep } => {
                let old_bounds = Bounds::sized(*x, *y, surface.w, surface.h);
                let layer = &mut session.doc.layers[idx];
                let mut new_bounds = layer_bounds(layer);
                let mut new = std::mem::replace(&mut layer.pixels, surface.clone_surface());
                (layer.offset_x, layer.offset_y) = (*x, *y);
                let mut new_deep = if self.deep { session.v5.deep.layers.remove(&self.layer_id) } else { None };
                if let Some(d) = deep {
                    session.v5.deep.layers.insert(self.layer_id, d.clone());
                }
                if new_bounds != old_bounds {
                    let painted = opaque_area(&new, new_deep.as_ref(), new_bounds);
                    let keep = old_bounds.union(painted);
                    if keep != new_bounds {
                        new = moved(&new, new_bounds, keep);
                        new_deep = new_deep.map(|d| moved_deep(&d, new_bounds, keep));
                        new_bounds = keep;
                    }
                }
                let after = match &new_deep {
                    Some(d) => Image::deep(new_bounds.x0, new_bounds.y0, d.clone(), self.linear),
                    None => Image::bytes(new_bounds.x0, new_bounds.y0, Arc::new(new.clone_surface())),
                };
                let x0 = self.written.x0;
                let change = count_changes(self.written, |y, row| self.before.read_row(y, x0, row), |y, row| after.read_row(y, x0, row));
                if change.pixels > 0 {
                    session.push_history(label);
                    let layer = &mut session.doc.layers[idx];
                    layer.pixels = new;
                    (layer.offset_x, layer.offset_y) = (new_bounds.x0, new_bounds.y0);
                    if let Some(d) = new_deep {
                        session.v5.deep.layers.insert(self.layer_id, d);
                    }
                    session.dirty = true;
                }
                Ok(change)
            }
        }
    }

    /// Ends the tool and sets the old content.
    pub fn cancel(self, session: &mut StudioSession) {
        let Ok(idx) = self.index(session) else { return };
        let layer = &mut session.doc.layers[idx];
        match self.old {
            Old::Mask { mask } => layer.mask = Arc::try_unwrap(mask).unwrap_or_else(|m| m.clone_mask()),
            Old::Pixels { surface, x, y, deep } => {
                drop(self.before);
                layer.pixels = Arc::try_unwrap(surface).unwrap_or_else(|s| s.clone_surface());
                (layer.offset_x, layer.offset_y) = (x, y);
                match deep {
                    Some(d) => drop(session.v5.deep.layers.insert(self.layer_id, d)),
                    None if self.deep => drop(session.v5.deep.layers.remove(&self.layer_id)),
                    None => {}
                }
            }
        }
    }
}

fn kind_name(kind: LayerKind) -> &'static str {
    match kind {
        LayerKind::Raster => "pixel",
        LayerKind::Group => "group",
        LayerKind::Adjustment => "adjustment",
        LayerKind::Fill => "fill",
        LayerKind::Text => "text",
        LayerKind::Shape => "shape",
        LayerKind::SmartObject => "smart object",
    }
}

/// Copies a surface into another rectangle of the document.
fn moved(s: &Surface, from: Bounds, to: Bounds) -> Surface {
    let mut out = Surface::blank(to.w() as u32, to.h() as u32);
    let part = from.intersect(to);
    for y in part.y0..part.y1 {
        let a = ((y - from.y0) as usize * from.w() + (part.x0 - from.x0) as usize) * 4;
        let b = ((y - to.y0) as usize * to.w() + (part.x0 - to.x0) as usize) * 4;
        let n = part.w() * 4;
        if let Some(src) = s.data.get(a..a + n) {
            out.data[b..b + n].copy_from_slice(src);
        }
    }
    out
}

fn moved_deep(d: &DeepBuffer, from: Bounds, to: Bounds) -> DeepBuffer {
    let mut out = vec![0.0f32; to.area() * 4];
    let part = from.intersect(to);
    for y in part.y0..part.y1 {
        let a = ((y - from.y0) as usize * from.w() + (part.x0 - from.x0) as usize) * 4;
        let b = ((y - to.y0) as usize * to.w() + (part.x0 - to.x0) as usize) * 4;
        let n = part.w() * 4;
        if let Some(src) = d.rgba.get(a..a + n) {
            out[b..b + n].copy_from_slice(src);
        }
    }
    DeepBuffer { w: to.w() as u32, h: to.h() as u32, rgba: Arc::new(out) }
}

/// The smallest rectangle around all pixels that are not transparent.
fn opaque_area(s: &Surface, deep: Option<&DeepBuffer>, b: Bounds) -> Bounds {
    let w = b.w();
    let visible = |i: usize| s.data.get(i * 4 + 3).is_some_and(|a| *a > 0) || deep.is_some_and(|d| d.rgba.get(i * 4 + 3).is_some_and(|a| *a > 0.0));
    (0..b.h())
        .into_par_iter()
        .map(|j| {
            let row = j * w;
            let Some(first) = (0..w).find(|i| visible(row + i)) else { return Bounds::EMPTY };
            let last = (0..w).rev().find(|i| visible(row + i)).unwrap_or(first);
            let y = b.y0 + j as i32;
            Bounds::new(b.x0 + first as i32, y, b.x0 + last as i32 + 1, y + 1)
        })
        .reduce(|| Bounds::EMPTY, Bounds::union)
}

/// Counts the pixels of `area` that differ. Two transparent pixels are equal.
fn count_changes(area: Bounds, old: impl Fn(i32, &mut [Px]) + Sync, new: impl Fn(i32, &mut [Px]) + Sync) -> Change {
    let w = area.w();
    (area.y0..area.y1)
        .into_par_iter()
        .map(|y| {
            let (mut a, mut b) = (vec![CLEAR; w], vec![CLEAR; w]);
            old(y, &mut a);
            new(y, &mut b);
            let mut c = Change::default();
            for (i, (a, b)) in a.iter().zip(&b).enumerate() {
                if a != b && (a[3] > 0.0 || b[3] > 0.0) {
                    let x = area.x0 + i as i32;
                    c.pixels += 1;
                    c.area = c.area.union(Bounds::new(x, y, x + 1, y + 1));
                }
            }
            c
        })
        .reduce(Change::default, |a, b| Change { pixels: a.pixels + b.pixels, area: a.area.union(b.area) })
}

/// The layers that a tool reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFrom {
    Current,
    CurrentAndBelow,
    All,
}

/// The names of [`SampleFrom`] in JSON, in the same order.
pub const SAMPLE_NAMES: &[&str] = &["currentLayer", "currentAndBelow", "allLayers"];

impl SampleFrom {
    pub fn from_index(i: usize) -> Self {
        [Self::Current, Self::CurrentAndBelow, Self::All][i.min(2)]
    }
}

/// The merged image of the visible layers, on the canvas. The layer with index `top` is the
/// highest layer for [`SampleFrom::CurrentAndBelow`]. With `skip_adjustments`, adjustment
/// layers have no effect.
pub fn merged(session: &mut StudioSession, from: SampleFrom, skip_adjustments: bool) -> Image {
    let top = session.active_layer_idx();
    let visible: Vec<bool> = session.doc.layers.iter().map(|l| l.flags.visible).collect();
    for (i, l) in session.doc.layers.iter_mut().enumerate() {
        let above = from == SampleFrom::CurrentAndBelow && i > top && l.kind != LayerKind::Group;
        if above || (skip_adjustments && l.kind == LayerKind::Adjustment) {
            l.flags.visible = false;
        }
    }
    let use_deep = session.bit_depth != BitDepth::U8 && !session.v5.deep.layers.is_empty();
    let image = if use_deep {
        Image::deep(0, 0, crate::studio5::compositor::composite_output_deep(session), crate::studio5::deep::is_linear(session.bit_depth))
    } else {
        Image::bytes(0, 0, Arc::new(crate::studio5::compositor::composite_output(session)))
    };
    for (l, v) in session.doc.layers.iter_mut().zip(visible) {
        l.flags.visible = v;
    }
    image
}

/// The pixels of one layer in document coordinates. `None` if the layer has no pixels.
pub fn layer_image(session: &StudioSession, id: u32) -> Option<Image> {
    let l = &session.doc.layers[session.doc.find_layer_index(id)?];
    if !l.has_pixels {
        return None;
    }
    let deep = session.v5.deep.layers.get(&id).filter(|d| d.w == l.pixels.w && d.h == l.pixels.h);
    Some(match deep {
        Some(d) => Image::deep(l.offset_x, l.offset_y, d.clone(), crate::studio5::deep::is_linear(session.bit_depth)),
        None => Image::bytes(l.offset_x, l.offset_y, Arc::new(l.pixels.clone_surface())),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    #[test]
    fn rectangles_have_exact_set_operations() {
        let a = Bounds::new(0, 0, 10, 10);
        let b = Bounds::new(5, -5, 20, 5);
        assert_eq!(a.intersect(b), Bounds::new(5, 0, 10, 5));
        assert_eq!(a.union(b), Bounds::new(0, -5, 20, 10));
        assert_eq!(a.intersect(Bounds::new(10, 0, 12, 4)), Bounds::EMPTY);
        assert_eq!(Bounds::EMPTY.union(b), b);
        assert_eq!(Bounds::new(-5, -5, 3, 4).to_rect(), Some(Rect { x: 0, y: 0, w: 3, h: 4 }));
        assert_eq!(Bounds::new(-5, -5, 0, 4).to_rect(), None);
        assert_eq!(Bounds::new(i32::MIN, 0, i32::MAX, 1).grow(5).w(), u32::MAX as usize);
    }

    #[test]
    fn the_srgb_curve_has_an_exact_inverse_beyond_the_normal_range() {
        for i in -100..500 {
            let v = i as f32 / 100.0;
            assert!((decode(encode(v)) - v).abs() < 2e-5 * (1.0 + v.abs()), "{v}");
        }
        assert!((decode(0.5) - 0.214_041).abs() < 1e-5);
        for i in 0..=255u8 {
            assert_eq!(to_byte(BYTE[i as usize]), i);
        }
        assert_eq!(to_byte(f32::NAN), 0);
    }

    fn numbered(w: u32, h: u32) -> Image {
        let mut s = Surface::blank(w, h);
        for y in 0..h {
            for x in 0..w {
                s.set_pixel(x, y, Rgba8::new((x * 20) as u8, (y * 20) as u8, 7, 255));
            }
        }
        Image::bytes(3, -2, Arc::new(s))
    }

    #[test]
    fn rows_outside_an_image_are_transparent() {
        let im = numbered(4, 4);
        let px = im.read(Bounds::new(1, -3, 9, 4));
        let at = |x: i32, y: i32| px[(y + 3) as usize * 8 + (x - 1) as usize];
        assert_eq!(at(1, 0), CLEAR);
        assert_eq!(at(3, -3), CLEAR);
        assert_eq!(at(7, 0), CLEAR);
        assert_eq!(at(3, -2), [0.0, 0.0, BYTE[7], 1.0]);
        assert_eq!(at(6, 1), [BYTE[60], BYTE[60], BYTE[7], 1.0]);
        assert_eq!(im.px(i32::MAX, i32::MIN), CLEAR);
    }

    #[test]
    fn the_cubic_filter_gives_exact_pixels_at_their_centers() {
        let im = numbered(6, 6);
        // A turn by 90 degrees around a pixel center maps centers to centers.
        let s = Sampler::affine(im.clone(), [0.0, 1.0, 0.0, -1.0, 0.0, 6.0]);
        for (x, y) in [(4, 4), (3, 5), (5, 3)] {
            let (u, v) = (y, 5 - x);
            let (a, b) = (s.px(x, y), im.px(u, v));
            assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6), "{a:?} {b:?}");
        }
        // A linear ramp stays linear between the centers.
        let half = Sampler::affine(im, [0.5, 0.0, 3.0, 0.0, 0.5, -2.0]);
        let p = half.px(5, 5);
        assert!((p[0] - 2.25 * 20.0 / 255.0).abs() < 1e-5, "{p:?}");
    }

    #[test]
    fn a_strong_reduction_keeps_the_mean_color() {
        let mut s = Surface::new(64, 64, Rgba8::black());
        for y in 0..64 {
            for x in 0..64 {
                if (x + y) % 2 == 0 {
                    s.set_pixel(x, y, Rgba8::white());
                }
            }
        }
        let small = Sampler::affine(Image::bytes(0, 0, Arc::new(s)), [8.0, 0.0, 0.0, 0.0, 8.0, 0.0]);
        for (x, y) in [(2, 2), (3, 5), (5, 4)] {
            let p = small.px(x, y);
            assert!((p[0] - 0.5).abs() < 0.01 && (p[3] - 1.0).abs() < 1e-4, "{p:?}");
        }
    }

    #[test]
    fn tiles_keep_values_and_initialize_new_tiles() {
        let mut t = Tiles::new(2);
        let area = Bounds::new(-130, 100, 131, 260);
        let data: Vec<f32> = (0..area.area() * 2).map(|i| i as f32).collect();
        t.store(area, &data, |b, v| v.fill(b.x0 as f32));
        assert_eq!(t.load(area), data);
        let mut row = [0.0; 4];
        t.read_row(100, -132, &mut row);
        assert_eq!(row, [-256.0, -256.0, -256.0, -256.0]);
        t.read_row(5000, 0, &mut row);
        assert_eq!(row, [0.0; 4]);
    }

    fn session() -> StudioSession {
        StudioSession::new_blank("t", 40, 30, Rgba8::white())
    }

    #[test]
    fn a_layer_grows_for_paint_and_shrinks_to_the_paint_at_the_end() {
        let mut s = session();
        let mut l = Layer::new_raster(0, b"small", 4, 4, Rgba8::new(9, 9, 9, 255));
        (l.offset_x, l.offset_y) = (2, 3);
        let idx = s.doc.add_layer(l);
        let mut t = Target::open(&mut s, Plane::Pixels).unwrap();
        t.render(&mut s, Bounds::new(0, 0, 40, 30), &|y, x0, row| {
            for (i, o) in row.iter_mut().enumerate() {
                let x = x0 + i as i32;
                *o = if (20..23).contains(&x) && (10..12).contains(&y) { [1.0, 0.0, 0.0, 1.0] } else { t_before(x, y) };
            }
        })
        .unwrap();
        fn t_before(x: i32, y: i32) -> Px {
            if (2..6).contains(&x) && (3..7).contains(&y) { [BYTE[9], BYTE[9], BYTE[9], 1.0] } else { CLEAR }
        }
        assert_eq!(layer_bounds(&s.doc.layers[idx]), Bounds::new(0, 0, 40, 30));
        let c = t.commit(&mut s, "Paint").unwrap();
        assert_eq!((c.pixels, c.area), (6, Bounds::new(20, 10, 23, 12)));
        let l = &s.doc.layers[idx];
        assert_eq!(layer_bounds(l), Bounds::new(2, 3, 23, 12));
        assert_eq!(l.pixels.get_pixel(18, 7), Rgba8::new(255, 0, 0, 255));
        assert_eq!(l.pixels.get_pixel(0, 0), Rgba8::new(9, 9, 9, 255));
        assert!(s.undo());
        assert_eq!(layer_bounds(&s.doc.layers[idx]), Bounds::new(2, 3, 6, 7));
    }

    #[test]
    fn a_tool_without_effect_adds_no_undo_step() {
        let mut s = session();
        s.dirty = false;
        let steps = s.past.len();
        let mut t = Target::open(&mut s, Plane::Pixels).unwrap();
        t.render(&mut s, Bounds::new(0, 0, 40, 30), &|_, _, row| row.fill([1.0; 4])).unwrap();
        assert_eq!(t.commit(&mut s, "Nothing").unwrap(), Change::default());
        assert!(!s.dirty && s.past.len() == steps);
        let mut t = Target::open(&mut s, Plane::Pixels).unwrap();
        t.render(&mut s, Bounds::new(0, 0, 40, 30), &|_, _, row| row.fill([0.0, 0.0, 0.0, 1.0])).unwrap();
        assert_eq!(s.doc.layers[0].pixels.get_pixel(1, 1), Rgba8::black());
        t.cancel(&mut s);
        assert_eq!(s.doc.layers[0].pixels.get_pixel(1, 1), Rgba8::white());
        assert!(!s.dirty && s.past.len() == steps);
    }

    #[test]
    fn locked_and_unsuitable_layers_give_an_error() {
        let mut s = session();
        s.doc.layers[0].flags.locked_pixels = true;
        assert!(Target::open(&mut s, Plane::Pixels).is_err());
        s.doc.layers[0].flags.locked_pixels = false;
        s.doc.layers[0].flags.locked_all = true;
        assert!(Target::open(&mut s, Plane::Pixels).is_err());
        assert!(Target::open(&mut s, Plane::Mask).is_err());
        s.doc.layers[0].flags.locked_all = false;
        assert!(Target::open(&mut s, Plane::Mask).err().unwrap().contains("mask"));
        s.doc.layers[0].kind = LayerKind::SmartObject;
        assert!(Target::open(&mut s, Plane::Pixels).err().unwrap().contains("smart object"));
        s.doc.layers.clear();
        assert!(Target::open(&mut s, Plane::Pixels).is_err());
    }

    #[test]
    fn high_precision_pixels_and_the_byte_copy_change_together() {
        for (depth, linear) in [(BitDepth::U16, false), (BitDepth::F32, true)] {
            let mut s = session();
            s.bit_depth = depth;
            let id = s.doc.layers[0].id;
            // The level of 16 bits that is nearest to 0.5.
            let half = if linear { decode(0.5) } else { 32768.0 / 65535.0 };
            let buf = DeepBuffer { w: 40, h: 30, rgba: Arc::new([half, half, half, 1.0].repeat(1200)) };
            crate::studio5::deep::store(&mut s, id, buf).unwrap();
            let mut t = Target::open(&mut s, Plane::Pixels).unwrap();
            assert!((t.before.px(3, 3)[0] - 0.5).abs() < 1e-5);
            t.render(&mut s, Bounds::new(0, 0, 2, 1), &|_, _, row| row.fill([0.25, 0.5, 0.75, 1.0])).unwrap();
            assert_eq!(t.commit(&mut s, "Deep").unwrap().pixels, 2);
            assert_eq!(s.doc.layers[0].pixels.get_pixel(1, 0), Rgba8::new(64, 128, 191, 255));
            let d = s.v5.deep.layer(id).unwrap();
            let want = if linear { decode(0.25) } else { 0.25 };
            assert!((d.rgba[4] - want).abs() < 1e-5, "{} {want}", d.rgba[4]);
            assert_eq!(d.rgba[8], half);
        }
    }

    #[test]
    fn pixels_without_paint_keep_their_exact_linear_values() {
        let mut s = session();
        s.bit_depth = BitDepth::F32;
        let id = s.doc.layers[0].id;
        let values = (0..1200).flat_map(|i| [i as f32 * 0.000_71, 0.3 + i as f32 * 0.001_3, 2.7 - i as f32 * 0.000_9, 1.0]).collect();
        let buf = DeepBuffer { w: 40, h: 30, rgba: Arc::new(values) };
        s.doc.layers[0].pixels = buf.to_surface(crate::studio5::deep::pixels::Transfer::Linear);
        s.v5.deep.layers.insert(id, buf.clone());
        let (all, steps) = (Bounds::new(0, 0, 40, 30), s.past.len());
        // A tool writes its complete area, also the pixels without paint.
        let mut t = Target::open(&mut s, Plane::Pixels).unwrap();
        let before = t.before.clone();
        t.render(&mut s, all, &|y, x0, row| before.read_row(y, x0, row)).unwrap();
        assert_eq!(t.commit(&mut s, "Nothing").unwrap().pixels, 0);
        assert_eq!(s.past.len(), steps);
        let mut t = Target::open(&mut s, Plane::Pixels).unwrap();
        t.render(&mut s, all, &|y, x0, row| {
            before.read_row(y, x0, row);
            if y == 4 {
                row[(7 - x0) as usize][0] = 0.5;
            }
        })
        .unwrap();
        assert_eq!(t.commit(&mut s, "Paint").unwrap().pixels, 1);
        let painted = (4 * 40 + 7) * 4;
        for (i, (a, b)) in buf.rgba.iter().zip(s.v5.deep.layers[&id].rgba.iter()).enumerate() {
            assert!(i == painted || a.to_bits() == b.to_bits(), "value {i}: {a} {b}");
        }
        assert!((s.v5.deep.layers[&id].rgba[painted] - decode(0.5)).abs() < 1e-6);
    }

    #[test]
    fn a_tool_gives_no_value_above_white_in_a_16_bit_document() {
        let mut s = session();
        s.bit_depth = BitDepth::U16;
        let id = s.doc.layers[0].id;
        let mut t = Target::open(&mut s, Plane::Pixels).unwrap();
        t.render(&mut s, Bounds::new(0, 0, 2, 1), &|_, _, row| row.fill([1.4, -0.2, f32::NAN, 1.0])).unwrap();
        t.commit(&mut s, "Heal").unwrap();
        assert_eq!(s.v5.deep.layers[&id].rgba[..4], [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(s.doc.layers[0].pixels.get_pixel(0, 0), Rgba8::new(255, 0, 0, 255));
    }

    #[test]
    fn merged_images_follow_the_sample_setting() {
        let mut s = session();
        s.doc.add_layer(Layer::new_raster(0, b"red", 40, 30, Rgba8::new(255, 0, 0, 255)));
        s.doc.add_layer(Layer::new_raster(0, b"blue", 40, 30, Rgba8::new(0, 0, 255, 255)));
        s.doc.active_layer = 1;
        assert_eq!(merged(&mut s, SampleFrom::All, false).px(5, 5), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(merged(&mut s, SampleFrom::CurrentAndBelow, false).px(5, 5), [1.0, 0.0, 0.0, 1.0]);
        assert!(s.doc.layers.iter().all(|l| l.flags.visible));
    }
}
