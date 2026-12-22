//! The Layer Style window: all effects of one layer with their parameters, and the Blend If ranges.
//!
//! The window works on a copy of the style that is in the state of the Layers panel, so that the color picker can change
//! it while this window is closed. Each change goes to the document at once as a preview. Cancel puts the old style back,
//! and OK makes one undo step.
//!
//! The engine has two forms of a style: the complete [`LayerStyle`], and the older fields in the layer. This module
//! writes both, so that each version of the compositor shows the same effects.

use std::sync::Arc;
use std::time::Duration;

use rune::time::Instant;

use rattlecraft_engine::color::{BlendMode, Rgba8};
use rattlecraft_engine::doc::{Layer, LayerEffects, LayerKind};
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio_pro3::ExtendedLayerStyle;
use rattlecraft_engine::studio5::compositor::style::{
    Bevel, BevelStyle, BevelTechnique, BlendRange, Contour, EffectFill, Glow, GlowSource, GradientFill, GradientStop, GradientStyle, LayerStyle,
    Overlay, PatternFill, Satin, Shadow, Stroke, StrokePosition,
};
use rune::{Color, Drag, El, LineCap, Phase, Pixels, Shape, SurfaceFit, canvas, col, el, icon, row, text};

use super::{Dialog, Place, color_picker};
use crate::app::AppState;
use crate::panels::layers::mode_list;
use crate::scenes::Scene;
use crate::ui::tokens::*;
use crate::ui::{Button, Edit, Num, Ui, icons, measure};

const SIZE: [f32; 2] = [720.0, 520.0];
const LIST_W: f32 = 196.0;
/// The width of the controls, and of one of the two columns.
const RIGHT: f32 = 500.0;
const COL: f32 = 240.0;

// ---- Effects of a layer ----

/// One effect of a style. The number is the place in the list of effects of the same kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectRef {
    Bevel,
    Stroke(usize),
    InnerShadow(usize),
    InnerGlow,
    Satin,
    ColorOverlay(usize),
    GradientOverlay(usize),
    PatternOverlay(usize),
    OuterGlow,
    DropShadow(usize),
}

impl EffectRef {
    pub fn key(self) -> String {
        match self {
            Self::Bevel => "bevel".into(),
            Self::Stroke(n) => format!("stroke-{n}"),
            Self::InnerShadow(n) => format!("inner-shadow-{n}"),
            Self::InnerGlow => "inner-glow".into(),
            Self::Satin => "satin".into(),
            Self::ColorOverlay(n) => format!("color-{n}"),
            Self::GradientOverlay(n) => format!("gradient-{n}"),
            Self::PatternOverlay(n) => format!("pattern-{n}"),
            Self::OuterGlow => "outer-glow".into(),
            Self::DropShadow(n) => format!("drop-shadow-{n}"),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Bevel => "Bevel and emboss",
            Self::Stroke(_) => "Stroke",
            Self::InnerShadow(_) => "Inner shadow",
            Self::InnerGlow => "Inner glow",
            Self::Satin => "Satin",
            Self::ColorOverlay(_) => "Color overlay",
            Self::GradientOverlay(_) => "Gradient overlay",
            Self::PatternOverlay(_) => "Pattern overlay",
            Self::OuterGlow => "Outer glow",
            Self::DropShadow(_) => "Drop shadow",
        }
    }

    /// True if a layer can have more than one effect of this kind.
    fn repeats(self) -> bool {
        matches!(self, Self::Stroke(_) | Self::InnerShadow(_) | Self::ColorOverlay(_) | Self::GradientOverlay(_) | Self::DropShadow(_))
    }
}

pub struct Effect {
    pub at: EffectRef,
    pub on: bool,
}

fn overlay_ref(o: &Overlay, n: usize) -> EffectRef {
    match o.fill {
        EffectFill::Color(_) => EffectRef::ColorOverlay(n),
        EffectFill::Gradient(_) => EffectRef::GradientOverlay(n),
        EffectFill::Pattern(_) => EffectRef::PatternOverlay(n),
    }
}

/// The effects that a style contains, in the order of the list from top to bottom.
fn list_of(s: &LayerStyle) -> Vec<Effect> {
    let mut out = Vec::new();
    let mut add = |at: EffectRef, on: bool| out.push(Effect { at, on });
    if let Some(e) = &s.bevel {
        add(EffectRef::Bevel, e.enabled);
    }
    for (n, e) in s.strokes.iter().enumerate().rev() {
        add(EffectRef::Stroke(n), e.enabled);
    }
    for (n, e) in s.inner_shadows.iter().enumerate().rev() {
        add(EffectRef::InnerShadow(n), e.enabled);
    }
    if let Some(e) = &s.inner_glow {
        add(EffectRef::InnerGlow, e.enabled);
    }
    if let Some(e) = &s.satin {
        add(EffectRef::Satin, e.enabled);
    }
    for kind in 0..3 {
        for (n, e) in s.overlays.iter().enumerate().rev() {
            let at = overlay_ref(e, n);
            let same = matches!((kind, at), (0, EffectRef::ColorOverlay(_)) | (1, EffectRef::GradientOverlay(_)) | (2, EffectRef::PatternOverlay(_)));
            if same {
                add(at, e.enabled);
            }
        }
    }
    if let Some(e) = &s.outer_glow {
        add(EffectRef::OuterGlow, e.enabled);
    }
    for (n, e) in s.drop_shadows.iter().enumerate().rev() {
        add(EffectRef::DropShadow(n), e.enabled);
    }
    out
}

/// The style of a layer. A layer without a complete style has the effects of the older fields.
pub fn style_of(s: &StudioSession, l: &Layer) -> LayerStyle {
    match s.v5.compositor.styles.get(&l.id) {
        Some(style) => style.clone(),
        None => from_fields(&l.effects, s.ext_styles.get(&l.id)),
    }
}

pub fn effects(s: &StudioSession, l: &Layer) -> Vec<Effect> {
    list_of(&style_of(s, l))
}

pub fn has_effects(s: &StudioSession, l: &Layer) -> bool {
    !effects(s, l).is_empty()
}

pub fn effects_on(s: &StudioSession, l: &Layer) -> bool {
    style_of(s, l).enabled
}

pub fn effect_on(s: &StudioSession, l: &Layer, at: EffectRef) -> bool {
    effects(s, l).iter().any(|e| e.at == at && e.on)
}

fn change_style(st: &mut AppState, label: &str, id: u32, f: impl FnOnce(&mut LayerStyle)) {
    st.commit_typing();
    let Some(l) = st.session().doc.layers.iter().find(|l| l.id == id) else { return };
    let mut style = style_of(st.session(), l);
    f(&mut style);
    st.edit_once(label, |s| put_style(s, id, style));
}

pub fn toggle_all(st: &mut AppState, id: u32) {
    change_style(st, "Layer Effects Visibility", id, |s| s.enabled ^= true);
}

pub fn toggle_effect(st: &mut AppState, id: u32, at: EffectRef) {
    change_style(st, "Layer Effect Visibility", id, |s| {
        if let Some(on) = enabled_of(s, at) {
            *on ^= true;
        }
    });
}

// ---- Access to one effect ----

fn shadow_of(s: &mut LayerStyle, at: EffectRef) -> Option<&mut Shadow> {
    match at {
        EffectRef::DropShadow(n) => s.drop_shadows.get_mut(n),
        EffectRef::InnerShadow(n) => s.inner_shadows.get_mut(n),
        _ => None,
    }
}

fn glow_of(s: &mut LayerStyle, at: EffectRef) -> Option<&mut Glow> {
    match at {
        EffectRef::OuterGlow => s.outer_glow.as_mut(),
        EffectRef::InnerGlow => s.inner_glow.as_mut(),
        _ => None,
    }
}

fn overlay_of(s: &mut LayerStyle, at: EffectRef) -> Option<&mut Overlay> {
    match at {
        EffectRef::ColorOverlay(n) | EffectRef::GradientOverlay(n) | EffectRef::PatternOverlay(n) => s.overlays.get_mut(n),
        _ => None,
    }
}

fn stroke_of(s: &mut LayerStyle, at: EffectRef) -> Option<&mut Stroke> {
    match at {
        EffectRef::Stroke(n) => s.strokes.get_mut(n),
        _ => None,
    }
}

fn fill_of(s: &mut LayerStyle, at: EffectRef) -> Option<&mut EffectFill> {
    match at {
        EffectRef::Stroke(_) => stroke_of(s, at).map(|e| &mut e.fill),
        EffectRef::OuterGlow | EffectRef::InnerGlow => glow_of(s, at).map(|e| &mut e.fill),
        _ => overlay_of(s, at).map(|e| &mut e.fill),
    }
}

fn gradient_of(s: &mut LayerStyle, at: EffectRef) -> Option<&mut GradientFill> {
    match fill_of(s, at) {
        Some(EffectFill::Gradient(g)) => Some(g),
        _ => None,
    }
}

fn pattern_of(s: &mut LayerStyle, at: EffectRef) -> Option<&mut PatternFill> {
    match fill_of(s, at) {
        Some(EffectFill::Pattern(p)) => Some(p),
        _ => None,
    }
}

fn enabled_of(s: &mut LayerStyle, at: EffectRef) -> Option<&mut bool> {
    match at {
        EffectRef::Bevel => s.bevel.as_mut().map(|e| &mut e.enabled),
        EffectRef::Satin => s.satin.as_mut().map(|e| &mut e.enabled),
        EffectRef::Stroke(_) => stroke_of(s, at).map(|e| &mut e.enabled),
        EffectRef::InnerShadow(_) | EffectRef::DropShadow(_) => shadow_of(s, at).map(|e| &mut e.enabled),
        EffectRef::InnerGlow | EffectRef::OuterGlow => glow_of(s, at).map(|e| &mut e.enabled),
        _ => overlay_of(s, at).map(|e| &mut e.enabled),
    }
}

fn exists(s: &LayerStyle, at: EffectRef) -> bool {
    list_of(s).iter().any(|e| e.at == at)
}

// ---- New effects ----

fn new_shadow(inner: bool) -> Shadow {
    Shadow {
        enabled: true,
        blend: BlendMode::Multiply,
        color: [0, 0, 0],
        opacity: 0.5,
        angle_deg: 120.0,
        use_global_light: true,
        distance: if inner { 6.0 } else { 8.0 },
        spread: 0.0,
        size: if inner { 10.0 } else { 12.0 },
        contour: Contour::default(),
        noise: 0.0,
        knocks_out: true,
    }
}

fn new_glow() -> Glow {
    Glow {
        enabled: true,
        blend: BlendMode::Screen,
        opacity: 0.6,
        fill: EffectFill::Color([255, 240, 190]),
        noise: 0.0,
        precise: false,
        spread: 0.0,
        size: 16.0,
        contour: Contour::default(),
        range: 0.5,
        jitter: 0.0,
        source: GlowSource::Edge,
    }
}

