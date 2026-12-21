//! Built-in presets and presets of the user.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::fields::{self, Options};
use super::model::Adjustment;
use crate::io_policy::IoPolicy;

/// A named set of parameters that the user saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    #[serde(with = "versioned")]
    pub model: Adjustment,
}

mod versioned {
    use super::*;
    use serde::{Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(a: &Adjustment, s: S) -> Result<S::Ok, S::Error> {
        a.to_json().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Adjustment, D::Error> {
        Adjustment::from_json(&Value::deserialize(d)?).map_err(D::Error::custom)
    }
}

/// The key that marks a preset file.
const MARK: &str = "rattlecraftAdjustmentPresets";

pub fn to_file(presets: &[&Preset]) -> String {
    let v = json!({ MARK: 1, "presets": presets });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

pub fn from_file(text: &str) -> Result<Vec<Preset>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("The preset file is not valid JSON: {e}"))?;
    if v.get(MARK).and_then(Value::as_u64) != Some(1) {
        return Err("The file is not a preset file of this program, or its version is not known".into());
    }
    serde_json::from_value(v["presets"].clone()).map_err(|e| format!("The preset file is not valid: {e}"))
}

/// The names of the built-in presets of a type.
pub fn names(kind: &str) -> Vec<&'static str> {
    table(kind).iter().map(|p| p.0).collect()
}

pub fn builtin(kind: &str, name: &str) -> Option<Adjustment> {
    let values = table(kind).into_iter().find(|p| p.0.eq_ignore_ascii_case(name))?.1;
    let mut a = Adjustment::new(kind)?;
    fields::apply(&mut a, &values, &IoPolicy::unrestricted(), Options::default()).ok()?;
    Some(a)
}

fn table(kind: &str) -> Vec<(&'static str, Value)> {
    let points = |p: &[(i32, i32)]| json!({ "points": p.iter().map(|&(x, y)| [x, y]).collect::<Vec<_>>() });
    let gray = |v: [i32; 3]| json!({"monochrome": true, "grayRed": v[0], "grayGreen": v[1], "grayBlue": v[2], "grayConstant": 0});
    let bw = |v: [i32; 6]| json!({"reds": v[0], "yellows": v[1], "greens": v[2], "cyans": v[3], "blues": v[4], "magentas": v[5]});
    match kind {
        "curves" => vec![
            ("Linear Contrast", points(&[(0, 0), (64, 56), (192, 200), (255, 255)])),
            ("Medium Contrast", points(&[(0, 0), (64, 50), (128, 130), (192, 206), (255, 255)])),
            ("Strong Contrast", points(&[(0, 0), (64, 42), (128, 132), (192, 215), (255, 255)])),
            ("Lighter", points(&[(0, 0), (110, 140), (255, 255)])),
            ("Darker", points(&[(0, 0), (140, 110), (255, 255)])),
            ("Matte", points(&[(0, 34), (64, 74), (192, 196), (255, 240)])),
            ("Negative", points(&[(0, 255), (255, 0)])),
            (
                "Cross Process",
                json!({
                    "redPoints": [[0, 0], [64, 40], [192, 222], [255, 255]],
                    "greenPoints": [[0, 0], [64, 50], [192, 212], [255, 255]],
                    "bluePoints": [[0, 38], [255, 212]],
                }),
            ),
            (
                "Color Negative",
                json!({
                    "redPoints": [[40, 255], [250, 0]],
                    "greenPoints": [[20, 255], [205, 0]],
                    "bluePoints": [[10, 255], [165, 0]],
                }),
            ),
        ],
        "levels" => vec![
            ("Darker", json!({"inputBlack": 15, "gamma": 0.85})),
            ("Lighter", json!({"inputWhite": 230, "gamma": 1.1})),
            ("Increase Contrast 1", json!({"inputBlack": 10, "inputWhite": 245})),
            ("Increase Contrast 2", json!({"inputBlack": 20, "inputWhite": 235})),
            ("Increase Contrast 3", json!({"inputBlack": 30, "inputWhite": 225})),
            ("Lighten Shadows", json!({"gamma": 1.6})),
            ("Midtones Brighter", json!({"gamma": 1.25})),
            ("Midtones Darker", json!({"gamma": 0.75})),
        ],
        "channelMixer" => vec![
            ("Black & White Infrared", gray([-70, 200, -30])),
            ("Black & White with Blue Filter", gray([0, 0, 100])),
            ("Black & White with Green Filter", gray([0, 100, 0])),
            ("Black & White with Orange Filter", gray([50, 50, 0])),
            ("Black & White with Red Filter", gray([100, 0, 0])),
            ("Black & White with Yellow Filter", gray([34, 66, 0])),
        ],
        "blackAndWhite" => vec![
            ("Blue Filter", bw([0, 0, 0, 110, 110, 110])),
            ("Darker", bw([20, 40, 20, 40, 0, 60])),
            ("Green Filter", bw([10, 110, 110, 110, 10, 10])),
            ("High Contrast Blue Filter", bw([-50, -50, -50, 150, 150, 150])),
            ("High Contrast Red Filter", bw([120, 120, -10, -50, -50, 120])),
            ("Infrared", bw([-40, 235, 144, -68, -3, -107])),
            ("Lighter", bw([60, 80, 60, 80, 40, 100])),
            ("Maximum Black", bw([0; 6])),
            ("Maximum White", bw([100; 6])),
            ("Neutral Density", bw([128; 6])),
            ("Red Filter", bw([110, 110, 10, -10, 0, 120])),
            ("Yellow Filter", bw([110, 110, 100, 60, -10, 60])),
        ],
        "hueSaturation" => vec![
            ("Cyanotype", json!({"colorize": true, "colorizeHue": 210, "colorizeSaturation": 45, "colorizeLightness": 0})),
            ("Sepia", json!({"colorize": true, "colorizeHue": 35, "colorizeSaturation": 25, "colorizeLightness": 0})),
            ("Increase Saturation", json!({"saturation": 15})),
            ("Increase Saturation More", json!({"saturation": 30})),
            ("Strong Saturation", json!({"saturation": 50})),
            ("Old Style", json!({"hue": 5, "saturation": -40, "lightness": 5})),
            ("Red Boost", json!({"redsSaturation": 30, "redsHue": -3})),
            ("Yellow Boost", json!({"yellowsSaturation": 35, "yellowsHue": -5})),
        ],
        _ => Vec::new(),
    }
}
