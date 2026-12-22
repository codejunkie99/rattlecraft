//! Assign Profile and Convert to Profile for a complete document.

use std::sync::Arc;

use serde_json::{Value, json};

use super::builtin::Loaded;
use super::icc::{Intent, Profile, Space};
use super::profiles;
use super::spaces::{from_u8, to_u8};
use super::transform::{Step, Transform};
use crate::rt_core::color::{BitDepth, ColorMode, Rgba8};
use crate::rt_core::doc::{AdjustmentParams, FillSpec};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::compositor::style::{EffectFill, LayerStyle};
use crate::studio5::deep::{self, DeepBuffer};

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub intent: Intent,
    pub bpc: bool,
    pub dither: bool,
    pub flatten: bool,
}

/// Changes all colors of a document from one profile to another profile.
pub struct ColorMap {
    transform: Arc<Transform>,
    /// The transform for pixels that hold linear light, in a document with 32 bits.
    linear: Option<Arc<Transform>>,
    dither: bool,
    identity: bool,
}

impl ColorMap {
    /// `linear` is true for a document with 32 bits.
    pub fn new(from: &Profile, to: &Profile, o: &Options, linear: bool) -> Result<ColorMap, String> {
        let back = Intent::RelativeColorimetric;
        let first = Step { profile: from, intent: o.intent, bpc: o.bpc };
        let out = Step { profile: to, intent: o.intent, bpc: o.bpc };
        // The document stores RGB pixels. A CMYK destination limits them to the press colors.
        let transform = if to.space == Space::Cmyk {
            let read = Step { profile: to, intent: back, bpc: o.bpc };
            profiles::transform(&[first, out, read, Step { profile: from, intent: back, bpc: o.bpc }])?
        } else {
            profiles::transform(&[first, out])?
        };
        let linear = if linear {
            let (a, b) = (from.linear(), to.linear());
            let (Some(a), Some(b)) = (a, b) else {
                return Err("A 32-bit document needs a profile with three primaries. Change the document to 16 bits first".into());
            };
            // Linear light has no lower limit, so black needs no compensation.
            Some(profiles::between(&a, &b, o.intent, false)?)
        } else {
            None
        };
        let identity = transform.is_identity();
        Ok(ColorMap { transform, linear, dither: o.dither, identity })
    }

    pub fn is_identity(&self) -> bool {
        self.identity
    }

    pub fn rgb(&self, c: [u8; 3]) -> [u8; 3] {
        if self.identity { c } else { to_u8(self.transform.rgb(from_u8(c))) }
    }

    pub fn color(&self, c: &mut Rgba8) {
        let v = self.rgb([c.r, c.g, c.b]);
        *c = Rgba8::new(v[0], v[1], v[2], c.a);
    }

    pub fn surface(&self, s: &mut Surface) -> Result<(), String> {
        if self.identity { Ok(()) } else { self.transform.rgba8(&mut s.data, self.dither) }
    }

    pub fn deep(&self, b: &mut DeepBuffer) -> Result<(), String> {
        if self.identity {
            return Ok(());
        }
        let data = Arc::make_mut(&mut b.rgba);
        match &self.linear {
            Some(t) => t.rgba_f32(data, false),
            None => self.transform.rgba_f32(data, true),
        }
    }

    fn fill(&self, f: &mut EffectFill) -> Result<(), String> {
        match f {
            EffectFill::Color(c) => *c = self.rgb(*c),
            EffectFill::Gradient(g) => g.stops.iter_mut().for_each(|s| s.color = self.rgb(s.color)),
            EffectFill::Pattern(p) => {
                if let Some(tile) = &p.tile {
                    let mut t = tile.clone_surface();
                    self.surface(&mut t)?;
                    p.tile = Some(Arc::new(t));
                }
            }
        }
        Ok(())
    }

    /// All colors of a layer style.
    pub fn style(&self, s: &mut LayerStyle) -> Result<(), String> {
        for shadow in s.drop_shadows.iter_mut().chain(&mut s.inner_shadows) {
            shadow.color = self.rgb(shadow.color);
        }
        for glow in s.outer_glow.iter_mut().chain(&mut s.inner_glow) {
            self.fill(&mut glow.fill)?;
        }
        if let Some(b) = &mut s.bevel {
            b.highlight_color = self.rgb(b.highlight_color);
            b.shadow_color = self.rgb(b.shadow_color);
        }
        if let Some(satin) = &mut s.satin {
            satin.color = self.rgb(satin.color);
        }
        for o in &mut s.overlays {
            self.fill(&mut o.fill)?;
        }
        for o in &mut s.strokes {
            self.fill(&mut o.fill)?;
        }
        Ok(())
    }