fn new_bevel() -> Bevel {
    Bevel {
        enabled: true,
        style: BevelStyle::InnerBevel,
        technique: BevelTechnique::Smooth,
        depth: 1.0,
        up: true,
        size: 7.0,
        soften: 0.0,
        angle_deg: 120.0,
        altitude_deg: 30.0,
        use_global_light: true,
        gloss: Contour::default(),
        highlight_blend: BlendMode::Screen,
        highlight_color: [255, 255, 255],
        highlight_opacity: 0.5,
        shadow_blend: BlendMode::Multiply,
        shadow_color: [0, 0, 0],
        shadow_opacity: 0.5,
        contour: Contour::default(),
    }
}

fn new_satin() -> Satin {
    Satin {
        enabled: true,
        blend: BlendMode::Multiply,
        color: [0, 0, 0],
        opacity: 0.5,
        angle_deg: 19.0,
        distance: 11.0,
        size: 14.0,
        contour: Contour(CONTOURS[3].1.to_vec()),
        invert: true,
    }
}

fn new_gradient() -> GradientFill {
    GradientFill {
        stops: vec![GradientStop { pos: 0.0, color: [0, 0, 0], opacity: 1.0 }, GradientStop { pos: 1.0, color: [255, 255, 255], opacity: 1.0 }],
        style: GradientStyle::Linear,
        angle_deg: 90.0,
        scale: 1.0,
        reverse: false,
        align_with_layer: true,
        dither: false,
        smoothness: 0.0,
    }
}

fn new_pattern() -> PatternFill {
    pattern_fill(None)
}

/// The fill for a pattern of the library. Without a name it is the first pattern.
fn pattern_fill(preset: Option<(&str, u32, u32, &[u8])>) -> PatternFill {
    let (name, tile) = match preset {
        Some((name, w, h, data)) if data.len() == (w * h * 4) as usize => (name.to_string(), Some(Arc::new(surface(w, h, data)))),
        _ => (String::new(), None),
    };
    PatternFill { name, tile, scale: 1.0, offset: (0.0, 0.0), link_with_layer: true }
}

fn surface(w: u32, h: u32, data: &[u8]) -> Surface {
    let mut s = Surface::new(w, h, Rgba8::transparent());
    if s.data.len() == data.len() {
        s.data.copy_from_slice(data);
    }
    s
}

fn new_overlay(fill: EffectFill) -> Overlay {
    Overlay { enabled: true, blend: BlendMode::Normal, opacity: 1.0, fill }
}

fn new_stroke() -> Stroke {
    Stroke { enabled: true, size: 3.0, position: StrokePosition::Outside, blend: BlendMode::Normal, opacity: 1.0, fill: EffectFill::Color([0, 0, 0]) }
}

/// Adds an effect with its first values. The result is the place of the new effect.
fn add_effect(s: &mut LayerStyle, at: EffectRef, color: [u8; 3], pattern: PatternFill) -> EffectRef {
    match at {
        EffectRef::Bevel => s.bevel = Some(new_bevel()),
        EffectRef::Satin => s.satin = Some(new_satin()),
        EffectRef::InnerGlow => s.inner_glow = Some(new_glow()),
        EffectRef::OuterGlow => s.outer_glow = Some(new_glow()),
        EffectRef::Stroke(_) => {
            s.strokes.push(new_stroke());
            return EffectRef::Stroke(s.strokes.len() - 1);
        }
        EffectRef::InnerShadow(_) => {
            s.inner_shadows.push(new_shadow(true));
            return EffectRef::InnerShadow(s.inner_shadows.len() - 1);
        }
        EffectRef::DropShadow(_) => {
            s.drop_shadows.push(new_shadow(false));
            return EffectRef::DropShadow(s.drop_shadows.len() - 1);
        }
        EffectRef::ColorOverlay(_) | EffectRef::GradientOverlay(_) | EffectRef::PatternOverlay(_) => {
            let fill = match at {
                EffectRef::ColorOverlay(_) => EffectFill::Color(color),
                EffectRef::GradientOverlay(_) => EffectFill::Gradient(new_gradient()),
                _ => EffectFill::Pattern(pattern),
            };
            s.overlays.push(new_overlay(fill));
            let n = s.overlays.len() - 1;
            return overlay_ref(&s.overlays[n], n);
        }
    }
    at
}

fn remove_effect(s: &mut LayerStyle, at: EffectRef) {
    fn drop_at<T>(v: &mut Vec<T>, n: usize) {
        if n < v.len() {
            v.remove(n);
        }
    }
    match at {
        EffectRef::Bevel => s.bevel = None,
        EffectRef::Satin => s.satin = None,
        EffectRef::InnerGlow => s.inner_glow = None,
        EffectRef::OuterGlow => s.outer_glow = None,
        EffectRef::Stroke(n) => drop_at(&mut s.strokes, n),
        EffectRef::InnerShadow(n) => drop_at(&mut s.inner_shadows, n),
        EffectRef::DropShadow(n) => drop_at(&mut s.drop_shadows, n),
        EffectRef::ColorOverlay(n) | EffectRef::GradientOverlay(n) | EffectRef::PatternOverlay(n) => drop_at(&mut s.overlays, n),
    }
}

// ---- The older fields ----

fn rgb3(c: Rgba8) -> [u8; 3] {
    [c.r, c.g, c.b]
}

fn solid(c: [u8; 3]) -> Rgba8 {
    Rgba8::new(c[0], c[1], c[2], 255)
}

fn frac(v: u8) -> f32 {
    v as f32 / 255.0
}

fn byte(v: f32) -> u8 {
    (v * 255.0).round().clamp(0.0, 255.0) as u8
}

/// The size of a soft edge that looks like the box blur of the older fields.
fn size_of_blur(blur: u8) -> f32 {
    if blur == 0 {
        return 0.0;
    }
    let r = (blur / 2) as f32 + 1.0;
    let variance = r * (r + 1.0) / 3.0;
    1.5 * ((1.0 + 4.0 * variance).sqrt() - 1.0)
}

fn blur_of_size(size: f32) -> u8 {
    (0..=255u8).min_by(|a, b| (size_of_blur(*a) - size).abs().total_cmp(&(size_of_blur(*b) - size).abs())).unwrap_or(0)
}

fn soft_range(lo: u8, hi: u8) -> [u8; 4] {
    if (lo, hi) == (0, 255) { [0, 0, 255, 255] } else { [lo.saturating_sub(16), lo, hi, hi.saturating_add(16)] }
}

fn from_fields(e: &LayerEffects, x: Option<&ExtendedLayerStyle>) -> LayerStyle {
    let normal = BlendMode::Normal;
    let mut s = LayerStyle { enabled: e.effects_enabled, ..LayerStyle::default() };
    if e.drop_shadow_on {
        let (dx, dy) = (e.drop_shadow_dx as f32, e.drop_shadow_dy as f32);
        s.drop_shadows.push(Shadow {
            blend: normal,
            color: rgb3(e.drop_shadow_color),
            opacity: frac(e.drop_shadow_opacity),
            angle_deg: if dx == 0.0 && dy == 0.0 { 120.0 } else { dy.atan2(-dx).to_degrees().round() },
            use_global_light: false,
            distance: dx.hypot(dy).round(),
            size: size_of_blur(e.drop_shadow_blur).round(),
            ..new_shadow(false)
        });
    }
    if e.outer_glow_on {
        let fill = EffectFill::Color(rgb3(e.outer_glow_color));
        s.outer_glow =
            Some(Glow { blend: normal, opacity: frac(e.outer_glow_opacity), size: size_of_blur(e.outer_glow_radius).round(), fill, ..new_glow() });
    }
    if e.stroke_on {
        s.strokes.push(Stroke {
            size: e.stroke_width as f32,
            opacity: frac(e.stroke_color.a),
            fill: EffectFill::Color(rgb3(e.stroke_color)),
            ..new_stroke()
        });
    }
    let Some(x) = x else {
        if e.color_overlay_on {
            s.overlays.push(Overlay { opacity: frac(e.color_overlay_opacity), ..new_overlay(EffectFill::Color(rgb3(e.color_overlay_color))) });
        }
        return s;
    };
    if x.pattern_overlay_on {
        s.overlays.push(Overlay { opacity: frac(x.pat_opacity), ..new_overlay(EffectFill::Pattern(new_pattern())) });
    }
    if x.gradient_overlay_on {
        let stop = |pos: f32, c: Rgba8| GradientStop { pos, color: rgb3(c), opacity: 1.0 };
        let g = GradientFill { stops: vec![stop(0.0, x.grad_start), stop(1.0, x.grad_end)], angle_deg: 270.0, ..new_gradient() };
        s.overlays.push(Overlay { opacity: frac(x.grad_opacity), ..new_overlay(EffectFill::Gradient(g)) });
    }
    if e.color_overlay_on {
        s.overlays.push(Overlay { opacity: frac(e.color_overlay_opacity), ..new_overlay(EffectFill::Color(rgb3(e.color_overlay_color))) });
    }
    if x.inner_shadow_on {
        s.inner_shadows.push(Shadow {
            blend: normal,
            color: rgb3(x.inner_shadow_color),
            opacity: frac(x.inner_shadow_opacity),
            use_global_light: false,
            ..new_shadow(true)
        });
    }
    if x.inner_glow_on {
        s.inner_glow =
            Some(Glow { blend: normal, opacity: frac(x.inner_glow_opacity), fill: EffectFill::Color(rgb3(x.inner_glow_color)), ..new_glow() });
    }
    if x.satin_on {
        s.satin = Some(Satin { opacity: frac(x.satin_opacity), ..new_satin() });
    }
    if x.bevel_on {
        s.bevel = Some(Bevel { depth: frac(x.bevel_depth) * 2.0, size: 3.0, angle_deg: 135.0, use_global_light: false, ..new_bevel() });
    }
    s.blend_if[0] = BlendRange {
        this_layer: soft_range(x.blend_if_this_lo, x.blend_if_this_hi),
        underlying: soft_range(x.blend_if_under_lo, x.blend_if_under_hi),
    };
    s
}

fn first_color(fill: &EffectFill) -> [u8; 3] {
    match fill {
        EffectFill::Color(c) => *c,
        EffectFill::Gradient(g) => g.stops.first().map_or([128; 3], |s| s.color),
        EffectFill::Pattern(_) => [128; 3],
    }
}

