//! The plug-ins panel: packages (`.rcplugin`) that a person installed, and the filters that come with the application.
//!
//! The engine checks, installs and runs packages (`plugin.*`). Its list belongs to one session, but the application has a
//! session for each document. So this file keeps one list for all documents ([`Store`]), and writes it to the settings folder.

use std::cell::{Ref, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rattlecraft_engine::formats_pro::PluginDef;
use rattlecraft_engine::studio5::shader::plugins::{self as engine, Installed, Kind, Plugin, Runtime};
use rattlecraft_engine::studio5::shader::presets::Preset;
use rattlecraft_engine::studio5::zip;
use rune::{El, Tx, col, el, row, text};
use serde_json::{Map, Value, json};

use super::W;
use super::ai::{Control, Values, all_values, controls};
use crate::app::AppState;
use crate::commands;
use crate::dialogs::shader;
use crate::prefs;
use crate::ui::tokens::*;
use crate::ui::{Button, Edit, Look, Ui, icons, measure};

/// The format of the shader files that this panel wrote before the engine had packages.
const OLD_FORMAT: &str = "rattlecraft-shader";
const PRESET_FORMAT: &str = "rattlecraft-shader-presets";
const MANIFEST: &str = "manifest.json";
const DISABLED: &str = "disabled.json";
/// The limits of a folder. The engine has the same limits for a package.
const MAX_FILES: usize = 256;
const MAX_BYTES: u64 = 32 << 20;

#[derive(Default)]
pub struct State {
    /// The row that shows its details, by key.
    open: Option<String>,
    /// The lists for all documents. None until the first use.
    store: RefCell<Option<Store>>,
    /// The package that waits for the decision of the person.
    pending: Option<Pending>,
    /// The settings that a person changed, by the id of the plug-in.
    values: HashMap<String, Values>,
    /// The name and the text that the shader editor used last.
    pub draft: Option<(String, String)>,
}

#[derive(Clone, Default)]
struct Store {
    plugins: Arc<Vec<Installed>>,
    presets: Arc<Vec<Preset>>,
}

struct Pending {
    data: Vec<u8>,
    plugin: Plugin,
    /// The version that is installed now.
    old: Option<[u32; 3]>,
}

fn version(v: [u32; 3]) -> String {
    format!("{}.{}.{}", v[0], v[1], v[2])
}

fn starts_program(p: &Plugin) -> bool {
    matches!(p.runtime, Runtime::Process(_))
}

// ---- The lists for all documents ----

fn folder(st: &AppState) -> Option<PathBuf> {
    // A test never uses the folder of the user.
    if st.headless { None } else { Some(prefs::folder()?.join("plugins")) }
}

fn load(st: &AppState) -> Store {
    let Some(dir) = folder(st) else {
        return Store::default();
    };
    let json = |p: PathBuf| std::fs::read(p).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).unwrap_or(Value::Null);
    let off = json(dir.join(DISABLED));
    let is_off = |id: &str| off.as_array().is_some_and(|a| a.iter().any(|v| v == id));
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir).map(|d| d.flatten().map(|f| f.path()).collect()).unwrap_or_default();
    // Packages first: an old file with the same plug-in and the same version then has no effect.
    paths.sort_by_key(|p| (p.extension().is_none_or(|e| e != "rcplugin"), p.clone()));
    let mut list: Vec<Installed> = Vec::new();
    for p in paths.iter().filter(|p| p.file_name().is_none_or(|n| n != DISABLED)).take(500) {
        // A damaged file does not stop the others.
        let Ok(plugin) = package_file(p).and_then(|d| engine::read(&d)) else {
            continue;
        };
        // A plug-in that starts a program needs a new permission after each start of the application.
        let enabled = !starts_program(&plugin) && !is_off(&plugin.id);
        let new = Installed { plugin: Arc::new(plugin), enabled };
        match list.iter_mut().find(|i| i.plugin.id == new.plugin.id) {
            Some(i) if i.plugin.version < new.plugin.version => *i = new,
            Some(_) => {}
            None => list.push(new),
        }
    }
    let presets = dir.parent().map_or(Value::Null, |d| json(d.join("shader-presets.json")));
    let presets = presets["presets"].as_array().map_or(&[][..], Vec::as_slice).iter().filter_map(|p| {
        Some(Preset {
            name: p["name"].as_str()?.into(),
            code: p["code"].as_str()?.into(),
            params: p["params"].as_object().cloned().unwrap_or_default(),
        })
    });
    Store { plugins: Arc::new(list), presets: Arc::new(presets.collect()) }
}

