//! Layer effects: the descriptor blocks `lfx2`, `lmfx` and `lfxs`, and the old block `lrFX`.
//!
//! In a descriptor list the first effect is the top effect. [`LayerStyle`] has the bottom
//! effect first.

use super::bytes::{Put, Reader};
use super::color::{self, FileColor};
use super::gradient::{angle, contour_from, contour_to, enumeration, fill_from, fill_to, percent, pixels};
use super::pattern::Patterns;
use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::LayerEffects;
use crate::studio_pro3::ExtendedLayerStyle;
use crate::studio5::blend;
use crate::studio5::compositor::style::*;
use crate::studio5::descriptor::{Descriptor, Item};

/// The global light of the document, in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub angle: f32,
    pub altitude: f32,
}

impl Default for Light {
    fn default() -> Self {
        Self { angle: 120.0, altitude: 30.0 }
    }
}

fn blend_from(d: &Descriptor, key: &str) -> BlendMode {
    d.enumeration(key).and_then(blend::from_descriptor_id).unwrap_or(BlendMode::Normal)
}

fn blend_to(mode: BlendMode) -> Item {
    enumeration("BlnM", blend::descriptor_id(blend::photoshop_mode(mode)).unwrap_or("Nrml"))
}

fn color_from(d: &Descriptor, key: &str) -> [u8; 3] {
    d.descriptor(key).and_then(color::from_descriptor).unwrap_or([0; 3])
}

fn number(d: &Descriptor, key: &str, default: f32) -> f32 {
    d.number(key).map(|v| v as f32).filter(|v| v.is_finite()).unwrap_or(default)
}

/// A percentage as a fraction.
fn part(d: &Descriptor, key: &str, default: f32) -> f32 {
    number(d, key, default * 100.0).clamp(0.0, 100.0) / 100.0
}

/// The objects of one kind of effect, bottom effect first. `multi` is the key of the list and
/// `single` the key of one object. An object that is not `present` is only a stored default.
fn objects<'a>(d: &'a Descriptor, multi: &str, single: &str) -> Vec<&'a Descriptor> {
    let list: Vec<&Descriptor> = match d.list(multi) {
        Some(v) => v
            .iter()
            .filter_map(|i| match i {
                Item::Descriptor(d) => Some(d),
                _ => None,
            })
            .collect(),
        None => d.descriptor(single).into_iter().collect(),
    };
    list.into_iter().filter(|d| d.bool("present").unwrap_or(true)).rev().collect()
}

fn enabled(d: &Descriptor) -> bool {
    d.bool("enab").unwrap_or(true)
}

fn shadow_from(d: &Descriptor, light: Light) -> Shadow {
    let global = d.bool("uglg").unwrap_or(false);
    Shadow {
        enabled: enabled(d),
        blend: blend_from(d, "Md  "),
        color: color_from(d, "Clr "),
        opacity: part(d, "Opct", 0.75),
        angle_deg: if global { light.angle } else { number(d, "lagl", light.angle) },
        use_global_light: global,
        distance: number(d, "Dstn", 0.0),
        spread: part(d, "Ckmt", 0.0),
        size: number(d, "blur", 0.0).max(0.0),
        contour: contour_from(d.descriptor("TrnS")),
        noise: part(d, "Nose", 0.0),
        knocks_out: d.bool("layerConceals").unwrap_or(true),
    }
}

/// The start of each effect object.
fn effect(class: &str, on: bool) -> Descriptor {
    Descriptor::new(class).with("enab", Item::Bool(on)).with("present", Item::Bool(true)).with("showInDialog", Item::Bool(true))
}

fn shadow_to(s: &Shadow, class: &str) -> Item {
    let mut d = effect(class, s.enabled)
        .with("Md  ", blend_to(s.blend))
        .with("Clr ", color::to_descriptor(s.color))
        .with("Opct", percent(s.opacity))
        .with("uglg", Item::Bool(s.use_global_light))
        .with("lagl", angle(s.angle_deg))
        .with("Dstn", pixels(s.distance))
        .with("Ckmt", pixels(s.spread * 100.0))
        .with("blur", pixels(s.size))
        .with("Nose", percent(s.noise))
        .with("AntA", Item::Bool(false))
        .with("TrnS", contour_to(&s.contour));
    if class == "DrSh" {
        d = d.with("layerConceals", Item::Bool(s.knocks_out));
    }
    Item::Descriptor(d)
}

fn glow_from(d: &Descriptor) -> Glow {
    Glow {
        enabled: enabled(d),
        blend: blend_from(d, "Md  "),
        opacity: part(d, "Opct", 0.75),
        // A glow with a gradient has only the color stops. The other values have no effect.
        fill: match d.descriptor("Clr ") {
            Some(c) => EffectFill::Color(color::from_descriptor(c).unwrap_or([0; 3])),
            None => fill_from(d).map_or(EffectFill::Color([255, 255, 190]), EffectFill::Gradient),
        },
        noise: part(d, "Nose", 0.0),
        precise: d.enumeration("GlwT") == Some("PrBL"),
        spread: part(d, "Ckmt", 0.0),
        size: number(d, "blur", 0.0).max(0.0),
        contour: contour_from(d.descriptor("TrnS")),
        range: part(d, "Inpr", 0.5),
        jitter: part(d, "ShdN", 0.0),
        source: if d.enumeration("glwS") == Some("SrcC") { GlowSource::Center } else { GlowSource::Edge },
    }
}

