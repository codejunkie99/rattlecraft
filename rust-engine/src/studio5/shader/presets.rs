//! Named shader texts with parameter values: the examples and the presets of the user.

use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::examples::EXAMPLES;
use super::render::compile;
use super::run::{object, param_json, param_values};
use crate::session::StudioSession;
use crate::studio5::params::Params;

const MAX_PRESETS: usize = 1000;
const MAX_FILE: usize = 16 << 20;
const FORMAT: &str = "rattlecraft-shader-presets";

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    pub code: String,
    pub params: Map<String, Value>,
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Finds a preset by its name, or an example by its name or id.
pub fn find(saved: &[Preset], name: &str) -> Result<Preset, String> {
    if let Some(p) = saved.iter().find(|p| same(&p.name, name)) {
        return Ok(p.clone());
    }
    let e = EXAMPLES.iter().find(|e| e.id == name || same(e.name, name));
    e.map(|e| Preset { name: e.name.into(), code: e.code.into(), params: Map::new() })
        .ok_or_else(|| format!("There is no shader preset with the name \"{name}\""))
}

fn check_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err("The name of a preset needs 1 to 100 characters without line breaks".into());
    }
    if EXAMPLES.iter().any(|e| e.id == name || same(e.name, name)) {
        return Err(format!("\"{name}\" is the name of a built-in example. Use another name."));
    }
    Ok(name.into())
}

/// Adds one preset, or replaces the preset with the same name.
fn put(list: &mut Vec<Preset>, p: Preset, replace: bool) -> Result<bool, String> {
    if let Some(old) = list.iter_mut().find(|o| same(&o.name, &p.name)) {
        if !replace {
            return Err(format!("A preset with the name \"{}\" exists. Use `replace: true` to replace it.", p.name));
        }
        *old = p;
        return Ok(true);
    }
    if list.len() >= MAX_PRESETS {
        return Err(format!("The list can have {MAX_PRESETS} presets"));
    }
    list.push(p);
    Ok(false)
}

fn read(v: &Value) -> Result<Preset, String> {
    let name = check_name(v["name"].as_str().ok_or("A preset in the file has no name")?)?;
    let code = v["code"].as_str().ok_or_else(|| format!("The preset \"{name}\" has no code"))?.to_string();
    let params = match &v["params"] {
        Value::Object(m) => m.clone(),
        Value::Null => Map::new(),
        _ => return Err(format!("The parameters of the preset \"{name}\" are not an object")),
    };
    Ok(Preset { name, code, params })
}

pub fn dispatch(session: &mut StudioSession, id: &str, p: &Params) -> Result<Value, String> {
    match id {
        "shader.presets.list" => {
            let saved = &session.v5.shader.presets;
            let mut list: Vec<Value> = EXAMPLES
                .iter()
                .map(|e| json!({"name": e.name, "id": e.id, "category": e.category, "description": e.description(), "builtIn": true}))
                .collect();
            list.extend(saved.iter().map(|p| json!({"name": p.name, "category": "Saved", "builtIn": false, "params": p.params})));
            Ok(json!({"presets": list, "count": list.len(), "saved": saved.len()}))
        }
        "shader.presets.load" => {
            let preset = find(&session.v5.shader.presets, p.required_str("name")?)?;
            let c = compile(&preset.code);
            session.shader_code = preset.code.clone();
            Ok(json!({
                "name": preset.name,
                "code": preset.code,
                "params": preset.params,
                "parameters": c.params.iter().map(param_json).collect::<Vec<_>>(),
            }))
        }
        "shader.presets.save" => {
            let name = check_name(p.required_str("name")?)?;
            let code = super::code(session, p)?;
            let params = object(p, "params")?;
            let c = compile(&code);
            c.ready()?;
            param_values(&c.params, &params)?;
            let mut list = session.v5.shader.presets.to_vec();
            let replaced = put(&mut list, Preset { name: name.clone(), code, params }, p.bool("replace", false)?)?;
            let count = list.len();
            session.v5.shader.presets = Arc::new(list);
            Ok(json!({"name": name, "replaced": replaced, "saved": count}))
        }
        "shader.presets.delete" => {
            let name = p.required_str("name")?;
            let mut list = session.v5.shader.presets.to_vec();
            let before = list.len();
            list.retain(|o| !same(&o.name, name));
            if list.len() == before {
                return Err(format!("There is no saved shader preset with the name \"{name}\""));
            }
            let count = list.len();
            session.v5.shader.presets = Arc::new(list);
            Ok(json!({"name": name, "saved": count}))
        }
        "shader.presets.export" => {
            let saved = session.v5.shader.presets.clone();
            let list: Vec<Value> = saved.iter().map(|p| json!({"name": p.name, "code": p.code, "params": p.params})).collect();
            let text = serde_json::to_vec_pretty(&json!({"format": FORMAT, "version": 1, "presets": list})).map_err(|e| e.to_string())?;
            let path = match p.str("path")?.filter(|s| !s.is_empty()) {
                Some(s) => session.io.write(s, &text)?,
                None => session.io.write(session.io.default_output("shader-presets.json"), &text)?,
            };
            Ok(json!({"path": path.display().to_string(), "count": saved.len(), "bytes": text.len()}))
        }
        "shader.presets.import" => {
            let bytes = session.io.read(p.required_str("path")?)?;
            if bytes.len() > MAX_FILE {
                return Err("The file with the shader presets is too large".into());
            }
            let v: Value = serde_json::from_slice(&bytes).map_err(|e| format!("The file is not a list of shader presets: {e}"))?;
            if v["format"] != FORMAT || v["version"] != 1 {
                return Err("The file is not a list of shader presets of version 1".into());
            }
            let replace = p.bool("replace", false)?;
            let mut list = session.v5.shader.presets.to_vec();
            let new = v["presets"].as_array().ok_or("The file has no list of presets")?;
            // One bad preset stops the complete import, so the list never has a part of a file.
            for item in new {
                put(&mut list, read(item)?, replace)?;
            }
            let (added, count) = (new.len(), list.len());
            session.v5.shader.presets = Arc::new(list);
            Ok(json!({"imported": added, "saved": count}))
        }
        "shader.presets.run" => {
            let preset = find(&session.v5.shader.presets, p.required_str("name")?)?;
            let mut request = super::run::RunRequest::read(p)?;
            for (k, v) in &preset.params {
                request.params.entry(k.clone()).or_insert_with(|| v.clone());
            }
            super::run::run_compiled(session, &compile(&preset.code), &request, &preset.name)
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}
