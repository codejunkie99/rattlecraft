//! The window that asks for a file, and the functions that save a document.
//!
//! The dialog of the system asks for the file. A system without such a dialog and the tests use the window of this module,
//! with places, folders and files. All access goes through the file policy of the session.
//!
//! The other windows of the application use the small functions at the end of this file.

use std::any::Any;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::SaveRequest;
use rune::{El, FileDialogOptions, Icon, Key, KeyEvent, TextEdit, Tx, col, el, row, text};
use rune_kit::TextInput;
use serde_json::json;

use super::{Dialog, Place};
use crate::app::{AppState, FileKind, Picked};
use crate::ui::kit::scroll;
use crate::ui::tokens::*;
use crate::ui::{Button, Look, Ui, icons, measure};

type PathFn = Box<dyn FnOnce(&mut AppState, PathBuf)>;
type After = Box<dyn FnOnce(&mut AppState)>;

// ---- Formats ----

/// A file format that the engine can write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub ext: &'static str,
    pub name: &'static str,
    /// The file keeps the layers of the document.
    pub layers: bool,
    /// The file can keep transparent pixels.
    pub alpha: bool,
    /// The quality setting has an effect.
    pub quality: bool,
}

const fn format(ext: &'static str, name: &'static str, layers: bool, alpha: bool, quality: bool) -> Format {
    Format { ext, name, layers, alpha, quality }
}

const KNOWN: &[Format] = &[
    format("rcraft", "RattleCraft project", true, true, false),
    format("psd", "Photoshop", true, true, false),
    format("psb", "Photoshop, large", true, true, false),
    format("ora", "OpenRaster", true, true, false),
    format("png", "PNG", false, true, false),
    format("jpg", "JPEG", false, false, true),
    format("webp", "WebP", false, true, false),
    format("avif", "AVIF", false, true, true),
    format("tiff", "TIFF", false, true, false),
    format("gif", "GIF", false, true, false),
    format("bmp", "BMP", false, false, false),
    format("tga", "Targa", false, true, false),
    format("qoi", "QOI", false, true, false),
    format("ppm", "PPM", false, false, false),
    format("pdf", "PDF", false, false, false),
    format("svg", "SVG", false, true, false),
];

/// The formats that the engine can write now. The function writes a very small picture in each format and looks at the
/// start of the data, so a format is only in the list if it really works.
pub fn formats() -> &'static [Format] {
    static LIST: LazyLock<Vec<Format>> = LazyLock::new(|| {
        let s = StudioSession::new_blank("probe", 2, 2, Rgba8::white());
        let params = json!({});
        let works = |ext: &str| {
            let request = SaveRequest { ext, quality: 90, scale_pct: 100, params: &params };
            s.encode_document(&request).is_ok_and(|b| starts_like(ext, &b))
        };
        KNOWN.iter().copied().filter(|f| works(f.ext)).collect()
    });
    &LIST
}

/// True if data has the signature of the format.
fn starts_like(ext: &str, b: &[u8]) -> bool {
    match ext {
        "rcraft" => b.starts_with(b"RCRF"),
        "psd" => b.starts_with(b"8BPS\0\x01"),
        "psb" => b.starts_with(b"8BPS\0\x02"),
        "ora" => b.starts_with(b"PK\x03\x04"),
        "png" => b.starts_with(b"\x89PNG"),
        "jpg" => b.starts_with(&[0xff, 0xd8, 0xff]),
        "webp" => b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP"),
        "avif" => b.get(4..12) == Some(b"ftypavif"),
        "tiff" => b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") || b.starts_with(b"II+\0") || b.starts_with(b"MM\0+"),
        "gif" => b.starts_with(b"GIF8"),
        "bmp" => b.starts_with(b"BM"),
        // Targa has no signature. The third byte is the type of the picture.
        "tga" => b.len() > 18 && matches!(b[2], 2 | 3 | 10 | 11) && !b.starts_with(b"\x89PNG"),
        "qoi" => b.starts_with(b"qoif"),
        "ppm" => b.len() > 2 && b[0] == b'P' && b[1].is_ascii_digit(),
        "pdf" => b.starts_with(b"%PDF"),
        "svg" => b.windows(4).take(600).any(|w| w == b"<svg"),
        _ => false,
    }
}

/// The format of a file extension. `jpeg` and `tif` are other names of known extensions.
pub fn format_of(ext: &str) -> Option<Format> {
    let ext = ext.to_ascii_lowercase();
    let ext = match ext.as_str() {
        "jpeg" | "jpe" | "jfif" => "jpg",
        "tif" => "tiff",
        "pnm" => "ppm",
        "rcrf" => "rcraft",
        e => e,
    };
    formats().iter().copied().find(|f| f.ext == ext)
}

fn format_of_path(p: &Path) -> Option<Format> {
    format_of(p.extension()?.to_str()?)
}

// ---- Folders and names ----

pub(super) fn home() -> Option<PathBuf> {
    let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
    var("HOME").or_else(|| var("USERPROFILE")).filter(|p| crate::platform::is_dir(p))
}