fn store(st: &AppState) -> Ref<'_, Store> {
    if st.panels.plugins.store.borrow().is_none() {
        let s = load(st);
        *st.panels.plugins.store.borrow_mut() = Some(s);
    }
    Ref::map(st.panels.plugins.store.borrow(), |s| s.as_ref().expect("the lines above fill it"))
}

/// The presets that the person saved.
pub fn presets(st: &AppState) -> Arc<Vec<Preset>> {
    store(st).presets.clone()
}

fn find(st: &AppState, id: &str) -> Option<Installed> {
    store(st).plugins.iter().find(|i| i.plugin.id == id).cloned()
}

/// Runs a function of the engine with the lists of the application, and keeps the lists after it.
fn with_lists<R>(st: &mut AppState, f: impl FnOnce(&mut AppState) -> R) -> R {
    let s = store(st).clone();
    let lists = &mut st.session_mut().v5.shader;
    (lists.plugins, lists.presets) = (s.plugins, s.presets);
    let result = f(st);
    let lists = &st.session().v5.shader;
    let s = Store { plugins: lists.plugins.clone(), presets: lists.presets.clone() };
    *st.panels.plugins.store.get_mut() = Some(s);
    result
}

/// Runs a command for plug-ins or presets. An error becomes a message.
pub fn command(st: &mut AppState, id: &str, params: &Value) -> Option<Value> {
    with_lists(st, |st| st.apply(id, params))
}

fn write(st: &mut AppState, path: &Path, data: &[u8]) {
    let result = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(path, data));
    if let Err(e) = result {
        st.error(format!("The settings folder cannot be changed, so this change is lost when the application closes. {e}"));
    }
}

/// Writes the names of the disabled plug-ins.
fn write_disabled(st: &mut AppState) {
    let Some(dir) = folder(st) else { return };
    let off: Vec<String> = store(st).plugins.iter().filter(|i| !i.enabled && !starts_program(&i.plugin)).map(|i| i.plugin.id.clone()).collect();
    write(st, &dir.join(DISABLED), json!(off).to_string().as_bytes());
}

/// Saves a preset, or replaces the preset with the same name.
pub fn save_preset(st: &mut AppState, name: &str, code: &str, params: &Value) -> bool {
    let done = command(st, "shader.presets.save", &json!({"name": name, "code": code, "params": params, "replace": true}));
    if done.is_some() {
        write_presets(st);
        st.info(format!("Saved the preset {name}."));
    }
    done.is_some()
}

pub fn delete_preset(st: &mut AppState, name: &str) {
    if command(st, "shader.presets.delete", &json!({"name": name})).is_some() {
        write_presets(st);
        st.info(format!("Deleted the preset {name}."));
    }
}

fn write_presets(st: &mut AppState) {
    let Some(file) = folder(st).and_then(|d| Some(d.parent()?.join("shader-presets.json"))) else {
        return;
    };
    let list: Vec<Value> = presets(st).iter().map(|p| json!({"name": p.name, "code": p.code, "params": p.params})).collect();
    write(st, &file, json!({"format": PRESET_FORMAT, "version": 1, "presets": list}).to_string().as_bytes());
}

// ---- Packages ----

