//! The Plug-ins panel: filters that come with the application, and shaders that a person installs.
//!
//! An installed plug-in is a small JSON file with a name, a version, an author and the source text of a shader. The files
//! are in the folder `plugins` of the settings. A plug-in has no access to files or to the network, because a shader can
//! only calculate colors.

use std::cell::{Ref, RefCell};
use std::path::{Path, PathBuf};

use rattlecraft_engine::formats_pro::PluginDef;
use rune::{El, Tx, col, el, row};
use serde_json::{Value, json};

use super::W;
use super::ai::{Control, Values, controls};
use crate::app::AppState;
use crate::commands;
use crate::dialogs::shader;
use crate::prefs;
use crate::ui::tokens::*;
use crate::ui::{Button, Edit, Look, Ui, icons, measure};

/// A plug-in file cannot be larger.
const MAX_FILE: usize = 1 << 20;
const FORMAT: &str = "rattlecraft-shader";

#[derive(Default)]
pub struct State {
    /// The row that shows its details, by key.
    open: Option<String>,
    /// The plug-ins of the settings folder. None until the first use.
    installed: RefCell<Option<Vec<Package>>>,
}

/// A shader with a name, in a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub author: String,
    pub help: String,
    pub source: String,
    /// The values of the settings.
    pub values: Values,
}

impl Package {
    fn to_json(&self) -> Value {
        json!({
            "format": FORMAT,
            "name": self.name,
            "version": self.version,
            "author": self.author,
            "description": self.help,
            "source": self.source,
            "values": self.values,
        })
    }

    /// Reads a plug-in file, or a plain text file with only the source of a shader.
    fn parse(text: &str) -> Result<Package, String> {
        let p = match serde_json::from_str::<Value>(text) {
            Ok(v) if v.is_object() => {
                if v["format"] != json!(FORMAT) {
                    return Err("This file is not a shader plug-in of RattleCraft.".into());
                }
                let word = |key: &str, max: usize| v[key].as_str().unwrap_or_default().chars().filter(|c| !c.is_control()).take(max).collect::<String>();
                Package {
                    name: word("name", 80),
                    version: word("version", 20),
                    author: word("author", 80),
                    help: word("description", 400),
                    source: v["source"].as_str().ok_or("The plug-in has no source text.")?.to_string(),
                    values: v["values"].as_object().cloned().unwrap_or_default(),
                }
            }
            _ => Package { source: text.to_string(), ..Package::default() },
        };
        match shader::compile(&p.source) {
            Ok(_) => Ok(p),
            Err(e) => Err(format!("The shader has an error. Line {}, column {}: {}", e[0].line, e[0].column, e[0].text)),
        }
    }

    /// The name of the file: letters and digits of the plug-in name.
    fn file_name(&self) -> String {
        let plain: String = self.name.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).take(60).collect();
        let plain = plain.trim_matches('-');
        format!("{}.json", if plain.is_empty() { "plug-in" } else { plain })
    }
}

/// Reads a plug-in or a shader from a file.
pub fn read(st: &AppState, path: &Path) -> Result<Package, String> {
    let bytes = st.session().io.read(path)?;
    if bytes.len() > MAX_FILE {
        return Err("The file is too large for a plug-in. The limit is 1 MB.".into());
    }
    let text = String::from_utf8(bytes).map_err(|_| "The file is not a text file. Choose a plug-in or a shader.".to_string())?;
    Package::parse(&text)
}

// ---- The installed plug-ins ----

fn folder(st: &AppState) -> Option<PathBuf> {
    // A test never uses the folder of the user.
    if st.headless { None } else { Some(prefs::folder()?.join("plugins")) }
}

fn load(st: &AppState) -> Vec<Package> {
    let Some(files) = folder(st).and_then(|d| std::fs::read_dir(d).ok()) else { return Vec::new() };
    let mut paths: Vec<PathBuf> = files.flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).take(500).collect();
    paths.sort();
    let small = |p: &PathBuf| std::fs::metadata(p).is_ok_and(|m| m.len() <= MAX_FILE as u64);
    paths.iter().filter(|p| small(p)).filter_map(|p| Package::parse(&std::fs::read_to_string(p).ok()?).ok()).collect()
}

fn installed(st: &AppState) -> Ref<'_, Vec<Package>> {
    if st.panels.plugins.installed.borrow().is_none() {
        let list = load(st);
        *st.panels.plugins.installed.borrow_mut() = Some(list);
    }
    Ref::map(st.panels.plugins.installed.borrow(), |l| l.as_ref().expect("the lines above fill it"))
}

fn find(st: &AppState, name: &str) -> Option<Package> {
    installed(st).iter().find(|p| p.name == name).cloned()
}

