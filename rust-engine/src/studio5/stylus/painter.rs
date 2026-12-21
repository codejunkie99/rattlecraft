//! Paints the dabs of one stroke on an image.
//!
//! The painter keeps the original pixels and the coverage of the stroke in tiles. The result
//! of each pixel depends only on these values, so the opacity limits the complete stroke, and
//! the engine can remove the last part of a stroke and paint it again.

use std::sync::Arc;

use rayon::prelude::*;

use super::brush::{PaintMode, TextureMode};
use super::dabs::Dab;
use super::mixer::MixerState;
use super::stamp::{DabTip, SPAN, Stamp, TextureMap, combine};
use super::symmetry::Map;
use super::util::{IRect, pixel_noise};
use crate::rt_core::color::{BitDepth, BlendMode, Rgba8, blend_channel, blend_rgb};
use crate::rt_core::raster::Mask8;
use crate::studio5::compositor::math::blend_color;
use crate::studio5::deep::pixels::{self as fine, Transfer, decode, encode, linear_to_8, quantize};

pub const TILE: usize = SPAN;
pub const CELLS: usize = TILE * TILE;
/// Work with fewer pixels runs on one thread, because the start of the threads takes time.
const PARALLEL: u64 = 24_000;

type Plane = Box<[f32; CELLS]>;

fn zero_plane() -> Plane {
    Box::new([0.0; CELLS])
}

/// The stroke in one tile.
#[derive(Clone)]
struct Cover {
    /// Coverage of the stroke, 0 to 1, without the opacity of the brush.
    mask: Plane,
    /// Coverage of the second tip.
    dual: Option<Plane>,
    /// Color of the stroke, for a brush that changes the color during the stroke.
    color: Option<Box<[[f32; 3]; CELLS]>>,
    /// The canvas with the paint of a mixer brush: color multiplied by alpha, and alpha.
    wet: Option<Box<[[f32; 4]; CELLS]>>,
}

struct Tile {
    /// The original pixels.
    base: Vec<u8>,
    cover: Cover,
    /// The state before the part of the stroke that is not final.
    saved: Option<Box<Cover>>,
    /// Pixels of the part that is not final, relative to the tile.
    preview: IRect,
    /// Pixels that need a new result, relative to the tile.
    dirty: IRect,
}

/// The original pixels of a layer in a document with more than 8 bits.
#[derive(Clone)]
pub struct DeepBase {
    /// RGBA with straight alpha. The size is the size of the image.
    pub rgba: Arc<Vec<f32>>,
    pub depth: BitDepth,
}

impl DeepBase {
    fn linear(&self) -> bool {
        Transfer::of(self.depth) == Transfer::Linear
    }

    /// The encoded color multiplied by alpha, and alpha. `i` is the position of the first value.
    fn premultiplied(&self, i: usize) -> Option<[f32; 4]> {
        let p = self.rgba.get(i..i + 4)?;
        let c = [p[0], p[1], p[2]].map(|v| if self.linear() { encode(v) } else { v });
        Some([c[0] * p[3], c[1] * p[3], c[2] * p[3], p[3]])
    }
}

/// How the stroke changes the pixels.
#[derive(Clone)]
pub struct Setup {
    /// Size of the image.
    pub w: usize,
    pub h: usize,
    /// 4 for RGBA, 1 for a mask.
    pub channels: usize,
    /// Document position of the first pixel of the image.
    pub origin: (i32, i32),
    /// The stroke does not paint outside this rectangle, in document pixels.
    pub clip: IRect,
    pub mode: PaintMode,
    /// Paint only in one channel of an RGBA image.
    pub component: Option<usize>,
    /// Keep the alpha of the image.
    pub alpha_lock: bool,
    /// 0 to 1.
    pub opacity: f32,
    /// Encoded color from 0 to 1. A brush with color dynamics uses the color of the dabs.
    pub color: [f32; 3],
    pub color_per_dab: bool,
    /// Texture for the complete stroke, with its depth.
    pub texture: Option<(Arc<TextureMap>, f32)>,
    pub dual: Option<TextureMode>,
    pub wet_edges: bool,
    /// The dabs mix with the canvas.
    pub wet: bool,
    /// The original values for [`Painter::composite_deep`].
    pub deep: Option<DeepBase>,
    pub seed: u32,
}

/// A dab at one position of the symmetry.
pub struct Item<'a> {
    pub stamp: Stamp,
    pub dab: &'a Dab,
    /// The dab belongs to the second tip.
    pub dual: bool,
}

