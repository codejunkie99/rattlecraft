//! The Libraries panel: swatches, gradients, patterns and color tables (LUT).

use std::cmp::Ordering;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::formats_pro::{self as pro, GradientPreset, PatternPreset};
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::studio_pro3::{Lut3D, apply_lut3d};
use rune::{El, Pixels, SurfaceFit, Tx, col, el, row, text};
use serde_json::json;

use super::W;
use crate::app::AppState;
use crate::commands;
use crate::dialogs::color_picker::{fill, per_line};
use crate::render;
use crate::tools::paint;
use crate::ui::tokens::{TY, TY_MED, TY_SMALL, size};
use crate::ui::{Look, Ui, icons, measure, motion};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Tab {
    #[default]
    Swatches,
    Gradients,
    Patterns,
    Luts,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::Swatches, Tab::Gradients, Tab::Patterns, Tab::Luts];

    fn name(self) -> &'static str {
        ["Swatches", "Gradients", "Patterns", "LUTs"][self as usize]
    }

    /// The name of the presets in the commands of the engine.
    fn kind(self) -> &'static str {
        ["swatches", "gradients", "patterns", "luts"][self as usize]
    }

    /// The file formats: the first one is for a path without an extension.
    fn formats(self) -> &'static [&'static str] {
        let more = commands::exists("presets.export");
        match self {
            Tab::Swatches if more => &["aco", "ase", "act", "gpl", "pal"],
            Tab::Gradients if more => &["grd", "ggr", "svg", "css"],
            Tab::Swatches => &["aco"],
            Tab::Gradients => &["grd"],
            Tab::Patterns => &["pat"],
            Tab::Luts => &["cube"],
        }
    }
}

#[derive(Default)]
pub struct State {
    pub tab: Tab,
    swatch: Option<usize>,
    gradient: Option<usize>,
    /// The pattern for fills.
    pub pattern: usize,
    lut: Option<usize>,
    /// Color tables from files. The engine has no list for them.
    luts: Vec<Lut3D>,
    /// The groups that a person opened or closed. At the start, only the first group of a tab is open.
    changed: HashSet<(Tab, String)>,
}

/// A group of presets: its name, and the positions of its presets in the list of the session.
struct Group {
    name: String,
    items: Range<usize>,
    open: bool,
}

fn groups(st: &AppState, tab: Tab) -> Vec<Group> {
    let (s, changed) = (st.session(), &st.panels.library.changed);
    let library = &s.v5.formats.library;
    let (names, len): (Vec<(&str, usize)>, usize) = match tab {
        Tab::Swatches => (library.swatches.groups.iter().map(|g| (g.name.as_str(), g.items.len())).collect(), s.swatches.len()),
        Tab::Gradients => (library.gradients.groups.iter().map(|g| (g.name.as_str(), g.items.len())).collect(), s.gradients.len()),
        Tab::Patterns => (library.patterns.groups.iter().map(|g| (g.name.as_str(), g.items.len())).collect(), s.patterns.len()),
        Tab::Luts => return Vec::new(),
    };
    let mut parts = Vec::new();
    let mut at = 0;
    for (name, n) in names.into_iter().filter(|(_, n)| *n > 0) {
        parts.push((name.to_string(), at..at + n));
        at += n;
    }
    match at.cmp(&len) {
        Ordering::Equal => {}
        // The color picker adds a color to the list. The library takes it with its next command.
        Ordering::Less => parts.push(("New".to_string(), at..len)),
        Ordering::Greater => parts = vec![("All presets".to_string(), 0..len)],
    }
    let is_open = |first: bool, name: &String| first != changed.contains(&(tab, name.clone()));
    parts.into_iter().enumerate().map(|(i, (name, items))| Group { open: is_open(i == 0, &name), name, items }).collect()
}

fn toggle_group(st: &mut AppState, tab: Tab, name: &str) {
    let (changed, key) = (&mut st.panels.library.changed, (tab, name.to_string()));
    if !changed.remove(&key) {
        changed.insert(key);
    }
}

/// Opens the group of a preset.
fn reveal(st: &mut AppState, tab: Tab, i: usize) {
    if let Some(g) = groups(st, tab).into_iter().find(|g| !g.open && g.items.contains(&i)) {
        toggle_group(st, tab, &g.name);
    }
}

const LUTS: [&str; 4] = ["Teal & Orange", "Kodak 2383", "Fuji Classic", "Bleach Bypass"];

/// The color table at a position of the list: first the built-in ones, then the ones from files.
fn lut(st: &AppState, i: usize) -> Option<Lut3D> {
    match LUTS.get(i) {
        Some(name) => Some(Lut3D::preset(name)),
        None => st.panels.library.luts.get(i - LUTS.len()).cloned(),
    }
}

// ---- Actions ----