/// Adds a plug-in. A plug-in with the same name gets the new version.
pub fn install(st: &mut AppState, mut p: Package) {
    if p.name.trim().is_empty() {
        p.name = "Shader".into();
    }
    if p.version.is_empty() {
        p.version = "1.0".into();
    }
    if p.author.is_empty() {
        p.author = "Unknown author".into();
    }
    if let Some(dir) = folder(st) {
        let text = serde_json::to_string_pretty(&p.to_json()).unwrap_or_default();
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(p.file_name()), text)) {
            st.error(format!("The plug-in cannot be saved. {e}"));
            return;
        }
    }
    drop(installed(st));
    let key = own_key(&p.name);
    let mut updated = false;
    let name = p.name.clone();
    if let Some(list) = st.panels.plugins.installed.get_mut() {
        updated = list.iter().any(|o| o.name == p.name);
        list.retain(|o| o.name != p.name);
        list.push(p);
        list.sort_by_key(|p| p.name.to_lowercase());
    }
    st.panels.plugins.open = Some(key);
    st.info(format!("{name} is {}.", if updated { "up to date in the Plug-ins panel" } else { "in the Plug-ins panel now" }));
}

fn remove(st: &mut AppState, name: &str) {
    let Some(p) = find(st, name) else { return };
    if let Some(dir) = folder(st)
        && let Err(e) = std::fs::remove_file(dir.join(p.file_name()))
        && e.kind() != std::io::ErrorKind::NotFound
    {
        st.error(format!("The plug-in cannot be removed. {e}"));
        return;
    }
    if let Some(list) = st.panels.plugins.installed.get_mut() {
        list.retain(|o| o.name != name);
    }
    st.panels.plugins.open = None;
    st.info(format!("{name} is removed."));
}

fn install_file(st: &mut AppState, tx: &mut Tx) {
    st.commit_typing();
    st.pick_file(|st, path| match read(st, &path) {
        Ok(mut p) => {
            if p.name.is_empty() {
                p.name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            }
            install(st, p);
        }
        Err(e) => st.error(e),
    });
    st.flush(tx);
}