pub struct Painter {
    setup: Setup,
    cols: usize,
    rows: usize,
    tiles: Vec<Option<Box<Tile>>>,
    /// The rectangle of all final dabs, in document pixels.
    touched: IRect,
    /// One color well for each copy of the symmetry, for a mixer brush.
    mixer: Option<Vec<MixerState>>,
    saved_mixer: Option<Vec<MixerState>>,
}

/// Makes the stamps of dabs for all copies of the symmetry.
pub fn items<'a>(dabs: &'a [Dab], maps: &[Map], dual: bool, clip: &IRect) -> Vec<Item<'a>> {
    let mut out = Vec::with_capacity(dabs.len() * maps.len());
    for dab in dabs {
        for m in maps {
            if let Some(stamp) = dab.stamp(m) {
                if !stamp.rect.intersect(clip).is_empty() {
                    out.push(Item { stamp, dab, dual });
                }
            }
        }
    }
    out
}

impl Painter {
    pub fn new(setup: Setup, mixer: Option<Vec<MixerState>>) -> Self {
        let (cols, rows) = (setup.w.div_ceil(TILE), setup.h.div_ceil(TILE));
        Self { cols, rows, tiles: (0..cols * rows).map(|_| None).collect(), setup, touched: IRect::default(), mixer, saved_mixer: None }
    }

    pub fn setup(&self) -> &Setup {
        &self.setup
    }

    /// The rectangle of all final dabs, in document pixels. The preview at the end of a stroke
    /// is not a part of it, because the stroke does not always go to the predicted position.
    pub fn touched(&self) -> IRect {
        self.touched
    }

    /// The part of the image in which the stroke can paint, in image pixels.
    fn area(&self) -> IRect {
        let (ox, oy) = self.setup.origin;
        self.setup.clip.shift(-ox, -oy).intersect(&IRect::new(0, 0, self.setup.w as i32, self.setup.h as i32))
    }

    /// Adds dabs to the coverage. `keep` saves the old state for [`Painter::remove_preview`].
    pub fn add(&mut self, items: &[Item], texture: Option<&TextureMap>, data: &[u8], keep: bool) {
        if self.mixer.is_some() {
            return self.add_wet(items, texture, data, keep);
        }
        let area = self.area();
        let (ox, oy) = self.setup.origin;
        let rects: Vec<IRect> = items.iter().map(|i| i.stamp.rect.shift(-ox, -oy).intersect(&area)).collect();
        let all = rects.iter().fold(IRect::default(), |a, r| if r.is_empty() { a } else { a.union(r) });
        if all.is_empty() {
            return;
        }
        if !keep {
            self.touched = self.touched.union(&all.shift(ox, oy));
        }
        let work: u64 = rects.iter().map(IRect::area).sum();
        let (cols, setup) = (self.cols, &self.setup);
        let (first, last) = (all.y0 as usize / TILE, (all.y1 as usize - 1) / TILE);
        let band = |r: usize, tiles: &mut [Option<Box<Tile>>]| {
            let (y0, y1) = ((r * TILE) as i32, ((r + 1) * TILE) as i32);
            let list: Vec<usize> = (0..items.len()).filter(|i| !rects[*i].is_empty() && rects[*i].y0 < y1 && rects[*i].y1 > y0).collect();
            if list.is_empty() {
                return;
            }
            for (c, slot) in tiles.iter_mut().enumerate() {
                let x0 = (c * TILE) as i32;
                let square = IRect::new(x0, y0, x0 + TILE as i32, y1);
                for i in &list {
                    let part = rects[*i].intersect(&square);
                    if part.is_empty() {
                        continue;
                    }
                    let tile = slot.get_or_insert_with(|| Tile::new(setup, data, c, r));
                    if keep {
                        tile.keep(&part.shift(-x0, -y0));
                    }
                    tile.dab(&items[*i], texture, &part, (x0, y0), (ox, oy));
                }
            }
        };
        let tiles = &mut self.tiles[first * cols..(last + 1) * cols];
        if work < PARALLEL {
            tiles.chunks_mut(cols).enumerate().for_each(|(r, t)| band(first + r, t));
        } else {
            tiles.par_chunks_mut(cols).enumerate().for_each(|(r, t)| band(first + r, t));
        }
    }

