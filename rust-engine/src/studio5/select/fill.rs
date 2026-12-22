//! Edit > Fill and Edit > Stroke.

use rayon::prelude::*;
use serde_json::{Value, json};

use super::{channels, mask, morph, sources};
use crate::rt_core::color::{BlendMode, Rgba8, blend_rgba8};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::blend;
use crate::studio5::params::Params;
use crate::studio5::project::history::StateRef;

/// The contents of a fill in JSON.
pub const CONTENTS: &[&str] = &["foreground", "background", "color", "black", "gray50", "white", "pattern", "history"];
/// The place of a stroke relative to the edge of the selection.
pub const POSITIONS: &[&str] = &["inside", "center", "outside"];

/// What a fill puts on the canvas.
enum Paint {
    Color(Rgba8),
    /// The pattern repeats from this position of the canvas.
    Pattern(Surface, i64, i64),
    /// An image in document size.
    Image(Surface),
}

impl Paint {
    #[inline]
    fn at(&self, x: i64, y: i64) -> Rgba8 {
        match self {
            Self::Color(c) => *c,
            Self::Pattern(p, ox, oy) => p.get_pixel((x - ox).rem_euclid(p.w as i64) as u32, (y - oy).rem_euclid(p.h as i64) as u32),
            Self::Image(i) if x >= 0 && y >= 0 && x < i.w as i64 && y < i.h as i64 => i.get_pixel(x as u32, y as u32),
            Self::Image(_) => Rgba8::transparent(),
        }
    }
}

fn paint(s: &StudioSession, p: &Params) -> Result<(usize, Paint), String> {
    let kind = mask::choice(p, "contents", CONTENTS, 0)?;
    let color = p.color("color", s.foreground)?;
    let (ox, oy) = (p.i32("patternX", 0, -32768..=32768)?, p.i32("patternY", 0, -32768..=32768)?);
    let step = p.u32("historyStep", 0, 0..=1000)? as usize;
    let found = match p.get("pattern") {
        None => s.patterns.first(),
        Some(Value::String(n)) if n.is_empty() => s.patterns.first(),
        Some(v) => Some(
            match v {
                Value::String(n) => s.patterns.iter().find(|v| v.name == *n),
                v => v.as_u64().and_then(|i| s.patterns.get(usize::try_from(i).ok()?)),
            }
            .ok_or("`pattern`: there is no such pattern")?,
        ),
    };
    let gray = |v: u8| Paint::Color(Rgba8::new(v, v, v, 255));
    let paint = match kind {
        0 => Paint::Color(s.foreground),
        1 => Paint::Color(s.background),
        2 => Paint::Color(Rgba8::new(color.r, color.g, color.b, 255)),
        3 => gray(0),
        4 => gray(128),
        5 => gray(255),
        6 => {
            let found = found.ok_or("`pattern`: the pattern list is empty")?;
            if found.w == 0 || found.h == 0 || found.pixels.len() != found.w as usize * found.h as usize * 4 {
                return Err(format!("`pattern`: the pattern `{}` is damaged", found.name));
            }
            Paint::Pattern(sources::surface(found.w, found.h, found.pixels.clone()), ox as i64, oy as i64)
        }
        _ => {
            // Step 0 is the oldest state. The same layer of that state gives the pixels.
            if step >= s.past.len() {
                return Err(format!("`historyStep`: the history has {} states, from 0", s.past.len()));
            }
            let l = s.doc.layers.get(s.active_layer_idx()).ok_or("The document has no layer")?;
            let old = s
                .state_layer_pixels(StateRef::Step(step), l.id)
                .map_err(|_| format!("`historyStep`: the state before `{}` does not have the active layer", s.past[step].label))?;
            Paint::Image(sources::place(&old, l.offset_x, l.offset_y, s.doc.w, s.doc.h))
        }
    };
    Ok((kind, paint))
}

/// How the paint changes the pixels.
struct Look {
    mode: BlendMode,
    opacity: u8,
    preserve: bool,
}

impl Look {
    fn from_params(p: &Params) -> Result<Self, String> {
        Ok(Self {
            mode: blend::from_name(channels::MODES[mask::choice(p, "blendMode", channels::MODES, 0)?]).unwrap_or(BlendMode::Normal),
            opacity: channels::opacity(p)?,
            preserve: p.bool("preserveTransparency", false)?,
        })
    }
}