    /// Pixels, styles, fills, shapes, text, adjustment colors and smart objects.
    fn document(&self, session: &mut StudioSession) -> Result<(), String> {
        // With 16 or 32 bits, the area `deep` has the exact pixels and makes the 8-bit image from them. It takes
        // another 8-bit image for an edit, so a change of both would convert the colors two times.
        let mut exact = Vec::new();
        if !self.identity {
            let ids: Vec<u32> = session.doc.layers.iter().filter(|l| l.has_pixels).map(|l| l.id).collect();
            for id in ids {
                if let Some(mut b) = deep::resolve(session, id) {
                    self.deep(&mut b)?;
                    exact.push((id, b));
                }
            }
        }
        for l in &mut session.doc.layers {
            if !exact.iter().any(|(id, _)| *id == l.id) {
                self.surface(&mut l.pixels)?;
            }
            let e = &mut l.effects;
            for c in [&mut e.drop_shadow_color, &mut e.outer_glow_color, &mut e.stroke_color, &mut e.color_overlay_color] {
                self.color(c);
            }
            match &mut l.fill {
                FillSpec::Solid { color } => self.color(color),
                FillSpec::LinearGradient { start, end, .. } => [start, end].into_iter().for_each(|c| self.color(c)),
                FillSpec::RadialGradient { inner, outer } => [inner, outer].into_iter().for_each(|c| self.color(c)),
            }
            self.color(&mut l.shape.fill);
            self.color(&mut l.shape.stroke);
            match &mut l.adjustment {
                AdjustmentParams::PhotoFilter { color, .. } => self.color(color),
                AdjustmentParams::GradientMap { dark, light } => [dark, light].into_iter().for_each(|c| self.color(c)),
                _ => {}
            }
        }
        session.type_specs.values_mut().for_each(|t| self.color(&mut t.color));
        for s in session.ext_styles.values_mut() {
            for c in [&mut s.inner_shadow_color, &mut s.inner_glow_color, &mut s.grad_start, &mut s.grad_end] {
                self.color(c);
            }
        }
        for s in session.smart_objects.values_mut() {
            self.surface(&mut s.original)?;
        }
        session.indexed_palette.iter_mut().for_each(|c| self.color(c));
        self.surface(&mut session.art_history_snap)?;
        for s in session.v5.compositor.styles.values_mut() {
            self.style(s)?;
        }
        for f in session.v5.compositor.fills.values_mut() {
            self.fill(f)?;
        }
        for (id, b) in exact {
            deep::store(session, id, b)?;
        }
        let ids: Vec<u32> = session.hdr_buffers.keys().copied().collect();
        for id in ids {
            if let Some(l) = session.doc.layers.iter().find(|l| l.id == id) {
                session.hdr_buffers.insert(id, crate::color_modes::surface_to_hdr(&l.pixels));
            }
        }
        Ok(())
    }
}

/// Gives the document another profile. The numbers of the pixels do not change, so the colors
/// change. `None` removes the profile.
pub fn assign(session: &mut StudioSession, to: Option<&Loaded>) -> Result<Value, String> {
    let before = profiles::document(session).profile.description.clone();
    let tagged = session.v5.color.document_profile.is_some();
    if let Some(l) = to {
        let p = &l.profile;
        let gray = session.color_mode == ColorMode::Gray;
        let fits = !p.is_link() && p.can_read() && (p.space == Space::Rgb || (gray && p.space == Space::Gray));
        if p.space == Space::Cmyk && session.color_mode == ColorMode::Cmyk && !p.is_link() {
            session.push_history("Assign Profile");
            session.v5.color.press_profile = Some(l.bytes.clone());
            return Ok(json!({"pressProfile": p.description, "pixelsChanged": false}));
        }
        if !fits {
            return Err(format!(
                "The profile \"{}\" is for {} colors. This document has {} pixels",
                p.description,
                p.space.name(),
                if gray { "gray" } else { "RGB" }
            ));
        }
    }
    session.push_history("Assign Profile");
    session.v5.color.document_profile = to.map(|l| l.bytes.clone());
    Ok(json!({
        "previousProfile": if tagged { json!(before) } else { Value::Null },
        "profile": to.map(|l| l.profile.description.clone()),
        "pixelsChanged": false,
    }))
}

/// Changes the pixels and all other colors to another profile, so that the document looks the
/// same. This is one undo step.
pub fn convert(session: &mut StudioSession, to: &Loaded, o: &Options) -> Result<Value, String> {
    let from = profiles::document(session);
    let target = &to.profile;
    if !target.can_write() || !matches!(target.space, Space::Rgb | Space::Gray | Space::Cmyk) {
        return Err(format!(
            "The document cannot change to the profile \"{}\". Use an RGB, gray or CMYK profile that can write colors",
            target.description
        ));
    }
    let indexed = matches!(session.color_mode, ColorMode::Indexed | ColorMode::Bitmap);
    let o = Options { dither: o.dither && !indexed, ..*o };
    let linear = matches!(session.bit_depth, BitDepth::F16 | BitDepth::F32);
    let map = ColorMap::new(&from.profile, target, &o, linear)?;

    if o.flatten && session.doc.layers.len() > 1 {
        // The flatten command makes the undo step.
        session.dispatch("layer.flattenImage", &json!({}))?;
        if let Some(last) = session.history_labels.last_mut() {
            *last = "Convert to Profile".into();
        }
    } else {
        session.push_history("Convert to Profile");
    }
    map.document(session)?;
    if target.space == Space::Cmyk {
        session.v5.color.press_profile = Some(to.bytes.clone());
        session.color_mode = ColorMode::Cmyk;
    } else {
        session.v5.color.document_profile = Some(to.bytes.clone());
        if target.space == Space::Gray {
            session.color_mode = ColorMode::Gray;
        } else if matches!(session.color_mode, ColorMode::Gray | ColorMode::Cmyk) {
            session.color_mode = ColorMode::Rgb;
        }
    }
    Ok(json!({
        "from": from.profile.description,
        "to": target.description,
        "colorSpace": target.space.name(),
        "intent": o.intent.name(),
        "blackPointCompensation": o.bpc,
        "dither": o.dither,
        "pixelsChanged": !map.is_identity(),
        "layers": session.doc.layers.len(),
    }))
}
