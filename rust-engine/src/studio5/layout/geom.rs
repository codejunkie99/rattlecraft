//! Rectangles in document coordinates, the layer tree, and the bounds of layers.

use std::collections::{HashMap, HashSet};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::rt_core::doc::{Document, Layer, LayerKind, ShapeKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::rt_core::vector::rasterize_shape;
use crate::session::StudioSession;

/// Largest distance of an object from the origin of the canvas, in pixels.
pub const MAX_POS: i32 = 1_000_000;

/// A rectangle with edges on whole pixels. It can be outside the canvas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl IRect {
    pub const fn new(x: i32, y: i32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    /// The canvas of a document.
    pub fn canvas(doc: &Document) -> Self {
        Self::new(0, 0, doc.w, doc.h)
    }

    /// The rectangle between four edges. `None` if it has no area.
    pub fn from_edges(left: i64, top: i64, right: i64, bottom: i64) -> Option<Self> {
        if right <= left || bottom <= top {
            return None;
        }
        let pos = |v: i64| v.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        let len = |v: i64| v.clamp(1, u32::MAX as i64) as u32;
        Some(Self::new(pos(left), pos(top), len(right - left), len(bottom - top)))
    }

    pub fn left(self) -> i64 {
        self.x as i64
    }

    pub fn top(self) -> i64 {
        self.y as i64
    }

    pub fn right(self) -> i64 {
        self.x as i64 + self.w as i64
    }

    pub fn bottom(self) -> i64 {
        self.y as i64 + self.h as i64
    }

    pub fn area(self) -> u64 {
        self.w as u64 * self.h as u64
    }

    pub fn union(self, o: Self) -> Self {
        Self::from_edges(
            self.left().min(o.left()),
            self.top().min(o.top()),
            self.right().max(o.right()),
            self.bottom().max(o.bottom()),
        )
        .unwrap_or(self)
    }

    pub fn intersect(self, o: Self) -> Option<Self> {
        Self::from_edges(
            self.left().max(o.left()),
            self.top().max(o.top()),
            self.right().min(o.right()),
            self.bottom().min(o.bottom()),
        )
    }

    pub fn contains(self, o: Self) -> bool {
        self.left() <= o.left() && self.top() <= o.top() && self.right() >= o.right() && self.bottom() >= o.bottom()
    }

    pub fn contains_point(self, x: f64, y: f64) -> bool {
        x >= self.x as f64 && y >= self.y as f64 && x < self.right() as f64 && y < self.bottom() as f64
    }

    pub fn translate(self, dx: i32, dy: i32) -> Self {
        Self::new(self.x.saturating_add(dx), self.y.saturating_add(dy), self.w, self.h)
    }

    pub fn json(self) -> Value {
        json!({"x": self.x, "y": self.y, "width": self.w, "height": self.h})
    }
}

/// A rectangle with fractional edges, for the pointer and for snapping.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct RectF {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl RectF {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(self) -> f64 {
        self.y + self.h
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.w.is_finite() && self.h.is_finite()
    }
}

impl From<IRect> for RectF {
    fn from(r: IRect) -> Self {
        Self::new(r.x as f64, r.y as f64, r.w as f64, r.h as f64)
    }
}

/// The parent and child relations of the layers.
///
/// A damaged file can name a parent that does not exist, or it can contain a cycle of
/// parents. A layer with such a parent counts as a layer at the root.
pub struct Tree<'a> {
    pub doc: &'a Document,
    index: HashMap<u32, usize>,
}

impl<'a> Tree<'a> {
    pub fn new(doc: &'a Document) -> Self {
        let mut index = HashMap::with_capacity(doc.layers.len());
        for (i, l) in doc.layers.iter().enumerate() {
            index.entry(l.id).or_insert(i);
        }
        Self { doc, index }
    }

    pub fn index(&self, id: u32) -> Option<usize> {
        self.index.get(&id).copied()
    }

