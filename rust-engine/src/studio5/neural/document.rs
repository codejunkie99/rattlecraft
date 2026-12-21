//! Makes the complete document larger by a whole factor: all layers, masks, the selection and
//! the data that the session keeps beside the document.

use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Document, Layer};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::compositor::style::{EffectFill, LayerStyle};
use crate::text_engine::{TypeLayerSpec, rasterize_type_layer};

use super::image::{enlarge_mask, result_size};

fn times(v: i32, k: usize) -> i32 {
    v.saturating_mul(k as i32)
}

fn small(v: u8, k: usize) -> u8 {
    (v as usize * k).min(255) as u8
}

fn mask(m: &Mask8, k: usize) -> Result<Mask8, String> {
    if m.w == 0 || m.h == 0 { Ok(m.clone_mask()) } else { enlarge_mask(m, k) }
}

fn fill(f: &mut EffectFill, k: usize) {
    if let EffectFill::Pattern(p) = f {
        p.scale *= k as f32;
        p.offset = (p.offset.0 * k as f32, p.offset.1 * k as f32);
    }
}

fn style(s: &mut LayerStyle, k: usize) {
    let f = k as f32;
    for v in s.drop_shadows.iter_mut().chain(&mut s.inner_shadows) {
        v.distance *= f;
        v.size *= f;
    }
    for v in s.outer_glow.iter_mut().chain(&mut s.inner_glow) {
        v.size *= f;
        fill(&mut v.fill, k);
    }
    if let Some(v) = &mut s.bevel {
        v.size *= f;
        v.soften *= f;
    }
    if let Some(v) = &mut s.satin {
        v.distance *= f;
        v.size *= f;
    }
    for v in &mut s.overlays {
        fill(&mut v.fill, k);
    }
    for v in &mut s.strokes {
        v.size *= f;
        fill(&mut v.fill, k);
    }
}

/// Changes the numbers of a layer that are lengths or positions.
fn layer_lengths(l: &mut Layer, k: usize) {
    l.offset_x = times(l.offset_x, k);
    l.offset_y = times(l.offset_y, k);
    let s = &mut l.shape;
    (s.x, s.y) = (times(s.x, k), times(s.y, k));
    (s.w, s.h) = (s.w.saturating_mul(k as u32), s.h.saturating_mul(k as u32));
    s.stroke_width = s.stroke_width.saturating_mul(k as u16);
    s.corner_radius = s.corner_radius.saturating_mul(k as u16);
    let e = &mut l.effects;
    e.drop_shadow_dx = e.drop_shadow_dx.saturating_mul(k as i16);
    e.drop_shadow_dy = e.drop_shadow_dy.saturating_mul(k as i16);
    e.drop_shadow_blur = small(e.drop_shadow_blur, k);
    e.outer_glow_radius = small(e.outer_glow_radius, k);
    e.stroke_width = small(e.stroke_width, k);
}

/// Replaces the document with an enlargement by `k`. `upscale` makes the pixels of one layer.
/// All steps that can fail run before the first change. Returns the number of pixel layers.
pub fn enlarge(session: &mut StudioSession, k: usize, label: &str, upscale: &dyn Fn(&Surface) -> Result<Surface, String>) -> Result<usize, String> {
    let old = &session.doc;
    let (w, h) = result_size(old.w, old.h, k)?;
    if !session.v5.deep.layers.is_empty() {
        return Err("This command works with 8-bit pixels. Change the document to 8 bits per channel, or use the target \"layer\"".into());
    }
    let mut specs = session.type_specs.clone();
    for s in specs.values_mut() {
        (s.x, s.y) = (times(s.x, k), times(s.y, k));
        s.size_px *= k as f32;
        s.tracking *= k as f32;
    }
    let mut layers = Vec::with_capacity(old.layers.len());
    let mut count = 0;
    for l in &old.layers {
        let mut new = l.clone();
        layer_lengths(&mut new, k);
        new.mask = mask(&l.mask, k)?;
        if l.pixels.w > 0 && l.pixels.h > 0 {
            let (lw, lh) = result_size(l.pixels.w, l.pixels.h, k)?;
            let draw = |spec: &TypeLayerSpec, w: u32, h: u32| {
                let mut s = Surface::new(w, h, Rgba8::transparent());
                rasterize_type_layer(&mut s, spec);
                s
            };
            // Text is sharp when the program draws it again. This is only correct if the
            // pixels of the layer are the pixels that the text engine draws.
            let text = session.type_specs.get(&l.id).zip(specs.get(&l.id));
            let text = text.filter(|(a, _)| draw(a, l.pixels.w, l.pixels.h).data == l.pixels.data);
            new.pixels = match text {
                Some((_, spec)) => draw(spec, lw, lh),
                None if l.has_pixels => {
                    count += 1;
                    upscale(&l.pixels)?
                }
                // An adjustment or a group has only a placeholder.
                None => l.pixels.clone_surface(),
            };
        }
        layers.push(new);
    }
    let selection = mask(&old.selection, k)?;
    let vector_masks = session.vector_masks.iter().map(|(id, m)| Ok((*id, mask(m, k)?))).collect::<Result<_, String>>()?;
    let channels = session.alpha_channels.iter().map(|c| mask(&c.mask, k)).collect::<Result<Vec<_>, _>>()?;

    session.push_history(label);
    let old = std::mem::replace(&mut session.doc, Document::new(1, 1, Rgba8::transparent()));
    let mut doc = Document { w, h, layers, selection, ..old };
    for g in &mut doc.guides {
        g.pos_px = times(g.pos_px, k);
    }
    session.doc = doc;
    session.type_specs = specs;
    session.vector_masks = vector_masks;
    for (c, m) in session.alpha_channels.iter_mut().zip(channels) {
        c.mask = m;
    }
    for s in &mut session.web_slices {
        [s.x, s.y, s.w, s.h] = [s.x, s.y, s.w, s.h].map(|v| v.saturating_mul(k as u32));
    }
    for n in session.paths.iter_mut().flat_map(|p| &mut p.nodes) {
        for v in [&mut n.x, &mut n.y, &mut n.in_dx, &mut n.in_dy, &mut n.out_dx, &mut n.out_dy] {
            *v *= k as f32;
        }
    }
    for o in session.smart_objects.values_mut() {
        // The original pixels stay. The next drawing of the object uses the larger transform.
        for v in [&mut o.transform.tx, &mut o.transform.ty, &mut o.transform.scale_x, &mut o.transform.scale_y] {
            *v *= k as f32;
        }
    }
    for f in &mut session.timeline.frames {
        f.offset_y = times(f.offset_y, k);
    }
    for s in session.v5.compositor.styles.values_mut() {
        style(s, k);
    }
    for f in session.v5.compositor.fills.values_mut() {
        fill(f, k);
    }
    // These buffers have the size of the old document.
    session.hdr_buffers.clear();
    session.art_history_snap = session.composite_output();
    session.dirty = true;
    Ok(count)
}