    /// A mixer brush reads the paint of the previous dabs, so the dabs run one after the other.
    fn add_wet(&mut self, items: &[Item], texture: Option<&TextureMap>, data: &[u8], keep: bool) {
        let area = self.area();
        let (ox, oy) = self.setup.origin;
        let Some(mut wells) = self.mixer.take() else { return };
        if keep && self.saved_mixer.is_none() {
            self.saved_mixer = Some(wells.clone());
        }
        let copies = wells.len().max(1);
        for (n, item) in items.iter().enumerate() {
            let rect = item.stamp.rect.shift(-ox, -oy).intersect(&area);
            if rect.is_empty() {
                continue;
            }
            if !keep {
                self.touched = self.touched.union(&rect.shift(ox, oy));
            }
            for r in rect.y0 as usize / TILE..=(rect.y1 as usize - 1) / TILE {
                for c in rect.x0 as usize / TILE..=(rect.x1 as usize - 1) / TILE {
                    let tile = self.tiles[r * self.cols + c].get_or_insert_with(|| Tile::new(&self.setup, data, c, r));
                    let (x0, y0) = ((c * TILE) as i32, (r * TILE) as i32);
                    let part = rect.intersect(&IRect::new(x0, y0, x0 + TILE as i32, y0 + TILE as i32)).shift(-x0, -y0);
                    if keep {
                        tile.keep(&part);
                    }
                    tile.dirty = tile.dirty.union(&part);
                }
            }
            let Some(well) = wells.get_mut(n % copies) else { continue };
            let (tiles, cols) = (&self.tiles, self.cols);
            let read = |x: i32, y: i32| -> Option<[f32; 4]> {
                if x < area.x0 || y < area.y0 || x >= area.x1 || y >= area.y1 {
                    return None;
                }
                let (x, y) = (x as usize, y as usize);
                let i = (y * self.setup.w + x) * 4;
                match &tiles[y / TILE * cols + x / TILE] {
                    Some(t) => t.cover.wet.as_ref().map(|w| w[y % TILE * TILE + x % TILE]),
                    None => match &self.setup.deep {
                        Some(d) => d.premultiplied(i),
                        None => data.get(i..i + 4).map(premultiply),
                    },
                }
            };
            well.pick_up(item, (ox, oy), read);
            for r in rect.y0 as usize / TILE..=(rect.y1 as usize - 1) / TILE {
                for c in rect.x0 as usize / TILE..=(rect.x1 as usize - 1) / TILE {
                    let Some(tile) = self.tiles[r * self.cols + c].as_mut() else { continue };
                    let Some(wet) = tile.cover.wet.as_mut() else { continue };
                    let (x0, y0) = ((c * TILE) as i32, (r * TILE) as i32);
                    let part = rect.intersect(&IRect::new(x0, y0, x0 + TILE as i32, y0 + TILE as i32));
                    let mut row = [0.0f32; TILE];
                    for y in part.y0..part.y1 {
                        let row = &mut row[..part.w()];
                        item.dab.cover_row(&item.stamp, texture, y + oy, part.x0 + ox, row);
                        let at = (y - y0) as usize * TILE + (part.x0 - x0) as usize;
                        well.deposit(item, (part.x0 + ox, y + oy), row, &mut wet[at..at + part.w()]);
                    }
                }
            }
        }
        self.mixer = Some(wells);
    }

    /// Removes the dabs that were added with `keep`.
    pub fn remove_preview(&mut self) {
        if let Some(m) = self.saved_mixer.take() {
            self.mixer = Some(m);
        }
        for t in self.tiles.iter_mut().flatten() {
            if let Some(s) = t.saved.take() {
                t.cover = *s;
                // The pixels of the preview need their old result.
                t.dirty = t.dirty.union(&std::mem::take(&mut t.preview));
            }
        }
    }

