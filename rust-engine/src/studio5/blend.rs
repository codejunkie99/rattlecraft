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

/// Blend mode and its id in Photoshop descriptors, for example in layer effects.
const DESCRIPTOR_IDS: &[(BlendMode, &str)] = &[
    (BlendMode::PassThrough, "passThrough"),
    (BlendMode::Normal, "Nrml"),
    (BlendMode::Dissolve, "Dslv"),
    (BlendMode::Darken, "Drkn"),
    (BlendMode::Multiply, "Mltp"),
    (BlendMode::ColorBurn, "CBrn"),
    (BlendMode::LinearBurn, "linearBurn"),
    (BlendMode::DarkerColor, "darkerColor"),
    (BlendMode::Lighten, "Lghn"),
    (BlendMode::Screen, "Scrn"),
    (BlendMode::ColorDodge, "CDdg"),
    (BlendMode::LinearDodge, "linearDodge"),
    (BlendMode::LighterColor, "lighterColor"),
    (BlendMode::Overlay, "Ovrl"),
    (BlendMode::SoftLight, "SftL"),
    (BlendMode::HardLight, "HrdL"),
    (BlendMode::VividLight, "vividLight"),
    (BlendMode::LinearLight, "linearLight"),
    (BlendMode::PinLight, "pinLight"),
    (BlendMode::HardMix, "hardMix"),
    (BlendMode::Difference, "Dfrn"),
    (BlendMode::Exclusion, "Xclu"),
    (BlendMode::Subtract, "blendSubtraction"),
    (BlendMode::Divide, "blendDivide"),
    (BlendMode::Hue, "H   "),
    (BlendMode::Saturation, "Strt"),
    (BlendMode::Color, "Clr "),
    (BlendMode::Luminosity, "Lmns"),
];

/// The key in a PSD layer record. `None`: Photoshop does not have this mode.
pub fn psd_key(mode: BlendMode) -> Option<[u8; 4]> {
    BLEND_MODES.iter().find(|m| m.0 == mode).map(|m| *m.2).filter(|k| k != b"    ")
}

/// The mode for a key in a PSD layer record. ImageMagick writes keys with reversed bytes, so
/// the function also accepts this order.
pub fn from_psd_key(key: &[u8; 4]) -> Option<BlendMode> {
    let reversed = [key[3], key[2], key[1], key[0]];
    let find = |k: &[u8; 4]| BLEND_MODES.iter().find(|m| m.2 == k && k != b"    ").map(|m| m.0);
    find(key).or_else(|| find(&reversed))
}

/// The id in a Photoshop descriptor. `None`: Photoshop does not have this mode.
pub fn descriptor_id(mode: BlendMode) -> Option<&'static str> {
    DESCRIPTOR_IDS.iter().find(|m| m.0 == mode).map(|m| m.1)
}

pub fn from_descriptor_id(id: &str) -> Option<BlendMode> {
    DESCRIPTOR_IDS.iter().find(|m| m.1 == id).map(|m| m.0)
}

/// The mode of Photoshop that gives the most similar result.
pub fn photoshop_mode(mode: BlendMode) -> BlendMode {
    match mode {
        BlendMode::Reflect | BlendMode::Glow | BlendMode::PaintNetColorDodge => BlendMode::ColorDodge,
        BlendMode::PaintNetColorBurn => BlendMode::ColorBurn,
        BlendMode::Negation => BlendMode::Exclusion,
        BlendMode::Xor => BlendMode::Difference,
        m => m,
    }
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

    #[test]
    fn each_mode_of_photoshop_has_a_key_and_an_id() {
        for m in BLEND_MODES {
            let mode = photoshop_mode(m.0);
            let key = psd_key(mode).unwrap();
            assert_eq!(from_psd_key(&key), Some(mode));
            assert_eq!(from_descriptor_id(descriptor_id(mode).unwrap()), Some(mode));
            assert_eq!(psd_key(m.0).is_some(), m.0 == mode, "{:?}", m.0);
        }
        assert_eq!(from_psd_key(b"mron"), Some(BlendMode::Normal));
        assert_eq!(from_psd_key(b"    "), None);
        assert_eq!(from_psd_key(b"????"), None);
    }
}