/// An id for a package that a person makes here: small letters, digits and `-`.
fn own_id(name: &str) -> String {
    let plain: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).take(60).collect();
    let parts: Vec<&str> = plain.split('-').filter(|p| !p.is_empty()).collect();
    format!("local.{}", if parts.is_empty() { "shader".to_string() } else { parts.join("-") })
}

fn pack(name: &str, number: [u32; 3], author: &str, help: &str, code: &str) -> Result<Vec<u8>, String> {
    let more = Map::from_iter([("author".to_string(), json!(author)), ("description".to_string(), json!(help))]);
    engine::pack_shader(&own_id(name), name, &version(number), Kind::Filter, code, &more)
}

/// The bytes of a package: from a package, from the `manifest.json` of a folder, or from a shader text.
fn package_file(path: &Path) -> Result<Vec<u8>, String> {
    let fail = |e: std::io::Error| format!("The file cannot be read. {e}");
    if path.file_name().is_some_and(|n| n == MANIFEST) {
        return package_folder(path.parent().ok_or("The folder of the plug-in is missing.")?);
    }
    if std::fs::metadata(path).map_err(fail)?.len() > MAX_BYTES {
        return Err("The file is too large for a plug-in. The limit is 32 MB.".into());
    }
    let data = std::fs::read(path).map_err(fail)?;
    if data.starts_with(b"PK") {
        return Ok(data);
    }
    let source = String::from_utf8(data).map_err(|_| "This file is not a plug-in and not a shader text.".to_string())?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    match serde_json::from_str::<Value>(&source) {
        Ok(v) if v["format"] == OLD_FORMAT => {
            let word = |k: &str| v[k].as_str().unwrap_or_default();
            let name = if word("name").trim().is_empty() { stem.as_str() } else { word("name") };
            pack(name, [1, 0, 0], word("author"), word("description"), word("source"))
        }
        Ok(v) if v.is_object() => {
            Err("This file is not a plug-in. Choose an .rcplugin file, the manifest.json of a folder, or a shader text.".into())
        }
        _ => pack(&stem, [1, 0, 0], "", &shader::first_comment(&source), &source),
    }
}

fn package_folder(dir: &Path) -> Result<Vec<u8>, String> {
    let fail = |e: std::io::Error| format!("The folder cannot be read. {e}");
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut open = vec![(dir.to_path_buf(), String::new())];
    let mut total = 0;
    while let Some((at, prefix)) = open.pop() {
        for f in std::fs::read_dir(&at).map_err(fail)? {
            let f = f.map_err(fail)?;
            let name = f.file_name().to_string_lossy().into_owned();
            let kind = f.file_type().map_err(fail)?;
            // Hidden files and links do not belong to a package.
            if name.starts_with('.') || kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                open.push((f.path(), format!("{prefix}{name}/")));
                continue;
            }
            total += f.metadata().map_err(fail)?.len();
            if files.len() >= MAX_FILES || total > MAX_BYTES {
                return Err("The folder is too large for a plug-in. The limits are 256 files and 32 MB.".into());
            }
            files.push((format!("{prefix}{name}"), std::fs::read(f.path()).map_err(fail)?));
        }
    }
    files.sort();
    let entries: Vec<(&str, &[u8], bool)> = files.iter().map(|(n, d)| (n.as_str(), d.as_slice(), false)).collect();
    zip::write(&entries)
}

/// The source text of a plug-in with the runtime `shader`.
pub fn shader_text(p: &Plugin) -> Option<String> {
    let file = |name: &str| p.files.iter().find(|f| f.0 == name).map(|f| f.1.as_slice());
    let manifest: Value = serde_json::from_slice(file(MANIFEST)?).ok()?;
    matches!(p.runtime, Runtime::Shader(_)).then_some(())?;
    String::from_utf8(file(manifest["entry"].as_str()?)?.to_vec()).ok()
}