    /// Writes the result of all changed pixels into the image. The function returns the
    /// changed rectangle in document pixels.
    pub fn composite(&mut self, data: &mut [u8], selection: Option<&Mask8>) -> IRect {
        let (w, h, ch, cols) = (self.setup.w, self.setup.h, self.setup.channels, self.cols);
        let (ox, oy) = self.setup.origin;
        let mut dirty = IRect::default();
        let (mut first, mut last, mut work) = (self.rows, 0, 0u64);
        for (i, t) in self.tiles.iter().enumerate() {
            let Some(t) = t.as_ref().filter(|t| !t.dirty.is_empty()) else { continue };
            let (c, r) = (i % cols, i / cols);
            dirty = dirty.union(&t.dirty.shift((c * TILE) as i32, (r * TILE) as i32));
            (first, last) = (first.min(r), last.max(r));
            work += t.dirty.area();
        }
        let dirty = dirty.intersect(&IRect::new(0, 0, w as i32, h as i32));
        if dirty.is_empty() {
            return IRect::default();
        }
        let setup = &self.setup;
        let stride = w * ch;
        let band = |r: usize, tiles: &mut [Option<Box<Tile>>], rows: &mut [u8]| {
            for (c, t) in tiles.iter_mut().enumerate() {
                let Some(t) = t.as_mut().filter(|t| !t.dirty.is_empty()) else { continue };
                let (x0, y0) = (c * TILE, r * TILE);
                let area = t.dirty.intersect(&IRect::new(0, 0, (w - x0) as i32, (h - y0) as i32));
                t.dirty = IRect::default();
                if area.is_empty() {
                    continue;
                }
                let doc = (x0 as i32 + ox + area.x0, y0 as i32 + oy);
                for y in area.y0..area.y1 {
                    let at = y as usize * stride + (x0 + area.x0 as usize) * ch;
                    let Some(out) = rows.get_mut(at..at + area.w() * ch) else { continue };
                    t.result(setup, y as usize, area.x0 as usize, (doc.0, doc.1 + y), selection, out);
                }
            }
        };
        let tiles = &mut self.tiles[first * cols..(last + 1) * cols];
        let rows = &mut data[first * TILE * stride..((last + 1) * TILE).min(h) * stride];
        if work < PARALLEL {
            tiles.chunks_mut(cols).zip(rows.chunks_mut(TILE * stride)).enumerate().for_each(|(r, (t, d))| band(first + r, t, d));
        } else {
            tiles.par_chunks_mut(cols).zip(rows.par_chunks_mut(TILE * stride)).enumerate().for_each(|(r, (t, d))| band(first + r, t, d));
        }
        dirty.shift(ox, oy)
    }

    /// Puts the original pixels back. The result has the pixels of all tiles that the stroke
    /// changed, for [`Painter::swap`].
    pub fn restore(&self, data: &mut [u8]) -> Vec<(usize, Vec<u8>)> {
        let mut out = Vec::new();
        for (i, t) in self.tiles.iter().enumerate() {
            if let Some(t) = t {
                let mut px = t.base.clone();
                self.exchange(i, &mut px, data);
                if px != t.base {
                    out.push((i, px));
                }
            }
        }
        out
    }

    /// Writes the painted pixels again.
    pub fn swap(&self, painted: &mut [(usize, Vec<u8>)], data: &mut [u8]) {
        for (i, px) in painted {
            self.exchange(*i, px, data);
        }
    }

    fn exchange(&self, tile: usize, px: &mut [u8], data: &mut [u8]) {
        let (w, ch) = (self.setup.w, self.setup.channels);
        let (x0, y0) = (tile % self.cols * TILE, tile / self.cols * TILE);
        let n = TILE.min(w - x0) * ch;
        for (y, row) in px.chunks_exact_mut(TILE * ch).enumerate().take(TILE.min(self.setup.h - y0)) {
            let at = ((y0 + y) * w + x0) * ch;
            if let Some(d) = data.get_mut(at..at + n) {
                row[..n].swap_with_slice(d);
            }
        }
    }

    /// Paints the rectangle `rect` of the document with high precision. `out` is a copy of the
    /// pixels in [`DeepBase`], and `data` is the 8-bit image that belongs to it. A pixel
    /// without paint gets its exact old values in both images.
    pub fn composite_deep(&self, out: &mut [f32], data: &mut [u8], rect: &IRect, selection: Option<&Mask8>) {
        let s = &self.setup;
        let Some(deep) = &s.deep else { return };
        let (w, (ox, oy)) = (s.w, s.origin);
        let r = rect.shift(-ox, -oy).intersect(&IRect::new(0, 0, w as i32, s.h as i32));
        let len = w * s.h * 4;
        if r.is_empty() || s.channels != 4 || deep.rgba.len() != len || out.len() != len || data.len() != len {
            return;
        }
        let (x0, x1, top) = (r.x0 as usize, r.x1 as usize, r.y0 as usize);
        let stride = w * 4;
        let rows = top * stride..r.y1 as usize * stride;
        let line = |i: usize, out: &mut [f32], data: &mut [u8]| {
            let y = top + i;
            let base = &deep.rgba[y * stride..(y + 1) * stride];
            for c in x0 / TILE..=(x1 - 1) / TILE {
                // The other tiles have no paint, so their pixels never changed.
                let Some(t) = &self.tiles[y / TILE * self.cols + c] else { continue };
                let (a, b) = (x0.max(c * TILE), x1.min((c + 1) * TILE));
                let doc = (a as i32 + ox, y as i32 + oy);
                let part = a * 4..b * 4;
                t.result_deep(s, deep.depth, (a - c * TILE, y % TILE), doc, selection, &base[part.clone()], &mut out[part.clone()], &mut data[part]);
            }
        };
        let lines = out[rows.clone()].par_chunks_mut(stride).zip(data[rows].par_chunks_mut(stride));
        lines.with_min_len((PARALLEL as usize / r.w()).max(1)).enumerate().for_each(|(i, (o, d))| line(i, o, d));
    }

