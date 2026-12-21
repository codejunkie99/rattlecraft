//! Stable names of the blend modes, for JSON, OpenRaster and PSD files.

use serde::{Deserialize, Deserializer, Serializer};

use crate::rt_core::color::BlendMode;

/// Blend mode, JSON key, PSD key. An empty PSD key means that PSD has no such mode.
pub const BLEND_MODES: &[(BlendMode, &str, &[u8; 4])] = &[
    (BlendMode::PassThrough, "passThrough", b"pass"),
    (BlendMode::Normal, "normal", b"norm"),
    (BlendMode::Dissolve, "dissolve", b"diss"),
    (BlendMode::Darken, "darken", b"dark"),
    (BlendMode::Multiply, "multiply", b"mul "),
    (BlendMode::ColorBurn, "colorBurn", b"idiv"),
    (BlendMode::LinearBurn, "linearBurn", b"lbrn"),
    (BlendMode::DarkerColor, "darkerColor", b"dkCl"),
    (BlendMode::Lighten, "lighten", b"lite"),
    (BlendMode::Screen, "screen", b"scrn"),
    (BlendMode::ColorDodge, "colorDodge", b"div "),
    (BlendMode::LinearDodge, "linearDodge", b"lddg"),
    (BlendMode::LighterColor, "lighterColor", b"lgCl"),
    (BlendMode::Overlay, "overlay", b"over"),
    (BlendMode::SoftLight, "softLight", b"sLit"),
    (BlendMode::HardLight, "hardLight", b"hLit"),
    (BlendMode::VividLight, "vividLight", b"vLit"),
    (BlendMode::LinearLight, "linearLight", b"lLit"),
    (BlendMode::PinLight, "pinLight", b"pLit"),
    (BlendMode::HardMix, "hardMix", b"hMix"),
    (BlendMode::Difference, "difference", b"diff"),
    (BlendMode::Exclusion, "exclusion", b"smud"),
    (BlendMode::Subtract, "subtract", b"fsub"),
    (BlendMode::Divide, "divide", b"fdiv"),
    (BlendMode::Hue, "hue", b"hue "),
    (BlendMode::Saturation, "saturation", b"sat "),
    (BlendMode::Color, "color", b"colr"),
    (BlendMode::Luminosity, "luminosity", b"lum "),
    (BlendMode::Reflect, "reflect", b"    "),
    (BlendMode::Glow, "glow", b"    "),
    (BlendMode::Negation, "negation", b"    "),
    (BlendMode::Xor, "xor", b"    "),
    (BlendMode::PaintNetColorBurn, "paintNetColorBurn", b"    "),
    (BlendMode::PaintNetColorDodge, "paintNetColorDodge", b"    "),
];

pub fn name(mode: BlendMode) -> &'static str {
    BLEND_MODES.iter().find(|m| m.0 == mode).map_or("normal", |m| m.1)
}

pub fn from_name(s: &str) -> Option<BlendMode> {
    BLEND_MODES.iter().find(|m| m.1.eq_ignore_ascii_case(s)).map(|m| m.0)
}

/// For `#[serde(with = "crate::studio5::blend::json")]`.
pub mod json {
    use super::*;

    pub fn serialize<S: Serializer>(mode: &BlendMode, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(name(*mode))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<BlendMode, D::Error> {
        let s = String::deserialize(d)?;
        from_name(&s).ok_or_else(|| serde::de::Error::custom(format!("unknown blend mode `{s}`")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_blend_mode_has_one_name() {
        for v in 0..=255u8 {
            let mode = BlendMode::from_u8(v);
            assert_eq!(from_name(name(mode)), Some(mode), "{mode:?}");
        }
        let mut names: Vec<_> = BLEND_MODES.iter().map(|m| m.1).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), BLEND_MODES.len());
    }
}