/// Name and source text of a shader file or of a plug-in file, for the editor.
pub fn read_shader(path: &Path) -> Result<(String, String), String> {
    if path.extension().is_none_or(|e| e != "rcplugin" && e != "json") {
        // The editor also opens a text with errors.
        let text = std::fs::read(path).map_err(|e| format!("The file cannot be read. {e}"))?;
        let text = String::from_utf8(text).map_err(|_| "This file is not a shader text.".to_string())?;
        return Ok((path.file_stem().unwrap_or_default().to_string_lossy().into_owned(), text));
    }
    let p = engine::read(&package_file(path)?)?;
    let text = shader_text(&p).ok_or("This plug-in has no shader text.")?;
    Ok((p.name, text))
}

/// Checks a package and shows what it may do. Nothing is installed yet.
fn ask(st: &mut AppState, data: Vec<u8>) {
    match engine::read(&data) {
        Ok(plugin) => {
            let old = find(st, &plugin.id).map(|i| i.plugin.version);
            st.panels.plugins.pending = Some(Pending { data, plugin, old });
            st.show_panel(super::Panel::Plugins);
        }
        Err(e) => st.error(format!("The plug-in cannot be installed. {e}")),
    }
}

fn choose(st: &mut AppState, tx: &mut Tx) {
    st.commit_typing();
    st.pick_file(|st, path| match package_file(&path) {
        Ok(data) => ask(st, data),
        Err(e) => st.error(e),
    });
    st.flush(tx);
}

/// Installs a package after the person agreed.
fn install(st: &mut AppState, data: &[u8]) -> Option<String> {
    let result = with_lists(st, |st| engine::install(st.session_mut(), data, true));
    st.touch();
    let v = match result {
        Ok(v) => v,
        Err(e) => {
            st.error(format!("The plug-in cannot be installed. {e}"));
            return None;
        }
    };
    let id = v["id"].as_str().unwrap_or_default().to_string();
    if let Some(dir) = folder(st) {
        write(st, &dir.join(format!("{id}.rcplugin")), data);
    }
    st.panels.plugins.open = Some(id.clone());
    Some(id)
}

fn accept(st: &mut AppState) {
    let Some(p) = st.panels.plugins.pending.take() else {
        return;
    };
    if install(st, &p.data).is_some() {
        st.info(if starts_program(&p.plugin) {
            format!("Installed {}. It is off until you allow its program.", p.plugin.name)
        } else {
            format!("Installed {}.", p.plugin.name)
        });
    }
}

/// Makes a plug-in from the text of the shader editor. A plug-in with the same name gets the next version.
pub fn from_shader(st: &mut AppState, name: &str, code: &str, values: &Values) {
    let number = find(st, &own_id(name)).map_or([1, 0, 0], |i| [i.plugin.version[0], i.plugin.version[1], i.plugin.version[2].saturating_add(1)]);
    match pack(name, number, "", &shader::first_comment(code), code) {
        Ok(data) => {
            if let Some(id) = install(st, &data) {
                st.panels.plugins.values.insert(id, values.clone());
                st.info(format!("{name} {} is in the Plug-ins panel.", version(number)));
            }
        }
        Err(e) => st.error(format!("The plug-in cannot be made. {e}")),
    }
}

fn set_enabled(st: &mut AppState, id: &str, on: bool) {
    let p = if on { json!({"id": id, "allowProcess": true}) } else { json!({"id": id}) };
    if command(st, if on { "plugin.enable" } else { "plugin.disable" }, &p).is_some() {
        write_disabled(st);
    }
}

fn remove(st: &mut AppState, id: &str) {
    let Some(i) = find(st, id) else { return };
    if command(st, "plugin.remove", &json!({"id": id})).is_none() {
        return;
    }
    // An old file can have the same plug-in under another name.
    let files = folder(st).and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten().map(|f| f.path());
    for path in files.filter(|p| package_file(p).and_then(|d| engine::read(&d)).is_ok_and(|p| p.id == id)) {
        if let Err(e) = std::fs::remove_file(&path) {
            st.error(format!("The file of the plug-in cannot be removed. {e}"));
        }
    }
    st.panels.plugins.open = None;
    st.panels.plugins.values.remove(id);
    st.info(format!("Removed {}.", i.plugin.name));
}