/// The values of a style in the older fields. For more than one effect of a kind, the top effect counts.
fn to_fields(s: &LayerStyle, old: ExtendedLayerStyle) -> (LayerEffects, ExtendedLayerStyle) {
    let mut e = LayerEffects::none();
    let mut x = ExtendedLayerStyle {
        inner_shadow_on: false,
        inner_glow_on: false,
        satin_on: false,
        gradient_overlay_on: false,
        pattern_overlay_on: false,
        bevel_on: false,
        ..old
    };
    e.effects_enabled = s.enabled;
    if let Some(v) = s.drop_shadows.iter().rev().find(|v| v.enabled) {
        let a = v.angle_deg.to_radians();
        e.drop_shadow_on = true;
        e.drop_shadow_color = solid(v.color);
        e.drop_shadow_opacity = byte(v.opacity);
        e.drop_shadow_dx = (-a.cos() * v.distance).round() as i16;
        e.drop_shadow_dy = (a.sin() * v.distance).round() as i16;
        e.drop_shadow_blur = blur_of_size(v.size);
    }
    if let Some(v) = s.outer_glow.as_ref().filter(|v| v.enabled) {
        e.outer_glow_on = true;
        e.outer_glow_color = solid(first_color(&v.fill));
        e.outer_glow_opacity = byte(v.opacity);
        e.outer_glow_radius = blur_of_size(v.size);
    }
    if let Some(v) = s.strokes.iter().rev().find(|v| v.enabled) {
        let c = first_color(&v.fill);
        e.stroke_on = true;
        e.stroke_color = Rgba8::new(c[0], c[1], c[2], byte(v.opacity));
        e.stroke_width = v.size.round().clamp(1.0, 255.0) as u8;
    }
    if s.enabled {
        if let Some(v) = s.inner_shadows.iter().rev().find(|v| v.enabled) {
            (x.inner_shadow_on, x.inner_shadow_color, x.inner_shadow_opacity) = (true, solid(v.color), byte(v.opacity));
        }
        if let Some(v) = s.inner_glow.as_ref().filter(|v| v.enabled) {
            (x.inner_glow_on, x.inner_glow_color, x.inner_glow_opacity) = (true, solid(first_color(&v.fill)), byte(v.opacity));
        }
        if let Some(v) = s.satin.as_ref().filter(|v| v.enabled) {
            (x.satin_on, x.satin_opacity) = (true, byte(v.opacity));
        }
        if let Some(v) = s.bevel.as_ref().filter(|v| v.enabled) {
            (x.bevel_on, x.bevel_depth) = (true, byte(v.depth * 0.5));
        }
    }
    for v in s.overlays.iter().filter(|v| v.enabled) {
        match &v.fill {
            EffectFill::Color(c) => (e.color_overlay_on, e.color_overlay_color, e.color_overlay_opacity) = (true, solid(*c), byte(v.opacity)),
            EffectFill::Gradient(g) if s.enabled => {
                let ends = (g.stops.first().map_or([0; 3], |s| s.color), g.stops.last().map_or([255; 3], |s| s.color));
                let (a, b) = if g.reverse { (ends.1, ends.0) } else { ends };
                (x.gradient_overlay_on, x.grad_start, x.grad_end, x.grad_opacity) = (true, solid(a), solid(b), byte(v.opacity));
            }
            EffectFill::Pattern(_) if s.enabled => (x.pattern_overlay_on, x.pat_opacity) = (true, byte(v.opacity)),
            _ => {}
        }
    }
    let middle = |a: u8, b: u8| ((a as u16 + b as u16) / 2) as u8;
    let r = s.blend_if[0];
    let ends = |v: [u8; 4]| if v == [0, 0, 255, 255] { (0, 255) } else { (middle(v[0], v[1]), middle(v[2], v[3])) };
    (x.blend_if_this_lo, x.blend_if_this_hi) = ends(r.this_layer);
    (x.blend_if_under_lo, x.blend_if_under_hi) = ends(r.underlying);
    (e, x)
}

/// Writes a style to a layer in both forms. An empty style removes the entries.
fn put_style(s: &mut StudioSession, id: u32, style: LayerStyle) {
    let Some(l) = s.doc.layers.iter_mut().find(|l| l.id == id) else { return };
    let (effects, ext) = to_fields(&style, s.ext_styles.get(&id).copied().unwrap_or_default());
    l.effects = effects;
    let plain = style.blend_if == [BlendRange::default(); 4];
    let used =
        ext.inner_shadow_on || ext.inner_glow_on || ext.satin_on || ext.gradient_overlay_on || ext.pattern_overlay_on || ext.bevel_on || !plain;
    if used {
        s.ext_styles.insert(id, ext);
    } else {
        s.ext_styles.remove(&id);
    }
    if plain && style.enabled && list_of(&style).is_empty() {
        s.v5.compositor.styles.remove(&id);
    } else {
        s.v5.compositor.styles.insert(id, style);
    }
}

// ---- The open window ----

/// Blend mode, opacity and fill opacity of the layer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Blending {
    mode: BlendMode,
    opacity: u8,
    fill: u8,
}

/// The work of the open window. It is in the state of the Layers panel.
pub struct Editing {
    id: u32,
    work: LayerStyle,
    blending: Blending,
    old_style: Option<LayerStyle>,
    old_ext: Option<ExtendedLayerStyle>,
    old_effects: LayerEffects,
    old_blending: Blending,
    preview: bool,
    changed: bool,
    /// The time that the last preview needed, and when it was ready.
    cost: Duration,
    shown: Instant,
    /// The handle of a Blend If range that the pointer holds, and the range at the start of the drag.
    grab: Option<(usize, [u8; 4])>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Blending,
    /// The profile of the bevel.
    Contour,
    Effect(EffectRef),
}

pub struct LayerStyleDialog {
    page: Page,
    /// 0 is gray, then red, green and blue.
    channel: usize,
}

pub fn open(st: &mut AppState) {
    let first = st.active_layer().and_then(|l| effects(st.session(), l).into_iter().find(|e| e.on).map(|e| e.at));
    open_page(st, Page::Effect(first.unwrap_or(EffectRef::DropShadow(0))));
}

pub fn open_blend_if(st: &mut AppState) {
    open_page(st, Page::Blending);
}

/// Opens the window with the controls of one effect.
pub fn open_effect(st: &mut AppState, at: EffectRef) {
    open_page(st, Page::Effect(at));
}

fn open_page(st: &mut AppState, page: Page) {
    st.cancel_dialog();
    st.commit_typing();
    let Some(l) = st.active_layer() else {
        st.info("Add a layer first. Then you can change its style.");
        return;
    };
    let (id, old_effects) = (l.id, l.effects);
    let blending = Blending { mode: l.blend, opacity: l.opacity, fill: l.fill_opacity };
    let s = st.session();
    let work = style_of(s, l);
    let (old_style, old_ext) = (s.v5.compositor.styles.get(&id).cloned(), s.ext_styles.get(&id).copied());
    let editing = Editing {
        id,
        work,
        blending,
        old_style,
        old_ext,
        old_effects,
        old_blending: blending,
        preview: true,
        changed: false,
        cost: Duration::ZERO,
        shown: Instant::now(),
        grab: None,
    };
    st.open_dialog(LayerStyleDialog { page, channel: 0 });
    st.panels.layers.style = Some(editing);
}

/// Puts the state before the window opened back into the document.
fn restore(s: &mut StudioSession, e: &Editing) {
    if let Some(l) = s.doc.layers.iter_mut().find(|l| l.id == e.id) {
        l.effects = e.old_effects;
        put_blending(l, e.old_blending);
    }
    match e.old_ext {
        Some(x) => s.ext_styles.insert(e.id, x),
        None => s.ext_styles.remove(&e.id),
    };
    match &e.old_style {
        Some(x) => s.v5.compositor.styles.insert(e.id, x.clone()),
        None => s.v5.compositor.styles.remove(&e.id),
    };
}

fn put_blending(l: &mut Layer, b: Blending) {
    (l.blend, l.opacity, l.fill_opacity) = (b.mode, b.opacity, b.fill);
}

fn put_all(s: &mut StudioSession, id: u32, style: LayerStyle, b: Blending) {
    if let Some(l) = s.doc.layers.iter_mut().find(|l| l.id == id) {
        put_blending(l, b);
    }
    put_style(s, id, style);
}

/// Shows the style of the window on the canvas.
fn show(st: &mut AppState) {
    let Some((id, style, blending)) = st.panels.layers.style.as_ref().map(|e| (e.id, e.work.clone(), e.blending)) else { return };
    let start = Instant::now();
    put_all(st.session_mut(), id, style, blending);
    st.touch();
    // The picture is made here and not in the next frame, so that its time is known.
    drop(st.flat());
    if let Some(e) = &mut st.panels.layers.style {
        e.cost = start.elapsed();
        e.shown = Instant::now();
    }
}

/// Changes the work of the window. A slow preview does not follow each change, but it always follows the last one.
fn change(st: &mut AppState, phase: Edit, f: impl FnOnce(&mut Editing)) {
    let Some(e) = &mut st.panels.layers.style else { return };
    if phase == Edit::Begin {
        return;
    }
    f(e);
    e.changed = true;
    let slow = e.cost > Duration::from_millis(80);
    if e.preview && !(phase == Edit::Change && slow && e.shown.elapsed() < e.cost * 2) {
        show(st);
    }
}

fn update(st: &mut AppState, phase: Edit, f: impl FnOnce(&mut LayerStyle)) {
    change(st, phase, |e| f(&mut e.work));
}

fn set_preview(st: &mut AppState, on: bool) {
    let Some(mut e) = st.panels.layers.style.take() else { return };
    e.preview = on;
    if !on {
        restore(st.session_mut(), &e);
    }
    st.panels.layers.style = Some(e);
    if on {
        show(st);
    }
    st.touch();
}

/// The first pattern of the library, for a new pattern overlay.
fn first_pattern(st: &AppState) -> PatternFill {
    let p = st.session().patterns.first();
    pattern_fill(p.map(|p| (p.name.as_str(), p.w, p.h, p.pixels.as_slice())))
}

/// Switches an effect on or off. A new effect starts with its first values.
fn set_effect(st: &mut AppState, at: EffectRef, on: bool) {
    let color = rgb3(st.session().foreground);
    let pattern = first_pattern(st);
    let mut place = at;
    update(st, Edit::End, |s| match enabled_of(s, at) {
        Some(e) => *e = on,
        None if on => place = add_effect(s, at, color, pattern),
        None => {}
    });
    if on {
        update(st, Edit::End, |s| s.enabled = true);
    }
    go(st, Page::Effect(place));
}

fn go(st: &mut AppState, page: Page) {
    st.controls.open_select = None;
    st.with_dialog::<LayerStyleDialog>(|d, _| d.page = page);
}

impl Dialog for LayerStyleDialog {
    fn title(&self, st: &AppState) -> String {
        let id = st.panels.layers.style.as_ref().map(|e| e.id);
        match st.session().doc.layers.iter().find(|l| Some(l.id) == id) {
            Some(l) => format!("Layer style of “{}”", measure::fit(&crate::layers::name(l), 320.0, 13.0, 600.0)),
            None => "Layer style".into(),
        }
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Modal { w: SIZE[0], h: SIZE[1] }
    }

