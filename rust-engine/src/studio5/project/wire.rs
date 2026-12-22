//! Comparable copies of the session state outside the pixel buffers, and their JSON form.
//!
//! Many engine types have no equality and no serde support, and other modules own them. The
//! mirror types in this file add both. The undo history uses the equality, and the project file
//! uses the JSON form, so both see the same state. The conversions destructure the engine type
//! completely: when someone adds a field there, this file does not compile until it has the
//! field too.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::color_modes::{DataSet, SmartFilterEntry, TemplateVar};
use crate::pro_tools::{BezierNode, TransformParams, VectorPath};
use crate::rt_core::color::{BitDepth, ColorMode, Rgba8};
use crate::rt_core::doc::{AdjustmentParams, FillSpec, Guide, LayerEffects, LayerFlags, ShapeKind, ShapeStyle};
use crate::session::StudioSession;
use crate::studio_pro3::{ColorProfile, ExtendedLayerStyle, WebSlice};
use crate::studio_pro4::{MeshKind, Scene3DState, TimelineFrame};
use crate::text_engine::{TextAlign, TypeFont, TypeLayerSpec};

/// A number that compares by its bits, so a NaN is equal to itself. JSON has no NaN and no
/// infinity: the file stores `null`, and the reader returns 0.
#[derive(Clone, Copy, Debug, Default)]
pub struct Real(pub f32);

impl PartialEq for Real {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Serialize for Real {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        // The conversion to f64 is exact. So the reader gets the same f32 also when the last
        // digit of the decimal text is rounded.
        if self.0.is_finite() { s.serialize_f64(self.0 as f64) } else { s.serialize_none() }
    }
}

impl<'de> Deserialize<'de> for Real {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Option::<f64>::deserialize(d)?.unwrap_or(0.0) as f32;
        Ok(Real(if v.is_finite() { v } else { 0.0 }))
    }
}

/// The conversion between a field of an engine type and the same field of its mirror type.
trait Wire<T>: Sized {
    fn pack(v: &T) -> Self;
    fn unpack(&self) -> T;
}

macro_rules! same_type {
    ($($t:ty),+) => {
        $(impl Wire<$t> for $t {
            fn pack(v: &$t) -> Self {
                v.clone()
            }
            fn unpack(&self) -> $t {
                self.clone()
            }
        })+
    };
}

same_type!(bool, u8, u32, i32, String, TypeFont, TextAlign, MeshKind);

impl Wire<f32> for Real {
    fn pack(v: &f32) -> Self {
        Real(*v)
    }
    fn unpack(&self) -> f32 {
        self.0
    }
}

impl Wire<Rgba8> for [u8; 4] {
    fn pack(v: &Rgba8) -> Self {
        [v.r, v.g, v.b, v.a]
    }
    fn unpack(&self) -> Rgba8 {
        Rgba8::new(self[0], self[1], self[2], self[3])
    }
}

impl<T, W: Wire<T>> Wire<Vec<T>> for Vec<W> {
    fn pack(v: &Vec<T>) -> Self {
        v.iter().map(W::pack).collect()
    }
    fn unpack(&self) -> Vec<T> {
        self.iter().map(W::unpack).collect()
    }
}

