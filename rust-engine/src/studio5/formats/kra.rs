//! Krita documents and the names of the Krita blend modes.

use super::ora::{Imported, Node, assemble};
use super::pictures::{MAX_BYTES, size};
use super::{png, xml};
use crate::rt_core::color::BlendMode;
use crate::studio5::{blend, zip};

pub fn is_kra(name: &str, bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
        && (name.to_ascii_lowercase().ends_with(".kra")
            || zip::Archive::open(bytes).and_then(|a| a.read_limited("mimetype", 128)).is_ok_and(|m| m.starts_with(b"application/x-krita")))
}

/// Reads the merged picture of a Krita document. The document gets one layer.
pub fn import(bytes: &[u8]) -> Result<Imported, String> {
    let archive = zip::Archive::open(bytes)?;
    let data = archive.read_limited("mergedimage.png", MAX_BYTES / 2).map_err(|e| format!("The Krita document has no merged picture: {e}"))?;
    let (w, h) = png::dimensions(&data).ok_or("The merged picture of the Krita document is damaged")?;
    size(w, h)?;
    let picture = png::decode(&data)?;
    // The resolution is in the document description. The picture is complete without it.
    let ppi = archive.read_limited("maindoc.xml", xml::MAX_BYTES as u64).ok().and_then(|d| xml::parse(&d).ok()).and_then(|d| {
        let ppi = d.elements().find(|e| e.local() == "IMAGE")?.attr("x-res")?.trim().parse::<f64>().ok()?;
        ppi.is_finite().then(|| ppi.round().clamp(1.0, 30_000.0) as u32)
    });
    let (doc, deep) = assemble(w, h, ppi.unwrap_or(72), vec![Node::layer("Krita picture", picture.surface)]);
    let notes = vec!["The program read the merged picture of the Krita document, not its layers".to_string()];
    Ok(Imported { doc, deep, icc: picture.icc, notes })
}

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
    fn the_merged_picture_opens() {
        use crate::rt_core::raster::Surface;
        let s = Surface::new(3, 2, crate::rt_core::color::Rgba8::new(1, 2, 3, 255));
        let picture = png::encode_surface(&s, png::Effort::Fast, Vec::new()).unwrap();
        let main = b"<DOC><IMAGE x-res=\"300\"/></DOC>";
        let f =
            zip::write(&[("mimetype", b"application/x-krita", true), ("maindoc.xml", main, false), ("mergedimage.png", &picture, false)]).unwrap();
        assert!(is_kra("x", &f));
        let d = import(&f).unwrap().doc;
        assert_eq!((d.w, d.h, d.ppi, &d.layers[0].pixels.data), (3, 2, 300, &s.data));
        for n in 0..f.len() {
            assert!(import(&f[..n]).is_err(), "{n}");
        }
    }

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
