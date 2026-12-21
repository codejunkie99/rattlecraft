//! Colors.

/// A color in linear sRGB with straight alpha.
///
/// The four public fields are the API that `rune-app/src/theme.rs` proves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const TRANSPARENT: Self = Self { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    pub const WHITE: Self = Self { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };

    pub(crate) const BLACK: Self = Self { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };

    /// The color with sRGB encoded channels from 0 to 1.
    ///
    /// The painter blends encoded values. The screenshots of the real framework show this: a
    /// tint of 28 % of (55, 142, 240) on (83, 83, 83) gives (75, 100, 127) there. Blending of
    /// linear values would give (77, 104, 150).
    pub(crate) fn encoded(self) -> [f32; 4] {
        [encode(self.r), encode(self.g), encode(self.b), self.a.clamp(0.0, 1.0)]
    }

    pub(crate) fn is_visible(self) -> bool {
        self.a > 0.0
    }
}

pub(crate) fn encode(linear: f32) -> f32 {
    let v = linear.clamp(0.0, 1.0);
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

pub(crate) fn decode(encoded: f32) -> f32 {
    let v = encoded.clamp(0.0, 1.0);
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// The relative luminance of an sRGB encoded color, as WCAG 2 defines it.
pub(crate) fn luminance(encoded: [f32; 3]) -> f32 {
    0.2126 * decode(encoded[0]) + 0.7152 * decode(encoded[1]) + 0.0722 * decode(encoded[2])
}

/// The WCAG 2 contrast ratio of two sRGB encoded colors, from 1 to 21.
pub(crate) fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_is_the_srgb_curve_and_its_inverse() {
        assert!((encode(0.215_861) * 255.0 - 128.0).abs() < 0.01);
        for i in 0..=255 {
            let v = i as f32 / 255.0;
            assert!((encode(decode(v)) - v).abs() < 1e-5, "{i}");
        }
    }

    #[test]
    fn contrast_has_the_values_of_the_wcag_definition() {
        assert!((contrast([1.0; 3], [0.0; 3]) - 21.0).abs() < 1e-3);
        assert!((contrast([0.5; 3], [0.5; 3]) - 1.0).abs() < 1e-6);
        // #767676 on white is the well-known limit for 4.5:1.
        let grey = [0x76 as f32 / 255.0; 3];
        assert!((contrast(grey, [1.0; 3]) - 4.54).abs() < 0.01);
    }
}
