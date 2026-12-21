//! Typed access to the JSON parameters of a command, and the description of parameters.
//!
//! [`Params`] reads values. A missing key gives the default value. A value of the wrong type
//! or outside the range gives an error that names the key, so a caller sees the mistake.
//!
//! [`ParamSpec`] describes one parameter. The UI builds a dialog from these descriptions, and
//! the MCP server and the CLI show them in the command list.

use std::ops::RangeInclusive;

use serde_json::{Value, json};

use crate::rt_core::color::Rgba8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParamKind {
    Int {
        min: i32,
        max: i32,
        default: i32,
    },
    Float {
        min: f32,
        max: f32,
        default: f32,
    },
    Bool {
        default: bool,
    },
    /// The value is one of `options`, as text in JSON.
    Choice {
        options: &'static [&'static str],
        default: usize,
    },
    Color {
        default: [u8; 3],
    },
    Text {
        default: &'static str,
    },
    /// A file path. `save` is true for an output file. `extensions` is empty for a folder.
    File {
        extensions: &'static [&'static str],
        save: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    None,
    /// A length in image pixels. A preview at a smaller scale multiplies it by the scale.
    Pixels,
    Percent,
    Degrees,
}

/// The description of one command parameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamSpec {
    /// JSON key in camelCase.
    pub key: &'static str,
    pub label: &'static str,
    pub unit: Unit,
    pub kind: ParamKind,
}

impl ParamSpec {
    pub const fn int(key: &'static str, label: &'static str, unit: Unit, min: i32, max: i32, default: i32) -> Self {
        Self { key, label, unit, kind: ParamKind::Int { min, max, default } }
    }

    pub const fn float(key: &'static str, label: &'static str, unit: Unit, min: f32, max: f32, default: f32) -> Self {
        Self { key, label, unit, kind: ParamKind::Float { min, max, default } }
    }

    pub const fn bool(key: &'static str, label: &'static str, default: bool) -> Self {
        Self { key, label, unit: Unit::None, kind: ParamKind::Bool { default } }
    }

    pub const fn choice(key: &'static str, label: &'static str, options: &'static [&'static str], default: usize) -> Self {
        Self { key, label, unit: Unit::None, kind: ParamKind::Choice { options, default } }
    }

    pub const fn color(key: &'static str, label: &'static str, default: [u8; 3]) -> Self {
        Self { key, label, unit: Unit::None, kind: ParamKind::Color { default } }
    }

    pub const fn text(key: &'static str, label: &'static str, default: &'static str) -> Self {
        Self { key, label, unit: Unit::None, kind: ParamKind::Text { default } }
    }

    pub const fn file(key: &'static str, label: &'static str, extensions: &'static [&'static str], save: bool) -> Self {
        Self { key, label, unit: Unit::None, kind: ParamKind::File { extensions, save } }
    }

    /// The default value in JSON. A file parameter has no default value.
    pub fn default_json(&self) -> Value {
        match self.kind {
            ParamKind::Int { default, .. } => json!(default),
            ParamKind::Float { default, .. } => json!((default as f64 * 1e4).round() / 1e4),
            ParamKind::Bool { default } => json!(default),
            ParamKind::Choice { options, default } => json!(options[default]),
            ParamKind::Color { default } => json!(default),
            ParamKind::Text { default } => json!(default),
            ParamKind::File { .. } => Value::Null,
        }
    }

    /// The parameter as a JSON Schema property.
    pub fn json_schema(&self) -> Value {
        let mut v = match self.kind {
            ParamKind::Int { min, max, .. } => json!({"type": "integer", "minimum": min, "maximum": max}),
            ParamKind::Float { min, max, .. } => json!({"type": "number", "minimum": min, "maximum": max}),
            ParamKind::Bool { .. } => json!({"type": "boolean"}),
            ParamKind::Choice { options, .. } => json!({"type": "string", "enum": options}),
            ParamKind::Color { .. } => json!({"type": ["string", "array"], "description": "\"#rrggbb\" or [r, g, b]"}),
            ParamKind::Text { .. } => json!({"type": "string"}),
            ParamKind::File { save, .. } => json!({"type": "string", "description": if save { "Output path" } else { "Input path" }}),
        };
        v["title"] = json!(self.label);
        if !matches!(self.kind, ParamKind::File { .. }) {
            v["default"] = self.default_json();
        }
        v
    }
}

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
        if n.is_finite() && range.contains(&n) { Ok(n) } else { Err(format!("`{key}` must be between {} and {}", range.start(), range.end())) }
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

    #[test]
    fn a_description_gives_the_default_value_and_the_schema() {
        let s = ParamSpec::int("radius", "Radius", Unit::Pixels, 1, 9, 3);
        assert_eq!(s.json_schema(), json!({"type": "integer", "minimum": 1, "maximum": 9, "default": 3, "title": "Radius"}));
        assert_eq!(ParamSpec::choice("m", "M", &["a", "b"], 1).default_json(), json!("b"));
        assert!(ParamSpec::file("path", "File", &["obj"], false).json_schema().get("default").is_none());
    }
}