fn glow_to(g: &Glow, class: &str) -> Item {
    let mut d = effect(class, g.enabled).with("Md  ", blend_to(g.blend));
    d = match &g.fill {
        EffectFill::Gradient(f) => d.with("Grad", Item::Descriptor(super::gradient::stops_to(&f.stops, f.smoothness, "Custom"))),
        EffectFill::Color(c) => d.with("Clr ", color::to_descriptor(*c)),
        // A glow has no pattern in Photoshop.
        EffectFill::Pattern(_) => d.with("Clr ", color::to_descriptor([255, 255, 190])),
    };
    d = d
        .with("Opct", percent(g.opacity))
        .with("GlwT", enumeration("BETE", if g.precise { "PrBL" } else { "SfBL" }))
        .with("Ckmt", pixels(g.spread * 100.0))
        .with("blur", pixels(g.size))
        .with("Nose", percent(g.noise))
        .with("ShdN", percent(g.jitter))
        .with("AntA", Item::Bool(false))
        .with("TrnS", contour_to(&g.contour))
        .with("Inpr", percent(g.range));
    if class == "IrGl" {
        d = d.with("glwS", enumeration("IGSr", if g.source == GlowSource::Center { "SrcC" } else { "SrcE" }));
    }
    Item::Descriptor(d)
}

const BEVEL_STYLES: [(BevelStyle, &str); 5] = [
    (BevelStyle::OuterBevel, "OtrB"),
    (BevelStyle::InnerBevel, "InrB"),
    (BevelStyle::Emboss, "Embs"),
    (BevelStyle::PillowEmboss, "PlEb"),
    (BevelStyle::StrokeEmboss, "strokeEmboss"),
];
const TECHNIQUES: [(BevelTechnique, &str); 3] =
    [(BevelTechnique::Smooth, "SfBL"), (BevelTechnique::ChiselHard, "PrBL"), (BevelTechnique::ChiselSoft, "Slmt")];

fn bevel_from(d: &Descriptor, light: Light) -> Bevel {
    let global = d.bool("uglg").unwrap_or(false);
    let (style, technique) = (d.enumeration("bvlS"), d.enumeration("bvlT"));
    Bevel {
        enabled: enabled(d),
        style: BEVEL_STYLES.iter().find(|s| Some(s.1) == style).map_or(BevelStyle::InnerBevel, |s| s.0),
        technique: TECHNIQUES.iter().find(|t| Some(t.1) == technique).map_or(BevelTechnique::Smooth, |t| t.0),
        depth: number(d, "srgR", 100.0) / 100.0,
        up: d.enumeration("bvlD") != Some("Out "),
        size: number(d, "blur", 0.0).max(0.0),
        soften: number(d, "Sftn", 0.0).max(0.0),
        angle_deg: if global { light.angle } else { number(d, "lagl", light.angle) },
        altitude_deg: if global { light.altitude } else { number(d, "Lald", light.altitude) },
        use_global_light: global,
        gloss: contour_from(d.descriptor("TrnS")),
        highlight_blend: blend_from(d, "hglM"),
        highlight_color: color_from(d, "hglC"),
        highlight_opacity: part(d, "hglO", 0.75),
        shadow_blend: blend_from(d, "sdwM"),
        shadow_color: color_from(d, "sdwC"),
        shadow_opacity: part(d, "sdwO", 0.75),
        contour: if d.bool("useShape") == Some(true) { contour_from(d.descriptor("MpgS")) } else { Contour::default() },
    }
}

fn bevel_to(b: &Bevel) -> Item {
    let mut d = effect("ebbl", b.enabled)
        .with("hglM", blend_to(b.highlight_blend))
        .with("hglC", color::to_descriptor(b.highlight_color))
        .with("hglO", percent(b.highlight_opacity))
        .with("sdwM", blend_to(b.shadow_blend))
        .with("sdwC", color::to_descriptor(b.shadow_color))
        .with("sdwO", percent(b.shadow_opacity))
        .with("bvlT", enumeration("bvlT", TECHNIQUES.iter().find(|t| t.0 == b.technique).map_or("SfBL", |t| t.1)))
        .with("bvlS", enumeration("BESl", BEVEL_STYLES.iter().find(|s| s.0 == b.style).map_or("InrB", |s| s.1)))
        .with("uglg", Item::Bool(b.use_global_light))
        .with("lagl", angle(b.angle_deg))
        .with("Lald", angle(b.altitude_deg))
        .with("srgR", percent(b.depth))
        .with("blur", pixels(b.size))
        .with("bvlD", enumeration("BESs", if b.up { "In  " } else { "Out " }))
        .with("TrnS", contour_to(&b.gloss))
        .with("antialiasGloss", Item::Bool(false))
        .with("Sftn", pixels(b.soften))
        .with("useShape", Item::Bool(!b.contour.0.is_empty()));
    if !b.contour.0.is_empty() {
        d = d.with("MpgS", contour_to(&b.contour)).with("AntA", Item::Bool(false)).with("Inpr", percent(0.5));
    }
    Item::Descriptor(d.with("useTexture", Item::Bool(false)))
}

fn satin_from(d: &Descriptor) -> Satin {
    Satin {
        enabled: enabled(d),
        blend: blend_from(d, "Md  "),
        color: color_from(d, "Clr "),
        opacity: part(d, "Opct", 0.5),
        angle_deg: number(d, "lagl", 19.0),
        distance: number(d, "Dstn", 11.0),
        size: number(d, "blur", 14.0).max(0.0),
        contour: contour_from(d.descriptor("MpgS")),
        invert: d.bool("Invr").unwrap_or(true),
    }
}

fn satin_to(s: &Satin) -> Item {
    Item::Descriptor(
        effect("ChFX", s.enabled)
            .with("Md  ", blend_to(s.blend))
            .with("Clr ", color::to_descriptor(s.color))
            .with("AntA", Item::Bool(false))
            .with("Invr", Item::Bool(s.invert))
            .with("Opct", percent(s.opacity))
            .with("lagl", angle(s.angle_deg))
            .with("Dstn", pixels(s.distance))
            .with("blur", pixels(s.size))
            .with("MpgS", contour_to(&s.contour)),
    )
}

