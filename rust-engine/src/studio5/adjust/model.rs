//! The parameters of the 16 adjustment types, with the names, ranges and defaults of Photoshop.
//!
//! The models are plain data. [`super::fields`] describes their ranges and checks them, and
//! [`super::prepare`] makes the tables that change pixels.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use super::curve::{Curve, Interpolation};
pub use super::gradient::{ColorStop, Gradient, GradientMethod, OpacityStop};
use super::lut::Lut;
use super::{fields, looks};

/// The version that [`Adjustment::to_json`] writes.
pub const VERSION: u32 = 1;

/// Key and label of each type, in the order of the Photoshop menu. The key is the `type` in
/// JSON and the last part of the command ids.
pub const TYPES: [(&str, &str); 16] = [
    ("brightnessContrast", "Brightness/Contrast"),
    ("levels", "Levels"),
    ("curves", "Curves"),
    ("exposure", "Exposure"),
    ("vibrance", "Vibrance"),
    ("hueSaturation", "Hue/Saturation"),
    ("colorBalance", "Color Balance"),
    ("blackAndWhite", "Black & White"),
    ("photoFilter", "Photo Filter"),
    ("channelMixer", "Channel Mixer"),
    ("colorLookup", "Color Lookup"),
    ("invert", "Invert"),
    ("posterize", "Posterize"),
    ("threshold", "Threshold"),
    ("gradientMap", "Gradient Map"),
    ("selectiveColor", "Selective Color"),
];

/// One adjustment with its complete parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Adjustment {
    BrightnessContrast(BrightnessContrast),
    Levels(Levels),
    Curves(Curves),
    Exposure(Exposure),
    Vibrance(Vibrance),
    HueSaturation(HueSaturation),
    ColorBalance(ColorBalance),
    BlackAndWhite(BlackAndWhite),
    PhotoFilter(PhotoFilter),
    ChannelMixer(ChannelMixer),
    ColorLookup(ColorLookup),
    Invert,
    Posterize(Posterize),
    Threshold(Threshold),
    GradientMap(GradientMap),
    SelectiveColor(SelectiveColor),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BrightnessContrast {
    /// -150 to 150. The legacy mode uses -100 to 100.
    pub brightness: i32,
    /// -100 to 100.
    pub contrast: i32,
    /// The linear method of Photoshop CS2 and older versions, which clips the tones.
    pub use_legacy: bool,
}

/// The levels of one channel.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LevelsChannel {
    /// 0 to 253.
    pub input_black: i32,
    /// 0.10 to 9.99.
    pub gamma: f32,
    /// 2 to 255, and always 1 or more above `input_black`.
    pub input_white: i32,
    pub output_black: i32,
    pub output_white: i32,
}

