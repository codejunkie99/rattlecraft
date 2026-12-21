//! The built-in looks of the Camera Raw filter.

use std::sync::LazyLock;

use super::params::DevelopParams;

pub struct Preset {
    pub name: &'static str,
    pub group: &'static str,
    /// The settings that differ from the default values, as JSON.
    json: &'static str,
}

const fn look(group: &'static str, name: &'static str, json: &'static str) -> Preset {
    Preset { name, group, json }
}

pub const PRESETS: &[Preset] = &[
    look("Basic", "Neutral", "{}"),
    look("Basic", "Auto", r#"{"autoTone": true}"#),
    look("Basic", "Natural Punch", r#"{"contrast": 12, "highlights": -18, "shadows": 14, "whites": 8, "blacks": -10, "clarity": 8, "vibrance": 18}"#),
    look(
        "Basic",
        "Vivid",
        r#"{"contrast": 18, "highlights": -20, "shadows": 12, "whites": 12, "blacks": -14, "clarity": 12, "vibrance": 34, "saturation": 6}"#,
    ),
    look(
        "Basic",
        "Clean Product",
        r#"{"exposure": 0.25, "contrast": 8, "highlights": -30, "shadows": 28, "whites": 22, "texture": 14, "saturation": -4, "sharpenAmount": 40, "sharpenRadius": 0.8, "sharpenMasking": 30}"#,
    ),
    look(
        "Portrait",
        "Soft Portrait",
        r#"{"exposure": 0.12, "contrast": -6, "highlights": -22, "shadows": 18, "texture": -22, "clarity": -10, "vibrance": 8, "luminanceOrange": 10, "saturationOrange": -6}"#,
    ),
    look(
        "Portrait",
        "Warm Portrait",
        r#"{"temperature": 12, "tint": 4, "exposure": 0.1, "highlights": -18, "shadows": 16, "texture": -12, "vibrance": 10, "luminanceOrange": 8, "hueOrange": -4, "vignetteAmount": -12, "vignetteFeather": 80}"#,
    ),
    look(
        "Portrait",
        "Bright and Airy",
        r#"{"exposure": 0.45, "contrast": -14, "highlights": -34, "shadows": 38, "blacks": 20, "vibrance": 10, "saturation": -8, "saturationGreen": -20, "luminanceGreen": 14, "pointCurve": [[0, 14], [64, 74], [128, 140], [192, 203], [255, 250]]}"#,
    ),
    look(
        "Portrait",
        "Dreamy Soft",
        r#"{"exposure": 0.2, "contrast": -10, "clarity": -32, "texture": -14, "dehaze": -10, "highlights": -10, "shadows": 20, "gradeHighlightsHue": 40, "gradeHighlightsSaturation": 12}"#,
    ),
    look(
        "Portrait",
        "Food Fresh",
        r#"{"temperature": 5, "exposure": 0.2, "contrast": 8, "highlights": -20, "shadows": 24, "texture": 12, "vibrance": 22, "saturationRed": 8, "saturationGreen": 8, "luminanceYellow": 8}"#,
    ),
    look(
        "Landscape",
        "Golden Hour",
        r#"{"exposure": 0.2, "contrast": 14, "highlights": -28, "shadows": 30, "whites": 12, "blacks": -12, "temperature": 26, "tint": 6, "vibrance": 26, "saturation": 6, "clarity": 14, "dehaze": 6, "gradeHighlightsHue": 42, "gradeHighlightsSaturation": 14}"#,
    ),
    look(
        "Landscape",
        "Crisp Landscape",
        r#"{"exposure": 0.1, "contrast": 16, "highlights": -40, "shadows": 38, "whites": 16, "blacks": -16, "texture": 18, "clarity": 24, "dehaze": 14, "vibrance": 28, "saturation": 4, "sharpenAmount": 45, "sharpenRadius": 0.9, "sharpenDetail": 35, "sharpenMasking": 15}"#,
    ),
    look(
        "Landscape",
        "Deep Blue Sky",
        r#"{"contrast": 10, "highlights": -36, "shadows": 20, "vibrance": 14, "dehaze": 10, "hueBlue": -8, "saturationBlue": 18, "luminanceBlue": -28, "luminanceAqua": -14}"#,
    ),
    look(
        "Landscape",
        "Autumn Glow",
        r#"{"temperature": 14, "contrast": 12, "highlights": -24, "shadows": 18, "vibrance": 18, "hueYellow": -24, "hueGreen": -34, "saturationOrange": 16, "saturationYellow": 10, "luminanceOrange": 6}"#,
    ),
    look(
        "Landscape",
        "Spring Green",
        r#"{"temperature": -4, "exposure": 0.15, "contrast": 6, "shadows": 22, "vibrance": 22, "hueYellow": 14, "hueGreen": 8, "saturationGreen": 14, "luminanceGreen": 14, "luminanceYellow": 10}"#,
    ),
    look(
        "Landscape",
        "Winter Cool",
        r#"{"temperature": -22, "tint": 4, "contrast": 10, "highlights": -16, "whites": 14, "saturation": -14, "clarity": 10, "gradeShadowsHue": 222, "gradeShadowsSaturation": 16}"#,
    ),
    look(
        "Landscape",
        "Tropical",
        r#"{"exposure": 0.2, "contrast": 12, "highlights": -30, "shadows": 24, "vibrance": 34, "hueAqua": -10, "saturationAqua": 24, "luminanceAqua": 10, "saturationBlue": 10, "dehaze": 8}"#,
    ),
    look(
        "Landscape",
        "Sunset Fire",
        r#"{"temperature": 20, "tint": 10, "contrast": 20, "highlights": -38, "shadows": 12, "blacks": -14, "vibrance": 24, "saturationRed": 14, "saturationOrange": 20, "hueRed": 8, "gradeShadowsHue": 270, "gradeShadowsSaturation": 14}"#,
    ),
    look(
        "Landscape",
        "Blue Hour",
        r#"{"temperature": -28, "tint": 10, "exposure": 0.1, "contrast": 12, "highlights": -20, "shadows": 20, "vibrance": 16, "gradeShadowsHue": 235, "gradeShadowsSaturation": 24, "gradeHighlightsHue": 38, "gradeHighlightsSaturation": 12}"#,
    ),
    look(
        "Landscape",
        "Desert Dust",
        r#"{"temperature": 16, "contrast": 8, "highlights": -20, "shadows": 14, "saturation": -16, "clarity": 16, "hueYellow": -16, "saturationBlue": -26, "gradeMidtonesHue": 34, "gradeMidtonesSaturation": 14}"#,
    ),
    look("Landscape", "Haze Cutter", r#"{"dehaze": 42, "clarity": 14, "shadows": 18, "vibrance": 10}"#),
    look(
        "Landscape",
        "HDR Look",
        r#"{"contrast": -8, "highlights": -78, "shadows": 72, "whites": 26, "blacks": -22, "texture": 22, "clarity": 46, "vibrance": 24}"#,
    ),
    look(
        "Cinema",
        "Teal and Orange",
        r#"{"contrast": 14, "highlights": -18, "shadows": 10, "hueBlue": -26, "hueAqua": 8, "saturationOrange": 14, "saturationGreen": -40, "gradeShadowsHue": 192, "gradeShadowsSaturation": 34, "gradeHighlightsHue": 36, "gradeHighlightsSaturation": 26, "gradeBalance": -8}"#,
    ),
    look(
        "Cinema",
        "Cinematic Green",
        r#"{"contrast": 16, "highlights": -26, "shadows": 6, "saturation": -14, "gradeShadowsHue": 152, "gradeShadowsSaturation": 26, "gradeHighlightsHue": 58, "gradeHighlightsSaturation": 14, "pointCurve": [[0, 10], [64, 58], [192, 200], [255, 246]]}"#,
    ),
    look(
        "Cinema",
        "Cinematic Blue",
        r#"{"temperature": -10, "contrast": 18, "highlights": -30, "saturation": -12, "gradeShadowsHue": 218, "gradeShadowsSaturation": 34, "gradeMidtonesHue": 206, "gradeMidtonesSaturation": 10, "vignetteAmount": -14}"#,
    ),
    look(
        "Cinema",
        "Night City",
        r#"{"exposure": 0.2, "contrast": 16, "highlights": -46, "shadows": 26, "blacks": -20, "clarity": 18, "dehaze": 12, "saturationYellow": -34, "saturationGreen": -40, "hueBlue": -10, "gradeShadowsHue": 226, "gradeShadowsSaturation": 26, "noiseLuminance": 20, "noiseColor": 30}"#,
    ),
    look(
        "Cinema",
        "Urban Grit",
        r#"{"contrast": 26, "highlights": -24, "shadows": 20, "blacks": -16, "texture": 24, "clarity": 40, "saturation": -34, "vignetteAmount": -20, "grainAmount": 14}"#,
    ),
    look("Cinema", "Bleach Bypass", r#"{"contrast": 38, "highlights": -12, "whites": 14, "clarity": 24, "saturation": -52, "vibrance": -10}"#),
    look(
        "Film",
        "Moody Film",
        r#"{"exposure": -0.15, "contrast": 20, "highlights": -36, "shadows": 12, "whites": -14, "temperature": -8, "saturation": -20, "clarity": 10, "pointCurve": [[0, 20], [48, 50], [128, 124], [208, 208], [255, 240]], "gradeShadowsHue": 200, "gradeShadowsSaturation": 16, "grainAmount": 16}"#,
    ),
    look(
        "Film",
        "Matte Fade",
        r#"{"contrast": -8, "highlights": -18, "saturation": -14, "pointCurve": [[0, 34], [56, 66], [128, 130], [200, 200], [255, 238]]}"#,
    ),
    look(
        "Film",
        "Faded Print",
        r#"{"temperature": 10, "contrast": -14, "saturation": -24, "pointCurveRed": [[0, 30], [255, 250]], "pointCurveGreen": [[0, 22], [255, 242]], "pointCurveBlue": [[0, 38], [255, 220]], "grainAmount": 12}"#,
    ),
    look(
        "Film",
        "Vintage 70s",
        r#"{"temperature": 18, "tint": -4, "contrast": -6, "highlights": -20, "saturation": -10, "hueGreen": -22, "saturationBlue": -30, "pointCurveBlue": [[0, 30], [128, 122], [255, 214]], "pointCurveRed": [[0, 14], [255, 255]], "vignetteAmount": -18, "grainAmount": 22, "grainSize": 36}"#,
    ),
    look(
        "Film",
        "Cross Process",
        r#"{"contrast": 14, "pointCurveRed": [[0, 0], [70, 48], [186, 208], [255, 255]], "pointCurveGreen": [[0, 0], [80, 72], [180, 196], [255, 250]], "pointCurveBlue": [[0, 44], [255, 206]], "saturation": 8}"#,
    ),
    look(
        "Film",
        "Slide Film",
        r#"{"contrast": 26, "highlights": -14, "blacks": -18, "vibrance": 20, "saturation": 12, "saturationBlue": 10, "luminanceBlue": -10, "grainAmount": 8, "grainSize": 15}"#,
    ),
    look(
        "Film",
        "Warm Negative",
        r#"{"temperature": 8, "contrast": 6, "highlights": -30, "shadows": 22, "saturation": -4, "hueGreen": -14, "saturationGreen": -14, "luminanceOrange": 6, "pointCurve": [[0, 12], [128, 132], [255, 248]], "gradeHighlightsHue": 46, "gradeHighlightsSaturation": 12, "grainAmount": 14}"#,
    ),
    look(
        "Film",
        "Pastel Negative",
        r#"{"exposure": 0.35, "contrast": -18, "highlights": -30, "shadows": 30, "saturation": -12, "hueAqua": -12, "luminanceBlue": 12, "luminanceGreen": 12, "pointCurve": [[0, 20], [128, 138], [255, 246]], "gradeShadowsHue": 196, "gradeShadowsSaturation": 10}"#,
    ),
    look("Black and White", "B&W Neutral", r#"{"profile": "monochrome"}"#),
    look(
        "Black and White",
        "B&W Silver",
        r#"{"profile": "monochrome", "exposure": 0.1, "contrast": 32, "highlights": -20, "shadows": 18, "whites": 18, "blacks": -20, "texture": 14, "clarity": 28, "grainAmount": 14}"#,
    ),
    look(
        "Black and White",
        "B&W High Contrast",
        r#"{"profile": "monochrome", "contrast": 62, "highlights": -10, "whites": 26, "blacks": -34, "clarity": 24}"#,
    ),
    look(
        "Black and White",
        "B&W Soft",
        r#"{"profile": "monochrome", "exposure": 0.2, "contrast": -16, "shadows": 24, "clarity": -14, "pointCurve": [[0, 18], [128, 136], [255, 246]]}"#,
    ),
    look(
        "Black and White",
        "B&W Red Filter",
        r#"{"profile": "monochrome", "contrast": 22, "grayRed": 42, "grayOrange": 34, "grayYellow": 18, "grayGreen": -18, "grayAqua": -44, "grayBlue": -62, "clarity": 16}"#,
    ),
    look(
        "Black and White",
        "B&W Green Filter",
        r#"{"profile": "monochrome", "contrast": 10, "grayRed": -24, "grayOrange": -6, "grayYellow": 22, "grayGreen": 38, "grayBlue": -20}"#,
    ),
    look(
        "Black and White",
        "Sepia",
        r#"{"profile": "monochrome", "contrast": 8, "gradeGlobalHue": 38, "gradeGlobalSaturation": 34, "vignetteAmount": -12, "pointCurve": [[0, 12], [255, 248]]}"#,
    ),
    look(
        "Black and White",
        "Selenium",
        r#"{"profile": "monochrome", "contrast": 20, "gradeShadowsHue": 288, "gradeShadowsSaturation": 18, "gradeMidtonesHue": 300, "gradeMidtonesSaturation": 8}"#,
    ),
    look(
        "Black and White",
        "Cyanotype",
        r#"{"profile": "monochrome", "contrast": 12, "gradeShadowsHue": 212, "gradeShadowsSaturation": 70, "gradeMidtonesHue": 208, "gradeMidtonesSaturation": 56, "gradeHighlightsHue": 200, "gradeHighlightsSaturation": 12}"#,
    ),
    look(
        "Black and White",
        "Split Tone",
        r#"{"profile": "monochrome", "contrast": 14, "gradeShadowsHue": 220, "gradeShadowsSaturation": 24, "gradeHighlightsHue": 42, "gradeHighlightsSaturation": 24}"#,
    ),
    look("Detail", "Sharpen: Landscape", r#"{"sharpenAmount": 60, "sharpenRadius": 0.8, "sharpenDetail": 45, "sharpenMasking": 10}"#),
    look("Detail", "Sharpen: Portrait", r#"{"sharpenAmount": 45, "sharpenRadius": 1.3, "sharpenDetail": 15, "sharpenMasking": 60}"#),
    look("Detail", "High ISO Clean", r#"{"noiseLuminance": 45, "noiseDetail": 50, "noiseColor": 50, "sharpenAmount": 30, "sharpenMasking": 50}"#),
];

/// The names of all presets. The first one changes nothing.
pub const fn names() -> &'static [&'static str] {
    const N: usize = PRESETS.len();
    const LIST: [&str; N] = {
        let mut out = [""; N];
        let mut i = 0;
        while i < N {
            out[i] = PRESETS[i].name;
            i += 1;
        }
        out
    };
    &LIST
}

/// The settings of a preset. Capital letters in the name do not matter.
pub fn find(name: &str) -> Option<DevelopParams> {
    static ALL: LazyLock<Vec<DevelopParams>> = LazyLock::new(|| PRESETS.iter().map(|p| serde_json::from_str(p.json).unwrap_or_default()).collect());
    PRESETS.iter().position(|p| p.name.eq_ignore_ascii_case(name)).map(|i| ALL[i].clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_preset_is_valid_and_has_its_own_name_and_look() {
        assert!(PRESETS.len() >= 40);
        let mut names = HashSet::new();
        let mut looks: Vec<DevelopParams> = Vec::new();
        let keys = serde_json::to_value(DevelopParams::default()).unwrap();
        for p in PRESETS {
            assert!(names.insert(p.name.to_ascii_lowercase()), "{} exists two times", p.name);
            let raw: serde_json::Value = serde_json::from_str(p.json).unwrap_or_else(|e| panic!("{}: {e}", p.name));
            for k in raw.as_object().unwrap().keys() {
                assert!(keys.get(k).is_some(), "{} has the unknown key {k}", p.name);
            }
            let (parsed, unknown) = DevelopParams::from_json(&raw).unwrap_or_else(|e| panic!("{}: {e}", p.name));
            assert!(unknown.is_empty());
            assert_eq!(find(p.name).unwrap(), parsed, "{}", p.name);
            assert_eq!(parsed.is_neutral(), p.name == "Neutral", "{}", p.name);
            assert!(!looks.contains(&parsed), "{} is equal to another preset", p.name);
            looks.push(parsed);
        }
        assert_eq!(names.len(), super::names().len());
        // The names of the first version of the filter stay valid.
        for old in ["Neutral", "Golden Hour", "Moody Film", "Crisp Landscape", "B&W Silver"] {
            assert!(find(old).is_some(), "{old}");
        }
    }
}
