//! Krita documents and the names of the Krita blend modes.

use crate::rt_core::color::BlendMode;
use crate::studio5::blend;

/// Krita operation ids. The first entry for a blend mode is the one to write.
const MODES: &[(&str, BlendMode)] = &[
    ("normal", BlendMode::Normal),
    ("pass through", BlendMode::PassThrough),
    ("dissolve", BlendMode::Dissolve),
    ("darken", BlendMode::Darken),
    ("multiply", BlendMode::Multiply),
    ("burn", BlendMode::ColorBurn),
    ("linear_burn", BlendMode::LinearBurn),
    ("darker color", BlendMode::DarkerColor),
    ("lighten", BlendMode::Lighten),
    ("screen", BlendMode::Screen),
    ("dodge", BlendMode::ColorDodge),
    ("linear_dodge", BlendMode::LinearDodge),
    ("lighter color", BlendMode::LighterColor),
    ("overlay", BlendMode::Overlay),
    ("soft_light", BlendMode::SoftLight),
    ("hard_light", BlendMode::HardLight),
    ("vivid_light", BlendMode::VividLight),
    ("linear light", BlendMode::LinearLight),
    ("pin_light", BlendMode::PinLight),
    ("hard_mix_photoshop", BlendMode::HardMix),
    ("diff", BlendMode::Difference),
    ("exclusion", BlendMode::Exclusion),
    ("subtract", BlendMode::Subtract),
    ("divide", BlendMode::Divide),
    ("hue", BlendMode::Hue),
    ("saturation", BlendMode::Saturation),
    ("color", BlendMode::Color),
    ("luminize", BlendMode::Luminosity),
    ("reflect", BlendMode::Reflect),
    ("glow", BlendMode::Glow),
    ("negation", BlendMode::Negation),
    ("xor", BlendMode::Xor),
    // Other names for the same formula, in Krita and in other programs.
    ("add", BlendMode::LinearDodge),
    ("addition", BlendMode::LinearDodge),
    ("plus", BlendMode::LinearDodge),
    ("hard mix", BlendMode::HardMix),
    ("soft_light_svg", BlendMode::SoftLight),
    ("darken only", BlendMode::Darken),
    ("lighten only", BlendMode::Lighten),
];

/// The Krita id of a blend mode.
pub fn mode_id(mode: BlendMode) -> &'static str {
    MODES.iter().find(|m| m.1 == mode).map_or("normal", |m| m.0)
}

/// Finds a blend mode by a name of Krita, GIMP or this program. Upper case letters, spaces
/// and punctuation do not matter.
pub fn mode_from_name(name: &str) -> Option<BlendMode> {
    let plain = |s: &str| s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect::<String>();
    let name = plain(name);
    let own = blend::BLEND_MODES.iter().map(|m| (m.1, m.0));
    MODES.iter().copied().chain(own).find(|m| plain(m.0) == name).map(|m| m.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_other_programs_give_the_same_mode() {
        for (mode, name, _) in blend::BLEND_MODES {
            assert_eq!(mode_from_name(name), Some(*mode));
            if !matches!(mode, BlendMode::PaintNetColorBurn | BlendMode::PaintNetColorDodge) {
                assert_eq!(mode_from_name(mode_id(*mode)), Some(*mode));
            }
        }
        assert_eq!(mode_from_name("Hard-Light"), Some(BlendMode::HardLight));
        assert_eq!(mode_from_name("addition"), Some(BlendMode::LinearDodge));
        assert_eq!(mode_from_name("inverse_subtract"), None);
        assert_eq!(mode_from_name(""), None);
    }
}