macro_rules! mirror {
    ($(#[$doc:meta])* $name:ident of $real:ident { $($(#[$attr:meta])* $field:ident: $ty:ty),+ $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub struct $name {
            $($(#[$attr])* pub $field: $ty),+
        }

        impl Wire<$real> for $name {
            fn pack(v: &$real) -> Self {
                let $real { $($field),+ } = v;
                Self { $($field: Wire::pack($field)),+ }
            }
            fn unpack(&self) -> $real {
                $real { $($field: self.$field.unpack()),+ }
            }
        }
    };
}

mirror!(
    /// The text and the format of a type layer.
    TypeSpec of TypeLayerSpec {
        text: String,
        #[serde(with = "FontDef")]
        font: TypeFont,
        size_px: Real,
        color: [u8; 4],
        x: i32,
        y: i32,
        line_height: Real,
        tracking: Real,
        #[serde(with = "AlignDef")]
        align: TextAlign,
    }
);

mirror!(
    /// The layer effects outside the base format.
    Style of ExtendedLayerStyle {
        inner_shadow_on: bool,
        inner_shadow_color: [u8; 4],
        inner_shadow_opacity: u8,
        inner_glow_on: bool,
        inner_glow_color: [u8; 4],
        inner_glow_opacity: u8,
        satin_on: bool,
        satin_opacity: u8,
        gradient_overlay_on: bool,
        grad_start: [u8; 4],
        grad_end: [u8; 4],
        grad_opacity: u8,
        pattern_overlay_on: bool,
        pat_opacity: u8,
        bevel_on: bool,
        bevel_depth: u8,
        blend_if_this_lo: u8,
        blend_if_this_hi: u8,
        blend_if_under_lo: u8,
        blend_if_under_hi: u8,
    }
);

mirror!(Slice of WebSlice { name: String, x: u32, y: u32, w: u32, h: u32 });
mirror!(Node of BezierNode { x: Real, y: Real, in_dx: Real, in_dy: Real, out_dx: Real, out_dy: Real });
mirror!(Path of VectorPath { name: String, nodes: Vec<Node>, closed: bool });
mirror!(
    Transform of TransformParams {
        tx: Real,
        ty: Real,
        scale_x: Real,
        scale_y: Real,
        rotate_deg: Real,
        skew_x_deg: Real,
        flip_h: bool,
        flip_v: bool,
    }
);
mirror!(Frame of TimelineFrame { name: String, duration_ms: u32, layer_vis: Vec<bool>, offset_y: i32, opacity_pct: u8 });
mirror!(
    Scene of Scene3DState {
        #[serde(with = "MeshDef")]
        mesh: MeshKind,
        yaw_deg: Real,
        pitch_deg: Real,
        zoom: Real,
        light_az_deg: Real,
        specular: Real,
        wireframe: bool,
    }
);

/// A Smart Object without its source pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartObject {
    pub transform: Transform,
    pub filters: Vec<SmartFilterEntry>,
}

/// An alpha channel without its mask.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub name: String,
    pub visible: bool,
    pub tint: [u8; 4],
}

/// All document state in the session that is not a pixel buffer and not part of `Document`.
/// Pixel buffers of the same objects are in [`super::snapshot::Snapshot`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Sidecars {
    #[serde(with = "ColorModeDef")]
    pub color_mode: ColorMode,
    #[serde(with = "BitDepthDef")]
    pub bit_depth: BitDepth,
    pub palette: Vec<[u8; 4]>,
    pub type_layers: BTreeMap<u32, TypeSpec>,
    pub styles: BTreeMap<u32, Style>,
    pub smart_objects: BTreeMap<u32, SmartObject>,
    pub paths: Vec<Path>,
    pub channels: Vec<Channel>,
    pub slices: Vec<Slice>,
    pub variables: Vec<TemplateVar>,
    pub data_sets: Vec<DataSet>,
    pub frames: Vec<Frame>,
    pub loop_forever: bool,
    pub scene: Scene,
}

impl Default for Sidecars {
    fn default() -> Self {
        Self {
            color_mode: ColorMode::Rgb,
            bit_depth: BitDepth::U8,
            palette: Vec::new(),
            type_layers: BTreeMap::new(),
            styles: BTreeMap::new(),
            smart_objects: BTreeMap::new(),
            paths: Vec::new(),
            channels: Vec::new(),
            slices: Vec::new(),
            variables: Vec::new(),
            data_sets: Vec::new(),
            frames: Vec::new(),
            loop_forever: true,
            scene: Scene::pack(&Scene3DState::default()),
        }
    }
}

impl Sidecars {
    pub fn capture(s: &StudioSession) -> Self {
        Self {
            color_mode: s.color_mode,
            bit_depth: s.bit_depth,
            palette: Wire::pack(&s.indexed_palette),
            type_layers: s.type_specs.iter().map(|(&id, v)| (id, Wire::pack(v))).collect(),
            styles: s.ext_styles.iter().map(|(&id, v)| (id, Wire::pack(v))).collect(),
            smart_objects: s
                .smart_objects
                .iter()
                .map(|(&id, v)| (id, SmartObject { transform: Wire::pack(&v.transform), filters: v.filters.clone() }))
                .collect(),
            paths: Wire::pack(&s.paths),
            channels: s.alpha_channels.iter().map(|c| Channel { name: c.name.clone(), visible: c.visible, tint: Wire::pack(&c.tint) }).collect(),
            slices: Wire::pack(&s.web_slices),
            variables: s.variables.clone(),
            data_sets: s.data_sets.clone(),
            frames: Wire::pack(&s.timeline.frames),
            loop_forever: s.timeline.loop_forever,
            scene: Wire::pack(&s.scene_3d),
        }
    }

