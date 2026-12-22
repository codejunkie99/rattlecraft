//! Moves layers by whole pixels, together with the masks that are linked with them. The Move tool calls it for each
//! position of the pointer, so each step starts again from the first state.

use std::sync::Arc;

use super::geometry::border_value;
use super::matrix::Mat3;
use super::resample::Options;
use super::warp::{Window, transform_mask};
use crate::rt_core::doc::LayerKind;
use crate::rt_core::raster::Mask8;
use crate::session::StudioSession;
use crate::studio5::vector::geom::Matrix;
use crate::studio5::vector::layer::VectorMask;
use crate::studio5::vector::state::redraw_mask;

struct Part {
    id: u32,
    /// The offset of the layer, or the position of a simple shape.
    at: (i32, i32),
    mask: Option<Mask8>,
    /// A vector mask with its path.
    path: Option<Arc<VectorMask>>,
    /// A vector mask that has only pixels.
    drawn: Option<Mask8>,
}

/// The first state of layers that move.
#[derive(Default)]
pub struct Shift {
    parts: Vec<Part>,
}

impl Shift {
    /// Remembers the positions and the linked masks of layers.
    pub fn new(session: &StudioSession, ids: &[u32]) -> Self {
        let (own, layout) = (&session.v5.transform.unlinked_masks, &session.v5.layout.content);
        let part = |l: &crate::rt_core::doc::Layer| {
            let free = own.contains(&l.id);
            let path = session.v5.vector.masks.get(&l.id);
            let vector = !free && !layout.unlinked_vector_masks.contains(&l.id);
            Part {
                id: l.id,
                at: if l.kind == LayerKind::Shape { (l.shape.x, l.shape.y) } else { (l.offset_x, l.offset_y) },
                mask: (l.has_mask && !free && !layout.unlinked_masks.contains(&l.id)).then(|| l.mask.clone_mask()),
                path: path.filter(|p| vector && p.linked).cloned(),
                drawn: session.vector_masks.get(&l.id).filter(|_| vector && path.is_none()).map(Mask8::clone_mask),
            }
        };
        Self { parts: session.doc.layers.iter().filter(|l| ids.contains(&l.id)).map(part).collect() }
    }

    /// Puts the layers at this distance from their first position. The caller adds the undo step.
    pub fn to(&self, session: &mut StudioSession, dx: i32, dy: i32) {
        let m = Mat3::translate(dx as f64, dy as f64);
        let canvas = Window::canvas(session.doc.w, session.doc.h);
        let moved = |s: &Mask8| transform_mask(s, &m, &canvas, border_value(s), &Options::default()).unwrap_or_else(|_| s.clone_mask());
        for p in &self.parts {
            let Some(l) = session.doc.layers.iter_mut().find(|l| l.id == p.id) else { continue };
            let at = (p.at.0.saturating_add(dx), p.at.1.saturating_add(dy));
            if l.kind == LayerKind::Shape {
                (l.shape.x, l.shape.y) = at;
            } else {
                (l.offset_x, l.offset_y) = at;
            }
            if let Some(s) = &p.mask {
                l.mask = moved(s);
            }
            if let Some(s) = &p.drawn {
                session.vector_masks.insert(p.id, moved(s));
            }
            if let Some(k) = &p.path {
                let path = k.path.transform(Matrix::translate(dx as f64, dy as f64));
                session.v5.vector.masks.insert(p.id, Arc::new(VectorMask { path, ..(**k).clone() }));
                redraw_mask(session, p.id);
            }
        }
        session.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::rt_core::color::Rgba8;

    /// A red layer that a mask shows only in the box from (20, 20) to (40, 30).
    fn session() -> (StudioSession, u32) {
        let mut s = StudioSession::new_blank("t", 100, 60, Rgba8::white());
        s.dispatch("layer.new.layer", &json!({})).unwrap();
        s.doc.layers[1].pixels.fill_all(Rgba8::new(255, 0, 0, 255));
        s.dispatch("select.rect", &json!({"x": 20, "y": 20, "w": 20, "h": 10})).unwrap();
        s.dispatch("layer.layerMask.revealSelection", &json!({})).unwrap();
        s.dispatch("select.deselect", &json!({})).unwrap();
        let id = s.doc.layers[1].id;
        (s, id)
    }

    fn red(s: &StudioSession) -> Option<[u32; 4]> {
        let c = s.composite_output();
        let at: Vec<(u32, u32)> = (0..60).flat_map(|y| (0..100).map(move |x| (x, y))).filter(|(x, y)| c.get_pixel(*x, *y).g < 128).collect();
        let (x, y) = (at.iter().map(|p| p.0), at.iter().map(|p| p.1));
        Some([x.clone().min()?, y.clone().min()?, x.max()? + 1, y.max()? + 1])
    }

    #[test]
    fn a_linked_mask_moves_with_its_layer() {
        let (mut s, id) = session();
        assert_eq!(red(&s), Some([20, 20, 40, 30]));
        let start = Shift::new(&s, &[id]);
        // Each step starts from the first state, so the part outside of the canvas comes back.
        for (dx, dy, want) in [(15, 5, [35, 25, 55, 35]), (-30, 0, [0, 20, 10, 30]), (70, 0, [90, 20, 100, 30]), (4, -3, [24, 17, 44, 27])] {
            start.to(&mut s, dx, dy);
            assert_eq!(red(&s), Some(want), "{dx}, {dy}");
        }
        start.to(&mut s, 0, 0);
        // Without the link, only the pixels move.
        s.dispatch("edit.transform.toggleMaskLink", &json!({})).unwrap();
        Shift::new(&s, &[id]).to(&mut s, 15, 5);
        assert_eq!(red(&s), Some([20, 20, 40, 30]));
        assert_eq!((s.doc.layers[1].offset_x, s.doc.layers[1].offset_y), (15, 5));
    }

    #[test]
    fn a_vector_mask_and_a_simple_shape_move_too() {
        let mut s = StudioSession::new_blank("t", 100, 60, Rgba8::white());
        s.foreground = Rgba8::new(255, 0, 0, 255);
        s.add_shape_layer(crate::rt_core::doc::ShapeKind::Rect, 10, 10, 50, 30, 0);
        s.doc.layers[1].shape.stroke_width = 0;
        let id = s.doc.layers[1].id;
        let path = crate::studio5::vector::path::Path::rect(20.0, 15.0, 10.0, 10.0);
        s.v5.vector.masks.insert(id, Arc::new(VectorMask::new(path)));
        redraw_mask(&mut s, id);
        assert_eq!(red(&s), Some([20, 15, 30, 25]));
        Shift::new(&s, &[id]).to(&mut s, 25, 12);
        assert_eq!(red(&s), Some([45, 27, 55, 37]));
        assert_eq!((s.doc.layers[1].shape.x, s.doc.layers[1].shape.y), (35, 22));
    }
}
