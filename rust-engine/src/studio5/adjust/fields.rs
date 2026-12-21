//! The flat parameters of each adjustment type: names, ranges and defaults for dialogs and
//! commands, and their place in the model.
//!
//! A model has a nested JSON form. A dialog and a command need a flat list. Each [`Field`]
//! connects one flat key with one place in the nested form, so one function reads and one
//! function writes the parameters of all types.

use std::sync::{Arc, LazyLock};

use serde_json::{Map, Value, json};

use super::model::{Adjustment, CUSTOM, Curve, PHOTO_FILTERS, SELECTIVE_RANGES, TYPES};
use super::{looks, lut};
use crate::io_policy::IoPolicy;
use crate::studio5::params::{ParamKind, ParamSpec, Params, Unit, parse_color};

/// One flat parameter.
pub struct Field {
    pub spec: ParamSpec,
    /// JSON pointer in the model. It is empty for a parameter that [`apply`] handles separately.
    path: &'static str,
}

/// Adds text that lives as long as the program. The tables below are made only once.
fn text(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn field(spec: ParamSpec, path: impl Into<String>) -> Field {
    Field { spec, path: text(path.into()) }
}

fn int(key: String, label: String, unit: Unit, range: (i32, i32, i32), path: String) -> Field {
    field(ParamSpec::int(text(key), text(label), unit, range.0, range.1, range.2), path)
}

/// `redGamma` from `red` and `gamma`. An empty prefix keeps the second part.
fn key(prefix: &str, name: &str) -> String {
    match (prefix, name.get(..1), name.get(1..)) {
        ("", _, _) | (_, None, _) | (_, _, None) => format!("{prefix}{name}"),
        (_, Some(first), Some(rest)) => format!("{prefix}{}{rest}", first.to_ascii_uppercase()),
    }
}

/// `Red: gamma` from `red` and `Gamma`.
fn label(prefix: &str, name: &str) -> String {
    match prefix {
        "" => name.to_string(),
        p => format!("{}: {}", key(" ", p).trim(), name.to_lowercase()),
    }
}

pub const CHANNEL_KEYS: [&str; 4] = ["", "red", "green", "blue"];
/// The keys of the six color ranges of Hue/Saturation.
pub const HUE_KEYS: [&str; 6] = ["reds", "yellows", "greens", "cyans", "blues", "magentas"];

/// Names and labels of the region sliders for a simple Curves dialog.
const REGIONS: [(&str, &str); 3] = [("shadows", "Shadows"), ("midtones", "Midtones"), ("highlights", "Highlights")];

fn build(kind: &str) -> Vec<Field> {
    use Unit::{Degrees, None as Plain, Percent};
    let mut f = Vec::new();
    match kind {
        "brightnessContrast" => {
            f.push(field(ParamSpec::int("brightness", "Brightness", Plain, -150, 150, 0), "/brightness"));
            f.push(field(ParamSpec::int("contrast", "Contrast", Plain, -100, 100, 0), "/contrast"));
            f.push(field(ParamSpec::bool("useLegacy", "Use legacy", false), "/useLegacy"));
        }
        "levels" => {
            for (i, p) in CHANNEL_KEYS.iter().enumerate() {
                let at = |name: &str| format!("/channels/{i}/{name}");
                f.push(int(key(p, "inputBlack"), label(p, "Input black"), Plain, (0, 253, 0), at("inputBlack")));
                let gamma = ParamSpec::float(text(key(p, "gamma")), text(label(p, "Gamma")), Plain, 0.1, 9.99, 1.0);
                f.push(field(gamma, at("gamma")));
                f.push(int(key(p, "inputWhite"), label(p, "Input white"), Plain, (2, 255, 255), at("inputWhite")));
                f.push(int(key(p, "outputBlack"), label(p, "Output black"), Plain, (0, 255, 0), at("outputBlack")));
                f.push(int(key(p, "outputWhite"), label(p, "Output white"), Plain, (0, 255, 255), at("outputWhite")));
            }
        }
        "curves" => {
            for (k, l) in REGIONS {
                f.push(field(ParamSpec::int(k, l, Plain, -100, 100, 0), ""));
            }
            f.push(field(ParamSpec::int("blackPoint", "Black point", Plain, 0, 254, 0), ""));
            f.push(field(ParamSpec::int("whitePoint", "White point", Plain, 1, 255, 255), ""));
            f.push(field(ParamSpec::choice("interpolation", "Interpolation", &["natural", "monotone"], 0), "/interpolation"));
        }
        "exposure" => {
            f.push(field(ParamSpec::float("exposure", "Exposure", Plain, -20.0, 20.0, 0.0), "/exposure"));
            f.push(field(ParamSpec::float("offset", "Offset", Plain, -0.5, 0.5, 0.0), "/offset"));
            f.push(field(ParamSpec::float("gamma", "Gamma correction", Plain, 0.01, 9.99, 1.0), "/gamma"));
        }
        "vibrance" => {
            f.push(field(ParamSpec::int("vibrance", "Vibrance", Plain, -100, 100, 0), "/vibrance"));
            f.push(field(ParamSpec::int("saturation", "Saturation", Plain, -100, 100, 0), "/saturation"));
            f.push(field(ParamSpec::int("skinProtection", "Skin tone protection", Percent, 0, 100, 50), "/skinProtection"));
        }
        "hueSaturation" => {
            f.push(field(ParamSpec::int("hue", "Hue", Degrees, -180, 180, 0), "/hue"));
            f.push(field(ParamSpec::int("saturation", "Saturation", Plain, -100, 100, 0), "/saturation"));
            f.push(field(ParamSpec::int("lightness", "Lightness", Plain, -100, 100, 0), "/lightness"));
            f.push(field(ParamSpec::bool("colorize", "Colorize", false), "/colorize"));
            f.push(field(ParamSpec::int("colorizeHue", "Colorize: hue", Degrees, 0, 360, 0), "/colorizeHue"));
            f.push(field(ParamSpec::int("colorizeSaturation", "Colorize: saturation", Plain, 0, 100, 25), "/colorizeSaturation"));
            f.push(field(ParamSpec::int("colorizeLightness", "Colorize: lightness", Plain, -100, 100, 0), "/colorizeLightness"));
            for (i, p) in HUE_KEYS.iter().enumerate() {
                let at = |name: &str| format!("/ranges/{i}/{name}");
                f.push(int(key(p, "hue"), label(p, "Hue"), Degrees, (-180, 180, 0), at("hue")));
                f.push(int(key(p, "saturation"), label(p, "Saturation"), Plain, (-100, 100, 0), at("saturation")));
                f.push(int(key(p, "lightness"), label(p, "Lightness"), Plain, (-100, 100, 0), at("lightness")));
                let names = [("falloffStart", "Falloff start"), ("start", "Range start"), ("end", "Range end"), ("falloffEnd", "Falloff end")];
                for (b, (k, l)) in names.iter().enumerate() {
                    let default = super::model::HUE_BOUNDS[i][b];
                    f.push(int(key(p, k), label(p, l), Degrees, (0, 360, default), at(&format!("bounds/{b}"))));
                }
            }
        }
        "colorBalance" => {
            for (p, _) in REGIONS {
                for (i, (k, l)) in
                    [("cyanRed", "Cyan to red"), ("magentaGreen", "Magenta to green"), ("yellowBlue", "Yellow to blue")].iter().enumerate()
                {
                    f.push(int(key(p, k), label(p, l), Plain, (-100, 100, 0), format!("/{p}/{i}")));
                }
            }
            f.push(field(ParamSpec::bool("preserveLuminosity", "Preserve luminosity", true), "/preserveLuminosity"));
        }
        "blackAndWhite" => {
            for (p, default) in HUE_KEYS.iter().zip([40, 60, 40, 60, 20, 80]) {
                f.push(int(p.to_string(), key(" ", p).trim().into(), Percent, (-200, 300, default), format!("/{p}")));
            }
            f.push(field(ParamSpec::bool("tint", "Tint", false), "/tint"));
            f.push(field(ParamSpec::color("tintColor", "Tint color", [225, 211, 179]), "/tintColor"));
        }
        "photoFilter" => {
            static NAMES: LazyLock<Vec<&'static str>> = LazyLock::new(|| PHOTO_FILTERS.iter().map(|f| f.0).chain([CUSTOM]).collect());
            f.push(field(ParamSpec::choice("filter", "Filter", &NAMES, 0), "/filter"));
            f.push(field(ParamSpec::color("color", "Color", PHOTO_FILTERS[0].1), "/color"));
            f.push(field(ParamSpec::int("density", "Density", Percent, 1, 100, 25), "/density"));
            f.push(field(ParamSpec::bool("preserveLuminosity", "Preserve luminosity", true), "/preserveLuminosity"));
        }
        "channelMixer" => {
            f.push(field(ParamSpec::bool("monochrome", "Monochrome", false), "/monochrome"));
            for (row, values) in [("red", [100, 0, 0, 0]), ("green", [0, 100, 0, 0]), ("blue", [0, 0, 100, 0]), ("gray", [40, 40, 20, 0])] {
                for (i, name) in ["Red", "Green", "Blue", "Constant"].iter().enumerate() {
                    f.push(int(key(row, name), label(row, name), Percent, (-200, 200, values[i]), format!("/{row}/{i}")));
                }
            }
        }
        "colorLookup" => {
            static NAMES: LazyLock<Vec<&'static str>> = LazyLock::new(|| looks::ALL.iter().map(|l| l.name).collect());
            f.push(field(ParamSpec::choice("look", "Look", &NAMES, 0), "/look"));
            f.push(field(ParamSpec::file("file", "3D LUT file", lut::EXTENSIONS, false), ""));
            f.push(field(ParamSpec::bool("dither", "Dither", false), "/dither"));
        }
        "posterize" => f.push(field(ParamSpec::int("levels", "Levels", Plain, 2, 255, 4), "/levels")),
        "threshold" => f.push(field(ParamSpec::int("level", "Threshold level", Plain, 1, 255, 128), "/level")),
        "gradientMap" => {
            f.push(field(ParamSpec::color("dark", "Color of the shadows", [0; 3]), ""));
            f.push(field(ParamSpec::color("light", "Color of the highlights", [255; 3]), ""));
            f.push(field(ParamSpec::int("smoothness", "Smoothness", Percent, 0, 100, 100), "/gradient/smoothness"));
            f.push(field(ParamSpec::choice("method", "Method", &["classic", "perceptual", "linear"], 0), "/method"));
            f.push(field(ParamSpec::bool("reverse", "Reverse", false), "/reverse"));
            f.push(field(ParamSpec::bool("dither", "Dither", false), "/dither"));
        }
        "selectiveColor" => {
            f.push(field(ParamSpec::choice("method", "Method", &["relative", "absolute"], 0), "/method"));
            for (r, p) in SELECTIVE_RANGES.iter().enumerate() {
                for (i, ink) in ["Cyan", "Magenta", "Yellow", "Black"].iter().enumerate() {
                    f.push(int(key(p, ink), label(p, ink), Percent, (-100, 100, 0), format!("/ranges/{r}/{i}")));
                }
            }
        }
        _ => {}
    }
    f
}

struct Table {
    fields: Vec<Field>,
    specs: Vec<ParamSpec>,
}

static TABLES: LazyLock<Vec<Table>> = LazyLock::new(|| {
    let table = |(k, _): &(&str, &str)| {
        let fields = build(k);
        Table { specs: fields.iter().map(|f| f.spec).collect(), fields }
    };
    TYPES.iter().map(table).collect()
});

fn table(kind: &str) -> Option<&'static Table> {
    TYPES.iter().position(|t| t.0 == kind).map(|i| &TABLES[i])
}

