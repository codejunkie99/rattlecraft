//! The style state of one layer at one moment: all effects with all parameters, the blend mode
//! and the fill opacity.
//!
//! The document keeps effects in three places: the effects of the base format in the layer, the
//! extended style in the session, and the complete layer style of the compositor. A
//! [`StyleState`] holds all three, so a frame or a keyframe restores exactly what the user saw.
//!
//! [`StyleState::mix`] interpolates two states. Numbers and colors change evenly. An effect that
//! only one side has fades in or out through its opacity. A setting that is not a number, for
//! example a blend mode, keeps its first value until the second state starts.

use std::collections::HashSet;
use std::sync::Arc;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Number, Value, json};

use crate::rt_core::color::{BlendMode, Rgba8};
use crate::rt_core::doc::{Layer, LayerEffects};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio_pro3::ExtendedLayerStyle;
use crate::studio5::blend;
use crate::studio5::compositor::style::{Bevel, EffectFill, Glow, LayerStyle, Overlay, Satin, Shadow, Stroke};

#[derive(Clone)]
pub struct StyleState {
    pub blend: BlendMode,
    pub fill_opacity: u8,
    pub effects: LayerEffects,
    pub extended: Option<ExtendedLayerStyle>,
    pub style: Option<LayerStyle>,
}

impl Default for StyleState {
    fn default() -> Self {
        Self { blend: BlendMode::Normal, fill_opacity: 255, effects: LayerEffects::none(), extended: None, style: None }
    }
}

impl PartialEq for StyleState {
    fn eq(&self, other: &Self) -> bool {
        (self.blend, self.fill_opacity, self.effects) == (other.blend, other.fill_opacity, other.effects)
            && match (&self.extended, &other.extended) {
                (None, None) => true,
                (Some(a), Some(b)) => extended_to_json(a) == extended_to_json(b),
                _ => false,
            }
            && match (&self.style, &other.style) {
                (None, None) => true,
                (Some(a), Some(b)) => same_style(a, b),
                _ => false,
            }
    }
}

impl std::fmt::Debug for StyleState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.to_json(&mut TileTable::default()))
    }
}

/// Two styles are equal when all parameters are equal and all patterns use the same pixels.
pub fn same_style(a: &LayerStyle, b: &LayerStyle) -> bool {
    let tiles = |s: &LayerStyle| -> Vec<Option<*const Surface>> { fills(s).iter().map(|f| tile_of(f).map(Arc::as_ptr)).collect() };
    serde_json::to_value(a).ok() == serde_json::to_value(b).ok() && tiles(a) == tiles(b)
}

impl StyleState {
    pub fn capture(session: &StudioSession, layer: &Layer) -> Self {
        Self {
            blend: layer.blend,
            fill_opacity: layer.fill_opacity,
            effects: layer.effects,
            extended: session.ext_styles.get(&layer.id).copied(),
            style: session.v5.compositor.styles.get(&layer.id).cloned(),
        }
    }

    /// Captures the state again, and keeps the old allocation when nothing changed.
    pub fn capture_shared(session: &StudioSession, layer: &Layer, old: Option<&Arc<StyleState>>) -> Arc<StyleState> {
        let now = Self::capture(session, layer);
        match old {
            Some(o) if **o == now => o.clone(),
            _ => Arc::new(now),
        }
    }

    /// Writes the state into the document and the session.
    pub fn apply(&self, session: &mut StudioSession, layer_index: usize) {
        let Some(layer) = session.doc.layers.get_mut(layer_index) else { return };
        layer.blend = self.blend;
        layer.fill_opacity = self.fill_opacity;
        layer.effects = self.effects;
        let id = layer.id;
        match self.extended {
            Some(e) => drop(session.ext_styles.insert(id, e)),
            None => drop(session.ext_styles.remove(&id)),
        }
        match &self.style {
            Some(s) => drop(session.v5.compositor.styles.insert(id, s.clone())),
            None => drop(session.v5.compositor.styles.remove(&id)),
        }
    }

