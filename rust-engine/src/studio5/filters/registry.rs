//! The filter registry: one description for each filter.
//!
//! The UI builds the filter dialog from the parameter list, so a new filter needs no UI code.
//! Commands, smart filters and previews also use the registry.
//!
//! [`FilterSpec`] has the fields that each filter must give. [`Traits`] has the optional
//! properties: old parameter names, the reach of the filter, a version for 32-bit pixels.
//! A filter without an entry uses [`Traits::DEFAULT`], which is always safe.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use serde_json::{Map, Value, json};

use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;
use crate::studio5::deep::DeepBuffer;
use crate::studio5::params::parse_color;
pub use crate::studio5::params::{ParamKind, ParamSpec, Unit};

/// The error text of a filter that stopped because the caller set the cancel flag.
pub const CANCELLED: &str = "The filter was cancelled";

/// The value of [`FilterContext::progress`] when a filter is complete.
pub const PROGRESS_DONE: u32 = 1000;

/// The area that the geometry of a filter refers to, for example the center of a twirl.
///
/// Pixel `(x, y)` of the image has the position `(x + frame.x, y + frame.y)` in an area of
/// `w` x `h` pixels. A region preview gives the filter a part of the layer, so the image does
/// not start at the origin of the area. A preview at a smaller scale can have a fraction here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A rectangle in image pixels. `x1` and `y1` are not part of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub x0: usize,
    pub y0: usize,
    pub x1: usize,
    pub y1: usize,
}

/// Data that a filter reads in addition to its parameters.
///
/// Use `..FilterContext::default()` for the fields that you do not set.
#[derive(Clone, Copy)]
pub struct FilterContext<'a> {
    pub foreground: Rgba8,
    pub background: Rgba8,
    /// Seed for noise. The same seed gives the same result.
    pub seed: u32,
    /// A second image, for example a displacement map or a texture.
    pub map: Option<&'a Surface>,
    /// The area for the geometry. `None` means the complete image.
    pub frame: Option<Frame>,
    /// The caller reads only this part of the result. A filter can leave the other pixels
    /// unchanged to save time. `None` means the complete image.
    pub window: Option<Window>,
    /// The filter stops and returns [`CANCELLED`] when this flag becomes true.
    pub cancel: Option<&'a AtomicBool>,
    /// A slow filter writes its progress here, from 0 to [`PROGRESS_DONE`].
    pub progress: Option<&'a AtomicU32>,
    /// True when channel values above 1 are valid, which is the case in 32-bit documents.
    pub hdr: bool,
}

impl Default for FilterContext<'_> {
    fn default() -> Self {
        Self {
            foreground: Rgba8::black(),
            background: Rgba8::white(),
            seed: 1,
            map: None,
            frame: None,
            window: None,
            cancel: None,
            progress: None,
            hdr: false,
        }
    }
}

impl FilterContext<'_> {
    /// The area for the geometry of an image with this size.
    pub fn frame_for(&self, w: usize, h: usize) -> Frame {
        self.frame.unwrap_or(Frame { x: 0.0, y: 0.0, w: w as f32, h: h as f32 })
    }

    /// The part of the result that the caller reads.
    pub fn window_for(&self, w: usize, h: usize) -> Window {
        match self.window {
            Some(r) => Window { x0: r.x0.min(w), y0: r.y0.min(h), x1: r.x1.min(w), y1: r.y1.min(h) },
            None => Window { x0: 0, y0: 0, x1: w, y1: h },
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    }

    /// Returns an error when the caller cancelled the filter.
    pub fn check(&self) -> Result<(), String> {
        if self.cancelled() { Err(CANCELLED.into()) } else { Ok(()) }
    }

    /// Reports the progress as a fraction from 0 to 1. The value never goes back.
    pub fn report(&self, fraction: f32) {
        if let Some(p) = self.progress {
            p.fetch_max((fraction.clamp(0.0, 1.0) * PROGRESS_DONE as f32) as u32, Ordering::Relaxed);
        }
    }

    /// The seed for this run: the parameter `seed` if the filter has one, and the context seed.
    pub fn seed_for(&self, v: &Values) -> u32 {
        if v.has("seed") { v.int("seed") as u32 } else { self.seed }
    }
}

pub type RunFn = fn(&Surface, &Values, &FilterContext) -> Result<Surface, String>;

/// A filter for pixels with 32-bit floating point channels.
pub type DeepRunFn = fn(&DeepBuffer, &Values, &FilterContext) -> Result<DeepBuffer, String>;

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