/// The flat parameters of a type, for example `levels`.
pub fn fields(kind: &str) -> &'static [Field] {
    table(kind).map_or(&[], |t| &t.fields)
}

/// The descriptions for the dialog of a type.
pub fn specs(kind: &str) -> &'static [ParamSpec] {
    table(kind).map_or(&[], |t| &t.specs)
}

/// The JSON form without the lookup table, which is large and has no flat parameter.
fn light(a: &Adjustment) -> Value {
    let v = match a {
        Adjustment::ColorLookup(l) if l.table.is_some() => {
            let mut l = l.clone();
            l.table = None;
            serde_json::to_value(Adjustment::ColorLookup(l))
        }
        _ => serde_json::to_value(a),
    };
    v.unwrap_or(Value::Null)
}

/// Gives an error that names the first value outside its range.
pub fn check_ranges(a: &Adjustment) -> Result<(), String> {
    let v = light(a);
    for f in fields(a.key()).iter().filter(|f| !f.path.is_empty()) {
        if let Some(x) = v.pointer(f.path) {
            read(&f.spec, x)?;
        }
    }
    Ok(())
}

/// Checks one value and gives it the normal form for the model.
fn read(spec: &ParamSpec, v: &Value) -> Result<Value, String> {
    let one = json!({ spec.key: v });
    let p = Params(&one);
    Ok(match spec.kind {
        ParamKind::Int { min, max, default } => json!(p.i32(spec.key, default, min..=max)?),
        ParamKind::Float { min, max, default } => json!(p.f32(spec.key, default, min..=max)?),
        ParamKind::Bool { default } => json!(p.bool(spec.key, default)?),
        ParamKind::Choice { options, .. } => {
            let given = v.as_str().ok_or_else(|| format!("`{}` must be a string", spec.key))?;
            let found = options.iter().find(|o| o.eq_ignore_ascii_case(given));
            json!(found.ok_or_else(|| format!("`{}` must be one of: {}", spec.key, options.join(", ")))?)
        }
        ParamKind::Color { default } => {
            let [r, g, b] = default;
            let c = p.color(spec.key, crate::rt_core::color::Rgba8::new(r, g, b, 255))?;
            json!([c.r, c.g, c.b])
        }
        ParamKind::Text { .. } | ParamKind::File { .. } => json!(p.str(spec.key)?),
    })
}

