//! Plug-in packages (`.rcplugin`): a ZIP archive with `manifest.json` and the files of the plug-in.

use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::diag::Span;
use super::hir::{Param, ParamType};
use super::process;
use super::render::{Compiled, compile};
use super::run::{RunRequest, object, param_json, param_values, run_compiled, target, value_json};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::edit::edit_active;
use crate::studio5::params::{Params, Unit, parse_color};
use crate::studio5::zip;

/// The version of the package format and of the process protocol.
pub const API_VERSION: u64 = 1;
const MAX_PACKAGE: usize = 32 << 20;
const MAX_UNPACKED: u64 = 64 << 20;
const MAX_FILES: usize = 256;
const MAX_PLUGINS: usize = 500;
const MANIFEST: &str = "manifest.json";
const PERMISSIONS: [&str; 2] = ["pixels", "process"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Filter,
    Adjustment,
    Generator,
    ExportScript,
    /// A description of a panel with buttons that run commands.
    Panel,
}

const KINDS: [(&str, Kind); 5] = [
    ("filter", Kind::Filter),
    ("adjustment", Kind::Adjustment),
    ("generator", Kind::Generator),
    ("exportScript", Kind::ExportScript),
    ("panel", Kind::Panel),
];

impl Kind {
    pub fn name(self) -> &'static str {
        KINDS.iter().find(|k| k.1 == self).map_or("", |k| k.0)
    }
}

#[derive(Clone)]
pub enum Runtime {
    Shader(Compiled),
    /// The fixed list of the program and its arguments.
    Process(Vec<String>),
    Panel(Value),
}

/// A plug-in after all checks.
#[derive(Clone)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub version: [u32; 3],
    pub author: String,
    pub description: String,
    pub license: String,
    pub kind: Kind,
    pub runtime: Runtime,
    pub categories: Vec<String>,
    pub permissions: Vec<String>,
    pub params: Vec<Param>,
    pub files: Vec<(String, Vec<u8>)>,
    /// The package as it was installed, for the export.
    pub package: Vec<u8>,
}

/// A plug-in in the list of the application.
#[derive(Clone)]
pub struct Installed {
    pub plugin: Arc<Plugin>,
    pub enabled: bool,
}

fn version_text(v: [u32; 3]) -> String {
    format!("{}.{}.{}", v[0], v[1], v[2])
}

fn parse_version(s: &str) -> Option<[u32; 3]> {
    let parts: Vec<&str> = s.split('.').collect();
    let number = |p: &str| p.parse::<u32>().ok().filter(|_| p.bytes().all(|b| b.is_ascii_digit()) && p.len() <= 9);
    match parts[..] {
        [a, b, c] => Some([number(a)?, number(b)?, number(c)?]),
        _ => None,
    }
}

/// Checks the size and the names of the files before the archive is unpacked.
fn check_directory(data: &[u8]) -> Result<(), String> {
    let bad = || "The package is damaged".to_string();
    let word = |o: usize| data.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize).ok_or_else(bad);
    let long = |o: usize| data.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(bad);
    let tail = data.len().saturating_sub(22 + 65_535);
    let end = (tail..data.len().saturating_sub(21)).rev().find(|i| data[*i..].starts_with(b"PK\x05\x06"));
    let end = end.ok_or("The file is not a plug-in package, because it is not a ZIP archive")?;
    let count = word(end + 10)?;
    if count > MAX_FILES {
        return Err(format!("The package has {count} files, but the limit is {MAX_FILES}"));
    }
    let mut at = long(end + 16)? as usize;
    let mut total = 0u64;
    for _ in 0..count {
        total += long(at.saturating_add(24).min(data.len()))? as u64;
        at = at.saturating_add(46 + word(at + 28)? + word(at + 30)? + word(at + 32)?).min(data.len());
    }
    if total > MAX_UNPACKED {
        return Err(format!("The package has {} MB when unpacked, but the limit is {} MB", total >> 20, MAX_UNPACKED >> 20));
    }
    Ok(())
}