fn export(st: &mut AppState, id: &str) {
    if let Some(v) = command(st, "plugin.export", &json!({"id": id})) {
        st.info(format!("Saved {}", v["path"].as_str().unwrap_or_default()));
    }
}

fn list_of(p: &Plugin) -> Vec<Control> {
    p.params.iter().map(shader::control).collect()
}

/// Runs a plug-in on the active layer. The result is one undo step.
fn run(st: &mut AppState, id: &str) {
    st.commit_typing();
    let Some(i) = find(st, id) else { return };
    let values = st.panels.plugins.values.get(id).cloned().unwrap_or_default();
    let params = json!({"id": id, "params": all_values(&list_of(&i.plugin), &values)});
    if let Some(v) = command(st, "plugin.run", &params) {
        let name = &i.plugin.name;
        st.info(match v["path"].as_str() {
            Some(path) => format!("{name} saved {path}"),
            None => format!("{name} is ready."),
        });
    }
}

/// The command of a plug-in that comes with the application.
fn command_of(p: &PluginDef) -> Option<&'static str> {
    let mut id = String::from("filter.plugin.");
    let mut upper = false;
    for c in p.id.chars() {
        match c {
            '_' => upper = true,
            c if std::mem::take(&mut upper) => id.extend(c.to_uppercase()),
            c => id.push(c),
        }
    }
    // The name of one command is shorter than the id of its plug-in.
    [id.as_str(), id.trim_end_matches("Split")].into_iter().find_map(commands::spec).map(|s| s.id)
}

// ---- View ----

pub fn header(ui: &Ui) -> Option<El> {
    Some(
        row().gap(2.0).child(ui.icon_btn_sm("plugins-editor", &icons::CODE, "New shader", Look::Idle).on_press(new_shader)).child(
            ui.icon_btn_sm("plugins-install", &icons::IMPORT, "Install a package, or a folder by its manifest.json", Look::Idle).on_press(choose),
        ),
    )
}

fn new_shader(st: &mut AppState) {
    shader::open(st);
}

/// What a row shows.
struct Entry<'a> {
    key: String,
    name: &'a str,
    /// Version and author.
    origin: String,
    help: &'a str,
    /// The name of the button, and what it does. None for a plug-in that is off.
    action: Option<&'a str>,
}

pub fn view(ui: &Ui) -> El {
    let s = ui.s;
    let mut list = col().w(W).pt(2.0).gap(2.0);
    if let Some(p) = &s.panels.plugins.pending {
        list = list.child(question(ui, p)).child(ui.gap(12.0));
    }
    list = list.child(ui.section("Installed"));
    let own = store(s).plugins.clone();
    if own.is_empty() {
        list = list
            .child(ui.paragraph("A plug-in adds a filter, a generator or a panel. Write a shader and save it as a plug-in, or install a package.", W))
            .child(ui.gap(6.0))
            .child(row().child(ui.btn("plugins-new", "New shader", Button::Secondary).on_press(new_shader)))
            .child(ui.gap(8.0));
    }
    for i in own.iter() {
        let p = &i.plugin;
        let author = if p.author.is_empty() { "unknown author" } else { p.author.as_str() };
        let is_panel = matches!(p.runtime, Runtime::Panel(_));
        let e = Entry {
            key: p.id.clone(),
            name: &p.name,
            origin: format!("{} · {author}", version(p.version)),
            help: &p.description,
            action: (i.enabled && !is_panel).then_some("Run"),
        };
        let id = p.id.clone();
        list = list.child(entry(ui, &e, move |st| run(st, &id), || details(ui, i)));
    }
    list = list.child(ui.section("Included"));
    for p in &s.session().plugins {
        let Some(id) = command_of(p) else { continue };
        let e = Entry {
            key: format!("included-{}", p.id),
            name: &p.name,
            origin: format!("Included · {}", p.author),
            help: &p.description,
            action: Some("Run"),
        };
        list = list.child(entry(
            ui,
            &e,
            move |st| {
                st.cmd(id);
            },
            || el().w(1.0).h(1.0),
        ));
    }
    list
}