    /// Writes the values to the session. The caller restores the pixel buffers of the Smart
    /// Objects and of the alpha channels.
    pub fn apply(&self, s: &mut StudioSession) {
        s.color_mode = self.color_mode;
        s.bit_depth = self.bit_depth;
        s.indexed_palette = self.palette.unpack();
        s.type_specs = self.type_layers.iter().map(|(&id, v)| (id, v.unpack())).collect();
        s.ext_styles = self.styles.iter().map(|(&id, v)| (id, v.unpack())).collect();
        s.paths = self.paths.unpack();
        s.web_slices = self.slices.unpack();
        s.variables = self.variables.clone();
        s.data_sets = self.data_sets.clone();
        s.timeline.frames = self.frames.unpack();
        s.timeline.loop_forever = self.loop_forever;
        s.scene_3d = self.scene.unpack();
    }
}

impl SmartObject {
    pub fn transform(&self) -> TransformParams {
        self.transform.unpack()
    }
}

impl Channel {
    pub fn tint(&self) -> Rgba8 {
        self.tint.unpack()
    }
}

/// The current positions in the lists of the document. Undo restores them, but a change of a
/// position alone is not a change of the document and makes no history step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Cursor {
    pub layer: usize,
    pub path: usize,
    pub data_set: usize,
    pub frame: usize,
}

impl Cursor {
    pub fn capture(s: &StudioSession) -> Self {
        Self { layer: s.doc.active_layer, path: s.active_path_idx, data_set: s.active_data_set, frame: s.timeline.active_frame }
    }

    pub fn apply(self, s: &mut StudioSession) {
        s.doc.active_layer = self.layer;
        s.active_path_idx = self.path;
        s.active_data_set = self.data_set;
        s.timeline.active_frame = self.frame;
    }
}

/// Settings that change only the view of the document. Undo does not change them. The project
/// file keeps them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub channel_vis: [bool; 4],
    pub solo_channel: Option<usize>,
    pub exposure: Real,
    pub aces: bool,
    #[serde(with = "ProfileDef")]
    pub proof_profile: ColorProfile,
    pub gamut_warning: bool,
}

impl View {
    pub fn capture(s: &StudioSession) -> Self {
        Self {
            channel_vis: s.channel_vis,
            solo_channel: s.solo_channel,
            exposure: Real(s.hdr_ev_stops),
            aces: s.hdr_aces,
            proof_profile: s.proof_profile,
            gamut_warning: s.gamut_warning,
        }
    }

    pub fn apply(self, s: &mut StudioSession) {
        s.channel_vis = self.channel_vis;
        s.solo_channel = self.solo_channel.filter(|c| *c < 4);
        s.hdr_ev_stops = self.exposure.0;
        s.hdr_aces = self.aces;
        s.proof_profile = self.proof_profile;
        s.gamut_warning = self.gamut_warning;
    }
}

/// The parts of `Document` that the base project format does not store.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentInfo {
    #[serde(with = "ColorModeDef")]
    pub mode: ColorMode,
    #[serde(with = "BitDepthDef")]
    pub depth: BitDepth,
    pub next_layer_id: u32,
    pub has_selection: bool,
    #[serde(with = "guides")]
    pub guides: Vec<Guide>,
    /// One entry for each layer, in the order of the base data.
    pub layers: Vec<LayerInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LayerInfo {
    pub id: u32,
    pub parent_id: u32,
    #[serde(with = "FlagsDef")]
    pub flags: LayerFlags,
    #[serde(with = "EffectsDef")]
    pub effects: LayerEffects,
    #[serde(with = "AdjustmentDef")]
    pub adjustment: AdjustmentParams,
    #[serde(with = "FillDef")]
    pub fill: FillSpec,
    #[serde(with = "ShapeDef")]
    pub shape: ShapeStyle,
}

