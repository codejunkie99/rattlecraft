//! The preview of a move. The Move tool and the position fields call it for each position of the pointer. Each step starts
//! again from the first state, so a mask does not lose its parts outside of the canvas. The command `layer.move` makes the
//! same change, and it also handles artboards.

use std::sync::Arc;

use super::canvas::remap_mask;
use crate::rt_core::doc::{Layer, LayerKind};
use crate::rt_core::raster::Mask8;
use crate::session::StudioSession;
use crate::studio5::mask_link;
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

/// The first state of the layers that move.
#[derive(Default)]
pub struct Drag {
    parts: Vec<Part>,
}

fn position(l: &mut Layer) -> (&mut i32, &mut i32) {
    if l.kind == LayerKind::Shape { (&mut l.shape.x, &mut l.shape.y) } else { (&mut l.offset_x, &mut l.offset_y) }
}

/// Moves a layer without its masks.
pub fn shift(l: &mut Layer, dx: i32, dy: i32) {
    let (x, y) = position(l);
    (*x, *y) = (x.saturating_add(dx), y.saturating_add(dy));
}

impl Drag {
    /// Remembers the positions and the linked masks of layers.
    pub fn new(session: &StudioSession, ids: &[u32]) -> Self {
        let part = |l: &Layer| {
            let links = mask_link::of(session, l.id);
            let path = session.v5.vector.masks.get(&l.id);
            Part {
                id: l.id,
                at: if l.kind == LayerKind::Shape { (l.shape.x, l.shape.y) } else { (l.offset_x, l.offset_y) },
                mask: (l.has_mask && links.layer).then(|| l.mask.clone_mask()),
                path: path.filter(|_| links.vector).cloned(),
                drawn: session.vector_masks.get(&l.id).filter(|_| links.vector && path.is_none()).map(Mask8::clone_mask),
            }
        };
        Self { parts: session.doc.layers.iter().filter(|l| ids.contains(&l.id)).map(part).collect() }
    }

    /// Puts the layers at this distance from their first position. The caller adds the undo step.
    pub fn to(&self, session: &mut StudioSession, dx: i32, dy: i32) {
        let canvas = (session.doc.w, session.doc.h);
        for p in &self.parts {
            let Some(l) = session.doc.layers.iter_mut().find(|l| l.id == p.id) else { continue };
            let (x, y) = position(l);
            (*x, *y) = (p.at.0.saturating_add(dx), p.at.1.saturating_add(dy));
            if let Some(m) = &p.mask {
                l.mask = remap_mask(m, canvas, (dx, dy), canvas, true);
            }
            if let Some(m) = &p.drawn {
                session.vector_masks.insert(p.id, remap_mask(m, canvas, (dx, dy), canvas, true));
            }
            if let Some(k) = &p.path {
                move_path(session, p.id, k, dx, dy);
            }
        }
        session.dirty = true;
    }
}

/// Gives a layer a vector mask that is at a distance from the mask `from`.
pub fn move_path(session: &mut StudioSession, id: u32, from: &VectorMask, dx: i32, dy: i32) {
    let path = from.path.transform(Matrix::translate(dx as f64, dy as f64));
    session.v5.vector.masks.insert(id, Arc::new(VectorMask { path, ..from.clone() }));
    redraw_mask(session, id);
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::doc::ShapeKind;
    use crate::studio5::vector::path::Path;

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

    /// The box around the red pixels.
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
        let start = Drag::new(&s, &[id]);
        // Each step starts from the first state, so the part outside of the canvas comes back.
        for (dx, dy, want) in [(15, 5, [35, 25, 55, 35]), (-30, 0, [0, 20, 10, 30]), (70, 0, [90, 20, 100, 30]), (4, -3, [24, 17, 44, 27])] {
            start.to(&mut s, dx, dy);
            assert_eq!(red(&s), Some(want), "{dx}, {dy}");
        }
        start.to(&mut s, 0, 0);
        // Without the link, only the pixels move.
        s.dispatch("edit.transform.toggleMaskLink", &json!({})).unwrap();
        Drag::new(&s, &[id]).to(&mut s, 15, 5);
        assert_eq!(red(&s), Some([20, 20, 40, 30]));
        assert_eq!((s.doc.layers[1].offset_x, s.doc.layers[1].offset_y), (15, 5));
    }

    /// A red simple shape with a vector mask.
    fn masked_shape() -> (StudioSession, u32) {
        let mut s = StudioSession::new_blank("t", 100, 60, Rgba8::white());
        s.foreground = Rgba8::new(255, 0, 0, 255);
        s.add_shape_layer(ShapeKind::Rect, 10, 10, 50, 30, 0);
        s.doc.layers[1].shape.stroke_width = 0;
        let id = s.doc.layers[1].id;
        s.v5.vector.masks.insert(id, Arc::new(VectorMask::new(Path::rect(20.0, 15.0, 10.0, 10.0))));
        redraw_mask(&mut s, id);
        (s, id)
    }

    #[test]
    fn a_vector_mask_and_a_simple_shape_move_too() {
        let (mut s, id) = masked_shape();
        assert_eq!(red(&s), Some([20, 15, 30, 25]));
        Drag::new(&s, &[id]).to(&mut s, 25, 12);
        assert_eq!(red(&s), Some([45, 27, 55, 37]));
        assert_eq!((s.doc.layers[1].shape.x, s.doc.layers[1].shape.y), (35, 22));
    }

    #[test]
    fn the_command_and_the_preview_give_the_same_result() {
        for (mut a, id) in [session(), masked_shape()] {
            let mut b = masked_shape().0;
            if a.doc.layers[1].kind != LayerKind::Shape {
                b = session().0;
            }
            Drag::new(&a, &[id]).to(&mut a, 12, -4);
            b.dispatch("layer.move", &json!({"ids": [id], "dx": 12, "dy": -4})).unwrap();
            assert_eq!(a.composite_output().data, b.composite_output().data);
            // The path of the mask moves too, so the mask stays at its place when the engine draws it again.
            assert_eq!(a.v5.vector.masks.get(&id).map(|k| k.path.clone()), b.v5.vector.masks.get(&id).map(|k| k.path.clone()));
            let l = |s: &StudioSession| (s.doc.layers[1].offset_x, s.doc.layers[1].shape.x, s.doc.layers[1].shape.y);
            assert_eq!(l(&a), l(&b));
        }
    }
}