impl FilterSpec {
    /// The optional properties of this filter.
    pub fn traits(&self) -> &'static Traits {
        super::core::traits_of(self.id)
    }

    /// The version for pixels with 32-bit floating point channels, if the filter has one.
    pub fn run_deep(&self) -> Option<DeepRunFn> {
        self.traits().run_deep
    }

    /// Reads the parameter values from JSON. Accepts the old parameter names.
    pub fn values(&self, params: &Value) -> Result<Values, String> {
        // A list with a wrong type must not disappear without a message.
        for key in self.traits().lists {
            if params.get(key).is_some_and(|v| !v.is_null() && !v.is_array()) {
                return Err(format!("`{key}` must be a list"));
            }
        }
        let aliases = self.traits().aliases;
        if aliases.iter().all(|a| params.get(a.old).is_none_or(Value::is_null)) {
            return Values::from_json(self.params, params);
        }
        let mut p = params.clone();
        for a in aliases {
            let Some(old) = params.get(a.old).filter(|v| !v.is_null()) else { continue };
            if params.get(a.new).is_some_and(|v| !v.is_null()) {
                continue;
            }
            p[a.new] = match old.as_f64() {
                Some(n) if a.factor != 1.0 => json!(n * a.factor),
                _ => old.clone(),
            };
        }
        Values::from_json(self.params, &p).map_err(|e| {
            // Name the key that the caller used.
            let used = aliases.iter().find(|a| params.get(a.old).is_some() && e.contains(&format!("`{}`", a.new)));
            used.map_or(e.clone(), |a| format!("{e} (`{}` is the old name of `{}`)", a.old, a.new))
        })
    }

    /// The label without the character that announces a dialog.
    pub fn name(&self) -> &'static str {
        self.label.trim_end_matches('…')
    }
}

/// An old name of a parameter. The new value is the old value times `factor`.
#[derive(Clone, Copy, Debug)]
pub struct Alias {
    pub old: &'static str,
    pub new: &'static str,
    pub factor: f64,
}

impl Alias {
    pub const fn new(old: &'static str, new: &'static str) -> Self {
        Self { old, new, factor: 1.0 }
    }
}

/// How far the result at one pixel depends on other pixels of the image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// It depends on pixels at most this far away on each axis.
    Pixels(u32),
    /// It can depend on each pixel of the image.
    Full,
}

/// What the geometry of a filter refers to when a selection exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The complete layer.
    Layer,
    /// The bounds of the selection. The filter sees only the pixels in these bounds, for
    /// example a twirl that turns the selected area.
    Selection,
    /// The bounds of the selection, but the filter also reads pixels outside them, for
    /// example a radial blur around the center of the selection.
    SelectionBleed,
}

/// The second image that a filter wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapRequest {
    None,
    /// The pixels of another layer: a layer id, or 0 for the next pixel layer below. The
    /// filter gets the complete image of that layer.
    Layer(u32),
    /// The transparency of the active layer. This map and the maps below have the same size
    /// and position as the image.
    Transparency,
    LayerMask,
    /// A saved selection, by its number from 0.
    AlphaChannel(u32),
    /// The current selection. The filter gets no map when nothing is selected.
    Selection,
}

/// The optional properties of a filter.
#[derive(Clone, Copy)]
pub struct Traits {
    /// Old parameter names that callers still use.
    pub aliases: &'static [Alias],
    /// Keys of arrays and objects that the filter reads with [`Values::list`].
    pub lists: &'static [&'static str],
    pub reach: fn(&Values) -> Reach,
    pub scope: Scope,
    /// The filter moves content across the bounds of the layer, for example a blur.
    pub spreads: bool,
    /// The filter creates new content everywhere, for example clouds. The runner first
    /// extends the layer to the complete canvas.
    pub fills: bool,
    pub map: fn(&Values) -> MapRequest,
    pub run_deep: Option<DeepRunFn>,
}

impl Traits {
    /// Safe values for a filter with unknown properties.
    pub const DEFAULT: Traits = Traits {
        aliases: &[],
        lists: &[],
        reach: |_| Reach::Full,
        scope: Scope::Layer,
        spreads: false,
        fills: false,
        map: |_| MapRequest::None,
        run_deep: None,
    };