    fn view(&self, ui: &Ui) -> El {
        let Some(e) = &ui.s.panels.layers.style else {
            return ui.empty("No layer", "Close this window and select a layer.", None);
        };
        let right = match self.page {
            Page::Blending => blending_page(ui, e, self.channel),
            Page::Contour => contour_page(ui, e),
            Page::Effect(at) => effect_page(ui, e, at),
        };
        row()
            .w(SIZE[0])
            .h(SIZE[1])
            .child(effect_list(ui, e, self.page))
            .child(row().w(24.0).h(SIZE[1]).px(12.0).child(el().w(1.0).h(SIZE[1]).fill(ui.t.line)))
            .child(col().key("ls-page").w(RIGHT).h(SIZE[1]).scroll(crate::ui::kit::scroll()).child(right))
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let on = ui.s.panels.layers.style.as_ref().is_some_and(|e| e.preview);
        Some(el().w(112.0).child(ui.switch_row("ls-preview", "Preview", on, set_preview)))
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        if let Some(e) = st.panels.layers.style.take() {
            restore(st.session_mut(), &e);
            if e.changed {
                st.edit_once("Layer Style", |s| put_all(s, e.id, e.work, e.blending));
            }
        }
        true
    }

    fn cancel(&mut self, st: &mut AppState) {
        if let Some(e) = st.panels.layers.style.take() {
            restore(st.session_mut(), &e);
            st.touch();
        }
    }
}

// ---- The list on the left ----

/// The rows of the list. An effect that the style does not have still has one row.
fn rows(s: &LayerStyle) -> Vec<(EffectRef, bool)> {
    let have = list_of(s);
    let kinds: [EffectRef; 10] = [
        EffectRef::Bevel,
        EffectRef::Stroke(0),
        EffectRef::InnerShadow(0),
        EffectRef::InnerGlow,
        EffectRef::Satin,
        EffectRef::ColorOverlay(usize::MAX),
        EffectRef::GradientOverlay(usize::MAX),
        EffectRef::PatternOverlay(usize::MAX),
        EffectRef::OuterGlow,
        EffectRef::DropShadow(0),
    ];
    let mut out = Vec::new();
    for kind in kinds {
        let before = out.len();
        out.extend(have.iter().filter(|e| e.at.name() == kind.name()).map(|e| (e.at, e.on)));
        if out.len() == before {
            out.push((kind, false));
        }
    }
    out
}

fn effect_list(ui: &Ui, e: &Editing, page: Page) -> El {
    let mut list = col().w(LIST_W).gap(2.0);
    list = list.child(
        list_row(ui, "ls-row-blending", "Blending options", page == Page::Blending, None, None).on_press(|st: &mut AppState| go(st, Page::Blending)),
    );
    list = list.child(ui.gap(2.0)).child(ui.hr()).child(ui.gap(2.0));
    let rows = rows(&e.work);
    for (i, (at, on)) in rows.iter().copied().enumerate() {
        let selected = page == Page::Effect(at) || (at == EffectRef::Bevel && page == Page::Contour && !on);
        let check = check_box(ui, format!("ls-on-{}", at.key()), on, at.name()).on_press(move |st: &mut AppState| set_effect(st, at, !on));
        // The last row of a kind has the button for one more effect of this kind.
        let last = rows.get(i + 1).is_none_or(|n| n.0.name() != at.name());
        let add = (at.repeats() && last && exists(&e.work, at)).then(|| {
            ui.icon_btn_sm(format!("ls-add-{}", at.key()), &icons::PLUS, &format!("Add another {}", at.name().to_lowercase()), crate::ui::Look::Idle)
                .on_press(move |st: &mut AppState| {
                    let color = rgb3(st.session().foreground);
                    let mut place = at;
                    update(st, Edit::End, |s| place = add_effect(s, at, color, new_pattern()));
                    go(st, Page::Effect(place));
                })
        });
        let r = list_row(ui, &format!("ls-row-{}", at.key()), at.name(), selected, Some(check), add);
        // A press on the name of an effect that is off also switches it on.
        list = list.child(r.on_press(move |st: &mut AppState| if on { go(st, Page::Effect(at)) } else { set_effect(st, at, true) }));
        if at == EffectRef::Bevel && e.work.bevel.as_ref().is_some_and(|b| b.enabled) {
            let on = e.work.bevel.as_ref().is_some_and(|b| !b.contour.0.is_empty());
            let check = check_box(ui, "ls-on-contour".into(), on, "Contour").on_press(move |st: &mut AppState| {
                update(st, Edit::End, |s| {
                    if let Some(b) = &mut s.bevel {
                        b.contour = Contour(if on { Vec::new() } else { CONTOURS[3].1.to_vec() });
                    }
                });
                go(st, Page::Contour);
            });
            let r = list_row(ui, "ls-row-contour", "Contour", page == Page::Contour, Some(row().w(38.0).justify_end().child(check)), None);
            list = list.child(r.on_press(|st: &mut AppState| go(st, Page::Contour)));
        }
    }
    col().key("ls-list").w(LIST_W).h(SIZE[1]).scroll(crate::ui::kit::scroll()).child(list)
}

fn list_row(ui: &Ui, key: &str, name: &str, selected: bool, check: Option<El>, add: Option<El>) -> El {
    let t = ui.t;
    let r = row()
        .key(key.to_string())
        .role("option")
        .w(LIST_W)
        .h(28.0)
        .px(6.0)
        .gap(6.0)
        .items_center()
        .radius(size::R_FIELD)
        .fill(if selected { t.selection } else { Color::TRANSPARENT })
        .hover(if selected { t.selection } else { t.hover })
        .hit();
    let r = match check {
        Some(c) => r.child(c),
        None => r,
    };
    let r = r.child(row().grow(1.0).child(text(name.to_string()).font(TY).color(t.text)));
    match add {
        Some(a) => r.child(a),
        None => r,
    }
}

fn check_box(ui: &Ui, key: String, on: bool, name: &str) -> El {
    let t = ui.t;
    let mark = if on { icon(&icons::CHECK, 12.0).color(t.on_accent) } else { el().size(12.0, 12.0) };
    row()
        .key(key)
        .role("checkbox")
        .size(20.0, 24.0)
        .center()
        .hit()
        .help(format!("{} {}", if on { "Switch off" } else { "Switch on" }, name.to_lowercase()))
        .child(
            row()
                .size(16.0, 16.0)
                .center()
                .radius(4.0)
                .fill(if on { t.accent } else { t.control })
                .border(1.0, if on { t.accent } else { t.line_strong })
                .child(mark),
        )
}

// ---- Controls ----

type Set<T> = fn(&mut LayerStyle, EffectRef, T);

/// The controls of one effect. Each control has the function that writes its value.
struct Controls<'a> {
    ui: &'a Ui<'a>,
    at: EffectRef,
}

fn slug(name: &str) -> String {
    name.to_lowercase().replace(' ', "-")
}

fn pair(a: El, b: El) -> El {
    row().w(RIGHT).gap(20.0).child(el().w(COL).child(a)).child(el().w(COL).child(b))
}

impl Controls<'_> {
    fn slider(&self, name: &str, n: Num, default: f32, set: Set<f32>) -> El {
        let at = self.at;
        self.ui.slider(&format!("ls-{}", slug(name)), name, n, default, COL, move |st: &mut AppState, v, phase| update(st, phase, |s| set(s, at, v)))
    }

    /// A slider in percent for a value from 0 to 1.
    fn percent(&self, name: &str, value: f32, default: f32, set: Set<f32>) -> El {
        let at = self.at;
        let n = Num::percent((value * 100.0).round());
        self.ui.slider(&format!("ls-{}", slug(name)), name, n, default * 100.0, COL, move |st: &mut AppState, v, phase| {
            update(st, phase, |s| set(s, at, v / 100.0))
        })
    }

    fn pixels(&self, name: &str, value: f32, max: f32, default: f32, set: Set<f32>) -> El {
        self.slider(name, Num::new(value.round(), 0.0, max, "px").curve(2.0), default, set)
    }

    fn switch(&self, name: &str, on: bool, set: Set<bool>) -> El {
        let at = self.at;
        el().w(COL)
            .child(self.ui.switch_row(format!("ls-{}", slug(name)), name, on, move |st: &mut AppState, v| update(st, Edit::End, |s| set(s, at, v))))
    }

    fn mode(&self, name: &str, mode: BlendMode, set: Set<BlendMode>) -> El {
        let (at, modes) = (self.at, mode_list(false));
        let field = self.ui.select_inline(&format!("ls-{}", slug(name)), &modes.names, modes.index_of(mode), COL, move |st: &mut AppState, i| {
            if let Some(Some(m)) = modes.modes.get(i) {
                update(st, Edit::End, |s| set(s, at, *m));
            }
        });
        col().w(COL).gap(4.0).child(self.ui.label2(name)).child(field)
    }

    /// A list for a small set of values.
    fn choice(&self, name: &str, options: &[&str], current: usize, set: Set<usize>) -> El {
        let at = self.at;
        let names: Vec<String> = options.iter().map(|o| o.to_string()).collect();
        let field = self.ui.select_inline(&format!("ls-{}", slug(name)), &names, Some(current), COL, move |st: &mut AppState, i| {
            update(st, Edit::End, |s| set(s, at, i))
        });
        col().w(COL).gap(4.0).child(self.ui.label2(name)).child(field)
    }

    fn segments(&self, name: &str, options: &[&str], current: usize, set: Set<usize>) -> El {
        let at = self.at;
        let field = self
            .ui
            .segmented(&format!("ls-{}", slug(name)), options, current, COL, move |st: &mut AppState, i| update(st, Edit::End, |s| set(s, at, i)));
        col().w(COL).gap(4.0).child(self.ui.label2(name)).child(field)
    }

    fn color(&self, name: &str, c: [u8; 3], set: Set<[u8; 3]>) -> El {
        let at = self.at;
        color_field(self.ui, &format!("ls-{}", slug(name)), name, c, move |st, c, phase| update(st, phase, |s| set(s, at, c)))
    }

    fn contour(&self, name: &str, c: &Contour, set: Set<Vec<(f32, f32)>>) -> El {
        let at = self.at;
        col()
            .w(RIGHT)
            .gap(6.0)
            .child(self.ui.label2(name))
            .child(contour_tiles(self.ui, &slug(name), c, move |st, points| update(st, Edit::End, |s| set(s, at, points))))
    }

    /// The direction of the light: a dial and a field.
    fn angle(&self, value: f32, set: Set<f32>) -> El {
        let at = self.at;
        let ui = self.ui;
        let field = ui.num_field("ls-angle", "Angle", Num::new(value.round(), -360.0, 360.0, "°"), 112.0, move |st: &mut AppState, v, phase| {
            update(st, phase, |s| set(s, at, v))
        });
        row().w(COL).h(48.0).gap(12.0).items_center().child(dial(ui, value, move |st, v, phase| update(st, phase, |s| set(s, at, v)))).child(field)
    }
}

/// A field with a color. A press opens the color picker.
fn color_field(ui: &Ui, key: &str, name: &str, c: [u8; 3], set: impl Fn(&mut AppState, [u8; 3], Edit) + Clone + 'static) -> El {
    let t = ui.t;
    let title = name.to_string();
    let field = row()
        .key(key.to_string())
        .role("button")
        .w(COL)
        .h(size::FIELD_H)
        .px(4.0)
        .gap(8.0)
        .items_center()
        .radius(size::R_FIELD)
        .fill(t.control)
        .hover(t.control_hover)
        .hit()
        .on_press(move |st: &mut AppState| {
            let set = set.clone();
            color_picker::pick(st, &title, solid(c), move |st, c, phase| set(st, rgb3(c), phase));
        })
        .child(el().size(32.0, 16.0).radius(3.0).fill(rgb(c[0], c[1], c[2])).border(1.0, t.line_strong))
        .child(text(format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])).font(TY_CODE).color(t.text2));
    col().w(COL).gap(4.0).child(ui.label2(name)).child(field)
}

