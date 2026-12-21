//! Settings of a layer that the style does not contain: blending options, mask options, the
//! texture of the bevel, and the light of the document.

use serde::{Deserialize, Serialize};

use super::style::PatternFill;

/// How far a layer cuts a hole into the layers below it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Knockout {
    #[default]
    None,
    /// To the bottom of the group, or to the base of the clipping group.
    Shallow,
    /// To the Background layer, or to transparency if the document has no Background layer.
    Deep,
}

/// The pattern that changes the height of a bevel.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BevelTexture {
    pub enabled: bool,
    pub pattern: PatternFill,
    /// 1.0 is 100 %. A negative value turns the relief around.
    pub depth: f32,
    pub invert: bool,
}

impl Default for BevelTexture {
    fn default() -> Self {
        let pattern = PatternFill { scale: 1.0, link_with_layer: true, ..PatternFill::default() };
        Self { enabled: true, pattern, depth: 1.0, invert: false }
    }
}

/// Blending options of one layer, in addition to blend mode, opacity, fill opacity and the
/// style.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BlendOptions {
    pub knockout: Knockout,
    /// The channels that the layer changes: red, green, blue.
    pub channels: [bool; 3],
    /// The blend mode of the base applies to the complete clipping group.
    pub blend_clipped_as_group: bool,
    /// The blend mode and the fill opacity of the layer also apply to the inner glow, the
    /// satin and the overlays.
    pub blend_interior_as_group: bool,
    /// The transparency of the layer limits the effects and the knockout.
    pub transparency_shapes_layer: bool,
    pub layer_mask_hides_effects: bool,
    pub vector_mask_hides_effects: bool,
    /// The stroke blends with the layer. If this is false, the stroke replaces the layer
    /// pixels below it.
    pub stroke_overprint: bool,
    pub texture: Option<BevelTexture>,
}

impl Default for BlendOptions {
    fn default() -> Self {
        Self {
            knockout: Knockout::None,
            channels: [true; 3],
            blend_clipped_as_group: true,
            blend_interior_as_group: false,
            transparency_shapes_layer: true,
            layer_mask_hides_effects: false,
            vector_mask_hides_effects: false,
            stroke_overprint: false,
            texture: None,
        }
    }
}

impl BlendOptions {
    /// True if no option differs from the default. Such an entry is not necessary.
    pub fn is_default(&self) -> bool {
        let d = Self::default();
        self.texture.is_none()
            && self.knockout == d.knockout
            && self.channels == d.channels
            && self.blend_clipped_as_group == d.blend_clipped_as_group
            && self.blend_interior_as_group == d.blend_interior_as_group
            && self.transparency_shapes_layer == d.transparency_shapes_layer
            && self.layer_mask_hides_effects == d.layer_mask_hides_effects
            && self.vector_mask_hides_effects == d.vector_mask_hides_effects
            && self.stroke_overprint == d.stroke_overprint
    }
}

/// Settings of the layer mask and the vector mask of one layer.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaskOptions {
    /// 1.0 is the full effect of the mask. 0.0 turns the mask off.
    pub density: f32,
    /// The soft edge in pixels.
    pub feather: f32,
    /// The mask moves together with the layer.
    pub linked: bool,
    pub vector_density: f32,
    pub vector_feather: f32,
    pub vector_linked: bool,
    /// False turns the vector mask off without removing it.
    pub vector_enabled: bool,
}

impl Default for MaskOptions {
    fn default() -> Self {
        Self {
            density: 1.0,
            feather: 0.0,
            linked: true,
            vector_density: 1.0,
            vector_feather: 0.0,
            vector_linked: true,
            vector_enabled: true,
        }
    }
}

/// The light for all effects with the "Use Global Light" option.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalLight {
    /// Degrees, counterclockwise from the positive x axis.
    pub angle_deg: f32,
    /// Degrees above the plane of the document.
    pub altitude_deg: f32,
}

impl Default for GlobalLight {
    fn default() -> Self {
        Self { angle_deg: 120.0, altitude_deg: 30.0 }
    }
}