/// A folder of the user, for example the pictures folder. Linux and FreeBSD keep the names in a small text file.
fn user_folder(kind: &str, usual: &str) -> Option<PathBuf> {
    let home = home()?;
    if cfg!(all(unix, not(target_os = "macos"))) {
        let config = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map_or_else(|| home.join(".config"), PathBuf::from);
        let key = format!("XDG_{kind}_DIR=");
        let named = std::fs::read_to_string(config.join("user-dirs.dirs")).ok().and_then(|t| {
            let v = t.lines().find_map(|l| l.trim().strip_prefix(key.as_str()).map(|v| v.trim().trim_matches('"').to_string()))?;
            Some(v.strip_prefix("$HOME/").map_or_else(|| PathBuf::from(&v), |rest| home.join(rest)))
        });
        if let Some(p) = named.filter(|p| crate::platform::is_dir(p)) {
            return Some(p);
        }
    }
    Some(home.join(usual)).filter(|p| crate::platform::is_dir(p))
}

/// The folder for a new file: the folder of the document, the folder from the settings, the pictures folder, or the home
/// folder.
pub fn default_folder(st: &AppState) -> PathBuf {
    if crate::platform::IN_BROWSER {
        return PathBuf::from(rattlecraft_engine::studio5::memory_files::DOWNLOADS);
    }
    let of_document = st.session().path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf);
    let of_settings = st.settings.folder.as_ref().map(PathBuf::from);
    [of_document, of_settings, user_folder("PICTURES", "Pictures"), home()]
        .into_iter()
        .flatten()
        .find(|p| crate::platform::is_dir(p))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The folder where a dialog of the system starts. Without a folder, the system decides.
pub(crate) fn start_folder(st: &AppState) -> Option<PathBuf> {
    Some(default_folder(st)).filter(|p| p.is_dir())
}

/// The title of a document as a file name without extension. Characters that a file system does not permit become `_`.
pub(super) fn stem(title: &str) -> String {
    let base = match title.rsplit_once('.') {
        Some((s, e)) if !s.trim().is_empty() && (format_of(e).is_some() || e.len() <= 4 && e.chars().all(|c| c.is_ascii_alphanumeric())) => s,
        _ => title,
    };
    let clean: String = base.chars().take(100).map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let clean = clean.trim().trim_matches('.').trim().to_string();
    if clean.is_empty() { "Untitled".into() } else { clean }
}

/// Checks a file name that a person typed.
pub(super) fn check_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().all(|c| c == '.') {
        return Err("Type a file name.".into());
    }
    if name.chars().any(|c| matches!(c, '/' | '\\') || c.is_control()) {
        return Err("A file name cannot contain / or \\.".into());
    }
    if name.len() > 240 {
        return Err("The file name is too long.".into());
    }
    Ok(name.to_string())
}

/// The folder in a text field. `~` is the home folder.
pub(super) fn folder_of(text: &str) -> PathBuf {
    let t = text.trim();
    match (t.strip_prefix('~'), home()) {
        (Some(rest), Some(h)) if rest.is_empty() || rest.starts_with(['/', '\\']) => h.join(rest.trim_start_matches(['/', '\\'])),
        _ => PathBuf::from(t),
    }
}

pub(super) fn file_name(p: &Path) -> String {
    p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned()
}

// ---- Saving ----

/// True if a file of this format contains the complete document. The engine decides it, because only the engine knows what
/// each of its writers keeps.
pub(super) fn fits(s: &StudioSession, f: &Format) -> bool {
    s.fits_file(f.ext, &json!({}))
}

/// Writes the document to a file. The result tells if the file contains the complete document. Without this, the file is
/// only a copy: the document keeps its name, its changes stay unsaved, and its window must not close.
fn write(st: &mut AppState, path: &Path) -> Option<bool> {
    let path = &crate::platform::file_to_save(path);
    let name = file_name(path);
    let result = match path.to_str() {
        Some(p) => st.session_mut().dispatch("file.save", &json!({"path": p})),
        // The parameters of a command are text. This path is not valid text.
        None => st.session_mut().save_document(Some(path), &json!({})),
    };
    let complete = match result {
        Ok(v) => v["complete"] == json!(true),
        Err(e) => {
            st.error(format!("{name} is not saved. {e}"));
            return None;
        }
    };
    if complete {
        st.remember(path);
        st.info(format!("Saved {name}"));
    } else {
        let rest = if st.session().doc.layers.len() > 1 { "The layers are" } else { "The complete document is" };
        st.info(format!("Saved a flat copy as {name}. {rest} not saved yet."));
    }
    st.touch();
    Some(complete)
}

/// Saves the document. A document without a file asks for a name.
pub fn save(st: &mut AppState) {
    save_then(st, None);
}

/// Saves the document and then calls `then`. `then` does not run if the person cancels or if the file is not complete.
pub(super) fn save_then(st: &mut AppState, then: Option<After>) {
    let path = st.session().path.clone().filter(|p| format_of_path(p).is_some_and(|f| fits(st.session(), &f)));
    match path {
        Some(p) => {
            if write(st, &p) == Some(true)
                && let Some(f) = then
            {
                f(st);
            }
        }
        None => open_save(st, then),
    }
}

pub fn save_as(st: &mut AppState) {
    open_save(st, None);
}