/// A round control for an angle. The line shows the direction of the light.
fn dial(ui: &Ui, value: f32, set: impl Fn(&mut AppState, f32, Edit) + 'static) -> El {
    const D: f32 = 44.0;
    let t = ui.t;
    let (c, r) = (D * 0.5, D * 0.5 - 2.0);
    let a = value.to_radians();
    let circle: Vec<[f32; 2]> = (0..40).map(|i| i as f32 / 40.0 * std::f32::consts::TAU).map(|a| [c + a.cos() * r, c - a.sin() * r]).collect();
    let end = [c + a.cos() * (r - 5.0), c - a.sin() * (r - 5.0)];
    let shape = Shape::new().stroke_with(circle, true, 1.5, LineCap::Round, t.line_strong).line([c, c], end, 2.0, LineCap::Round, t.text2).line(
        end,
        end,
        6.0,
        LineCap::Round,
        t.text,
    );
    el().key("ls-dial")
        .role("slider")
        .help("Direction of the light")
        .size(D, D)
        .radius(c)
        .fill(t.control)
        .hover(t.control_hover)
        .hit()
        .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
            let (dx, dy) = (d.x - c, c - d.y);
            let v = if dx.abs() + dy.abs() < 1.0 { value } else { dy.atan2(dx).to_degrees().round() };
            match d.phase {
                Phase::Down => {
                    set(st, value, Edit::Begin);
                    set(st, v, Edit::Change);
                }
                Phase::Move => set(st, v, Edit::Change),
                Phase::Up => set(st, if d.cancelled() { value } else { v }, Edit::End),
            }
        })
        .child(canvas(shape).absolute(0.0, 0.0).size(D, D).inert())
}

/// The curves for the profile of an effect. An empty list is the straight line.
const CONTOURS: [(&str, &[(f32, f32)]); 10] = [
    ("Linear", &[]),
    ("Cone", &[(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)]),
    ("Cone, inverted", &[(0.0, 1.0), (0.5, 0.0), (1.0, 1.0)]),
    ("Gaussian", &[(0.0, 0.0), (0.12, 0.03), (0.3, 0.2), (0.5, 0.5), (0.7, 0.8), (0.88, 0.97), (1.0, 1.0)]),
    ("Half round", &[(0.0, 0.0), (0.05, 0.31), (0.15, 0.53), (0.3, 0.71), (0.5, 0.87), (0.75, 0.97), (1.0, 1.0)]),
    ("Cove", &[(0.0, 0.0), (0.25, 0.03), (0.5, 0.13), (0.7, 0.29), (0.85, 0.47), (0.95, 0.69), (1.0, 1.0)]),
    ("Ring", &[(0.0, 0.0), (0.3, 0.08), (0.42, 0.4), (0.5, 1.0), (0.58, 0.4), (0.7, 0.08), (1.0, 0.0)]),
    ("Double ring", &[(0.0, 0.0), (0.25, 1.0), (0.5, 0.0), (0.75, 1.0), (1.0, 0.0)]),
    ("Rolling slope", &[(0.0, 0.0), (0.2, 0.55), (0.45, 0.35), (0.7, 0.9), (1.0, 0.7)]),
    ("Steps", &[(0.0, 0.0), (0.33, 0.0), (0.34, 0.5), (0.66, 0.5), (0.67, 1.0), (1.0, 1.0)]),
];

fn contour_tiles(ui: &Ui, key: &str, current: &Contour, pick: impl Fn(&mut AppState, Vec<(f32, f32)>) + Clone + 'static) -> El {
    const D: f32 = 40.0;
    let t = ui.t;
    let mut out = row().w(RIGHT).gap(8.0).flex_wrap();
    for (i, (name, points)) in CONTOURS.into_iter().enumerate() {
        let on = current.0.as_slice() == points;
        let at = |(x, y): (f32, f32)| [6.0 + x * (D - 12.0), D - 6.0 - y * (D - 12.0)];
        let line: Vec<[f32; 2]> = if points.is_empty() { vec![at((0.0, 0.0)), at((1.0, 1.0))] } else { points.iter().copied().map(at).collect() };
        let pick = pick.clone();
        let shape = Shape::new().stroke_with(line, false, 1.5, LineCap::Round, if on { t.text } else { t.text2 });
        out = out.child(
            el().key(format!("ls-{key}-{i}"))
                .role("radio")
                .size(D, D)
                .radius(size::R_FIELD)
                .fill(if on { t.selection } else { t.control })
                .hover(if on { t.selection } else { t.control_hover })
                .border(1.0, if on { t.accent } else { Color::TRANSPARENT })
                .hit()
                .help(name.to_string())
                .on_press(move |st: &mut AppState| pick(st, points.to_vec()))
                .child(canvas(shape).absolute(0.0, 0.0).size(D, D).inert()),
        );
    }
    out
}

// ---- Pages ----

fn page_title(ui: &Ui, name: &str, action: Option<El>) -> El {
    let r = row().w(RIGHT).h(28.0).items_center().justify_between().child(text(name.to_string()).font(TY_SEMI).color(ui.t.text));
    match action {
        Some(a) => r.child(a),
        None => r,
    }
}

fn effect_page(ui: &Ui, e: &Editing, at: EffectRef) -> El {
    if !exists(&e.work, at) {
        let add = ui.btn("ls-switch-on", "Switch on", Button::Secondary).on_press(move |st: &mut AppState| set_effect(st, at, true));
        return col().w(RIGHT).child(page_title(ui, at.name(), None)).child(ui.empty(
            &format!("{} is off", at.name()),
            "Switch the effect on to see its controls.",
            Some(add),
        ));
    }
    let remove = ui.btn("ls-remove", "Remove", Button::Quiet).on_press(move |st: &mut AppState| {
        update(st, Edit::End, |s| remove_effect(s, at));
        let first = st.panels.layers.style.as_ref().and_then(|e| rows(&e.work).into_iter().map(|r| r.0).find(|r| r.name() == at.name()));
        go(st, Page::Effect(first.unwrap_or(at)));
    });
    let c = Controls { ui, at };
    let body = col().w(RIGHT).gap(12.0).child(page_title(ui, at.name(), Some(remove)));
    let s = &e.work;
    match at {
        EffectRef::DropShadow(n) => shadow_page(body, &c, s.drop_shadows.get(n), false),
        EffectRef::InnerShadow(n) => shadow_page(body, &c, s.inner_shadows.get(n), true),
        EffectRef::OuterGlow => glow_page(body, &c, s.outer_glow.as_ref(), false),
        EffectRef::InnerGlow => glow_page(body, &c, s.inner_glow.as_ref(), true),
        EffectRef::Bevel => bevel_page(body, &c, s.bevel.as_ref()),
        EffectRef::Satin => satin_page(body, &c, s.satin.as_ref()),
        EffectRef::Stroke(n) => stroke_page(body, &c, s.strokes.get(n)),
        EffectRef::ColorOverlay(n) | EffectRef::GradientOverlay(n) | EffectRef::PatternOverlay(n) => overlay_page(body, &c, s.overlays.get(n)),
    }
}

fn shadow_page(body: El, c: &Controls, e: Option<&Shadow>, inner: bool) -> El {
    let Some(e) = e else { return body };
    let first = new_shadow(inner);
    let mode = c.mode("Blend mode", e.blend, |s, at, v| {
        if let Some(e) = shadow_of(s, at) {
            e.blend = v
        }
    });
    let color = c.color("Color", e.color, |s, at, v| {
        if let Some(e) = shadow_of(s, at) {
            e.color = v
        }
    });
    let opacity = c.percent("Opacity", e.opacity, first.opacity, |s, at, v| {
        if let Some(e) = shadow_of(s, at) {
            e.opacity = v
        }
    });
    let angle = c.angle(e.angle_deg, |s, at, v| {
        if let Some(e) = shadow_of(s, at) {
            (e.angle_deg, e.use_global_light) = (v, false)
        }
    });
    let distance = c.pixels("Distance", e.distance, 500.0, first.distance, |s, at, v| {
        if let Some(e) = shadow_of(s, at) {
            e.distance = v
        }
    });
    let spread = c.percent(if inner { "Choke" } else { "Spread" }, e.spread, 0.0, |s, at, v| {
        if let Some(e) = shadow_of(s, at) {
            e.spread = v
        }
    });
    let blur = c.pixels("Size", e.size, 250.0, first.size, |s, at, v| {
        if let Some(e) = shadow_of(s, at) {
            e.size = v
        }
    });
    let noise = c.percent("Noise", e.noise, 0.0, |s, at, v| {
        if let Some(e) = shadow_of(s, at) {
            e.noise = v
        }
    });
    let contour = c.contour("Contour", &e.contour, |s, at, v| {
        if let Some(e) = shadow_of(s, at) {
            e.contour = Contour(v)
        }
    });
    let global = c.switch("Use global light", e.use_global_light, |s, at, v| {
        if let Some(e) = shadow_of(s, at) {
            e.use_global_light = v
        }
    });
    let out = body.child(pair(mode, color)).child(pair(opacity, angle)).child(pair(distance, blur)).child(pair(spread, noise)).child(contour);
    if inner {
        out.child(global)
    } else {
        out.child(pair(
            global,
            c.switch("Layer hides the shadow", e.knocks_out, |s, at, v| {
                if let Some(e) = shadow_of(s, at) {
                    e.knocks_out = v
                }
            }),
        ))
    }
}