/// The active layer can get new pixels. If not, the person sees the reason.
fn ready(st: &mut AppState) -> bool {
    let why = paint::blocked(st.active_layer());
    if let Some(why) = why {
        st.error(why);
    }
    why.is_none()
}

fn use_swatch(st: &mut AppState, i: usize) {
    let Some((_, c)) = st.session().swatches.get(i).cloned() else { return };
    st.panels.library.swatch = Some(i);
    st.session_mut().foreground = c;
    super::color::remember(st, c);
}

fn use_as_background(st: &mut AppState, i: usize) {
    let Some((_, c)) = st.session().swatches.get(i).cloned() else { return };
    st.session_mut().background = c;
    super::color::remember(st, c);
}

fn add_swatch(st: &mut AppState) {
    if let Some(r) = st.apply("presets.addSwatch", &json!({})) {
        // An engine with groups puts the color at the end of its group, and not at the end of the list.
        let last = st.session().swatches.len().saturating_sub(1);
        let i = r["index"].as_u64().map_or(last, |i| i as usize);
        st.panels.library.swatch = Some(i);
        reveal(st, Tab::Swatches, i);
    }
}

fn apply_gradient(st: &mut AppState, i: usize) {
    st.panels.library.gradient = Some(i);
    if i < st.session().gradients.len() && ready(st) {
        st.run("presets.applyGradient", json!({"index": i}));
    }
}

fn fill_pattern(st: &mut AppState, i: usize) {
    if i < st.session().patterns.len() && ready(st) {
        st.run("presets.fillPattern", json!({"index": i}));
    }
}

fn apply_lut(st: &mut AppState, i: usize) {
    let Some(table) = lut(st, i) else { return };
    st.panels.library.lut = Some(i);
    if !ready(st) {
        return;
    }
    if let Some(name) = LUTS.get(i) {
        st.session_mut().lut_preset = name.to_string();
    }
    st.edit_once("Color Lookup", move |s| {
        let at = s.active_layer_idx();
        let Some(l) = s.doc.layers.get(at) else { return };
        let mut new = apply_lut3d(&l.pixels, &table);
        // Only the selected part changes.
        if s.doc.has_selection {
            let (m, old) = (&s.doc.selection, &l.pixels);
            for (n, px) in new.data.chunks_exact_mut(4).enumerate() {
                let x = (n as u32 % old.w) as i32 + l.offset_x;
                let y = (n as u32 / old.w) as i32 + l.offset_y;
                let inside = x >= 0 && y >= 0 && (x as u32) < m.w && (y as u32) < m.h;
                let k = if inside { m.get(x as u32, y as u32) as f32 / 255.0 } else { 0.0 };
                for (c, v) in px.iter_mut().enumerate() {
                    let from = old.data[n * 4 + c] as f32;
                    *v = (from + (*v as f32 - from) * k).round() as u8;
                }
            }
        }
        s.doc.layers[at].pixels = new;
    });
}

/// Deletes a preset. The built-in color tables stay.
fn delete(st: &mut AppState, tab: Tab, i: usize) {
    let own = i.checked_sub(LUTS.len());
    let s = st.session();
    let name = match tab {
        Tab::Swatches => s.swatches.get(i).map(|p| p.0.clone()),
        Tab::Gradients => s.gradients.get(i).map(|p| p.name.clone()),
        Tab::Patterns => s.patterns.get(i).map(|p| p.name.clone()),
        Tab::Luts => own.and_then(|n| st.panels.library.luts.get(n)).map(|l| l.title.clone()),
    };
    let Some(name) = name else { return };
    if tab == Tab::Luts {
        st.panels.library.luts.remove(own.unwrap_or(0));
    } else if commands::exists("presets.delete") {
        if st.apply("presets.delete", &json!({"kind": tab.kind(), "index": i})).is_none() {
            return;
        }
    } else {
        let s = st.session_mut();
        match tab {
            Tab::Swatches => {
                s.swatches.remove(i);
            }
            Tab::Gradients => {
                s.gradients.remove(i);
            }
            Tab::Patterns | Tab::Luts => {
                s.patterns.remove(i);
            }
        }
    }
    let o = &mut st.panels.library;
    match tab {
        Tab::Swatches => o.swatch = None,
        Tab::Gradients => o.gradient = None,
        Tab::Patterns if i <= o.pattern => o.pattern = o.pattern.saturating_sub(1),
        Tab::Patterns => {}
        Tab::Luts => o.lut = None,
    }
    st.info(format!("Deleted “{name}”."));
}