    /// The state at the fraction `t` of the way from `a` to `b`. A curve with overshoot gives a
    /// `t` below 0 or above 1. Then the numbers go past the target, inside their valid range.
    pub fn mix(a: &StyleState, b: &StyleState, t: f64) -> StyleState {
        if t == 0.0 || a == b {
            return a.clone();
        }
        if t == 1.0 {
            return b.clone();
        }
        StyleState {
            blend: a.blend,
            fill_opacity: Field::mix(a.fill_opacity, b.fill_opacity, t),
            effects: mix_effects(&a.effects, &b.effects, t),
            extended: match (&a.extended, &b.extended) {
                (None, None) => None,
                (x, y) => Some(mix_extended(&x.unwrap_or_default(), &y.unwrap_or_default(), t)),
            },
            style: match (&a.style, &b.style) {
                (None, None) => None,
                (x, y) => Some(mix_layer_style(x.as_ref(), y.as_ref(), t)),
            },
        }
    }

    /// The state with another global light. The effects of the base format have no setting for the
    /// global light, so their drop shadow always follows it.
    pub fn with_light(&self, angle_deg: f64, altitude_deg: f64) -> StyleState {
        let mut out = self.clone();
        if out.effects.drop_shadow_on {
            let distance = (out.effects.drop_shadow_dx as f64).hypot(out.effects.drop_shadow_dy as f64);
            let (sin, cos) = angle_deg.to_radians().sin_cos();
            // The shadow falls away from the light. The y axis of the document points down.
            out.effects.drop_shadow_dx = (-cos * distance).round() as i16;
            out.effects.drop_shadow_dy = (sin * distance).round() as i16;
        }
        if let Some(s) = &mut out.style {
            for shadow in s.drop_shadows.iter_mut().chain(&mut s.inner_shadows).filter(|x| x.use_global_light) {
                shadow.angle_deg = angle_deg as f32;
            }
            if let Some(b) = s.bevel.as_mut().filter(|b| b.use_global_light) {
                b.angle_deg = angle_deg as f32;
                b.altitude_deg = altitude_deg as f32;
            }
        }
        out
    }

    /// True when the global light changes the picture of this layer.
    pub fn uses_light(&self) -> bool {
        self.effects.drop_shadow_on
            || self.style.as_ref().is_some_and(|s| {
                s.drop_shadows.iter().chain(&s.inner_shadows).any(|x| x.use_global_light) || s.bevel.as_ref().is_some_and(|b| b.use_global_light)
            })
    }

    /// The JSON form. The pixels of patterns go to `tiles`, because the JSON has only an index.
    pub fn to_json(&self, tiles: &mut TileTable) -> Value {
        let mut v = Map::new();
        if self.blend != BlendMode::Normal {
            v.insert("blend".into(), json!(blend::name(self.blend)));
        }
        if self.fill_opacity != 255 {
            v.insert("fillOpacity".into(), json!(self.fill_opacity));
        }
        if self.effects != LayerEffects::none() {
            v.insert("effects".into(), effects_to_json(&self.effects));
        }
        if let Some(e) = &self.extended {
            v.insert("extended".into(), extended_to_json(e));
        }
        if let Some(s) = &self.style {
            v.insert("style".into(), serde_json::to_value(s).unwrap_or(Value::Null));
            let index: Vec<Value> = fills(s).iter().map(|f| tile_of(f).map_or(Value::Null, |t| json!(tiles.index_of(t)))).collect();
            if index.iter().any(|i| !i.is_null()) {
                v.insert("tiles".into(), Value::Array(index));
            }
        }
        Value::Object(v)
    }

    pub fn from_json(v: &Value, tiles: &[Arc<Surface>]) -> Result<StyleState, String> {
        let o = v.as_object().ok_or("A layer style is not an object")?;
        let mut out = StyleState::default();
        if let Some(b) = o.get("blend") {
            out.blend = b.as_str().and_then(blend::from_name).ok_or("A layer style has an unknown blend mode")?;
        }
        if let Some(f) = o.get("fillOpacity") {
            out.fill_opacity = Field::get(f).ok_or("A layer style has a fill opacity that is not valid")?;
        }
        if let Some(e) = o.get("effects") {
            out.effects = effects_from_json(e, LayerEffects::none());
        }
        if let Some(e) = o.get("extended") {
            out.extended = Some(extended_from_json(e, ExtendedLayerStyle::default()));
        }
        if let Some(s) = o.get("style") {
            let mut style: LayerStyle = serde_json::from_value(s.clone()).map_err(|e| format!("A layer style is not valid: {e}"))?;
            if let Some(index) = o.get("tiles").and_then(Value::as_array) {
                for (fill, i) in fills_mut(&mut style).into_iter().zip(index) {
                    if let (EffectFill::Pattern(p), Some(i)) = (fill, i.as_u64()) {
                        p.tile = Some(tiles.get(i as usize).ok_or("A layer style uses a pattern that does not exist")?.clone());
                    }
                }
            }
            out.style = Some(style);
        }
        Ok(out)
    }
}

