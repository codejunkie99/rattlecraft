//! Changes of the canvas: growth for artboards, and new coordinates for the objects of this
//! area after another command changed the canvas.

use rayon::prelude::*;
use serde_json::{Value, json};

use super::geom::IRect;
use super::{artboards, frames, guides};
use crate::rt_core::doc::{Document, LayerKind};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;

/// The relation between the old and the new coordinates of the document. Sizes are the size
/// of the canvas before the change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CanvasMap {
    /// Each point moves by the same distance. A crop at (10, 20) has the values (-10, -20).
    Offset {
        dx: f64,
        dy: f64,
    },
    Scale {
        sx: f64,
        sy: f64,
    },
    RotateCw {
        w: u32,
        h: u32,
    },
    RotateCcw {
        w: u32,
        h: u32,
    },
    Rotate180 {
        w: u32,
        h: u32,
    },
    FlipHorizontal {
        w: u32,
    },
    FlipVertical {
        h: u32,
    },
}

impl CanvasMap {
    pub fn point(self, x: f64, y: f64) -> (f64, f64) {
        match self {
            Self::Offset { dx, dy } => (x + dx, y + dy),
            Self::Scale { sx, sy } => (x * sx, y * sy),
            Self::RotateCw { h, .. } => (h as f64 - y, x),
            Self::RotateCcw { w, .. } => (y, w as f64 - x),
            Self::Rotate180 { w, h } => (w as f64 - x, h as f64 - y),
            Self::FlipHorizontal { w } => (w as f64 - x, y),
            Self::FlipVertical { h } => (x, h as f64 - y),
        }
    }

    pub fn rect(self, r: IRect) -> IRect {
        let (ax, ay) = self.point(r.left() as f64, r.top() as f64);
        let (bx, by) = self.point(r.right() as f64, r.bottom() as f64);
        let (l, t) = (ax.min(bx).round() as i64, ay.min(by).round() as i64);
        IRect::from_edges(l, t, (ax.max(bx).round() as i64).max(l + 1), (ay.max(by).round() as i64).max(t + 1)).unwrap_or(r)
    }

    /// The direction and the position of a guide. `horizontal` is true for a horizontal guide.
    pub fn guide(self, horizontal: bool, pos: f64) -> (bool, f64) {
        let (x, y) = if horizontal { self.point(0.0, pos) } else { self.point(pos, 0.0) };
        match self {
            Self::RotateCw { .. } | Self::RotateCcw { .. } => (!horizontal, if horizontal { x } else { y }),
            _ => (horizontal, if horizontal { y } else { x }),
        }
    }

    fn is_valid(self) -> bool {
        match self {
            Self::Offset { dx, dy } => dx.is_finite() && dy.is_finite(),
            Self::Scale { sx, sy } => sx.is_finite() && sy.is_finite() && sx > 0.0 && sy > 0.0,
            _ => true,
        }
    }
}

/// Moves the guides, artboards, frames, notes, marks and the ruler origin after another
/// command changed the canvas. Call it one time after the layers have their new positions.
///
/// The caller can change `Document::guides` itself or leave it unchanged. The function finds
/// out which of the two happened.
pub fn canvas_changed(session: &mut StudioSession, map: CanvasMap) {
    if !map.is_valid() {
        return;
    }
    let content = &session.v5.layout.content;
    let moved: Vec<guides::Guide> = content
        .guides
        .iter()
        .map(|g| {
            let (horizontal, pos) = map.guide(g.horizontal, g.pos);
            guides::Guide { horizontal, pos, ..g.clone() }
        })
        .collect();
    let same = |list: &[guides::Guide]| {
        let old = guides::old_list(list);
        old.len() == session.doc.guides.len()
            && old.iter().zip(&session.doc.guides).all(|(a, b)| a.horizontal == b.horizontal && a.pos_px.abs_diff(b.pos_px) <= 1)
    };
    if same(&moved) || same(&content.guides) {
        session.v5.layout.content.guides = moved;
        guides::publish(session);
    } else {
        // The old list has other changes too. It is the newer one.
        guides::sync(session);
    }
    move_objects(session, map);
}