    /// For a filter that changes each pixel without its neighbors.
    pub const POINT: Traits = Traits { reach: |_| Reach::Pixels(0), ..Traits::DEFAULT };
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Val {
    Int(i32),
    /// An integer length after [`Values::scaled`]. It keeps the fraction.
    ScaledInt(f32),
    Float(f32),
    Bool(bool),
    Choice(usize),
    Color([u8; 3]),
}

/// The checked parameter values of one filter run.
#[derive(Clone, Debug, PartialEq)]
pub struct Values {
    vals: Vec<(&'static str, Unit, Val)>,
    /// Arrays and objects of the JSON parameters that no [`ParamSpec`] describes, for example
    /// the pins of a field blur.
    lists: Option<Arc<Map<String, Value>>>,
    scale: f32,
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
        let lists: Map<String, Value> = v
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, x)| (x.is_array() || x.is_object()) && !specs.iter().any(|s| s.key == k.as_str()))
            .map(|(k, x)| (k.clone(), x.clone()))
            .collect();
        Ok(Values { vals, lists: (!lists.is_empty()).then(|| Arc::new(lists)), scale: 1.0 })
    }

    /// The values for a preview image that is `scale` times the size of the original.
    pub fn scaled(&self, scale: f32) -> Values {
        let vals = self
            .vals
            .iter()
            .map(|&(k, u, v)| {
                let v = match (u, v) {
                    (Unit::Pixels, Val::Float(f)) => Val::Float(f * scale),
                    (Unit::Pixels, Val::Int(i)) => Val::ScaledInt(i as f32 * scale),
                    (Unit::Pixels, Val::ScaledInt(f)) => Val::ScaledInt(f * scale),
                    _ => v,
                };
                (k, u, v)
            })
            .collect();
        Values { vals, lists: self.lists.clone(), scale: self.scale * scale }
    }

    /// The product of all scale factors. Multiply the lengths in a list with it.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// An array or an object of the JSON parameters that no [`ParamSpec`] describes.
    pub fn list(&self, key: &str) -> Option<&Value> {
        self.lists.as_ref()?.get(key)
    }

    pub fn has(&self, key: &str) -> bool {
        self.find(key).is_some()
    }

    fn find(&self, key: &str) -> Option<Val> {
        self.vals.iter().find(|v| v.0 == key).map(|v| v.2)
    }

    pub fn int(&self, key: &str) -> i32 {
        match self.find(key) {
            Some(Val::Int(v)) => v,
            Some(Val::Float(v)) => v.round() as i32,
            // A small preview keeps an effect visible.
            Some(Val::ScaledInt(v)) if v != 0.0 && v.abs() < 1.0 => v.signum() as i32,
            Some(Val::ScaledInt(v)) => v.round() as i32,
            v => wrong(key, v),
        }
    }

    pub fn float(&self, key: &str) -> f32 {
        match self.find(key) {
            Some(Val::Float(v) | Val::ScaledInt(v)) => v,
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

    /// The values as JSON parameters, with the defaults of the missing keys.
    pub fn to_json(&self, specs: &[ParamSpec]) -> Value {
        let mut out = Map::new();
        for &(key, _, val) in &self.vals {
            let v = match val {
                Val::Int(v) => json!(v),
                Val::Float(v) | Val::ScaledInt(v) => json!((v as f64 * 1e4).round() / 1e4),
                Val::Bool(v) => json!(v),
                Val::Color(v) => json!(format!("#{:02x}{:02x}{:02x}", v[0], v[1], v[2])),
                Val::Choice(v) => match specs.iter().find(|s| s.key == key).map(|s| s.kind) {
                    Some(ParamKind::Choice { options, .. }) => json!(options.get(v)),
                    _ => json!(v),
                },
            };
            out.insert(key.to_string(), v);
        }
        for (k, v) in self.lists.iter().flat_map(|l| l.iter()) {
            out.insert(k.clone(), v.clone());
        }
        Value::Object(out)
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

    #[test]
    fn scaled_integers_keep_the_fraction_and_the_product_of_the_scales() {
        let v = Values::from_json(SPECS, &json!({"radius": 5})).unwrap().scaled(0.5).scaled(0.5);
        assert_eq!((v.float("radius"), v.int("radius"), v.scale()), (1.25, 1, 0.25));
        assert_eq!(Values::from_json(SPECS, &json!({"radius": 0})).unwrap().scaled(0.5).int("radius"), 0);
    }

    #[test]
    fn lists_stay_available_and_the_json_form_is_complete() {
        let v = Values::from_json(SPECS, &json!({"pins": [[1, 2]], "typo": 3, "mode": "hard"})).unwrap();
        assert_eq!(v.list("pins"), Some(&json!([[1, 2]])));
        assert_eq!(v.list("typo"), None);
        let j = v.to_json(SPECS);
        assert_eq!(j, json!({"radius": 4, "amount": 50.0, "mode": "hard", "tint": "#010203", "wrap": false, "pins": [[1, 2]]}));
        assert_eq!(Values::from_json(SPECS, &j).unwrap(), v, "the JSON form gives the same values again");
    }

    #[test]
    fn progress_never_goes_back_and_cancel_gives_an_error() {
        let (cancel, progress) = (AtomicBool::new(false), AtomicU32::new(0));
        let ctx = FilterContext { cancel: Some(&cancel), progress: Some(&progress), ..Default::default() };
        ctx.report(0.5);
        ctx.report(0.2);
        assert_eq!(progress.load(Ordering::Relaxed), 500);
        assert!(ctx.check().is_ok());
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(ctx.check(), Err(CANCELLED.to_string()));
    }
}