/// The pattern pixels of many styles, each one time.
#[derive(Default)]
pub struct TileTable {
    pub tiles: Vec<Arc<Surface>>,
}

impl TileTable {
    fn index_of(&mut self, tile: &Arc<Surface>) -> usize {
        self.tiles.iter().position(|t| Arc::ptr_eq(t, tile)).unwrap_or_else(|| {
            self.tiles.push(tile.clone());
            self.tiles.len() - 1
        })
    }
}

fn tile_of(f: &EffectFill) -> Option<&Arc<Surface>> {
    match f {
        EffectFill::Pattern(p) => p.tile.as_ref(),
        _ => None,
    }
}

/// All fills of a style in a fixed order.
fn fills(s: &LayerStyle) -> Vec<&EffectFill> {
    let glows = s.outer_glow.iter().chain(&s.inner_glow).map(|g| &g.fill);
    glows.chain(s.overlays.iter().map(|o| &o.fill)).chain(s.strokes.iter().map(|o| &o.fill)).collect()
}

fn fills_mut(s: &mut LayerStyle) -> Vec<&mut EffectFill> {
    let glows = s.outer_glow.iter_mut().chain(&mut s.inner_glow).map(|g| &mut g.fill);
    glows.chain(s.overlays.iter_mut().map(|o| &mut o.fill)).chain(s.strokes.iter_mut().map(|o| &mut o.fill)).collect()
}

/// `a` to `b` at the fraction `t`.
pub fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// The angle at the fraction `t` on the shorter way from `a` to `b`, in degrees.
pub fn lerp_angle(a: f64, b: f64, t: f64) -> f64 {
    let d = (b - a).rem_euclid(360.0);
    let turn = if d > 180.0 { d - 360.0 } else { d };
    if t == 1.0 { b } else { a + turn * t }
}

/// A field of the two older style structures.
trait Field: Copy {
    fn put(self) -> Value;
    fn get(v: &Value) -> Option<Self>;
    fn mix(a: Self, b: Self, t: f64) -> Self;
}

impl Field for bool {
    fn put(self) -> Value {
        json!(self)
    }
    fn get(v: &Value) -> Option<Self> {
        v.as_bool()
    }
    fn mix(a: Self, _: Self, _: f64) -> Self {
        a
    }
}

macro_rules! integer_field {
    ($($t:ty),+) => {$(
        impl Field for $t {
            fn put(self) -> Value {
                json!(self)
            }
            fn get(v: &Value) -> Option<Self> {
                v.as_i64().and_then(|n| n.try_into().ok())
            }
            fn mix(a: Self, b: Self, t: f64) -> Self {
                // A conversion from `f64` keeps the value inside the range of the integer.
                lerp(a as f64, b as f64, t).round() as $t
            }
        }
    )+};
}
integer_field!(u8, i16);

impl Field for Rgba8 {
    fn put(self) -> Value {
        json!([self.r, self.g, self.b, self.a])
    }
    fn get(v: &Value) -> Option<Self> {
        crate::studio5::params::parse_color(v)
    }
    fn mix(a: Self, b: Self, t: f64) -> Self {
        Rgba8::new(u8::mix(a.r, b.r, t), u8::mix(a.g, b.g, t), u8::mix(a.b, b.b, t), u8::mix(a.a, b.a, t))
    }
}

macro_rules! record {
    ($ty:ty, $to:ident, $from:ident, $mix:ident, [$($f:ident),+ $(,)?]) => {
        fn $to(v: &$ty) -> Value {
            let mut m = Map::new();
            $(m.insert(stringify!($f).into(), v.$f.put());)+
            Value::Object(m)
        }
        fn $from(j: &Value, mut v: $ty) -> $ty {
            $(if let Some(x) = j.get(stringify!($f)).and_then(Field::get) {
                v.$f = x;
            })+
            v
        }
        fn $mix(a: &$ty, b: &$ty, t: f64) -> $ty {
            let mut v = *a;
            $(v.$f = Field::mix(a.$f, b.$f, t);)+
            v
        }
    };
}

record!(
    LayerEffects,
    effects_to_json,
    effects_from_json,
    mix_all_effects,
    [
        effects_enabled,
        drop_shadow_on,
        drop_shadow_color,
        drop_shadow_opacity,
        drop_shadow_dx,
        drop_shadow_dy,
        drop_shadow_blur,
        outer_glow_on,
        outer_glow_color,
        outer_glow_opacity,
        outer_glow_radius,
        stroke_on,
        stroke_color,
        stroke_width,
        color_overlay_on,
        color_overlay_color,
        color_overlay_opacity,
    ]
);