/// Moves everything of this area except the guides.
fn move_objects(session: &mut StudioSession, map: CanvasMap) {
    artboards::map_rects(session, map);
    frames::canvas_changed(session, map);
    let rulers = &mut session.v5.layout.view.rulers;
    if (rulers.origin_x, rulers.origin_y) != (0.0, 0.0) {
        (rulers.origin_x, rulers.origin_y) = map.point(rulers.origin_x, rulers.origin_y);
    }
    let content = &mut session.v5.layout.content;
    for n in &mut content.notes {
        (n.x, n.y) = map.point(n.x, n.y);
    }
    for m in content.counts.iter_mut().flat_map(|g| &mut g.marks) {
        (m.x, m.y) = map.point(m.x, m.y);
    }
    if let Some(r) = &mut content.ruler {
        r.map(|x, y| map.point(x, y));
    }
}

/// A larger canvas. All content moves by `(dx, dy)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Growth {
    pub dx: i32,
    pub dy: i32,
    pub w: u32,
    pub h: u32,
}

impl Growth {
    pub fn is_none(self, doc: &Document) -> bool {
        self.dx == 0 && self.dy == 0 && self.w == doc.w && self.h == doc.h
    }

    /// The part of a command result that tells the caller about the new canvas.
    pub fn report(self, out: &mut Value) {
        out["shift"] = json!([self.dx, self.dy]);
        out["canvas"] = json!([self.w, self.h]);
    }
}

/// The smallest growth that puts all rectangles inside the canvas.
pub fn plan(doc: &Document, rects: impl IntoIterator<Item = IRect>) -> Result<Growth, String> {
    let canvas = IRect::canvas(doc);
    let all = rects.into_iter().fold(canvas, IRect::union);
    let (w, h) = (all.right() - all.left(), all.bottom() - all.top());
    if w > MAX_DIM as i64 || h > MAX_DIM as i64 {
        return Err(format!("The canvas would be {w} x {h} pixels. The largest canvas is {MAX_DIM} x {MAX_DIM} pixels."));
    }
    Ok(Growth { dx: -all.x, dy: -all.y, w: w as u32, h: h as u32 })
}

/// Makes the canvas larger and moves the complete content of the document.
pub fn grow(session: &mut StudioSession, g: Growth) {
    if g.is_none(&session.doc) {
        return;
    }
    let old = (session.doc.w, session.doc.h);
    let new = (g.w, g.h);
    let shift = (g.dx, g.dy);
    for l in &mut session.doc.layers {
        if l.kind != LayerKind::Group {
            l.offset_x = l.offset_x.saturating_add(g.dx);
            l.offset_y = l.offset_y.saturating_add(g.dy);
        }
        if l.has_mask {
            l.mask = remap_mask(&l.mask, old, shift, new, true);
        }
    }
    if session.doc.has_selection {
        session.doc.selection = remap_mask(&session.doc.selection, old, shift, new, false);
    }
    for m in session.vector_masks.values_mut() {
        *m = remap_mask(m, old, shift, new, true);
    }
    for c in &mut session.alpha_channels {
        c.mask = remap_mask(&c.mask, old, shift, new, false);
    }
    for n in session.paths.iter_mut().flat_map(|p| &mut p.nodes) {
        n.x += g.dx as f32;
        n.y += g.dy as f32;
    }
    let default = |(w, h)| crate::studio_pro3::default_web_slices(w, h);
    if same_slices(&session.web_slices, &default(old)) {
        session.web_slices = default(new);
    } else {
        for s in &mut session.web_slices {
            s.x = s.x.saturating_add_signed(g.dx);
            s.y = s.y.saturating_add_signed(g.dy);
        }
    }
    let snap = &session.art_history_snap;
    if (snap.w, snap.h) == old {
        let mut larger = Surface::blank(g.w, g.h);
        copy_into(&mut larger, snap, g.dx, g.dy);
        session.art_history_snap = larger;
    }
    (session.doc.w, session.doc.h) = new;
    if shift != (0, 0) {
        let map = CanvasMap::Offset { dx: g.dx as f64, dy: g.dy as f64 };
        for guide in &mut session.v5.layout.content.guides {
            (guide.horizontal, guide.pos) = map.guide(guide.horizontal, guide.pos);
        }
        move_objects(session, map);
    }
    guides::publish(session);
}