fn glow_page(body: El, c: &Controls, e: Option<&Glow>, inner: bool) -> El {
    let Some(e) = e else { return body };
    let first = new_glow();
    let mode = c.mode("Blend mode", e.blend, |s, at, v| {
        if let Some(e) = glow_of(s, at) {
            e.blend = v
        }
    });
    let opacity = c.percent("Opacity", e.opacity, first.opacity, |s, at, v| {
        if let Some(e) = glow_of(s, at) {
            e.opacity = v
        }
    });
    let noise = c.percent("Noise", e.noise, 0.0, |s, at, v| {
        if let Some(e) = glow_of(s, at) {
            e.noise = v
        }
    });
    let technique = c.segments("Technique", &["Softer", "Precise"], e.precise as usize, |s, at, v| {
        if let Some(e) = glow_of(s, at) {
            e.precise = v == 1
        }
    });
    let spread = c.percent(if inner { "Choke" } else { "Spread" }, e.spread, 0.0, |s, at, v| {
        if let Some(e) = glow_of(s, at) {
            e.spread = v
        }
    });
    let blur = c.pixels("Size", e.size, 250.0, first.size, |s, at, v| {
        if let Some(e) = glow_of(s, at) {
            e.size = v
        }
    });
    let range = c.percent("Range", e.range, first.range, |s, at, v| {
        if let Some(e) = glow_of(s, at) {
            e.range = v.max(0.01)
        }
    });
    let jitter = c.percent("Jitter", e.jitter, 0.0, |s, at, v| {
        if let Some(e) = glow_of(s, at) {
            e.jitter = v
        }
    });
    let contour = c.contour("Contour", &e.contour, |s, at, v| {
        if let Some(e) = glow_of(s, at) {
            e.contour = Contour(v)
        }
    });
    let mut out = body.child(pair(mode, opacity)).child(fill_controls(c, &e.fill, &["Color", "Gradient"]));
    if inner {
        let center = e.source == GlowSource::Center;
        let source = c.segments("Source", &["Edge", "Center"], center as usize, |s, at, v| {
            if let Some(e) = glow_of(s, at) {
                e.source = if v == 1 { GlowSource::Center } else { GlowSource::Edge };
            }
        });
        out = out.child(pair(technique, source)).child(pair(spread, blur));
    } else {
        out = out.child(pair(technique, blur)).child(pair(spread, el().size(1.0, 1.0)));
    }
    let jitter = if matches!(e.fill, EffectFill::Gradient(_)) { jitter } else { el().size(1.0, 1.0) };
    out.child(pair(noise, range)).child(contour).child(jitter)
}

fn bevel_page(body: El, c: &Controls, e: Option<&Bevel>) -> El {
    const STYLES: [BevelStyle; 5] =
        [BevelStyle::OuterBevel, BevelStyle::InnerBevel, BevelStyle::Emboss, BevelStyle::PillowEmboss, BevelStyle::StrokeEmboss];
    const TECHNIQUES: [BevelTechnique; 3] = [BevelTechnique::Smooth, BevelTechnique::ChiselHard, BevelTechnique::ChiselSoft];
    let Some(e) = e else { return body };
    let style = STYLES.iter().position(|v| *v == e.style).unwrap_or(1);
    let technique = TECHNIQUES.iter().position(|v| *v == e.technique).unwrap_or(0);
    let style = c.choice("Style", &["Outer bevel", "Inner bevel", "Emboss", "Pillow emboss", "Stroke emboss"], style, |s, _, v| {
        if let (Some(e), Some(v)) = (&mut s.bevel, STYLES.get(v)) {
            e.style = *v;
        }
    });
    let technique = c.choice("Technique", &["Smooth", "Chisel hard", "Chisel soft"], technique, |s, _, v| {
        if let (Some(e), Some(v)) = (&mut s.bevel, TECHNIQUES.get(v)) {
            e.technique = *v;
        }
    });
    let depth = c.slider("Depth", Num::new((e.depth * 100.0).round(), 1.0, 1000.0, "%").curve(2.0), 100.0, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            e.depth = v / 100.0
        }
    });
    let direction = c.segments("Direction", &["Up", "Down"], !e.up as usize, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            e.up = v == 0
        }
    });
    let blur = c.pixels("Size", e.size, 250.0, 7.0, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            e.size = v
        }
    });
    let soften = c.slider("Soften", Num::new(e.soften.round(), 0.0, 16.0, "px"), 0.0, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            e.soften = v
        }
    });
    let angle = c.angle(e.angle_deg, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            (e.angle_deg, e.use_global_light) = (v, false)
        }
    });
    let altitude = c.slider("Altitude", Num::new(e.altitude_deg.round(), 0.0, 90.0, "°"), 30.0, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            (e.altitude_deg, e.use_global_light) = (v, false)
        }
    });
    let global = c.switch("Use global light", e.use_global_light, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            e.use_global_light = v
        }
    });
    let gloss = c.contour("Gloss contour", &e.gloss, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            e.gloss = Contour(v)
        }
    });
    let light_mode = c.mode("Highlight mode", e.highlight_blend, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            e.highlight_blend = v
        }
    });
    let light_color = c.color("Highlight color", e.highlight_color, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            e.highlight_color = v
        }
    });
    let light = c.percent("Highlight opacity", e.highlight_opacity, 0.5, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            e.highlight_opacity = v
        }
    });
    let dark_mode = c.mode("Shadow mode", e.shadow_blend, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            e.shadow_blend = v
        }
    });
    let dark_color = c.color("Shadow color", e.shadow_color, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            e.shadow_color = v
        }
    });
    let dark = c.percent("Shadow opacity", e.shadow_opacity, 0.5, |s, _, v| {
        if let Some(e) = &mut s.bevel {
            e.shadow_opacity = v
        }
    });
    body.child(pair(style, technique))
        .child(pair(depth, direction))
        .child(pair(blur, soften))
        .child(c.ui.hr())
        .child(pair(angle, altitude))
        .child(global)
        .child(gloss)
        .child(pair(light_mode, light_color))
        .child(light)
        .child(pair(dark_mode, dark_color))
        .child(dark)
}

fn contour_page(ui: &Ui, e: &Editing) -> El {
    let c = Controls { ui, at: EffectRef::Bevel };
    let out = col()
        .w(RIGHT)
        .gap(12.0)
        .child(page_title(ui, "Contour", None))
        .child(ui.paragraph("The contour is the profile of the bevel from its edge to its top.", RIGHT));
    match &e.work.bevel {
        Some(b) => out.child(c.contour("Contour", &b.contour, |s, _, v| {
            if let Some(e) = &mut s.bevel {
                e.contour = Contour(v)
            }
        })),
        None => out,
    }
}

fn satin_page(body: El, c: &Controls, e: Option<&Satin>) -> El {
    let Some(e) = e else { return body };
    let mode = c.mode("Blend mode", e.blend, |s, _, v| {
        if let Some(e) = &mut s.satin {
            e.blend = v
        }
    });
    let color = c.color("Color", e.color, |s, _, v| {
        if let Some(e) = &mut s.satin {
            e.color = v
        }
    });
    let opacity = c.percent("Opacity", e.opacity, 0.5, |s, _, v| {
        if let Some(e) = &mut s.satin {
            e.opacity = v
        }
    });
    let angle = c.angle(e.angle_deg, |s, _, v| {
        if let Some(e) = &mut s.satin {
            e.angle_deg = v
        }
    });
    let distance = c.pixels("Distance", e.distance, 250.0, 11.0, |s, _, v| {
        if let Some(e) = &mut s.satin {
            e.distance = v
        }
    });
    let blur = c.pixels("Size", e.size, 250.0, 14.0, |s, _, v| {
        if let Some(e) = &mut s.satin {
            e.size = v
        }
    });
    let contour = c.contour("Contour", &e.contour, |s, _, v| {
        if let Some(e) = &mut s.satin {
            e.contour = Contour(v)
        }
    });
    let invert = c.switch("Invert", e.invert, |s, _, v| {
        if let Some(e) = &mut s.satin {
            e.invert = v
        }
    });
    body.child(pair(mode, color)).child(pair(opacity, angle)).child(pair(distance, blur)).child(contour).child(invert)
}

fn stroke_page(body: El, c: &Controls, e: Option<&Stroke>) -> El {
    const POSITIONS: [StrokePosition; 3] = [StrokePosition::Outside, StrokePosition::Center, StrokePosition::Inside];
    let Some(e) = e else { return body };
    let width = c.slider("Size", Num::new(e.size.round(), 1.0, 250.0, "px").curve(2.0), 3.0, |s, at, v| {
        if let Some(e) = stroke_of(s, at) {
            e.size = v
        }
    });
    let position = POSITIONS.iter().position(|v| *v == e.position).unwrap_or(0);
    let position = c.segments("Position", &["Outside", "Center", "Inside"], position, |s, at, v| {
        if let (Some(e), Some(v)) = (stroke_of(s, at), POSITIONS.get(v)) {
            e.position = *v;
        }
    });
    let mode = c.mode("Blend mode", e.blend, |s, at, v| {
        if let Some(e) = stroke_of(s, at) {
            e.blend = v
        }
    });
    let opacity = c.percent("Opacity", e.opacity, 1.0, |s, at, v| {
        if let Some(e) = stroke_of(s, at) {
            e.opacity = v
        }
    });
    body.child(pair(width, position)).child(pair(mode, opacity)).child(fill_controls(c, &e.fill, &["Color", "Gradient", "Pattern"]))
}

fn overlay_page(body: El, c: &Controls, e: Option<&Overlay>) -> El {
    let Some(e) = e else { return body };
    let mode = c.mode("Blend mode", e.blend, |s, at, v| {
        if let Some(e) = overlay_of(s, at) {
            e.blend = v
        }
    });
    let opacity = c.percent("Opacity", e.opacity, 1.0, |s, at, v| {
        if let Some(e) = overlay_of(s, at) {
            e.opacity = v
        }
    });
    body.child(pair(mode, opacity)).child(fill_controls(c, &e.fill, &[]))
}

/// The controls of a fill. With `kinds`, a person can change the kind of the fill.
fn fill_controls(c: &Controls, fill: &EffectFill, kinds: &[&str]) -> El {
    let at = c.at;
    let mut out = col().w(RIGHT).gap(12.0);
    if !kinds.is_empty() {
        let current = match fill {
            EffectFill::Color(_) => 0,
            EffectFill::Gradient(_) => 1,
            EffectFill::Pattern(_) => 2,
        };
        let field = c.ui.segmented("ls-fill-kind", kinds, current, COL, move |st: &mut AppState, i| {
            let pattern = first_pattern(st);
            update(st, Edit::End, |s| {
                if let Some(f) = fill_of(s, at) {
                    let color = first_color(f);
                    *f = match i {
                        0 => EffectFill::Color(color),
                        1 => EffectFill::Gradient(new_gradient()),
                        _ => EffectFill::Pattern(pattern),
                    };
                }
            });
        });
        out = out.child(col().w(COL).gap(4.0).child(c.ui.label2("Fill")).child(field));
    }
    match fill {
        EffectFill::Color(v) => out.child(c.color("Color", *v, |s, at, v| {
            if let Some(f) = fill_of(s, at) {
                *f = EffectFill::Color(v)
            }
        })),
        EffectFill::Gradient(g) => gradient_controls(out, c, g),
        EffectFill::Pattern(p) => pattern_controls(out, c, p),
    }
}

/// A strip with the colors of a gradient.
fn gradient_strip(stops: &[GradientStop], reverse: bool, w: u32) -> Pixels {
    let mut data = Vec::with_capacity((w * 4) as usize);
    for x in 0..w {
        let p = x as f32 / (w - 1).max(1) as f32;
        let p = if reverse { 1.0 - p } else { p };
        let after = stops.iter().position(|s| s.pos >= p).unwrap_or(stops.len());
        let (a, b) = (stops.get(after.saturating_sub(1)), stops.get(after.min(stops.len().saturating_sub(1))));
        let (Some(a), Some(b)) = (a, b) else {
            data.extend([0, 0, 0, 255]);
            continue;
        };
        let k = if b.pos > a.pos { ((p - a.pos) / (b.pos - a.pos)).clamp(0.0, 1.0) } else { 1.0 };
        data.extend((0..3).map(|i| (a.color[i] as f32 + (b.color[i] as f32 - a.color[i] as f32) * k).round() as u8));
        data.push(255);
    }
    Pixels::from_rgba(w, 1, data)
}

