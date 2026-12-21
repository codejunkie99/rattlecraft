//! Runs a shader on the document: parameters and textures from JSON, and one undo step.

use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::diag::similar;
use super::hir::{Param, ParamType};
use super::image::FloatImage;
use super::render::{Compiled, Inputs, TextureInput, compile, from_surface, render, to_surface};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::LayerKind;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::edit::edit_active;
use crate::studio5::params::{Params, Unit, parse_color};

/// One parameter for a user interface or for a program that calls the command.
pub fn param_json(p: &Param) -> Value {
    let kind = match p.kind {
        ParamType::Float => "float",
        ParamType::Int => "int",
        ParamType::Bool => "bool",
        ParamType::Color => "color",
        ParamType::Choice => "choice",
    };
    let mut v = json!({"name": p.name, "label": p.label, "type": kind, "default": value_json(p, p.default)});
    match p.kind {
        ParamType::Float | ParamType::Int => {
            v["min"] = value_json(p, [p.min; 4]);
            v["max"] = value_json(p, [p.max; 4]);
        }
        ParamType::Choice => v["options"] = json!(p.options),
        _ => {}
    }
    let unit = match p.unit {
        Unit::None => "",
        Unit::Pixels => "px",
        Unit::Percent => "%",
        Unit::Degrees => "deg",
    };
    if !unit.is_empty() {
        v["unit"] = json!(unit);
    }
    v
}

/// A value of a parameter as JSON.
pub fn value_json(p: &Param, v: [f32; 4]) -> Value {
    match p.kind {
        // The shortest decimal text of the number, and not the digits of the binary fraction.
        ParamType::Float => json!(v[0].to_string().parse::<f64>().unwrap_or(0.0)),
        ParamType::Int => json!(v[0] as i64),
        ParamType::Bool => json!(v[0] != 0.0),
        ParamType::Color => json!(v.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)),
        ParamType::Choice => json!(p.options.get(v[0] as usize)),
    }
}

/// Reads the values of the parameters from a JSON object. A parameter that is missing has its
/// default value. A name that the shader does not know is an error.
pub fn param_values(params: &[Param], values: &Map<String, Value>) -> Result<Vec<[f32; 4]>, String> {
    if let Some(name) = values.keys().find(|k| !params.iter().any(|p| p.name == **k)) {
        let known: Vec<&str> = params.iter().map(|p| p.name.as_str()).collect();
        return Err(match similar(name, known.iter().copied()) {
            _ if known.is_empty() => format!("The shader has no parameter `{name}`. It has no parameters."),
            Some(s) => format!("The shader has no parameter `{name}`. Did you mean `{s}`?"),
            None => format!("The shader has no parameter `{name}`. Its parameters are {}.", known.join(", ")),
        });
    }
    params.iter().map(|p| values.get(&p.name).map_or(Ok(p.default), |v| param_value(p, v))).collect()
}

fn param_value(p: &Param, v: &Value) -> Result<[f32; 4], String> {
    let one = |v: f32| [v, 0.0, 0.0, 0.0];
    let number = || {
        let n = v.as_f64().ok_or_else(|| format!("The parameter `{}` must be a number", p.name))?;
        if !(n >= p.min as f64 - 1.0e-6 && n <= p.max as f64 + 1.0e-6) {
            return Err(format!("The parameter `{}` must be from {} to {}, but it is {n}", p.name, p.min, p.max));
        }
        Ok(n)
    };
    match p.kind {
        ParamType::Float => Ok(one((number()? as f32).clamp(p.min, p.max))),
        ParamType::Int => {
            let n = number()?;
            if n.fract() != 0.0 {
                return Err(format!("The parameter `{}` must be a whole number", p.name));
            }
            Ok(one(n as f32))
        }
        ParamType::Bool => {
            let b = v.as_bool().ok_or_else(|| format!("The parameter `{}` must be true or false", p.name))?;
            Ok(one(b as u8 as f32))
        }
        ParamType::Color => {
            let c = parse_color(v).ok_or_else(|| format!("The parameter `{}` must be a color: \"#rrggbb\" or [r, g, b]", p.name))?;
            Ok(color(c))
        }
        ParamType::Choice => {
            let index = match v.as_str() {
                Some(s) => p.options.iter().position(|o| o.eq_ignore_ascii_case(s)),
                None => v.as_u64().map(|n| n as usize).filter(|n| *n < p.options.len()),
            };
            let index = index.ok_or_else(|| format!("The parameter `{}` must be one of: {}", p.name, p.options.join(", ")))?;
            Ok(one(index as f32))
        }
    }
}