/// All flat parameters with their present values, for a dialog or a properties panel.
pub fn flat(a: &Adjustment) -> Map<String, Value> {
    let v = light(a);
    let mut out = Map::new();
    for f in fields(a.key()) {
        let value = match (f.path, a) {
            ("", Adjustment::GradientMap(g)) if f.spec.key == "dark" => json!(g.gradient.colors.first().map(|s| s.color)),
            ("", Adjustment::GradientMap(g)) if f.spec.key == "light" => json!(g.gradient.colors.last().map(|s| s.color)),
            ("", Adjustment::ColorLookup(l)) => json!(l.file),
            ("", _) => f.spec.default_json(),
            (path, _) => v.pointer(path).cloned().unwrap_or(Value::Null),
        };
        // A 32-bit number such as 0.1 has many digits in 64 bits. Four digits are enough here.
        let value = match (f.spec.kind, value.as_f64()) {
            (ParamKind::Float { .. }, Some(n)) => json!((n * 1e4).round() / 1e4),
            _ => value,
        };
        out.insert(f.spec.key.to_string(), value);
    }
    out
}

/// How [`apply`] reads the parameters of a command.
#[derive(Clone, Copy, Default)]
pub struct Options {
    /// Ignores a value that is equal to its default. A dialog sends all its values, and a value
    /// that the user did not change must not replace the value of a preset.
    pub skip_defaults: bool,
}

