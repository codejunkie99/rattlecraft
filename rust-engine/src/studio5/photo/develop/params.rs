//! The parameters of the Camera Raw filter.
//!
//! One struct holds all settings, so a smart filter, a preset and the project file can store
//! them. The macro below is the only list of the sliders: it creates the struct fields, the JSON
//! keys, the range checks and the descriptions for the dialog.

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::masks::LocalMask;
use super::presets;
use crate::studio5::params::{ParamSpec, Params, Unit};

macro_rules! develop_params {
    ($($(#[$doc:meta])* $field:ident, $key:literal, $label:literal, $unit:ident, $min:literal, $max:literal, $default:literal;)*) => {
        /// All settings of the Camera Raw filter. The default value changes nothing.
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        pub struct DevelopParams {
            $($(#[$doc])* #[serde(rename = $key)] pub $field: f32,)*
            pub white_balance: WhiteBalance,
            /// A point that becomes neutral gray, as a part of the width and height (0..1).
            pub neutral_point: Option<[f32; 2]>,
            pub profile: Profile,
            /// Finds exposure, contrast, highlights, shadows, whites, blacks and vibrance from
            /// the image. A slider that is not 0 adds to the automatic value.
            pub auto_tone: bool,
            /// Points of the RGB curve as pairs of input and output, 0 to 255.
            pub point_curve: Vec<[f32; 2]>,
            pub point_curve_red: Vec<[f32; 2]>,
            pub point_curve_green: Vec<[f32; 2]>,
            pub point_curve_blue: Vec<[f32; 2]>,
            pub point_colors: Vec<PointColor>,
            /// Finds the lateral chromatic aberration from the image and removes it.
            pub remove_ca: bool,
            /// Name of a lens profile of the session, or an empty string.
            pub lens_profile: String,
            pub upright: Upright,
            /// Lines that become vertical or horizontal: x0, y0, x1, y1 as parts of the size.
            pub guides: Vec<[f32; 4]>,
            /// Enlarges the image until a geometry correction leaves no transparent corner.
            pub fill_frame: bool,
            pub vignette_style: VignetteStyle,
            /// Seed of the grain pattern.
            pub seed: u32,
            pub masks: Vec<LocalMask>,
        }

        impl Default for DevelopParams {
            fn default() -> Self {
                Self {
                    $($field: $default,)*
                    white_balance: WhiteBalance::Manual,
                    neutral_point: None,
                    profile: Profile::Color,
                    auto_tone: false,
                    point_curve: Vec::new(),
                    point_curve_red: Vec::new(),
                    point_curve_green: Vec::new(),
                    point_curve_blue: Vec::new(),
                    point_colors: Vec::new(),
                    remove_ca: false,
                    lens_profile: String::new(),
                    upright: Upright::Off,
                    guides: Vec::new(),
                    fill_frame: false,
                    vignette_style: VignetteStyle::HighlightPriority,
                    seed: 1,
                    masks: Vec::new(),
                }
            }
        }

        const SLIDERS: &[ParamSpec] = &[$(ParamSpec::float($key, $label, Unit::$unit, $min, $max, $default)),*];

        impl DevelopParams {
            fn read_sliders(&mut self, p: &Params) -> Result<(), String> {
                $(self.$field = p.f32($key, self.$field, $min..=$max)?;)*
                Ok(())
            }

            /// Limits each slider to its range and replaces values that are not finite.
            fn limit_sliders(&mut self) {
                $(self.$field = if self.$field.is_finite() { self.$field.clamp($min, $max) } else { $default };)*
            }

            /// Moves each slider from the default value to this value. `t` = 1 changes nothing.
            fn scale_sliders(&mut self, t: f32) {
                $(self.$field = ($default + (self.$field - $default) * t).clamp($min, $max);)*
            }
        }
    };
}

develop_params! {
    // Basic
    temperature, "temperature", "Temperature", None, -100.0, 100.0, 0.0;
    tint, "tint", "Tint", None, -100.0, 100.0, 0.0;
    exposure, "exposure", "Exposure", None, -5.0, 5.0, 0.0;
    contrast, "contrast", "Contrast", None, -100.0, 100.0, 0.0;
    highlights, "highlights", "Highlights", None, -100.0, 100.0, 0.0;
    shadows, "shadows", "Shadows", None, -100.0, 100.0, 0.0;
    whites, "whites", "Whites", None, -100.0, 100.0, 0.0;
    blacks, "blacks", "Blacks", None, -100.0, 100.0, 0.0;
    texture, "texture", "Texture", None, -100.0, 100.0, 0.0;
    clarity, "clarity", "Clarity", None, -100.0, 100.0, 0.0;
    dehaze, "dehaze", "Dehaze", None, -100.0, 100.0, 0.0;
    vibrance, "vibrance", "Vibrance", None, -100.0, 100.0, 0.0;
    saturation, "saturation", "Saturation", None, -100.0, 100.0, 0.0;
    // Parametric curve
    curve_shadows, "curveShadows", "Curve: Shadows", None, -100.0, 100.0, 0.0;
    curve_darks, "curveDarks", "Curve: Darks", None, -100.0, 100.0, 0.0;
    curve_lights, "curveLights", "Curve: Lights", None, -100.0, 100.0, 0.0;
    curve_highlights, "curveHighlights", "Curve: Highlights", None, -100.0, 100.0, 0.0;
    curve_split_shadows, "curveSplitShadows", "Curve: Shadow Split", Percent, 10.0, 70.0, 25.0;
    curve_split_midtones, "curveSplitMidtones", "Curve: Midtone Split", Percent, 20.0, 80.0, 50.0;
    curve_split_highlights, "curveSplitHighlights", "Curve: Highlight Split", Percent, 30.0, 90.0, 75.0;
    // Color mixer
    hue_red, "hueRed", "Hue: Reds", None, -100.0, 100.0, 0.0;
    hue_orange, "hueOrange", "Hue: Oranges", None, -100.0, 100.0, 0.0;
    hue_yellow, "hueYellow", "Hue: Yellows", None, -100.0, 100.0, 0.0;
    hue_green, "hueGreen", "Hue: Greens", None, -100.0, 100.0, 0.0;
    hue_aqua, "hueAqua", "Hue: Aquas", None, -100.0, 100.0, 0.0;
    hue_blue, "hueBlue", "Hue: Blues", None, -100.0, 100.0, 0.0;
    hue_purple, "huePurple", "Hue: Purples", None, -100.0, 100.0, 0.0;
    hue_magenta, "hueMagenta", "Hue: Magentas", None, -100.0, 100.0, 0.0;
    saturation_red, "saturationRed", "Saturation: Reds", None, -100.0, 100.0, 0.0;
    saturation_orange, "saturationOrange", "Saturation: Oranges", None, -100.0, 100.0, 0.0;
    saturation_yellow, "saturationYellow", "Saturation: Yellows", None, -100.0, 100.0, 0.0;
    saturation_green, "saturationGreen", "Saturation: Greens", None, -100.0, 100.0, 0.0;
    saturation_aqua, "saturationAqua", "Saturation: Aquas", None, -100.0, 100.0, 0.0;
    saturation_blue, "saturationBlue", "Saturation: Blues", None, -100.0, 100.0, 0.0;
    saturation_purple, "saturationPurple", "Saturation: Purples", None, -100.0, 100.0, 0.0;
    saturation_magenta, "saturationMagenta", "Saturation: Magentas", None, -100.0, 100.0, 0.0;
    luminance_red, "luminanceRed", "Luminance: Reds", None, -100.0, 100.0, 0.0;
    luminance_orange, "luminanceOrange", "Luminance: Oranges", None, -100.0, 100.0, 0.0;
    luminance_yellow, "luminanceYellow", "Luminance: Yellows", None, -100.0, 100.0, 0.0;
    luminance_green, "luminanceGreen", "Luminance: Greens", None, -100.0, 100.0, 0.0;
    luminance_aqua, "luminanceAqua", "Luminance: Aquas", None, -100.0, 100.0, 0.0;
    luminance_blue, "luminanceBlue", "Luminance: Blues", None, -100.0, 100.0, 0.0;
    luminance_purple, "luminancePurple", "Luminance: Purples", None, -100.0, 100.0, 0.0;
    luminance_magenta, "luminanceMagenta", "Luminance: Magentas", None, -100.0, 100.0, 0.0;
    // Black and white mixer, for the monochrome profile
    gray_red, "grayRed", "B&W: Reds", None, -100.0, 100.0, 0.0;
    gray_orange, "grayOrange", "B&W: Oranges", None, -100.0, 100.0, 0.0;
    gray_yellow, "grayYellow", "B&W: Yellows", None, -100.0, 100.0, 0.0;
    gray_green, "grayGreen", "B&W: Greens", None, -100.0, 100.0, 0.0;
    gray_aqua, "grayAqua", "B&W: Aquas", None, -100.0, 100.0, 0.0;
    gray_blue, "grayBlue", "B&W: Blues", None, -100.0, 100.0, 0.0;
    gray_purple, "grayPurple", "B&W: Purples", None, -100.0, 100.0, 0.0;
    gray_magenta, "grayMagenta", "B&W: Magentas", None, -100.0, 100.0, 0.0;
    // Color grading
    grade_shadows_hue, "gradeShadowsHue", "Grading: Shadow Hue", Degrees, 0.0, 360.0, 0.0;
    grade_shadows_saturation, "gradeShadowsSaturation", "Grading: Shadow Saturation", None, 0.0, 100.0, 0.0;
    grade_shadows_luminance, "gradeShadowsLuminance", "Grading: Shadow Luminance", None, -100.0, 100.0, 0.0;
    grade_midtones_hue, "gradeMidtonesHue", "Grading: Midtone Hue", Degrees, 0.0, 360.0, 0.0;
    grade_midtones_saturation, "gradeMidtonesSaturation", "Grading: Midtone Saturation", None, 0.0, 100.0, 0.0;
    grade_midtones_luminance, "gradeMidtonesLuminance", "Grading: Midtone Luminance", None, -100.0, 100.0, 0.0;
    grade_highlights_hue, "gradeHighlightsHue", "Grading: Highlight Hue", Degrees, 0.0, 360.0, 0.0;
    grade_highlights_saturation, "gradeHighlightsSaturation", "Grading: Highlight Saturation", None, 0.0, 100.0, 0.0;
    grade_highlights_luminance, "gradeHighlightsLuminance", "Grading: Highlight Luminance", None, -100.0, 100.0, 0.0;
    grade_global_hue, "gradeGlobalHue", "Grading: Global Hue", Degrees, 0.0, 360.0, 0.0;
    grade_global_saturation, "gradeGlobalSaturation", "Grading: Global Saturation", None, 0.0, 100.0, 0.0;
    grade_global_luminance, "gradeGlobalLuminance", "Grading: Global Luminance", None, -100.0, 100.0, 0.0;
    grade_blending, "gradeBlending", "Grading: Blending", None, 0.0, 100.0, 50.0;
    grade_balance, "gradeBalance", "Grading: Balance", None, -100.0, 100.0, 0.0;
    // Detail
    sharpen_amount, "sharpenAmount", "Sharpening: Amount", None, 0.0, 150.0, 0.0;
    sharpen_radius, "sharpenRadius", "Sharpening: Radius", Pixels, 0.5, 3.0, 1.0;
    sharpen_detail, "sharpenDetail", "Sharpening: Detail", None, 0.0, 100.0, 25.0;
    sharpen_masking, "sharpenMasking", "Sharpening: Masking", None, 0.0, 100.0, 0.0;
    noise_luminance, "noiseLuminance", "Noise: Luminance", None, 0.0, 100.0, 0.0;
    noise_detail, "noiseDetail", "Noise: Detail", None, 0.0, 100.0, 50.0;
    noise_contrast, "noiseContrast", "Noise: Contrast", None, 0.0, 100.0, 0.0;
    noise_color, "noiseColor", "Noise: Color", None, 0.0, 100.0, 0.0;
    noise_color_detail, "noiseColorDetail", "Noise: Color Detail", None, 0.0, 100.0, 50.0;
    // Lens corrections
    lens_distortion, "lensDistortion", "Lens: Distortion", None, -100.0, 100.0, 0.0;
    lens_vignette, "lensVignette", "Lens: Vignetting", None, -100.0, 100.0, 0.0;
    lens_vignette_midpoint, "lensVignetteMidpoint", "Lens: Vignetting Midpoint", None, 0.0, 100.0, 50.0;
    ca_red, "caRedCyan", "Lens: Red/Cyan Fringe", None, -100.0, 100.0, 0.0;
    ca_blue, "caBlueYellow", "Lens: Blue/Yellow Fringe", None, -100.0, 100.0, 0.0;
    defringe_purple, "defringePurple", "Defringe: Purple Amount", None, 0.0, 20.0, 0.0;
    defringe_purple_hue, "defringePurpleHue", "Defringe: Purple Hue", Degrees, 230.0, 340.0, 285.0;
    defringe_green, "defringeGreen", "Defringe: Green Amount", None, 0.0, 20.0, 0.0;
    defringe_green_hue, "defringeGreenHue", "Defringe: Green Hue", Degrees, 60.0, 200.0, 120.0;
    // Geometry
    transform_vertical, "transformVertical", "Transform: Vertical", None, -100.0, 100.0, 0.0;
    transform_horizontal, "transformHorizontal", "Transform: Horizontal", None, -100.0, 100.0, 0.0;
    transform_rotate, "transformRotate", "Transform: Rotate", Degrees, -45.0, 45.0, 0.0;
    transform_aspect, "transformAspect", "Transform: Aspect", None, -100.0, 100.0, 0.0;
    transform_scale, "transformScale", "Transform: Scale", Percent, 50.0, 150.0, 100.0;
    transform_x, "transformX", "Transform: Offset X", Percent, -100.0, 100.0, 0.0;
    transform_y, "transformY", "Transform: Offset Y", Percent, -100.0, 100.0, 0.0;
    // Effects
    grain_amount, "grainAmount", "Grain: Amount", None, 0.0, 100.0, 0.0;
    grain_size, "grainSize", "Grain: Size", None, 0.0, 100.0, 25.0;
    grain_roughness, "grainRoughness", "Grain: Roughness", None, 0.0, 100.0, 50.0;
    vignette_amount, "vignetteAmount", "Vignette: Amount", None, -100.0, 100.0, 0.0;
    vignette_midpoint, "vignetteMidpoint", "Vignette: Midpoint", None, 0.0, 100.0, 50.0;
    vignette_roundness, "vignetteRoundness", "Vignette: Roundness", None, -100.0, 100.0, 0.0;
    vignette_feather, "vignetteFeather", "Vignette: Feather", None, 0.0, 100.0, 50.0;
    vignette_highlights, "vignetteHighlights", "Vignette: Highlights", None, 0.0, 100.0, 0.0;
    // Calibration
    calibration_shadow_tint, "calibrationShadowTint", "Calibration: Shadow Tint", None, -100.0, 100.0, 0.0;
    calibration_red_hue, "calibrationRedHue", "Calibration: Red Hue", None, -100.0, 100.0, 0.0;
    calibration_red_saturation, "calibrationRedSaturation", "Calibration: Red Saturation", None, -100.0, 100.0, 0.0;
    calibration_green_hue, "calibrationGreenHue", "Calibration: Green Hue", None, -100.0, 100.0, 0.0;
    calibration_green_saturation, "calibrationGreenSaturation", "Calibration: Green Saturation", None, -100.0, 100.0, 0.0;
    calibration_blue_hue, "calibrationBlueHue", "Calibration: Blue Hue", None, -100.0, 100.0, 0.0;
    calibration_blue_saturation, "calibrationBlueSaturation", "Calibration: Blue Saturation", None, -100.0, 100.0, 0.0;
}

macro_rules! choice {
    ($(#[$doc:meta])* $name:ident, $key:literal, $label:literal, $list:ident, $spec:ident, [$($var:ident = $text:literal),+]) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub enum $name { #[default] $($var),+ }

        const $list: &[(&str, $name)] = &[$(($text, $name::$var)),+];
        const $spec: ParamSpec = ParamSpec::choice($key, $label, &[$($text),+], 0);

        impl $name {
            fn read(&mut self, p: &Params) -> Result<(), String> {
                if let Some(s) = p.str($key)? {
                    *self = $list.iter().find(|(t, _)| t.eq_ignore_ascii_case(s)).map(|(_, v)| *v).ok_or_else(|| {
                        format!("`{}` must be one of: {}", $key, [$($text),+].join(", "))
                    })?;
                }
                Ok(())
            }
        }
    };
}

// The attribute `#[default]` of the macro marks the first variant.
choice!(
    /// How the filter finds the white balance.
    WhiteBalance, "whiteBalance", "White Balance", WHITE_BALANCE, WHITE_BALANCE_SPEC, [Manual = "manual", Auto = "auto"]);
choice!(
    /// The base rendering: color, or gray with the black and white mixer.
    Profile, "profile", "Profile", PROFILE, PROFILE_SPEC, [Color = "color", Monochrome = "monochrome"]);
choice!(
    /// The automatic perspective correction.
    Upright, "upright", "Upright", UPRIGHT, UPRIGHT_SPEC, [Off = "off", Auto = "auto", Level = "level", Vertical = "vertical", Full = "full", Guided = "guided"]);
choice!(
    /// How the vignette changes colors.
    VignetteStyle, "vignetteStyle", "Vignette: Style", VIGNETTE_STYLE, VIGNETTE_STYLE_SPEC,
    [HighlightPriority = "highlightPriority", ColorPriority = "colorPriority", PaintOverlay = "paintOverlay"]);

/// Changes colors that are similar to one sampled color.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PointColor {
    /// The sampled color in sRGB.
    pub color: [u8; 3],
    /// Hue change in degrees, -60 to 60.
    pub hue: f32,
    /// Saturation change, -100 to 100.
    pub saturation: f32,
    /// Luminance change, -100 to 100.
    pub luminance: f32,
    /// Size of the color range, 1 to 100.
    pub range: f32,
}

impl Default for PointColor {
    fn default() -> Self {
        Self { color: [128, 128, 128], hue: 0.0, saturation: 0.0, luminance: 0.0, range: 50.0 }
    }
}

const MAX_CURVE_POINTS: usize = 256;
const MAX_POINT_COLORS: usize = 32;

/// Keys of old callers and of the command that are not settings.
const COMMAND_KEYS: &[&str] = &["apply", "preset", "presetAmount", "layer", "preview"];

/// Descriptions of all settings that have one value.
pub fn specs() -> &'static [ParamSpec] {
    static ALL: LazyLock<Vec<ParamSpec>> = LazyLock::new(|| {
        let mut v = vec![
            ParamSpec::choice("preset", "Preset", presets::names(), 0),
            ParamSpec::float("presetAmount", "Preset Amount", Unit::Percent, 0.0, 200.0, 100.0),
            WHITE_BALANCE_SPEC,
            PROFILE_SPEC,
            ParamSpec::bool("autoTone", "Auto Tone", false),
        ];
        v.extend_from_slice(SLIDERS);
        v.extend([
            ParamSpec::bool("removeCa", "Lens: Remove Chromatic Aberration", false),
            ParamSpec::text("lensProfile", "Lens: Profile", ""),
            UPRIGHT_SPEC,
            ParamSpec::bool("fillFrame", "Transform: Fill Frame", false),
            VIGNETTE_STYLE_SPEC,
            ParamSpec::int("seed", "Grain: Seed", Unit::None, 0, 1_000_000, 1),
        ]);
        v
    });
    &ALL
}

const LIST_KEYS: &[&str] =
    &["neutralPoint", "pointCurve", "pointCurveRed", "pointCurveGreen", "pointCurveBlue", "pointColors", "guides", "masks"];

impl DevelopParams {
    /// Reads the settings from the JSON parameters of a command. A preset gives the start values.
    /// The second value lists the keys that the filter does not know.
    pub fn from_json(v: &Value) -> Result<(Self, Vec<String>), String> {
        let p = Params(v);
        let mut out = match p.str("preset")? {
            None => Self::default(),
            Some(name) => presets::find(name).ok_or_else(|| format!("Unknown preset `{name}`"))?,
        };
        out.scale(p.f32("presetAmount", 100.0, 0.0..=200.0)? / 100.0);
        out.read(&p)?;
        let known = |k: &str| COMMAND_KEYS.contains(&k) || LIST_KEYS.contains(&k) || specs().iter().any(|s| s.key == k);
        let unknown = v.as_object().map_or_else(Vec::new, |m| m.keys().filter(|k| !known(k)).cloned().collect());
        Ok((out, unknown))
    }

    /// Replaces the settings that `p` contains.
    pub fn read(&mut self, p: &Params) -> Result<(), String> {
        self.read_sliders(p)?;
        self.white_balance.read(p)?;
        self.profile.read(p)?;
        self.upright.read(p)?;
        self.vignette_style.read(p)?;
        self.auto_tone = p.bool("autoTone", self.auto_tone)?;
        self.remove_ca = p.bool("removeCa", self.remove_ca)?;
        self.fill_frame = p.bool("fillFrame", self.fill_frame)?;
        self.seed = p.u32("seed", self.seed, 0..=1_000_000)?;
        if let Some(s) = p.str("lensProfile")? {
            self.lens_profile = s.to_string();
        }
        fn list<T: serde::de::DeserializeOwned>(p: &Params, key: &str, target: &mut T) -> Result<(), String> {
            if let Some(v) = p.get(key) {
                *target = serde_json::from_value(v.clone()).map_err(|e| format!("`{key}`: {e}"))?;
            }
            Ok(())
        }
        list(p, "neutralPoint", &mut self.neutral_point)?;
        list(p, "pointCurve", &mut self.point_curve)?;
        list(p, "pointCurveRed", &mut self.point_curve_red)?;
        list(p, "pointCurveGreen", &mut self.point_curve_green)?;
        list(p, "pointCurveBlue", &mut self.point_curve_blue)?;
        list(p, "pointColors", &mut self.point_colors)?;
        list(p, "guides", &mut self.guides)?;
        list(p, "masks", &mut self.masks)?;
        self.validate()
    }

    /// Checks the lists. The slider values are always inside their ranges.
    pub fn validate(&self) -> Result<(), String> {
        let unit = |v: &f32| (0.0..=1.0).contains(v);
        if self.neutral_point.is_some_and(|p| !p.iter().all(unit)) {
            return Err("`neutralPoint` must contain two numbers between 0 and 1".into());
        }
        for (key, c) in [
            ("pointCurve", &self.point_curve),
            ("pointCurveRed", &self.point_curve_red),
            ("pointCurveGreen", &self.point_curve_green),
            ("pointCurveBlue", &self.point_curve_blue),
        ] {
            if c.len() == 1 || c.len() > MAX_CURVE_POINTS {
                return Err(format!("`{key}` must have between 2 and {MAX_CURVE_POINTS} points"));
            }
            if !c.iter().flatten().all(|v| (0.0..=255.0).contains(v)) {
                return Err(format!("`{key}`: the values must be between 0 and 255"));
            }
        }
        if self.point_colors.len() > MAX_POINT_COLORS {
            return Err(format!("`pointColors` can have {MAX_POINT_COLORS} entries"));
        }
        for c in &self.point_colors {
            let ok = (-60.0..=60.0).contains(&c.hue)
                && (-100.0..=100.0).contains(&c.saturation)
                && (-100.0..=100.0).contains(&c.luminance)
                && (1.0..=100.0).contains(&c.range);
            if !ok {
                return Err("`pointColors`: hue is -60 to 60, saturation and luminance are -100 to 100, range is 1 to 100".into());
            }
        }
        if self.guides.len() > 16 || !self.guides.iter().flatten().all(unit) {
            return Err("`guides` can have 16 lines with four numbers between 0 and 1".into());
        }
        if self.upright == Upright::Guided && self.guides.is_empty() {
            return Err("The guided upright mode needs `guides`".into());
        }
        super::masks::validate(&self.masks)
    }

    /// Repairs settings from a file: each value moves into its range, and invalid lists are
    /// removed. The renderer then needs no checks.
    pub fn sanitized(mut self) -> Self {
        self.limit_sliders();
        if self.validate().is_err() {
            let clean = Self::default();
            for (keep, list) in [
                (&clean.point_curve, &mut self.point_curve),
                (&clean.point_curve_red, &mut self.point_curve_red),
                (&clean.point_curve_green, &mut self.point_curve_green),
                (&clean.point_curve_blue, &mut self.point_curve_blue),
            ] {
                list.clone_from(keep);
            }
            self.neutral_point = None;
            self.point_colors.clear();
            self.guides.clear();
            self.masks.clear();
            if self.upright == Upright::Guided {
                self.upright = Upright::Off;
            }
        }
        self
    }

    /// Changes the strength of all sliders and curves. 0 gives the default values.
    pub fn scale(&mut self, t: f32) {
        if t == 1.0 {
            return;
        }
        // An angle, a size and a shape have no strength. They keep their values.
        let keep = self.clone();
        self.scale_sliders(t);
        self.grade_shadows_hue = keep.grade_shadows_hue;
        self.grade_midtones_hue = keep.grade_midtones_hue;
        self.grade_highlights_hue = keep.grade_highlights_hue;
        self.grade_global_hue = keep.grade_global_hue;
        self.grade_blending = keep.grade_blending;
        self.sharpen_radius = keep.sharpen_radius;
        self.grain_size = keep.grain_size;
        self.grain_roughness = keep.grain_roughness;
        self.vignette_midpoint = keep.vignette_midpoint;
        self.vignette_roundness = keep.vignette_roundness;
        self.vignette_feather = keep.vignette_feather;
        for c in [&mut self.point_curve, &mut self.point_curve_red, &mut self.point_curve_green, &mut self.point_curve_blue] {
            for p in c.iter_mut() {
                p[1] = (p[0] + (p[1] - p[0]) * t).clamp(0.0, 255.0);
            }
        }
        for m in &mut self.masks {
            m.amount = (m.amount * t).clamp(0.0, 200.0);
        }
    }

    /// The same settings without values that have no effect. Two settings with the same result
    /// are then equal, and a neutral setting equals the default value.
    pub fn canonical(&self) -> Self {
        let d = Self::default();
        let mut s = self.clone();
        let identity = |c: &Vec<[f32; 2]>| c.iter().all(|p| p[0] == p[1]) && spans(c);
        for c in [&mut s.point_curve, &mut s.point_curve_red, &mut s.point_curve_green, &mut s.point_curve_blue] {
            if identity(c) {
                c.clear();
            }
        }
        s.point_colors.retain(|c| c.hue != 0.0 || c.saturation != 0.0 || c.luminance != 0.0);
        s.masks.retain(LocalMask::has_effect);
        if s.curve_shadows == 0.0 && s.curve_darks == 0.0 && s.curve_lights == 0.0 && s.curve_highlights == 0.0 {
            s.curve_split_shadows = d.curve_split_shadows;
            s.curve_split_midtones = d.curve_split_midtones;
            s.curve_split_highlights = d.curve_split_highlights;
        }
        for (sat, hue) in [
            (s.grade_shadows_saturation, &mut s.grade_shadows_hue),
            (s.grade_midtones_saturation, &mut s.grade_midtones_hue),
            (s.grade_highlights_saturation, &mut s.grade_highlights_hue),
            (s.grade_global_saturation, &mut s.grade_global_hue),
        ] {
            if sat == 0.0 {
                *hue = 0.0;
            }
        }
        if !s.has_grading() {
            s.grade_blending = d.grade_blending;
            s.grade_balance = d.grade_balance;
        }
        if s.sharpen_amount == 0.0 && !s.masks.iter().any(|m| m.adjust.sharpness != 0.0) {
            s.sharpen_radius = d.sharpen_radius;
            s.sharpen_detail = d.sharpen_detail;
            s.sharpen_masking = d.sharpen_masking;
        }
        if s.noise_luminance == 0.0 {
            s.noise_detail = d.noise_detail;
            s.noise_contrast = d.noise_contrast;
        }
        if s.noise_color == 0.0 {
            s.noise_color_detail = d.noise_color_detail;
        }
        if s.lens_vignette == 0.0 {
            s.lens_vignette_midpoint = d.lens_vignette_midpoint;
        }
        if s.defringe_purple == 0.0 {
            s.defringe_purple_hue = d.defringe_purple_hue;
        }
        if s.defringe_green == 0.0 {
            s.defringe_green_hue = d.defringe_green_hue;
        }
        if s.grain_amount == 0.0 {
            (s.grain_size, s.grain_roughness, s.seed) = (d.grain_size, d.grain_roughness, d.seed);
        }
        if s.vignette_amount == 0.0 {
            s.vignette_midpoint = d.vignette_midpoint;
            s.vignette_roundness = d.vignette_roundness;
            s.vignette_feather = d.vignette_feather;
            s.vignette_highlights = d.vignette_highlights;
            s.vignette_style = d.vignette_style;
        }
        if s.profile == Profile::Color {
            for (_, _, _, gray) in s.mixer_mut() {
                *gray = 0.0;
            }
        }
        if s.upright != Upright::Guided {
            s.guides.clear();
        }
        s
    }

    /// True when the filter does not change an image.
    pub fn is_neutral(&self) -> bool {
        let mut s = self.canonical();
        s.fill_frame = false;
        s == Self::default()
    }

    pub fn has_grading(&self) -> bool {
        [
            self.grade_shadows_saturation,
            self.grade_shadows_luminance,
            self.grade_midtones_saturation,
            self.grade_midtones_luminance,
            self.grade_highlights_saturation,
            self.grade_highlights_luminance,
            self.grade_global_saturation,
            self.grade_global_luminance,
        ]
        .iter()
        .any(|v| *v != 0.0)
    }

    /// Hue, saturation, luminance and gray for the 8 colors, from red to magenta.
    pub fn mixer(&self) -> [(f32, f32, f32, f32); 8] {
        let mut s = self.clone();
        s.mixer_mut().map(|(h, c, l, g)| (*h, *c, *l, *g))
    }

    fn mixer_mut(&mut self) -> [(&mut f32, &mut f32, &mut f32, &mut f32); 8] {
        [
            (&mut self.hue_red, &mut self.saturation_red, &mut self.luminance_red, &mut self.gray_red),
            (&mut self.hue_orange, &mut self.saturation_orange, &mut self.luminance_orange, &mut self.gray_orange),
            (&mut self.hue_yellow, &mut self.saturation_yellow, &mut self.luminance_yellow, &mut self.gray_yellow),
            (&mut self.hue_green, &mut self.saturation_green, &mut self.luminance_green, &mut self.gray_green),
            (&mut self.hue_aqua, &mut self.saturation_aqua, &mut self.luminance_aqua, &mut self.gray_aqua),
            (&mut self.hue_blue, &mut self.saturation_blue, &mut self.luminance_blue, &mut self.gray_blue),
            (&mut self.hue_purple, &mut self.saturation_purple, &mut self.luminance_purple, &mut self.gray_purple),
            (&mut self.hue_magenta, &mut self.saturation_magenta, &mut self.luminance_magenta, &mut self.gray_magenta),
        ]
    }

    /// JSON with only the settings that differ from the default value.
    pub fn to_compact_json(&self) -> Value {
        let (all, base) = (json!(self), json!(Self::default()));
        match (all, base) {
            (Value::Object(m), Value::Object(b)) => Value::Object(m.into_iter().filter(|(k, v)| b.get(k) != Some(v)).collect()),
            (v, _) => v,
        }
    }
}

/// True when a curve is empty or covers the complete input range.
fn spans(c: &[[f32; 2]]) -> bool {
    let (lo, hi) = c.iter().fold((255.0f32, 0.0f32), |(a, b), p| (a.min(p[0]), b.max(p[0])));
    c.is_empty() || (lo == 0.0 && hi == 255.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_through_json() {
        let (p, unknown) = DevelopParams::from_json(&json!({
            "exposure": 1.25, "hueBlue": -30, "pointCurve": [[0, 10], [128, 140], [255, 250]], "profile": "Monochrome",
            "vignetteStyle": "paintOverlay", "exposre": 3, "apply": true
        }))
        .unwrap();
        assert_eq!(unknown, vec!["exposre"]);
        assert_eq!((p.exposure, p.hue_blue, p.profile), (1.25, -30.0, Profile::Monochrome));
        let back: DevelopParams = serde_json::from_value(json!(p)).unwrap();
        assert_eq!(back, p);
        let compact = p.to_compact_json();
        assert_eq!(compact.as_object().unwrap().len(), 5, "{compact}");
        assert_eq!(serde_json::from_value::<DevelopParams>(compact).unwrap(), p);
    }

    #[test]
    fn wrong_values_give_an_error_with_the_name_of_the_key() {
        for (bad, key) in [
            (json!({"exposure": 6}), "exposure"),
            (json!({"exposure": "1"}), "exposure"),
            (json!({"profile": "x"}), "profile"),
            (json!({"pointCurve": [[0, 0]]}), "pointCurve"),
            (json!({"pointCurveRed": [[0, 0], [300, 1]]}), "pointCurveRed"),
            (json!({"pointCurve": 3}), "pointCurve"),
            (json!({"preset": "no such preset"}), "no such preset"),
            (json!({"upright": "guided"}), "guides"),
            (json!({"neutralPoint": [2, 0]}), "neutralPoint"),
            (json!({"pointColors": [{"color": [1, 2, 3], "hue": 90}]}), "pointColors"),
            (json!({"masks": [{"components": [{"type": "cube"}]}]}), "masks"),
        ] {
            let e = DevelopParams::from_json(&bad).unwrap_err();
            assert!(e.contains(key), "{bad}: {e}");
        }
    }

    #[test]
    fn a_setting_without_effect_is_neutral() {
        assert!(DevelopParams::default().is_neutral());
        for v in [
            json!({"sharpenRadius": 2, "grainSize": 80, "vignetteMidpoint": 10, "gradeShadowsHue": 200, "gradeBalance": 5}),
            json!({"pointCurve": [[0, 0], [255, 255]], "grayRed": 50, "noiseDetail": 1, "seed": 4}),
            json!({"masks": [{"components": [{"type": "all"}], "adjust": {}}]}),
        ] {
            assert!(DevelopParams::from_json(&v).unwrap().0.is_neutral(), "{v}");
        }
        for v in [json!({"tint": 1}), json!({"pointCurve": [[0, 0], [200, 200]]}), json!({"transformScale": 101}), json!({"removeCa": true})] {
            assert!(!DevelopParams::from_json(&v).unwrap().0.is_neutral(), "{v}");
        }
    }

    #[test]
    fn the_preset_amount_scales_the_strength_and_explicit_values_win() {
        let full = DevelopParams::from_json(&json!({"preset": "Golden Hour"})).unwrap().0;
        let none = DevelopParams::from_json(&json!({"preset": "Golden Hour", "presetAmount": 0})).unwrap().0;
        let own = DevelopParams::from_json(&json!({"preset": "Golden Hour", "exposure": -2})).unwrap().0;
        assert!(!full.is_neutral() && none.is_neutral());
        assert_eq!((own.exposure, own.contrast), (-2.0, full.contrast));
    }

    #[test]
    fn damaged_settings_are_repaired() {
        let mut p = DevelopParams { exposure: f32::NAN, contrast: 1e9, ..Default::default() };
        p.point_curve = vec![[f32::NAN, 0.0], [1.0, 2.0]];
        let p = p.sanitized();
        assert_eq!((p.exposure, p.contrast, p.point_curve.len()), (0.0, 100.0, 0));
        assert!(p.validate().is_ok());
    }
}
