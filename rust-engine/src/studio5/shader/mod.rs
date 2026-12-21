//! The filter language: compiler, virtual machine, presets and plug-in packages.

mod builtins;
mod check;
mod codegen;
pub mod diag;
pub mod hir;
pub mod image;
mod legacy;
mod lexer;
mod lower;
mod ops;
mod parser;
pub mod render;
mod run;
mod vm;

use serde_json::{Value, json};

use super::params::{ParamSpec, Params, Unit};
use super::{Area, AreaState};
use crate::session::{CommandSpec, StudioSession};

pub use render::{Compiled, compile};
pub use run::{RunRequest, param_json, param_values, run_shader};

macro_rules! commands {
    ($($id:literal, $label:literal, $menu:literal, $text:literal;)+) => {
        pub const COMMANDS: &[CommandSpec] =
            &[$(CommandSpec { id: $id, label: $label, menu: $menu, shortcut: None, description: $text },)+];
    };
}

commands! {
    "shader.check", "Check Shader", "Filter", "Check a shader text and list its errors, warnings, parameters and passes";
}

const CODE: ParamSpec = ParamSpec::text("code", "Shader text", "");
const PARAMS: ParamSpec = ParamSpec::text("params", "Parameter values (JSON object)", "{}");
const TIME: ParamSpec = ParamSpec::float("time", "Time", Unit::None, -1.0e6, 1.0e6, 0.0);
const SEED: ParamSpec = ParamSpec::int("seed", "Seed", Unit::None, 0, i32::MAX, 0);
const TEXTURES: ParamSpec = ParamSpec::text("textures", "Images for the textures (JSON object)", "{}");

#[derive(Clone, Default)]
pub struct State {}

impl AreaState for State {}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "shader"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        &["filter.shaderPluginRun"]
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        match id {
            "filter.shaderPluginRun" => &const { [CODE, PARAMS, TIME, SEED, TEXTURES] },
            "shader.check" => &const { [CODE] },
            _ => &[],
        }
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        let p = Params(params);
        match id {
            "filter.shaderPluginRun" => {
                let code = code(session, &p)?;
                let result = run::run_text(session, &code, &p, "Shader Plugin VM")?;
                session.shader_code = code;
                Ok(result)
            }
            "shader.check" => {
                Ok(check_json(&compile(&code(session, &p)?)))
            }
            _ => Err(format!("Unknown command: {id}")),
        }
    }
}

/// The shader text of a command. Without a text, it is the last shader of the session.
fn code(session: &StudioSession, p: &Params) -> Result<String, String> {
    Ok(p.str("code")?.filter(|c| !c.trim().is_empty()).unwrap_or(&session.shader_code).to_string())
}

/// The result of the compiler as JSON.
pub fn check_json(c: &Compiled) -> Value {
    let count = |errors: bool| c.diagnostics.iter().filter(|d| d.is_error() == errors).count();
    json!({
        "ok": c.shader.is_some(),
        "errors": count(true),
        "warnings": count(false),
        "diagnostics": c.diagnostics.iter().map(|d| d.to_json()).collect::<Vec<_>>(),
        "parameters": c.params.iter().map(param_json).collect::<Vec<_>>(),
        "textures": c.textures.iter().map(|t| json!({"name": t.name, "label": t.label})).collect::<Vec<_>>(),
        "passes": c.passes,
        "legacy": c.legacy,
    })
}

#[cfg(test)]
mod tests;