fn open_save(st: &mut AppState, then: Option<After>) {
    let s = st.session();
    // A document with layers from a flat file, for example a JPEG picture with a new layer, needs another format.
    let own = s.path.as_ref().and_then(|p| format_of_path(p)).filter(|f| fits(s, f));
    let ext = own.map_or("rcraft", |f| f.ext);
    let name = format!("{}.{ext}", stem(&s.title));
    if st.headless {
        return open_own_save(st, name, ext, then);
    }
    // The first file type is the type that the dialog selects.
    let mut types = formats().to_vec();
    types.sort_by_key(|f| f.ext != ext);
    let mut options = FileDialogOptions { title: "Save as".into(), directory: start_folder(st), file_name: Some(name.clone()), ..Default::default() };
    for f in types {
        options = options.filter(f.name, &[f.ext]);
    }
    let id = st.tab().id;
    st.ask_system(FileKind::Save, options, move |st, picked| match picked {
        Picked::Path(p) => {
            // The person can show another document while the dialog is open.
            if !st.activate_id(id) {
                return st.error("The document is not open any more, so it is not saved.");
            }
            // The dialog asked before it replaces a file. It did not ask for a name that gets an extension here.
            let path = if format_of_path(&p).is_some() { p.clone() } else { PathBuf::from(format!("{}.{ext}", p.display())) };
            if path != p && path.exists() {
                return st.error(format!("{} exists already. Choose another name.", file_name(&path)));
            }
            if write(st, &path) == Some(true)
                && let Some(f) = then
            {
                f(st);
            }
        }
        Picked::Cancelled => {}
        Picked::NoDialog => open_own_save(st, name, ext, then),
    });
}

fn open_own_save(st: &mut AppState, name: String, ext: &'static str, then: Option<After>) {
    let d = Files::new(st, name, Purpose::Save { ext, then });
    st.open_dialog(d);
}

/// Asks for a path. Systems without a file dialog use it.
pub fn ask(st: &mut AppState, done: PathFn) {
    let d = Files::new(st, String::new(), Purpose::Open { done: Some(done) });
    st.open_dialog(d);
}

/// Asks for the name of a new file of one type, and then calls `done`. The window of the system comes first. Systems without
/// it use the own window. A handler calls `flush` after this function.
pub fn ask_new(st: &mut AppState, what: &str, name: &str, ext: &'static str, done: PathFn) {
    let own = move |st: &mut AppState, name: String, done: PathFn| {
        let d = Files::new(st, name, Purpose::Name { ext, done: Some(done) });
        st.open_dialog(d);
    };
    let name = format!("{name}.{ext}");
    if st.headless {
        return own(st, name, done);
    }
    let options =
        FileDialogOptions { title: format!("Export {what}"), directory: start_folder(st), file_name: Some(name.clone()), ..Default::default() };
    st.ask_system(FileKind::Save, options.filter(what, &[ext]), move |st, picked| match picked {
        Picked::Path(p) if p.extension().is_some() => done(st, p),
        Picked::Path(p) => {
            // The dialog did not ask for a name that gets an extension here.
            let path = p.with_extension(ext);
            if path.exists() {
                return st.error(format!("{} exists already. Choose another name.", file_name(&path)));
            }
            done(st, path);
        }
        Picked::Cancelled => {}
        Picked::NoDialog => own(st, name, done),
    });
}

// ---- The window ----

enum Purpose {
    Save {
        ext: &'static str,
        then: Option<After>,
    },
    /// The name of a new file that another function writes.
    Name {
        ext: &'static str,
        done: Option<PathFn>,
    },
    Open {
        done: Option<PathFn>,
    },
}

struct Entry {
    name: String,
    path: PathBuf,
    folder: bool,
}

/// The content of the folder in the text field.
#[derive(Default)]
struct Listing {
    of: Option<PathBuf>,
    entries: Vec<Entry>,
    error: Option<String>,
}

struct Spot {
    name: String,
    path: PathBuf,
    icon: &'static Icon,
}

/// The window for a file name and a folder.
pub struct Files {
    name: TextEdit,
    folder: TextEdit,
    listing: RefCell<Listing>,
    spots: Vec<Spot>,
    /// The existing file that the person must allow to replace.
    asked: Option<PathBuf>,
    purpose: Purpose,
}

/// The frame of the window adds the space at the sides.
const W: f32 = 608.0;
const H: f32 = 420.0;
const INNER: f32 = W;
const LABEL: f32 = 56.0;
const SPOTS: f32 = 148.0;
const LIST_Y: f32 = 84.0;
const LIST_H: f32 = 288.0;