    /// Whether the stroke changed a value with high precision. The change can be too small for
    /// the 8-bit image.
    pub fn changed_deep(&self, painted: &[f32]) -> bool {
        let Some(deep) = &self.setup.deep else { return false };
        let (_, oy) = self.setup.origin;
        let stride = self.setup.w * 4;
        let row = |y: i32| (y - oy).max(0) as usize * stride;
        let rows = row(self.touched.y0)..row(self.touched.y1);
        match (deep.rgba.get(rows.clone()), painted.get(rows)) {
            (Some(a), Some(b)) => a.iter().zip(b).any(|(a, b)| a.to_bits() != b.to_bits()),
            _ => false,
        }
    }
}

fn premultiply(p: &[u8]) -> [f32; 4] {
    let a = p[3] as f32 / 255.0;
    let k = a / 255.0;
    [p[0] as f32 * k, p[1] as f32 * k, p[2] as f32 * k, a]
}

impl Tile {
    fn new(setup: &Setup, data: &[u8], c: usize, r: usize) -> Box<Self> {
        let ch = setup.channels;
        let mut base = vec![0u8; CELLS * ch];
        let (x0, y0) = (c * TILE, r * TILE);
        let n = TILE.min(setup.w - x0) * ch;
        for (y, row) in base.chunks_exact_mut(TILE * ch).enumerate().take(TILE.min(setup.h - y0)) {
            let at = ((y0 + y) * setup.w + x0) * ch;
            if let Some(d) = data.get(at..at + n) {
                row[..n].copy_from_slice(d);
            }
        }
        let wet = setup.wet.then(|| {
            let mut w = Box::new([[0.0f32; 4]; CELLS]);
            for (i, (o, p)) in w.iter_mut().zip(base.chunks_exact(4)).enumerate() {
                let (x, y) = (x0 + i % TILE, y0 + i / TILE);
                let exact = setup.deep.as_ref().filter(|_| x < setup.w && y < setup.h).and_then(|d| d.premultiplied((y * setup.w + x) * 4));
                *o = exact.unwrap_or_else(|| premultiply(p));
            }
            w
        });
        let cover = Cover {
            mask: zero_plane(),
            dual: setup.dual.map(|_| zero_plane()),
            color: setup.color_per_dab.then(|| Box::new([[0.0; 3]; CELLS])),
            wet,
        };
        Box::new(Self { base, cover, saved: None, preview: IRect::default(), dirty: IRect::default() })
    }

    /// Saves the state before the first dab of a preview.
    fn keep(&mut self, part: &IRect) {
        self.preview = self.preview.union(part);
        if self.saved.is_none() {
            self.saved = Some(Box::new(self.cover.clone()));
        }
    }

    /// Adds one dab. `part` is in image pixels, `at` is the image position of the tile.
    fn dab(&mut self, item: &Item, texture: Option<&TextureMap>, part: &IRect, at: (i32, i32), origin: (i32, i32)) {
        let dab = item.dab;
        self.dirty = self.dirty.union(&part.shift(-at.0, -at.1));
        let mut row = [0.0f32; TILE];
        let row = &mut row[..part.w()];
        let limit = if item.dual { 1.0 } else { dab.opacity };
        let flow = dab.flow;
        // The lines of bristles overlap at each step. Their coverage is a limit, so that the
        // overlap is not visible.
        let line = matches!(dab.tip, DabTip::Bristles(_));
        for y in part.y0..part.y1 {
            let texture = if item.dual { None } else { texture };
            dab.cover_row(&item.stamp, texture, y + origin.1, part.x0 + origin.0, row);
            let i = (y - at.1) as usize * TILE + (part.x0 - at.0) as usize;
            let range = i..i + part.w();
            let plane = if item.dual { self.cover.dual.as_mut() } else { Some(&mut self.cover.mask) };
            let Some(plane) = plane else { return };
            let plane = &mut plane[range.clone()];
            if let (Some(color), false) = (&mut self.cover.color, item.dual) {
                for ((m, c), k) in plane.iter_mut().zip(row.iter()).zip(&mut color[range]) {
                    if *c <= 0.0 {
                        continue;
                    }
                    *m += if line { (limit * c - *m).max(0.0) * flow } else { (limit - *m).max(0.0) * c * flow };
                    // The new paint covers the old paint with its own strength.
                    let t = (c * flow * limit / m.max(1e-6)).min(1.0);
                    for (k, n) in k.iter_mut().zip(&dab.color) {
                        *k += (n - *k) * t;
                    }
                }
            } else if line {
                for (m, c) in plane.iter_mut().zip(row.iter()) {
                    *m += (limit * c - *m).max(0.0) * flow;
                }
            } else {
                for (m, c) in plane.iter_mut().zip(row.iter()) {
                    *m += (limit - *m).max(0.0) * (c * flow);
                }
            }
        }
    }