fn gradient_controls(out: El, c: &Controls, g: &GradientFill) -> El {
    const STYLES: [GradientStyle; 5] =
        [GradientStyle::Linear, GradientStyle::Radial, GradientStyle::Angle, GradientStyle::Reflected, GradientStyle::Diamond];
    let (ui, at, t) = (c.ui, c.at, c.ui.t);
    let strip = |px: &Pixels, w: f32, h: f32| {
        el().w(w).h(h).radius(3.0).clip_rounded(3.0).border(1.0, t.line_strong).child(el().w_full().h_full().pixels_fit(px, SurfaceFit::Stretch))
    };

    // The current gradient with one color field for each stop.
    let mut stops = row().w(RIGHT).gap(8.0).items_center().flex_wrap();
    for (i, stop) in g.stops.iter().enumerate().take(8) {
        let color = stop.color;
        stops = stops.child(
            ui.swatch(format!("ls-stop-{i}"), rgb(color[0], color[1], color[2]), 24.0)
                .role("button")
                .hit()
                .help(format!("Color at {}%", (stop.pos * 100.0).round()))
                .on_press(move |st: &mut AppState| {
                    color_picker::pick(st, "Gradient color", solid(color), move |st, v, phase| {
                        update(st, phase, |s| {
                            if let Some(stop) = gradient_of(s, at).and_then(|g| g.stops.get_mut(i)) {
                                stop.color = rgb3(v);
                            }
                        })
                    });
                }),
        );
    }
    let current = strip(&gradient_strip(&g.stops, g.reverse, 256), RIGHT, 20.0);

    // The gradients of the library.
    let mut presets = row().w(RIGHT).gap(8.0).flex_wrap();
    for (i, p) in ui.s.session().gradients.iter().enumerate().take(14) {
        let list: Vec<GradientStop> =
            p.stops.iter().map(|(pos, c)| GradientStop { pos: frac(*pos), color: [c[0], c[1], c[2]], opacity: frac(c[3]) }).collect();
        if list.is_empty() {
            continue;
        }
        let px = gradient_strip(&list, false, 64);
        presets = presets.child(strip(&px, 64.0, 24.0).key(format!("ls-gradient-{i}")).role("button").hit().help(p.name.clone()).on_press(
            move |st: &mut AppState| {
                update(st, Edit::End, |s| {
                    if let Some(g) = gradient_of(s, at) {
                        g.stops = list.clone();
                    }
                });
            },
        ));
    }
    let style = STYLES.iter().position(|v| *v == g.style).unwrap_or(0);
    let style = c.choice("Gradient style", &["Linear", "Radial", "Angle", "Reflected", "Diamond"], style, |s, at, v| {
        if let (Some(g), Some(v)) = (gradient_of(s, at), STYLES.get(v)) {
            g.style = *v;
        }
    });
    let angle = c.angle(g.angle_deg, |s, at, v| {
        if let Some(g) = gradient_of(s, at) {
            g.angle_deg = v
        }
    });
    let scale = c.slider("Scale", Num::new((g.scale * 100.0).round(), 10.0, 150.0, "%"), 100.0, |s, at, v| {
        if let Some(g) = gradient_of(s, at) {
            g.scale = v / 100.0
        }
    });
    let reverse = c.switch("Reverse", g.reverse, |s, at, v| {
        if let Some(g) = gradient_of(s, at) {
            g.reverse = v
        }
    });
    let align = c.switch("Align with layer", g.align_with_layer, |s, at, v| {
        if let Some(g) = gradient_of(s, at) {
            g.align_with_layer = v
        }
    });
    let dither = c.switch("Dither", g.dither, |s, at, v| {
        if let Some(g) = gradient_of(s, at) {
            g.dither = v
        }
    });
    let smoothness = c.slider("Smoothness", Num::new((g.smoothness * 100.0).round(), 0.0, 100.0, "%"), 0.0, |s, at, v| {
        if let Some(g) = gradient_of(s, at) {
            g.smoothness = v / 100.0
        }
    });
    out.child(current)
        .child(stops)
        .child(col().w(RIGHT).gap(6.0).child(ui.label2("Library")).child(presets))
        .child(pair(style, angle))
        .child(pair(scale, smoothness))
        .child(pair(reverse, align))
        .child(dither)
}

fn pattern_controls(out: El, c: &Controls, p: &PatternFill) -> El {
    let (ui, at, t) = (c.ui, c.at, c.ui.t);
    let patterns = &ui.s.session().patterns;
    let mut tiles = row().w(RIGHT).gap(8.0).flex_wrap();
    for (i, preset) in patterns.iter().enumerate().take(20) {
        if preset.w == 0 || preset.h == 0 || preset.pixels.len() != (preset.w * preset.h * 4) as usize {
            continue;
        }
        let on = preset.name == p.name;
        let px = Pixels::from_rgba(preset.w, preset.h, preset.pixels.clone());
        let tile = ui.thumb(&px, 48.0, 48.0).key(format!("ls-pattern-{i}")).role("radio").hit().help(preset.name.clone());
        let tile = if on { tile.border(2.0, t.accent) } else { tile };
        tiles = tiles.child(tile.on_press(move |st: &mut AppState| {
            let fill = st.session().patterns.get(i).map(|p| pattern_fill(Some((p.name.as_str(), p.w, p.h, p.pixels.as_slice()))));
            update(st, Edit::End, |s| {
                if let (Some(old), Some(new)) = (pattern_of(s, at), fill) {
                    *old = PatternFill { scale: old.scale, offset: old.offset, link_with_layer: old.link_with_layer, ..new };
                }
            });
        }));
    }
    let scale = c.slider("Scale", Num::new((p.scale * 100.0).round(), 1.0, 1000.0, "%").curve(2.0), 100.0, |s, at, v| {
        if let Some(p) = pattern_of(s, at) {
            p.scale = v / 100.0
        }
    });
    let link = c.switch("Link with layer", p.link_with_layer, |s, at, v| {
        if let Some(p) = pattern_of(s, at) {
            p.link_with_layer = v
        }
    });
    let list = if patterns.is_empty() { ui.hint("The library has no pattern. Define one in the Edit menu.") } else { tiles };
    out.child(col().w(RIGHT).gap(6.0).child(ui.label2("Pattern")).child(list)).child(pair(scale, link))
}

// ---- Blending options ----

fn blending_page(ui: &Ui, e: &Editing, channel: usize) -> El {
    let b = e.blending;
    let group = ui.s.session().doc.layers.iter().any(|l| l.id == e.id && l.kind == LayerKind::Group);
    let modes = mode_list(group);
    let percent = |v: u8| (v as f32 / 2.55).round();
    let mode = ui.select_inline("ls-layer-mode", &modes.names, modes.index_of(b.mode), COL, move |st: &mut AppState, i| {
        if let Some(Some(m)) = modes.modes.get(i) {
            change(st, Edit::End, |e| e.blending.mode = *m);
        }
    });
    let opacity = ui.slider("ls-layer-opacity", "Opacity", Num::percent(percent(b.opacity)), 100.0, COL, |st: &mut AppState, v, phase| {
        change(st, phase, |e| e.blending.opacity = byte(v / 100.0));
    });
    let fill = ui.slider("ls-layer-fill", "Fill opacity", Num::percent(percent(b.fill)), 100.0, COL, |st: &mut AppState, v, phase| {
        change(st, phase, |e| e.blending.fill = byte(v / 100.0));
    });
    let mut channels = ui.segmented("ls-channel", &["Gray", "Red", "Green", "Blue"], channel, COL, |st: &mut AppState, i| {
        st.with_dialog::<LayerStyleDialog>(|d, _| d.channel = i);
    });
    // The dialog can also be behind the color picker, so the channel has a limit.
    let channel = channel.min(3);
    channels = row().w(RIGHT).h(28.0).items_center().justify_between().child(text("Blend if").font(TY_MED).color(ui.t.text)).child(channels);
    let r = e.work.blend_if[channel];
    let reset = (e.work.blend_if != [BlendRange::default(); 4]).then(|| {
        ui.btn("ls-blendif-reset", "Reset ranges", Button::Quiet)
            .on_press(|st: &mut AppState| update(st, Edit::End, |s| s.blend_if = [BlendRange::default(); 4]))
    });
    let out = col()
        .w(RIGHT)
        .gap(12.0)
        .child(page_title(ui, "Blending options", None))
        .child(pair(col().w(COL).gap(4.0).child(ui.label2("Blend mode")).child(mode), opacity))
        .child(pair(fill, el().size(1.0, 1.0)))
        .child(ui.hr())
        .child(channels)
        .child(ui.paragraph("Hide tones of this layer, or let tones of the layers below show through. Soft edges make the change gradual.", RIGHT))
        .child(range_control(ui, "this", "This layer", channel, r.this_layer))
        .child(range_control(ui, "under", "Underlying layer", channel, r.underlying));
    match reset {
        Some(b) => out.child(row().w(RIGHT).justify_end().child(b)),
        None => out,
    }
}

fn range_of(s: &mut LayerStyle, channel: usize, this: bool) -> &mut [u8; 4] {
    let r = &mut s.blend_if[channel.min(3)];
    if this { &mut r.this_layer } else { &mut r.underlying }
}

/// Moves a handle. Two handles with the same value move together, and no handle passes another one.
fn move_handle(r: [u8; 4], start: [u8; 4], i: usize, v: u8) -> [u8; 4] {
    let mut out = r;
    let joined = if i < 2 { start[0] == start[1] } else { start[2] == start[3] };
    match (i, joined) {
        (0 | 1, true) => (out[0], out[1]) = (v.min(r[2]), v.min(r[2])),
        (_, true) => (out[2], out[3]) = (v.max(r[1]), v.max(r[1])),
        (0, _) => out[0] = v.min(r[1]),
        (1, _) => out[1] = v.clamp(r[0], r[2]),
        (2, _) => out[2] = v.clamp(r[1], r[3]),
        _ => out[3] = v.max(r[2]),
    }
    out
}

/// The handle for a press at the value `v`: the nearest one. For the same distance, the side of the pointer decides.
fn handle_at(r: [u8; 4], v: f32) -> usize {
    let distance = |i: usize| (r[i] as f32 - v).abs();
    let nearest = (0..4).fold(0, |best, i| if distance(i) < distance(best) { i } else { best });
    let last = (0..4).rev().find(|i| r[*i] == r[nearest]).unwrap_or(nearest);
    if v > r[nearest] as f32 { last } else { nearest }
}

