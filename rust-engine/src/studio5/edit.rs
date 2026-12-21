//! Shared pixel edits: lock checks, one undo step, and the selection as a blend mask.

use rayon::prelude::*;

use crate::rt_core::color::{Rgba8, lerp_u8};
use crate::rt_core::doc::LayerKind;
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;

/// Replaces the pixels of the active layer with the result of `f`.
///
/// The function checks the layer locks, adds one undo step with `label`, and blends the
/// result with the old pixels where a selection exists. A result with a different size
/// replaces the complete layer. If `f` fails, the document and the history do not change.
///
/// Smart objects and live shapes draw their pixels from other data, so an edit would disappear
/// at the next change of that data. The function refuses these layers.
pub fn edit_active(
    session: &mut StudioSession,
    label: &str,
    f: impl FnOnce(&Surface) -> Result<Surface, String>,
) -> Result<(), String> {
    let idx = session.active_layer_idx();
    let layer = session.doc.layers.get(idx).ok_or("The document has no layer")?;
    if !layer.has_pixels {
        return Err("The active layer has no pixels. Select a pixel layer or rasterize this layer.".into());
    }
    if layer.flags.locked_all || layer.flags.locked_pixels {
        return Err("The active layer is locked".into());
    }
    if layer.kind == LayerKind::SmartObject {
        return Err("The active layer is a smart object. Edit its contents, or use Rasterize Layer to change its pixels.".into());
    }
    if super::vector::is_shape_layer(session, layer.id) {
        return Err("The active layer is a live shape. Use Rasterize Layer to change its pixels.".into());
    }
    let old = &layer.pixels;
    let mut new = f(old)?;
    if (new.w, new.h) == (old.w, old.h) && new.data.len() == old.data.len() {
        let selection = session.doc.has_selection.then_some(&session.doc.selection);
        keep_unselected(old, &mut new, (layer.offset_x, layer.offset_y), selection, layer.flags.alpha_lock);
    }
    session.push_history(label);
    session.doc.layers[idx].pixels = new;
    session.dirty = true;
    Ok(())
}

/// Puts the old pixels back where nothing is selected, and mixes them where the selection is
/// soft. With `alpha_lock`, the layer keeps its old transparency.
fn keep_unselected(old: &Surface, new: &mut Surface, (ox, oy): (i32, i32), selection: Option<&Mask8>, alpha_lock: bool) {
    if (selection.is_none() && !alpha_lock) || old.w == 0 {
        return;
    }
    let row = old.w as usize * 4;
    let color = |p: &[u8]| Rgba8::new(p[0], p[1], p[2], p[3]);
    new.data.par_chunks_mut(row).zip(old.data.par_chunks(row)).enumerate().for_each(|(y, (new, old))| {
        let dy = y as i64 + oy as i64;
        for (x, (new, old)) in new.chunks_exact_mut(4).zip(old.chunks_exact(4)).enumerate() {
            let dx = x as i64 + ox as i64;
            let m = match selection {
                None => 255,
                Some(m) if dx >= 0 && dy >= 0 && dx < m.w as i64 && dy < m.h as i64 => m.get(dx as u32, dy as u32),
                Some(_) => 0,
            };
            if m < 255 {
                let c = mix(color(old), color(new), m);
                new.copy_from_slice(&[c.r, c.g, c.b, c.a]);
            }
            if alpha_lock {
                if new[3] == 0 {
                    new[..3].copy_from_slice(&old[..3]);
                }
                new[3] = old[3];
            }
        }
    });
}

/// Mixes two straight-alpha colors. `t` = 0 gives `a` and `t` = 255 gives `b`.
pub fn mix(a: Rgba8, b: Rgba8, t: u8) -> Rgba8 {
    if t == 0 || a == b {
        return a;
    }
    if t == 255 {
        return b;
    }
    let (wa, wb) = (a.a as u32 * (255 - t as u32), b.a as u32 * t as u32);
    let sum = wa + wb;
    if sum == 0 {
        return Rgba8::transparent();
    }
    let ch = |x: u8, y: u8| ((x as u32 * wa + y as u32 * wb + sum / 2) / sum) as u8;
    Rgba8::new(ch(a.r, b.r), ch(a.g, b.g), ch(a.b, b.b), lerp_u8(a.a, b.a, t))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> StudioSession {
        StudioSession::new_blank("t", 8, 4, Rgba8::new(100, 100, 100, 100))
    }

    fn white(s: &Surface) -> Result<Surface, String> {
        Ok(Surface::new(s.w, s.h, Rgba8::white()))
    }

    #[test]
    fn a_soft_selection_follows_the_layer_position() {
        let mut s = session();
        s.doc.layers[0].offset_x = 2;
        s.doc.selection = Mask8::new(8, 4, 0);
        s.doc.selection.set(3, 1, 255);
        s.doc.selection.set(4, 1, 128);
        s.doc.has_selection = true;
        edit_active(&mut s, "White", white).unwrap();
        let l = &s.doc.layers[0].pixels;
        assert_eq!(l.get_pixel(1, 1), Rgba8::white());
        assert_eq!(l.get_pixel(2, 1), mix(Rgba8::new(100, 100, 100, 100), Rgba8::white(), 128));
        assert_eq!([l.get_pixel(3, 1), l.get_pixel(7, 1), l.get_pixel(1, 2)], [Rgba8::new(100, 100, 100, 100); 3]);
        assert_eq!((s.past.len(), s.past[0].label.as_str()), (1, "White"));
    }

    #[test]
    fn locked_transparency_stays_and_a_lock_or_an_error_changes_nothing() {
        let mut s = session();
        s.doc.layers[0].flags.alpha_lock = true;
        edit_active(&mut s, "White", white).unwrap();
        assert_eq!(s.doc.layers[0].pixels.get_pixel(0, 0), Rgba8::new(255, 255, 255, 100));
        assert!(edit_active(&mut s, "Bad", |_| Err("no".into())).is_err());
        s.doc.layers[0].flags.locked_pixels = true;
        assert!(edit_active(&mut s, "Locked", white).is_err());
        s.doc.layers.clear();
        assert!(edit_active(&mut s, "None", white).is_err());
        assert_eq!(s.past.len(), 1);
    }

    #[test]
    fn smart_objects_and_live_shapes_keep_their_pixels() {
        use crate::studio5::vector::layer::{Paint, ShapeLayer};
        use crate::studio5::vector::shapes::Shape;
        let mut s = session();
        s.doc.layers[0].kind = LayerKind::SmartObject;
        assert!(edit_active(&mut s, "White", white).unwrap_err().contains("Rasterize Layer"));
        s.doc.layers[0].kind = LayerKind::Raster;
        let shape = Shape::Rectangle { x: 1.0, y: 1.0, w: 4.0, h: 2.0, radii: [0.0; 4] };
        let shape = ShapeLayer::new(shape, Paint::solid([255, 0, 0, 255]), None);
        crate::studio5::vector::add_shape_layer(&mut s, "Shape", shape).unwrap();
        assert!(edit_active(&mut s, "White", white).unwrap_err().contains("Rasterize Layer"));
        assert_eq!(s.past.len(), 0);
    }
}