fn text(m: &Value, key: &str, limit: usize, necessary: bool) -> Result<String, String> {
    match &m[key] {
        Value::Null if !necessary => Ok(String::new()),
        Value::Null => Err(format!("The manifest has no `{key}`")),
        Value::String(s) if s.chars().count() > limit => Err(format!("`{key}` in the manifest has more than {limit} characters")),
        Value::String(s) if s.chars().any(|c| c.is_control() && c != '\n') => Err(format!("`{key}` in the manifest has control characters")),
        Value::String(s) if necessary && s.trim().is_empty() => Err(format!("`{key}` in the manifest is empty")),
        Value::String(s) => Ok(s.clone()),
        _ => Err(format!("`{key}` in the manifest must be a text")),
    }
}

fn texts(m: &Value, key: &str, limit: usize) -> Result<Vec<String>, String> {
    let bad = || format!("`{key}` in the manifest must be a list of texts with at most {limit} items");
    match &m[key] {
        Value::Null => Ok(Vec::new()),
        Value::Array(a) if a.len() <= limit => {
            a.iter().map(|v| v.as_str().filter(|s| s.len() <= 1000 && !s.contains('\0')).map(str::to_string).ok_or_else(bad)).collect()
        }
        _ => Err(bad()),
    }
}

/// Reads a parameter of a process plug-in. The parameters of a shader are in its text.
fn parameter(v: &Value) -> Result<Param, String> {
    let name = text(v, "name", 60, true)?;
    let bad = |what: &str| format!("The parameter `{name}` in the manifest {what}");
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(bad("can have only letters, digits and `_` in its name"));
    }
    let kind = match v["type"].as_str() {
        Some("float") => ParamType::Float,
        Some("int") => ParamType::Int,
        Some("bool") => ParamType::Bool,
        Some("color") => ParamType::Color,
        Some("choice") => ParamType::Choice,
        _ => return Err(bad("needs a `type`: float, int, bool, color or choice")),
    };
    let number = |key: &str, other: f32| match &v[key] {
        Value::Null => Ok(other),
        n => n.as_f64().map(|n| n as f32).filter(|n| n.is_finite()).ok_or_else(|| bad(&format!("needs a number for `{key}`"))),
    };
    let label = text(v, "label", 100, false)?;
    let mut p = Param {
        label: if label.is_empty() { name.clone() } else { label },
        name: name.clone(),
        kind,
        unit: match v["unit"].as_str().unwrap_or("") {
            "" => Unit::None,
            "px" => Unit::Pixels,
            "%" => Unit::Percent,
            "deg" => Unit::Degrees,
            _ => return Err(bad("has an unknown `unit`. The units are px, % and deg")),
        },
        min: number("min", 0.0)?,
        max: number("max", 1.0)?,
        default: [0.0; 4],
        options: texts(v, "options", 100)?,
        span: Span::default(),
    };
    if p.min > p.max {
        return Err(bad("has a `min` that is larger than `max`"));
    }
    if kind == ParamType::Choice && p.options.len() < 2 {
        return Err(bad("needs at least 2 `options`"));
    }
    let given = &v["default"];
    if given.is_null() {
        p.default = [0.0f32.clamp(p.min, p.max), 0.0, 0.0, 0.0];
        if kind == ParamType::Color {
            p.default = [0.0, 0.0, 0.0, 1.0];
        }
    } else {
        if kind == ParamType::Color && parse_color(given).is_none() {
            return Err(bad("needs a color as `default`"));
        }
        let one = Map::from_iter([(name.clone(), given.clone())]);
        p.default = param_values(std::slice::from_ref(&p), &one)?[0];
    }
    Ok(p)
}

