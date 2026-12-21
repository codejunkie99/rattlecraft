//! Typed access to the JSON parameters of a command.
//!
//! A missing key gives the default value. A value of the wrong type or outside the
//! range gives an error that names the key, so a caller sees the mistake.

use std::ops::RangeInclusive;

use serde_json::Value;

use crate::rt_core::color::Rgba8;

#[derive(Clone, Copy)]
pub struct Params<'a>(pub &'a Value);

impl<'a> Params<'a> {
    pub fn get(&self, key: &str) -> Option<&'a Value> {
        self.0.get(key).filter(|v| !v.is_null())
    }

    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    pub fn f32(&self, key: &str, default: f32, range: RangeInclusive<f32>) -> Result<f32, String> {
        let Some(v) = self.get(key) else { return Ok(default) };
        let n = v.as_f64().ok_or_else(|| format!("`{key}` must be a number"))? as f32;
        if n.is_finite() && range.contains(&n) {
            Ok(n)
        } else {
            Err(format!("`{key}` must be between {} and {}", range.start(), range.end()))
        }
    }

    pub fn i32(&self, key: &str, default: i32, range: RangeInclusive<i32>) -> Result<i32, String> {
        let Some(v) = self.get(key) else { return Ok(default) };
        let n = whole(v).ok_or_else(|| format!("`{key}` must be a whole number"))?;
        if n >= *range.start() as i64 && n <= *range.end() as i64 {
            Ok(n as i32)
        } else {
            Err(format!("`{key}` must be between {} and {}", range.start(), range.end()))
        }
    }

    pub fn u32(&self, key: &str, default: u32, range: RangeInclusive<u32>) -> Result<u32, String> {
        let Some(v) = self.get(key) else { return Ok(default) };
        let n = whole(v).ok_or_else(|| format!("`{key}` must be a whole number"))?;
        if n >= *range.start() as i64 && n <= *range.end() as i64 {
            Ok(n as u32)
        } else {
            Err(format!("`{key}` must be between {} and {}", range.start(), range.end()))
        }
    }

    pub fn bool(&self, key: &str, default: bool) -> Result<bool, String> {
        match self.get(key) {
            None => Ok(default),
            Some(v) => v.as_bool().ok_or_else(|| format!("`{key}` must be true or false")),
        }
    }

    pub fn str(&self, key: &str) -> Result<Option<&'a str>, String> {
        match self.get(key) {
            None => Ok(None),
            Some(v) => v.as_str().map(Some).ok_or_else(|| format!("`{key}` must be a string")),
        }
    }

    pub fn str_or(&self, key: &str, default: &'a str) -> Result<&'a str, String> {
        Ok(self.str(key)?.unwrap_or(default))
    }

    pub fn required_str(&self, key: &str) -> Result<&'a str, String> {
        self.str(key)?.ok_or_else(|| format!("Missing `{key}`"))
    }

    pub fn array(&self, key: &str) -> Result<Option<&'a [Value]>, String> {
        match self.get(key) {
            None => Ok(None),
            Some(v) => v.as_array().map(|a| Some(a.as_slice())).ok_or_else(|| format!("`{key}` must be an array")),
        }
    }

    /// Reads a color as `"#rrggbb"`, `"#rrggbbaa"`, `[r, g, b]` or `[r, g, b, a]`.
    pub fn color(&self, key: &str, default: Rgba8) -> Result<Rgba8, String> {
        match self.get(key) {
            None => Ok(default),
            Some(v) => parse_color(v).ok_or_else(|| format!("`{key}` must be a color such as \"#336699\" or [51, 102, 153]")),
        }
    }
}

fn whole(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0 && f.abs() < 9.0e15).map(|f| f as i64))
}

pub fn parse_color(v: &Value) -> Option<Rgba8> {
    if let Some(s) = v.as_str() {
        let hex = s.strip_prefix('#').unwrap_or(s);
        if !hex.is_ascii() || !(hex.len() == 6 || hex.len() == 8) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        let a = if hex.len() == 8 { byte(6)? } else { 255 };
        return Some(Rgba8::new(byte(0)?, byte(2)?, byte(4)?, a));
    }
    let a = v.as_array()?;
    if a.len() != 3 && a.len() != 4 {
        return None;
    }
    let byte = |i: usize| a[i].as_u64().filter(|n| *n <= 255).map(|n| n as u8);
    Some(Rgba8::new(byte(0)?, byte(1)?, byte(2)?, if a.len() == 4 { byte(3)? } else { 255 }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_have_defaults_types_and_ranges() {
        let v = json!({"n": 5, "f": 2.5, "s": "x", "b": true, "big": 900, "none": null, "c": "#336699", "bad": "é12345"});
        let p = Params(&v);
        assert_eq!(p.u32("n", 1, 0..=10), Ok(5));
        assert_eq!(p.u32("missing", 7, 0..=10), Ok(7));
        assert_eq!(p.u32("none", 7, 0..=10), Ok(7));
        assert!(p.u32("big", 1, 0..=10).is_err());
        assert!(p.i32("f", 0, -5..=5).is_err());
        assert_eq!(p.f32("f", 0.0, 0.0..=3.0), Ok(2.5));
        assert!(p.f32("s", 0.0, 0.0..=3.0).is_err());
        assert_eq!(p.bool("b", false), Ok(true));
        assert_eq!(p.color("c", Rgba8::black()), Ok(Rgba8::new(0x33, 0x66, 0x99, 255)));
        assert!(p.color("bad", Rgba8::black()).is_err());
        assert!(p.required_str("missing").is_err());
    }
}