// ---- Files ----

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// Reads the presets of a file. The result is the tab and the number of new presets. Brushes have no tab here.
pub fn import(st: &mut AppState, path: &Path) -> Result<(Option<Tab>, usize), String> {
    let ext = extension(path);
    let command = match ext.as_str() {
        "abr" | "gbr" | "gih" | "vbr" => "brush.import",
        "cube" => "",
        _ => "presets.import",
    };
    if commands::exists(command) {
        let r = st.session_mut().dispatch(command, &json!({"path": path.display().to_string()}))?;
        if command == "brush.import" {
            let names: Vec<String> = r["names"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(String::from)).collect();
            super::brushes::copy_from_engine(st, &names);
            return Ok((None, names.len()));
        }
        let tab = Tab::ALL.into_iter().find(|t| r["kind"].as_str() == Some(t.kind()));
        return Ok((tab, r["count"].as_u64().unwrap_or(1) as usize));
    }
    let bytes = st.session().io.read(path)?;
    let s = st.session_mut();
    match ext.as_str() {
        "aco" => {
            let list = pro::decode_aco(&bytes)?;
            let n = list.len();
            s.swatches.extend(list);
            Ok((Some(Tab::Swatches), n))
        }
        "grd" => {
            let g = pro::decode_grd_preset(&bytes)?;
            s.gradients.push(g);
            Ok((Some(Tab::Gradients), 1))
        }
        "pat" => {
            let p = pro::decode_pat_preset(&bytes)?;
            s.patterns.push(p);
            Ok((Some(Tab::Patterns), 1))
        }
        "abr" => {
            let list = pro::decode_abr(&bytes)?;
            let n = list.len();
            s.brushes.extend(list);
            Ok((None, n))
        }
        "cube" => {
            let mut table = Lut3D::parse_cube(&String::from_utf8_lossy(&bytes))?;
            if table.size < 2 || table.data.len() < table.size.pow(3) {
                return Err("the color table is not complete".into());
            }
            // Many files have no title, or the name of the program that made them.
            if let Some(name) = path.file_stem() {
                table.title = name.to_string_lossy().into_owned();
            }
            st.panels.library.luts.push(table);
            Ok((Some(Tab::Luts), 1))
        }
        _ => Err("this is not a preset file. Choose an ACO, ASE, GRD, PAT, ABR or CUBE file".into()),
    }
}

/// Imports a file and shows the result. The Brushes panel uses it too.
pub fn import_file(st: &mut AppState, path: PathBuf) {
    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    match import(st, &path) {
        Ok((tab, n)) => {
            let what = match (tab, n) {
                (Some(Tab::Swatches), 1) => "swatch",
                (Some(Tab::Swatches), _) => "swatches",
                (Some(Tab::Gradients), 1) => "gradient",
                (Some(Tab::Gradients), _) => "gradients",
                (Some(Tab::Patterns), 1) => "pattern",
                (Some(Tab::Patterns), _) => "patterns",
                (Some(Tab::Luts), _) => "color table",
                (None, 1) => "brush",
                (None, _) => "brushes",
            };
            match tab {
                Some(t) => {
                    st.show_panel(super::Panel::Library);
                    st.panels.library.tab = t;
                    let s = st.session();
                    let len = [s.swatches.len(), s.gradients.len(), s.patterns.len(), 0][t as usize];
                    reveal(st, t, len.saturating_sub(1));
                }
                None => st.show_panel(super::Panel::Brushes),
            }
            st.info(format!("Imported {n} {what} from {name}."));
        }
        Err(e) => st.error(format!("Cannot import {name}: {}.", e.trim_end_matches('.'))),
    }
}

/// Writes the presets of a tab. The extension selects the format.
pub fn export(st: &mut AppState, tab: Tab, path: &Path) -> Result<PathBuf, String> {
    let mut path = path.to_path_buf();
    let formats = tab.formats();
    if path.extension().is_none() {
        path.set_extension(formats[0]);
    }
    let ext = extension(&path);
    if !formats.contains(&ext.as_str()) {
        return Err(format!("the format .{ext} cannot hold {}. Use .{}", tab.kind(), formats.join(" or .")));
    }
    let o = &st.panels.library;
    let one = match tab {
        Tab::Swatches => 0,
        Tab::Gradients => o.gradient.unwrap_or(0),
        Tab::Patterns => o.pattern,
        Tab::Luts => o.lut.unwrap_or(0),
    };
    if tab != Tab::Luts && commands::exists("presets.export") {
        let mut p = json!({"kind": tab.kind(), "path": path.display().to_string()});
        // These formats have space for one gradient.
        if matches!(ext.as_str(), "ggr" | "svg") {
            p["index"] = json!(one);
        }
        st.session_mut().dispatch("presets.export", &p)?;
        return Ok(path);
    }
    let s = st.session();
    let bytes = match tab {
        Tab::Swatches => pro::encode_aco(&s.swatches),
        Tab::Gradients => pro::encode_grd_preset(s.gradients.get(one).ok_or("there is no gradient")?),
        Tab::Patterns => pro::encode_pat_preset(s.patterns.get(one).ok_or("there is no pattern")?),
        Tab::Luts => lut(st, one).ok_or("there is no color table")?.export_cube().into_bytes(),
    };
    s.io.write(&path, &bytes)
}