    pub fn layer(&self, id: u32) -> Option<&'a Layer> {
        self.index(id).map(|i| &self.doc.layers[i])
    }

    /// The group that contains the layer.
    pub fn parent(&self, id: u32) -> Option<u32> {
        let p = self.layer(id)?.parent_id;
        (p != 0 && p != id && self.layer(p).is_some_and(|l| l.kind == LayerKind::Group)).then_some(p)
    }

    /// All groups that contain the layer. The nearest group is first.
    pub fn ancestors(&self, id: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut cur = id;
        while let Some(p) = self.parent(cur) {
            if p == id || out.contains(&p) {
                break;
            }
            out.push(p);
            cur = p;
        }
        out
    }

    /// The direct children of a group as layer indices, in draw order. 0 is the root.
    pub fn children(&self, id: u32) -> Vec<usize> {
        let want = if id == 0 { None } else { Some(id) };
        (0..self.doc.layers.len()).filter(|&i| self.parent(self.doc.layers[i].id) == want).collect()
    }

    /// All layers inside a group as layer indices, in draw order, without the group itself.
    pub fn descendants(&self, id: u32) -> Vec<usize> {
        (0..self.doc.layers.len())
            .filter(|&i| {
                let lid = self.doc.layers[i].id;
                lid != id && self.ancestors(lid).contains(&id)
            })
            .collect()
    }

    /// True when the layer and all groups around it are visible.
    pub fn shown(&self, id: u32) -> bool {
        self.layer(id).is_some_and(|l| l.flags.visible)
            && self.ancestors(id).iter().all(|&a| self.layer(a).is_some_and(|l| l.flags.visible))
    }

    /// Removes each layer that has a group from the same list around it, so that each
    /// remaining entry can move as one unit.
    pub fn units(&self, ids: &[u32]) -> Vec<u32> {
        let set: HashSet<u32> = ids.iter().copied().collect();
        let mut seen = HashSet::new();
        ids.iter()
            .copied()
            .filter(|&id| !self.ancestors(id).iter().any(|a| set.contains(a)) && seen.insert(id))
            .collect()
    }

    pub fn name(&self, id: u32) -> String {
        self.layer(id).map(layer_name).unwrap_or_default()
    }
}

pub fn layer_name(l: &Layer) -> String {
    String::from_utf8_lossy(&l.name).into_owned()
}

/// The part of a layer that a command uses for its position and size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoundsMode {
    /// The pixels that the layer can show: alpha above 0 inside the masks.
    #[default]
    Pixels,
    /// The geometry of shapes and frames without strokes and masks. Other layers use the
    /// pixels with alpha above 0.
    Shape,
}

pub const BOUNDS_NAMES: &[&str] = &["pixels", "shape"];