/// Paints on the active layer. `cover` tells how much paint each pixel of the canvas gets.
/// A layer that is smaller than the painted area becomes larger. The result is the number of
/// pixels that got paint.
///
/// The shared function for pixel edits multiplies the result with the selection. That is
/// wrong for a stroke outside of the selection, so this function has its own lock checks.
fn apply(s: &mut StudioSession, label: &str, paint: &Paint, cover: &Mask8, look: &Look) -> Result<u64, String> {
    let i = s.active_layer_idx();
    let l = s.doc.layers.get(i).ok_or("The document has no layer")?;
    if !l.has_pixels {
        return Err("The active layer has no pixels. Select a pixel layer or rasterize this layer.".into());
    }
    if l.flags.locked_all || l.flags.locked_pixels {
        return Err("The active layer is locked".into());
    }
    let preserve = look.preserve || l.flags.alpha_lock;
    let (ox, oy) = (l.offset_x as i64, l.offset_y as i64);
    let (mut x0, mut y0, mut x1, mut y1) = (ox, oy, ox + l.pixels.w as i64, oy + l.pixels.h as i64);
    let st = mask::stats(cover);
    if let (Some((x, y, w, h)), false) = (st.bounds, preserve) {
        (x0, y0) = (x0.min(x as i64), y0.min(y as i64));
        (x1, y1) = (x1.max((x + w) as i64), y1.max((y + h) as i64));
    }
    if x1 - x0 > 16384 || y1 - y0 > 16384 {
        return Err("The layer would be larger than 16384 pixels".into());
    }
    let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
    let mut new = if (w, h) == (l.pixels.w, l.pixels.h) {
        l.pixels.clone_surface()
    } else {
        sources::place(&l.pixels, (ox - x0) as i32, (oy - y0) as i32, w, h)
    };
    new.data.par_chunks_mut(w.max(1) as usize * 4).enumerate().for_each(|(row, px)| {
        let y = row as i64 + y0;
        if y < 0 || y >= cover.h as i64 {
            return;
        }
        let line = &cover.data[y as usize * cover.w as usize..][..cover.w as usize];
        for (column, c) in px.chunks_exact_mut(4).enumerate() {
            let x = column as i64 + x0;
            if x < 0 || x >= cover.w as i64 {
                continue;
            }
            let part = mask::mul(look.opacity, line[x as usize]);
            if part == 0 || (preserve && c[3] == 0) {
                continue;
            }
            // With preserved transparency, the color changes as on an opaque layer.
            let dst = Rgba8::new(c[0], c[1], c[2], if preserve { 255 } else { c[3] });
            let out = blend_rgba8(look.mode, dst, paint.at(x, y), part, x as u32, y as u32);
            c.copy_from_slice(&[out.r, out.g, out.b, if preserve { c[3] } else { out.a }]);
        }
    });
    s.push_history(label);
    let l = &mut s.doc.layers[i];
    l.pixels = new;
    (l.offset_x, l.offset_y) = (x0 as i32, y0 as i32);
    s.dirty = true;
    Ok(st.selected)
}

pub fn fill(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let look = Look::from_params(p)?;
    let (kind, paint) = paint(s, p)?;
    let cover = mask::current(s).unwrap_or_else(|| Mask8::new(s.doc.w, s.doc.h, 255));
    let n = apply(s, "Fill", &paint, &cover, &look)?;
    Ok(json!({"ok": true, "contents": CONTENTS[kind], "blendMode": blend::name(look.mode), "pixels": n}))
}

/// The pixels of a line along the edge of a selection.
pub fn stroke_band(m: &Mask8, width: f32, position: usize) -> Mask8 {
    match position {
        0 => mask::zip_map(m, &morph::contract(m, width, true), |a, b| a.saturating_sub(b)),
        1 => {
            let (outer, inner) = (morph::expand(m, width / 2.0), morph::contract(m, width / 2.0, true));
            mask::zip_map(&outer, &inner, |a, b| a.saturating_sub(b))
        }
        _ => mask::zip_map(&morph::expand(m, width), m, |a, b| a.saturating_sub(b)),
    }
}

pub fn stroke(s: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let look = Look::from_params(p)?;
    let width = p.f32("width", 3.0, 0.1..=500.0)?;
    let position = mask::choice(p, "position", POSITIONS, 1)?;
    let color = p.color("color", s.foreground)?;
    let edge = match mask::current(s) {
        Some(m) => m,
        // Without a selection, the edge of the pixels on the layer gets the stroke.
        None => {
            let l = s.doc.layers.get(s.active_layer_idx()).ok_or("The document has no layer")?;
            sources::layer_transparency(s, l)?
        }
    };
    let band = stroke_band(&edge, width, position);
    let paint = Paint::Color(Rgba8::new(color.r, color.g, color.b, 255));
    let n = apply(s, "Stroke", &paint, &band, &look)?;
    Ok(json!({"ok": true, "width": width, "position": POSITIONS[position], "blendMode": blend::name(look.mode), "pixels": n}))
}
