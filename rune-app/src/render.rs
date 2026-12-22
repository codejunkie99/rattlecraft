//! Pictures for the stage and the panels.
//!
//! The composite is calculated at most one time for each frame, when a view needs it. The stage gets it as tiles that
//! the renderer keeps as textures. Zoom, pan and rotation only move these textures. A change of the picture sends only
//! the changed rectangle of each tile to the GPU.

use std::borrow::Cow;
use std::cell::{Ref, RefMut};
use std::collections::HashMap;

use rattlecraft_engine::algo::{Histogram, compute_histogram};
use rattlecraft_engine::raster::{Mask8, Surface};
use rattlecraft_engine::studio5::compositor::update_view;
use rayon::prelude::*;
use rune::{ImageFilter, Pixels};

use crate::app::AppState;
use crate::display;
use crate::geometry::{Rect, ViewXform};

/// The gray levels of the transparency grid, and the size of a square on the screen.
const GRID: [u8; 2] = [255, 214];
pub const GRID_CELL: f32 = 8.0;

/// The largest side of a texture. Each GPU can hold it, and all its smaller copies have whole sizes.
const TEXTURE: u32 = 2048;

/// A texture also has this many pixels of each neighbour. Smooth sampling at the edge of a tile then reads the same
/// pixels as the next tile, so that no seam appears. The renderer scales down with copies of 1/2, 1/4 and so on: 32
/// pixels are enough down to a zoom of 3 %.
const BORDER: u32 = 32;
const TILE: u32 = TEXTURE - 2 * BORDER;

/// A part of a picture that the renderer keeps as one texture.
#[derive(Clone)]
pub struct Tile {
    pub px: Pixels,
    /// The place in the document: x, y, width and height. Tiles do not overlap.
    pub at: [u32; 4],
    /// The part of the document that the texture has. It is larger than the tile where the tile has neighbours.
    pub texture: [u32; 4],
}

/// Cuts one side of a picture into tiles: the start and the length of each tile, and of its texture.
fn spans(side: u32) -> Vec<[u32; 4]> {
    if side <= TEXTURE {
        return vec![[0, side, 0, side]];
    }
    let span = |at: u32| {
        let end = (at + TILE).min(side);
        let from = at.saturating_sub(BORDER);
        [at, end - at, from, (end + BORDER).min(side) - from]
    };
    (0..side).step_by(TILE as usize).map(span).collect()
}

/// A picture for the stage.
#[derive(Clone, Default)]
pub struct Tiles {
    pub size: [u32; 2],
    pub list: Vec<Tile>,
}

impl Tiles {
    fn new(s: &Surface) -> Self {
        let mut list = Vec::new();
        for [y, h, from_y, rows] in spans(s.h) {
            for [x, w, from_x, cols] in spans(s.w) {
                let texture = [from_x, from_y, cols, rows];
                let px = Pixels::from_rgba(cols, rows, display::tile(crop(s, texture)).into_owned());
                list.push(Tile { px, at: [x, y, w, h], texture });
            }
        }
        Self { size: [s.w, s.h], list }
    }

    /// A picture of one part of a document of the size `size`. The part starts at `from`, and one pixel of the picture shows
    /// `step` x `step` pixels of the document.
    pub fn of_part(s: &Surface, from: [u32; 2], step: u32, size: [u32; 2]) -> Self {
        let mut tiles = Self { size, ..Self::new(s) };
        for t in &mut tiles.list {
            for r in [&mut t.at, &mut t.texture] {
                *r = [from[0] + r[0] * step, from[1] + r[1] * step, r[2] * step, r[3] * step];
            }
        }
        tiles
    }

    /// Takes over a new picture. The textures stay, and only the changed rectangle of each tile is sent again.
    fn update(&mut self, old: &Surface, new: &Surface) {
        if [old.w, old.h] != [new.w, new.h] || self.size != [new.w, new.h] {
            *self = Self::new(new);
            return;
        }
        for t in &self.list {
            if let Some(part) = changed(old, new, t.texture) {
                t.px.update_rects(t.texture[2], t.texture[3], &display::tile(crop(new, t.texture)), &[part]);
            }
        }
    }