fn export_file(st: &mut AppState, tab: Tab, path: PathBuf) {
    match export(st, tab, &path) {
        Ok(p) => st.info(format!("Saved {}", p.display())),
        Err(e) => st.error(format!("Cannot export: {}.", e.trim_end_matches('.'))),
    }
}

// ---- View ----

pub fn header(ui: &Ui) -> Option<El> {
    let tab = ui.s.panels.library.tab;
    let all = commands::exists("presets.export");
    let help = match tab {
        Tab::Swatches => "Export all swatches",
        Tab::Gradients if all => "Export all gradients",
        Tab::Gradients => "Export the last used gradient",
        Tab::Patterns if all => "Export all patterns",
        Tab::Patterns => "Export the selected pattern",
        Tab::Luts => "Export the last used color table",
    };
    Some(
        row()
            .gap(2.0)
            .items_center()
            .child(ui.icon_btn_sm("lib-import", &icons::IMPORT, "Import a preset file (ACO, ASE, GRD, PAT, ABR, CUBE)", Look::Idle).on_press(|st: &mut AppState, tx: &mut Tx| {
                st.commit_typing();
                st.pick_file(import_file);
                st.flush(tx);
            }))
            .child(ui.icon_btn_sm("lib-export", &icons::EXPORT, help, Look::Idle).on_press(move |st: &mut AppState, tx: &mut Tx| {
                st.commit_typing();
                crate::dialogs::path::ask_new(st, tab.name(), tab.name(), tab.formats()[0], Box::new(move |st: &mut AppState, path: PathBuf| export_file(st, tab, path)));
                st.flush(tx);
            })),
    )
}

pub fn view(ui: &Ui) -> El {
    let tab = ui.s.panels.library.tab;
    let names = Tab::ALL.map(Tab::name);
    let content = match tab {
        Tab::Swatches => swatches(ui),
        Tab::Gradients => gradients(ui),
        Tab::Patterns => patterns(ui),
        Tab::Luts => luts(ui),
    };
    col().w(W).gap(12.0).child(ui.segmented("lib-tab", &names, tab as usize, W, |st, i| st.panels.library.tab = Tab::ALL[i.min(3)])).child(content)
}

/// The line below a grid: the selected preset and its actions.
fn detail(ui: &Ui, sample: El, name: &str, actions: Vec<El>) -> El {
    let used = 28.0 + 8.0 + actions.len() as f32 * 26.0;
    let mut right = row().gap(2.0).items_center();
    for a in actions {
        right = right.child(a);
    }
    row()
        .w(W)
        .h(32.0)
        .items_center()
        .justify_between()
        .child(row().gap(8.0).items_center().child(sample).child(ui.label(measure::fit(name, W - used, 12.0, 450.0))))
        .child(right)
}

/// The groups of a tab with their title lines. `content` draws the presets of an open group.
fn in_groups(ui: &Ui, tab: Tab, content: impl Fn(Range<usize>) -> El) -> El {
    let t = ui.t;
    let mut out = col().w(W);
    for (n, g) in groups(ui.s, tab).into_iter().enumerate() {
        let count = g.items.len().to_string();
        let name_w = W - 14.0 - 6.0 - 8.0 - measure::small(&count).ceil() - 4.0;
        let name = g.name.clone();
        out = out.child(
            row()
                .key(format!("lib-group-{n}"))
                .role("button")
                .w(W)
                .h(28.0)
                .gap(6.0)
                .items_center()
                .radius(size::R_BUTTON)
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| toggle_group(st, tab, &name))
                .child(ui.icon(if g.open { &icons::CHEVRON_DOWN } else { &icons::CHEVRON_RIGHT }, 14.0, t.text3))
                .child(el().w(name_w).child(text(measure::fit(&g.name, name_w - 4.0, 12.0, 500.0)).font(TY_MED).color(t.text)))
                .child(text(count).font(TY_SMALL).color(t.text3)),
        );
        let mut part = motion::fold(col().key(format!("lib-fold-{n}")).w(W), g.open);
        if g.open {
            part = part.child(ui.gap(4.0)).child(content(g.items)).child(ui.gap(8.0));
        }
        out = out.child(part);
    }
    out
}