fn overlay_from(d: &Descriptor, fill: EffectFill) -> Overlay {
    Overlay { enabled: enabled(d), blend: blend_from(d, "Md  "), opacity: part(d, "Opct", 1.0), fill }
}

fn overlay_to(o: &Overlay, patterns: &mut Patterns) -> Item {
    let head = |class: &str| effect(class, o.enabled).with("Md  ", blend_to(o.blend)).with("Opct", percent(o.opacity));
    Item::Descriptor(match &o.fill {
        EffectFill::Color(c) => head("SoFi").with("Clr ", color::to_descriptor(*c)),
        EffectFill::Gradient(g) => fill_to(head("GrFl"), g),
        EffectFill::Pattern(p) => patterns.fill_to(head("patternFill"), p, "Algn"),
    })
}

fn stroke_from(d: &Descriptor, patterns: &Patterns) -> Stroke {
    let color = || EffectFill::Color(color_from(d, "Clr "));
    Stroke {
        enabled: enabled(d),
        size: number(d, "Sz  ", 3.0).max(0.0),
        position: match d.enumeration("Styl") {
            Some("InsF") => StrokePosition::Inside,
            Some("CtrF") => StrokePosition::Center,
            _ => StrokePosition::Outside,
        },
        blend: blend_from(d, "Md  "),
        opacity: part(d, "Opct", 1.0),
        fill: match d.enumeration("PntT") {
            Some("GrFl") => fill_from(d).map_or_else(color, EffectFill::Gradient),
            Some("Ptrn") => patterns.fill_from(d).map_or_else(color, EffectFill::Pattern),
            _ => color(),
        },
    }
}

fn stroke_to(s: &Stroke, patterns: &mut Patterns) -> Item {
    let (style, paint) = (
        match s.position {
            StrokePosition::Outside => "OutF",
            StrokePosition::Inside => "InsF",
            StrokePosition::Center => "CtrF",
        },
        match s.fill {
            EffectFill::Color(_) => "SClr",
            EffectFill::Gradient(_) => "GrFl",
            EffectFill::Pattern(_) => "Ptrn",
        },
    );
    let d = effect("FrFX", s.enabled)
        .with("Styl", enumeration("FStl", style))
        .with("PntT", enumeration("FrFl", paint))
        .with("Md  ", blend_to(s.blend))
        .with("Opct", percent(s.opacity))
        .with("Sz  ", pixels(s.size));
    Item::Descriptor(match &s.fill {
        EffectFill::Color(c) => d.with("Clr ", color::to_descriptor(*c)),
        EffectFill::Gradient(g) => fill_to(d, g),
        EffectFill::Pattern(p) => patterns.fill_to(d, p, "Lnkd"),
    })
}

/// Reads the descriptor of `lfx2`, `lmfx` or `lfxs`.
pub fn from_descriptor(d: &Descriptor, light: Light, patterns: &Patterns) -> LayerStyle {
    let first = |multi: &str, single: &str| objects(d, multi, single).into_iter().next_back();
    let mut overlays = Vec::new();
    // The draw order of Photoshop: patterns, gradients, colors.
    for o in objects(d, "patternFillMulti", "patternFill") {
        if let Some(p) = patterns.fill_from(o) {
            overlays.push(overlay_from(o, EffectFill::Pattern(p)));
        }
    }
    for o in objects(d, "gradientFillMulti", "GrFl") {
        if let Some(g) = fill_from(o) {
            overlays.push(overlay_from(o, EffectFill::Gradient(g)));
        }
    }
    for o in objects(d, "solidFillMulti", "SoFi") {
        overlays.push(overlay_from(o, EffectFill::Color(color_from(o, "Clr "))));
    }
    LayerStyle {
        enabled: d.bool("masterFXSwitch").unwrap_or(true),
        drop_shadows: objects(d, "dropShadowMulti", "DrSh").into_iter().map(|d| shadow_from(d, light)).collect(),
        inner_shadows: objects(d, "innerShadowMulti", "IrSh").into_iter().map(|d| shadow_from(d, light)).collect(),
        outer_glow: first("", "OrGl").map(glow_from),
        inner_glow: first("", "IrGl").map(glow_from),
        bevel: first("", "ebbl").map(|d| bevel_from(d, light)),
        satin: first("", "ChFX").map(satin_from),
        overlays,
        strokes: objects(d, "frameFXMulti", "FrFX").into_iter().map(|d| stroke_from(d, patterns)).collect(),
        blend_if: Default::default(),
    }
}

fn overlays(style: &LayerStyle, kind: fn(&EffectFill) -> bool) -> Vec<&Overlay> {
    style.overlays.iter().rev().filter(|o| kind(&o.fill)).collect()
}

/// True when the style has more than one effect of the same kind. Only `lmfx` can store it.
pub fn is_multi(style: &LayerStyle) -> bool {
    style.drop_shadows.len() > 1
        || style.inner_shadows.len() > 1
        || style.strokes.len() > 1
        || overlays(style, |f| matches!(f, EffectFill::Color(_))).len() > 1
        || overlays(style, |f| matches!(f, EffectFill::Gradient(_))).len() > 1
        || overlays(style, |f| matches!(f, EffectFill::Pattern(_))).len() > 1
}

/// True when the style has at least one effect. "Blend If" ranges are not an effect.
pub fn has_effects(style: &LayerStyle) -> bool {
    !(style.drop_shadows.is_empty()
        && style.inner_shadows.is_empty()
        && style.strokes.is_empty()
        && style.overlays.is_empty()
        && style.outer_glow.is_none()
        && style.inner_glow.is_none()
        && style.bevel.is_none()
        && style.satin.is_none())
}