impl Files {
    fn new(st: &AppState, name: String, purpose: Purpose) -> Self {
        let mut spots: Vec<Spot> = Vec::new();
        let mut add = |name: &str, icon: &'static Icon, p: Option<PathBuf>| {
            if let Some(path) = p.filter(|p| crate::platform::is_dir(p) && !spots.iter().any(|s| s.path == *p)) {
                spots.push(Spot { name: name.into(), path, icon });
            }
        };
        add("This document", &icons::IMAGE, st.session().path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf));
        add("Default folder", &icons::PIN, st.settings.folder.as_ref().map(PathBuf::from));
        add("Pictures", &icons::FOLDER, user_folder("PICTURES", "Pictures"));
        add("Documents", &icons::FOLDER, user_folder("DOCUMENTS", "Documents"));
        add("Desktop", &icons::FOLDER, user_folder("DESKTOP", "Desktop"));
        add("Downloads", &icons::FOLDER, user_folder("DOWNLOAD", "Downloads"));
        add("Home", &icons::FOLDER, home());
        let folder = TextEdit::new(default_folder(st).display().to_string());
        Self { name: TextEdit::new(name), folder, listing: RefCell::default(), spots, asked: None, purpose }
    }

    fn saves(&self) -> bool {
        matches!(self.purpose, Purpose::Save { .. })
    }

    /// The format from the name, or the format of the list.
    fn format(&self) -> Option<Format> {
        let Purpose::Save { ext, .. } = &self.purpose else { return None };
        let typed = self.name.text.trim().rsplit_once('.').and_then(|(_, e)| format_of(e));
        typed.or_else(|| format_of(ext))
    }

    fn pick_format(&mut self, f: Format) {
        let name = self.name.text.trim();
        let base = match name.rsplit_once('.') {
            Some((base, e)) if format_of(e).is_some() => base,
            _ => name,
        };
        self.name.text = if base.is_empty() { String::new() } else { format!("{base}.{}", f.ext) };
        if let Purpose::Save { ext, .. } = &mut self.purpose {
            *ext = f.ext;
        }
    }

    /// The file that the window names now.
    fn target(&self) -> Result<PathBuf, String> {
        let typed = PathBuf::from(self.name.text.trim());
        // A person can also paste a complete path into the name field.
        let mut p = if typed.is_absolute() && typed.file_name().is_some() {
            typed
        } else {
            let folder = folder_of(&self.folder.text);
            if !crate::platform::is_dir(&folder) {
                return Err("This folder does not exist. Choose another folder.".into());
            }
            folder.join(check_name(&self.name.text)?)
        };
        if let Purpose::Name { ext, .. } = &self.purpose
            && p.extension().is_none()
        {
            p.set_extension(ext);
        }
        if self.saves()
            && format_of_path(&p).is_none()
            && let Some(f) = self.format()
        {
            let mut name = p.file_name().unwrap_or_default().to_os_string();
            name.push(format!(".{}", f.ext));
            p.set_file_name(name);
        }
        Ok(p)
    }

    /// True while the window asks if it can replace a file.
    fn asks(&self) -> bool {
        self.asked.is_some() && self.asked == self.target().ok()
    }

    fn go(&mut self, folder: &Path) {
        self.folder.text = folder.display().to_string();
        self.asked = None;
    }

    fn refresh(&self, ui: &Ui) {
        let folder = folder_of(&self.folder.text);
        let mut l = self.listing.borrow_mut();
        if l.of.as_ref() == Some(&folder) {
            return;
        }
        let read = ui.s.session().io.read_dir(&folder);
        l.of = Some(folder);
        l.entries.clear();
        l.error = None;
        match read {
            Ok(paths) => {
                let mut all: Vec<Entry> = paths
                    .into_iter()
                    .map(|p| Entry { name: file_name(&p), folder: crate::platform::is_dir(&p), path: p })
                    .filter(|e| !e.name.starts_with('.'))
                    .collect();
                all.sort_by_cached_key(|e| (!e.folder, e.name.to_lowercase()));
                l.entries = all;
            }
            Err(_) => l.error = Some("This folder cannot be read.".into()),
        }
    }

    fn list(&self, ui: &Ui, w: f32) -> El {
        let t = ui.t;
        self.refresh(ui);
        let l = self.listing.borrow();
        let mut rows = col().w(w - 10.0);
        if let Some(e) = &l.error {
            return rows.child(row().h(28.0).px(8.0).items_center().child(text(e.clone()).font(TY).color(t.danger)));
        }
        if l.entries.is_empty() {
            return rows.child(row().h(28.0).px(8.0).items_center().child(ui.hint("This folder is empty.")));
        }
        let current = self.target().ok();
        // A folder can have very many files. The first 500 are enough to find a place.
        for (i, e) in l.entries.iter().take(500).enumerate() {
            let on = !e.folder && current.as_ref() == Some(&e.path);
            let (ic, color) = if e.folder { (&icons::FOLDER, t.text) } else { (&icons::IMAGE, if self.saves() { t.text3 } else { t.text }) };
            let (path, name, is_folder) = (e.path.clone(), e.name.clone(), e.folder);
            let mut line = row()
                .key(format!("file-{i}"))
                .role("option")
                .w(w - 10.0)
                .h(26.0)
                .px(8.0)
                .gap(8.0)
                .radius(size::R_FIELD)
                .items_center()
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| {
                    let (path, name) = (path.clone(), name.clone());
                    st.with_dialog::<Files>(move |d, _| if is_folder { d.go(&path) } else { d.name.text = name });
                })
                .child(ui.icon(ic, 14.0, t.text3))
                .child(text(measure::fit_middle(&e.name, w - 56.0, 12.0, 450.0)).font(TY).color(color));
            if on {
                line = line.fill(t.selection);
            }
            rows = rows.child(line);
        }
        rows
    }

    /// The line below the list: a question, a problem, or what the format does not keep.
    fn message(&self, ui: &Ui) -> El {
        let t = ui.t;
        if self.asks() {
            let name = self.asked.as_deref().map(file_name).unwrap_or_default();
            return row()
                .key("save-replace")
                .gap(8.0)
                .items_center()
                .child(ui.icon(&icons::WARNING, 14.0, t.danger))
                .child(text(format!("{} exists already. Replace it?", measure::fit_middle(&name, 380.0, 12.0, 500.0))).font(TY_MED).color(t.text));
        }
        let note = match self.format() {
            Some(f) if !f.layers && ui.s.session().doc.layers.len() > 1 => {
                format!("{} keeps one flat picture without layers. The document stays open.", f.name)
            }
            Some(f) if !fits(ui.s.session(), &f) => format!("{} does not keep all data of this document. The document stays open.", f.name),
            Some(f) if f.ext != "rcraft" && f.layers => format!("{} keeps the layers. A RattleCraft project keeps all settings.", f.name),
            Some(f) if !f.alpha => format!("{} does not keep transparent pixels.", f.name),
            _ => String::new(),
        };
        ui.hint(note)
    }

    /// Left side and width of the list. In the browser, there are no places at its left side.
    fn list_place(&self) -> [f32; 2] {
        let x = if self.spots.is_empty() { 0.0 } else { SPOTS + 12.0 };
        [x, INNER - x]
    }
}