/// What a plug-in may do. The text for a program is a warning.
fn permissions(ui: &Ui, p: &Plugin, w: f32) -> El {
    let t = ui.t;
    let mut out = col().w(w).gap(6.0).child(ui.label2("Permissions"));
    let mut line = |warn: bool, text: &str| {
        let icon = if warn { ui.icon(&icons::WARNING, 14.0, t.danger) } else { ui.icon(&icons::CHECK, 14.0, t.text3) };
        out = std::mem::replace(&mut out, el()).child(row().w(w).gap(8.0).child(icon).child(ui.paragraph(text, w - 22.0)));
    };
    if p.permissions.iter().any(|k| k == "pixels") {
        line(false, "Reads and changes the pixels of the active layer.");
    }
    if matches!(p.runtime, Runtime::Panel(_)) {
        line(false, "Shows buttons that run commands of RattleCraft.");
    }
    if let Runtime::Process(c) = &p.runtime {
        line(
            true,
            "Starts a program on this computer. The program has no sandbox: it can do all that you can do, for example read and delete files, and use the network. Allow it only if you trust the author.",
        );
        line(true, &format!("Program: {}", c.join(" ")));
    } else {
        line(false, "Cannot read files, use the network or start programs.");
    }
    out
}

/// The package that a person chose: what it is, what it may do, and the decision.
fn question(ui: &Ui, p: &Pending) -> El {
    let w = W - 24.0;
    let g = &p.plugin;
    let author = if g.author.is_empty() { "unknown author" } else { g.author.as_str() };
    let mut out = col()
        .w(w)
        .gap(8.0)
        .child(text(measure::fit(&format!("Install {}?", g.name), w, 12.0, 600.0)).font(TY_SEMI).color(ui.t.text))
        .child(ui.hint(measure::fit(&format!("{} · {author} · {}", version(g.version), g.id), w, 11.0, 450.0)));
    if !g.description.is_empty() {
        out = out.child(ui.paragraph(g.description.as_str(), w));
    }
    if let Some(old) = p.old {
        out = out.child(ui.paragraph(format!("This replaces version {}.", version(old)), w));
    }
    let answer = row()
        .gap(8.0)
        .child(ui.btn("plugin-accept", if p.old.is_some() { "Replace" } else { "Install" }, Button::Primary).on_press(accept))
        .child(ui.btn("plugin-refuse", "Cancel", Button::Secondary).on_press(|st: &mut AppState| st.panels.plugins.pending = None));
    el().w(W)
        .padding(12.0)
        .radius(size::R_POPOVER)
        .fill(ui.t.raised)
        .border(1.0, ui.t.line_strong)
        .child(out.child(permissions(ui, g, w)).child(answer))
}