impl BoundsMode {
    pub fn from_index(i: usize) -> Self {
        if i == 1 { BoundsMode::Shape } else { BoundsMode::Pixels }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

type Span = Option<(usize, usize)>;

/// The box around all samples that `span` finds. `span` returns the first and the last
/// sample of one row.
fn bounds_of_rows(h: usize, span: impl Fn(usize) -> Span + Sync) -> Option<[usize; 4]> {
    (0..h)
        .into_par_iter()
        .filter_map(|y| span(y).map(|(a, b)| [a, y, b + 1, y + 1]))
        .reduce_with(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
}

/// The first and the last pixel of a row with alpha above 0.
fn alpha_span(row: &[u8]) -> Span {
    // Blocks of 16 pixels let the compiler test empty rows with vector instructions.
    const BLOCK: usize = 64;
    let any = |c: &[u8]| c.chunks_exact(4).fold(0u8, |a, p| a | p[3]) != 0;
    let first_block = row.chunks(BLOCK).position(any)?;
    let start = first_block * BLOCK;
    let first = first_block * BLOCK / 4 + row[start..].chunks_exact(4).position(|p| p[3] != 0)?;
    let tail = row.rchunks(BLOCK).position(any)?;
    let last = row[..row.len() - tail * BLOCK].chunks_exact(4).rposition(|p| p[3] != 0)?;
    Some((first, last))
}

/// The box around all pixels with alpha above 0: left, top, right, bottom.
pub fn alpha_bounds(s: &Surface) -> Option<[usize; 4]> {
    let stride = s.w as usize * 4;
    let rows = if stride == 0 { 0 } else { (s.data.len() / stride).min(s.h as usize) };
    bounds_of_rows(rows, |y| alpha_span(&s.data[y * stride..(y + 1) * stride]))
}

/// The box around all values of a mask that are at least `min`: left, top, right, bottom.
pub fn mask_bounds(m: &Mask8, min: u8) -> Option<[usize; 4]> {
    let w = m.w as usize;
    let rows = if w == 0 { 0 } else { (m.data.len() / w).min(m.h as usize) };
    bounds_of_rows(rows, |y| {
        let row = &m.data[y * w..(y + 1) * w];
        Some((row.iter().position(|&v| v >= min)?, row.iter().rposition(|&v| v >= min)?))
    })
}

fn to_irect(b: [usize; 4], ox: i64, oy: i64) -> Option<IRect> {
    IRect::from_edges(b[0] as i64 + ox, b[1] as i64 + oy, b[2] as i64 + ox, b[3] as i64 + oy)
}

/// The masks that hide a part of the layer.
fn active_masks<'a>(session: &'a StudioSession, layer: &'a Layer) -> Vec<&'a Mask8> {
    let mut masks = Vec::new();
    if layer.has_mask && layer.flags.mask_enabled {
        masks.push(&layer.mask);
    }
    if let Some(m) = session.vector_masks.get(&layer.id) {
        masks.push(m);
    }
    masks
}

/// The visible part of a surface at `(ox, oy)` behind masks in document coordinates.
fn masked_bounds(s: &Surface, ox: i64, oy: i64, masks: &[&Mask8]) -> Option<IRect> {
    let b = alpha_bounds(s)?;
    if masks.is_empty() {
        return to_irect(b, ox, oy);
    }
    let shows = |x: usize, y: usize| {
        let (dx, dy) = (x as i64 + ox, y as i64 + oy);
        dx >= 0
            && dy >= 0
            && dx <= u32::MAX as i64
            && dy <= u32::MAX as i64
            && s.get_pixel(x as u32, y as u32).a > 0
            && masks.iter().all(|m| m.get(dx as u32, dy as u32) > 0)
    };
    let inner = bounds_of_rows(b[3] - b[1], |row| {
        let y = b[1] + row;
        let first = (b[0]..b[2]).find(|&x| shows(x, y))?;
        let last = (b[0]..b[2]).rev().find(|&x| shows(x, y))?;
        Some((first, last))
    })?;
    to_irect([inner[0], inner[1] + b[1], inner[2], inner[3] + b[1]], ox, oy)
}

/// The rectangle of a shape layer in document coordinates, without the stroke.
fn shape_rect(layer: &Layer) -> Option<IRect> {
    let s = layer.shape;
    let (x, y) = (s.x as i64 + layer.offset_x as i64, s.y as i64 + layer.offset_y as i64);
    IRect::from_edges(x, y, x + s.w as i64, y + s.h as i64)
}

/// The pixels of a shape layer, on a surface that is only as large as the shape.
fn shape_pixels(layer: &Layer) -> Option<(Surface, i64, i64)> {
    let mut s = layer.shape;
    if s.w == 0 || s.h == 0 {
        return None;
    }
    // The stroke of a line extends beyond the box of its end points.
    let pad = s.stroke_width as u32 + 3;
    let (w, h) = (s.w.checked_add(2 * pad)?, s.h.checked_add(2 * pad)?);
    if w > MAX_DIM || h > MAX_DIM {
        return None;
    }
    let origin = (s.x as i64 + layer.offset_x as i64 - pad as i64, s.y as i64 + layer.offset_y as i64 - pad as i64);
    s.x = pad as i32;
    s.y = pad as i32;
    let mut out = Surface::blank(w, h);
    rasterize_shape(&mut out, s);
    Some((out, origin.0, origin.1))
}

/// The bounds of one layer that is not a group. `None` means that the layer shows nothing,
/// or that it covers the complete canvas without a shape of its own (fill and adjustment
/// layers without a mask).
pub fn leaf_bounds(session: &StudioSession, layer: &Layer, mode: BoundsMode) -> Option<IRect> {
    // The shape of a frame is the frame itself, also when the image is smaller.
    if let Some(f) = session.v5.layout.content.frame(layer.id).filter(|_| mode == BoundsMode::Shape) {
        return Some(IRect::new(layer.offset_x, layer.offset_y, f.w, f.h));
    }
    let masks = active_masks(session, layer);
    match layer.kind {
        LayerKind::Group => None,
        LayerKind::Fill | LayerKind::Adjustment => masks
            .iter()
            .filter_map(|m| mask_bounds(m, 1).and_then(|b| to_irect(b, 0, 0)))
            .map(Some)
            .reduce(|a, b| a?.intersect(b?))
            .flatten(),
        LayerKind::Shape if !layer.has_pixels => {
            if mode == BoundsMode::Shape {
                return shape_rect(layer);
            }
            // A rectangle has the same pixels as its geometry. This is much faster for large shapes.
            let plain = matches!(layer.shape.kind, ShapeKind::Rect | ShapeKind::RoundedRect);
            let (fill, stroke) = (layer.shape.fill, layer.shape.stroke);
            if plain && masks.is_empty() && (fill.a > 0 || (stroke.a > 0 && layer.shape.stroke_width > 0)) {
                return shape_rect(layer);
            }
            match shape_pixels(layer) {
                Some((s, x, y)) => masked_bounds(&s, x, y, &masks),
                None => shape_rect(layer),
            }
        }
        _ if !layer.has_pixels => None,
        _ => {
            if mode == BoundsMode::Shape {
                return masked_bounds(&layer.pixels, layer.offset_x as i64, layer.offset_y as i64, &[]);
            }
            masked_bounds(&layer.pixels, layer.offset_x as i64, layer.offset_y as i64, &masks)
        }
    }
}

/// The bounds of a layer or a group. An artboard uses its own rectangle. A group uses its
/// visible children, or all children when none of them is visible.
pub fn layer_bounds(session: &StudioSession, tree: &Tree, id: u32, mode: BoundsMode) -> Option<IRect> {
    let layer = tree.layer(id)?;
    if layer.kind != LayerKind::Group {
        return leaf_bounds(session, layer, mode);
    }
    if let Some(r) = super::artboards::rect_of(session, tree.doc, id) {
        return Some(r);
    }
    let inside = tree.descendants(id);
    let union_of = |only_shown: bool| {
        inside
            .iter()
            .map(|&i| &tree.doc.layers[i])
            .filter(|l| !only_shown || shown_below(tree, l.id, id))
            .filter_map(|l| leaf_bounds(session, l, mode))
            .reduce(IRect::union)
    };
    union_of(true).or_else(|| union_of(false))
}

/// True when the layer and all groups between it and `top` are visible.
fn shown_below(tree: &Tree, id: u32, top: u32) -> bool {
    tree.layer(id).is_some_and(|l| l.flags.visible)
        && tree
            .ancestors(id)
            .iter()
            .take_while(|&&a| a != top)
            .all(|&a| tree.layer(a).is_some_and(|l| l.flags.visible))
}

/// The box around the selected pixels: 50 % or more, the same rule as the selection outline.
pub fn selection_bounds(doc: &Document) -> Option<IRect> {
    if !doc.has_selection {
        return None;
    }
    mask_bounds(&doc.selection, 128).and_then(|b| to_irect(b, 0, 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::studio5::layout::testkit::*;

    #[test]
    fn rectangles_have_exact_edges_and_no_overflow() {
        let a = IRect::new(-10, 5, 30, 20);
        assert_eq!((a.right(), a.bottom()), (20, 25));
        assert_eq!(a.intersect(IRect::new(0, 0, 10, 10)), Some(IRect::new(0, 5, 10, 5)));
        assert_eq!(a.intersect(IRect::new(20, 0, 10, 10)), None);
        assert_eq!(a.union(IRect::new(40, 0, 5, 5)), IRect::new(-10, 0, 55, 25));
        assert!(a.contains(IRect::new(-10, 5, 1, 1)) && !a.contains(IRect::new(-11, 5, 1, 1)));
        let far = IRect::new(i32::MAX, i32::MIN, u32::MAX, u32::MAX);
        assert_eq!(far.right(), i32::MAX as i64 + u32::MAX as i64);
        assert_eq!(far.translate(5, -5).x, i32::MAX);
        let _ = far.union(IRect::new(i32::MIN, i32::MAX, 1, 1));
        assert_eq!(IRect::from_edges(5, 0, 5, 9), None);
    }

    #[test]
    fn alpha_bounds_agree_with_the_slow_scan() {
        // Sizes below, at and above the block length, with content at each border.
        for (w, h) in [(1u32, 1u32), (15, 3), (16, 4), (17, 5), (64, 9), (130, 40)] {
            let mut s = Surface::blank(w, h);
            assert_eq!(alpha_bounds(&s), None);
            for (x, y) in [(w - 1, h - 1), (w / 2, h / 3), (0, 0)] {
                s.set_pixel(x, y, Rgba8::new(0, 0, 0, 1));
                let slow = s.opaque_bounds();
                assert_eq!(
                    alpha_bounds(&s),
                    Some([slow.x as usize, slow.y as usize, (slow.x + slow.w) as usize, (slow.y + slow.h) as usize]),
                    "{w} x {h}"
                );
            }
        }
    }

    #[test]
    fn the_tree_survives_cycles_and_missing_parents() {
        let mut s = session(100, 100);
        let a = add_group(&mut s, "a", 0);
        let b = add_group(&mut s, "b", a);
        let c = add_box(&mut s, "c", IRect::new(1, 2, 3, 4), b);
        let lost = add_box(&mut s, "lost", IRect::new(0, 0, 1, 1), 999);
        {
            let t = Tree::new(&s.doc);
            assert_eq!(t.ancestors(c), [b, a]);
            assert_eq!(t.parent(lost), None);
            assert_eq!(t.descendants(a).len(), 2);
            assert_eq!(t.units(&[c, a, c, lost]), [a, lost]);
        }
        let ia = s.doc.find_layer_index(a).unwrap();
        s.doc.layers[ia].parent_id = b;
        let t = Tree::new(&s.doc);
        assert_eq!(t.ancestors(a), [b]);
        assert_eq!(t.ancestors(c), [b, a]);
        assert!(t.descendants(a).len() <= s.doc.layers.len());
    }

    #[test]
    fn bounds_use_the_visible_pixels_and_the_masks() {
        let mut s = session(200, 100);
        let id = add_box(&mut s, "box", IRect::new(20, 30, 40, 10), 0);
        let bounds = |s: &StudioSession, m| layer_bounds(s, &Tree::new(&s.doc), id, m);
        assert_eq!(bounds(&s, BoundsMode::Pixels), Some(IRect::new(20, 30, 40, 10)));
        let i = s.doc.find_layer_index(id).unwrap();
        s.doc.layers[i].has_mask = true;
        s.doc.layers[i].mask = rect_mask(200, 100, IRect::new(50, 0, 100, 35));
        assert_eq!(bounds(&s, BoundsMode::Pixels), Some(IRect::new(50, 30, 10, 5)));
        assert_eq!(bounds(&s, BoundsMode::Shape), Some(IRect::new(20, 30, 40, 10)));
        s.vector_masks.insert(id, rect_mask(200, 100, IRect::new(0, 32, 55, 50)));
        assert_eq!(bounds(&s, BoundsMode::Pixels), Some(IRect::new(50, 32, 5, 3)));
        s.doc.layers[i].flags.mask_enabled = false;
        assert_eq!(bounds(&s, BoundsMode::Pixels), Some(IRect::new(20, 32, 35, 8)));
        s.vector_masks.insert(id, Mask8::new(200, 100, 0));
        assert_eq!(bounds(&s, BoundsMode::Pixels), None);
    }

    #[test]
    fn shape_bounds_agree_with_the_drawn_shape() {
        for kind in [
            ShapeKind::Rect,
            ShapeKind::RoundedRect,
            ShapeKind::Ellipse,
            ShapeKind::Triangle,
            ShapeKind::Polygon,
            ShapeKind::Star,
            ShapeKind::Line,
        ] {
            let mut s = session(120, 90);
            s.add_shape_layer(kind, 31, 22, 41, 33, 6);
            let id = s.doc.layers.last().unwrap().id;
            let mut drawn = Surface::blank(120, 90);
            rasterize_shape(&mut drawn, s.doc.layers.last().unwrap().shape);
            let b = drawn.opaque_bounds();
            let expected = IRect::new(b.x as i32, b.y as i32, b.w, b.h);
            assert_eq!(layer_bounds(&s, &Tree::new(&s.doc), id, BoundsMode::Pixels), Some(expected), "{kind:?}");
            assert_eq!(
                layer_bounds(&s, &Tree::new(&s.doc), id, BoundsMode::Shape),
                Some(IRect::new(31, 22, 41, 33)),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_group_uses_its_visible_children() {
        let mut s = session(200, 100);
        let g = add_group(&mut s, "g", 0);
        let a = add_box(&mut s, "a", IRect::new(10, 10, 10, 10), g);
        let b = add_box(&mut s, "b", IRect::new(50, 40, 20, 20), g);
        let bounds = |s: &StudioSession| layer_bounds(s, &Tree::new(&s.doc), g, BoundsMode::Pixels);
        assert_eq!(bounds(&s), Some(IRect::new(10, 10, 60, 50)));
        let ib = s.doc.find_layer_index(b).unwrap();
        s.doc.layers[ib].flags.visible = false;
        assert_eq!(bounds(&s), Some(IRect::new(10, 10, 10, 10)));
        let ia = s.doc.find_layer_index(a).unwrap();
        s.doc.layers[ia].flags.visible = false;
        assert_eq!(bounds(&s), Some(IRect::new(10, 10, 60, 50)), "all children count when all are hidden");
        // The visibility of the group itself does not change its bounds.
        let empty = add_group(&mut s, "empty", 0);
        assert_eq!(layer_bounds(&s, &Tree::new(&s.doc), empty, BoundsMode::Pixels), None);
    }
}