record!(
    ExtendedLayerStyle,
    extended_to_json,
    extended_from_json,
    mix_all_extended,
    [
        inner_shadow_on,
        inner_shadow_color,
        inner_shadow_opacity,
        inner_glow_on,
        inner_glow_color,
        inner_glow_opacity,
        satin_on,
        satin_opacity,
        gradient_overlay_on,
        grad_start,
        grad_end,
        grad_opacity,
        pattern_overlay_on,
        pat_opacity,
        bevel_on,
        bevel_depth,
        blend_if_this_lo,
        blend_if_this_hi,
        blend_if_under_lo,
        blend_if_under_hi,
    ]
);

/// Prepares two structures for the mix. An effect that only one side has gets the parameters of
/// that side on both sides, and the strength 0 on the side without the effect.
macro_rules! fade_missing {
    ($a:ident, $b:ident, $on:ident, $strength:ident, [$($p:ident),*]) => {
        if $a.$on != $b.$on {
            let (from, to) = if $a.$on { ($a, &mut $b) } else { ($b, &mut $a) };
            $(to.$p = from.$p;)*
            to.$strength = Default::default();
            to.$on = from.$on;
        }
    };
}

fn mix_effects(a: &LayerEffects, b: &LayerEffects, t: f64) -> LayerEffects {
    let (mut a, mut b) = (*a, *b);
    for e in [&mut a, &mut b] {
        if !e.effects_enabled {
            (e.drop_shadow_on, e.outer_glow_on, e.stroke_on, e.color_overlay_on) = (false, false, false, false);
            e.effects_enabled = true;
        }
    }
    fade_missing!(a, b, drop_shadow_on, drop_shadow_opacity, [drop_shadow_color, drop_shadow_dx, drop_shadow_dy, drop_shadow_blur]);
    fade_missing!(a, b, outer_glow_on, outer_glow_opacity, [outer_glow_color, outer_glow_radius]);
    fade_missing!(a, b, color_overlay_on, color_overlay_opacity, [color_overlay_color]);
    // A stroke has no opacity. It fades through the alpha value of its color.
    if a.stroke_on != b.stroke_on {
        let (from, to) = if a.stroke_on { (a, &mut b) } else { (b, &mut a) };
        to.stroke_on = true;
        to.stroke_width = from.stroke_width;
        to.stroke_color = Rgba8 { a: 0, ..from.stroke_color };
    }
    mix_all_effects(&a, &b, t)
}

fn mix_extended(a: &ExtendedLayerStyle, b: &ExtendedLayerStyle, t: f64) -> ExtendedLayerStyle {
    let (mut a, mut b) = (*a, *b);
    fade_missing!(a, b, inner_shadow_on, inner_shadow_opacity, [inner_shadow_color]);
    fade_missing!(a, b, inner_glow_on, inner_glow_opacity, [inner_glow_color]);
    fade_missing!(a, b, satin_on, satin_opacity, []);
    fade_missing!(a, b, gradient_overlay_on, grad_opacity, [grad_start, grad_end]);
    fade_missing!(a, b, pattern_overlay_on, pat_opacity, []);
    fade_missing!(a, b, bevel_on, bevel_depth, []);
    mix_all_extended(&a, &b, t)
}

/// One effect of the complete layer style.
trait Effect: Clone + Serialize + DeserializeOwned {
    fn enabled(&self) -> bool;
    fn fill(&mut self) -> Option<&mut EffectFill> {
        None
    }
}

macro_rules! effect {
    (fill $($t:ty),+) => {$(
        impl Effect for $t {
            fn enabled(&self) -> bool {
                self.enabled
            }
            fn fill(&mut self) -> Option<&mut EffectFill> {
                Some(&mut self.fill)
            }
        }
    )+};
    ($($t:ty),+) => {$(
        impl Effect for $t {
            fn enabled(&self) -> bool {
                self.enabled
            }
        }
    )+};
}
effect!(Shadow, Bevel, Satin);
effect!(fill Glow, Overlay, Stroke);

/// Names of values from 0 to 1. An overshoot must not leave this range.
const FRACTIONS: &[&str] = &["opacity", "highlight_opacity", "shadow_opacity", "spread", "noise", "range", "jitter", "pos"];