fn entry(ui: &Ui, e: &Entry, run: impl Fn(&mut AppState) + 'static, more: impl FnOnce() -> El) -> El {
    let t = ui.t;
    let open = ui.s.panels.plugins.open.as_deref() == Some(e.key.as_str());
    let enabled = !ui.s.home && ui.s.active_layer().is_some();
    let action = e.action.unwrap_or("Run");
    let text_w = W - 8.0 - 16.0 - 16.0 - Ui::btn_w(action) - 4.0;
    let key = e.key.clone();
    let button = match e.action {
        Some(a) if enabled => ui.btn_look(format!("plugin-run-{key}"), a, Button::Secondary, Look::Idle).on_press(run),
        Some(a) => ui.btn_look(format!("plugin-run-{key}"), a, Button::Secondary, Look::Disabled),
        None => el().w(1.0).h(1.0),
    };
    let head = row()
        .key(format!("plugin-row-{key}"))
        .role("button")
        .w(W)
        .h(44.0)
        .px(4.0)
        .gap(8.0)
        .radius(size::R_BUTTON)
        .items_center()
        .hover(t.hover)
        .hit()
        .on_press(move |st: &mut AppState| {
            st.commit_typing();
            let open = &mut st.panels.plugins.open;
            *open = (open.as_ref() != Some(&key)).then(|| key.clone());
        })
        .child(ui.icon(&icons::PLUGIN, 16.0, t.text2))
        .child(
            col()
                .w(text_w)
                .gap(1.0)
                .child(ui.text(measure::fit(e.name, text_w, 12.0, 450.0), TY, if e.action.is_some() { t.text } else { t.text2 }))
                .child(ui.hint(measure::fit(&e.origin, text_w, 11.0, 450.0))),
        )
        .child(ui.spacer())
        .child(button);
    let mut out = col().w(W).child(head);
    if open {
        let w = W - 36.0;
        let mut inner = col().w(w).gap(8.0);
        if !e.help.is_empty() {
            inner = inner.child(ui.paragraph(e.help, w));
        }
        out = out.child(col().w(W).px(28.0).pt(4.0).child(inner.child(more())).child(ui.gap(12.0)));
    }
    out
}

/// Permissions, settings and the buttons of an installed plug-in.
fn details(ui: &Ui, i: &Installed) -> El {
    let w = W - 36.0;
    let p = &i.plugin;
    let id = p.id.clone();
    let mut out = col().w(w).gap(8.0).child(permissions(ui, p, w));
    if starts_program(p) && !i.enabled {
        let id = id.clone();
        out = out.child(ui.paragraph("The permission ends when the application closes.", w)).child(
            row().child(ui.btn("plugin-allow", "Allow this program", Button::Primary).on_press(move |st: &mut AppState| set_enabled(st, &id, true))),
        );
    } else {
        let id = id.clone();
        out = out.child(el().w(w).child(ui.switch_row("plugin-enabled", "Enabled", i.enabled, move |st, on| set_enabled(st, &id, on))));
    }
    if let (Runtime::Panel(v), true) = (&p.runtime, i.enabled) {
        for (n, b) in v["buttons"].as_array().into_iter().flatten().enumerate() {
            let (id, params) =
                (b["command"].as_str().unwrap_or_default().to_string(), if b["params"].is_object() { b["params"].clone() } else { json!({}) });
            let press = move |st: &mut AppState| {
                st.run(&id, params.clone());
            };
            out =
                out.child(row().child(ui.btn(format!("plugin-button-{n}"), b["label"].as_str().unwrap_or("Run"), Button::Secondary).on_press(press)));
        }
    }
    let list = list_of(p);
    if !list.is_empty() {
        let none = Values::new();
        let id = id.clone();
        let values = ui.s.panels.plugins.values.get(&p.id).unwrap_or(&none);
        out = out.child(controls(ui, &format!("plugin-{}", p.id), &list, values, w, move |st, key, v, e| {
            if e != Edit::Begin {
                st.panels.plugins.values.entry(id.clone()).or_default().insert(key.to_string(), v);
            }
        }));
    }
    let mut buttons = row().gap(8.0);
    if let Some(code) = shader_text(p) {
        let (name, id) = (p.name.clone(), id.clone());
        buttons = buttons.child(ui.btn("plugin-edit", "Edit", Button::Secondary).on_press(move |st: &mut AppState| {
            let values = st.panels.plugins.values.get(&id).cloned().unwrap_or_default();
            shader::open_source(st, &name, &code, values);
        }));
    }
    let copy = id.clone();
    out.child(
        buttons
            .child(ui.btn("plugin-export", "Export", Button::Secondary).on_press(move |st: &mut AppState| export(st, &copy)))
            .child(ui.btn("plugin-remove", "Remove", Button::Quiet).on_press(move |st: &mut AppState| remove(st, &id))),
    )
}

