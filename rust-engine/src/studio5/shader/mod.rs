//! The filter language: compiler, virtual machine, presets and plug-in packages.

mod builtins;
mod check;
mod codegen;
pub mod diag;
pub mod editor;
pub mod examples;
pub mod hir;
pub mod image;
mod legacy;
mod lexer;
mod lower;
mod ops;
mod parser;
pub mod plugins;
pub mod presets;
pub mod process;
pub mod render;
mod run;
mod vm;

use std::sync::Arc;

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
    "shader.presets.list", "List Shader Presets", "Filter", "List the built-in example shaders and the saved shader presets";
    "shader.presets.load", "Load Shader Preset…", "Filter", "Make a preset the active shader and return its text and parameters";
    "shader.presets.run", "Run Shader Preset…", "Filter", "Run an example shader or a saved preset on the active layer";
    "shader.presets.save", "Save Shader Preset…", "Filter", "Save a shader text with parameter values under a name";
    "shader.presets.delete", "Delete Shader Preset…", "Filter", "Delete a saved shader preset";
    "shader.presets.export", "Export Shader Presets…", "Filter", "Write all saved shader presets to a JSON file";
    "shader.presets.import", "Import Shader Presets…", "Filter", "Add the shader presets of a JSON file";
    "plugin.list", "List Plug-ins", "Filter", "List the installed plug-ins with their parameters";
    "plugin.info", "Plug-in Details…", "Filter", "Show the description, the files and the parameters of a plug-in";
    "plugin.install", "Install Plug-in…", "Filter", "Check and install a plug-in package (.rcplugin)";
    "plugin.export", "Export Plug-in…", "Filter", "Write the package of an installed plug-in to a file";
    "plugin.pack", "Make Plug-in from Shader…", "Filter", "Make a plug-in package from a shader text";
    "plugin.enable", "Enable Plug-in…", "Filter", "Enable an installed plug-in";
    "plugin.disable", "Disable Plug-in…", "Filter", "Disable an installed plug-in";
    "plugin.remove", "Remove Plug-in…", "Filter", "Remove an installed plug-in";
    "plugin.run", "Run Plug-in…", "Filter", "Run an installed plug-in on the active layer";
}

const CODE: ParamSpec = ParamSpec::text("code", "Shader text", "");
const PARAMS: ParamSpec = ParamSpec::text("params", "Parameter values (JSON object)", "{}");
const TIME: ParamSpec = ParamSpec::float("time", "Time", Unit::None, -1.0e6, 1.0e6, 0.0);
const SEED: ParamSpec = ParamSpec::int("seed", "Seed", Unit::None, 0, i32::MAX, 0);
const TEXTURES: ParamSpec = ParamSpec::text("textures", "Images for the textures (JSON object)", "{}");

const NAME: ParamSpec = ParamSpec::text("name", "Name", "");
const ID: ParamSpec = ParamSpec::text("id", "Plug-in id", "");
const REPLACE: ParamSpec = ParamSpec::bool("replace", "Replace an item with the same name", false);
const TIME_LIMIT: ParamSpec = ParamSpec::int("timeoutMs", "Time limit in milliseconds", Unit::None, 100, 600_000, 30_000);
const KIND: ParamSpec = ParamSpec::choice("kind", "Kind", &["filter", "adjustment", "generator"], 0);

/// The presets and plug-ins belong to the application and not to the document.
#[derive(Clone, Default)]
pub struct State {
    pub presets: Arc<Vec<presets::Preset>>,
    pub plugins: Arc<Vec<plugins::Installed>>,
}

impl AreaState for State {
    fn restore_from(&mut self, _snapshot: &Self) {}
}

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
            "shader.presets.load" | "shader.presets.delete" => &const { [NAME] },
            "shader.presets.run" => &const { [NAME, PARAMS, TIME, SEED, TEXTURES] },
            "shader.presets.save" => &const { [NAME, CODE, PARAMS, REPLACE] },
            "shader.presets.export" => &const { [ParamSpec::file("path", "File", &["json"], true)] },
            "shader.presets.import" => &const { [ParamSpec::file("path", "File", &["json"], false), REPLACE] },
            "plugin.info" | "plugin.disable" | "plugin.remove" => &const { [ID] },
            "plugin.install" => &const { [ParamSpec::file("path", "Package", &["rcplugin"], false), REPLACE] },
            "plugin.export" => &const { [ID, ParamSpec::file("path", "Package", &["rcplugin"], true)] },
            "plugin.pack" => {
                &const {
                    [
                        ID,
                        NAME,
                        ParamSpec::text("version", "Version", "1.0.0"),
                        KIND,
                        CODE,
                        ParamSpec::text("author", "Author", ""),
                        ParamSpec::text("description", "Description", ""),
                        ParamSpec::text("license", "License", ""),
                        ParamSpec::file("path", "Package", &["rcplugin"], true),
                    ]
                }
            }
            "plugin.enable" => &const { [ID, ParamSpec::bool("allowProcess", "Allow this plug-in to start its program", false)] },
            "plugin.run" => {
                &const { [ID, PARAMS, TIME, SEED, TEXTURES, TIME_LIMIT, ParamSpec::file("path", "File of an export script", &["*"], true)] }
            }
            _ => &[],
        }
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        let p = Params(params);
        match id {
            "filter.shaderPluginRun" => {
                let code = code(session, &p)?;
                let mut complete = if params.is_object() { params.clone() } else { json!({}) };
                complete["code"] = json!(code);
                let result = match super::smart::apply_as_smart_filter(session, id, &complete) {
                    Some(result) => result?,
                    None => run::run_text(session, &code, &p, "Shader Plugin VM")?,
                };
                session.shader_code = code;
                Ok(result)
            }
            "shader.check" => Ok(check_json(&compile(&code(session, &p)?))),
            _ if id.starts_with("shader.presets.") => presets::dispatch(session, id, &p),
            _ if id.starts_with("plugin.") => plugins::dispatch(session, id, &p),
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
