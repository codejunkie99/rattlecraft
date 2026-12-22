//! The layer style: all effects of one layer with their complete parameters.
//!
//! Angles are in degrees, counterclockwise from the positive x axis, and give the direction
//! of the light. Distances and sizes are in pixels. Opacity, spread, choke, noise and range
//! are fractions from 0 to 1. Colors are straight RGB.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::rt_core::color::BlendMode;
use crate::rt_core::raster::Surface;

/// A curve from 0..1 to 0..1 as points in ascending order of x. Empty means linear.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Contour(pub Vec<(f32, f32)>);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    pub pos: f32,
    pub color: [u8; 3],
    pub opacity: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GradientStyle {
    #[default]
    Linear,
    Radial,
    Angle,
    Reflected,
    Diamond,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientFill {
    pub stops: Vec<GradientStop>,
    pub style: GradientStyle,
    pub angle_deg: f32,
    pub scale: f32,
    pub reverse: bool,
    pub align_with_layer: bool,
    pub dither: bool,
    /// 0: straight lines between the stops. 1: the curve of Photoshop, which has no corners at the stops.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub smoothness: f32,
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

/// A tiled image. The pixels are not part of the JSON form. The project file and the PSD
/// writer keep them in separate blocks with the pattern name.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct PatternFill {
    pub name: String,
    #[serde(skip)]
    pub tile: Option<Arc<Surface>>,
    pub scale: f32,
    pub offset: (f32, f32),
    pub link_with_layer: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum EffectFill {
    Color([u8; 3]),
    Gradient(GradientFill),
    Pattern(PatternFill),
}

/// A drop shadow or an inner shadow.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shadow {
    pub enabled: bool,
    #[serde(with = "crate::studio5::blend::json")]
    pub blend: BlendMode,
    pub color: [u8; 3],
    pub opacity: f32,
    pub angle_deg: f32,
    pub use_global_light: bool,
    pub distance: f32,
    /// Spread of a drop shadow, choke of an inner shadow.
    pub spread: f32,
    pub size: f32,
    pub contour: Contour,
    pub noise: f32,
    /// Drop shadow only: the layer hides the shadow below its transparent fill.
    pub knocks_out: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GlowSource {
    #[default]
    Edge,
    Center,
}

/// An outer glow or an inner glow. `source` applies to an inner glow.
#[derive(Clone, Serialize, Deserialize)]
pub struct Glow {
    pub enabled: bool,
    #[serde(with = "crate::studio5::blend::json")]
    pub blend: BlendMode,
    pub opacity: f32,
    pub fill: EffectFill,
    pub noise: f32,
    /// True for the "Precise" technique, false for "Softer".
    pub precise: bool,
    pub spread: f32,
    pub size: f32,
    pub contour: Contour,
    pub range: f32,
    pub jitter: f32,
    pub source: GlowSource,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BevelStyle {
    OuterBevel,
    #[default]
    InnerBevel,
    Emboss,
    PillowEmboss,
    StrokeEmboss,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BevelTechnique {
    #[default]
    Smooth,
    ChiselHard,
    ChiselSoft,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bevel {
    pub enabled: bool,
    pub style: BevelStyle,
    pub technique: BevelTechnique,
    /// Depth as a factor: 1.0 is 100 %.
    pub depth: f32,
    pub up: bool,
    pub size: f32,
    pub soften: f32,
    pub angle_deg: f32,
    pub altitude_deg: f32,
    pub use_global_light: bool,
    pub gloss: Contour,
    #[serde(with = "crate::studio5::blend::json")]
    pub highlight_blend: BlendMode,
    pub highlight_color: [u8; 3],
    pub highlight_opacity: f32,
    #[serde(with = "crate::studio5::blend::json")]
    pub shadow_blend: BlendMode,
    pub shadow_color: [u8; 3],
    pub shadow_opacity: f32,
    pub contour: Contour,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Satin {
    pub enabled: bool,
    #[serde(with = "crate::studio5::blend::json")]
    pub blend: BlendMode,
    pub color: [u8; 3],
    pub opacity: f32,
    pub angle_deg: f32,
    pub distance: f32,
    pub size: f32,
    pub contour: Contour,
    pub invert: bool,
}

/// A color, gradient or pattern overlay.
#[derive(Clone, Serialize, Deserialize)]
pub struct Overlay {
    pub enabled: bool,
    #[serde(with = "crate::studio5::blend::json")]
    pub blend: BlendMode,
    pub opacity: f32,
    pub fill: EffectFill,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StrokePosition {
    #[default]
    Outside,
    Inside,
    Center,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Stroke {
    pub enabled: bool,
    pub size: f32,
    pub position: StrokePosition,
    #[serde(with = "crate::studio5::blend::json")]
    pub blend: BlendMode,
    pub opacity: f32,
    pub fill: EffectFill,
}

/// "Blend If" ranges for one channel: black start, black end, white start, white end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlendRange {
    pub this_layer: [u8; 4],
    pub underlying: [u8; 4],
}

impl Default for BlendRange {
    fn default() -> Self {
        Self { this_layer: [0, 0, 255, 255], underlying: [0, 0, 255, 255] }
    }
}

/// All effects of one layer. Each list is in draw order from bottom to top.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LayerStyle {
    /// False hides all effects of the layer.
    pub enabled: bool,
    pub drop_shadows: Vec<Shadow>,
    pub inner_shadows: Vec<Shadow>,
    pub outer_glow: Option<Glow>,
    pub inner_glow: Option<Glow>,
    pub bevel: Option<Bevel>,
    pub satin: Option<Satin>,
    /// Color, gradient and pattern overlays.
    pub overlays: Vec<Overlay>,
    pub strokes: Vec<Stroke>,
    /// Gray, red, green, blue.
    pub blend_if: [BlendRange; 4],
}
