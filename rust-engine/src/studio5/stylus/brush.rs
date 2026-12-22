//! The settings of a brush, their limits and their JSON form.
//!
//! Percent values use the range of the user interface, usually 0 to 100. An angle is in
//! degrees, counterclockwise on the screen. Each section of settings has `enabled`. A section
//! that a JSON object names is on, unless it has `"enabled": false`.

use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value, json};

use super::tip::{Pattern, TipImage};
use crate::rt_core::color::BlendMode;
use crate::studio5::blend;

pub const MAX_SIZE: f32 = 5000.0;

/// The input that changes a value during a stroke.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Control {
    #[default]
    Off,
    /// The value decreases for `fadeSteps` steps of the spacing.
    Fade,
    PenPressure,
    PenTilt,
    StylusWheel,
    /// The rotation of the pen around its axis.
    Rotation,
    /// The direction at the start of the stroke. Only for the angle.
    InitialDirection,
    /// The direction of the stroke. Only for the angle.
    Direction,
    /// The rotation of the pen at the start of the stroke. Only for the angle.
    InitialRotation,
}

/// A value that the pen changes, with a random part.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Dynamic {
    pub control: Control,
    pub fade_steps: u32,
    /// The random part, 0 to 100 percent.
    pub jitter: f32,
    /// The smallest result, 0 to 100 percent.
    pub minimum: f32,
}

impl Default for Dynamic {
    fn default() -> Self {
        Self { control: Control::Off, fade_steps: 25, jitter: 0.0, minimum: 0.0 }
    }
}

impl Dynamic {
    pub fn pen(minimum: f32) -> Self {
        Self { control: Control::PenPressure, minimum, ..Self::default() }
    }

    pub fn random(jitter: f32) -> Self {
        Self { jitter, ..Self::default() }
    }

    pub fn is_active(&self) -> bool {
        self.control != Control::Off || self.jitter > 0.0
    }
}

/// How the paint changes the pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintMode {
    Blend(BlendMode),
    /// Paint only where the layer is transparent.
    Behind,
    /// Make the pixels transparent.
    Clear,
}

impl Default for PaintMode {
    fn default() -> Self {
        PaintMode::Blend(BlendMode::Normal)
    }
}

impl PaintMode {
    pub fn name(self) -> &'static str {
        match self {
            PaintMode::Blend(m) => blend::name(m),
            PaintMode::Behind => "behind",
            PaintMode::Clear => "clear",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "behind" => Some(PaintMode::Behind),
            "clear" => Some(PaintMode::Clear),
            // Pass through is a mode of groups.
            _ => blend::from_name(s).filter(|m| *m != BlendMode::PassThrough).map(PaintMode::Blend),
        }
    }
}

impl Serialize for PaintMode {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for PaintMode {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        PaintMode::from_name(&s).ok_or_else(|| serde::de::Error::custom(format!("unknown paint mode `{s}`")))
    }
}

/// How a texture or a second tip changes the coverage of the first tip.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextureMode {
    #[default]
    Multiply,
    Subtract,
    Darken,
    Overlay,
    ColorDodge,
    ColorBurn,
    LinearBurn,
    HardMix,
    LinearHeight,
    Height,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BristleShape {
    RoundPoint,
    #[default]
    RoundBlunt,
    RoundCurve,
    RoundAngle,
    RoundFan,
    FlatPoint,
    FlatBlunt,
    FlatCurve,
    FlatAngle,
    FlatFan,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ErodibleShape {
    #[default]
    Point,
    Flat,
    Round,
    Square,
    Triangle,
}

/// The rule that selects one image of a tip with several images.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TipSelect {
    #[default]
    Random,
    Incremental,
    /// The direction of the stroke.
    Angular,
    Velocity,
    Pressure,
    TiltX,
    TiltY,
}

/// One dimension of a tip with several images. The first dimension changes slowest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TipRank {
    pub count: u32,
    pub select: TipSelect,
}

/// A bitmap tip. The size of the brush is the length of the longer side of the image.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SampledTip {
    #[serde(with = "arc_images")]
    pub images: Vec<Arc<TipImage>>,
    /// Empty for a random image.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ranks: Vec<TipRank>,
}

/// A brush with separate bristles that bend and leave separate lines.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct BristleTip {
    pub shape: BristleShape,
    /// Density, 1 to 100 percent.
    pub bristles: f32,
    /// Length of the bristles, 25 to 500 percent of the size.
    pub length: f32,
    /// Width of one bristle, 1 to 200 percent.
    pub thickness: f32,
    /// Resistance against bending, 1 to 100 percent.
    pub stiffness: f32,
}

