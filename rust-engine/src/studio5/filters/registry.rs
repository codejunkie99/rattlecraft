//! The filter registry: one description for each filter.
//!
//! The UI builds the filter dialog from the parameter list, so a new filter needs no UI code.
//! Commands, smart filters and previews also use the registry.

use serde_json::Value;

use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;
use crate::studio5::params::parse_color;
pub use crate::studio5::params::{ParamKind, ParamSpec, Unit};

/// Data that a filter reads in addition to its parameters.
#[derive(Clone, Copy)]
pub struct FilterContext<'a> {
    pub foreground: Rgba8,
    pub background: Rgba8,
    /// Seed for noise. The same seed gives the same result.
    pub seed: u32,
    /// A second image, for example a displacement map or a texture.
    pub map: Option<&'a Surface>,
}

impl Default for FilterContext<'_> {
    fn default() -> Self {
        Self { foreground: Rgba8::black(), background: Rgba8::white(), seed: 1, map: None }
    }
}

pub type RunFn = fn(&Surface, &Values, &FilterContext) -> Result<Surface, String>;

#[derive(Clone, Copy)]
pub struct FilterSpec {
    /// Command id, for example `filter.blur.gaussianBlur`.
    pub id: &'static str,
    pub label: &'static str,
    /// Submenu, for example `Blur`.
    pub category: &'static str,
    pub description: &'static str,
    pub params: &'static [ParamSpec],
    /// Returns a new image. The size stays the same unless the description says otherwise.
    pub run: RunFn,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Val {
    Int(i32),
    Float(f32),
    Bool(bool),
    Choice(usize),
    Color([u8; 3]),
}

/// The checked parameter values of one filter run.
#[derive(Clone, Debug, PartialEq)]
pub struct Values {
    vals: Vec<(&'static str, Unit, Val)>,
}

impl Values {
    /// Reads the values from JSON. A missing key gives the default value. A wrong type or a
    /// value outside the range gives an error.
    pub fn from_json(specs: &'static [ParamSpec], v: &Value) -> Result<Values, String> {
        let mut vals = Vec::with_capacity(specs.len());
        for s in specs {
            let given = v.get(s.key).filter(|x| !x.is_null());
            let key = s.key;
            let val = match s.kind {
                ParamKind::Int { min, max, default } => Val::Int(match given {
                    None => default,
                    Some(x) => {
                        let n = x.as_f64().filter(|f| f.fract() == 0.0).ok_or_else(|| format!("`{key}` must be a whole number"))?;
                        if n < min as f64 || n > max as f64 {
                            return Err(format!("`{key}` must be between {min} and {max}"));
                        }
                        n as i32
                    }
                }),
                ParamKind::Float { min, max, default } => Val::Float(match given {
                    None => default,
                    Some(x) => {
                        let n = x.as_f64().ok_or_else(|| format!("`{key}` must be a number"))? as f32;
                        if !(min..=max).contains(&n) {
                            return Err(format!("`{key}` must be between {min} and {max}"));
                        }
                        n
                    }
                }),
                ParamKind::Bool { default } => Val::Bool(match given {
                    None => default,
                    Some(x) => x.as_bool().ok_or_else(|| format!("`{key}` must be true or false"))?,
                }),
                ParamKind::Choice { options, default } => Val::Choice(match given {
                    None => default,
                    Some(x) => x
                        .as_str()
                        .and_then(|t| options.iter().position(|o| o.eq_ignore_ascii_case(t)))
                        .ok_or_else(|| format!("`{key}` must be one of: {}", options.join(", ")))?,
                }),
                ParamKind::Color { default } => Val::Color(match given {
                    None => default,
                    Some(x) => parse_color(x).map(|c| [c.r, c.g, c.b]).ok_or_else(|| format!("`{key}` must be a color such as \"#336699\""))?,
                }),
                ParamKind::Text { .. } | ParamKind::File { .. } => {
                    return Err(format!("`{key}`: a filter cannot have a text or file parameter"));
                }
            };
            vals.push((key, s.unit, val));
        }
        Ok(Values { vals })
    }

    /// The values for a preview image that is `scale` times the size of the original.
    pub fn scaled(&self, scale: f32) -> Values {
        let vals = self
            .vals
            .iter()
            .map(|&(k, u, v)| {
                let v = match (u, v) {
                    (Unit::Pixels, Val::Float(f)) => Val::Float(f * scale),
                    (Unit::Pixels, Val::Int(i)) if i != 0 => {
                        let n = (i as f32 * scale).round() as i32;
                        Val::Int(if n == 0 { i.signum() } else { n })
                    }
                    _ => v,
                };
                (k, u, v)
            })
            .collect();
        Values { vals }
    }

    fn find(&self, key: &str) -> Option<Val> {
        self.vals.iter().find(|v| v.0 == key).map(|v| v.2)
    }

    pub fn int(&self, key: &str) -> i32 {
        match self.find(key) {
            Some(Val::Int(v)) => v,
            Some(Val::Float(v)) => v.round() as i32,
            v => wrong(key, v),
        }
    }

    pub fn float(&self, key: &str) -> f32 {
        match self.find(key) {
            Some(Val::Float(v)) => v,
            Some(Val::Int(v)) => v as f32,
            v => wrong(key, v),
        }
    }

    pub fn bool(&self, key: &str) -> bool {
        match self.find(key) {
            Some(Val::Bool(v)) => v,
            v => wrong(key, v),
        }
    }

    /// The index in the option list.
    pub fn choice(&self, key: &str) -> usize {
        match self.find(key) {
            Some(Val::Choice(v)) => v,
            v => wrong(key, v),
        }
    }

    pub fn color(&self, key: &str) -> [u8; 3] {
        match self.find(key) {
            Some(Val::Color(v)) => v,
            v => wrong(key, v),
        }
    }
}

/// A filter asked for a key that is not in its own parameter list. This is an error in the
/// filter code. The registry test runs each filter once and finds it.
fn wrong<T: Default>(key: &str, v: Option<Val>) -> T {
    debug_assert!(false, "the filter has no parameter `{key}` of this type: {v:?}");
    T::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SPECS: &[ParamSpec] = &[
        ParamSpec::int("radius", "Radius", Unit::Pixels, 0, 100, 4),
        ParamSpec::float("amount", "Amount", Unit::Percent, 0.0, 200.0, 50.0),
        ParamSpec::choice("mode", "Mode", &["soft", "hard"], 0),
        ParamSpec::color("tint", "Tint", [1, 2, 3]),
        ParamSpec::bool("wrap", "Wrap", false),
    ];

    #[test]
    fn values_check_types_and_ranges_and_scale_only_lengths() {
        let v = Values::from_json(SPECS, &json!({"radius": 20, "mode": "Hard", "tint": "#ff0000"})).unwrap();
        assert_eq!((v.int("radius"), v.float("amount"), v.choice("mode")), (20, 50.0, 1));
        assert_eq!((v.color("tint"), v.bool("wrap")), ([255, 0, 0], false));
        let half = v.scaled(0.5);
        assert_eq!((half.int("radius"), half.float("amount")), (10, 50.0));
        assert_eq!(v.scaled(0.001).int("radius"), 1, "a small preview keeps an effect visible");
        for bad in [json!({"radius": 101}), json!({"radius": 1.5}), json!({"mode": "x"}), json!({"amount": "9"}), json!({"wrap": 1})] {
            assert!(Values::from_json(SPECS, &bad).is_err(), "{bad}");
        }
    }
}