/// A color as `[r, g, b, a]`.
mod rgba {
    use super::*;

    pub fn serialize<S: Serializer>(c: &Rgba8, s: S) -> Result<S::Ok, S::Error> {
        [c.r, c.g, c.b, c.a].serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Rgba8, D::Error> {
        let [r, g, b, a] = <[u8; 4]>::deserialize(d)?;
        Ok(Rgba8::new(r, g, b, a))
    }
}

/// Guides as a list of `[is_horizontal, position]`.
mod guides {
    use super::*;

    pub fn serialize<S: Serializer>(v: &[Guide], s: S) -> Result<S::Ok, S::Error> {
        v.iter().map(|&Guide { horizontal, pos_px }| (horizontal, pos_px)).collect::<Vec<_>>().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Guide>, D::Error> {
        let v = Vec::<(bool, i32)>::deserialize(d)?;
        Ok(v.into_iter().map(|(horizontal, pos_px)| Guide { horizontal, pos_px }).collect())
    }
}

// The types below repeat the definitions of the engine types for serde. The compiler checks
// that they agree.

#[derive(Serialize, Deserialize)]
#[serde(remote = "ColorMode", rename_all = "camelCase")]
enum ColorModeDef {
    Rgb,
    Gray,
    Cmyk,
    Lab,
    Indexed,
    Bitmap,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "BitDepth", rename_all = "camelCase")]
enum BitDepthDef {
    U8,
    U16,
    F16,
    F32,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "ColorProfile", rename_all = "camelCase")]
enum ProfileDef {
    Srgb,
    DisplayP3,
    AdobeRgb,
    ProPhotoRgb,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "TypeFont", rename_all = "camelCase")]
enum FontDef {
    InterRegular,
    InterMedium,
    InterSemiBold,
    JetBrainsMono,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "TextAlign", rename_all = "camelCase")]
enum AlignDef {
    Left,
    Center,
    Right,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "MeshKind", rename_all = "camelCase")]
enum MeshDef {
    Sphere,
    Cube,
    Torus,
    Cylinder,
    Plane,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "LayerFlags", rename_all = "camelCase")]
struct FlagsDef {
    visible: bool,
    locked_pixels: bool,
    locked_position: bool,
    locked_all: bool,
    alpha_lock: bool,
    clipped: bool,
    mask_enabled: bool,
    color_label: u8,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "LayerEffects", rename_all = "camelCase")]
struct EffectsDef {
    effects_enabled: bool,
    drop_shadow_on: bool,
    #[serde(with = "rgba")]
    drop_shadow_color: Rgba8,
    drop_shadow_opacity: u8,
    drop_shadow_dx: i16,
    drop_shadow_dy: i16,
    drop_shadow_blur: u8,
    outer_glow_on: bool,
    #[serde(with = "rgba")]
    outer_glow_color: Rgba8,
    outer_glow_opacity: u8,
    outer_glow_radius: u8,
    stroke_on: bool,
    #[serde(with = "rgba")]
    stroke_color: Rgba8,
    stroke_width: u8,
    color_overlay_on: bool,
    #[serde(with = "rgba")]
    color_overlay_color: Rgba8,
    color_overlay_opacity: u8,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "AdjustmentParams", rename_all = "camelCase")]