/// Changes a model with the parameters of a command. It accepts the flat keys, the keys of the
/// nested JSON form, and the names that older versions used. Returns the keys that it used.
/// After an error, the model has no change.
pub fn apply(a: &mut Adjustment, params: &Value, io: &IoPolicy, options: Options) -> Result<Vec<String>, String> {
    let Some(given) = params.as_object() else {
        return if params.is_null() { Ok(Vec::new()) } else { Err("The parameters must be a JSON object".into()) };
    };
    let kind = a.key();
    let mut next = a.clone();
    let mut used: Vec<String> = Vec::new();
    if let Some(m) = given.get("model").filter(|m| !m.is_null()) {
        next = Adjustment::from_json(m)?;
        if next.key() != kind {
            return Err(format!("`model` has the type {}, but the adjustment is {kind}", next.key()));
        }
        used.push("model".into());
    }
    let (values, old_keys) = modern_names(kind, given)?;
    used.extend(old_keys);

    let mut v = light(&next);
    let mut special: Vec<(&'static str, Value)> = Vec::new();
    for (k, x) in values.iter().filter(|(_, x)| !x.is_null()) {
        if let Some(f) = fields(kind).iter().find(|f| f.spec.key == k) {
            let x = read(&f.spec, x)?;
            used.push(k.clone());
            if options.skip_defaults && x == read(&f.spec, &f.spec.default_json()).unwrap_or(Value::Null) {
                continue;
            }
            if f.path.is_empty() {
                special.push((f.spec.key, x));
            } else if let Some(place) = v.pointer_mut(f.path) {
                *place = x;
                if k == "filter" || k == "color" {
                    special.push((f.spec.key, Value::Null));
                }
            }
        } else if let Some(path) = nested_path(kind, k) {
            set_nested(&mut v, path, colors_as_lists(x.clone()));
            used.push(k.clone());
        } else if k != "type" && v.get(k).is_some() {
            v[k.as_str()] = x.clone();
            used.push(k.clone());
        }
    }
    let table = match &next {
        Adjustment::ColorLookup(l) => l.table.clone(),
        _ => None,
    };
    next = serde_json::from_value(v).map_err(|e| format!("The parameters are not valid: {e}"))?;
    if let Adjustment::ColorLookup(l) = &mut next {
        l.table = l.table.take().or(table);
    }
    finish(&mut next, &special, &values, io)?;
    next.validate()?;
    *a = next;
    Ok(used)
}

/// Keys for lists of points and stops.
fn nested_path(kind: &str, k: &str) -> Option<&'static str> {
    Some(match (kind, k) {
        ("curves", "points") => "/channels/0/points",
        ("curves", "redPoints") => "/channels/1/points",
        ("curves", "greenPoints") => "/channels/2/points",
        ("curves", "bluePoints") => "/channels/3/points",
        ("curves", "pencil") => "/channels/0/pencil",
        ("curves", "redPencil") => "/channels/1/pencil",
        ("curves", "greenPencil") => "/channels/2/pencil",
        ("curves", "bluePencil") => "/channels/3/pencil",
        ("gradientMap", "stops") => "/gradient/colors",
        ("gradientMap", "opacityStops") => "/gradient/opacities",
        _ => return None,
    })
}

fn set_nested(v: &mut Value, path: &str, x: Value) {
    let Some((parent, name)) = path.rsplit_once('/') else { return };
    if let Some(Value::Object(m)) = v.pointer_mut(parent) {
        // New points replace pencil values. Without this, the points would have no effect.
        if name == "points" {
            m.remove("pencil");
        }
        m.insert(name.to_string(), x);
    }
}

