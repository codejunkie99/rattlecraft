//! Units of length for rulers, guides and the grid.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::args::plain;
use crate::studio5::params::Params;

/// The unit of the rulers and of the lengths that the user types.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LengthUnit {
    #[default]
    Px,
    In,
    Cm,
    Mm,
    /// Point: 72 for each inch.
    Pt,
    /// Pica: 12 points, 6 for each inch.
    Pc,
    /// Percent of the width or the height of the canvas or the artboard.
    Percent,
}

pub const UNIT_NAMES: &[&str] = &["px", "in", "cm", "mm", "pt", "pc", "%"];

const ALL: [LengthUnit; 7] = [
    LengthUnit::Px,
    LengthUnit::In,
    LengthUnit::Cm,
    LengthUnit::Mm,
    LengthUnit::Pt,
    LengthUnit::Pc,
    LengthUnit::Percent,
];

/// The data that converts a length to pixels: the resolution, and the length that is 100 %.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub ppi: f64,
    pub extent: f64,
}

impl Scale {
    pub fn new(ppi: u32, extent: f64) -> Self {
        Self { ppi: ppi.max(1) as f64, extent }
    }
}

impl LengthUnit {
    pub fn name(self) -> &'static str {
        UNIT_NAMES[self as usize]
    }

    pub fn from_index(i: usize) -> Self {
        ALL.get(i).copied().unwrap_or_default()
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "px" | "pixel" | "pixels" => Self::Px,
            "in" | "inch" | "inches" | "\"" => Self::In,
            "cm" | "centimeter" | "centimeters" => Self::Cm,
            "mm" | "millimeter" | "millimeters" => Self::Mm,
            "pt" | "point" | "points" => Self::Pt,
            "pc" | "pica" | "picas" => Self::Pc,
            "%" | "percent" => Self::Percent,
            _ => return None,
        })
    }

    /// The number of pixels in one unit.
    pub fn pixels(self, scale: Scale) -> f64 {
        match self {
            Self::Px => 1.0,
            Self::In => scale.ppi,
            Self::Cm => scale.ppi / 2.54,
            Self::Mm => scale.ppi / 25.4,
            Self::Pt => scale.ppi / 72.0,
            Self::Pc => scale.ppi / 6.0,
            Self::Percent => scale.extent / 100.0,
        }
    }

    pub fn to_pixels(self, v: f64, scale: Scale) -> f64 {
        v * self.pixels(scale)
    }

    pub fn from_pixels(self, px: f64, scale: Scale) -> f64 {
        let k = self.pixels(scale);
        if k > 0.0 { px / k } else { 0.0 }
    }

    /// The number of decimals that make a difference of less than one pixel visible.
    pub fn decimals(self) -> usize {
        match self {
            Self::Px | Self::Pt => 1,
            Self::Mm | Self::Percent | Self::Pc => 2,
            Self::Cm | Self::In => 3,
        }
    }

    /// A length as text, for example `12.5 mm`.
    pub fn format(self, px: f64, scale: Scale) -> String {
        let gap = if self == Self::Percent { "" } else { " " };
        format!("{}{gap}{}", plain(self.from_pixels(px, scale), self.decimals()), self.name())
    }
}

/// A length as the user typed it. Presets keep the unit, so a preset in millimeters has the
/// same size in a document with another resolution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Length {
    pub value: f64,
    pub unit: LengthUnit,
}

impl Length {
    /// Reads a number in `unit`, or text with its own unit such as `"2.5 cm"`.
    pub fn parse(v: &Value, unit: LengthUnit) -> Result<Self, String> {
        match v {
            Value::Number(n) => Ok(Self { value: n.as_f64().unwrap_or(f64::NAN), unit }),
            Value::String(s) => {
                let s = s.trim();
                let split = s
                    .char_indices()
                    .find(|&(i, c)| !(c.is_ascii_digit() || c == '.' || (i == 0 && (c == '-' || c == '+'))))
                    .map_or(s.len(), |(i, _)| i);
                let (num, suffix) = s.split_at(split);
                let value = num
                    .parse::<f64>()
                    .map_err(|_| format!("{s:?} is not a length. Use a number, or text such as \"2.5 cm\""))?;
                if suffix.trim().is_empty() {
                    return Ok(Self { value, unit });
                }
                match LengthUnit::parse(suffix) {
                    Some(unit) => Ok(Self { value, unit }),
                    None => Err(format!("{:?} is not a unit. Use one of: {}", suffix.trim(), UNIT_NAMES.join(", "))),
                }
            }
            _ => Err("the value must be a number, or text such as \"2.5 cm\"".into()),
        }
    }

