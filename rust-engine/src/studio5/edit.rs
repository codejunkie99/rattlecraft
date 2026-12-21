//! Shared pixel edits: lock checks, one undo step, and the selection as a blend mask.

use crate::rt_core::color::{Rgba8, lerp_u8};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;

/// Replaces the pixels of the active layer with the result of `f`.
///
/// The function checks the layer locks, adds one undo step with `label`, and blends the
/// result with the old pixels where a selection exists. A result with a different size
/// replaces the complete layer. If `f` fails, the document and the history do not change.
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
    let old = &layer.pixels;
    let mut new = f(old)?;
    if session.doc.has_selection && new.w == old.w && new.h == old.h {
        for y in 0..new.h {
            for x in 0..new.w {
                let (dx, dy) = (x as i32 + layer.offset_x, y as i32 + layer.offset_y);
                let m = if dx >= 0 && dy >= 0 && (dx as u32) < session.doc.w && (dy as u32) < session.doc.h {
                    session.doc.selection.get(dx as u32, dy as u32)
                } else {
                    0
                };
                if m < 255 {
                    new.set_pixel(x, y, mix(old.get_pixel(x, y), new.get_pixel(x, y), m));
                }
            }
        }
    }
    session.push_history(label);
    session.doc.layers[idx].pixels = new;
    session.dirty = true;
    Ok(())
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