/// Changes the colors of gradient stops from "#rrggbb" to [r, g, b].
fn colors_as_lists(mut v: Value) -> Value {
    for stop in v.as_array_mut().into_iter().flatten() {
        if let Some(c) = stop.get("color").filter(|c| c.is_string()).and_then(parse_color) {
            stop["color"] = json!([c.r, c.g, c.b]);
        }
    }
    v
}

/// The parameters that depend on each other.
fn finish(a: &mut Adjustment, special: &[(&str, Value)], values: &Map<String, Value>, io: &IoPolicy) -> Result<(), String> {
    let get = |k: &str| special.iter().find(|s| s.0 == k).map(|s| &s.1);
    match a {
        Adjustment::PhotoFilter(p) => {
            let named = PHOTO_FILTERS.iter().find(|f| f.0 == p.filter);
            // A dialog always sends a color. Its default color does not replace a chosen filter.
            let name_wins = get("filter").is_some() && p.color == PHOTO_FILTERS[0].1 && p.filter != CUSTOM;
            if get("color").is_some() && !name_wins {
                // A color of its own wins over the name.
                if named.is_none_or(|f| f.1 != p.color) {
                    p.filter = PHOTO_FILTERS.iter().find(|f| f.1 == p.color).map_or(CUSTOM, |f| f.0).into();
                }
            } else if let (Some(_), Some(f)) = (get("filter"), named) {
                p.color = f.1;
            }
        }
        Adjustment::ColorLookup(l) => {
            let file = get("file").and_then(Value::as_str).filter(|f| !f.is_empty() && *f != l.file);
            if let Some(path) = file {
                let bytes = io.read(path)?;
                l.table = Some(Arc::new(lut::parse(path, &bytes).map_err(|e| format!("Cannot use {path}: {e}"))?));
                l.file = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
                l.look = looks::NONE.into();
            } else if values.get("look").is_some_and(|v| !v.is_null()) && l.look != looks::NONE {
                // A new look replaces the table of a file.
                l.table = None;
                l.file = String::new();
            }
        }
        Adjustment::GradientMap(g) => {
            let color = |v: &Value| parse_color(v).map(|c| [c.r, c.g, c.b]);
            if let (Some(c), Some(s)) = (get("dark").and_then(color), g.gradient.colors.first_mut()) {
                s.color = c;
            }
            if let (Some(c), Some(s)) = (get("light").and_then(color), g.gradient.colors.last_mut()) {
                s.color = c;
            }
        }
        Adjustment::Curves(c) => {
            let n = |k: &str, default: i32| get(k).and_then(Value::as_i64).map_or(default, |v| v as i32);
            let regions = REGIONS.map(|(k, _)| n(k, 0));
            let (black, white) = (n("blackPoint", 0), n("whitePoint", 255));
            if regions != [0; 3] || black != 0 || white != 255 {
                c.channels[0] = region_curve(regions, black, white);
            }
        }
        _ => {}
    }
    Ok(())
}

/// The curve of the three region sliders. The older versions of the program calculated this
/// curve directly, so the result has the same look.
pub fn region_curve([shadows, midtones, highlights]: [i32; 3], black: i32, white: i32) -> Curve {
    let black = black.clamp(0, 254);
    let white = white.clamp(black + 1, 255);
    let y = |v: f32| {
        let bend = (1.0 - v).powi(2) * shadows as f32 + 4.0 * v * (1.0 - v) * midtones as f32 + v * v * highlights as f32;
        v * 255.0 + bend
    };
    // The curve is flat outside its end points, so it starts where the output leaves 0 and stops
    // where the output gets to 255.
    let step = |i: i32| i as f32 / 512.0;
    let start = (0..256).map(step).find(|&v| y(v) >= 0.0).unwrap_or(0.0);
    let end = (257..=512).rev().map(step).find(|&v| y(v) <= 255.0).unwrap_or(1.0);
    let point = |i: i32| {
        let v = start + (end - start) * i as f32 / 4.0;
        (black as f32 + (white - black) as f32 * v, y(v).clamp(0.0, 255.0))
    };
    // Five points on some units of input would be too near.
    let steps: &[i32] = if white - black >= 8 { &[0, 1, 2, 3, 4] } else { &[0, 4] };
    Curve::from_points(&steps.iter().map(|&i| point(i)).collect::<Vec<_>>())
}