/// `multi`: write lists for the kinds of effects that can have more than one instance, as
/// `lmfx` needs them. Otherwise the result has the top effect of each kind, for `lfx2`.
pub fn to_descriptor(style: &LayerStyle, multi: bool, patterns: &mut Patterns) -> Descriptor {
    let mut d = Descriptor::new("null").with("Scl ", percent(1.0)).with("masterFXSwitch", Item::Bool(style.enabled));
    let mut count = 0;
    let mut add = |d: &mut Descriptor, list: &str, single: &str, mut items: Vec<Item>| {
        count += items.len();
        if items.is_empty() {
            return;
        }
        let item = if multi && !list.is_empty() { Item::List(items) } else { items.swap_remove(0) };
        d.set(if multi && !list.is_empty() { list } else { single }, item);
    };
    add(&mut d, "dropShadowMulti", "DrSh", style.drop_shadows.iter().rev().map(|s| shadow_to(s, "DrSh")).collect());
    add(&mut d, "innerShadowMulti", "IrSh", style.inner_shadows.iter().rev().map(|s| shadow_to(s, "IrSh")).collect());
    add(&mut d, "", "OrGl", style.outer_glow.iter().map(|g| glow_to(g, "OrGl")).collect());
    add(&mut d, "", "IrGl", style.inner_glow.iter().map(|g| glow_to(g, "IrGl")).collect());
    add(&mut d, "", "ebbl", style.bevel.iter().map(bevel_to).collect());
    add(&mut d, "", "ChFX", style.satin.iter().map(satin_to).collect());
    let mut fills = |kind| overlays(style, kind).into_iter().map(|o| overlay_to(o, patterns)).collect::<Vec<_>>();
    let (solid, gradient, pattern) = (
        fills(|f| matches!(f, EffectFill::Color(_))),
        fills(|f| matches!(f, EffectFill::Gradient(_))),
        fills(|f| matches!(f, EffectFill::Pattern(_))),
    );
    add(&mut d, "solidFillMulti", "SoFi", solid);
    add(&mut d, "gradientFillMulti", "GrFl", gradient);
    add(&mut d, "patternFillMulti", "patternFill", pattern);
    add(&mut d, "frameFXMulti", "FrFX", style.strokes.iter().rev().map(|s| stroke_to(s, patterns)).collect());
    if multi {
        d = d.with("numModifyingFX", Item::Int(count as i32));
    }
    d
}

/// Reads the block `lrFX` of Photoshop 5 and 6.
pub fn read_old(data: &[u8], light: Light) -> Result<LayerStyle, String> {
    let mut r = Reader::new(data);
    r.u16()?;
    let n = r.u16()? as usize;
    let mut style = LayerStyle { enabled: true, ..Default::default() };
    for _ in 0..n.min(64) {
        r.skip(4)?;
        let key: [u8; 4] = r.array()?;
        let size = r.length(false)?;
        let _ = read_old_effect(&key, &mut Reader::new(r.take(size)?), light, &mut style);
    }
    Ok(style)
}

fn fixed(r: &mut Reader) -> Result<f32, String> {
    Ok(r.i32()? as f32 / 65536.0)
}

fn old_color(r: &mut Reader) -> Result<[u8; 3], String> {
    Ok(FileColor::read(r)?.to_rgb().unwrap_or([0; 3]))
}

fn old_blend(r: &mut Reader) -> Result<BlendMode, String> {
    r.skip(4)?;
    Ok(blend::from_psd_key(&r.array()?).unwrap_or(BlendMode::Normal))
}

fn read_old_effect(key: &[u8; 4], r: &mut Reader, light: Light, style: &mut LayerStyle) -> Result<(), String> {
    let version = r.u32()?;
    match key {
        b"cmnS" => style.enabled = r.flag()?,
        b"dsdw" | b"isdw" => {
            let (size, spread, angle, distance) = (fixed(r)?, fixed(r)?, fixed(r)?, fixed(r)?);
            let color = old_color(r)?;
            let blend = old_blend(r)?;
            let (enabled, global) = (r.flag()?, r.flag()?);
            let shadow = Shadow {
                enabled,
                blend,
                color,
                opacity: r.u8()? as f32 / 255.0,
                angle_deg: if global { light.angle } else { angle },
                use_global_light: global,
                distance,
                spread: spread.clamp(0.0, 100.0) / 100.0,
                size: size.max(0.0),
                contour: Contour::default(),
                noise: 0.0,
                knocks_out: true,
            };
            if key == b"dsdw" { style.drop_shadows.push(shadow) } else { style.inner_shadows.push(shadow) }
        }
        b"oglw" | b"iglw" => {
            let (size, spread) = (fixed(r)?, fixed(r)?);
            let color = old_color(r)?;
            let blend = old_blend(r)?;
            let glow = Glow {
                enabled: r.flag()?,
                blend,
                opacity: r.u8()? as f32 / 255.0,
                fill: EffectFill::Color(color),
                noise: 0.0,
                precise: false,
                spread: spread.clamp(0.0, 100.0) / 100.0,
                size: size.max(0.0),
                contour: Contour::default(),
                range: 0.5,
                jitter: 0.0,
                // The field "invert" of an inner glow puts the glow in the center.
                source: if key == b"iglw" && version == 2 && r.flag()? { GlowSource::Center } else { GlowSource::Edge },
            };
            *if key == b"oglw" { &mut style.outer_glow } else { &mut style.inner_glow } = Some(glow);
        }
        b"bevl" => {
            let (angle, depth, size) = (fixed(r)?, fixed(r)?, fixed(r)?);
            let (highlight_blend, shadow_blend) = (old_blend(r)?, old_blend(r)?);
            let (highlight_color, shadow_color) = (old_color(r)?, old_color(r)?);
            let kind = r.u8()?;
            let (hi, lo) = (r.u8()? as f32 / 255.0, r.u8()? as f32 / 255.0);
            let (enabled, global) = (r.flag()?, r.flag()?);
            style.bevel = Some(Bevel {
                enabled,
                style: match kind {
                    1 => BevelStyle::OuterBevel,
                    3 => BevelStyle::Emboss,
                    4 => BevelStyle::PillowEmboss,
                    _ => BevelStyle::InnerBevel,
                },
                technique: BevelTechnique::Smooth,
                depth: depth.max(0.0) / 100.0,
                up: r.u8()? == 0,
                size: size.max(0.0),
                soften: 0.0,
                angle_deg: if global { light.angle } else { angle },
                altitude_deg: light.altitude,
                use_global_light: global,
                gloss: Contour::default(),
                highlight_blend,
                highlight_color,
                highlight_opacity: hi,
                shadow_blend,
                shadow_color,
                shadow_opacity: lo,
                contour: Contour::default(),
            });
        }
        b"sofi" => {
            let blend = old_blend(r)?;
            let color = old_color(r)?;
            let opacity = r.u8()? as f32 / 255.0;
            style.overlays.push(Overlay { enabled: r.flag()?, blend, opacity, fill: EffectFill::Color(color) });
        }
        _ => {}
    }
    Ok(())
}