    pub fn px(self, scale: Scale) -> Result<f64, String> {
        let px = self.unit.to_pixels(self.value, scale);
        if px.is_finite() && px.abs() <= super::geom::MAX_POS as f64 {
            Ok(px)
        } else {
            Err(format!("the length must be between -{0} and {0} pixels", super::geom::MAX_POS))
        }
    }
}

/// Reads a length and converts it to pixels.
pub fn parse_length(v: &Value, unit: LengthUnit, scale: Scale) -> Result<f64, String> {
    Length::parse(v, unit)?.px(scale)
}

/// True when the caller gave a value for `key`. Empty text counts as no value, because a
/// dialog sends the text of an empty field.
pub fn has_text(p: Params, key: &str) -> bool {
    p.get(key).is_some_and(|v| v.as_str().is_none_or(|s| !s.trim().is_empty()))
}

/// Reads the length parameter `key` in pixels.
pub fn opt_length(p: Params, key: &str, unit: LengthUnit, scale: Scale) -> Result<Option<f64>, String> {
    p.get(key)
        .filter(|_| has_text(p, key))
        .map(|v| parse_length(v, unit, scale).map_err(|e| format!("`{key}`: {e}")))
        .transpose()
}

/// Reads the parameter that names the unit of the other lengths.
pub fn unit_param(p: Params, key: &str, default: LengthUnit) -> Result<LengthUnit, String> {
    match p.str(key)? {
        None => Ok(default),
        Some(s) => LengthUnit::parse(s).ok_or_else(|| format!("`{key}` must be one of: {}", UNIT_NAMES.join(", "))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn units_convert_with_the_resolution() {
        let s = Scale::new(300, 2000.0);
        let close = |a: f64, b: f64| assert!((a - b).abs() < 1e-9, "{a} != {b}");
        close(LengthUnit::In.to_pixels(1.0, s), 300.0);
        close(LengthUnit::Cm.to_pixels(2.54, s), 300.0);
        close(LengthUnit::Mm.to_pixels(25.4, s), 300.0);
        close(LengthUnit::Pt.to_pixels(72.0, s), 300.0);
        close(LengthUnit::Pc.to_pixels(6.0, s), 300.0);
        close(LengthUnit::Percent.to_pixels(50.0, s), 1000.0);
        close(LengthUnit::Px.to_pixels(17.25, s), 17.25);
        // One pica is 12 points at each resolution.
        for ppi in [1, 72, 96, 300, 1200] {
            let s = Scale::new(ppi, 100.0);
            close(LengthUnit::Pc.to_pixels(1.0, s), LengthUnit::Pt.to_pixels(12.0, s));
            for u in ALL {
                close(u.from_pixels(u.to_pixels(3.7, s), s), 3.7);
            }
        }
    }

    #[test]
    fn lengths_accept_text_with_a_unit() {
        let s = Scale::new(254, 500.0);
        let px = |v: Value| parse_length(&v, LengthUnit::Px, s);
        assert_eq!(px(json!(12.5)), Ok(12.5));
        assert_eq!(px(json!("12.5")), Ok(12.5));
        assert_eq!(px(json!("10 mm")), Ok(100.0));
        assert_eq!(px(json!("-1cm")), Ok(-100.0));
        assert_eq!(px(json!(" +50 % ")), Ok(250.0));
        assert_eq!(px(json!("2 inches")), Ok(508.0));
        assert_eq!(parse_length(&json!(1), LengthUnit::Cm, s), Ok(100.0));
        for bad in [json!("cm"), json!(""), json!("1.2.3"), json!("5 miles"), json!("é"), json!("1e9999"), json!(true), json!([1]), json!("99999999 in")] {
            assert!(px(bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_percentage_of_nothing_is_zero() {
        let s = Scale::new(0, 0.0);
        assert_eq!(LengthUnit::Percent.from_pixels(10.0, s), 0.0);
        assert_eq!(LengthUnit::In.to_pixels(1.0, s), 1.0);
    }

    #[test]
    fn names_agree_with_the_enumeration() {
        for (i, u) in ALL.iter().enumerate() {
            assert_eq!(*u as usize, i);
            assert_eq!(LengthUnit::parse(UNIT_NAMES[i]), Some(*u));
        }
        assert_eq!(LengthUnit::Mm.format(100.0, Scale::new(254, 1.0)), "10 mm");
        assert_eq!(LengthUnit::Percent.format(25.0, Scale::new(72, 200.0)), "12.5%");
    }
}