/// Interpolates two JSON values of the same structure. Everything that is not a number, and
/// lists of different length, keep the value of `a`.
fn mix_json(key: &str, a: &Value, b: &Value, t: f64) -> Value {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (Some(p), Some(q)) = (x.as_f64(), y.as_f64()) else { return a.clone() };
            if x.is_f64() || y.is_f64() {
                let mut v = if key == "angle_deg" { lerp_angle(p, q, t) } else { lerp(p, q, t) };
                if key != "angle_deg" {
                    v = v.max(p.min(q).min(0.0));
                }
                if FRACTIONS.contains(&key) {
                    v = v.min(p.max(q).max(1.0));
                }
                Number::from_f64(v).map_or_else(|| a.clone(), Value::Number)
            } else {
                // Whole numbers in a style are 8-bit values: colors and the ranges of "Blend If".
                json!(lerp(p, q, t).round().clamp(0.0, 255.0) as u8)
            }
        }
        (Value::Array(x), Value::Array(y)) if x.len() == y.len() => Value::Array(x.iter().zip(y).map(|(p, q)| mix_json(key, p, q, t)).collect()),
        (Value::Object(x), Value::Object(y)) => {
            Value::Object(x.iter().map(|(k, p)| (k.clone(), y.get(k).map_or_else(|| p.clone(), |q| mix_json(k, p, q, t)))).collect())
        }
        _ => a.clone(),
    }
}

fn mix_effect<T: Effect>(a: Option<&T>, b: Option<&T>, t: f64) -> Option<T> {
    let (a, b) = (a.filter(|e| e.enabled()), b.filter(|e| e.enabled()));
    let (source, value) = match (a, b) {
        (None, None) => return None,
        (Some(x), Some(y)) => (x, mix_json("", &serde_json::to_value(x).ok()?, &serde_json::to_value(y).ok()?, t)),
        (x, y) => {
            let source = x.or(y)?;
            let strength = if x.is_some() { 1.0 - t } else { t };
            let mut v = serde_json::to_value(source).ok()?;
            for (k, n) in v.as_object_mut()? {
                if k.ends_with("opacity")
                    && let Some(o) = n.as_f64()
                {
                    *n = json!((o * strength).clamp(0.0, 1.0));
                }
            }
            (source, v)
        }
    };
    let mut out: T = serde_json::from_value(value).ok()?;
    let mut source = source.clone();
    // The JSON form has no pattern pixels.
    if let (Some(EffectFill::Pattern(to)), Some(EffectFill::Pattern(from))) = (out.fill(), source.fill()) {
        to.tile = from.tile.clone();
    }
    Some(out)
}

fn mix_list<T: Effect>(a: &[T], b: &[T], t: f64) -> Vec<T> {
    (0..a.len().max(b.len())).filter_map(|i| mix_effect(a.get(i), b.get(i), t)).collect()
}

fn mix_layer_style(a: Option<&LayerStyle>, b: Option<&LayerStyle>, t: f64) -> LayerStyle {
    let visible = |s: Option<&LayerStyle>| match s {
        Some(s) if s.enabled => s.clone(),
        Some(s) => LayerStyle { blend_if: s.blend_if, ..Default::default() },
        None => LayerStyle::default(),
    };
    let (x, y) = (visible(a), visible(b));
    let blend_if = match (serde_json::to_value(x.blend_if), serde_json::to_value(y.blend_if)) {
        (Ok(p), Ok(q)) => serde_json::from_value(mix_json("", &p, &q, t)).unwrap_or(x.blend_if),
        _ => x.blend_if,
    };
    LayerStyle {
        enabled: x.enabled || y.enabled,
        drop_shadows: mix_list(&x.drop_shadows, &y.drop_shadows, t),
        inner_shadows: mix_list(&x.inner_shadows, &y.inner_shadows, t),
        outer_glow: mix_effect(x.outer_glow.as_ref(), y.outer_glow.as_ref(), t),
        inner_glow: mix_effect(x.inner_glow.as_ref(), y.inner_glow.as_ref(), t),
        bevel: mix_effect(x.bevel.as_ref(), y.bevel.as_ref(), t),
        satin: mix_effect(x.satin.as_ref(), y.satin.as_ref(), t),
        overlays: mix_list(&x.overlays, &y.overlays, t),
        strokes: mix_list(&x.strokes, &y.strokes, t),
        blend_if,
    }
}