/// Writes the block `lrFX`. It has one effect of each old kind.
pub fn write_old(style: &LayerStyle) -> Vec<u8> {
    let mut items: Vec<(&[u8; 4], Vec<u8>)> = Vec::new();
    let mut v = Vec::new();
    Put::u32(&mut v, 0);
    v.put(&[style.enabled as u8, 0, 0]);
    items.push((b"cmnS", v));
    let fixed = |v: &mut Vec<u8>, x: f32| Put::i32(v, (x * 65536.0).round() as i32);
    let mode = |v: &mut Vec<u8>, m: BlendMode| {
        v.put(b"8BIM");
        v.put(&blend::psd_key(blend::photoshop_mode(m)).unwrap_or(*b"norm"));
    };
    let byte = |x: f32| color::to_u8(x);
    let rgb = |v: &mut Vec<u8>, c: [u8; 3]| FileColor::from_rgb(c).write(v);
    for (key, s) in [(b"dsdw", style.drop_shadows.last()), (b"isdw", style.inner_shadows.last())] {
        let Some(s) = s else { continue };
        let mut v = Vec::new();
        Put::u32(&mut v, 2);
        for x in [s.size, s.spread * 100.0, s.angle_deg, s.distance] {
            fixed(&mut v, x);
        }
        rgb(&mut v, s.color);
        mode(&mut v, s.blend);
        v.put(&[s.enabled as u8, s.use_global_light as u8, byte(s.opacity)]);
        rgb(&mut v, s.color);
        items.push((key, v));
    }
    for (key, g) in [(b"oglw", &style.outer_glow), (b"iglw", &style.inner_glow)] {
        let Some(g) = g else { continue };
        let c = match &g.fill {
            EffectFill::Color(c) => *c,
            EffectFill::Gradient(f) => f.stops.first().map_or([255, 255, 190], |s| s.color),
            EffectFill::Pattern(_) => [255, 255, 190],
        };
        let mut v = Vec::new();
        Put::u32(&mut v, 2);
        fixed(&mut v, g.size);
        fixed(&mut v, g.spread * 100.0);
        rgb(&mut v, c);
        mode(&mut v, g.blend);
        v.put(&[g.enabled as u8, byte(g.opacity)]);
        if key == b"iglw" {
            v.push((g.source == GlowSource::Center) as u8);
        }
        rgb(&mut v, c);
        items.push((key, v));
    }
    if let Some(b) = &style.bevel {
        let mut v = Vec::new();
        Put::u32(&mut v, 2);
        for x in [b.angle_deg, b.depth * 100.0, b.size] {
            fixed(&mut v, x);
        }
        mode(&mut v, b.highlight_blend);
        mode(&mut v, b.shadow_blend);
        rgb(&mut v, b.highlight_color);
        rgb(&mut v, b.shadow_color);
        let kind = match b.style {
            BevelStyle::OuterBevel => 1,
            BevelStyle::InnerBevel => 2,
            BevelStyle::Emboss => 3,
            BevelStyle::PillowEmboss | BevelStyle::StrokeEmboss => 4,
        };
        v.put(&[kind, byte(b.highlight_opacity), byte(b.shadow_opacity), b.enabled as u8, b.use_global_light as u8, !b.up as u8]);
        rgb(&mut v, b.highlight_color);
        rgb(&mut v, b.shadow_color);
        items.push((b"bevl", v));
    }
    if let Some((o, c)) = style.overlays.iter().rev().find_map(|o| match &o.fill {
        EffectFill::Color(c) => Some((o, *c)),
        _ => None,
    }) {
        let mut v = Vec::new();
        Put::u32(&mut v, 2);
        mode(&mut v, o.blend);
        rgb(&mut v, c);
        v.put(&[byte(o.opacity), o.enabled as u8]);
        rgb(&mut v, c);
        items.push((b"sofi", v));
    }
    let mut out = Vec::new();
    Put::u16(&mut out, 0);
    Put::u16(&mut out, items.len() as u16);
    for (key, v) in items {
        out.put(b"8BIM");
        out.put(key);
        Put::u32(&mut out, v.len() as u32);
        out.put(&v);
    }
    out.pad(0, 4);
    out
}