fn swatches(ui: &Ui) -> El {
    let st = ui.s;
    let list = &st.session().swatches;
    let add = ui.action_btn("lib-add", &icons::PLUS, "Add foreground color").on_press(add_swatch);
    if list.is_empty() {
        return ui.empty("No swatches", "Swatches keep the colors that you use again. Add the foreground color or import a file.", Some(add));
    }
    let side = 20.0;
    let at = st.panels.library.swatch.filter(|i| *i < list.len());
    let n = per_line(W, side);
    let grid = |items: Range<usize>| {
        let mut grid = col().w(W).gap(4.0);
        for (r, line) in list[items.clone()].chunks(n).enumerate() {
            let mut out = row().gap(4.0);
            for (c, (name, color)) in line.iter().enumerate() {
                let i = items.start + r * n + c;
                let mut e = ui
                    .swatch(format!("lib-swatch-{i}"), fill(*color), side)
                    .role("button")
                    .help(name.clone())
                    .hit()
                    .on_press(move |st: &mut AppState| use_swatch(st, i));
                if at == Some(i) {
                    e = e.border(2.0, ui.t.accent);
                }
                out = out.child(e);
            }
            grid = grid.child(out);
        }
        grid
    };
    let foot = match at {
        Some(i) => {
            let (name, c) = &list[i];
            detail(
                ui,
                ui.swatch("lib-current", fill(*c), 20.0),
                name,
                vec![
                    ui.icon_btn_sm("lib-background", &icons::SWAP, "Use as background color", Look::Idle).on_press(move |st: &mut AppState| use_as_background(st, i)),
                    ui.icon_btn_sm("lib-delete", &icons::TRASH, "Delete the swatch", Look::Idle).on_press(move |st: &mut AppState| delete(st, Tab::Swatches, i)),
                ],
            )
        }
        None => row().h(32.0).items_center().child(ui.hint("Press a swatch to use its color.")),
    };
    col().w(W).gap(8.0).child(in_groups(ui, Tab::Swatches, grid)).child(foot).child(row().w(W).child(add))
}

fn strip_color(g: &GradientPreset, p: f32) -> Rgba8 {
    let at = p * 255.0;
    let color = |c: [u8; 4]| Rgba8::new(c[0], c[1], c[2], c[3]);
    let Some(after) = g.stops.iter().position(|s| s.0 as f32 >= at) else {
        return g.stops.last().map_or(Rgba8::black(), |s| color(s.1));
    };
    let b = g.stops[after];
    if after == 0 {
        return color(b.1);
    }
    let a = g.stops[after - 1];
    let k = (at - a.0 as f32) / (b.0 as f32 - a.0 as f32).max(1.0);
    let mix = |i: usize| (a.1[i] as f32 + (b.1[i] as f32 - a.1[i] as f32) * k).round() as u8;
    Rgba8::new(mix(0), mix(1), mix(2), mix(3))
}

/// One pixel over the transparency grid.
fn over_grid(c: [u8; 4], x: u32, y: u32) -> [u8; 4] {
    let grid = if (x / 5 + y / 5) % 2 == 0 { 150u32 } else { 110 };
    let a = c[3] as u32;
    let v = |v: u8| ((v as u32 * a + grid * (255 - a)) / 255) as u8;
    [v(c[0]), v(c[1]), v(c[2]), 255]
}

fn gradient_picture(g: &GradientPreset, w: u32, h: u32) -> ([u32; 2], Vec<u8>) {
    let line: Vec<Rgba8> = (0..w).map(|x| strip_color(g, x as f32 / (w - 1).max(1) as f32)).collect();
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for (x, c) in line.iter().enumerate() {
            out.extend_from_slice(&over_grid([c.r, c.g, c.b, c.a], x as u32, y));
        }
    }
    ([w, h], out)
}

fn gradients(ui: &Ui) -> El {
    let st = ui.s;
    let list = &st.session().gradients;
    if list.is_empty() {
        return ui.empty("No gradients", "Press the import button above to read gradients from a GRD file.", None);
    }
    let line = |i: usize| {
        let g = &list[i];
        let px = st.panels.color.pictures.get(&format!("lib-gradient-{i}"), &g.stops, || gradient_picture(g, 112, 20));
        let name_w = W - 8.0 - 112.0 - 10.0 - 28.0;
        row()
            .key(format!("lib-gradient-{i}"))
            .role("button")
            .help("Fill the layer with this gradient")
            .w(W)
            .h(32.0)
            .px(4.0)
            .gap(10.0)
            .radius(size::R_BUTTON)
            .items_center()
            .hover(ui.t.hover)
            .hit()
            .on_press(move |st: &mut AppState| apply_gradient(st, i))
            .child(ui.thumb(&px, 112.0, 20.0))
            .child(el().w(name_w - 6.0).child(ui.label(measure::fit(&g.name, name_w - 8.0, 12.0, 450.0))))
            .child(ui.icon_btn_sm(format!("lib-gradient-delete-{i}"), &icons::TRASH, "Delete the gradient", Look::Idle).on_press(move |st: &mut AppState| delete(st, Tab::Gradients, i)))
    };
    let lines = |items: Range<usize>| items.map(line).fold(col().w(W).gap(2.0), El::child);
    col().w(W).child(in_groups(ui, Tab::Gradients, lines)).child(ui.gap(6.0)).child(ui.hint("Press a gradient to fill the active layer."))
}