fn panel(file: &[u8]) -> Result<Value, String> {
    let v: Value = serde_json::from_slice(file).map_err(|e| format!("The file of the panel is not JSON: {e}"))?;
    let buttons = v["buttons"].as_array().filter(|b| !b.is_empty() && b.len() <= 64).ok_or("A panel needs 1 to 64 `buttons`")?;
    for b in buttons {
        text(b, "label", 100, true)?;
        let command = text(b, "command", 100, true)?;
        if !crate::session::command_catalog().iter().any(|c| c.id == command) {
            return Err(format!("The panel uses the unknown command `{command}`"));
        }
        if !(b["params"].is_null() || b["params"].is_object()) {
            return Err(format!("`params` of the button for `{command}` must be an object"));
        }
    }
    Ok(v)
}

/// Reads a package and does all checks. Nothing runs here.
pub fn read(data: &[u8]) -> Result<Plugin, String> {
    if data.len() > MAX_PACKAGE {
        return Err(format!("The package has more than {} MB", MAX_PACKAGE >> 20));
    }
    check_directory(data)?;
    let entries = zip::read_all_limited(data, MAX_UNPACKED)?;
    let mut names: Vec<String> = entries.iter().map(|e| e.name.to_lowercase()).collect();
    names.sort();
    // Some file systems do not see a difference between `A.txt` and `a.txt`.
    if let Some(w) = names.windows(2).find(|w| w[0] == w[1]) {
        return Err(format!("The package has two files with the name {:?}", w[0]));
    }
    if let Some(e) = entries.iter().find(|e| e.name.len() > 200 || e.name.chars().any(|c| c.is_control() || "<>\"|?*".contains(c))) {
        return Err(format!("The package has the unsafe file name {:?}", e.name));
    }
    let file = |name: &str| entries.iter().find(|e| e.name == name).map(|e| e.data.as_slice());
    let m: Value = serde_json::from_slice(file(MANIFEST).ok_or("The package has no manifest.json")?).map_err(|e| format!("manifest.json: {e}"))?;
    if !m.is_object() {
        return Err("manifest.json must be an object".into());
    }
    match m["api"].as_u64() {
        Some(API_VERSION) => {}
        Some(v) => return Err(format!("The plug-in uses version {v} of the interface, but this program has version {API_VERSION}")),
        None => return Err("The manifest has no `api`".into()),
    }
    let id = text(&m, "id", 100, true)?;
    let part = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if !id.split('.').all(part) || !id.contains('.') {
        return Err("`id` in the manifest must have the form `author.plugin-name`, with small letters, digits, `-` and `.`".into());
    }
    let version = parse_version(&text(&m, "version", 30, true)?).ok_or("`version` in the manifest must have the form 1.2.3")?;
    let need = text(&m, "minAppVersion", 30, false)?;
    if !need.is_empty() {
        let need = parse_version(&need).ok_or("`minAppVersion` in the manifest must have the form 1.2.3")?;
        let have = parse_version(env!("CARGO_PKG_VERSION")).unwrap_or([0; 3]);
        if need > have {
            return Err(format!("The plug-in needs version {} of the program, but this is version {}", version_text(need), version_text(have)));
        }
    }
    let kind_name = text(&m, "kind", 30, true)?;
    let kind = KINDS.iter().find(|k| k.0 == kind_name).map(|k| k.1);
    let kind = kind.ok_or_else(|| format!("The kind `{kind_name}` is not known. The kinds are {}", KINDS.map(|k| k.0).join(", ")))?;
    let permissions = texts(&m, "permissions", 10)?;
    if let Some(p) = permissions.iter().find(|p| !PERMISSIONS.contains(&p.as_str())) {
        return Err(format!("The permission `{p}` is not known. The permissions are {}", PERMISSIONS.join(", ")));
    }
    let runtime_name = text(&m, "runtime", 30, kind != Kind::Panel)?;
    let entry = |key: &str| -> Result<&[u8], String> {
        let name = text(&m, key, 200, true)?;
        file(&name).ok_or_else(|| format!("The package does not have the file {name:?} of `{key}`"))
    };
    let mut params = Vec::new();
    let runtime = match (runtime_name.as_str(), kind) {
        (_, Kind::Panel) => Runtime::Panel(panel(entry("entry")?)?),
        ("shader", Kind::ExportScript) => return Err("An export script needs the runtime `process`".into()),
        ("shader", _) => {
            let code = std::str::from_utf8(entry("entry")?).map_err(|_| "The shader is not UTF-8 text")?;
            let c = compile(code);
            c.ready().map_err(|e| format!("The shader of the plug-in has errors:\n{e}"))?;
            params = c.params.clone();
            Runtime::Shader(c)
        }
        ("process", _) => {
            if !permissions.iter().any(|p| p == "process") {
                return Err("A plug-in with the runtime `process` needs the permission `process`".into());
            }
            let command = texts(&m, "command", 64)?;
            let program = command.first().filter(|p| !p.is_empty()).ok_or("The manifest needs a `command` with the program and its arguments")?;
            let own = program.strip_prefix("{package}/").is_some_and(|f| file(f).is_some());
            if !own && (program.contains(['/', '\\']) || program.starts_with(['-', '.'])) {
                return Err("The first item of `command` must be the name of a program or a file of the package as {package}/name".into());
            }
            if let Value::Array(list) = &m["parameters"] {
                if list.len() > 64 {
                    return Err("The manifest has more than 64 parameters".into());
                }
                params = list.iter().map(parameter).collect::<Result<_, _>>()?;
                if let Some(p) = params.iter().enumerate().find(|(i, p)| params[..*i].iter().any(|o: &Param| o.name == p.name)) {
                    return Err(format!("The manifest has two parameters with the name `{}`", p.1.name));
                }
            }
            Runtime::Process(command)
        }
        (other, _) => return Err(format!("The runtime `{other}` is not known. The runtimes are shader and process")),
    };
    Ok(Plugin {
        id,
        name: text(&m, "name", 100, true)?,
        version,
        author: text(&m, "author", 200, false)?,
        description: text(&m, "description", 2000, false)?,
        license: text(&m, "license", 200, false)?,
        kind,
        runtime,
        categories: texts(&m, "categories", 10)?,
        permissions,
        params,
        files: entries.into_iter().map(|e| (e.name, e.data)).collect(),
        package: data.to_vec(),
    })
}