/// "Blend If" data of a layer record: 8 bytes for gray, then 8 bytes for each channel. Each
/// part has the black and white limits of this layer and of the layers below.
pub fn ranges_from(data: &[u8], channels: usize) -> [BlendRange; 4] {
    let mut out = [BlendRange::default(); 4];
    for (range, v) in out.iter_mut().zip(data.chunks_exact(8)).take(1 + channels.min(3)) {
        range.this_layer.copy_from_slice(&v[..4]);
        range.underlying.copy_from_slice(&v[4..]);
    }
    out
}

/// Changes the first ranges in `data` and keeps the others.
pub fn ranges_to(ranges: &[BlendRange; 4], data: &[u8], channels: usize) -> Vec<u8> {
    let used = 1 + channels.min(3);
    let mut out = data.to_vec();
    // Photoshop writes 5 ranges for RGB: gray, the 3 colors and one more.
    let size = 8 * (channels + 2).max(5);
    while out.len() < size {
        out.extend_from_slice(&[0, 0, 255, 255]);
    }
    for (range, v) in ranges.iter().zip(out.chunks_exact_mut(8)).take(used) {
        v[..4].copy_from_slice(&range.this_layer);
        v[4..].copy_from_slice(&range.underlying);
    }
    out
}

fn rgba(c: [u8; 3]) -> Rgba8 {
    Rgba8::new(c[0], c[1], c[2], 255)
}

fn rgb(c: Rgba8) -> [u8; 3] {
    [c.r, c.g, c.b]
}

/// The nearest effects of the base format. The base compositor draws them when the layer has
/// no complete style.
pub fn to_base(style: &LayerStyle) -> LayerEffects {
    let mut out = LayerEffects::none();
    out.effects_enabled = style.enabled;
    let byte = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    let short = |v: f32| v.round().clamp(-30000.0, 30000.0) as i16;
    if let Some(s) = style.drop_shadows.iter().rev().find(|s| s.enabled) {
        out.drop_shadow_on = true;
        out.drop_shadow_color = rgba(s.color);
        out.drop_shadow_opacity = byte(s.opacity * 255.0);
        // The angle is the direction of the light. The shadow is on the other side.
        let (sin, cos) = s.angle_deg.to_radians().sin_cos();
        out.drop_shadow_dx = short(-cos * s.distance);
        out.drop_shadow_dy = short(sin * s.distance);
        out.drop_shadow_blur = byte(s.size);
    }
    if let Some(g) = style.outer_glow.as_ref().filter(|g| g.enabled) {
        out.outer_glow_on = true;
        if let EffectFill::Color(c) = g.fill {
            out.outer_glow_color = rgba(c);
        }
        out.outer_glow_opacity = byte(g.opacity * 255.0);
        out.outer_glow_radius = byte(g.size);
    }
    if let Some(s) = style.strokes.iter().rev().find(|s| s.enabled) {
        out.stroke_on = true;
        if let EffectFill::Color(c) = s.fill {
            out.stroke_color = rgba(c);
        }
        out.stroke_width = byte(s.size);
    }
    for o in style.overlays.iter().filter(|o| o.enabled) {
        if let EffectFill::Color(c) = o.fill {
            out.color_overlay_on = true;
            out.color_overlay_color = rgba(c);
            out.color_overlay_opacity = byte(o.opacity * 255.0);
        }
    }
    out
}