impl Dialog for Files {
    fn title(&self, _st: &AppState) -> String {
        if matches!(self.purpose, Purpose::Open { .. }) { "Open a file".into() } else { "Save as".into() }
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Modal { w: W, h: H }
    }

    fn view(&self, ui: &Ui) -> El {
        let t = ui.t;
        let label = |s: &str| row().w(LABEL).child(text(s.to_string()).font(TY).color(t.text2));
        let name = |w: f32| text_field(ui, "save-name", &self.name, "File name", w, |st| edit_of(st, |d: &mut Files| &mut d.name));
        let mut first = row().w(INNER).h(28.0).items_center().child(label("Name"));
        let names: Vec<String> = formats().iter().map(|f| format!("{} (.{})", f.name, f.ext)).collect();
        let current = self.format().and_then(|f| formats().iter().position(|g| *g == f));
        if self.saves() {
            first = first.child(name(336.0)).child(el().size(12.0, 1.0)).child(ui.select_field(
                "save-format",
                current.map_or("", |i| names[i].as_str()),
                INNER - LABEL - 348.0,
            ));
        } else {
            first = first.child(name(INNER - LABEL));
        }
        let parent = folder_of(&self.folder.text).parent().map(Path::to_path_buf);
        let up = ui.icon_btn("save-up", &icons::ARROW_UP, "Go to the folder above", Look::enabled(parent.is_some()));
        let up = match parent {
            Some(p) => up.on_press(move |st: &mut AppState| {
                let p = p.clone();
                st.with_dialog::<Files>(move |d, _| d.go(&p));
            }),
            None => up,
        };
        let second = row()
            .w(INNER)
            .h(28.0)
            .gap(0.0)
            .items_center()
            .child(label("Folder"))
            .child(text_field(ui, "save-folder", &self.folder, "Folder", INNER - LABEL - 36.0, |st| edit_of(st, |d: &mut Files| &mut d.folder)))
            .child(el().size(8.0, 1.0))
            .child(up);

        let here = folder_of(&self.folder.text);
        let mut spots = col().w(SPOTS).gap(2.0);
        for (i, s) in self.spots.iter().enumerate() {
            let path = s.path.clone();
            let mut line = row()
                .key(format!("save-spot-{i}"))
                .role("button")
                .w(SPOTS)
                .h(28.0)
                .px(8.0)
                .gap(8.0)
                .radius(size::R_BUTTON)
                .items_center()
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| {
                    let p = path.clone();
                    st.with_dialog::<Files>(move |d, _| d.go(&p));
                })
                .child(ui.icon(s.icon, 14.0, t.text2))
                .child(text(measure::fit(&s.name, SPOTS - 40.0, 12.0, 450.0)).font(TY).color(t.text));
            if s.path == here {
                line = line.fill(t.press);
            }
            spots = spots.child(line);
        }
        let [list_x, list_w] = self.list_place();
        let list = col()
            .key("save-list")
            .role("listbox")
            .size(list_w, LIST_H)
            .padding(5.0)
            .radius(size::R_BUTTON)
            .fill(t.panel)
            .border(1.0, t.line)
            .scroll(scroll())
            .child(self.list(ui, list_w));

        let mut out = el()
            .size(W, H)
            .child(first.absolute(0.0, 0.0))
            .child(second.absolute(0.0, 40.0))
            .child(spots.absolute(0.0, LIST_Y))
            .child(list.absolute(list_x, LIST_Y))
            .child(row().w(INNER).h(28.0).items_center().child(self.message(ui)).absolute(0.0, LIST_Y + LIST_H + 12.0));
        if self.saves()
            && let Some(l) = select_list(ui, "save-format", &names, current, [LABEL + 348.0, 2.0], INNER - LABEL - 348.0, [W, H], |st, i| {
                st.with_dialog::<Files>(|d, _| d.pick_format(formats()[i]));
            })
        {
            out = out.child(l);
        }
        out
    }

    fn confirm_label(&self) -> &str {
        match self.purpose {
            Purpose::Open { .. } => "Open",
            _ if self.asks() => "Replace",
            _ => "Save",
        }
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        !self.name.text.trim().is_empty()
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let target = match self.target() {
            Ok(p) => p,
            Err(e) => {
                st.error(e);
                return false;
            }
        };
        match &mut self.purpose {
            Purpose::Open { done } => {
                // Enter on a folder opens the folder.
                if crate::platform::is_dir(&target) {
                    self.go(&target);
                    self.name.text.clear();
                    return false;
                }
                if !crate::platform::is_file(&target) {
                    st.error(format!("{} does not exist.", file_name(&target)));
                    return false;
                }
                if let Some(f) = done.take() {
                    f(st, target);
                }
                true
            }
            Purpose::Name { done, .. } => {
                if crate::platform::is_dir(&target) {
                    st.error("A folder has this name. Type another name.");
                    return false;
                }
                if crate::platform::exists(&target) && self.asked.as_ref() != Some(&target) {
                    self.asked = Some(target);
                    return false;
                }
                if let Some(f) = done.take() {
                    f(st, target);
                }
                true
            }
            Purpose::Save { then, .. } => {
                if crate::platform::is_dir(&target) {
                    st.error("A folder has this name. Type another name.");
                    return false;
                }
                if crate::platform::exists(&target) && self.asked.as_ref() != Some(&target) {
                    self.asked = Some(target);
                    return false;
                }
                match write(st, &target) {
                    Some(complete) => {
                        if complete && let Some(f) = then.take() {
                            f(st);
                        }
                        true
                    }
                    None => false,
                }
            }
        }
    }
}