fn range_control(ui: &Ui, key: &str, name: &str, channel: usize, r: [u8; 4]) -> El {
    const PAD: f32 = 8.0;
    const BAR: f32 = 16.0;
    let t = ui.t;
    let this = key == "this";
    let track = RIGHT - 2.0 * PAD;
    let x_of = |v: u8| PAD + v as f32 / 255.0 * track;
    let soft = r[0] != r[1] || r[2] != r[3];
    let show = |a: u8, b: u8| if a == b { a.to_string() } else { format!("{a} / {b}") };

    let end: [u8; 3] = match channel {
        1 => [255, 0, 0],
        2 => [0, 255, 0],
        3 => [0, 0, 255],
        _ => [255, 255, 255],
    };
    let ramp = [GradientStop { pos: 0.0, color: [0, 0, 0], opacity: 1.0 }, GradientStop { pos: 1.0, color: end, opacity: 1.0 }];
    let ramp = gradient_strip(&ramp, false, 256);

    // Each handle is a half triangle. Two halves with the same value make one triangle.
    let mut shape = Shape::new();
    let (top, bottom) = (BAR + 3.0, BAR + 13.0);
    for (i, v) in r.into_iter().enumerate() {
        let x = x_of(v);
        let side = if i % 2 == 0 { -6.0 } else { 6.0 };
        let color = if i < 2 { t.text2 } else { t.text };
        shape = shape.stroke_with(vec![[x, top], [x + side, bottom], [x, bottom]], true, 1.5, LineCap::Round, color).line(
            [x, top],
            [x, bottom],
            1.5,
            LineCap::Round,
            color,
        );
    }
    let bar = el()
        .key(format!("ls-range-{key}"))
        .role("slider")
        .w(RIGHT)
        .h(BAR + 16.0)
        .hit()
        .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
            let v = ((d.x - PAD) / track * 255.0).clamp(0.0, 255.0);
            if matches!(d.phase, Phase::Down) {
                if let Some(e) = &mut st.panels.layers.style {
                    e.grab = Some((handle_at(r, v), r));
                }
                return;
            }
            let Some((i, start)) = st.panels.layers.style.as_ref().and_then(|e| e.grab) else { return };
            let up = matches!(d.phase, Phase::Up);
            let phase = if up { Edit::End } else { Edit::Change };
            if !d.cancelled() {
                update(st, phase, |s| {
                    let range = range_of(s, channel, this);
                    *range = move_handle(*range, start, i, v.round() as u8);
                });
            }
            if up && let Some(e) = &mut st.panels.layers.style {
                e.grab = None;
            }
        })
        .child(
            el().absolute(PAD, 0.0)
                .size(track, BAR)
                .radius(3.0)
                .clip_rounded(3.0)
                .border(1.0, t.line_strong)
                .child(el().w_full().h_full().pixels_fit(&ramp, SurfaceFit::Stretch)),
        )
        .child(canvas(shape).absolute(0.0, 0.0).size(RIGHT, BAR + 16.0).inert());
    let edges = ui.switch_row(format!("ls-soft-{key}"), "Soft edges", soft, move |st: &mut AppState, on| {
        update(st, Edit::End, |s| {
            let r = range_of(s, channel, this);
            *r = if on {
                let black = r[0].saturating_add(48).min(r[2]);
                [r[0], black, r[3].saturating_sub(48).max(black), r[3]]
            } else {
                [r[0], r[0], r[3], r[3]]
            };
        });
    });
    let head = row()
        .w(RIGHT)
        .h(24.0)
        .items_center()
        .justify_between()
        .child(
            row()
                .gap(12.0)
                .items_center()
                .child(ui.label2(name))
                .child(text(format!("{}  to  {}", show(r[0], r[1]), show(r[2], r[3]))).font(TY_SMALL).color(t.text)),
        )
        .child(el().w(116.0).child(edges));
    col().w(RIGHT).gap(4.0).child(head).child(bar)
}

// ---- Scenes and tests ----

const SCENES: &[Scene] = &[
    ("layer_style_shadow", |s| {
        s.select_layer(5);
        open_effect(s, EffectRef::DropShadow(0));
    }),
    ("layer_style_bevel", |s| {
        s.select_layer(5);
        open_effect(s, EffectRef::Bevel);
        set_effect(s, EffectRef::Bevel, true);
    }),
    ("layer_style_gradient", |s| {
        s.select_layer(5);
        open_effect(s, EffectRef::GradientOverlay(usize::MAX));
        set_effect(s, EffectRef::GradientOverlay(usize::MAX), true);
    }),
    ("layer_style_off", |s| {
        s.select_layer(3);
        open_effect(s, EffectRef::Satin);
    }),
    ("layer_style_blend_if", |s| {
        s.select_layer(1);
        open_blend_if(s);
        update(s, Edit::End, |s| {
            s.blend_if[0].this_layer = [0, 0, 180, 240];
            s.blend_if[0].underlying = [24, 88, 255, 255];
        });
    }),
];

pub fn scenes() -> Vec<Scene> {
    SCENES.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(layer: usize) -> AppState {
        let mut st = AppState::new(true);
        st.select_layer(layer);
        st
    }

    /// The parts of the engine that a style can change, as text.
    fn print(st: &AppState) -> String {
        let s = st.session();
        let l = st.active_layer().expect("a layer");
        let style = s.v5.compositor.styles.get(&l.id).map(|v| serde_json::to_string(v).expect("text"));
        format!(
            "{:?} {:?} {:?} {:?} {} {}",
            l.effects.drop_shadow_opacity,
            l.effects.stroke_on,
            s.ext_styles.get(&l.id),
            style,
            l.opacity,
            s.past.len()
        )
    }

    #[test]
    fn ok_makes_one_undo_step_and_changes_the_layer() {
        let mut st = state(3);
        let steps = st.session().past.len();
        open_effect(&mut st, EffectRef::DropShadow(0));
        set_effect(&mut st, EffectRef::DropShadow(0), true);
        for v in [2.0, 9.0, 24.0] {
            update(&mut st, Edit::Change, |s| s.drop_shadows[0].distance = v);
        }
        update(&mut st, Edit::End, |s| s.drop_shadows[0].opacity = 0.8);
        assert_eq!(st.session().past.len(), steps, "a preview makes no undo step");
        assert!(st.active_layer().expect("a layer").effects.drop_shadow_on, "the preview is on the canvas");
        st.confirm_dialog();
        assert_eq!(st.session().past.len(), steps + 1);
        assert!(st.dialog.is_none() && st.panels.layers.style.is_none());
        let l = st.active_layer().expect("a layer");
        assert!(l.effects.drop_shadow_on);
        assert_eq!(l.effects.drop_shadow_opacity, 204);
        assert_eq!(st.session().v5.compositor.styles[&l.id].drop_shadows[0].distance, 24.0);
        st.session_mut().undo();
        assert!(!st.active_layer().expect("a layer").effects.drop_shadow_on);
    }

    #[test]
    fn cancel_leaves_the_document_as_it_was() {
        let mut st = state(5);
        let before = print(&st);
        open(&mut st);
        set_effect(&mut st, EffectRef::Stroke(0), true);
        set_effect(&mut st, EffectRef::Bevel, true);
        update(&mut st, Edit::End, |s| s.blend_if[0].underlying = [0, 60, 200, 255]);
        change(&mut st, Edit::End, |e| e.blending.opacity = 10);
        assert_ne!(print(&st), before);
        st.cancel_dialog();
        assert_eq!(print(&st), before);
    }

    #[test]
    fn ok_without_a_change_makes_no_undo_step() {
        let mut st = state(5);
        let before = print(&st);
        open(&mut st);
        st.confirm_dialog();
        assert_eq!(print(&st), before);
    }

    #[test]
    fn the_preview_switch_shows_the_old_and_the_new_style() {
        let mut st = state(3);
        open_effect(&mut st, EffectRef::Stroke(0));
        set_effect(&mut st, EffectRef::Stroke(0), true);
        set_preview(&mut st, false);
        assert!(!st.active_layer().expect("a layer").effects.stroke_on);
        set_preview(&mut st, true);
        assert!(st.active_layer().expect("a layer").effects.stroke_on);
    }

    #[test]
    fn a_style_keeps_its_values_in_the_older_fields() {
        let mut style = LayerStyle { enabled: true, ..LayerStyle::default() };
        for at in [
            EffectRef::Bevel,
            EffectRef::Stroke(0),
            EffectRef::DropShadow(0),
            EffectRef::ColorOverlay(0),
            EffectRef::GradientOverlay(0),
            EffectRef::Satin,
        ] {
            add_effect(&mut style, at, [10, 20, 30], new_pattern());
        }
        let (e, x) = to_fields(&style, ExtendedLayerStyle::default());
        let back = from_fields(&e, Some(&x));
        let names = |s: &LayerStyle| list_of(s).iter().map(|e| e.at.name()).collect::<Vec<_>>();
        assert_eq!(names(&back), names(&style));
        assert!((back.drop_shadows[0].angle_deg - 120.0).abs() < 6.0);
        assert!((back.drop_shadows[0].distance - 8.0).abs() <= 1.0);
        assert!((back.drop_shadows[0].size - 12.0).abs() <= 1.5);
    }

    #[test]
    fn effects_of_one_kind_can_repeat() {
        let mut st = state(3);
        open_effect(&mut st, EffectRef::DropShadow(0));
        set_effect(&mut st, EffectRef::DropShadow(0), true);
        update(&mut st, Edit::End, |s| {
            add_effect(s, EffectRef::DropShadow(0), [0; 3], new_pattern());
        });
        st.confirm_dialog();
        let l = st.active_layer().expect("a layer");
        assert_eq!(effects(st.session(), l).len(), 2);
        let id = l.id;
        toggle_effect(&mut st, id, EffectRef::DropShadow(1));
        let l = st.active_layer().expect("a layer");
        assert!(!effect_on(st.session(), l, EffectRef::DropShadow(1)));
        assert!(effect_on(st.session(), l, EffectRef::DropShadow(0)));
        toggle_all(&mut st, id);
        assert!(!effects_on(st.session(), st.active_layer().expect("a layer")));
    }

    #[test]
    fn handles_of_a_range_keep_their_order() {
        let joined = [0, 0, 255, 255];
        assert_eq!(move_handle(joined, joined, 0, 40), [40, 40, 255, 255]);
        assert_eq!(move_handle(joined, joined, 3, 200), [0, 0, 200, 200]);
        let split = [10, 40, 200, 240];
        assert_eq!(move_handle(split, split, 1, 250), [10, 200, 200, 240]);
        assert_eq!(move_handle(split, split, 0, 90), [40, 40, 200, 240]);
        assert_eq!(handle_at(split, 60.0), 1);
        assert_eq!(handle_at(split, 230.0), 3);
        assert_eq!(handle_at([100, 100, 100, 100], 90.0), 0);
        assert_eq!(handle_at([100, 100, 100, 100], 120.0), 3);
    }

    #[test]
    fn a_document_without_layers_opens_no_window() {
        let mut st = AppState::new(true);
        st.session_mut().doc.layers.clear();
        open(&mut st);
        open_blend_if(&mut st);
        assert!(st.dialog.is_none());
    }
}