/// Translates the parameter names of older versions. They used whole numbers with a factor
/// (`gamma_x100`), and they moved values outside the range to the nearest limit.
fn modern_names(kind: &str, given: &Map<String, Value>) -> Result<(Map<String, Value>, Vec<String>), String> {
    let mut out = given.clone();
    let mut used = Vec::new();
    let direct = given.get("direct").and_then(Value::as_bool).unwrap_or(false);
    let mut old = |out: &mut Map<String, Value>, name: &str| -> Result<Option<f64>, String> {
        let Some(v) = given.get(name).filter(|v| !v.is_null()) else { return Ok(None) };
        out.remove(name);
        used.push(name.to_string());
        v.as_f64().map(Some).ok_or_else(|| format!("`{name}` must be a number"))
    };
    let set = |out: &mut Map<String, Value>, name: &str, v: f64, whole: bool| {
        out.insert(name.into(), if whole { json!(v.round() as i64) } else { json!(v) });
    };
    match kind {
        "levels" => {
            let black = old(&mut out, "in_black")?.map(|v| v.clamp(0.0, 253.0));
            let white = old(&mut out, "in_white")?.map(|v| v.clamp(black.unwrap_or(0.0) + 1.0, 255.0).max(2.0));
            for (name, v) in [("inputBlack", black), ("inputWhite", white)] {
                if let Some(v) = v {
                    set(&mut out, name, v, true);
                }
            }
            if let Some(v) = old(&mut out, "gamma_x100")? {
                set(&mut out, "gamma", (v / 100.0).clamp(0.1, 9.99), false);
            }
            for (name, new) in [("out_black", "outputBlack"), ("out_white", "outputWhite")] {
                if let Some(v) = old(&mut out, name)? {
                    set(&mut out, new, v.clamp(0.0, 255.0), true);
                }
            }
        }
        "curves" => {
            for (name, new, min, max) in [("black_pt", "blackPoint", 0.0, 254.0), ("white_pt", "whitePoint", 1.0, 255.0)] {
                if let Some(v) = old(&mut out, name)? {
                    set(&mut out, new, v.clamp(min, max), true);
                }
            }
        }
        "exposure" => {
            // `gamma_x100` or `direct` shows that `exposure` is in 1/100 and `offset` in 1/1000.
            let gamma = old(&mut out, "gamma_x100")?;
            if let Some(v) = gamma {
                set(&mut out, "gamma", (v / 100.0).clamp(0.1, 9.99), false);
            }
            if gamma.is_some() || direct {
                for (name, factor, limit) in [("exposure", 100.0, 20.0), ("offset", 1000.0, 0.5)] {
                    if let Some(v) = old(&mut out, name)? {
                        set(&mut out, name, (v / factor).clamp(-limit, limit), false);
                    }
                }
            }
        }
        "hueSaturation" => {
            // In the Colorize mode, a short call gives the hue and the saturation of the tint.
            let new = ["colorizeHue", "colorizeSaturation", "colorizeLightness"];
            if given.get("colorize") == Some(&json!(true)) && new.iter().all(|k| !given.contains_key(*k)) {
                for (name, new) in ["hue", "saturation", "lightness"].iter().zip(new) {
                    if let Some(v) = old(&mut out, name)? {
                        let v = match new {
                            "colorizeHue" => v.rem_euclid(360.0),
                            "colorizeSaturation" => v.clamp(0.0, 100.0),
                            _ => v,
                        };
                        set(&mut out, new, v, true);
                    }
                }
            }
        }
        "colorBalance" => {
            let mut any = false;
            for (p, region) in [("shadows", "shadows"), ("mid", "midtones"), ("hi", "highlights")] {
                for (c, name) in [("r", "cyanRed"), ("g", "magentaGreen"), ("b", "yellowBlue")] {
                    if let Some(v) = old(&mut out, &format!("{p}_{c}"))? {
                        set(&mut out, &key(region, name), v.clamp(-100.0, 100.0), true);
                        any = true;
                    }
                }
            }
            if any && !given.contains_key("preserveLuminosity") {
                out.insert("preserveLuminosity".into(), json!(false));
            }
        }
        "threshold" if direct && given.get("level") == Some(&json!(0)) => {
            out.insert("level".into(), json!(1));
        }
        _ => {}
    }
    Ok((out, used))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::adjust::model::*;

    fn io() -> IoPolicy {
        IoPolicy::unrestricted()
    }

    fn made(kind: &str, p: Value) -> Adjustment {
        let mut a = Adjustment::new(kind).unwrap();
        apply(&mut a, &p, &io(), Options::default()).unwrap();
        a
    }

    fn error(kind: &str, p: Value) -> String {
        let mut a = Adjustment::new(kind).unwrap();
        let e = apply(&mut a, &p, &io(), Options::default()).unwrap_err();
        assert_eq!(a, Adjustment::new(kind).unwrap(), "an error must not change the model");
        e
    }

    #[test]
    fn the_descriptions_agree_with_the_models() {
        let mut count = 0;
        for (kind, _) in TYPES {
            let a = Adjustment::new(kind).unwrap();
            assert_eq!(a.key(), kind);
            let v = light(&a);
            for f in fields(kind) {
                count += 1;
                if !f.path.is_empty() {
                    let place = v.pointer(f.path).unwrap_or_else(|| panic!("{kind}: no value at {}", f.path));
                    assert_eq!(read(&f.spec, place).unwrap(), read(&f.spec, &f.spec.default_json()).unwrap(), "{kind} {}", f.spec.key);
                }
            }
            // All default values together give the default model.
            let defaults: Map<String, Value> = specs(kind).iter().map(|s| (s.key.to_string(), s.default_json())).collect();
            assert_eq!(made(kind, Value::Object(defaults)), a, "{kind}");
        }
        assert_eq!(count, 3 + 20 + 6 + 3 + 3 + 49 + 10 + 8 + 4 + 17 + 3 + 1 + 1 + 6 + 37);
        assert!(specs("invert").is_empty() && specs("unknown").is_empty());
        let hue: Vec<_> = specs("hueSaturation").iter().map(|s| (s.key, s.label)).collect();
        assert!(hue.contains(&("redsFalloffStart", "Reds: falloff start")) && hue.contains(&("magentasHue", "Magentas: hue")));
    }

    #[test]
    fn every_flat_value_reaches_the_model_and_comes_back() {
        for (kind, _) in TYPES {
            for f in fields(kind) {
                let other = match f.spec.kind {
                    ParamKind::Int { min, max, default } => json!(if default == max { min } else { max }),
                    ParamKind::Float { max, .. } => json!((max as f64 * 1e4).round() / 1e4),
                    ParamKind::Bool { default } => json!(!default),
                    ParamKind::Choice { options, default } => json!(options[(default + 1) % options.len()]),
                    ParamKind::Color { .. } => json!([1, 2, 3]),
                    _ => continue,
                };
                let mut a = Adjustment::new(kind).unwrap();
                let used = apply(&mut a, &json!({ f.spec.key: other }), &io(), Options::default());
                if f.path.contains("/bounds/") {
                    // The four limits of a range have an order, which another test checks.
                    continue;
                }
                assert_eq!(used, Ok(vec![f.spec.key.to_string()]), "{kind}");
                assert_ne!(a, Adjustment::new(kind).unwrap(), "{kind} {}", f.spec.key);
                if !f.path.is_empty() || kind == "gradientMap" {
                    assert_eq!(flat(&a)[f.spec.key], other, "{kind} {}", f.spec.key);
                }
            }
        }
    }

    #[test]
    fn bad_values_give_an_error_that_names_the_parameter() {
        assert!(error("levels", json!({"redGamma": 11})).contains("`redGamma` must be between 0.1 and 9.99"));
        assert!(error("levels", json!({"inputBlack": 200, "inputWhite": 100})).contains("white input level"));
        assert!(error("levels", json!({"inputBlack": 1.5})).contains("whole number"));
        assert!(error("vibrance", json!({"vibrance": "x"})).contains("`vibrance`"));
        assert!(error("photoFilter", json!({"filter": "Pink"})).contains("`filter` must be one of: Warming"));
        assert!(error("photoFilter", json!({"color": "pink"})).contains("`color`"));
        assert!(error("curves", json!({"points": [[0, 0]]})).contains("2 to 16 points"));
        assert!(error("curves", json!({"points": "x"})).contains("not valid"));
        assert!(error("curves", json!({"pencil": [1, 2]})).contains("256 values"));
        assert!(error("gradientMap", json!({"stops": []})).contains("color stops"));
        assert!(error("hueSaturation", json!({"redsStart": 50, "redsEnd": 40})).contains("clockwise"));
        assert!(error("colorLookup", json!({"file": "/no/such/file.cube"})).contains("file.cube"));
        assert!(error("exposure", json!([1, 2])).contains("JSON object"));
        assert!(error("levels", json!({"model": {"type": "invert"}})).contains("`model` has the type invert"));
        assert!(error("levels", json!({"model": {"type": "levels", "version": 9}})).contains("version 9"));
    }

    #[test]
    fn old_parameter_names_keep_their_meaning() {
        let Adjustment::Levels(l) = made("levels", json!({"in_black": 12, "in_white": 240, "gamma_x100": 125, "out_black": 5, "out_white": 250}))
        else {
            panic!()
        };
        assert_eq!(l.channels[0], LevelsChannel { input_black: 12, gamma: 1.25, input_white: 240, output_black: 5, output_white: 250 });
        // The old dialog could send crossed values.
        let Adjustment::Levels(l) = made("levels", json!({"in_black": 250, "in_white": 5, "direct": true})) else { panic!() };
        assert_eq!((l.channels[0].input_black, l.channels[0].input_white), (250, 251));
        let Adjustment::Exposure(e) = made("exposure", json!({"exposure": 150, "offset": -20, "gamma_x100": 90})) else { panic!() };
        assert_eq!((e.exposure, e.offset, e.gamma), (1.5, -0.02, 0.9));
        let Adjustment::Exposure(e) = made("exposure", json!({"exposure": 1.5})) else { panic!() };
        assert_eq!(e.exposure, 1.5);
        let Adjustment::ColorBalance(c) = made("colorBalance", json!({"shadows_b": 12, "mid_r": 10, "hi_g": -8})) else { panic!() };
        assert_eq!((c.shadows, c.midtones, c.highlights, c.preserve_luminosity), ([0, 0, 12], [10, 0, 0], [0, -8, 0], false));
        let Adjustment::Threshold(t) = made("threshold", json!({"level": 0, "direct": true})) else { panic!() };
        assert_eq!(t.level, 1);
        let Adjustment::HueSaturation(h) = made("hueSaturation", json!({"colorize": true, "hue": -30, "saturation": 60})) else { panic!() };
        assert_eq!((h.colorize_hue, h.colorize_saturation, h.hue, h.saturation), (330, 60, 0, 0));
        let mut a = Adjustment::new("levels").unwrap();
        let used = apply(&mut a, &json!({"in_black": 3, "speling": 1}), &io(), Options::default()).unwrap();
        assert!(used.contains(&"in_black".to_string()) && !used.contains(&"speling".to_string()));
    }

    #[test]
    fn region_sliders_give_the_old_curve() {
        use crate::rt_core::algo::eval_adjustment_pixel;
        use crate::rt_core::color::Rgba8;
        use crate::rt_core::doc::AdjustmentParams;
        let old = AdjustmentParams::Curves { shadows: -20, midtones: 30, highlights: 10, black_pt: 15, white_pt: 240 };
        let Adjustment::Curves(c) = made("curves", json!({"shadows": -20, "midtones": 30, "highlights": 10, "black_pt": 15, "white_pt": 240})) else {
            panic!()
        };
        for (i, v) in c.channels[0].sample(c.interpolation).iter().enumerate() {
            let want = eval_adjustment_pixel(Rgba8::new(i as u8, 0, 0, 255), old).r as f32;
            assert!((v - want).abs() <= 3.0, "{i}: {v} and {want}");
        }
        assert!(region_curve([0; 3], 254, 1).validate().is_ok());
    }

    #[test]
    fn lists_and_nested_values_work() {
        let Adjustment::Curves(c) = made("curves", json!({"points": [[0, 10], [128, 140.5], [255, 250]], "bluePencil": vec![7; 256]})) else {
            panic!()
        };
        assert_eq!(c.channels[0].points[1], [128.0, 140.5]);
        assert_eq!(c.channels[3].pencil.as_ref().unwrap()[9], 7.0);
        let mut a = Adjustment::Curves(c);
        apply(&mut a, &json!({"bluePoints": [[0, 0], [255, 200]]}), &io(), Options::default()).unwrap();
        assert!(matches!(&a, Adjustment::Curves(c) if c.channels[3].pencil.is_none()), "points replace the pencil values");
        let g = made(
            "gradientMap",
            json!({"stops": [{"pos": 1, "color": "#ff0000"}, {"pos": 0, "color": [0, 0, 9]}], "opacityStops": [{"pos": 0, "opacity": 0.5}]}),
        );
        let Adjustment::GradientMap(g) = g else { panic!() };
        assert_eq!((g.gradient.colors[0].color, g.gradient.colors[1].color), ([0, 0, 9], [255, 0, 0]));
        assert_eq!(g.gradient.opacities[0].opacity, 0.5);
        let Adjustment::ColorBalance(c) = made("colorBalance", json!({"shadows": [1, 2, 3]})) else { panic!() };
        assert_eq!(c.shadows, [1, 2, 3]);
    }

    #[test]
    fn a_filter_name_and_a_color_agree() {
        let Adjustment::PhotoFilter(p) = made("photoFilter", json!({"filter": "Cooling Filter (80)"})) else { panic!() };
        assert_eq!(p.color, [0, 109, 255]);
        let Adjustment::PhotoFilter(p) = made("photoFilter", json!({"color": [9, 9, 9]})) else { panic!() };
        assert_eq!((p.filter.as_str(), p.color), (CUSTOM, [9, 9, 9]));
        let Adjustment::PhotoFilter(p) = made("photoFilter", json!({"color": "#ff0000"})) else { panic!() };
        assert_eq!(p.filter, "Deep Red");
    }

    #[test]
    fn default_values_do_not_replace_a_preset() {
        let mut a = made("levels", json!({"inputBlack": 20, "gamma": 1.5}));
        let p = json!({"inputBlack": 0, "gamma": 1.0, "inputWhite": 230});
        apply(&mut a, &p, &io(), Options { skip_defaults: true }).unwrap();
        let Adjustment::Levels(l) = &a else { panic!() };
        assert_eq!((l.channels[0].input_black, l.channels[0].gamma, l.channels[0].input_white), (20, 1.5, 230));
        apply(&mut a, &p, &io(), Options::default()).unwrap();
        let Adjustment::Levels(l) = &a else { panic!() };
        assert_eq!((l.channels[0].input_black, l.channels[0].gamma), (0, 1.0));
    }
}