    /// Sends the pixels of one rectangle again. `x` and `y` are the first position and the end in the document.
    fn send(&self, new: &Surface, x: [u32; 2], y: [u32; 2]) {
        for t in &self.list {
            // The border that a tile shares with its neighbours also needs the new pixels.
            let [tx, ty, w, h] = t.texture;
            let ([x0, x1], [y0, y1]) = ([x[0].max(tx), x[1].min(tx + w)], [y[0].max(ty), y[1].min(ty + h)]);
            if x0 < x1 && y0 < y1 {
                t.px.update_rects(w, h, &display::tile(crop(new, t.texture)), &[[x0 - tx, y0 - ty, x1 - x0, y1 - y0]]);
            }
        }
    }
}

/// The pixels of a part of a picture. A part with the full width needs no copy.
fn crop(s: &Surface, at: [u32; 4]) -> Cow<'_, [u8]> {
    let [x, y, w, h] = at.map(|v| v as usize);
    let width = s.w as usize;
    if w == width {
        return Cow::Borrowed(&s.data[y * width * 4..(y + h) * width * 4]);
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for row in y..y + h {
        out.extend_from_slice(&s.data[(row * width + x) * 4..][..w * 4]);
    }
    Cow::Owned(out)
}

/// The smallest rectangle of a part with all differences between two pictures of the same size. The position is
/// from the top left corner of the part.
fn changed(old: &Surface, new: &Surface, at: [u32; 4]) -> Option<[u32; 4]> {
    let [x, y, w, h] = at.map(|v| v as usize);
    let width = new.w as usize;
    let b = (0..h)
        .into_par_iter()
        .filter_map(|row| {
            let from = ((y + row) * width + x) * 4;
            let (a, b) = (&old.data[from..from + w * 4], &new.data[from..from + w * 4]);
            // The comparison of complete rows is fast, and most rows are equal.
            if a == b {
                return None;
            }
            let first = a.iter().zip(b).position(|(p, q)| p != q)? / 4;
            let last = a.iter().zip(b).rposition(|(p, q)| p != q)? / 4;
            Some([first, row, last + 1, row + 1])
        })
        .reduce_with(|p, q| [p[0].min(q[0]), p[1].min(q[1]), p[2].max(q[2]), p[3].max(q[3])])?;
    Some([b[0], b[1], b[2] - b[0], b[3] - b[1]].map(|v| v as u32))
}

/// From 200 % on, a person wants to see the single pixels. Below, the renderer uses smooth sampling, and it takes
/// smaller copies of the texture when it scales a picture down.
pub fn stage_filter(zoom: f32) -> ImageFilter {
    if zoom >= 2.0 || zoom == 1.0 { ImageFilter::Nearest } else { ImageFilter::Linear }
}

#[derive(Clone, Copy, PartialEq)]
struct StageKey {
    revision: u64,
    m: [f32; 4],
    t: [f32; 2],
    stage: [f32; 2],
}

#[derive(Clone)]
pub struct LayerThumb {
    pub px: Option<Pixels>,
    pub mask: Option<Pixels>,
}

/// Closed lines in document coordinates.
pub type Outline = Vec<Vec<[f32; 2]>>;

/// The part of the document that a stroke changed. All changes after the revision `from` until the revision `to` are inside.
#[derive(Clone, Copy)]
struct Part {
    from: u64,
    to: u64,
    /// The first column and row, and the ends, in pixels of the document.
    x: [u32; 2],
    y: [u32; 2],
}

#[derive(Default)]
pub struct Render {
    flat: Option<(u64, Surface)>,
    /// The revision of the session that `flat` shows. `None` if `flat` is another picture, for example a mask view.
    shown: Option<u64>,
    /// The timeline was open when `flat` was drawn. The stage shows a moment of a video only with an open timeline.
    timeline: bool,
    part: Option<Part>,
    tiles: Tiles,
    grid: Option<Pixels>,
    thumbs: (u64, HashMap<u32, LayerThumb>),
    navigator: Option<(u64, Pixels)>,
    histogram: Option<(u64, Histogram)>,
    outline: Option<(StageKey, Outline)>,
    /// The revision of the window, the tab with the revision of its history, and the picture.
    before: Option<(u64, (u64, u64), Tiles)>,
    bounds: (u64, HashMap<u32, Option<Rect>>),
}