/// The distance in pixels that the effects of a style can reach outside the layer pixels.
pub fn reach(s: &StyleState) -> f64 {
    let e = &s.effects;
    let mut r = 0.0f64;
    if e.effects_enabled {
        if e.drop_shadow_on {
            r = r.max((e.drop_shadow_dx as f64).hypot(e.drop_shadow_dy as f64) + e.drop_shadow_blur as f64 + 8.0);
        }
        if e.outer_glow_on {
            r = r.max(e.outer_glow_radius as f64 + 8.0);
        }
    }
    if let Some(s) = s.style.as_ref().filter(|s| s.enabled) {
        let far = |d: f32, size: f32| (d.abs() + 2.0 * size.abs()) as f64 + 8.0;
        r = s.drop_shadows.iter().chain(&s.inner_shadows).fold(r, |r, x| r.max(far(x.distance, x.size)));
        r = s.outer_glow.iter().chain(&s.inner_glow).fold(r, |r, x| r.max(far(0.0, x.size)));
        r = s.bevel.iter().fold(r, |r, x| r.max(far(0.0, x.size + x.soften)));
        r = s.satin.iter().fold(r, |r, x| r.max(far(x.distance, x.size)));
        r = s.strokes.iter().fold(r, |r, x| r.max(far(0.0, x.size)));
    }
    r
}