/// The complete style for effects of the base format. `None` when the layer has no effect.
pub fn from_base(e: &LayerEffects, x: Option<&ExtendedLayerStyle>) -> Option<LayerStyle> {
    let mut style = LayerStyle { enabled: e.effects_enabled, ..Default::default() };
    if e.drop_shadow_on {
        let (dx, dy) = (e.drop_shadow_dx as f32, e.drop_shadow_dy as f32);
        style.drop_shadows.push(Shadow {
            enabled: true,
            blend: BlendMode::Normal,
            color: rgb(e.drop_shadow_color),
            opacity: e.drop_shadow_opacity as f32 / 255.0,
            angle_deg: dy.atan2(-dx).to_degrees(),
            use_global_light: false,
            distance: dx.hypot(dy),
            spread: 0.0,
            size: e.drop_shadow_blur as f32,
            contour: Contour::default(),
            noise: 0.0,
            knocks_out: true,
        });
    }
    let glow = |color: Rgba8, opacity: u8, size: f32| Glow {
        enabled: true,
        blend: BlendMode::Normal,
        opacity: opacity as f32 / 255.0,
        fill: EffectFill::Color(rgb(color)),
        noise: 0.0,
        precise: false,
        spread: 0.0,
        size,
        contour: Contour::default(),
        range: 0.5,
        jitter: 0.0,
        source: GlowSource::Edge,
    };
    if e.outer_glow_on {
        style.outer_glow = Some(glow(e.outer_glow_color, e.outer_glow_opacity, e.outer_glow_radius as f32));
    }
    if e.stroke_on {
        style.strokes.push(Stroke {
            enabled: true,
            size: e.stroke_width as f32,
            position: StrokePosition::Outside,
            blend: BlendMode::Normal,
            opacity: 1.0,
            fill: EffectFill::Color(rgb(e.stroke_color)),
        });
    }
    if let Some(x) = x {
        if x.inner_shadow_on {
            style.inner_shadows.push(Shadow {
                enabled: true,
                blend: BlendMode::Multiply,
                color: rgb(x.inner_shadow_color),
                opacity: x.inner_shadow_opacity as f32 / 255.0,
                angle_deg: 120.0,
                use_global_light: false,
                distance: 4.0,
                spread: 0.0,
                size: 6.0,
                contour: Contour::default(),
                noise: 0.0,
                knocks_out: true,
            });
        }
        if x.inner_glow_on {
            style.inner_glow = Some(glow(x.inner_glow_color, x.inner_glow_opacity, 8.0));
        }
        if x.satin_on {
            style.satin = Some(Satin {
                enabled: true,
                blend: BlendMode::Multiply,
                color: [0; 3],
                opacity: x.satin_opacity as f32 / 255.0,
                angle_deg: 19.0,
                distance: 11.0,
                size: 14.0,
                contour: Contour::default(),
                invert: true,
            });
        }
        if x.gradient_overlay_on {
            let stop = |pos: f32, c: Rgba8| GradientStop { pos, color: rgb(c), opacity: c.a as f32 / 255.0 };
            style.overlays.push(Overlay {
                enabled: true,
                blend: BlendMode::Normal,
                opacity: x.grad_opacity as f32 / 255.0,
                fill: EffectFill::Gradient(GradientFill {
                    stops: vec![stop(0.0, x.grad_start), stop(1.0, x.grad_end)],
                    style: GradientStyle::Linear,
                    // The base effect goes from the top to the bottom.
                    angle_deg: -90.0,
                    scale: 1.0,
                    reverse: false,
                    align_with_layer: true,
                    dither: false,
                    smoothness: 0.0,
                }),
            });
        }
        if x.bevel_on {
            style.bevel = Some(Bevel {
                enabled: true,
                style: BevelStyle::InnerBevel,
                technique: BevelTechnique::Smooth,
                depth: 1.0,
                up: true,
                size: x.bevel_depth as f32,
                soften: 0.0,
                angle_deg: 120.0,
                altitude_deg: 30.0,
                use_global_light: false,
                gloss: Contour::default(),
                highlight_blend: BlendMode::Screen,
                highlight_color: [255; 3],
                highlight_opacity: 0.75,
                shadow_blend: BlendMode::Multiply,
                shadow_color: [0; 3],
                shadow_opacity: 0.75,
                contour: Contour::default(),
            });
        }
        // The base format has a soft edge of 16 levels outside of the range.
        let range = |lo: u8, hi: u8| match (lo, hi) {
            (0, 255) => [0, 0, 255, 255],
            _ => [lo.saturating_sub(16), lo, hi.max(lo), hi.max(lo).saturating_add(16)],
        };
        style.blend_if[0] =
            BlendRange { this_layer: range(x.blend_if_this_lo, x.blend_if_this_hi), underlying: range(x.blend_if_under_lo, x.blend_if_under_hi) };
    }
    if e.color_overlay_on {
        style.overlays.push(Overlay {
            enabled: true,
            blend: BlendMode::Normal,
            opacity: e.color_overlay_opacity as f32 / 255.0,
            fill: EffectFill::Color(rgb(e.color_overlay_color)),
        });
    }
    (has_effects(&style) || style.blend_if != [BlendRange::default(); 4]).then_some(style)
}

/// The name of an effect for the list of results.
pub fn names(style: &LayerStyle) -> Vec<&'static str> {
    let mut out = Vec::new();
    let mut add = |n: usize, name| out.extend(std::iter::repeat_n(name, n));
    add(style.drop_shadows.len(), "dropShadow");
    add(style.inner_shadows.len(), "innerShadow");
    add(style.outer_glow.iter().len(), "outerGlow");
    add(style.inner_glow.iter().len(), "innerGlow");
    add(style.bevel.iter().len(), "bevel");
    add(style.satin.iter().len(), "satin");
    add(style.overlays.len(), "overlay");
    add(style.strokes.len(), "stroke");
    out
}

/// Reads the block of a fill layer.
pub fn fill_layer_from(key: &[u8; 4], d: &Descriptor, patterns: &Patterns) -> Option<EffectFill> {
    match key {
        b"SoCo" => Some(EffectFill::Color(color_from(d, "Clr "))),
        b"GdFl" => fill_from(d).map(EffectFill::Gradient),
        b"PtFl" => patterns.fill_from(d).map(EffectFill::Pattern),
        _ => None,
    }
}