impl AppState {
    /// The composite of the active document, as the canvas shows it.
    pub fn flat(&self) -> Ref<'_, Surface> {
        drop(self.render_with_flat());
        Ref::map(self.render.borrow(), |r| &r.flat.as_ref().expect("the line above fills it").1)
    }

    fn render_with_flat(&self) -> RefMut<'_, Render> {
        let mut r = self.render.borrow_mut();
        // A press that opens or closes the timeline does not change the document, so the revision stays.
        let other_view = std::mem::replace(&mut r.timeline, self.timeline_open) != self.timeline_open;
        if other_view {
            (r.navigator, r.histogram) = (None, None);
        }
        if other_view || r.flat.as_ref().is_none_or(|(rev, _)| *rev != self.revision) {
            let other = match &self.override_view {
                Some(s) => Some(s.clone_surface()),
                None => self.mask_picture().or_else(|| crate::panels::timeline::stage_picture(self).map(|s| s.clone_surface())),
            };
            let (mut old, shown, part) = (r.flat.take(), r.shown.take(), r.part.take());
            let session = self.session();
            // A command raises the revision of the session, and a dab of a brush does not.
            let same = other.is_none() && shown == Some(session.revision());
            if other.is_none() {
                r.shown = Some(session.revision());
            }
            let follows = match (&mut old, part) {
                (Some((rev, flat)), Some(p)) if same => self.follow_stroke(*rev, flat, p).then_some(p),
                _ => None,
            };
            let flat = match (old, follows) {
                (Some((_, flat)), Some(p)) => {
                    r.tiles.send(&flat, p.x, p.y);
                    flat
                }
                (old, _) => {
                    let flat = other.unwrap_or_else(|| session.composite_rgba());
                    match old {
                        Some((_, old)) => r.tiles.update(&old, &flat),
                        None => r.tiles = Tiles::new(&flat),
                    }
                    flat
                }
            };
            r.flat = Some((self.revision, flat));
        }
        r
    }

    /// The mask of the active layer in gray, if the person wants to see it.
    fn mask_picture(&self) -> Option<Surface> {
        let id = self.view.mask?;
        let mask = &self.active_layer().filter(|l| l.id == id && l.has_mask)?.mask;
        let [w, h] = self.doc_size();
        let mut s = Surface::blank(w, h);
        s.data.par_chunks_exact_mut(w as usize * 4).enumerate().for_each(|(y, line)| {
            for (x, p) in line.chunks_exact_mut(4).enumerate() {
                let (x, y) = (x as u32, y as u32);
                let v = if x < mask.w && y < mask.h { mask.get(x, y) } else { 0 };
                p.copy_from_slice(&[v, v, v, 255]);
            }
        });
        Some(s)
    }

    /// Draws only the part that a stroke changed into the picture of the revision `rev`. False if other parts can be
    /// different too.
    fn follow_stroke(&self, rev: u64, flat: &mut Surface, p: Part) -> bool {
        let complete = p.from <= rev && p.to == self.revision;
        let ([x0, x1], [y0, y1]) = (p.x, p.y);
        complete && update_view(self.session(), flat, x0 as i32, y0 as i32, x1 - x0, y1 - y0)
    }

    /// Reports that a stroke changed the active layer or its mask, and only in a rectangle (x, y, width, height) of the
    /// document. The next frame draws only this part. For each other change, [`AppState::touch`] is necessary.
    pub fn touch_part(&mut self, [x, y, w, h]: [u32; 4]) {
        let from = self.revision;
        self.touch();
        let to = self.revision;
        let r = self.render.get_mut();
        let new = Part { from, to, x: [x, x.saturating_add(w)], y: [y, y.saturating_add(h)] };
        r.part = Some(match r.part {
            // No frame was drawn since the last part, so the picture needs the two parts.
            Some(p) if p.to == from => {
                let join = |a: [u32; 2], b: [u32; 2]| match (a[0] < a[1], b[0] < b[1]) {
                    (true, true) => [a[0].min(b[0]), a[1].max(b[1])],
                    (true, false) => a,
                    _ => b,
                };
                Part { from: p.from, to, x: join(p.x, new.x), y: join(p.y, new.y) }
            }
            _ => new,
        });
    }

    /// The composite for the stage.
    pub fn stage_tiles(&self) -> Tiles {
        self.render_with_flat().tiles.clone()
    }

    /// Two by two squares of the transparency grid. The renderer repeats them.
    pub fn grid(&self) -> Pixels {
        let make = || Pixels::from_rgba(2, 2, [GRID[0], GRID[1], GRID[1], GRID[0]].into_iter().flat_map(|g| [g, g, g, 255]).collect());
        self.render.borrow_mut().grid.get_or_insert_with(make).clone()
    }

    /// The red picture of the quick mask mode.
    pub fn mask_tiles(&self) -> Option<Tiles> {
        let px = crate::tools::paint::quick_mask_picture(self)?;
        let [w, h] = self.doc_size();
        Some(Tiles { size: [w, h], list: vec![Tile { px, at: [0, 0, w, h], texture: [0, 0, w, h] }] })
    }

    /// The state before the open preview or before the last step, for the compare view.
    pub fn tiles_before(&self) -> Option<Tiles> {
        let mut r = self.render.borrow_mut();
        let step = (self.tab().id, self.session().revision());
        // A stroke does not change the state before the stroke, so its picture stays while the pointer moves.
        let valid = r.before.as_ref().is_some_and(|(rev, at, _)| *rev == self.revision || (*at == step && self.gesture_active()));
        if !valid {
            let before = Tiles::new(&self.picture_before()?);
            r.before = Some((self.revision, step, before));
        }
        r.before.as_ref().map(|(.., t)| t.clone())
    }

    /// The place of the visible content of a layer in the document.
    pub fn layer_bounds(&self, id: u32) -> Option<Rect> {
        let mut r = self.render.borrow_mut();
        if r.bounds.0 != self.revision {
            r.bounds = (self.revision, HashMap::new());
        }
        *r.bounds.1.entry(id).or_insert_with(|| crate::layers::bounds(&self.session().doc, id))
    }

    /// The thumbnail of a layer. During a stroke the old thumbnail stays, because a new one costs time in each frame.
    pub fn thumb(&self, layer_id: u32) -> Option<LayerThumb> {
        let mut r = self.render.borrow_mut();
        if r.thumbs.0 != self.revision && self.gesture_active() && r.thumbs.1.contains_key(&layer_id) {
            return r.thumbs.1.get(&layer_id).cloned();
        }
        if r.thumbs.0 != self.revision {
            r.thumbs = (self.revision, HashMap::new());
        }
        if let Some(t) = r.thumbs.1.get(&layer_id) {
            return Some(t.clone());
        }
        let doc = &self.session().doc;
        let layer = &doc.layers[doc.find_layer_index(layer_id)?];
        let frame = [doc.w, doc.h];
        let thumb = LayerThumb {
            px: layer.has_pixels.then(|| to_pixels(thumbnail(&layer.pixels, [layer.offset_x, layer.offset_y], frame, THUMB))),
            mask: layer.has_mask.then(|| to_pixels(mask_thumbnail(&layer.mask, frame, THUMB))),
        };
        r.thumbs.1.insert(layer_id, thumb.clone());
        Some(thumb)
    }

    /// A small picture of the complete document.
    pub fn navigator_image(&self, max: [u32; 2]) -> Option<Pixels> {
        let mut r = self.render_with_flat();
        if let Some((rev, px)) = &r.navigator
            && *rev == self.revision
        {
            return Some(px.clone());
        }
        let flat = &r.flat.as_ref()?.1;
        let k = (max[0] as f32 / flat.w as f32).min(max[1] as f32 / flat.h as f32).min(1.0);
        let size = [((flat.w as f32 * k).round() as u32).max(1), ((flat.h as f32 * k).round() as u32).max(1)];
        let px = to_pixels(thumbnail(flat, [0, 0], [flat.w, flat.h], size));
        r.navigator = Some((self.revision, px.clone()));
        Some(px)
    }

    pub fn histogram(&self) -> Ref<'_, Histogram> {
        {
            let mut r = self.render_with_flat();
            let old = r.histogram.as_ref().map(|(rev, _)| *rev);
            if old != Some(self.revision) && (old.is_none() || !self.gesture_active()) {
                let h = compute_histogram(&r.flat.as_ref().expect("filled above").1);
                r.histogram = Some((self.revision, h));
            }
        }
        Ref::map(self.render.borrow(), |r| &r.histogram.as_ref().expect("filled above").1)
    }

    /// The border of the selection in the visible part of the document. The detail follows the zoom factor.
    pub fn selection_outline(&self, xf: &ViewXform, stage: [f32; 2]) -> Outline {
        let doc = &self.session().doc;
        if !doc.has_selection {
            return Vec::new();
        }
        let key = StageKey { revision: self.revision, m: xf.m, t: xf.t, stage };
        let mut r = self.render.borrow_mut();
        if let Some((k, o)) = &r.outline
            && *k == key
        {
            return o.clone();
        }
        let Some(part) = xf.visible(stage, [doc.w, doc.h]) else { return Vec::new() };
        let block = ((1.0 / xf.zoom).ceil() as i32).max(1);
        let o = mask_outline(&doc.selection, part, block);
        r.outline = Some((key, o.clone()));
        o
    }
}