fn color(c: Rgba8) -> [f32; 4] {
    [c.r, c.g, c.b, c.a].map(|v| v as f32 / 255.0)
}

/// A JSON object from a parameter. A text with JSON is also correct, because a dialog has only
/// text fields.
pub fn object(p: &Params, key: &str) -> Result<Map<String, Value>, String> {
    match p.get(key) {
        None => Ok(Map::new()),
        Some(Value::Object(m)) => Ok(m.clone()),
        Some(Value::String(s)) if s.trim().is_empty() => Ok(Map::new()),
        Some(Value::String(s)) => match serde_json::from_str(s) {
            Ok(Value::Object(m)) => Ok(m),
            _ => Err(format!("`{key}` must be a JSON object, for example {{\"radius\": 4}}")),
        },
        Some(_) => Err(format!("`{key}` must be a JSON object")),
    }
}

/// The settings of one run that do not come from the shader.
#[derive(Clone, Default)]
pub struct RunRequest {
    pub params: Map<String, Value>,
    pub time: f32,
    pub seed: i32,
    pub textures: Map<String, Value>,
}

impl RunRequest {
    pub fn read(p: &Params) -> Result<Self, String> {
        Ok(Self {
            params: object(p, "params")?,
            time: p.f32("time", 0.0, -1.0e6..=1.0e6)?,
            seed: p.i32("seed", 0, 0..=i32::MAX)?,
            textures: object(p, "textures")?,
        })
    }
}

/// The image that a filter changes, and its position in the document.
pub struct Target {
    pub surface: Surface,
    pub offset: (i32, i32),
    /// False if the active layer has no pixels. Then the result goes to a new layer.
    pub in_place: bool,
}

pub fn target(session: &StudioSession) -> Target {
    match session.doc.layers.get(session.active_layer_idx()) {
        Some(l) if l.has_pixels && l.kind == LayerKind::Raster => {
            Target { surface: l.pixels.clone_surface(), offset: (l.offset_x, l.offset_y), in_place: true }
        }
        _ => Target { surface: session.composite_output(), offset: (0, 0), in_place: false },
    }
}