/// A cheap fingerprint of a pattern, because the view needs it in each frame.
fn fingerprint(p: &PatternPreset) -> u64 {
    let mut h = DefaultHasher::new();
    (&p.name, p.w, p.h, p.pixels.len()).hash(&mut h);
    let step = (p.pixels.len() / 256).max(1) | 1;
    for v in p.pixels.iter().step_by(step) {
        v.hash(&mut h);
    }
    h.finish()
}

/// The pattern as tiles in a square of the side `n`. A large tile becomes smaller.
fn pattern_picture(p: &PatternPreset, n: u32) -> ([u32; 2], Vec<u8>) {
    let step = (p.w.max(p.h) as f32 / n as f32).max(1.0);
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let (px, py) = ((x as f32 * step) as usize % p.w.max(1) as usize, (y as f32 * step) as usize % p.h.max(1) as usize);
            let i = (py * p.w as usize + px) * 4;
            let c = p.pixels.get(i..i + 4).map_or([0; 4], |c| [c[0], c[1], c[2], c[3]]);
            out.extend_from_slice(&over_grid(c, x, y));
        }
    }
    ([n, n], out)
}

/// A picture that a person can select.
fn tile(ui: &Ui, key: String, px: &Pixels, dim: [f32; 2], on: bool, help: &str) -> El {
    let e = el().key(key).role("button").help(help.to_string()).size(dim[0], dim[1]).radius(size::R_BUTTON).hover(ui.t.hover);
    let e = if on { e.border(2.0, ui.t.accent) } else { e.border(1.0, ui.t.line_strong) };
    let picture = el().absolute(3.0, 3.0).size(dim[0] - 6.0, dim[1] - 6.0).radius(3.0).clip_rounded(3.0).inert();
    e.hit().child(picture.child(el().w_full().h_full().pixels_fit(px, SurfaceFit::Fill)))
}

fn patterns(ui: &Ui) -> El {
    let st = ui.s;
    let list = &st.session().patterns;
    if list.is_empty() {
        return ui.empty("No patterns", "Press the import button above to read patterns from a PAT file.", None);
    }
    let at = st.panels.library.pattern.min(list.len() - 1);
    let picture = |i: usize| st.panels.color.pictures.get(&format!("lib-pattern-{i}"), fingerprint(&list[i]), || pattern_picture(&list[i], 43));
    let grid = |items: Range<usize>| {
        let mut grid = col().w(W).gap(4.0);
        for from in items.clone().step_by(5) {
            let mut out = row().gap(4.0);
            for i in from..(from + 5).min(items.end) {
                let t = tile(ui, format!("lib-pattern-{i}"), &picture(i), [49.0, 49.0], i == at, &list[i].name);
                out = out.child(t.on_press(move |st: &mut AppState| st.panels.library.pattern = i));
            }
            grid = grid.child(out);
        }
        grid
    };
    let p = &list[at];
    let foot = detail(
        ui,
        ui.thumb(&picture(at), 24.0, 24.0),
        &format!("{}, {} × {} px", p.name, p.w, p.h),
        vec![ui.icon_btn_sm("lib-delete", &icons::TRASH, "Delete the pattern", Look::Idle).on_press(move |st: &mut AppState| delete(st, Tab::Patterns, at))],
    );
    let use_it = ui.action_btn("lib-fill", &icons::BUCKET, "Fill the layer").on_press(move |st: &mut AppState| fill_pattern(st, at));
    col().w(W).gap(8.0).child(in_groups(ui, Tab::Patterns, grid)).child(foot).child(row().w(W).child(use_it))
}

fn luts(ui: &Ui) -> El {
    let st = ui.s;
    let own = &st.panels.library.luts;
    let names: Vec<&str> = LUTS.into_iter().chain(own.iter().map(|l| l.title.as_str())).collect();
    let (w, h) = (127.0, 74.0);
    let part = [w as u32 - 6, h as u32 - 6];
    let mut out = col().w(W).gap(8.0);
    for (r, pair) in names.chunks(2).enumerate() {
        let mut line = row().gap(8.0);
        for (c, name) in pair.iter().enumerate() {
            let i = r * 2 + c;
            let px = st.panels.color.pictures.get(&format!("lib-lut-{i}"), (st.revision, name), || {
                let (dim, data) = render::thumbnail(&st.flat(), [0, 0], cover(st.doc_size(), part), part);
                match lut(st, i) {
                    Some(t) => {
                        let mut small = Surface::blank(dim[0], dim[1]);
                        small.data = data;
                        (dim, apply_lut3d(&small, &t).data)
                    }
                    None => (dim, data),
                }
            });
            let mut foot = row().w(w).h(24.0).items_center().justify_between().child(text(measure::fit(name, w - 30.0, 11.0, 450.0)).font(TY_SMALL).color(ui.t.text2));
            if i >= LUTS.len() {
                foot = foot.child(ui.icon_btn_sm(format!("lib-lut-delete-{i}"), &icons::TRASH, "Delete the color table", Look::Idle).on_press(move |st: &mut AppState| delete(st, Tab::Luts, i)));
            }
            let t = tile(ui, format!("lib-lut-{i}"), &px, [w, h], st.panels.library.lut == Some(i), "Change the colors of the active layer with this table");
            line = line.child(col().w(w).child(t.on_press(move |st: &mut AppState| apply_lut(st, i))).child(foot));
        }
        out = out.child(line);
    }
    out.child(text("Press a table to change the colors of the layer.").font(TY).color(ui.t.text3))
}