/// Thumbnails have two pixels for each logical pixel, so that they are sharp on dense screens.
const THUMB: [u32; 2] = [68, 48];

pub fn to_pixels((size, rgba): ([u32; 2], Vec<u8>)) -> Pixels {
    Pixels::from_rgba(size[0], size[1], rgba)
}

pub fn surface_pixels(s: &Surface) -> Pixels {
    Pixels::from_rgba(s.w, s.h, s.data.clone())
}

/// The place of a document inside a thumbnail of the size `size`: scale and offset.
fn frame_in(doc: [u32; 2], size: [u32; 2]) -> (f32, [f32; 2]) {
    let (dw, dh) = (doc[0].max(1) as f32, doc[1].max(1) as f32);
    let k = (size[0] as f32 / dw).min(size[1] as f32 / dh);
    (k, [(size[0] as f32 - dw * k) * 0.5, (size[1] as f32 - dh * k) * 0.5])
}

/// A small picture of a layer on the transparency grid. `offset` is the position of the layer in the document.
pub fn thumbnail(s: &Surface, offset: [i32; 2], doc: [u32; 2], size: [u32; 2]) -> ([u32; 2], Vec<u8>) {
    let (k, at) = frame_in(doc, size);
    let sample = |x: f32, y: f32| -> Option<[u8; 4]> {
        let (px, py) = (x.floor() as i32 - offset[0], y.floor() as i32 - offset[1]);
        (px >= 0 && py >= 0 && px < s.w as i32 && py < s.h as i32).then(|| {
            let i = (py as usize * s.w as usize + px as usize) * 4;
            [s.data[i], s.data[i + 1], s.data[i + 2], s.data[i + 3]]
        })
    };
    let mut out = vec![0u8; (size[0] * size[1] * 4) as usize];
    for (i, o) in out.chunks_exact_mut(4).enumerate() {
        let (x, y) = ((i as u32 % size[0]) as f32, (i as u32 / size[0]) as f32);
        let mut sum = [0u32; 4];
        let mut hits = 0u32;
        // Nine samples for each pixel are enough for a picture of this size.
        for j in 0..3 {
            for n in 0..3 {
                let d = [(x + (n as f32 + 0.5) / 3.0 - at[0]) / k, (y + (j as f32 + 0.5) / 3.0 - at[1]) / k];
                if d[0] < 0.0 || d[1] < 0.0 || d[0] >= doc[0] as f32 || d[1] >= doc[1] as f32 {
                    continue;
                }
                hits += 1;
                if let Some(c) = sample(d[0], d[1]) {
                    let a = c[3] as u32;
                    for q in 0..3 {
                        sum[q] += c[q] as u32 * a;
                    }
                    sum[3] += a;
                }
            }
        }
        if hits == 0 {
            continue;
        }
        // A darker grid than on the stage, because a small picture has no space for a frame.
        let g = if ((x as u32 / 8) + (y as u32 / 8)) % 2 == 0 { 138 } else { 107 };
        for q in 0..3 {
            o[q] = ((sum[q] + g * (255 * hits - sum[3]) + 127 * hits) / (255 * hits)) as u8;
        }
        o[3] = 255;
    }
    (size, out)
}