// ---- Small functions for all windows ----

/// The text field of a dialog in the state. If the dialog is closed already, the text of the number fields is the result.
pub(super) fn edit_of<D: Dialog>(st: &mut AppState, get: fn(&mut D) -> &mut TextEdit) -> &mut TextEdit {
    if st.dialog_ref::<D>().is_none() {
        return &mut st.controls.typing_edit.0;
    }
    let d = st.dialog.as_mut().and_then(|d| (d.as_mut() as &mut dyn Any).downcast_mut::<D>()).expect("the line above checks the type");
    get(d)
}

/// A text field for a folder, with a button that opens the folder dialog of the system.
pub(super) fn folder_field<D: Dialog>(
    ui: &Ui,
    key: &'static str,
    edit: &TextEdit,
    placeholder: &str,
    w: f32,
    get: fn(&mut D) -> &mut TextEdit,
) -> El {
    let choose =
        ui.icon_btn_sm(format!("{key}-choose"), &icons::FOLDER, "Choose a folder", Look::Idle).on_press(move |st: &mut AppState, tx: &mut Tx| {
            st.commit_typing();
            let start = folder_of(&edit_of(st, get).text);
            st.pick_folder(start, move |st, p| {
                if st.dialog_ref::<D>().is_some() {
                    *edit_of(st, get) = TextEdit::new(p.display().to_string());
                }
            });
            st.flush(tx);
        });
    row().w(w).gap(4.0).items_center().child(text_field(ui, key, edit, placeholder, w - 28.0, move |st| edit_of(st, get))).child(choose)
}

/// A text field with an exact width.
pub(super) fn text_field(
    ui: &Ui,
    key: &str,
    edit: &TextEdit,
    placeholder: &str,
    w: f32,
    get: impl Fn(&mut AppState) -> &mut TextEdit + 'static,
) -> El {
    el().w(w).child(TextInput::new(edit).placeholder(placeholder).on_edit(get).build(ui.kit).key(key.to_string()).w(w))
}

pub(super) const HEAD: f32 = 44.0;
pub(super) const FOOT: f32 = 52.0;

/// The frame of a window that acts at once or only shows information. It has no Cancel button, because there is nothing
/// to cancel. Use it with [`Place::Plain`] and the height `h + HEAD + FOOT`.
pub(super) fn window(ui: &Ui, title: &str, [w, h]: [f32; 2], body: El, note: El) -> El {
    let t = ui.t;
    let close = |st: &mut AppState| {
        st.confirm_dialog();
    };
    el().size(w, h + HEAD + FOOT)
        .child(
            row()
                .absolute(0.0, 0.0)
                .w(w)
                .h(HEAD)
                .px(16.0)
                .items_center()
                .justify_between()
                .child(text(title.to_string()).font(TY_TITLE).color(t.text))
                .child(ui.icon_btn_sm("dialog-close", &icons::CLOSE, "Close (Esc)", Look::Idle).on_press(close)),
        )
        .child(
            row()
                .absolute(0.0, HEAD + h)
                .w(w)
                .h(FOOT)
                .px(16.0)
                .items_center()
                .justify_between()
                .border_sides([1.0, 0.0, 0.0, 0.0], t.line)
                .child(note)
                .child(ui.btn("dialog-ok", "Done", Button::Primary).on_press(close)),
        )
        .child(el().absolute(0.0, HEAD).size(w, h).child(body))
}

/// The open list of a select field inside a window. `at` is the position of the field in the content of the window, and
/// `area` is the size of the content. Put the result after all other children, so that it is in front of them.
#[allow(clippy::too_many_arguments)]
pub(super) fn select_list(
    ui: &Ui,
    key: &str,
    options: &[String],
    current: Option<usize>,
    at: [f32; 2],
    w: f32,
    area: [f32; 2],
    pick: impl Fn(&mut AppState, usize) + Clone + 'static,
) -> Option<El> {
    if !ui.is_open(key) {
        return None;
    }
    let list_w = options.iter().map(|o| measure::ty(o) + 52.0).fold(w, f32::max).min(320.0).ceil();
    let h = (options.len() as f32 * size::MENU_ROW_H + 10.0).min(area[1] - 16.0).min(330.0);
    let x = at[0].min(area[0] - list_w).max(0.0);
    let y = (at[1] + size::FIELD_H + 4.0).min(area[1] - 8.0 - h).max(8.0);
    let mut rows = col().w(list_w - 10.0);
    for (i, name) in options.iter().enumerate() {
        let pick = pick.clone();
        rows = rows.child(ui.check_row(format!("{key}-opt-{i}"), name, current == Some(i), list_w - 10.0).on_press(move |st: &mut AppState| {
            st.controls.open_select = None;
            pick(st, i);
        }));
    }
    let close = |st: &mut AppState| st.controls.open_select = None;
    Some(el().key(format!("{key}-layer")).absolute(0.0, 0.0).size(area[0], area[1]).hit().on_press(close).child(ui.card(
        &format!("{key}-list"),
        [x, y],
        [list_w, h],
        5.0,
        rows,
    )))
}