/// Makes a package from a shader text.
pub fn pack_shader(id: &str, name: &str, version: &str, kind: Kind, code: &str, more: &Map<String, Value>) -> Result<Vec<u8>, String> {
    let mut m = more.clone();
    for (k, v) in [
        ("id", json!(id)),
        ("name", json!(name)),
        ("version", json!(version)),
        ("api", json!(API_VERSION)),
        ("kind", json!(kind.name())),
        ("runtime", json!("shader")),
        ("entry", json!("main.rcsl")),
        ("permissions", json!(["pixels"])),
    ] {
        m.insert(k.into(), v);
    }
    let manifest = serde_json::to_vec_pretty(&Value::Object(m)).map_err(|e| e.to_string())?;
    let package = zip::write(&[(MANIFEST, &manifest, false), ("main.rcsl", code.as_bytes(), false)])?;
    read(&package)?;
    Ok(package)
}

/// All installed plug-ins with their typed parameters. A user interface builds its menu from it.
pub fn list(session: &StudioSession) -> &[Installed] {
    &session.v5.shader.plugins
}

pub fn describe(i: &Installed) -> Value {
    let p = &*i.plugin;
    json!({
        "id": p.id,
        "name": p.name,
        "version": version_text(p.version),
        "author": p.author,
        "description": p.description,
        "license": p.license,
        "kind": p.kind.name(),
        "runtime": match p.runtime { Runtime::Shader(_) => "shader", Runtime::Process(_) => "process", Runtime::Panel(_) => "panel" },
        "categories": p.categories,
        "permissions": p.permissions,
        "enabled": i.enabled,
        "parameters": p.params.iter().map(param_json).collect::<Vec<_>>(),
    })
}