fn mask_thumbnail(m: &Mask8, doc: [u32; 2], size: [u32; 2]) -> ([u32; 2], Vec<u8>) {
    let (k, at) = frame_in(doc, size);
    let mut out = vec![0u8; (size[0] * size[1] * 4) as usize];
    for (i, o) in out.chunks_exact_mut(4).enumerate() {
        let d = [((i as u32 % size[0]) as f32 + 0.5 - at[0]) / k, ((i as u32 / size[0]) as f32 + 0.5 - at[1]) / k];
        if d[0] >= 0.0 && d[1] >= 0.0 && d[0] < doc[0] as f32 && d[1] < doc[1] as f32 {
            let v = if (d[0] as u32) < m.w && (d[1] as u32) < m.h { m.get(d[0] as u32, d[1] as u32) } else { 255 };
            o.copy_from_slice(&[v, v, v, 255]);
        }
    }
    (size, out)
}

/// Follows the border between selected and other pixels. `block` pixels become one step, so a small zoom factor gives
/// few points. Each line is closed and has the selected pixels on its right side.
pub fn mask_outline(m: &Mask8, part: [i32; 4], block: i32) -> Outline {
    let (x0, y0) = (part[0] - part[0].rem_euclid(block), part[1] - part[1].rem_euclid(block));
    let cols = ((part[2] - x0 + block - 1) / block).max(0) as usize;
    let rows = ((part[3] - y0 + block - 1) / block).max(0) as usize;
    if cols == 0 || rows == 0 {
        return Vec::new();
    }
    // A frame of empty cells around the area closes the lines at the edges.
    let w = cols + 2;
    let mut cells = vec![false; w * (rows + 2)];
    for r in 0..rows {
        let y = (y0 + r as i32 * block + block / 2).min(m.h as i32 - 1);
        for c in 0..cols {
            let x = (x0 + c as i32 * block + block / 2).min(m.w as i32 - 1);
            cells[(r + 1) * w + c + 1] = m.get(x as u32, y as u32) > 127;
        }
    }
    // Four bits for each corner: a border step that starts here and goes right, down, left or up.
    let corners = w + 1;
    let mut steps = vec![0u8; corners * (rows + 3)];
    for r in 0..rows + 2 {
        for c in 0..w {
            if !cells[r * w + c] {
                continue;
            }
            let at = r * corners + c;
            if !cells[(r - 1) * w + c] {
                steps[at] |= 1;
            }
            if !cells[r * w + c + 1] {
                steps[at + 1] |= 2;
            }
            if !cells[(r + 1) * w + c] {
                steps[at + corners + 1] |= 4;
            }
            if !cells[r * w + c - 1] {
                steps[at + corners] |= 8;
            }
        }
    }
    let point = |i: usize| -> [f32; 2] {
        let (c, r) = ((i % corners) as i32 - 1, (i / corners) as i32 - 1);
        [(x0 + c * block).clamp(0, m.w as i32) as f32, (y0 + r * block).clamp(0, m.h as i32) as f32]
    };
    let mut out = Vec::new();
    for start in 0..steps.len() {
        while steps[start] != 0 {
            let mut line = vec![point(start)];
            let (mut at, mut dir) = (start, steps[start].trailing_zeros() as usize);
            loop {
                steps[at] &= !(1 << dir);
                at = match dir {
                    0 => at + 1,
                    1 => at + corners,
                    2 => at - 1,
                    _ => at - corners,
                };
                if at == start {
                    break;
                }
                // At a corner that two areas share, turn right, so that the areas stay separate.
                let next = [(dir + 1) % 4, dir, (dir + 3) % 4].into_iter().find(|d| steps[at] & (1 << d) != 0);
                let Some(next) = next else { break };
                if next != dir {
                    line.push(point(at));
                }
                dir = next;
            }
            out.push(line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::panels::timeline;
    use rattlecraft_engine::color::Rgba8;
    use rattlecraft_engine::studio5::motion::model::Timeline;
    use rattlecraft_engine::studio5::motion::time::SECOND;

    fn mask(w: u32, h: u32, inside: impl Fn(u32, u32) -> bool) -> Mask8 {
        let mut m = Mask8::new(w, h, 0);
        for y in 0..h {
            for x in 0..w {
                if inside(x, y) {
                    m.set(x, y, 255);
                }
            }
        }
        m
    }

    #[test]
    fn the_outline_of_a_rectangle_has_four_corners() {
        let m = mask(20, 10, |x, y| (3..9).contains(&x) && (2..7).contains(&y));
        let o = mask_outline(&m, [0, 0, 20, 10], 1);
        assert_eq!(o, vec![vec![[3.0, 2.0], [9.0, 2.0], [9.0, 7.0], [3.0, 7.0]]]);
        // The complete mask: the border of the document.
        let all = mask(20, 10, |_, _| true);
        assert_eq!(mask_outline(&all, [0, 0, 20, 10], 1), vec![vec![[0.0, 0.0], [20.0, 0.0], [20.0, 10.0], [0.0, 10.0]]]);
    }

    #[test]
    fn holes_and_shared_corners_give_separate_lines() {
        let ring = mask(12, 12, |x, y| (2..10).contains(&x) && (2..10).contains(&y) && !((4..8).contains(&x) && (4..8).contains(&y)));
        assert_eq!(mask_outline(&ring, [0, 0, 12, 12], 1).len(), 2);
        let corners = mask(8, 8, |x, y| (x < 4) == (y < 4));
        let o = mask_outline(&corners, [0, 0, 8, 8], 1);
        assert_eq!(o.len(), 2, "{o:?}");
        assert!(o.iter().all(|l| l.len() == 4));
    }

    #[test]
    fn tiles_cover_the_picture_and_share_the_pixels_at_their_edges() {
        let (w, h) = (2 * TILE + 10, 3);
        let mut s = Surface::new(w, h, Rgba8::new(0, 0, 0, 255));
        let color = |x: u32| [(x % 251) as u8, (x / 251) as u8];
        for (i, p) in s.data.chunks_exact_mut(4).enumerate() {
            p[..2].copy_from_slice(&color(i as u32 % w));
        }
        let tiles = Tiles::new(&s).list;
        assert_eq!(tiles.iter().map(|t| t.at).collect::<Vec<_>>(), [[0, 0, TILE, h], [TILE, 0, TILE, h], [2 * TILE, 0, 10, h]]);
        assert!(tiles.iter().all(|t| t.texture[2] <= TEXTURE));
        let pixel = |t: &Tile, x: u32| crop(&s, t.texture)[(x - t.texture[0]) as usize * 4..][..2].to_vec();
        for pair in tiles.windows(2) {
            let edge = pair[1].at[0];
            // The last tile is narrower than a border.
            for x in edge - BORDER..(edge + BORDER).min(w) {
                assert_eq!(pixel(&pair[0], x), color(x), "left texture, column {x}");
                assert_eq!(pixel(&pair[1], x), color(x), "right texture, column {x}");
            }
        }
    }

    #[test]
    fn a_picture_of_the_size_of_a_texture_is_one_tile() {
        assert_eq!(spans(TEXTURE), [[0, TEXTURE, 0, TEXTURE]]);
        assert_eq!(spans(TEXTURE + 1).len(), 2);
    }

    #[test]
    fn only_the_changed_rectangle_of_a_tile_is_sent() {
        let old = Surface::new(40, 30, Rgba8::new(10, 20, 30, 255));
        let mut new = old.clone_surface();
        for (x, y) in [(12, 4), (20, 9)] {
            new.data[(y * 40 + x) * 4 + 1] = 200;
        }
        assert_eq!(changed(&old, &new, [0, 0, 40, 30]), Some([12, 4, 9, 6]));
        assert_eq!(changed(&old, &new, [16, 0, 24, 30]), Some([4, 9, 1, 1]));
        assert_eq!(changed(&old, &new, [0, 10, 40, 20]), None);
    }

    #[test]
    fn the_stage_follows_the_timeline_when_it_opens_and_closes() {
        let mut st = AppState::new(true);
        let id = timeline::sample(&mut st);
        if let Timeline::Video(v) = &mut st.session_mut().v5.motion.timeline {
            // The layer appears after the playhead. The document alone does not know this.
            Arc::make_mut(v.clips.get_mut(&id).unwrap()).start = 3 * SECOND;
        }
        st.touch();
        let moment = timeline::stage_picture(&st).expect("a clip that starts later needs its own picture").data.clone();
        let document = st.session().composite_rgba().data;
        assert!(moment != document);
        for _ in 0..2 {
            assert!(st.flat().data == moment, "the timeline is open");
            // The button of the timeline changes only this value.
            st.timeline_open = false;
            assert!(st.flat().data == document, "the timeline is closed");
            st.timeline_open = true;
        }
    }

    #[test]
    fn a_thumbnail_keeps_the_proportions_and_the_position_of_the_layer() {
        let s = Surface::new(10, 10, Rgba8::new(200, 0, 0, 255));
        let (size, px) = thumbnail(&s, [50, 0], [100, 100], [48, 24]);
        assert_eq!(size, [48, 24]);
        let at = |x: usize, y: usize| &px[(y * 48 + x) * 4..][..4];
        assert_eq!(at(2, 12)[3], 0, "outside of the document");
        assert_eq!(at(24, 1), [200, 0, 0, 255], "the layer starts at 50 of 100");
        assert_ne!(at(14, 12)[0], 200, "no layer pixels: the grid is visible");
    }
}