/// Runs an installed plug-in on the active layer. The result is one undo step.
fn run_installed(st: &mut AppState, name: &str) {
    st.commit_typing();
    let Some(p) = find(st, name) else { return };
    match shader::compile(&p.source) {
        Ok(s) => {
            let (id, params) = s.command(&p.values);
            // The engine remembers the last shader. That text belongs to the editor, so a plug-in does not change it.
            let text = st.session().shader_code.clone();
            if st.apply(id, &params).is_some() {
                st.info(format!("{name} changed the layer."));
            }
            st.session_mut().shader_code = text;
        }
        Err(e) => st.error(format!("{name} has an error in line {}. {}", e[0].line, e[0].text)),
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
    [id.as_str(), id.trim_end_matches("Split")].into_iter().find_map(|id| commands::spec(id)).map(|s| s.id)
}

fn own_key(name: &str) -> String {
    format!("own-{name}")
}

// ---- View ----

pub fn header(ui: &Ui) -> Option<El> {
    Some(
        row()
            .gap(2.0)
            .child(ui.icon_btn_sm("plugins-editor", &icons::CODE, "New shader", Look::Idle).on_press(new_shader))
            .child(ui.icon_btn_sm("plugins-install", &icons::IMPORT, "Install from a file", Look::Idle).on_press(install_file)),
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
}

pub fn view(ui: &Ui) -> El {
    let s = ui.s;
    let mut list = col().w(W).pt(2.0).gap(2.0).child(ui.section("Installed"));
    let own = installed(s);
    if own.is_empty() {
        list = list
            .child(ui.paragraph("A plug-in is a filter that you write or get from another person. Write a shader and save it as a plug-in.", W))
            .child(ui.gap(6.0))
            .child(row().child(ui.btn("plugins-new", "New shader", Button::Secondary).on_press(new_shader)))
            .child(ui.gap(8.0));
    }
    for p in own.iter() {
        let e = Entry { key: own_key(&p.name), name: &p.name, origin: format!("Version {} · {}", p.version, p.author), help: &p.help };
        let name = p.name.clone();
        list = list.child(entry(ui, &e, move |st| run_installed(st, &name), || own_details(ui, p)));
    }
    list = list.child(ui.section("Included"));
    for p in &s.session().plugins {
        let Some(id) = command_of(p) else { continue };
        let e = Entry { key: format!("included-{}", p.id), name: &p.name, origin: format!("Included · {}", p.author), help: &p.description };
        list = list.child(entry(
            ui,
            &e,
            move |st| {
                st.cmd(id);
            },
            || el().w(1.0).h(1.0),
        ));
    }
    ui.panel_body("plugins-body", list.child(ui.gap(size::PAD)))
}

fn entry(ui: &Ui, e: &Entry, run: impl Fn(&mut AppState) + 'static, more: impl FnOnce() -> El) -> El {
    let t = ui.t;
    let open = ui.s.panels.plugins.open.as_deref() == Some(e.key.as_str());
    let enabled = !ui.s.home && ui.s.active_layer().is_some();
    let text_w = W - 8.0 - 16.0 - 16.0 - Ui::btn_w("Run") - 4.0;
    let key = e.key.clone();
    let button = ui.btn_look(format!("plugin-run-{key}"), "Run", Button::Secondary, Look::enabled(enabled));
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
                .child(ui.text(measure::fit(e.name, text_w, 12.0, 450.0), TY, t.text))
                .child(ui.hint(measure::fit(&e.origin, text_w, 11.0, 450.0))),
        )
        .child(ui.spacer())
        .child(if enabled { button.on_press(run) } else { button });
    let mut out = col().w(W).child(head);
    if open {
        let w = W - 36.0;
        let mut details = col().w(w).gap(8.0);
        if !e.help.is_empty() {
            details = details.child(ui.paragraph(e.help, w));
        }
        details = details.child(ui.paragraph("Changes only the colors of the active layer. It cannot read files and it has no network access.", w)).child(more());
        out = out.child(el().w(W).px(28.0).pt(4.0).child(details).child(ui.gap(12.0)));
    }
    out
}

/// The settings of an installed plug-in, and the buttons to edit and remove it.
fn own_details(ui: &Ui, p: &Package) -> El {
    let w = W - 36.0;
    let mut out = col().w(w).gap(8.0);
    let list: Vec<Control> = shader::compile(&p.source).map(|s| s.controls).unwrap_or_default();
    if !list.is_empty() {
        let name = p.name.clone();
        out = out.child(controls(ui, &format!("plugin-{}", p.name), &list, &p.values, w, move |st, key, v, e| {
            if e == Edit::Begin {
                return;
            }
            if let Some(p) = st.panels.plugins.installed.get_mut().iter_mut().flatten().find(|p| p.name == name) {
                p.values.insert(key.to_string(), v);
            }
        }));
    }
    let (edit, name) = (p.clone(), p.name.clone());
    out.child(
        row()
            .gap(8.0)
            .child(ui.btn("plugin-edit", "Edit shader", Button::Secondary).on_press(move |st: &mut AppState| shader::open_source(st, &edit.name, &edit.source, edit.values.clone())))
            .child(ui.btn("plugin-remove", "Remove", Button::Quiet).on_press(move |st: &mut AppState| remove(st, &name))),
    )
}

// ---- Scenes and tests ----

fn example(i: usize, author: &str) -> Package {
    let (name, source) = shader::TEMPLATES[i];
    let help = source.lines().next().unwrap_or_default().trim_start_matches("// ").to_string();
    Package { name: name.into(), version: "1.0".into(), author: author.into(), help, source: source.into(), values: Values::new() }
}

/// The states of the panel for screenshots.
pub fn scenes() -> Vec<(&'static str, fn() -> AppState)> {
    vec![
        ("plugins-panel", || {
            let mut s = AppState::new(true);
            s.panel = Some(super::Panel::Plugins);
            install(&mut s, example(3, "You"));
            install(&mut s, example(2, "Studio North"));
            s.toasts.clear();
            s
        }),
        ("plugins-panel-empty", || {
            let mut s = AppState::new(true);
            s.panel = Some(super::Panel::Plugins);
            s
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plug_in_file_keeps_all_its_parts() {
        let mut p = example(0, "Studio");
        p.name = "Wärme / 1".into();
        p.values.insert("amount".into(), json!(0.25));
        let text = serde_json::to_string(&p.to_json()).unwrap();
        assert_eq!(Package::parse(&text), Ok(p.clone()));
        assert_eq!(p.file_name(), "wärme---1.json");
        // A plain text file is the source of a shader.
        assert_eq!(Package::parse("r = r * 0.5;").unwrap().source, "r = r * 0.5;");
    }

    #[test]
    fn a_wrong_file_gives_a_message() {
        for (text, part) in [("{}", "not a shader plug-in"), ("{\"format\":\"rattlecraft-shader\"}", "no source"), ("r = q;", "Line 1, column 5"), ("PK\u{3}\u{4}", "error"), ("", "error")] {
            let e = Package::parse(text).unwrap_err();
            assert!(e.contains(part), "{text}: {e}");
        }
    }

    #[test]
    fn install_run_edit_and_remove() {
        let mut s = AppState::new(true);
        s.select_layer(0);
        install(&mut s, example(0, "You"));
        install(&mut s, Package { version: "2.0".into(), ..example(0, "You") });
        assert_eq!(installed(&s).len(), 1, "the same name is an update");
        assert_eq!(installed(&s)[0].version, "2.0");

        let (steps, before) = (s.session().past.len(), s.session().doc.layers[0].pixels.data.clone());
        let text = s.session().shader_code.clone();
        run_installed(&mut s, "Warm light");
        assert_eq!(s.session().past.len(), steps + 1);
        assert_ne!(s.session().doc.layers[0].pixels.data, before);
        assert_eq!(s.session().shader_code, text);
        s.cmd("edit.undo");
        assert_eq!(s.session().doc.layers[0].pixels.data, before);

        remove(&mut s, "Warm light");
        assert!(installed(&s).is_empty());
        run_installed(&mut s, "Warm light");
        assert_eq!(s.session().doc.layers[0].pixels.data, before);
    }

    #[test]
    fn each_included_plug_in_has_a_command() {
        let s = AppState::new(true);
        for p in &s.session().plugins {
            assert!(command_of(p).is_some(), "{}", p.id);
        }
    }
}