fn position(session: &StudioSession, id: &str) -> Result<usize, String> {
    list(session).iter().position(|i| i.plugin.id == id).ok_or_else(|| format!("No plug-in with the id \"{id}\" is installed"))
}

/// Installs a package. A shader is ready at once. A plug-in that starts a program stays
/// disabled until the user enables it.
pub fn install(session: &mut StudioSession, data: &[u8], replace: bool) -> Result<Value, String> {
    let plugin = read(data)?;
    let mut all = list(session).to_vec();
    let enabled = !matches!(plugin.runtime, Runtime::Process(_));
    let old = all.iter().position(|i| i.plugin.id == plugin.id);
    let mut before = Value::Null;
    match old {
        Some(at) => {
            let have = all[at].plugin.version;
            if plugin.version <= have && !replace {
                return Err(format!(
                    "The plug-in \"{}\" is installed with version {}. Use `replace: true` to install version {}.",
                    plugin.id,
                    version_text(have),
                    version_text(plugin.version)
                ));
            }
            before = json!(version_text(have));
            // A new version of a program needs a new permission of the user.
            all[at] = Installed { enabled: enabled && all[at].enabled, plugin: Arc::new(plugin) };
        }
        None if all.len() >= MAX_PLUGINS => return Err(format!("The list can have {MAX_PLUGINS} plug-ins")),
        None => all.push(Installed { plugin: Arc::new(plugin), enabled }),
    }
    let at = old.unwrap_or(all.len() - 1);
    let mut result = describe(&all[at]);
    result["replacedVersion"] = before;
    session.v5.shader.plugins = Arc::new(all);
    Ok(result)
}

fn save(session: &StudioSession, p: &Params, name: &str, data: &[u8]) -> Result<Value, String> {
    let path = match p.str("path")?.filter(|s| !s.is_empty()) {
        Some(s) => session.io.write(s, data)?,
        None => session.io.write(session.io.default_output(name), data)?,
    };
    Ok(json!({"path": path.display().to_string(), "bytes": data.len()}))
}

