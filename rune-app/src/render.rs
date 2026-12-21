//! Pictures for the stage and the panels.
//!
//! The composite is calculated at most one time for each frame, when a view needs it. The stage gets only the visible
//! part of the document at the resolution of the screen, so the cost of a frame does not depend on the document size.

use std::cell::{Ref, RefMut};
use std::collections::HashMap;

use rattlecraft_engine::algo::{Histogram, compute_histogram};
use rattlecraft_engine::raster::{Mask8, Surface};
use rattlecraft_engine::studio5::compositor::update_view;
use rayon::prelude::*;
use rune::{ImageFilter, Pixels};

use crate::app::AppState;
use crate::geometry::{Rect, ViewXform};

/// The gray levels of the transparency grid, and the size of a square on the screen.
const GRID: [u8; 2] = [255, 214];
const GRID_CELL: f32 = 8.0;

/// A picture and its place on the stage.
#[derive(Clone)]
pub struct StageImage {
    pub px: Pixels,
    pub rect: Rect,
    pub filter: ImageFilter,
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
    part: Option<Part>,
    stage: Option<(StageKey, StageImage)>,
    thumbs: (u64, HashMap<u32, LayerThumb>),
    navigator: Option<(u64, Pixels)>,
    histogram: Option<(u64, Histogram)>,
    outline: Option<(StageKey, Outline)>,
    before: Option<(u64, Surface)>,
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
        if r.flat.as_ref().is_none_or(|(rev, _)| *rev != self.revision) {
            let other = match &self.override_view {
                Some(s) => Some(s.clone_surface()),
                None => crate::panels::timeline::stage_picture(self).map(|s| s.clone_surface()),
            };
            let (old, shown, part) = (r.flat.take(), r.shown.take(), r.part.take());
            let flat = match other {
                Some(s) => s,
                None => {
                    let s = self.session();
                    r.shown = Some(s.revision());
                    // A command raises the revision of the session, and a dab of a brush does not.
                    let old = old.filter(|_| shown == Some(s.revision()));
                    old.and_then(|(rev, flat)| self.follow_stroke(rev, flat, part?)).unwrap_or_else(|| s.composite_rgba())
                }
            };
            r.flat = Some((self.revision, flat));
        }
        r
    }

    /// Draws only the part that a stroke changed into the picture of the revision `rev`. `None` if other parts can be
    /// different too.
    fn follow_stroke(&self, rev: u64, mut flat: Surface, p: Part) -> Option<Surface> {
        let complete = p.from <= rev && p.to == self.revision;
        let ([x0, x1], [y0, y1]) = (p.x, p.y);
        (complete && update_view(self.session(), &mut flat, x0 as i32, y0 as i32, x1 - x0, y1 - y0)).then_some(flat)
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

    /// The visible part of the document for the stage.
    pub fn stage_image(&self, xf: &ViewXform, stage: [f32; 2]) -> Option<StageImage> {
        let key = StageKey { revision: self.revision, m: xf.m, t: xf.t, stage };
        let mut r = self.render_with_flat();
        if let Some((k, image)) = &r.stage
            && *k == key
        {
            return Some(image.clone());
        }
        let image = render_stage(&r.flat.as_ref()?.1, xf, stage)?;
        r.stage = Some((key, image.clone()));
        Some(image)
    }

    /// The red picture of the quick mask mode at the place of the document on the stage.
    pub fn mask_image(&self, xf: &ViewXform, stage: [f32; 2]) -> Option<StageImage> {
        let px = crate::tools::paint::quick_mask_picture(self)?;
        if xf.straight {
            let [w, h] = self.doc_size().map(|v| v as f32);
            let (a, b) = (xf.to_stage([0.0, 0.0]), xf.to_stage([w, h]));
            let rect = Rect { x: a[0].min(b[0]), y: a[1].min(b[1]), w: (b[0] - a[0]).abs(), h: (b[1] - a[1]).abs() };
            return Some(StageImage { px, rect, filter: ImageFilter::default() });
        }
        render_stage(&crate::tools::paint::quick_mask_surface(self), xf, stage)
    }

    /// The state before the open preview or before the last step, for the compare view. `stage` is the part at the left side.
    pub fn compare_image(&self, xf: &ViewXform, stage: [f32; 2]) -> Option<StageImage> {
        let mut r = self.render.borrow_mut();
        if r.before.as_ref().is_none_or(|(rev, _)| *rev != self.revision) {
            r.before = Some((self.revision, self.picture_before()?));
        }
        render_stage(&r.before.as_ref()?.1, xf, stage)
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

fn over(bg: u8, c: u8, a: u8) -> u8 {
    let a = a as u32;
    ((c as u32 * a + bg as u32 * (255 - a) + 127) / 255) as u8
}

fn grid_level(x: i32, y: i32, cell: i32) -> u8 {
    GRID[((x.div_euclid(cell) + y.div_euclid(cell)) & 1) as usize]
}

/// Renders the visible part. Without rotation the framework scales a crop of the document. With rotation or a mirror each
/// stage pixel is calculated.
fn render_stage(flat: &Surface, xf: &ViewXform, stage: [f32; 2]) -> Option<StageImage> {
    let part = xf.visible(stage, [flat.w, flat.h])?;
    if !xf.straight {
        return Some(render_rotated(flat, xf, stage));
    }
    // Below 50 % whole blocks of pixels become one pixel. The rest of the scale is between 0.5 and 1, where linear
    // sampling has no holes.
    let n = (0.5 / xf.zoom).ceil().max(1.0) as i32;
    let (x0, y0) = (part[0] - part[0].rem_euclid(n), part[1] - part[1].rem_euclid(n));
    let cols = (part[2] - x0 + n - 1) / n;
    let rows = (part[3] - y0 + n - 1) / n;
    let cell = ((GRID_CELL / xf.zoom / n as f32).round() as i32).max(1);
    let width = flat.w as usize;
    let mut out = vec![0u8; cols as usize * rows as usize * 4];
    out.par_chunks_mut(cols as usize * 4).enumerate().for_each(|(row, line)| {
        let sy0 = y0 + row as i32 * n;
        let sy1 = (sy0 + n).min(flat.h as i32);
        let grid_row = sy0 / n;
        if n == 1 {
            let src = &flat.data[(sy0 as usize * width + x0 as usize) * 4..];
            for (col, (o, s)) in line.chunks_exact_mut(4).zip(src.chunks_exact(4)).enumerate() {
                if s[3] == 255 {
                    o.copy_from_slice(s);
                } else {
                    let g = grid_level(x0 + col as i32, grid_row, cell);
                    o.copy_from_slice(&[over(g, s[0], s[3]), over(g, s[1], s[3]), over(g, s[2], s[3]), 255]);
                }
            }
            return;
        }
        for (col, o) in line.chunks_exact_mut(4).enumerate() {
            let sx0 = x0 + col as i32 * n;
            let sx1 = (sx0 + n).min(flat.w as i32);
            let mut sum = [0u32; 4];
            for y in sy0..sy1 {
                let at = (y as usize * width + sx0 as usize) * 4;
                for s in flat.data[at..at + (sx1 - sx0) as usize * 4].chunks_exact(4) {
                    let a = s[3] as u32;
                    sum[0] += s[0] as u32 * a;
                    sum[1] += s[1] as u32 * a;
                    sum[2] += s[2] as u32 * a;
                    sum[3] += a;
                }
            }
            let count = ((sx1 - sx0) * (sy1 - sy0)).max(1) as u32;
            let g = grid_level(sx0 / n, grid_row, cell) as u32;
            let rest = g * (255 * count - sum[3]);
            for k in 0..3 {
                o[k] = ((sum[k] + rest + 127 * count) / (255 * count)) as u8;
            }
            o[3] = 255;
        }
    });
    let a = xf.to_stage([x0 as f32, y0 as f32]);
    let b = xf.to_stage([((x0 + cols * n).min(flat.w as i32)) as f32, ((y0 + rows * n).min(flat.h as i32)) as f32]);
    Some(StageImage {
        px: Pixels::from_rgba(cols as u32, rows as u32, out),
        rect: Rect::new(a[0], a[1], b[0] - a[0], b[1] - a[1]),
        // From 200 % on, a person wants to see the single pixels.
        filter: if xf.zoom >= 2.0 || xf.zoom == 1.0 { ImageFilter::Nearest } else { ImageFilter::Linear },
    })
}

fn render_rotated(flat: &Surface, xf: &ViewXform, stage: [f32; 2]) -> StageImage {
    // Two samples for each logical pixel give smooth edges.
    let k = 2.0;
    let (w, h) = ((stage[0] * k) as usize, (stage[1] * k) as usize);
    let (fw, fh) = (flat.w as i32, flat.h as i32);
    let mut out = vec![0u8; w * h * 4];
    let steps = ((0.5 / xf.zoom).ceil() as i32).clamp(1, 8);
    out.par_chunks_mut(w * 4).enumerate().for_each(|(row, line)| {
        for (col, o) in line.chunks_exact_mut(4).enumerate() {
            let p = xf.to_doc([(col as f32 + 0.5) / k, (row as f32 + 0.5) / k]);
            if p[0] < 0.0 || p[1] < 0.0 || p[0] >= fw as f32 || p[1] >= fh as f32 {
                continue;
            }
            // The mean of a small grid around the position, so that small zoom factors have no holes.
            let mut sum = [0u32; 4];
            let mut count = 0u32;
            for j in 0..steps {
                for i in 0..steps {
                    let q = [p[0] as i32 + i - steps / 2, p[1] as i32 + j - steps / 2];
                    if q[0] >= 0 && q[1] >= 0 && q[0] < fw && q[1] < fh {
                        let s = &flat.data[(q[1] as usize * fw as usize + q[0] as usize) * 4..][..4];
                        let a = s[3] as u32;
                        for c in 0..3 {
                            sum[c] += s[c] as u32 * a;
                        }
                        sum[3] += a;
                        count += 1;
                    }
                }
            }
            let g = grid_level((col as f32 / k) as i32, (row as f32 / k) as i32, GRID_CELL as i32) as u32;
            let count = count.max(1);
            for c in 0..3 {
                o[c] = ((sum[c] + g * (255 * count - sum[3]) + 127 * count) / (255 * count)) as u8;
            }
            o[3] = 255;
        }
    });
    StageImage { px: Pixels::from_rgba(w as u32, h as u32, out), rect: Rect::new(0.0, 0.0, stage[0], stage[1]), filter: ImageFilter::Linear }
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
    use super::*;
    use crate::geometry::{DocView, Fit};
    use rattlecraft_engine::color::Rgba8;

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

    fn view(zoom: f32, center: [f32; 2]) -> ViewXform {
        DocView { zoom, center, fit: Fit::Free, ..DocView::default() }.xform([100.0, 80.0])
    }

    #[test]
    fn the_stage_gets_only_the_visible_part() {
        let s = Surface::new(400, 300, Rgba8::new(10, 20, 30, 255));
        let image = render_stage(&s, &view(4.0, [50.0, 40.0]), [100.0, 80.0]).unwrap();
        // 100 × 80 stage pixels at 400 % show 25 × 20 document pixels.
        assert!(image.rect.w <= 108.0 && image.rect.h <= 88.0, "{:?}", image.rect);
        assert!(render_stage(&s, &view(1.0, [-900.0, 0.0]), [100.0, 80.0]).is_none());
        let small = render_stage(&s, &view(0.1, [200.0, 150.0]), [100.0, 80.0]).unwrap();
        assert_eq!((small.rect.w, small.rect.h), (40.0, 30.0));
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