    /// The strength of the paint for a row, with all effects of the complete stroke.
    fn strength(&self, s: &Setup, y: usize, x0: usize, doc: (i32, i32), selection: Option<&Mask8>, out: &mut [f32]) {
        let range = y * TILE + x0..y * TILE + x0 + out.len();
        if self.cover.wet.is_some() {
            out.fill(s.opacity);
        } else {
            out.copy_from_slice(&self.cover.mask[range.clone()]);
            if let (Some(mode), Some(d)) = (s.dual, &self.cover.dual) {
                for (o, d) in out.iter_mut().zip(&d[range]) {
                    *o = combine(mode, *o, *d, 1.0);
                }
            }
            if let Some((t, depth)) = &s.texture {
                let mut p = [0.0f32; TILE];
                let p = &mut p[..out.len()];
                t.row(doc.0, doc.1, p);
                for (o, p) in out.iter_mut().zip(p.iter()) {
                    *o = combine(t.mode, *o, *p, *depth);
                }
            }
            if s.wet_edges {
                for o in out.iter_mut() {
                    // Half of the paint in the middle and more paint at the edge.
                    *o = *o * 0.5 + 2.0 * *o * (1.0 - *o);
                }
            }
            for o in out.iter_mut() {
                *o *= s.opacity;
            }
        }
        if let Some(m) = selection {
            if doc.1 < 0 || doc.1 as u32 >= m.h {
                return out.fill(0.0);
            }
            let row = doc.1 as usize * m.w as usize;
            for (i, o) in out.iter_mut().enumerate() {
                let x = doc.0 + i as i32;
                let v = if x >= 0 && (x as u32) < m.w { m.data.get(row + x as usize).copied().unwrap_or(0) } else { 0 };
                *o *= v as f32 * (1.0 / 255.0);
            }
        }
    }