// ---- Scenes and tests ----

fn example(name: &str) -> Vec<u8> {
    pack(name, [1, 2, 0], "Studio North", "Makes the picture darker.", DARK).unwrap_or_default()
}

const DARK: &str =
    "// Makes the picture darker.\nparam float amount = 0.5 [0, 1] \"Amount\";\nvec4 c = src(coord);\ncolor = vec4(c.rgb * (1.0 - amount), c.a);\n";

pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![
        ("plugins-panel", |s| {
            s.panel = Some(super::Panel::Plugins);
            install(s, &example("Night"));
            install(s, &example("Evening"));
        }),
        ("plugins-panel-install", |s| ask(s, example("Night"))),
        ("plugins-panel-empty", |s| s.panel = Some(super::Panel::Plugins)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(s: &AppState) -> Vec<u8> {
        s.session().doc.layers[0].pixels.data.clone()
    }

    #[test]
    fn a_package_waits_for_the_person_and_then_runs() {
        let mut s = AppState::new(true);
        s.select_layer(0);
        ask(&mut s, example("Night"));
        assert!(s.panels.plugins.pending.is_some() && store(&s).plugins.is_empty(), "nothing is installed yet");
        accept(&mut s);
        let id = store(&s).plugins[0].plugin.id.clone();
        assert_eq!(id, "local.night");

        let (steps, before) = (s.session().past.len(), pixels(&s));
        run(&mut s, &id);
        assert_eq!(s.session().past.len(), steps + 1);
        assert_ne!(pixels(&s), before);
        s.cmd("edit.undo");
        assert_eq!(pixels(&s), before);

        set_enabled(&mut s, &id, false);
        run(&mut s, &id);
        assert_eq!(pixels(&s), before, "a plug-in that is off does not run");
        remove(&mut s, &id);
        assert!(store(&s).plugins.is_empty());
    }

    #[test]
    fn a_shader_from_the_editor_gets_the_next_version() {
        let mut s = AppState::new(true);
        for want in ["1.0.0", "1.0.1"] {
            from_shader(&mut s, "My Night", DARK, &Values::new());
            assert_eq!(store(&s).plugins.len(), 1);
            assert_eq!(version(store(&s).plugins[0].plugin.version), want);
        }
        let p = store(&s).plugins[0].plugin.clone();
        assert_eq!(shader_text(&p).as_deref(), Some(DARK));
    }

    #[test]
    fn plug_ins_and_presets_are_the_same_in_all_documents() {
        let mut s = AppState::new(true);
        install(&mut s, &example("Night"));
        assert!(save_preset(&mut s, "Dark", DARK, &json!({"amount": 0.25})));
        s.add_doc(rattlecraft_engine::session::StudioSession::new_blank("Second", 8, 8, rattlecraft_engine::color::Rgba8::white()));
        assert_eq!((store(&s).plugins.len(), presets(&s).len()), (1, 1));
        run(&mut s, "local.night");
        assert_ne!(s.session().doc.layers[0].pixels.data[0], 255);
        delete_preset(&mut s, "Dark");
        assert!(presets(&s).is_empty());
    }

    #[test]
    fn a_wrong_package_gives_a_message() {
        let mut s = AppState::new(true);
        ask(&mut s, b"PK\x03\x04 nothing".to_vec());
        assert!(s.panels.plugins.pending.is_none());
        assert!(s.visible_toasts().any(|(_, t)| t.text.contains("cannot be installed")));
        assert_eq!(own_id("  Wärme & Licht 2 "), "local.w-rme-licht-2");
        assert_eq!(own_id("***"), "local.shader");
    }

    #[test]
    fn each_included_plug_in_has_a_command() {
        let s = AppState::new(true);
        for p in &s.session().plugins {
            assert!(command_of(p).is_some(), "{}", p.id);
        }
    }
}