impl Default for BristleTip {
    fn default() -> Self {
        Self { shape: BristleShape::RoundBlunt, bristles: 40.0, length: 100.0, thickness: 40.0, stiffness: 50.0 }
    }
}

/// A solid tip, such as a pencil or a chalk, that becomes blunt during use.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ErodibleTip {
    pub shape: ErodibleShape,
    /// Speed of the wear, 0 to 100 percent. 0 does not change the tip.
    pub softness: f32,
}

impl Default for ErodibleTip {
    fn default() -> Self {
        Self { shape: ErodibleShape::Point, softness: 30.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum Tip {
    Round {
        /// 100 is a sharp edge. At 0 the paint decreases from the centre.
        #[serde(default = "full")]
        hardness: f32,
    },
    Sampled(SampledTip),
    Bristle(BristleTip),
    Erodible(ErodibleTip),
}

fn full() -> f32 {
    100.0
}

impl Default for Tip {
    fn default() -> Self {
        Tip::Round { hardness: 100.0 }
    }
}

impl Tip {
    pub fn kind(&self) -> &'static str {
        match self {
            Tip::Round { .. } => "round",
            Tip::Sampled(_) => "sampled",
            Tip::Bristle(_) => "bristle",
            Tip::Erodible(_) => "erodible",
        }
    }

    /// Changes the values in `patch`. A different `type` starts from the defaults of that type.
    fn patched(&self, patch: &Value) -> Result<Tip, String> {
        let o = patch.as_object().ok_or("`tip` must be an object with `type`")?;
        let kind = match o.get("type") {
            None => self.kind(),
            Some(v) => v.as_str().ok_or("`tip.type` must be a string")?,
        };
        let same = kind == self.kind();
        if let (true, Tip::Sampled(s), false) = (same, self, o.contains_key("images")) {
            // Do not encode the images only to decode them again.
            let ranks = match o.get("ranks") {
                None => s.ranks.clone(),
                Some(v) => serde_json::from_value(v.clone()).map_err(|e| format!("`tip.ranks`: {e}"))?,
            };
            if let Some(k) = o.keys().find(|k| *k != "type" && *k != "ranks") {
                return Err(format!("`tip`: unknown field `{k}`"));
            }
            return Ok(Tip::Sampled(SampledTip { images: s.images.clone(), ranks }));
        }
        let mut v =
            if same && !matches!(self, Tip::Sampled(_)) { serde_json::to_value(self).map_err(|e| e.to_string())? } else { json!({"type": kind}) };
        merge(&mut v, patch);
        serde_json::from_value(v).map_err(|e| format!("`tip`: {e}"))
    }

    fn validate(&self, at: &str) -> Result<(), String> {
        match self {
            Tip::Round { hardness } => range(*hardness, 0.0, 100.0, at, "hardness"),
            Tip::Sampled(s) => {
                if s.images.is_empty() || s.images.len() > 4096 {
                    return Err(format!("`{at}.images` must have 1 to 4096 images"));
                }
                if s.ranks.len() > 4 || s.ranks.iter().any(|r| r.count == 0 || r.count > 4096) {
                    return Err(format!("`{at}.ranks` must have at most 4 items with a count from 1 to 4096"));
                }
                Ok(())
            }
            Tip::Bristle(b) => {
                range(b.bristles, 1.0, 100.0, at, "bristles")?;
                range(b.length, 25.0, 500.0, at, "length")?;
                range(b.thickness, 1.0, 200.0, at, "thickness")?;
                range(b.stiffness, 1.0, 100.0, at, "stiffness")
            }
            Tip::Erodible(e) => range(e.softness, 0.0, 100.0, at, "softness"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ShapeDynamics {
    pub enabled: bool,
    pub size: Dynamic,
    /// Change of the tip height with the pen tilt when the pen tilt controls the size, 0 to 200 percent.
    pub tilt_scale: f32,
    pub angle: Dynamic,
    pub roundness: Dynamic,
    pub flip_x_jitter: bool,
    pub flip_y_jitter: bool,
    /// Show the tip as the projection of a flat nib that has the tilt and the rotation of the pen.
    pub projection: bool,
}

impl Default for ShapeDynamics {
    fn default() -> Self {
        Self {
            enabled: false,
            size: Dynamic::default(),
            tilt_scale: 100.0,
            angle: Dynamic::default(),
            roundness: Dynamic { minimum: 25.0, ..Dynamic::default() },
            flip_x_jitter: false,
            flip_y_jitter: false,
            projection: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Scatter {
    pub enabled: bool,
    /// Largest distance from the line of the stroke, 0 to 1000 percent of the size.
    pub amount: f32,
    pub control: Control,
    pub fade_steps: u32,
    /// Scatter also along the stroke.
    pub both_axes: bool,
    /// Dabs at each step, 1 to 16.
    pub count: u32,
    pub count_dynamics: Dynamic,
}

impl Default for Scatter {
    fn default() -> Self {
        Self { enabled: false, amount: 0.0, control: Control::Off, fade_steps: 25, both_axes: false, count: 1, count_dynamics: Dynamic::default() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Texture {
    pub enabled: bool,
    #[serde(with = "arc_pattern", skip_serializing_if = "Option::is_none")]
    pub pattern: Option<Arc<Pattern>>,
    pub invert: bool,
    /// 1 to 1000 percent.
    pub scale: f32,
    /// -150 to 150.
    pub brightness: f32,
    /// -50 to 100.
    pub contrast: f32,
    /// Apply the texture to each dab instead of the complete stroke.
    pub each_tip: bool,
    pub mode: TextureMode,
    /// 0 to 100 percent.
    pub depth: f32,
    /// Changes the depth of each dab. This needs `eachTip`. The minimum is the minimum depth.
    pub depth_dynamics: Dynamic,
}

impl Default for Texture {
    fn default() -> Self {
        Self {
            enabled: false,
            pattern: None,
            invert: false,
            scale: 100.0,
            brightness: 0.0,
            contrast: 0.0,
            each_tip: false,
            mode: TextureMode::Multiply,
            depth: 100.0,
            depth_dynamics: Dynamic::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct DualBrush {
    pub enabled: bool,
    pub tip: Tip,
    pub mode: TextureMode,
    pub size: f32,
    pub angle: f32,
    pub roundness: f32,
    pub flip_x: bool,
    pub flip_y: bool,
    pub spacing: f32,
    /// Give each dab a random mirror image.
    pub flip: bool,
    pub scatter: f32,
    pub both_axes: bool,
    pub count: u32,
    pub count_dynamics: Dynamic,
}

impl Default for DualBrush {
    fn default() -> Self {
        Self {
            enabled: false,
            tip: Tip::default(),
            mode: TextureMode::Multiply,
            size: 30.0,
            angle: 0.0,
            roundness: 100.0,
            flip_x: false,
            flip_y: false,
            spacing: 25.0,
            flip: false,
            scatter: 0.0,
            both_axes: false,
            count: 1,
            count_dynamics: Dynamic::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ColorDynamics {
    pub enabled: bool,
    /// Change the color for each dab. If not, the color changes once for each stroke.
    pub per_tip: bool,
    /// Mix of the foreground color (100 percent) and the background color (0 percent).
    pub foreground_background: Dynamic,
    /// 0 to 100 percent. 100 percent uses all hues.
    pub hue: f32,
    pub saturation: f32,
    pub brightness: f32,
    /// -100 (gray) to 100 (full saturation).
    pub purity: f32,
}

impl Default for ColorDynamics {
    fn default() -> Self {
        Self { enabled: false, per_tip: true, foreground_background: Dynamic::default(), hue: 0.0, saturation: 0.0, brightness: 0.0, purity: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Transfer {
    pub enabled: bool,
    pub opacity: Dynamic,
    pub flow: Dynamic,
    /// Only for a brush with `mixer`.
    pub wetness: Dynamic,
    /// Only for a brush with `mixer`.
    pub mix: Dynamic,
}

/// The pose of the pen for devices that do not report it. An override also replaces the
/// values of a device that reports them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Pose {
    pub enabled: bool,
    /// -100 to 100 percent of 90 degrees.
    pub tilt_x: f32,
    pub tilt_y: f32,
    /// 0 to 360 degrees.
    pub rotation: f32,
    /// 0 to 100 percent.
    pub pressure: f32,
    pub override_tilt_x: bool,
    pub override_tilt_y: bool,
    pub override_rotation: bool,
    pub override_pressure: bool,
}

impl Default for Pose {
    fn default() -> Self {
        Self {
            enabled: false,
            tilt_x: 0.0,
            tilt_y: 0.0,
            rotation: 0.0,
            pressure: 100.0,
            override_tilt_x: false,
            override_tilt_y: false,
            override_rotation: false,
            override_pressure: false,
        }
    }
}

/// Wet paint that mixes with the colors on the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Mixer {
    pub enabled: bool,
    /// Paint that the brush takes from the canvas, 0 to 100 percent.
    pub wet: f32,
    /// Paint in the brush at the start of the stroke, 1 to 100 percent. A brush with less paint becomes dry earlier.
    pub load: f32,
    /// Part of the canvas paint in the mixture, 0 to 100 percent.
    pub mix: f32,
}

impl Default for Mixer {
    fn default() -> Self {
        Self { enabled: false, wet: 50.0, load: 50.0, mix: 50.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Smoothing {
    /// 0 to 100 percent. 0 paints at the position of the pen.
    pub amount: f32,
    /// The pen pulls the brush with a string. Movement inside the string length does not paint.
    pub pulled_string: bool,
    /// The paint continues to move to the pen when the pen stops.
    pub catch_up: bool,
    /// The end of the stroke goes to the last position of the pen.
    pub catch_up_end: bool,
    /// Use less smoothing at a large zoom, so that the distance on the screen stays the same.
    pub adjust_for_zoom: bool,
}

impl Default for Smoothing {
    fn default() -> Self {
        Self { amount: 0.0, pulled_string: false, catch_up: true, catch_up_end: true, adjust_for_zoom: true }
    }
}

/// A brush preset: the tip and all settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Brush {
    pub name: String,
    pub tip: Tip,
    /// Diameter of the tip in pixels, 0.1 to 5000.
    pub size: f32,
    pub angle: f32,
    /// Height of the tip in percent of the width, 1 to 100.
    pub roundness: f32,
    pub flip_x: bool,
    pub flip_y: bool,
    /// Distance between dabs in percent of the tip length, 1 to 1000.
    pub spacing: f32,
    pub mode: PaintMode,
    /// Largest opacity of one stroke, 0 to 100 percent.
    pub opacity: f32,
    /// Paint of one dab, 0 to 100 percent.
    pub flow: f32,
    pub shape: ShapeDynamics,
    pub scatter: Scatter,
    pub texture: Texture,
    pub dual: DualBrush,
    pub color: ColorDynamics,
    pub transfer: Transfer,
    pub pose: Pose,
    pub mixer: Mixer,
    /// Random grain in the soft parts of the tip.
    pub noise: bool,
    /// More paint at the edges of the stroke, as with watercolor.
    pub wet_edges: bool,
    /// Paint continues to flow while the pen does not move.
    pub build_up: bool,
    /// Keep the texture when the user selects another brush with a texture.
    pub protect_texture: bool,
    pub smoothing: Smoothing,
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            name: String::new(),
            tip: Tip::default(),
            size: 30.0,
            angle: 0.0,
            roundness: 100.0,
            flip_x: false,
            flip_y: false,
            spacing: 25.0,
            mode: PaintMode::default(),
            opacity: 100.0,
            flow: 100.0,
            shape: ShapeDynamics::default(),
            scatter: Scatter::default(),
            texture: Texture::default(),
            dual: DualBrush::default(),
            color: ColorDynamics::default(),
            transfer: Transfer::default(),
            pose: Pose::default(),
            mixer: Mixer::default(),
            noise: false,
            wet_edges: false,
            build_up: false,
            protect_texture: false,
            smoothing: Smoothing::default(),
        }
    }
}

fn range(v: f32, lo: f32, hi: f32, section: &str, field: &str) -> Result<(), String> {
    if v.is_finite() && (lo..=hi).contains(&v) {
        return Ok(());
    }
    let dot = if section.is_empty() { "" } else { "." };
    Err(format!("`{section}{dot}{field}` must be between {lo} and {hi}"))
}

fn dynamic(d: &Dynamic, section: &str, field: &str) -> Result<(), String> {
    let at = format!("{section}.{field}");
    range(d.jitter, 0.0, 100.0, &at, "jitter")?;
    range(d.minimum, 0.0, 100.0, &at, "minimum")?;
    range(d.fade_steps as f32, 1.0, 9999.0, &at, "fadeSteps")
}

/// Sections that have `enabled`.
const SECTIONS: &[&str] = &["shape", "scatter", "texture", "dual", "color", "transfer", "pose", "mixer"];

/// Copies the values of `patch` into `base`. Objects are merged, other values are replaced.
fn merge(base: &mut Value, patch: &Value) {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                match b.get_mut(k) {
                    Some(old) if old.is_object() && v.is_object() => merge(old, v),
                    _ => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, p) => *b = p.clone(),
    }
}

impl Brush {
    /// A round brush.
    pub fn round(size: f32, hardness: f32) -> Self {
        Self { size, tip: Tip::Round { hardness }, ..Self::default() }
    }

    /// Reads a brush. Missing values have their defaults.
    pub fn from_json(v: &Value) -> Result<Self, String> {
        Brush::default().patched(v)
    }

    /// The settings with all values, without the pixels of the tips and patterns.
    pub fn settings_json(&self) -> Value {
        let mut light = self.clone();
        let tips = [std::mem::take(&mut light.tip), std::mem::take(&mut light.dual.tip)];
        let pattern = light.texture.pattern.take();
        let mut v = serde_json::to_value(&light).unwrap_or_default();
        let describe = |t: &Tip| match t {
            Tip::Sampled(s) => json!({
                "type": "sampled",
                "images": s.images.iter().map(|i| json!({"width": i.width(), "height": i.height(), "bits": i.bits()})).collect::<Vec<_>>(),
                "ranks": s.ranks,
            }),
            t => serde_json::to_value(t).unwrap_or_default(),
        };
        v["tip"] = describe(&tips[0]);
        v["dual"]["tip"] = describe(&tips[1]);
        if let Some(p) = pattern {
            v["texture"]["pattern"] = json!(p.name);
        }
        v
    }

    /// A copy with the values of `patch`. The patch has the same structure as the brush. The
    /// images of the tip and the pattern stay when the patch does not name them.
    pub fn patched(&self, patch: &Value) -> Result<Self, String> {
        let p = patch.as_object().ok_or("A brush must be a JSON object")?;
        let mut light = self.clone();
        let mut tip = std::mem::take(&mut light.tip);
        let mut dual_tip = std::mem::take(&mut light.dual.tip);
        let mut pattern = light.texture.pattern.take();
        let mut rest = Map::new();
        for (k, v) in p {
            let mut v = v.clone();
            if v.is_null() {
                continue;
            }
            if k == "tip" {
                tip = tip.patched(&v)?;
                continue;
            }
            if SECTIONS.contains(&k.as_str()) {
                if let Some(o) = v.as_object_mut() {
                    if k == "dual" {
                        if let Some(t) = o.remove("tip") {
                            dual_tip = dual_tip.patched(&t).map_err(|e| format!("`dual`: {e}"))?;
                        }
                    }
                    if k == "texture" {
                        if let Some(t) = o.remove("pattern") {
                            pattern = Some(Arc::new(serde_json::from_value(t).map_err(|e| format!("`texture.pattern`: {e}"))?));
                        }
                    }
                    if !o.contains_key("enabled") {
                        o.insert("enabled".into(), json!(true));
                    }
                } else {
                    return Err(format!("`{k}` must be an object"));
                }
            }
            rest.insert(k.clone(), v);
        }
        let mut v = serde_json::to_value(&light).map_err(|e| e.to_string())?;
        merge(&mut v, &Value::Object(rest));
        let mut out: Brush = serde_json::from_value(v).map_err(|e| format!("Invalid brush: {e}"))?;
        out.tip = tip;
        out.dual.tip = dual_tip;
        out.texture.pattern = pattern;
        out.validate()?;
        Ok(out)
    }

    /// Checks each value against its range.
    pub fn validate(&self) -> Result<(), String> {
        if self.name.chars().count() > 255 {
            return Err("`name` must have at most 255 characters".into());
        }
        self.tip.validate("tip")?;
        range(self.size, 0.1, MAX_SIZE, "", "size")?;
        range(self.angle, -360.0, 360.0, "", "angle")?;
        range(self.roundness, 1.0, 100.0, "", "roundness")?;
        range(self.spacing, 1.0, 1000.0, "", "spacing")?;
        range(self.opacity, 0.0, 100.0, "", "opacity")?;
        range(self.flow, 0.0, 100.0, "", "flow")?;
        let s = &self.shape;
        dynamic(&s.size, "shape", "size")?;
        dynamic(&s.angle, "shape", "angle")?;
        dynamic(&s.roundness, "shape", "roundness")?;
        range(s.tilt_scale, 0.0, 200.0, "shape", "tiltScale")?;
        let s = &self.scatter;
        range(s.amount, 0.0, 1000.0, "scatter", "amount")?;
        range(s.count as f32, 1.0, 16.0, "scatter", "count")?;
        range(s.fade_steps as f32, 1.0, 9999.0, "scatter", "fadeSteps")?;
        dynamic(&s.count_dynamics, "scatter", "countDynamics")?;
        let t = &self.texture;
        if t.enabled && t.pattern.is_none() {
            return Err("`texture.pattern` is missing".into());
        }
        range(t.scale, 1.0, 1000.0, "texture", "scale")?;
        range(t.brightness, -150.0, 150.0, "texture", "brightness")?;
        range(t.contrast, -50.0, 100.0, "texture", "contrast")?;
        range(t.depth, 0.0, 100.0, "texture", "depth")?;
        dynamic(&t.depth_dynamics, "texture", "depthDynamics")?;
        let d = &self.dual;
        d.tip.validate("dual.tip")?;
        range(d.size, 0.1, MAX_SIZE, "dual", "size")?;
        range(d.angle, -360.0, 360.0, "dual", "angle")?;
        range(d.roundness, 1.0, 100.0, "dual", "roundness")?;
        range(d.spacing, 1.0, 1000.0, "dual", "spacing")?;
        range(d.scatter, 0.0, 1000.0, "dual", "scatter")?;
        range(d.count as f32, 1.0, 16.0, "dual", "count")?;
        dynamic(&d.count_dynamics, "dual", "countDynamics")?;
        let c = &self.color;
        dynamic(&c.foreground_background, "color", "foregroundBackground")?;
        range(c.hue, 0.0, 100.0, "color", "hue")?;
        range(c.saturation, 0.0, 100.0, "color", "saturation")?;
        range(c.brightness, 0.0, 100.0, "color", "brightness")?;
        range(c.purity, -100.0, 100.0, "color", "purity")?;
        let t = &self.transfer;
        dynamic(&t.opacity, "transfer", "opacity")?;
        dynamic(&t.flow, "transfer", "flow")?;
        dynamic(&t.wetness, "transfer", "wetness")?;
        dynamic(&t.mix, "transfer", "mix")?;
        let p = &self.pose;
        range(p.tilt_x, -100.0, 100.0, "pose", "tiltX")?;
        range(p.tilt_y, -100.0, 100.0, "pose", "tiltY")?;
        range(p.rotation, 0.0, 360.0, "pose", "rotation")?;
        range(p.pressure, 0.0, 100.0, "pose", "pressure")?;
        let m = &self.mixer;
        range(m.wet, 0.0, 100.0, "mixer", "wet")?;
        range(m.load, 1.0, 100.0, "mixer", "load")?;
        range(m.mix, 0.0, 100.0, "mixer", "mix")?;
        range(self.smoothing.amount, 0.0, 100.0, "smoothing", "amount")
    }

    /// The brush that paints the mask of the second tip.
    pub fn dual_brush(&self) -> Option<Brush> {
        let d = self.dual.enabled.then_some(&self.dual)?;
        Some(Brush {
            name: String::new(),
            tip: d.tip.clone(),
            size: d.size,
            angle: d.angle,
            roundness: d.roundness,
            flip_x: d.flip_x,
            flip_y: d.flip_y,
            spacing: d.spacing,
            shape: ShapeDynamics { enabled: d.flip, flip_x_jitter: true, flip_y_jitter: true, ..ShapeDynamics::default() },
            scatter: Scatter {
                enabled: true,
                amount: d.scatter,
                both_axes: d.both_axes,
                count: d.count,
                count_dynamics: d.count_dynamics,
                ..Scatter::default()
            },
            pose: self.pose,
            smoothing: self.smoothing,
            ..Brush::default()
        })
    }
}

mod arc_images {
    use super::*;

    pub fn serialize<S: Serializer>(v: &[Arc<TipImage>], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(v.iter().map(|i| &**i))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Arc<TipImage>>, D::Error> {
        Ok(Vec::<TipImage>::deserialize(d)?.into_iter().map(Arc::new).collect())
    }
}

mod arc_pattern {
    use super::*;

    pub fn serialize<S: Serializer>(v: &Option<Arc<Pattern>>, s: S) -> Result<S::Ok, S::Error> {
        v.as_deref().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Arc<Pattern>>, D::Error> {
        Ok(Option::<Pattern>::deserialize(d)?.map(Arc::new))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> Arc<TipImage> {
        Arc::new(TipImage::new8(3, 2, vec![0, 50, 100, 150, 200, 250]).unwrap())
    }

    #[test]
    fn a_brush_survives_json() {
        let mut b = Brush::round(42.5, 70.0);
        b.name = "Pinsel ☂ 1".into();
        b.mode = PaintMode::Behind;
        b.shape = ShapeDynamics { enabled: true, size: Dynamic::pen(12.0), projection: true, ..ShapeDynamics::default() };
        b.dual = DualBrush {
            enabled: true,
            tip: Tip::Sampled(SampledTip { images: vec![image()], ranks: vec![TipRank { count: 1, select: TipSelect::Angular }] }),
            ..DualBrush::default()
        };
        b.texture = Texture {
            enabled: true,
            pattern: Some(Arc::new(Pattern::new("P", 2, 2, vec![0, 255, 80, 90]).unwrap())),
            mode: TextureMode::LinearHeight,
            ..Texture::default()
        };
        let text = serde_json::to_string(&b).unwrap();
        let back: Brush = serde_json::from_str(&text).unwrap();
        assert_eq!(back, b);
        back.validate().unwrap();
        for mode in 0..=255u8 {
            let m = BlendMode::from_u8(mode);
            if m != BlendMode::PassThrough {
                assert_eq!(PaintMode::from_name(PaintMode::Blend(m).name()), Some(PaintMode::Blend(m)));
            }
        }
        assert_eq!(PaintMode::from_name("passThrough"), None);
    }

    #[test]
    fn a_patch_changes_only_its_values() {
        let base = Brush {
            tip: Tip::Sampled(SampledTip { images: vec![image()], ranks: vec![] }),
            scatter: Scatter { amount: 30.0, ..Scatter::default() },
            ..Brush::default()
        };
        let b = base
            .patched(&json!({"size": 80, "scatter": {"count": 3}, "mode": "multiply", "transfer": {"flow": {"control": "penPressure"}}}))
            .unwrap();
        assert_eq!((b.size, b.scatter.count, b.scatter.amount, b.scatter.enabled), (80.0, 3, 30.0, true));
        assert_eq!(b.transfer.flow.control, Control::PenPressure);
        assert!(b.transfer.enabled && !b.shape.enabled);
        let (Tip::Sampled(a), Tip::Sampled(c)) = (&b.tip, &base.tip) else { panic!("the tip changed") };
        assert!(Arc::ptr_eq(&a.images[0], &c.images[0]));
        // Another type starts from its defaults.
        let r = b.patched(&json!({"tip": {"type": "bristle", "length": 200}, "scatter": {"enabled": false}})).unwrap();
        assert_eq!(r.tip, Tip::Bristle(BristleTip { length: 200.0, ..BristleTip::default() }));
        assert!(!r.scatter.enabled);
        let r = Brush::round(9.0, 40.0).patched(&json!({"tip": {"hardness": 60}})).unwrap();
        assert_eq!(r.tip, Tip::Round { hardness: 60.0 });
        assert_eq!(Brush::default().patched(&json!({})).unwrap(), Brush::default());
    }

    #[test]
    fn mistakes_name_the_field() {
        let err = |v: Value| Brush::from_json(&v).unwrap_err();
        assert!(err(json!({"size": 9000})).contains("`size`"));
        assert!(err(json!({"sise": 9})).contains("sise"));
        assert!(err(json!({"tip": {"type": "round", "hardness": -1}})).contains("tip.hardness"));
        assert!(err(json!({"tip": {"type": "sampled"}})).contains("images"));
        assert!(err(json!({"tip": {"type": "cube"}})).contains("cube"));
        assert!(err(json!({"shape": {"size": {"jitter": 101}}})).contains("shape.size.jitter"));
        assert!(err(json!({"texture": {"scale": 50}})).contains("texture.pattern"));
        assert!(err(json!({"mode": "magic"})).contains("magic"));
        assert!(err(json!({"color": 5})).contains("color"));
        assert!(err(json!([1])).contains("object"));
        assert!(err(json!({"dual": {"tip": 3}})).contains("dual"));
        let nan = Brush { flow: f32::NAN, ..Brush::default() };
        assert!(nan.validate().is_err());
    }
}