    /// Writes the result of a part of one row.
    fn result(&self, s: &Setup, y: usize, x0: usize, doc: (i32, i32), selection: Option<&Mask8>, out: &mut [u8]) {
        let n = out.len() / s.channels;
        let mut a = [0.0f32; TILE];
        let a = &mut a[..n];
        self.strength(s, y, x0, doc, selection, a);
        let at = y * TILE + x0;
        let base = &self.base[at * s.channels..(at + n) * s.channels];
        if let Some(wet) = &self.cover.wet {
            return wet_row(base, &wet[at..at + n], a, s.alpha_lock, out);
        }
        if s.mode == PaintMode::Blend(BlendMode::Dissolve) {
            for (i, a) in a.iter_mut().enumerate() {
                *a = (pixel_noise(doc.0 + i as i32, doc.1, s.seed) < *a) as u8 as f32;
            }
        }
        let fixed = s.color.map(|c| c * 255.0);
        let colors = self.cover.color.as_ref().map(|c| &c[at..at + n]);
        let color = |i: usize| colors.map_or(fixed, |c| c[i].map(|v| v * 255.0));
        if s.channels == 1 || s.component.is_some() {
            let k = s.component.unwrap_or(0);
            let mode = if let PaintMode::Blend(m) = s.mode { m } else { BlendMode::Normal };
            out.copy_from_slice(base);
            for (i, a) in a.iter().enumerate().filter(|a| *a.1 > 0.0) {
                let c = color(i);
                let gray = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
                let b = base[i * s.channels + k];
                let v = if plain(mode) { gray } else { blend_channel(mode, b, round8(gray)) as f32 };
                out[i * s.channels + k] = mix8(b, v, *a);
            }
            return;
        }
        let pixels = out.chunks_exact_mut(4).zip(base.chunks_exact(4)).zip(a.iter()).enumerate();
        match s.mode {
            PaintMode::Blend(m) if plain(m) => {
                for (i, ((o, b), a)) in pixels {
                    if *a <= 0.0 {
                        o.copy_from_slice(b);
                        continue;
                    }
                    over(o, b, color(i), *a, s.alpha_lock);
                }
            }
            PaintMode::Blend(m) => {
                for (i, ((o, b), a)) in pixels {
                    if *a <= 0.0 {
                        o.copy_from_slice(b);
                        continue;
                    }
                    let c = color(i);
                    let src = Rgba8::new(round8(c[0]), round8(c[1]), round8(c[2]), 255);
                    let (r, g, bl) = blend_rgb(m, Rgba8::new(b[0], b[1], b[2], 255), src);
                    // Transparent pixels get the color, opaque pixels get the mixed color.
                    let da = if s.alpha_lock { 1.0 } else { b[3] as f32 / 255.0 };
                    let mixed = [r, g, bl];
                    over(o, b, [0, 1, 2].map(|k| c[k] + (mixed[k] as f32 - c[k]) * da), *a, s.alpha_lock);
                }
            }
            PaintMode::Behind => {
                for (i, ((o, b), a)) in pixels {
                    let da = b[3] as f32 / 255.0;
                    let add = a * (1.0 - da);
                    if add <= 0.0 || s.alpha_lock {
                        o.copy_from_slice(b);
                        continue;
                    }
                    let (oa, c) = (da + add, color(i));
                    for k in 0..3 {
                        o[k] = mix8(b[k], c[k], add / oa);
                    }
                    o[3] = round8(oa * 255.0);
                }
            }
            PaintMode::Clear => {
                for (_, ((o, b), a)) in pixels {
                    let alpha = round8(b[3] as f32 * (1.0 - a));
                    if alpha == 0 && *a > 0.0 {
                        o.fill(0);
                    } else {
                        o.copy_from_slice(b);
                        o[3] = alpha;
                    }
                }
            }
        }
    }
}

impl Tile {
    /// The same as [`Tile::result`] with high precision. `at` is the position in the tile.
    #[allow(clippy::too_many_arguments)]
    fn result_deep(
        &self,
        s: &Setup,
        depth: BitDepth,
        at: (usize, usize),
        doc: (i32, i32),
        selection: Option<&Mask8>,
        base: &[f32],
        out: &mut [f32],
        bytes: &mut [u8],
    ) {
        let n = out.len() / 4;
        let mut a = [0.0f32; TILE];
        let a = &mut a[..n];
        self.strength(s, at.1, at.0, doc, selection, a);
        if self.cover.wet.is_none() && s.mode == PaintMode::Blend(BlendMode::Dissolve) {
            for (i, a) in a.iter_mut().enumerate() {
                *a = (pixel_noise(doc.0 + i as i32, doc.1, s.seed) < *a) as u8 as f32;
            }
        }
        let linear = Transfer::of(depth) == Transfer::Linear;
        let first = at.1 * TILE + at.0;
        let old8 = &self.base[first * 4..(first + n) * 4];
        let pixels = out.chunks_exact_mut(4).zip(bytes.chunks_exact_mut(4)).zip(base.chunks_exact(4).zip(old8.chunks_exact(4)));
        for (i, (((o, o8), (b, b8)), a)) in pixels.zip(a.iter()).enumerate() {
            o.copy_from_slice(b);
            o8.copy_from_slice(b8);
            if *a <= 0.0 {
                continue;
            }
            let c = |k: usize| if linear { encode(b[k]) } else { b[k] };
            let old = [c(0), c(1), c(2), b[3]];
            let Some(new) = self.mix_deep(s, old, first + i, *a, linear) else { continue };
            for k in 0..4 {
                // The curve of a 32-bit document must not change a channel without paint.
                if new[k] == old[k] {
                    continue;
                }
                let light = linear && k < 3;
                o[k] = quantize(if light { decode(new[k]) } else { new[k] }, depth);
                o8[k] = if light { linear_to_8(o[k]) } else { fine::round8(o[k]) };
            }
        }
    }