/// The text of a key, or its name in lower case: "up", "down", "backspace".
pub(super) fn key_name(ev: &KeyEvent) -> String {
    match &ev.key {
        Key::Text(t) => t.clone(),
        other => crate::tools::input::key_name(other).unwrap_or_default(),
    }
}

/// A number of bytes for a person.
pub(super) fn bytes_label(n: usize) -> String {
    match n {
        0..1000 => format!("{n} bytes"),
        1000..1_000_000 => format!("{:.0} KB", n as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1} MB", n as f64 / 1e6),
        _ => format!("{:.2} GB", n as f64 / 1e9),
    }
}

/// A folder with a few files for screenshots and tests.
pub(crate) fn sample_folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rattlecraft-{name}-{}", std::process::id())).join("Pictures");
    for sub in ["Alps 2026", "Family", "Portraits", "Scans"] {
        let _ = std::fs::create_dir_all(dir.join(sub));
    }
    for (file, seed) in [("Harbor at night.png", 40), ("Meadow.png", 120), ("Old town.png", 200)] {
        let p = dir.join(file);
        if !p.exists() {
            let mut s = StudioSession::new_blank(file, 48, 32, Rgba8::new(seed, 110, 90, 255));
            s.dirty = false;
            let _ = s.save_path(&p, &json!({}));
        }
    }
    dir
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn open(st: &mut AppState) {
        st.settings.folder = Some(sample_folder("scene").display().to_string());
        save_as(st);
    }
    vec![
        ("save-as", open),
        ("save-as-replace", |st| {
            open(st);
            st.with_dialog::<Files>(|d, _| d.name.text = "Meadow.png".into());
            st.confirm_dialog();
        }),
        ("save-as-formats", |st| {
            open(st);
            st.controls.open_select = Some("save-format".into());
        }),
        ("open-path", |st| {
            st.settings.folder = Some(sample_folder("scene").display().to_string());
            ask(st, Box::new(|_, _| {}));
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(name: &str) -> (AppState, PathBuf) {
        let dir = sample_folder(name);
        let mut st = AppState::new(true);
        st.settings.folder = Some(dir.display().to_string());
        (st, dir)
    }

    fn type_name(st: &mut AppState, name: &str) {
        st.with_dialog::<Files>(|d, _| d.name.text = name.into());
    }

    /// A document with one layer that has a transparent pixel, beside another document.
    fn picture_with_a_hole(dir: &Path) -> AppState {
        let mut st = AppState::new(true);
        st.settings.folder = Some(dir.display().to_string());
        st.add_doc(StudioSession::new_blank("Hole", 20, 10, Rgba8::white()));
        st.edit_once("Erase", |s| s.doc.layers[0].pixels.set_pixel(3, 3, Rgba8::transparent()));
        assert_eq!(st.docs.len(), 2);
        st
    }

    #[test]
    fn a_file_without_transparency_does_not_close_the_document() {
        let dir = sample_folder("hole");
        for ext in ["jpg", "bmp"] {
            let mut st = picture_with_a_hole(&dir);
            crate::dialogs::close::ask(&mut st);
            st.confirm_dialog();
            st.with_dialog::<Files>(|d, _| d.pick_format(format_of(ext).unwrap()));
            let name = format!("Closed.{ext}");
            type_name(&mut st, &name);
            st.confirm_dialog();
            assert!(dir.join(&name).is_file(), "{ext}: the copy is on the disk");
            assert_eq!((st.docs.len(), st.session().dirty), (2, true), "{ext}: the document with the transparent pixel is still open");
            assert_eq!(st.session().doc.layers[0].pixels.get_pixel(3, 3).a, 0);
        }
        // A PNG file keeps the pixel, so the document closes.
        let mut st = picture_with_a_hole(&dir);
        crate::dialogs::close::ask(&mut st);
        st.confirm_dialog();
        st.with_dialog::<Files>(|d, _| d.pick_format(format_of("png").unwrap()));
        type_name(&mut st, "Closed.png");
        st.confirm_dialog();
        assert_eq!((st.docs.len(), dir.join("Closed.png").is_file()), (1, true));
    }

    #[test]
    fn a_file_that_cannot_keep_a_change_gets_a_new_name() {
        let dir = sample_folder("change");
        // The document came from a JPEG file. Save must not write over it now, because the transparent pixel would go away.
        let mut st = picture_with_a_hole(&dir);
        let photo = dir.join("Photo.jpg");
        std::fs::write(&photo, b"the old file").unwrap();
        st.session_mut().path = Some(photo.clone());
        save(&mut st);
        assert_eq!(st.dialog_ref::<Files>().map(|d| d.name.text.as_str()), Some("Hole.rcraft"));
        assert_eq!(std::fs::read(&photo).unwrap(), b"the old file");
    }

    #[test]
    fn the_first_save_asks_for_a_name_and_the_next_save_does_not() {
        let (mut st, dir) = state("first");
        st.session_mut().dirty = true;
        save(&mut st);
        assert!(st.dialog_ref::<Files>().is_some());
        type_name(&mut st, "My picture");
        assert!(st.confirm_dialog() && st.dialog.is_none());
        let file = dir.join("My picture.rcraft");
        assert!(file.is_file());
        assert_eq!((st.session().path.clone(), st.session().dirty), (Some(file.clone()), false));
        assert_eq!(st.recent.first(), Some(&file));
        assert_eq!(st.toasts.last().unwrap().text, "Saved My picture.rcraft");
        st.edit_once("Test", |s| s.doc.layers[0].opacity = 90);
        save(&mut st);
        assert!(st.dialog.is_none() && !st.session().dirty);
        let mut again = StudioSession::new_blank("x", 1, 1, Rgba8::white());
        again.open_path(&file).unwrap();
        assert_eq!(again.doc.layers[0].opacity, 90);
    }

    #[test]
    fn without_places_the_list_uses_the_complete_width() {
        let (mut st, _) = state("places");
        save_as(&mut st);
        st.with_dialog::<Files>(|d, _| {
            assert_eq!(d.list_place(), [SPOTS + 12.0, INNER - SPOTS - 12.0]);
            // The browser has no places.
            d.spots.clear();
            assert_eq!(d.list_place(), [0.0, INNER]);
        });
    }

    #[test]
    fn an_existing_file_needs_a_second_answer() {
        let (mut st, dir) = state("replace");
        let old = std::fs::read(dir.join("Meadow.png")).unwrap();
        save_as(&mut st);
        type_name(&mut st, "Meadow.png");
        st.confirm_dialog();
        assert!(st.dialog_ref::<Files>().unwrap().asks());
        assert_eq!(st.dialog.as_ref().unwrap().confirm_label(), "Replace");
        assert_eq!(std::fs::read(dir.join("Meadow.png")).unwrap(), old, "nothing is written before the answer");
        // Another name is another question.
        type_name(&mut st, "Meadow 2.png");
        assert_eq!(st.dialog.as_ref().unwrap().confirm_label(), "Save");
        type_name(&mut st, "Meadow.png");
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        assert_ne!(std::fs::read(dir.join("Meadow.png")).unwrap(), old);
        let _ = std::fs::remove_file(dir.join("Meadow.png"));
    }

    #[test]
    fn cancel_changes_nothing_and_a_flat_copy_keeps_the_document_unsaved() {
        let (mut st, dir) = state("flat");
        st.session_mut().dirty = true;
        save_as(&mut st);
        st.cancel_dialog();
        assert!(st.session().dirty && st.session().path.is_none());
        save_as(&mut st);
        st.with_dialog::<Files>(|d, _| d.pick_format(format_of("jpeg").unwrap()));
        type_name(&mut st, "Copy.jpg");
        st.confirm_dialog();
        assert!(dir.join("Copy.jpg").is_file());
        assert!(st.session().dirty && st.session().path.is_none(), "the layers are not in the file");
    }

    #[test]
    fn names_get_the_extension_of_the_format() {
        let (mut st, dir) = state("names");
        save_as(&mut st);
        let target = |st: &mut AppState, name: &str| {
            type_name(st, name);
            st.dialog_ref::<Files>().unwrap().target()
        };
        assert_eq!(target(&mut st, "a").unwrap(), dir.join("a.rcraft"));
        assert_eq!(target(&mut st, "a.PSD").unwrap(), dir.join("a.PSD"));
        assert_eq!(target(&mut st, "v1.2").unwrap(), dir.join("v1.2.rcraft"));
        assert_eq!(target(&mut st, "名前.png").unwrap(), dir.join("名前.png"));
        for bad in ["", "  ", "..", "a/b", "a\\b"] {
            assert!(target(&mut st, bad).is_err(), "{bad:?}");
        }
        st.with_dialog::<Files>(|d, _| {
            d.name.text = "a.png".into();
            d.pick_format(format_of("psd").unwrap());
            assert_eq!(d.name.text, "a.psd");
        });
        assert_eq!(stem("Sierra Dusk.rcraft"), "Sierra Dusk");
        assert_eq!(stem("a:b/c.png"), "a_b_c");
        assert_eq!(stem("..."), "Untitled");
    }

    #[test]
    fn the_window_that_asks_for_a_file_gives_the_path_to_the_caller() {
        let (mut st, dir) = state("ask");
        ask(
            &mut st,
            Box::new(|st, p| {
                st.open_file(p);
            }),
        );
        type_name(&mut st, "missing.png");
        st.confirm_dialog();
        assert!(st.dialog_ref::<Files>().is_some(), "the window stays open for a file that does not exist");
        type_name(&mut st, "Meadow.png");
        st.confirm_dialog();
        assert_eq!(st.session().title, "Meadow.png");
        assert_eq!(st.session().path, Some(dir.join("Meadow.png")));
    }

    #[test]
    fn the_engine_writes_each_format_of_the_list() {
        for ext in ["rcraft", "psd", "png", "jpg", "webp", "tiff"] {
            assert!(format_of(ext).is_some(), "{ext}");
        }
        assert!(format_of("exe").is_none());
    }
}