/// The key of the block and the descriptor of a fill layer.
pub fn fill_layer_to(fill: &EffectFill, patterns: &mut Patterns) -> (&'static [u8; 4], Descriptor) {
    let d = Descriptor::new("null");
    match fill {
        EffectFill::Color(c) => (b"SoCo", d.with("Clr ", color::to_descriptor(*c))),
        EffectFill::Gradient(g) => (b"GdFl", fill_to(d, g)),
        EffectFill::Pattern(p) => (b"PtFl", patterns.fill_to(d, p, "Algn")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::psd::bytes::Blob;
    use crate::studio5::psd::model::{Blocks, File};
    use crate::studio5::psd::tests::file;

    fn json(s: &LayerStyle) -> String {
        serde_json::to_string(s).unwrap()
    }

    fn block(layer: usize, key: &[u8; 4]) -> Blob {
        let f = File::parse(&Blob::from(file("layers.psd"))).unwrap();
        f.records()[layer].blocks.block(key).unwrap().clone()
    }

    #[test]
    fn effects_of_a_file_have_all_parameters() {
        let data = block(3, b"lfx2");
        let d = Descriptor::parse_versioned(&data[4..]).unwrap().0;
        let light = Light { angle: 77.0, altitude: 33.0 };
        let s = from_descriptor(&d, light, &Patterns::default());
        assert!(s.enabled);
        assert_eq!(names(&s), ["dropShadow", "innerShadow", "outerGlow", "innerGlow", "bevel", "satin", "overlay", "overlay", "stroke"]);
        let shadow = &s.drop_shadows[0];
        assert_eq!((shadow.angle_deg, shadow.distance, shadow.spread, shadow.size, shadow.opacity), (120.0, 5.0, 0.25, 6.0, 0.75));
        assert_eq!((shadow.blend, shadow.color, shadow.noise), (BlendMode::Multiply, [10, 20, 30], 0.05));
        let bevel = s.bevel.as_ref().unwrap();
        // This effect uses the global light.
        assert_eq!((bevel.angle_deg, bevel.altitude_deg, bevel.depth, bevel.up), (77.0, 33.0, 1.5, false));
        assert_eq!((bevel.style, bevel.technique), (BevelStyle::Emboss, BevelTechnique::ChiselHard));
        let glow = s.inner_glow.as_ref().unwrap();
        assert!(matches!(&glow.fill, EffectFill::Gradient(g) if g.stops.len() == 2 && g.stops[1].opacity == 0.5));
        assert_eq!((glow.source, glow.precise), (GlowSource::Center, true));
        assert_eq!(s.outer_glow.as_ref().unwrap().contour.0.len(), 3);
        // The gradient is below the color.
        assert!(matches!(&s.overlays[0].fill, EffectFill::Gradient(g) if g.reverse && g.angle_deg == 90.0 && g.scale == 1.2));
        assert!(matches!(s.overlays[1].fill, EffectFill::Color([0, 128, 0])));
        assert_eq!((s.strokes[0].size, s.strokes[0].position), (3.0, StrokePosition::Outside));

        let multi = block(5, b"lmfx");
        let d = Descriptor::parse_versioned(&multi[4..]).unwrap().0;
        let s = from_descriptor(&d, light, &Patterns::default());
        // The first object of the file is the top shadow, so it is last here.
        assert_eq!(s.drop_shadows.iter().map(|s| s.angle_deg).collect::<Vec<_>>(), [45.0, 90.0]);
        assert!(is_multi(&s));
    }

    #[test]
    fn a_style_returns_to_the_same_values() {
        let mut patterns = Patterns::default();
        for (layer, key, multi) in [(3, b"lfx2", false), (5, b"lmfx", true)] {
            let data = block(layer, key);
            let d = Descriptor::parse_versioned(&data[4..]).unwrap().0;
            let s = from_descriptor(&d, Light::default(), &patterns);
            let new = to_descriptor(&s, multi, &mut patterns);
            let back = from_descriptor(&new, Light::default(), &patterns);
            assert_eq!(json(&back), json(&s));
            // The change of one value changes only this value in the file.
            let mut changed = s.clone();
            changed.drop_shadows[0].size = 9.0;
            let bytes = crate::studio5::descriptor::patch_versioned(&data[4..], &new, &to_descriptor(&changed, multi, &mut patterns)).unwrap();
            let size = Descriptor::parse_versioned(&data[4..]).unwrap().1;
            assert_eq!(bytes.len(), size);
            assert!((0..size).filter(|&i| bytes[i] != data[4 + i]).count() <= 3);
        }
    }

    #[test]
    fn old_effects_have_the_layout_of_the_format() {
        let data = block(3, b"lfx2");
        let d = Descriptor::parse_versioned(&data[4..]).unwrap().0;
        let s = from_descriptor(&d, Light::default(), &Patterns::default());
        let v = write_old(&s);
        let mut r = Reader::new(&v);
        r.skip(4).unwrap();
        let mut sizes = Vec::new();
        while r.remaining() > 12 {
            r.skip(4).unwrap();
            let key: [u8; 4] = r.array().unwrap();
            let n = r.length(false).unwrap();
            r.skip(n).unwrap();
            sizes.push((String::from_utf8_lossy(&key).into_owned(), n));
        }
        let sizes: Vec<_> = sizes.iter().map(|(k, n)| (k.as_str(), *n)).collect();
        // The sizes of version 2 in the specification.
        assert_eq!(sizes, [("cmnS", 7), ("dsdw", 51), ("isdw", 51), ("oglw", 42), ("iglw", 43), ("bevl", 78), ("sofi", 34)]);
        let back = read_old(&v, Light::default()).unwrap();
        let (a, b) = (&s.drop_shadows[0], &back.drop_shadows[0]);
        assert_eq!((a.color, a.angle_deg, a.distance, a.size, a.blend), (b.color, b.angle_deg, b.distance, b.size, b.blend));
        assert!((a.opacity - b.opacity).abs() < 0.003);
        assert_eq!(back.bevel.as_ref().unwrap().style, BevelStyle::Emboss);
        assert_eq!(back.bevel.as_ref().unwrap().up, s.bevel.as_ref().unwrap().up);
        assert_eq!(write_old(&back), write_old(&read_old(&write_old(&back), Light::default()).unwrap()));
        for n in 0..v.len() {
            let _ = read_old(&v[..n], Light::default());
        }
    }

    #[test]
    fn blend_if_ranges_keep_the_other_channels() {
        let data: Vec<u8> = (0..40).collect();
        let r = ranges_from(&data, 3);
        assert_eq!(r[0], BlendRange { this_layer: [0, 1, 2, 3], underlying: [4, 5, 6, 7] });
        assert_eq!(ranges_to(&r, &data, 3), data);
        // A gray document has one color channel.
        assert_eq!(ranges_from(&data, 1)[2], BlendRange::default());
        assert_eq!(ranges_to(&Default::default(), &[], 3), [0, 0, 255, 255].repeat(10));
    }

    #[test]
    fn effects_of_the_base_format_change_to_a_style_and_back() {
        let mut e = LayerEffects::none();
        assert!(from_base(&e, None).is_none());
        (e.drop_shadow_on, e.stroke_on, e.color_overlay_on, e.outer_glow_on) = (true, true, true, true);
        let s = from_base(&e, None).unwrap();
        let back = to_base(&s);
        assert_eq!((back.drop_shadow_dx, back.drop_shadow_dy, back.drop_shadow_opacity), (4, 6, 150));
        assert_eq!((back.stroke_width, back.outer_glow_radius, back.color_overlay_opacity), (3, 10, 128));
    }
}