/// Finds the image for each texture of the shader. A texture without an entry in `given` uses
/// the layer that has the name or the label of the texture.
fn textures(session: &StudioSession, c: &Compiled, given: &Map<String, Value>, offset: (i32, i32)) -> Result<Vec<TextureInput>, String> {
    if let Some(name) = given.keys().find(|k| !c.textures.iter().any(|t| t.name == **k)) {
        return Err(format!("The shader has no texture `{name}`."));
    }
    let place = |s: &Surface, at: (i32, i32)| TextureInput {
        image: Arc::new(from_surface(s)),
        offset: [offset.0 as f32 - at.0 as f32, offset.1 as f32 - at.1 as f32],
    };
    let layer = |test: &dyn Fn(u32, &str) -> bool| {
        let l = session.doc.layers.iter().rev().find(|l| l.has_pixels && test(l.id, &String::from_utf8_lossy(&l.name)))?;
        Some(place(&l.pixels, (l.offset_x, l.offset_y)))
    };
    c.textures
        .iter()
        .map(|t| {
            let missing = |what: String| format!("The texture `{}` has no image: {what}", t.name);
            let named = |n: &str| layer(&|_, name| name == n).ok_or_else(|| missing(format!("no layer with pixels has the name \"{n}\"")));
            let numbered = |id: u64| {
                layer(&|i, _| i as u64 == id).ok_or_else(|| missing(format!("no layer with pixels has the id {id}")))
            };
            match given.get(&t.name) {
                None => layer(&|_, name| name == t.name || name == t.label).ok_or_else(|| {
                    missing(format!("give `textures: {{\"{}\": …}}` with a layer name, a layer id, \"composite\" or {{\"path\": …}}", t.name))
                }),
                Some(Value::String(s)) if s == "composite" => Ok(place(&session.composite_output(), (0, 0))),
                Some(Value::String(s)) => named(s),
                Some(Value::Number(n)) => numbered(n.as_u64().unwrap_or(u64::MAX)),
                Some(Value::Object(o)) => match (o.get("path"), o.get("layer")) {
                    (Some(Value::String(path)), None) => {
                        let bytes = session.io.read(path)?;
                        let doc = crate::codecs_io::open_document_bytes(&bytes, path)?;
                        Ok(place(&crate::studio5::compositor::composite_doc(session, &doc), (0, 0)))
                    }
                    (None, Some(Value::String(s))) => named(s),
                    (None, Some(Value::Number(n))) => numbered(n.as_u64().unwrap_or(u64::MAX)),
                    _ => Err(missing("the object needs `path` or `layer`".into())),
                },
                Some(_) => Err(missing("give a layer name, a layer id, \"composite\" or {\"path\": …}".into())),
            }
        })
        .collect()
}

/// Runs a shader on an image of the document. `offset` is the position of the image in the
/// document, and `scale` is less than 1 for a preview.
pub fn run_shader(session: &StudioSession, c: &Compiled, src: &FloatImage, offset: (i32, i32), scale: f32, r: &RunRequest) -> Result<FloatImage, String> {
    let shader = c.ready()?;
    let mut inputs = Inputs::new(&shader);
    inputs.params = param_values(&c.params, &r.params)?;
    inputs.time = r.time;
    inputs.seed = r.seed;
    inputs.foreground = color(session.foreground);
    inputs.background = color(session.background);
    inputs.origin = [offset.0 as f32 * scale, offset.1 as f32 * scale];
    inputs.pixel_scale = scale;
    inputs.textures = textures(session, c, &r.textures, offset)?;
    render(&shader, src, &inputs)
}

/// Compiles and runs a text on the active layer. The step in the history has the name `label`.
pub fn run_text(session: &mut StudioSession, code: &str, p: &Params, label: &str) -> Result<Value, String> {
    let request = RunRequest::read(p)?;
    let c = compile(code);
    run_compiled(session, &c, &request, label)
}

pub fn run_compiled(session: &mut StudioSession, c: &Compiled, r: &RunRequest, label: &str) -> Result<Value, String> {
    c.ready()?;
    let t = target(session);
    let out = to_surface(&run_shader(session, c, &from_surface(&t.surface), t.offset, 1.0, r)?);
    let size = (out.w, out.h);
    if t.in_place {
        edit_active(session, label, |_| Ok(out))?;
    } else {
        session.push_history(label);
        session.replace_or_add_raster_pixels("Shader Output", out);
    }
    let layer = session.doc.layers.get(session.active_layer_idx());
    let used = param_values(&c.params, &r.params)?;
    let values: Map<String, Value> = c.params.iter().zip(used).map(|(p, v)| (p.name.clone(), value_json(p, v))).collect();
    Ok(json!({
        "ok": true,
        "width": size.0,
        "height": size.1,
        "layer": layer.map(|l| l.id),
        "newLayer": !t.in_place,
        "passes": c.passes.len(),
        "parameters": values,
        "warnings": c.diagnostics.iter().map(|d| d.to_json()).collect::<Vec<_>>(),
        "legacy": c.legacy,
    }))
}