pub fn dispatch(session: &mut StudioSession, id: &str, p: &Params) -> Result<Value, String> {
    if id == "plugin.list" {
        let list: Vec<Value> = list(session).iter().map(describe).collect();
        return Ok(json!({"plugins": list, "count": list.len(), "processesAllowed": session.io.allows_external_process()}));
    }
    if id == "plugin.install" {
        let data = session.io.read(p.required_str("path")?)?;
        return install(session, &data, p.bool("replace", false)?);
    }
    if id == "plugin.pack" {
        let code = super::code(session, p)?;
        let name = p.required_str("name")?;
        let kind = p.str_or("kind", "filter")?;
        let kind = KINDS.iter().find(|k| k.0 == kind).map(|k| k.1).ok_or_else(|| format!("The kind `{kind}` is not known"))?;
        let mut more = Map::new();
        for key in ["author", "description", "license"] {
            if let Some(v) = p.str(key)? {
                more.insert(key.into(), json!(v));
            }
        }
        let plugin_id = p.required_str("id")?;
        let package = pack_shader(plugin_id, name, p.str_or("version", "1.0.0")?, kind, &code, &more)?;
        return save(session, p, &format!("{plugin_id}.rcplugin"), &package);
    }
    let at = position(session, p.required_str("id")?)?;
    let plugin = list(session)[at].plugin.clone();
    match id {
        "plugin.info" => {
            let mut v = describe(&list(session)[at]);
            v["files"] = plugin.files.iter().map(|(n, d)| json!({"name": n, "bytes": d.len()})).collect();
            match &plugin.runtime {
                Runtime::Panel(p) => v["panel"] = p.clone(),
                Runtime::Process(c) => v["command"] = json!(c),
                Runtime::Shader(c) => v["passes"] = json!(c.passes),
            }
            Ok(v)
        }
        "plugin.export" => save(session, p, &format!("{}-{}.rcplugin", plugin.id, version_text(plugin.version)), &plugin.package),
        "plugin.enable" | "plugin.disable" => {
            let enabled = id == "plugin.enable";
            if enabled && matches!(plugin.runtime, Runtime::Process(_)) {
                if !session.io.allows_external_process() {
                    return Err("This session cannot start other programs, so this plug-in cannot be enabled".into());
                }
                if !p.bool("allowProcess", false)? {
                    return Err(format!(
                        "The plug-in \"{}\" starts another program on this computer, with the rights of the user. Use `allowProcess: true` to allow this.",
                        plugin.name
                    ));
                }
            }
            let mut all = list(session).to_vec();
            all[at].enabled = enabled;
            session.v5.shader.plugins = Arc::new(all);
            Ok(json!({"id": plugin.id, "enabled": enabled}))
        }
        "plugin.remove" => {
            let mut all = list(session).to_vec();
            all.remove(at);
            let count = all.len();
            session.v5.shader.plugins = Arc::new(all);
            Ok(json!({"id": plugin.id, "removed": true, "count": count}))
        }
        "plugin.run" => {
            if !list(session)[at].enabled {
                return Err(format!("The plug-in \"{}\" is disabled. Enable it first with `plugin.enable`.", plugin.name));
            }
            run(session, &plugin, p)
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}

fn run(session: &mut StudioSession, plugin: &Plugin, p: &Params) -> Result<Value, String> {
    let request = RunRequest::read(p)?;
    let command = match &plugin.runtime {
        Runtime::Shader(c) => {
            let mut v = run_compiled(session, c, &request, &plugin.name)?;
            v["id"] = json!(plugin.id);
            return Ok(v);
        }
        Runtime::Panel(_) => return Err("A panel has no result. The user interface shows its buttons.".into()),
        Runtime::Process(command) => command,
    };
    let used = param_values(&plugin.params, &object(p, "params")?)?;
    let values: Map<String, Value> = plugin.params.iter().zip(used).map(|(p, v)| (p.name.clone(), value_json(p, v))).collect();
    let t = target(session);
    let color = |c: crate::rt_core::color::Rgba8| [c.r, c.g, c.b, c.a];
    let job = process::Job {
        id: &plugin.id,
        command,
        files: &plugin.files,
        settings: json!({
            "kind": plugin.kind.name(),
            "params": values,
            "time": request.time,
            "seed": request.seed,
            "foreground": color(session.foreground),
            "background": color(session.background),
        }),
        image: &t.surface,
        limit: std::time::Duration::from_millis(p.u32("timeoutMs", 30_000, 100..=600_000)? as u64),
        cancel: None,
        progress: None,
    };
    let result = process::run(&session.io, &job)?;
    match result {
        process::Output::File { data, extension } if plugin.kind == Kind::ExportScript => {
            let mut v = save(session, p, &format!("{}.{extension}", plugin.id), &data)?;
            v["id"] = json!(plugin.id);
            Ok(v)
        }
        process::Output::Image(out) if plugin.kind != Kind::ExportScript => {
            let size = (out.w, out.h);
            apply(session, out, t.in_place, &plugin.name)?;
            Ok(json!({"ok": true, "id": plugin.id, "width": size.0, "height": size.1, "newLayer": !t.in_place, "parameters": values}))
        }
        _ => Err(format!("The plug-in \"{}\" sent a result that does not agree with its kind", plugin.name)),
    }
}

fn apply(session: &mut StudioSession, out: Surface, in_place: bool, label: &str) -> Result<(), String> {
    if in_place {
        return edit_active(session, label, |_| Ok(out));
    }
    session.push_history(label);
    session.replace_or_add_raster_pixels("Plug-in Output", out);
    Ok(())
}
