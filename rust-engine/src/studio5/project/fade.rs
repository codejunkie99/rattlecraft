//! Edit > Fade: mixes the result of the last command with the pixels before it.

use rayon::prelude::*;
use serde_json::{Value, json};

use super::history::StateRef;
use crate::rt_core::color::{BlendMode, Rgba8, blend_rgba8};
use crate::session::StudioSession;
use crate::studio5::blend;
use crate::studio5::edit::mix;
use crate::studio5::params::Params;

/// Blends the pixels after the last step (above) with the pixels before it (below). The result
/// is a new undo step.
pub fn fade(s: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    let opacity = p.f32("opacity", 50.0, 0.0..=100.0)?;
    let mode = p.str_or("mode", "Normal")?;
    let mode = blend::from_name(mode).ok_or_else(|| format!("The blend mode \"{mode}\" is not known"))?;
    // After a filter, the area of the filters knows more: masks, channels and 16 or 32 bits.
    if let Ok(out) = crate::studio5::filters::fade(s, opacity, mode) {
        return Ok(out);
    }
    let step = s.past.last().ok_or("There is no step to fade")?.label.clone();
    let layer = s.doc.layers.get(s.active_layer_idx()).ok_or("The document has no layer")?;
    if layer.flags.locked_all || layer.flags.locked_pixels {
        return Err("The active layer is locked".into());
    }
    let id = layer.id;
    let before = s.state_layer_pixels(StateRef::Step(s.past.len() - 1), id)?;
    let layer = s.layer_by_id(id).ok_or("The document has no layer")?;
    if before.data == layer.pixels.data || before.data.len() != layer.pixels.data.len() {
        return Err(format!("The last step (\"{step}\") did not change the pixels of the active layer"));
    }
    s.push_history(format!("Fade {step}"));
    let layer = s.layer_by_id_mut(id).ok_or("The document has no layer")?;
    let amount = (opacity * 2.55).round() as u8;
    let width = layer.pixels.w as usize;
    let color = |p: &[u8]| Rgba8::new(p[0], p[1], p[2], p[3]);
    layer.pixels.data.par_chunks_mut(width * 4).zip(before.data.par_chunks(width * 4)).enumerate().for_each(|(y, (new, old))| {
        for (x, (new, old)) in new.chunks_exact_mut(4).zip(old.chunks_exact(4)).enumerate() {
            let (a, b) = (color(old), color(new));
            if a == b {
                // The step did not change this pixel.
                continue;
            }
            let c = if mode == BlendMode::Normal { mix(a, b, amount) } else { blend_rgba8(mode, a, b, amount, x as u32, y as u32) };
            new.copy_from_slice(&[c.r, c.g, c.b, c.a]);
        }
    });
    Ok(json!({"ok": true, "step": step, "layerId": id, "opacity": opacity, "mode": blend::name(mode)}))
}