/// The part of the document that fills a tile without empty borders.
fn cover(doc: [u32; 2], tile: [u32; 2]) -> [u32; 2] {
    let k = (doc[0].max(1) as f32 / tile[0] as f32).min(doc[1].max(1) as f32 / tile[1] as f32);
    [((tile[0] as f32 * k) as u32).max(1), ((tile[1] as f32 * k) as u32).max(1)]
}

/// States for screenshots.
pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn open(st: &mut AppState, tab: Tab) {
        st.panel = Some(super::Panel::Library);
        st.panels.library.tab = tab;
    }
    vec![
        ("library_swatches", |st| {
            open(st, Tab::Swatches);
            use_swatch(st, 3);
        }),
        ("library_gradients", |st| open(st, Tab::Gradients)),
        ("library_patterns", |st| {
            open(st, Tab::Patterns);
            st.panels.library.pattern = 2;
        }),
        ("library_luts", |st| open(st, Tab::Luts)),
        ("library_empty", |st| {
            open(st, Tab::Swatches);
            st.session_mut().swatches.clear();
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A new folder for the files of one test.
    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rattlecraft-library-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn pixels(st: &AppState) -> Vec<u8> {
        st.active_layer().unwrap().pixels.data.clone()
    }

    #[test]
    fn a_swatch_sets_the_color_and_can_be_deleted() {
        let mut st = AppState::new(true);
        let (n, c) = (st.session().swatches.len(), st.session().swatches[3].1);
        use_swatch(&mut st, 3);
        assert_eq!(st.session().foreground, c);
        use_as_background(&mut st, 1);
        assert_eq!(st.session().background, st.session().swatches[1].1);
        use_swatch(&mut st, 999);
        st.session_mut().foreground = Rgba8::new(1, 2, 3, 255);
        add_swatch(&mut st);
        assert_eq!(st.session().swatches.len(), n + 1);
        let at = st.panels.library.swatch.unwrap();
        assert_eq!(st.session().swatches[at].1, Rgba8::new(1, 2, 3, 255));
        delete(&mut st, Tab::Swatches, at);
        delete(&mut st, Tab::Swatches, 999);
        assert_eq!((st.session().swatches.len(), st.panels.library.swatch), (n, None));
    }

    #[test]
    fn presets_change_the_layer_with_one_undo_step() {
        let mut st = AppState::new(true);
        st.select_layer(0);
        let actions: [fn(&mut AppState, usize); 3] = [apply_gradient, fill_pattern, apply_lut];
        for f in actions {
            let (before, steps) = (pixels(&st), st.session().past.len());
            f(&mut st, 1);
            assert_ne!(pixels(&st), before);
            assert_eq!(st.session().past.len(), steps + 1);
            st.cmd("edit.undo");
            assert_eq!(pixels(&st), before);
        }
    }

    #[test]
    fn each_preset_is_in_one_group() {
        let mut st = AppState::new(true);
        let s = st.session();
        for (tab, len) in [(Tab::Swatches, s.swatches.len()), (Tab::Gradients, s.gradients.len()), (Tab::Patterns, s.patterns.len())] {
            let list = groups(&st, tab);
            assert!(list.len() > 1 && list[0].open && list[1..].iter().all(|g| !g.open), "{tab:?}");
            assert_eq!(list.iter().flat_map(|g| g.items.clone()).collect::<Vec<_>>(), (0..len).collect::<Vec<_>>(), "{tab:?}");
        }
        let (n, last) = (st.session().swatches.len(), |st: &AppState| groups(st, Tab::Swatches).pop().unwrap());
        // The color picker adds a color to the list. The next command of the library takes it.
        st.session_mut().swatches.push(("Picked".into(), Rgba8::new(9, 8, 7, 255)));
        assert_eq!((last(&st).name.as_str(), last(&st).items), ("New", n..n + 1));
        add_swatch(&mut st);
        assert_eq!(st.panels.library.swatch, Some(n + 1));
        assert!(last(&st).open && last(&st).items.contains(&n), "the group with the new color opens");
        let name = last(&st).name;
        toggle_group(&mut st, Tab::Swatches, &name);
        assert!(!last(&st).open);
        st.session_mut().swatches.truncate(3);
        assert_eq!(groups(&st, Tab::Swatches)[0].items, 0..3);
    }

    #[test]
    fn a_locked_layer_does_not_change() {
        let mut st = AppState::new(true);
        st.select_layer(0);
        let i = st.session().active_layer_idx();
        st.session_mut().doc.layers[i].flags.locked_all = true;
        let steps = st.session().past.len();
        apply_gradient(&mut st, 0);
        fill_pattern(&mut st, 0);
        apply_lut(&mut st, 0);
        assert_eq!(st.session().past.len(), steps);
        assert!(st.visible_toasts().any(|t| t.1.text.contains("locked")));
        st.session_mut().doc.layers.clear();
        apply_lut(&mut st, 0);
        assert_eq!(st.session().past.len(), steps);
    }

    #[test]
    fn a_color_table_changes_only_the_selection() {
        let mut st = AppState::new(true);
        st.select_layer(0);
        let at = st.session().active_layer_idx();
        let c = Rgba8::new(120, 90, 60, 255);
        st.edit_once("Fill", |s| s.doc.layers[at].pixels.fill_all(c));
        st.apply("select.all", &json!({}));
        st.apply("select.modify.contract", &json!({"radius": 40, "applyAtCanvasBounds": true}));
        assert!(st.session().doc.has_selection);
        apply_lut(&mut st, 3);
        let l = st.active_layer().unwrap();
        assert_eq!(l.pixels.get_pixel(2, 2), c);
        assert_ne!(l.pixels.get_pixel(l.pixels.w / 2, l.pixels.h / 2), c);
    }

    #[test]
    fn files_keep_the_presets() {
        let mut st = AppState::new(true);
        let d = folder("files");
        let first = st.session().swatches.clone();
        st.panels.library.gradient = Some(2);
        st.panels.library.lut = Some(1);
        for (tab, more) in [(Tab::Swatches, first.len()), (Tab::Gradients, 1), (Tab::Patterns, 1), (Tab::Luts, 1)] {
            let path = export(&mut st, tab, &d.join(tab.name())).unwrap();
            assert_eq!(extension(&path), tab.formats()[0]);
            let (to, n) = import(&mut st, &path).unwrap();
            assert_eq!(to, Some(tab));
            // An engine with the complete library exports all presets of the kind.
            assert!(n >= more, "{tab:?}: {n}");
        }
        assert_eq!(st.session().swatches.len(), 2 * first.len());
        assert_eq!(st.session().swatches[first.len()].1, first[0].1);
        let n = LUTS.len();
        let (a, b) = (lut(&st, 1).unwrap(), lut(&st, n).unwrap());
        assert!(a.data.iter().zip(&b.data).all(|(a, b)| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-3)));
        delete(&mut st, Tab::Luts, n);
        delete(&mut st, Tab::Luts, 0);
        assert!(st.panels.library.luts.is_empty() && lut(&st, n).is_none());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_file_with_errors_changes_nothing() {
        let mut st = AppState::new(true);
        let d = folder("errors");
        let n = st.session().swatches.len();
        for name in ["a.aco", "a.grd", "a.pat", "a.cube", "a.txt", "a"] {
            std::fs::write(d.join(name), b"LUT_3D_SIZE 9\n0 0").unwrap();
            assert!(import(&mut st, &d.join(name)).is_err(), "{name}");
        }
        assert!(import(&mut st, &d.join("missing.aco")).is_err());
        assert!(export(&mut st, Tab::Luts, &d.join("a.png")).is_err());
        import_file(&mut st, d.join("missing.aco"));
        assert!(st.visible_toasts().any(|t| t.1.text.contains("missing.aco")));
        assert_eq!(st.session().swatches.len(), n);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_gradient_strip_shows_its_stops() {
        let g = GradientPreset { name: "g".into(), stops: vec![(0, [0, 0, 0, 255]), (128, [255, 0, 0, 255]), (255, [255, 255, 255, 255])] };
        assert_eq!(strip_color(&g, 0.0), Rgba8::black());
        assert_eq!(strip_color(&g, 128.0 / 255.0), Rgba8::new(255, 0, 0, 255));
        assert_eq!(strip_color(&g, 1.0), Rgba8::white());
        assert_eq!(strip_color(&GradientPreset { name: String::new(), stops: vec![] }, 0.5), Rgba8::black());
        let empty = PatternPreset { name: String::new(), w: 0, h: 0, pixels: vec![] };
        assert_eq!(pattern_picture(&empty, 8).1.len(), 256);
    }
}