impl Default for LevelsChannel {
    fn default() -> Self {
        Self { input_black: 0, gamma: 1.0, input_white: 255, output_black: 0, output_white: 255 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Levels {
    /// Composite, red, green, blue. The color channels come first and then the composite.
    pub channels: [LevelsChannel; 4],
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Curves {
    /// Composite, red, green, blue. The color channels come first and then the composite.
    pub channels: [Curve; 4],
    pub interpolation: Interpolation,
}

/// Exposure in linear light: `(color * 2^exposure + offset) ^ (1 / gamma)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Exposure {
    /// -20 to 20 stops.
    pub exposure: f32,
    /// -0.5 to 0.5.
    pub offset: f32,
    /// 0.01 to 9.99.
    pub gamma: f32,
}

impl Default for Exposure {
    fn default() -> Self {
        Self { exposure: 0.0, offset: 0.0, gamma: 1.0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Vibrance {
    /// -100 to 100. It changes colors with low saturation more than saturated colors.
    pub vibrance: i32,
    /// -100 to 100. It changes all colors by the same factor.
    pub saturation: i32,
    /// 0 to 100. The protection of skin tones against a positive vibrance.
    pub skin_protection: i32,
}

impl Default for Vibrance {
    fn default() -> Self {
        Self { vibrance: 0, saturation: 0, skin_protection: 50 }
    }
}

/// The changes of one color range of Hue/Saturation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HueRange {
    /// Four hues in degrees, clockwise: start of the first transition, start and end of the
    /// complete effect, end of the last transition. Four zeros mean the default bounds.
    pub bounds: [i32; 4],
    pub hue: i32,
    pub saturation: i32,
    pub lightness: i32,
}

/// The default bounds of the color ranges: reds, yellows, greens, cyans, blues, magentas.
pub const HUE_BOUNDS: [[i32; 4]; 6] =
    [[315, 345, 15, 45], [15, 45, 75, 105], [75, 105, 135, 165], [135, 165, 195, 225], [195, 225, 255, 285], [255, 285, 315, 345]];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HueSaturation {
    /// -180 to 180 degrees.
    pub hue: i32,
    /// -100 to 100.
    pub saturation: i32,
    /// -100 to 100.
    pub lightness: i32,
    /// Reds, yellows, greens, cyans, blues, magentas.
    pub ranges: [HueRange; 6],
    /// Gives the complete image one hue. The other values above have then no effect.
    pub colorize: bool,
    pub colorize_hue: i32,
    pub colorize_saturation: i32,
    pub colorize_lightness: i32,
}

impl Default for HueSaturation {
    fn default() -> Self {
        Self {
            hue: 0,
            saturation: 0,
            lightness: 0,
            ranges: HUE_BOUNDS.map(|bounds| HueRange { bounds, ..HueRange::default() }),
            colorize: false,
            colorize_hue: 0,
            colorize_saturation: 25,
            colorize_lightness: 0,
        }
    }
}

/// Each list has the values cyan-red, magenta-green, yellow-blue from -100 to 100.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ColorBalance {
    pub shadows: [i32; 3],
    pub midtones: [i32; 3],
    pub highlights: [i32; 3],
    pub preserve_luminosity: bool,
}

impl Default for ColorBalance {
    fn default() -> Self {
        Self { shadows: [0; 3], midtones: [0; 3], highlights: [0; 3], preserve_luminosity: true }
    }
}

/// The brightness of each color in the gray image, from -200 to 300 percent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BlackAndWhite {
    pub reds: i32,
    pub yellows: i32,
    pub greens: i32,
    pub cyans: i32,
    pub blues: i32,
    pub magentas: i32,
    pub tint: bool,
    pub tint_color: [u8; 3],
}

impl Default for BlackAndWhite {
    fn default() -> Self {
        Self { reds: 40, yellows: 60, greens: 40, cyans: 60, blues: 20, magentas: 80, tint: false, tint_color: [225, 211, 179] }
    }
}

impl BlackAndWhite {
    /// The weights in the order of the hue: reds, yellows, greens, cyans, blues, magentas.
    pub fn weights(&self) -> [i32; 6] {
        [self.reds, self.yellows, self.greens, self.cyans, self.blues, self.magentas]
    }

    pub fn from_weights([reds, yellows, greens, cyans, blues, magentas]: [i32; 6]) -> Self {
        Self { reds, yellows, greens, cyans, blues, magentas, ..Self::default() }
    }
}

/// The name of a photo filter with a color that is not in [`PHOTO_FILTERS`].
pub const CUSTOM: &str = "Custom";

/// The names and the colors of the standard photo filters.
pub const PHOTO_FILTERS: [(&str, [u8; 3]); 20] = [
    ("Warming Filter (85)", [236, 138, 0]),
    ("Warming Filter (LBA)", [250, 150, 0]),
    ("Warming Filter (81)", [235, 177, 19]),
    ("Cooling Filter (80)", [0, 109, 255]),
    ("Cooling Filter (LBB)", [0, 93, 255]),
    ("Cooling Filter (82)", [0, 181, 255]),
    ("Red", [234, 26, 26]),
    ("Orange", [243, 132, 23]),
    ("Yellow", [249, 227, 28]),
    ("Green", [25, 201, 25]),
    ("Cyan", [29, 203, 234]),
    ("Blue", [29, 53, 234]),
    ("Violet", [155, 29, 234]),
    ("Magenta", [227, 24, 227]),
    ("Sepia", [172, 122, 51]),
    ("Deep Red", [255, 0, 0]),
    ("Deep Blue", [0, 34, 205]),
    ("Deep Emerald", [0, 140, 0]),
    ("Deep Yellow", [255, 213, 0]),
    ("Underwater", [0, 194, 177]),
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PhotoFilter {
    /// A name from [`PHOTO_FILTERS`], or [`CUSTOM`]. Only `color` changes the pixels.
    pub filter: String,
    pub color: [u8; 3],
    /// 1 to 100 percent.
    pub density: i32,
    pub preserve_luminosity: bool,
}

impl Default for PhotoFilter {
    fn default() -> Self {
        let (name, color) = PHOTO_FILTERS[0];
        Self { filter: name.into(), color, density: 25, preserve_luminosity: true }
    }
}

/// Each row has the percentages of red, green and blue and a constant, from -200 to 200.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChannelMixer {
    pub red: [i32; 4],
    pub green: [i32; 4],
    pub blue: [i32; 4],
    /// The row for the gray output. It has an effect when `monochrome` is true.
    pub gray: [i32; 4],
    pub monochrome: bool,
}

impl Default for ChannelMixer {
    fn default() -> Self {
        Self { red: [100, 0, 0, 0], green: [0, 100, 0, 0], blue: [0, 0, 100, 0], gray: [40, 40, 20, 0], monochrome: false }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ColorLookup {
    /// The name of a built-in look. It has an effect when `table` is not present.
    pub look: String,
    /// The table from a file. The model keeps it, so a document does not need the file again.
    #[serde(skip_serializing_if = "Option::is_none", with = "arc")]
    pub table: Option<Arc<Lut>>,
    /// The name of the file from which `table` came.
    pub file: String,
    /// Adds noise below one 8-bit step, so that smooth areas do not show bands.
    pub dither: bool,
}

impl Default for ColorLookup {
    fn default() -> Self {
        Self { look: looks::NONE.into(), table: None, file: String::new(), dither: false }
    }
}

/// Serde for `Option<Arc<Lut>>`. The `rc` feature of serde is not active in this crate.
mod arc {
    use super::*;
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &Option<Arc<Lut>>, s: S) -> Result<S::Ok, S::Error> {
        v.as_deref().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Arc<Lut>>, D::Error> {
        Ok(Option::<Lut>::deserialize(d)?.map(Arc::new))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Posterize {
    /// 2 to 255 tones for each channel.
    pub levels: i32,
}

impl Default for Posterize {
    fn default() -> Self {
        Self { levels: 4 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Threshold {
    /// 1 to 255. A color with this luminosity or a higher one becomes white.
    pub level: i32,
}

impl Default for Threshold {
    fn default() -> Self {
        Self { level: 128 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GradientMap {
    /// The color for each luminosity. An opacity below 1 shows a part of the original color.
    pub gradient: Gradient,
    pub reverse: bool,
    pub dither: bool,
    pub method: GradientMethod,
}

/// The keys of the color ranges of Selective Color, in the order of `SelectiveColor::ranges`.
pub const SELECTIVE_RANGES: [&str; 9] = ["reds", "yellows", "greens", "cyans", "blues", "magentas", "whites", "neutrals", "blacks"];

/// How Selective Color changes the quantity of an ink.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InkMethod {
    /// In proportion to the quantity: 10 % more of 50 % ink gives 55 %.
    #[default]
    Relative,
    /// By a fixed quantity: 10 % more of 50 % ink gives 60 %.
    Absolute,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SelectiveColor {
    /// Cyan, magenta, yellow and black from -100 to 100 for each of [`SELECTIVE_RANGES`].
    pub ranges: [[i32; 4]; 9],
    pub method: InkMethod,
}

impl Adjustment {
    /// An adjustment with the default values of Photoshop. `key` is a key from [`TYPES`].
    pub fn new(key: &str) -> Option<Self> {
        Some(match key {
            "brightnessContrast" => Self::BrightnessContrast(Default::default()),
            "levels" => Self::Levels(Default::default()),
            "curves" => Self::Curves(Default::default()),
            "exposure" => Self::Exposure(Default::default()),
            "vibrance" => Self::Vibrance(Default::default()),
            "hueSaturation" => Self::HueSaturation(Default::default()),
            "colorBalance" => Self::ColorBalance(Default::default()),
            "blackAndWhite" => Self::BlackAndWhite(Default::default()),
            "photoFilter" => Self::PhotoFilter(Default::default()),
            "channelMixer" => Self::ChannelMixer(Default::default()),
            "colorLookup" => Self::ColorLookup(Default::default()),
            "invert" => Self::Invert,
            "posterize" => Self::Posterize(Default::default()),
            "threshold" => Self::Threshold(Default::default()),
            "gradientMap" => Self::GradientMap(Default::default()),
            "selectiveColor" => Self::SelectiveColor(Default::default()),
            _ => return None,
        })
    }

    fn index(&self) -> usize {
        match self {
            Self::BrightnessContrast(_) => 0,
            Self::Levels(_) => 1,
            Self::Curves(_) => 2,
            Self::Exposure(_) => 3,
            Self::Vibrance(_) => 4,
            Self::HueSaturation(_) => 5,
            Self::ColorBalance(_) => 6,
            Self::BlackAndWhite(_) => 7,
            Self::PhotoFilter(_) => 8,
            Self::ChannelMixer(_) => 9,
            Self::ColorLookup(_) => 10,
            Self::Invert => 11,
            Self::Posterize(_) => 12,
            Self::Threshold(_) => 13,
            Self::GradientMap(_) => 14,
            Self::SelectiveColor(_) => 15,
        }
    }

    /// The `type` in JSON, for example `hueSaturation`.
    pub fn key(&self) -> &'static str {
        TYPES[self.index()].0
    }

    /// The name in menus and the default name of a layer, for example `Hue/Saturation`.
    pub fn label(&self) -> &'static str {
        TYPES[self.index()].1
    }

    /// The JSON form for files: the version, the type and all parameters.
    pub fn to_json(&self) -> Value {
        // The models contain no map with other keys than text, so this does not fail.
        let mut v = serde_json::to_value(self).unwrap_or_else(|_| json!({"type": self.key()}));
        v["version"] = VERSION.into();
        v
    }

    /// Reads and checks the JSON form. Missing parameters get their default value.
    pub fn from_json(v: &Value) -> Result<Self, String> {
        let version = v.get("version").map_or(Some(1), Value::as_u64).ok_or("The version of the adjustment is not valid")?;
        if version > VERSION as u64 {
            return Err(format!("The adjustment has version {version}. This program reads versions up to {VERSION}."));
        }
        let mut a: Self = serde_json::from_value(v.clone()).map_err(|e| format!("The adjustment is not valid: {e}"))?;
        a.validate()?;
        Ok(a)
    }

    /// Checks all ranges, and sorts the points and the stops.
    pub fn validate(&mut self) -> Result<(), String> {
        fields::check_ranges(self)?;
        match self {
            Self::Levels(l) => {
                if l.channels.iter().any(|c| c.input_white <= c.input_black) {
                    return Err("The white input level must be above the black input level".into());
                }
            }
            Self::Curves(c) => c.channels.iter_mut().try_for_each(Curve::validate)?,
            Self::HueSaturation(h) => {
                for (r, default) in h.ranges.iter_mut().zip(HUE_BOUNDS) {
                    if r.bounds == [0; 4] {
                        r.bounds = default;
                    }
                    let turn: i32 = r.bounds.windows(2).map(|w| (w[1] - w[0]).rem_euclid(360)).sum();
                    if turn > 360 {
                        return Err("The four limits of a color range must be in clockwise order".into());
                    }
                }
            }
            Self::ColorLookup(l) => match &l.table {
                Some(t) => t.validate()?,
                None if looks::find(&l.look).is_none() => return Err(format!("Unknown look: {}", l.look)),
                None => {}
            },
            Self::GradientMap(g) => g.gradient.validate()?,
            _ => {}
        }
        Ok(())
    }

    /// True if the adjustment changes no pixel.
    pub fn is_neutral(&self) -> bool {
        match self {
            Self::BrightnessContrast(b) => b.brightness == 0 && b.contrast == 0,
            Self::Levels(l) => l.channels.iter().all(|c| *c == LevelsChannel::default()),
            Self::Curves(c) => c.channels.iter().all(Curve::is_neutral),
            Self::Exposure(e) => *e == Exposure::default(),
            Self::Vibrance(v) => v.vibrance == 0 && v.saturation == 0,
            Self::HueSaturation(h) => {
                !h.colorize
                    && [h.hue, h.saturation, h.lightness] == [0; 3]
                    && h.ranges.iter().all(|r| [r.hue, r.saturation, r.lightness] == [0; 3])
            }
            Self::ColorBalance(c) => [c.shadows, c.midtones, c.highlights] == [[0; 3]; 3],
            Self::ChannelMixer(c) => {
                let d = ChannelMixer::default();
                !c.monochrome && (c.red, c.green, c.blue) == (d.red, d.green, d.blue)
            }
            Self::ColorLookup(l) => l.table.is_none() && l.look == looks::NONE,
            Self::SelectiveColor(s) => s.ranges.iter().flatten().all(|v| *v == 0),
            Self::GradientMap(g) => !g.gradient.opacities.is_empty() && g.gradient.opacities.iter().all(|o| o.opacity <= 0.0),
            Self::BlackAndWhite(_) | Self::PhotoFilter(_) | Self::Invert | Self::Posterize(_) | Self::Threshold(_) => false,
        }
    }
}