/// The ids of the layers that have an entry in one of the style tables of the session.
pub fn styled_layers(session: &StudioSession) -> HashSet<u32> {
    session.ext_styles.keys().chain(session.v5.compositor.styles.keys()).copied().collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::studio5::compositor::style::{BlendRange, Contour, GradientFill, GradientStop, GradientStyle, PatternFill, StrokePosition};

    pub fn shadow(size: f32, opacity: f32, angle: f32) -> Shadow {
        Shadow {
            enabled: true,
            blend: BlendMode::Multiply,
            color: [10, 20, 200],
            opacity,
            angle_deg: angle,
            use_global_light: true,
            distance: 10.0,
            spread: 0.0,
            size,
            contour: Contour(vec![(0.0, 0.0), (1.0, 1.0)]),
            noise: 0.0,
            knocks_out: true,
        }
    }

    fn pattern_stroke(tile: &Arc<Surface>) -> Stroke {
        Stroke {
            enabled: true,
            size: 3.0,
            position: StrokePosition::Outside,
            blend: BlendMode::Normal,
            opacity: 1.0,
            fill: EffectFill::Pattern(PatternFill {
                name: "Dots é".into(),
                tile: Some(tile.clone()),
                scale: 1.0,
                offset: (0.0, 0.0),
                link_with_layer: true,
            }),
        }
    }

    pub fn styled(shadows: Vec<Shadow>) -> StyleState {
        StyleState { style: Some(LayerStyle { enabled: true, drop_shadows: shadows, ..Default::default() }), ..Default::default() }
    }

    #[test]
    fn numbers_and_colors_of_two_styles_change_evenly() {
        let mut b = shadow(30.0, 0.9, -170.0);
        b.color = [110, 20, 100];
        b.blend = BlendMode::Screen;
        let m = StyleState::mix(&styled(vec![shadow(10.0, 0.5, 170.0)]), &styled(vec![b]), 0.5);
        let s = &m.style.unwrap().drop_shadows[0];
        assert_eq!((s.size, s.color), (20.0, [60, 20, 150]));
        assert!((s.opacity - 0.7).abs() < 1e-6);
        assert!((s.angle_deg - 180.0).abs() < 1e-3, "the angle uses the shorter way: {}", s.angle_deg);
        assert_eq!(s.blend, BlendMode::Multiply, "a blend mode has no value in the middle");
    }

    #[test]
    fn an_effect_that_only_one_side_has_fades() {
        let (none, some) = (StyleState::default(), styled(vec![shadow(10.0, 0.8, 90.0)]));
        let up = StyleState::mix(&none, &some, 0.25).style.unwrap();
        let down = StyleState::mix(&some, &none, 0.25).style.unwrap();
        assert!(up.enabled && down.enabled);
        assert!((up.drop_shadows[0].opacity - 0.2).abs() < 1e-6);
        assert!((down.drop_shadows[0].opacity - 0.6).abs() < 1e-6);
        assert_eq!(up.drop_shadows[0].size, 10.0, "only the opacity changes");
        // A hidden style is the same as no style.
        let mut hidden = some.clone();
        hidden.style.as_mut().unwrap().enabled = false;
        assert_eq!(StyleState::mix(&hidden, &some, 0.25).style.unwrap().drop_shadows[0].opacity, up.drop_shadows[0].opacity);
        // A list with one more entry on one side.
        let two = styled(vec![shadow(10.0, 0.8, 90.0), shadow(50.0, 0.4, 0.0)]);
        let m = StyleState::mix(&some, &two, 0.5).style.unwrap();
        assert_eq!(m.drop_shadows.len(), 2);
        assert!((m.drop_shadows[1].opacity - 0.2).abs() < 1e-6);
    }

    #[test]
    fn base_effects_mix_and_fade() {
        let on = LayerEffects {
            drop_shadow_on: true,
            drop_shadow_dx: 20,
            drop_shadow_opacity: 200,
            stroke_on: true,
            stroke_width: 5,
            ..LayerEffects::none()
        };
        let state = |effects| StyleState { effects, ..Default::default() };
        let m = StyleState::mix(&state(LayerEffects::none()), &state(on), 0.5).effects;
        assert!(m.drop_shadow_on && m.stroke_on);
        assert_eq!((m.drop_shadow_opacity, m.drop_shadow_dx, m.stroke_width, m.stroke_color.a), (100, 20, 5, 128));
        let moved = LayerEffects { drop_shadow_dx: -20, drop_shadow_blur: 28, ..on };
        let m = StyleState::mix(&state(on), &state(moved), 0.5).effects;
        assert_eq!((m.drop_shadow_dx, m.drop_shadow_blur, m.drop_shadow_opacity), (0, 18, 200));
        let off = LayerEffects { effects_enabled: false, ..on };
        assert_eq!(StyleState::mix(&state(off), &state(on), 0.5).effects.drop_shadow_opacity, 100);
        // The extended style of the session.
        let ext = |on: bool, lo: u8| StyleState {
            extended: Some(ExtendedLayerStyle { bevel_on: on, bevel_depth: 80, blend_if_this_lo: lo, ..Default::default() }),
            ..Default::default()
        };
        let plain = |fill_opacity, blend| StyleState { fill_opacity, blend, ..Default::default() };
        let m = StyleState::mix(&plain(0, BlendMode::Screen), &plain(100, BlendMode::Color), 0.5);
        assert_eq!((m.fill_opacity, m.blend), (50, BlendMode::Screen));
        let m = StyleState::mix(&ext(false, 0), &ext(true, 100), 0.5).extended.unwrap();
        assert_eq!((m.bevel_on, m.bevel_depth, m.blend_if_this_lo), (true, 40, 50));
        assert!(StyleState::mix(&StyleState::default(), &ext(true, 0), 0.5).extended.is_some());
    }

    #[test]
    fn the_ends_are_exact_and_an_overshoot_stays_valid() {
        let (a, b) = (styled(vec![shadow(10.0, 0.9, 0.0)]), styled(vec![shadow(2.0, 1.0, 10.0)]));
        assert_eq!(StyleState::mix(&a, &b, 0.0), a);
        assert_eq!(StyleState::mix(&a, &b, 1.0), b);
        for t in [-3.0, -0.2, 1.4, 4.0] {
            let m = StyleState::mix(&a, &b, t).style.unwrap();
            let s = &m.drop_shadows[0];
            assert!(s.size >= 0.0 && (0.0..=1.0).contains(&s.opacity), "t {t}: size {} opacity {}", s.size, s.opacity);
        }
        let e = |v: u8| StyleState {
            effects: LayerEffects { drop_shadow_on: true, drop_shadow_opacity: v, ..LayerEffects::none() },
            ..Default::default()
        };
        assert_eq!(StyleState::mix(&e(100), &e(250), 1.5).effects.drop_shadow_opacity, 255);
    }

    #[test]
    fn gradients_mix_and_patterns_keep_their_pixels() {
        let gradient = |c: [u8; 3], n: usize| {
            let stops = (0..n).map(|i| GradientStop { pos: i as f32, color: c, opacity: 1.0 }).collect();
            let g = GradientFill {
                stops,
                style: GradientStyle::Radial,
                angle_deg: 0.0,
                scale: 1.0,
                reverse: false,
                align_with_layer: true,
                dither: false,
                smoothness: 0.0,
            };
            let o = Overlay { enabled: true, blend: BlendMode::Normal, opacity: 1.0, fill: EffectFill::Gradient(g) };
            StyleState { style: Some(LayerStyle { enabled: true, overlays: vec![o], ..Default::default() }), ..Default::default() }
        };
        let first_color = |s: &StyleState| match &s.style.as_ref().unwrap().overlays[0].fill {
            EffectFill::Gradient(g) => g.stops[0].color,
            _ => panic!("not a gradient"),
        };
        assert_eq!(first_color(&StyleState::mix(&gradient([0, 0, 0], 2), &gradient([200, 100, 50], 2), 0.5)), [100, 50, 25]);
        assert_eq!(
            first_color(&StyleState::mix(&gradient([0, 0, 0], 2), &gradient([200, 100, 50], 3), 0.5)),
            [0, 0, 0],
            "a different number of stops holds"
        );

        let tile = Arc::new(Surface::new(4, 4, Rgba8::new(1, 2, 3, 255)));
        let p = |size: f32| {
            let mut s = pattern_stroke(&tile);
            s.size = size;
            StyleState { style: Some(LayerStyle { enabled: true, strokes: vec![s], ..Default::default() }), ..Default::default() }
        };
        for m in [StyleState::mix(&p(2.0), &p(6.0), 0.5), StyleState::mix(&StyleState::default(), &p(4.0), 0.5)] {
            let style = m.style.unwrap();
            assert_eq!(style.strokes[0].size, 4.0);
            assert!(tile_of(&style.strokes[0].fill).is_some_and(|t| Arc::ptr_eq(t, &tile)));
        }
    }

    #[test]
    fn a_state_survives_json_with_all_parts() {
        let tile = Arc::new(Surface::new(4, 4, Rgba8::new(1, 2, 3, 255)));
        let mut style = styled(vec![shadow(0.1, 0.3, 33.3)]);
        let s = style.style.as_mut().unwrap();
        s.strokes = vec![pattern_stroke(&tile), pattern_stroke(&tile)];
        s.blend_if[2] = BlendRange { this_layer: [1, 2, 3, 4], underlying: [5, 6, 7, 8] };
        style.extended = Some(ExtendedLayerStyle { satin_on: true, grad_start: Rgba8::new(9, 8, 7, 6), ..Default::default() });
        style.effects.drop_shadow_dx = -300;
        style.blend = BlendMode::HardMix;
        style.fill_opacity = 77;
        let mut tiles = TileTable::default();
        let json = style.to_json(&mut tiles);
        assert_eq!(tiles.tiles.len(), 1, "each pattern is stored one time");
        let text = json.to_string();
        let back = StyleState::from_json(&serde_json::from_str(&text).unwrap(), &tiles.tiles).unwrap();
        assert!(back == style);
        assert_eq!(StyleState::default().to_json(&mut tiles), json!({}));
        assert!(StyleState::from_json(&json!({}), &[]).unwrap() == StyleState::default());
        assert!(StyleState::from_json(&json, &[]).is_err(), "the pattern does not exist");
        assert!(StyleState::from_json(&json!([1]), &[]).is_err());
        for bad in [json!({"style": {"drop_shadows": 5}}), json!({"blend": "x"}), json!({"fillOpacity": 256})] {
            assert!(StyleState::from_json(&bad, &[]).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_global_light_turns_shadows() {
        let mut s = styled(vec![shadow(5.0, 1.0, 10.0), Shadow { use_global_light: false, ..shadow(5.0, 1.0, 10.0) }]);
        s.effects = LayerEffects { drop_shadow_on: true, drop_shadow_dx: 6, drop_shadow_dy: 8, ..LayerEffects::none() };
        assert!(s.uses_light());
        let lit = s.with_light(180.0, 30.0);
        assert_eq!((lit.effects.drop_shadow_dx, lit.effects.drop_shadow_dy), (10, 0), "light from the left, shadow to the right");
        let up = s.with_light(90.0, 30.0);
        assert_eq!((up.effects.drop_shadow_dx, up.effects.drop_shadow_dy), (0, 10), "light from above, shadow down");
        let shadows = &lit.style.unwrap().drop_shadows;
        assert_eq!((shadows[0].angle_deg, shadows[1].angle_deg), (180.0, 10.0));
        assert!(!StyleState::default().uses_light());
    }

    #[test]
    fn angles_use_the_shorter_way() {
        assert_eq!(lerp_angle(170.0, -170.0, 0.5), 180.0);
        assert_eq!(lerp_angle(-170.0, 170.0, 0.5), -180.0);
        assert_eq!(lerp_angle(0.0, 90.0, 0.5), 45.0);
        assert_eq!(lerp_angle(10.0, 350.0, 1.0), 350.0);
    }
}