enum AdjustmentDef {
    BrightnessContrast {
        brightness: i32,
        contrast: i32,
    },
    Levels {
        in_black: u8,
        in_white: u8,
        gamma_x100: u16,
        out_black: u8,
        out_white: u8,
    },
    Curves {
        shadows: i16,
        midtones: i16,
        highlights: i16,
        black_pt: u8,
        white_pt: u8,
    },
    Exposure {
        exposure_x100: i32,
        offset_x1000: i32,
        gamma_x100: u16,
    },
    Vibrance {
        vibrance: i32,
        saturation: i32,
    },
    HueSaturation {
        hue: i32,
        saturation: i32,
        lightness: i32,
        colorize: bool,
    },
    ColorBalance {
        shadows_r: i16,
        shadows_g: i16,
        shadows_b: i16,
        mid_r: i16,
        mid_g: i16,
        mid_b: i16,
        hi_r: i16,
        hi_g: i16,
        hi_b: i16,
    },
    BlackWhite {
        reds: i16,
        yellows: i16,
        greens: i16,
        cyans: i16,
        blues: i16,
        magentas: i16,
    },
    PhotoFilter {
        #[serde(with = "rgba")]
        color: Rgba8,
        density: u8,
    },
    ChannelMixer {
        r_pct: i16,
        g_pct: i16,
        b_pct: i16,
        mono: bool,
    },
    Invert,
    Posterize {
        levels: u8,
    },
    Threshold {
        level: u8,
    },
    GradientMap {
        #[serde(with = "rgba")]
        dark: Rgba8,
        #[serde(with = "rgba")]
        light: Rgba8,
    },
    SelectiveColor {
        cyan: i16,
        magenta: i16,
        yellow: i16,
        black: i16,
    },
    ColorLookup {
        warmth: i16,
        contrast: i16,
        fade: u8,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "FillSpec", rename_all = "camelCase")]
enum FillDef {
    Solid {
        #[serde(with = "rgba")]
        color: Rgba8,
    },
    LinearGradient {
        #[serde(with = "rgba")]
        start: Rgba8,
        #[serde(with = "rgba")]
        end: Rgba8,
        angle_deg: i32,
    },
    RadialGradient {
        #[serde(with = "rgba")]
        inner: Rgba8,
        #[serde(with = "rgba")]
        outer: Rgba8,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "ShapeKind", rename_all = "camelCase")]
enum ShapeKindDef {
    Rect,
    RoundedRect,
    Ellipse,
    Triangle,
    Polygon,
    Star,
    Line,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "ShapeStyle", rename_all = "camelCase")]
struct ShapeDef {
    #[serde(with = "ShapeKindDef")]
    kind: ShapeKind,
    #[serde(with = "rgba")]
    fill: Rgba8,
    #[serde(with = "rgba")]
    stroke: Rgba8,
    stroke_width: u16,
    corner_radius: u16,
    sides: u8,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_survive_json_exactly() {
        let mut bits = 1u32;
        for _ in 0..200_000 {
            bits = bits.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let v = f32::from_bits(bits);
            let text = serde_json::to_string(&Real(v)).unwrap();
            let back: Real = serde_json::from_str(&text).unwrap();
            if v.is_finite() {
                assert_eq!(back.0.to_bits(), v.to_bits(), "{text}");
            } else {
                assert_eq!((text.as_str(), back.0), ("null", 0.0));
            }
        }
        assert_eq!(Real(f32::NAN), Real(f32::NAN));
        assert_ne!(Real(0.0), Real(-0.0));
        assert_eq!(serde_json::from_str::<Real>("1e300").unwrap().0, 0.0, "a number outside the range of f32");
    }

    #[test]
    fn all_sidecars_survive_json_and_the_session() {
        let mut s = StudioSession::new_showcase_doc();
        s.ext_styles.insert(3, ExtendedLayerStyle { bevel_on: true, grad_start: Rgba8::new(1, 2, 3, 4), ..Default::default() });
        s.scene_3d.mesh = MeshKind::Torus;
        s.timeline.loop_forever = false;
        s.indexed_palette = vec![Rgba8::new(9, 8, 7, 6)];
        let a = Sidecars::capture(&s);
        let text = serde_json::to_string(&a).unwrap();
        let b: Sidecars = serde_json::from_str(&text).unwrap();
        assert_eq!(a, b);
        let mut other = StudioSession::new_blank("x", 4, 4, Rgba8::transparent());
        b.apply(&mut other);
        let mut c = Sidecars::capture(&other);
        c.smart_objects = a.smart_objects.clone();
        c.channels = a.channels.clone();
        assert_eq!(a, c);
        // An older or a newer file can have fewer or more keys.
        let partial: Sidecars = serde_json::from_str(r#"{"colorMode": "lab", "futureKey": [1, 2]}"#).unwrap();
        assert_eq!(partial.color_mode, ColorMode::Lab);
        assert!(partial.loop_forever);
    }
}