    /// Paints with the strength `a` on one pixel with encoded color. The result is empty if the
    /// pixel does not change.
    fn mix_deep(&self, s: &Setup, b: [f32; 4], i: usize, a: f32, hdr: bool) -> Option<[f32; 4]> {
        let da = b[3];
        if let Some(wet) = &self.cover.wet {
            let (w, p) = (wet[i], [b[0] * da, b[1] * da, b[2] * da, da]);
            if (0..4).all(|k| (p[k] - w[k]).abs() < 1e-6) || (s.alpha_lock && da <= 0.0) {
                return None;
            }
            let m = [0, 1, 2, 3].map(|k| p[k] + (w[k] - p[k]) * a);
            if m[3] <= 1e-6 {
                return Some([0.0; 4]);
            }
            return Some([m[0] / m[3], m[1] / m[3], m[2] / m[3], if s.alpha_lock { da } else { m[3] }]);
        }
        let c = self.cover.color.as_ref().map_or(s.color, |c| c[i]);
        if let Some(k) = s.component {
            let mode = if let PaintMode::Blend(m) = s.mode { m } else { BlendMode::Normal };
            let gray = 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
            let v = if plain(mode) { gray } else { blend_color(mode, [b[k]; 3], [gray; 3], hdr)[0] };
            let mut o = b;
            o[k] += (v - o[k]) * a;
            return Some(o);
        }
        let mix = |c: [f32; 3], t: f32, alpha: f32| Some([b[0] + (c[0] - b[0]) * t, b[1] + (c[1] - b[1]) * t, b[2] + (c[2] - b[2]) * t, alpha]);
        let over = |c: [f32; 3]| {
            if da >= 1.0 || (s.alpha_lock && da > 0.0) {
                return mix(c, a, da);
            }
            if s.alpha_lock {
                return None;
            }
            let oa = a + da * (1.0 - a);
            mix(c, a / oa, oa)
        };
        match s.mode {
            PaintMode::Blend(m) if plain(m) => over(c),
            PaintMode::Blend(m) => {
                let mixed = blend_color(m, [b[0], b[1], b[2]], c, hdr);
                let t = if s.alpha_lock { 1.0 } else { da.clamp(0.0, 1.0) };
                over([0, 1, 2].map(|k| c[k] + (mixed[k] - c[k]) * t))
            }
            PaintMode::Behind => {
                let add = a * (1.0 - da);
                if add <= 0.0 || s.alpha_lock { None } else { mix(c, add / (da + add), da + add) }
            }
            PaintMode::Clear => {
                let alpha = da * (1.0 - a);
                Some(if alpha <= 0.0 { [0.0; 4] } else { [b[0], b[1], b[2], alpha] })
            }
        }
    }
}

fn plain(m: BlendMode) -> bool {
    matches!(m, BlendMode::Normal | BlendMode::Dissolve)
}

#[inline]
fn round8(v: f32) -> u8 {
    (v + 0.5) as u8
}

#[inline]
fn mix8(b: u8, s: f32, t: f32) -> u8 {
    let b = b as f32;
    (b + (s - b) * t + 0.5) as u8
}

/// Paints one color over a pixel.
#[inline]
fn over(o: &mut [u8], b: &[u8], c: [f32; 3], a: f32, lock: bool) {
    let (t, alpha) = if b[3] == 255 || lock {
        (a, b[3])
    } else {
        let da = b[3] as f32 / 255.0;
        let oa = a + da * (1.0 - a);
        (a / oa, round8(oa * 255.0))
    };
    if lock && b[3] == 0 {
        o.copy_from_slice(b);
        return;
    }
    for k in 0..3 {
        o[k] = mix8(b[k], c[k], t);
    }
    o[3] = alpha;
}

/// Mixes the original pixels with the canvas of a mixer brush.
fn wet_row(base: &[u8], wet: &[[f32; 4]], a: &[f32], lock: bool, out: &mut [u8]) {
    for (((o, b), w), a) in out.chunks_exact_mut(4).zip(base.chunks_exact(4)).zip(wet).zip(a) {
        let p = premultiply(b);
        if (0..4).all(|k| (p[k] - w[k]).abs() < 1e-6) || *a <= 0.0 || (lock && b[3] == 0) {
            o.copy_from_slice(b);
            continue;
        }
        let m = [0, 1, 2, 3].map(|k| p[k] + (w[k] - p[k]) * a);
        if m[3] <= 1.0 / 510.0 {
            o.fill(0);
            continue;
        }
        for k in 0..3 {
            o[k] = round8((m[k] / m[3] * 255.0).min(255.0));
        }
        o[3] = if lock { b[3] } else { round8(m[3] * 255.0) };
    }
}