pub fn same_slices(a: &[crate::studio_pro3::WebSlice], b: &[crate::studio_pro3::WebSlice]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a.x, a.y, a.w, a.h) == (b.x, b.y, b.w, b.h) && a.name == b.name)
}

/// Copies the pixels of `src` to `(x, y)` in `out`. Parts outside of `out` are left out.
pub fn copy_into(out: &mut Surface, src: &Surface, x: i32, y: i32) {
    let place = IRect::new(x, y, src.w, src.h);
    let Some(r) = place.intersect(IRect::new(0, 0, out.w, out.h)) else { return };
    let (stride, len) = (out.w as usize * 4, r.w as usize * 4);
    let (left, top) = ((r.x - x) as usize * 4, (r.y - y) as usize);
    let src_stride = src.w as usize * 4;
    out.data.par_chunks_mut(stride).skip(r.y as usize).take(r.h as usize).enumerate().for_each(|(i, row)| {
        let from = (top + i) * src_stride + left;
        row[r.x as usize * 4..][..len].copy_from_slice(&src.data[from..from + len]);
    });
}

/// Moves a mask that covers a canvas of the size `old` to a canvas of the size `new`.
///
/// A mask has the value 0 outside of its own size. With `repeat`, the new area gets the value
/// at the nearest edge of the old canvas, so a layer mask that shows a border still shows it.
/// Without `repeat`, the new area is 0.
pub fn remap_mask(m: &Mask8, old: (u32, u32), shift: (i32, i32), new: (u32, u32), repeat: bool) -> Mask8 {
    let mut out = Mask8::new(new.0, new.1, 0);
    let (mw, ow, oh) = (m.w as usize, old.0.max(1) as usize, old.1.max(1) as i64);
    let width = out.w as usize;
    out.data.par_chunks_mut(width).enumerate().for_each(|(y, row)| {
        let mut sy = y as i64 - shift.1 as i64;
        if repeat {
            sy = sy.clamp(0, oh - 1);
        }
        if sy < 0 || sy >= oh || sy >= m.h as i64 {
            return;
        }
        let from = sy as usize * mw;
        let Some(src) = m.data.get(from..from + mw) else { return };
        // The old canvas covers the columns `left..right` of the new row.
        let left = shift.0 as i64;
        let right = left + ow as i64;
        let (a, b) = (left.clamp(0, width as i64) as usize, right.clamp(0, width as i64) as usize);
        if repeat {
            row[..a].fill(src[0]);
            row[b.max(a)..].fill(src.get(ow - 1).copied().unwrap_or(0));
        }
        // The columns that the mask itself has.
        let end = b.min((left + mw as i64).clamp(0, width as i64) as usize);
        if a < end {
            let s = (a as i64 - left) as usize;
            row[a..end].copy_from_slice(&src[s..s + end - a]);
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::studio5::layout::testkit::*;

    /// The slow definition of `remap_mask`.
    fn expected(m: &Mask8, old: (u32, u32), shift: (i32, i32), new: (u32, u32), repeat: bool) -> Vec<u8> {
        let mut out = Vec::new();
        for y in 0..new.1 as i64 {
            for x in 0..new.0 as i64 {
                let (mut sx, mut sy) = (x - shift.0 as i64, y - shift.1 as i64);
                if repeat {
                    sx = sx.clamp(0, old.0 as i64 - 1);
                    sy = sy.clamp(0, old.1 as i64 - 1);
                }
                let inside = sx >= 0 && sy >= 0 && sx < old.0 as i64 && sy < old.1 as i64;
                out.push(if inside { m.get(sx as u32, sy as u32) } else { 0 });
            }
        }
        out
    }

    #[test]
    fn masks_move_with_the_canvas() {
        // Masks that are smaller than, equal to and larger than the canvas.
        for (mw, mh) in [(7u32, 5u32), (4, 3), (1, 1), (9, 8)] {
            let mut m = Mask8::new(mw, mh, 0);
            for (i, v) in m.data.iter_mut().enumerate() {
                *v = (i * 37 % 251) as u8 + 1;
            }
            for shift in [(0, 0), (2, 1), (-3, 0), (0, -2), (6, 4), (-20, 30), (50, -50), (i32::MAX, i32::MIN)] {
                for new in [(7, 5), (12, 9), (3, 2)] {
                    for repeat in [false, true] {
                        let out = remap_mask(&m, (7, 5), shift, new, repeat);
                        assert_eq!(out.data, expected(&m, (7, 5), shift, new, repeat), "{mw}x{mh} {shift:?} {new:?} {repeat}");
                    }
                }
            }
        }
    }

    #[test]
    fn surfaces_are_copied_with_all_offsets() {
        let mut src = Surface::blank(3, 2);
        for (i, v) in src.data.iter_mut().enumerate() {
            *v = i as u8 + 1;
        }
        for (x, y) in [(0, 0), (2, 1), (-1, -1), (4, 0), (-3, 0), (0, 5), (i32::MIN, i32::MAX)] {
            let mut out = Surface::blank(5, 4);
            copy_into(&mut out, &src, x, y);
            for oy in 0..4i64 {
                for ox in 0..5i64 {
                    let (sx, sy) = (ox - x as i64, oy - y as i64);
                    let inside = (0..3).contains(&sx) && (0..2).contains(&sy);
                    let want = if inside { src.get_pixel(sx as u32, sy as u32) } else { Rgba8::transparent() };
                    assert_eq!(out.get_pixel(ox as u32, oy as u32), want, "{x} {y}");
                }
            }
        }
    }

    #[test]
    fn maps_agree_with_the_pixel_operations() {
        // One pixel at (3, 1) of a 5 x 4 surface.
        let mut s = Surface::blank(5, 4);
        s.set_pixel(3, 1, Rgba8::white());
        let find = |s: &Surface| {
            let b = s.opaque_bounds();
            IRect::new(b.x as i32, b.y as i32, b.w, b.h)
        };
        let r = IRect::new(3, 1, 1, 1);
        assert_eq!(CanvasMap::RotateCw { w: 5, h: 4 }.rect(r), find(&s.rotate_90_cw()));
        assert_eq!(CanvasMap::RotateCcw { w: 5, h: 4 }.rect(r), find(&s.rotate_90_ccw()));
        let mut t = s.clone();
        t.rotate_180();
        assert_eq!(CanvasMap::Rotate180 { w: 5, h: 4 }.rect(r), find(&t));
        let mut t = s.clone();
        t.flip_h();
        assert_eq!(CanvasMap::FlipHorizontal { w: 5 }.rect(r), find(&t));
        let mut t = s.clone();
        t.flip_v();
        assert_eq!(CanvasMap::FlipVertical { h: 4 }.rect(r), find(&t));
        assert_eq!(CanvasMap::Scale { sx: 2.0, sy: 3.0 }.rect(r), IRect::new(6, 3, 2, 3));
        // A guide at the left edge of the pixel is at its top edge after a clockwise rotation.
        assert_eq!(CanvasMap::RotateCw { w: 5, h: 4 }.guide(false, 3.0), (true, 3.0));
        assert_eq!(CanvasMap::RotateCw { w: 5, h: 4 }.guide(true, 1.0), (false, 3.0));
        assert_eq!(CanvasMap::RotateCcw { w: 5, h: 4 }.guide(false, 3.0), (true, 2.0));
    }

    #[test]
    fn growth_moves_the_complete_document() {
        let mut s = session(40, 30);
        let id = add_box(&mut s, "a", IRect::new(5, 6, 10, 8), 0);
        let i = s.doc.find_layer_index(id).unwrap();
        s.doc.layers[i].has_mask = true;
        s.doc.layers[i].mask = rect_mask(40, 30, IRect::new(5, 6, 6, 8));
        s.vector_masks.insert(id, rect_mask(40, 30, IRect::new(0, 8, 40, 30)));
        s.doc.has_selection = true;
        s.doc.selection = Mask8::new(40, 30, 255);
        s.paths = vec![crate::pro_tools::VectorPath { name: "p".into(), nodes: vec![crate::pro_tools::BezierNode::corner(1.0, 2.0)], closed: false }];
        s.web_slices[0].name = "own".into();
        run_ok(&mut s, "view.addGuideV", json!({"pos": 5}));
        let before = s.composite_output();
        let g = plan(&s.doc, [IRect::new(-12, -7, 60, 20)]).unwrap();
        assert_eq!(g, Growth { dx: 12, dy: 7, w: 60, h: 37 });
        grow(&mut s, g);
        assert_eq!((s.doc.w, s.doc.h), (60, 37));
        let after = s.composite_output();
        for y in 0..30 {
            for x in 0..40 {
                assert_eq!(before.get_pixel(x, y), after.get_pixel(x + 12, y + 7), "{x} {y}");
            }
        }
        assert_eq!(s.doc.selection.data, rect_mask(60, 37, IRect::new(12, 7, 40, 30)).data);
        assert_eq!(s.doc.guides[0].pos_px, 17);
        assert_eq!((s.paths[0].nodes[0].x, s.paths[0].nodes[0].y), (13.0, 9.0));
        assert_eq!((s.web_slices[0].x, s.web_slices[0].y), (12, 7));
        assert_eq!((s.art_history_snap.w, s.art_history_snap.h), (60, 37));
        // Growth to the right and the bottom moves nothing.
        let g = plan(&s.doc, [IRect::new(50, 30, 100, 100)]).unwrap();
        assert_eq!(g, Growth { dx: 0, dy: 0, w: 150, h: 130 });
        assert!(plan(&s.doc, [IRect::new(5, 5, 5, 5)]).unwrap().is_none(&s.doc));
        // From -10 to MAX_DIM - 10, the canvas has exactly the largest size. This is permitted.
        assert_eq!(plan(&s.doc, [IRect::new(-10, 0, MAX_DIM, 1)]).unwrap(), Growth { dx: 10, dy: 0, w: MAX_DIM, h: 37 });
        assert!(plan(&s.doc, [IRect::new(1, 0, MAX_DIM, 1)]).unwrap_err().contains("largest canvas"));
        assert!(plan(&s.doc, [IRect::new(-10, 0, MAX_DIM + 1, 1)]).unwrap_err().contains("largest canvas"));
        assert!(plan(&s.doc, [IRect::new(i32::MIN, i32::MIN, u32::MAX, u32::MAX)]).is_err());
    }

    #[test]
    fn a_change_of_another_area_moves_guides_one_time() {
        let map = CanvasMap::Offset { dx: -10.0, dy: -20.0 };
        for caller_moves_the_old_list in [false, true] {
            let mut s = session(200, 100);
            run_ok(&mut s, "view.newGuide", json!({"position": 50.5, "color": "#010203"}));
            run_ok(&mut s, "view.addGuideH", json!({"pos": 40}));
            if caller_moves_the_old_list {
                s.doc.guides[0].pos_px -= 10;
                s.doc.guides[1].pos_px -= 20;
            }
            canvas_changed(&mut s, map);
            let g = &s.v5.layout.content.guides;
            assert_eq!((g[0].pos, g[1].pos), (40.5, 20.0));
            assert_eq!(g[0].color, Some([1, 2, 3]));
            assert_eq!((s.doc.guides[0].pos_px, s.doc.guides[1].pos_px), (41, 20));
        }
        let mut s = session(200, 100);
        run_ok(&mut s, "view.addGuideV", json!({"pos": 50}));
        run_ok(&mut s, "view.rulerSettings", json!({"originX": 20}));
        canvas_changed(&mut s, CanvasMap::RotateCw { w: 200, h: 100 });
        assert_eq!((s.doc.guides[0].horizontal, s.doc.guides[0].pos_px), (true, 50));
        assert_eq!((s.v5.layout.view.rulers.origin_x, s.v5.layout.view.rulers.origin_y), (100.0, 20.0));
        canvas_changed(&mut s, CanvasMap::Scale { sx: f64::NAN, sy: 1.0 });
        assert_eq!(s.doc.guides[0].pos_px, 50);
    }
}
