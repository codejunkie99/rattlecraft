//! The menu bar. A few commands have a fixed place. The catalog of the engine gives all other commands, so a new command
//! is always in a menu.

use std::collections::HashSet;
use std::sync::LazyLock;

use rune::{Color, El, PointerEvent, Tx, col, el, row, text};

use crate::app::AppState;
use crate::commands;
use crate::keymap;
use crate::panels::Panel;
use crate::ui::tokens::*;
use crate::ui::{Ui, icons, measure, motion};

#[derive(Default)]
pub struct MenuState {
    open: Option<usize>,
    /// The row with an open submenu, for each level.
    path: Vec<usize>,
}

impl MenuState {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    /// Opens a menu by its name, for tests and scenes.
    pub fn open(&mut self, name: &str, path: &[usize]) {
        self.open = MENUS.iter().position(|(n, _)| *n == name);
        self.path = path.to_vec();
    }
}

/// The fixed part of a menu.
enum Fixed {
    C(&'static str),
    Sep,
    /// A submenu: its name, and the start of the ids that belong to it.
    G(&'static str, &'static str),
    Recent,
    Panels,
    Documents,
}

use Fixed::*;

const MENUS: [(&str, &[Fixed]); 10] = [
    (
        "File",
        &[
            C("file.new"),
            C("file.open"),
            Recent,
            Sep,
            C("ui.closeTab"),
            C("file.save"),
            C("ui.saveAs"),
            C("file.revert"),
            Sep,
            C("file.export.quickExportAsPng"),
            C("file.export.exportAs"),
            G("Export", "file.export."),
            G("Import", "file.import."),
            Sep,
            C("file.placeEmbedded"),
            C("file.placeLinked"),
            Sep,
            G("Automate", "file.automate."),
            G("Scripts", "file.scripts."),
            Sep,
            C("file.print"),
            G("Print", "file.print"),
            Sep,
            C("ui.quit"),
        ],
    ),
    (
        "Edit",
        &[
            C("edit.undo"),
            C("edit.redo"),
            C("edit.toggleLastState"),
            Sep,
            C("edit.cut"),
            C("edit.copy"),
            C("edit.copyMerged"),
            C("edit.paste"),
            G("Paste Special", "edit.pasteSpecial."),
            C("edit.clear"),
            Sep,
            C("edit.search"),
            Sep,
            C("edit.fill"),
            C("edit.stroke"),
            C("edit.contentAwareFill"),
            C("edit.fade"),
            Sep,
            C("edit.contentAwareScale"),
            C("edit.freeTransform"),
            G("Transform", "edit.transform."),
            C("edit.puppetWarp"),
            C("edit.perspectiveWarp"),
            C("edit.warpCage"),
            Sep,
            G("Presets", "presets."),
            G("Actions", "actions."),
            C("edit.colorPicker"),
        ],
    ),
    (
        "Image",
        &[
            G("Mode", "image.mode."),
            Sep,
            G("Adjustments", "image.adjustments."),
            Sep,
            C("image.autoTone"),
            C("image.adjustments.autoContrast"),
            C("image.adjustments.autoColor"),
            Sep,
            C("image.imageSize"),
            C("image.canvasSize"),
            G("Image Rotation", "image.imageRotation."),
            C("image.crop"),
            C("image.trim"),
            C("image.revealAll"),
            Sep,
            G("AI", "image.ai."),
            G("Variables", "image.variables."),
        ],
    ),
    (
        "Layer",
        &[
            G("New", "layer.new."),
            C("layer.duplicateLayer"),
            G("Delete", "layer.delete."),
            Sep,
            G("Layer Style", "layer.layerStyle."),
            G("Smart Objects", "layer.smartObjects."),
            Sep,
            G("New Fill Layer", "layer.newFillLayer."),
            G("New Adjustment Layer", "layer.newAdjustmentLayer."),
            Sep,
            G("Layer Mask", "layer.layerMask."),
            G("Vector Mask", "layer.vectorMask."),
            Sep,
            G("Arrange", "layer.arrange."),
            G("Align", "layer.align."),
            G("Distribute", "layer.distribute."),
            Sep,
            C("layer.mergeDown"),
            C("layer.flattenImage"),
            C("layer.rasterizeLayer"),
        ],
    ),
    ("Type", &[C("type.new"), Sep]),
    (
        "Select",
        &[
            C("select.all"),
            C("select.deselect"),
            C("select.reselect"),
            C("select.inverse"),
            Sep,
            C("image.ai.autoSubject"),
            C("select.colorRange"),
            C("select.selectAndMask"),
            Sep,
            G("Modify", "select.modify."),
            C("select.grow"),
            C("select.similar"),
            C("select.transformSelection"),
            Sep,
            C("view.toggleQuickMask"),
            C("select.loadFromAlpha"),
            C("select.saveToAlpha"),
            Sep,
            G("Paths", "paths."),
        ],
    ),
    ("Filter", &[C("filter.filterGallery"), C("filter.cameraRaw"), C("filter.liquify"), Sep]),
    (
        "View",
        &[
            C("view.zoomIn"),
            C("view.zoomOut"),
            C("view.fitOnScreen"),
            C("view.actualPixels"),
            Sep,
            C("ui.rulers"),
            C("ui.grid"),
            C("ui.pixelGrid"),
            C("ui.selectionEdges"),
            Sep,
            C("view.toggleGuides"),
            C("view.toggleSnap"),
            Sep,
            C("view.toggleCompare"),
            C("ui.mirrorView"),
            C("ui.resetRotation"),
            Sep,
        ],
    ),
    ("Window", &[Panels, Sep, C("ui.taskBar"), C("ui.hidePanels"), G("Appearance", "ui.palette."), Sep, Documents]),
    ("Help", &[C("help.shortcuts"), C("ui.about")]),
];

/// Commands that a panel, a tool or a key offers in a better place, because they need a target or a value.
const HIDDEN: &[&str] = &[
    "layer.setBlendMode",
    "layer.setOpacity",
    "layer.toggleVisible",
    "layer.reorder",
    "channels.toggleVisibility",
    "channels.solo",
    "layer.smartObjects.toggleFilter",
    "layer.smartObjects.removeFilter",
    "layer.smartObjects.resetTransform",
    "image.variables.define",
    "select.rect",
    "select.ellipse",
    "select.magicWand",
    "timeline.addFrame",
    "timeline.dupFrame",
    "ui.timeline",
    "window.timeline",
    "window.studio3d",
    "view.toggleNavigator",
    "filter.shaderPluginRun",
    "image.ai.studio",
    // These three open the same windows as Curves, Gradient Map and Selective Color.
    "image.adjustments.curvesSpline",
    "image.adjustments.gradientMapDialog",
    "image.adjustments.selectiveColorDialog",
    "file.printQueue",
    "file.submitPrintJob",
    // These commands need the points of a stroke. The tools of the toolbar make them.
    "retouch.cloneStamp",
    "retouch.historyBrush",
    "retouch.patternStamp",
    "retouch.healingBrush",
    "retouch.spotHealing",
    "retouch.patch",
    "retouch.redEye",
    "retouch.paintBucket",
    "retouch.magicEraser",
    "retouch.backgroundEraser",
    "retouch.colorReplacement",
    "retouch.dodge",
    "retouch.burn",
    "retouch.sponge",
    "retouch.blur",
    "retouch.sharpen",
    "retouch.smudge",
    "retouch.mixerBrush",
    "retouch.artHistoryBrush",
    "retouch.gradient",
    "retouch.removeLine",
    "ai.refineObject",
    "ai.removeStroke",
];

enum Item {
    Cmd(&'static str),
    Sep,
    Sub(String, Vec<Item>),
    Recent,
    Panels,
    Documents,
}

/// "gaussianBlur" is "Gaussian Blur".
fn words(s: &str) -> String {
    let mut out = String::new();
    let mut last_lower = false;
    for (i, c) in s.chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else {
            if c.is_uppercase() && last_lower {
                out.push(' ');
            }
            out.push(c);
        }
        last_lower = c.is_lowercase() || c.is_ascii_digit();
    }
    if out.len() == 2 { out.to_uppercase() } else { out }
}

/// The name of a submenu for the first part of an id.
fn area_name(first: &str) -> String {
    match first {
        "ai" => "Local AI".into(),
        "neural" => "Neural Model".into(),
        "raw" => "Camera Raw".into(),
        "scene3d" | "studio3d" => "3D".into(),
        "psd" => "PSD Data".into(),
        "color" => "Color Management".into(),
        "note" => "Notes".into(),
        "comps" => "Layer Comps".into(),
        "paint" => "Brushes and Strokes".into(),
        "plugin" => "Plug-ins".into(),
        _ => words(first),
    }
}

/// The name of a submenu for an inner part of an id.
fn part_name(part: &str) -> String {
    match part {
        "deep" => "High Bit Depth".into(),
        // The commands `filter.plugin.*` belong to the program. The installed plug-ins have their own submenu.
        "plugin" => "Effects".into(),
        _ => words(part),
    }
}

/// Sorts ids into submenus by the parts of the id. `skip` is the number of parts that the menu itself uses.
fn group(ids: Vec<&'static str>, skip: usize) -> Vec<Item> {
    let mut direct = Vec::new();
    let mut subs: Vec<(String, Vec<&'static str>)> = Vec::new();
    for id in ids {
        let parts: Vec<&str> = id.split('.').collect();
        if parts.len() > skip + 1 {
            let name = parts[skip].to_string();
            match subs.iter_mut().find(|(n, _)| *n == name) {
                Some((_, v)) => v.push(id),
                None => subs.push((name, vec![id])),
            }
        } else {
            direct.push(Item::Cmd(id));
        }
    }
    let mut out: Vec<Item> = Vec::new();
    for (name, v) in subs {
        if v.len() == 1 {
            direct.push(Item::Cmd(v[0]));
        } else {
            out.push(Item::Sub(part_name(&name), group(v, skip + 1)));
        }
    }
    if !out.is_empty() && !direct.is_empty() {
        out.push(Item::Sep);
    }
    out.extend(direct);
    out
}

static LAYOUT: LazyLock<Vec<Vec<Item>>> = LazyLock::new(|| {
    let named: HashSet<&str> = MENUS.iter().flat_map(|(_, l)| l.iter()).filter_map(|f| if let C(id) = f { Some(*id) } else { None }).collect();
    let prefixes: Vec<&str> = MENUS.iter().flat_map(|(_, l)| l.iter()).filter_map(|f| if let G(_, p) = f { Some(*p) } else { None }).collect();
    let free = |id: &&'static str| !HIDDEN.contains(id);
    MENUS
        .iter()
        .map(|(menu, fixed)| {
            let mut items = Vec::new();
            for f in *fixed {
                match f {
                    C(id) if commands::exists(id) => items.push(Item::Cmd(id)),
                    C(_) => {}
                    Sep => items.push(Item::Sep),
                    G(name, prefix) => {
                        let ids: Vec<&'static str> =
                            commands::all().map(|c| c.id).filter(|id| id.starts_with(prefix) && !named.contains(id)).filter(free).collect();
                        let skip = prefix.trim_end_matches('.').split('.').count();
                        if !ids.is_empty() {
                            items.push(Item::Sub(name.to_string(), group(ids, skip)));
                        }
                    }
                    Recent => items.push(Item::Recent),
                    Panels => items.push(Item::Panels),
                    Documents => items.push(Item::Documents),
                }
            }
            let rest: Vec<&'static str> = commands::all()
                .filter(|c| c.menu == *menu && !named.contains(c.id) && !prefixes.iter().any(|p| c.id.starts_with(p)))
                .map(|c| c.id)
                .filter(free)
                .collect();
            // The commands of other areas get a submenu with the name of the area: "retouch.whiten" is in Retouch.
            let own = menu.to_lowercase();
            let mut areas: Vec<(&str, Vec<&'static str>)> = Vec::new();
            for id in rest {
                let first = id.split('.').next().unwrap_or_default();
                match areas.iter_mut().find(|(n, _)| *n == first) {
                    Some((_, v)) => v.push(id),
                    None => areas.push((first, vec![id])),
                }
            }
            areas.sort_by_key(|(name, _)| *name != own);
            for (name, ids) in areas {
                if name == own {
                    items.push(Item::Sep);
                    items.extend(group(ids, 1));
                    items.push(Item::Sep);
                } else if let [one] = ids[..] {
                    items.push(Item::Cmd(one));
                } else {
                    items.push(Item::Sub(area_name(name), group(ids, 1)));
                }
            }
            tidy(items)
        })
        .collect()
});

/// Removes separators at the ends and two separators in a row.
fn tidy(items: Vec<Item>) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for i in items {
        if matches!(i, Item::Sep) && out.last().is_none_or(|l| matches!(l, Item::Sep)) {
            continue;
        }
        out.push(i);
    }
    while matches!(out.last(), Some(Item::Sep)) {
        out.pop();
    }
    out
}

/// One line of an open menu.
struct Line<'a> {
    label: String,
    keys: String,
    checked: bool,
    enabled: bool,
    kind: Kind<'a>,
}

enum Kind<'a> {
    Sep,
    Cmd(&'static str),
    Sub(&'a [Item]),
    RecentFiles,
    File(std::path::PathBuf),
    Panel(Panel),
    Document(usize),
}

fn lines<'a>(s: &AppState, items: &'a [Item]) -> Vec<Line<'a>> {
    let line = |label: String, kind| Line { label, keys: String::new(), checked: false, enabled: true, kind };
    let mut out = Vec::new();
    for i in items {
        match i {
            Item::Sep => out.push(line(String::new(), Kind::Sep)),
            Item::Cmd(id) => out.push(Line {
                // The submenu Effects gives the same information as this prefix.
                label: commands::spec(id).map_or(*id, |c| c.label.trim_start_matches("Plugin: ")).to_string(),
                keys: keymap::shortcut(id).unwrap_or_default(),
                checked: commands::checked(s, id),
                enabled: commands::enabled(s, id),
                kind: Kind::Cmd(id),
            }),
            Item::Sub(name, list) => out.push(Line { enabled: !s.home || name == "Appearance", ..line(name.clone(), Kind::Sub(list)) }),
            Item::Recent => out.push(Line { enabled: !s.recent.is_empty(), ..line("Open Recent".into(), Kind::RecentFiles) }),
            Item::Panels => out.extend(Panel::ALL.iter().map(|p| Line {
                checked: if *p == Panel::Timeline { s.timeline_open } else { s.panel == Some(*p) },
                enabled: !s.home,
                ..line(p.name().to_string(), Kind::Panel(*p))
            })),
            Item::Documents if !s.home => out.extend(
                s.docs
                    .iter()
                    .enumerate()
                    .map(|(i, d)| Line { checked: i == s.active, ..line(measure::fit(&d.session.title, 200.0, 12.0, 450.0), Kind::Document(i)) }),
            ),
            Item::Documents => {}
        }
    }
    out
}

fn recent_lines(s: &AppState) -> Vec<Line<'static>> {
    let name = |p: &std::path::Path| measure::fit(&p.file_name().unwrap_or_default().to_string_lossy(), 260.0, 12.0, 450.0);
    s.recent.iter().map(|p| Line { label: name(p), keys: String::new(), checked: false, enabled: true, kind: Kind::File(p.clone()) }).collect()
}

/// Left edge and width of each menu name in the window.
fn titles() -> impl Iterator<Item = (usize, &'static str, f32, f32)> {
    let mut x = 12.0 + 20.0 + 12.0;
    MENUS.iter().enumerate().map(move |(i, (name, _))| {
        let w = (measure::ty(name) + 16.0).ceil();
        x += w;
        (i, *name, x - w, w)
    })
}

/// The names in the title bar.
pub fn bar(ui: &Ui) -> El {
    let t = ui.t;
    let open = ui.s.menu.open;
    titles().fold(row().key("menu-bar").role("menubar").items_center(), |out, (i, name, _, w)| {
        let on = open == Some(i);
        out.child(
            row()
                .key(format!("menu-{name}"))
                .role("menuitem")
                .w(w)
                .h(24.0)
                .center()
                .radius(size::R_FIELD)
                .fill(if on { t.press } else { Color::TRANSPARENT })
                .hover(t.press)
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.commit_typing();
                    st.controls.open_select = None;
                    st.menu = if on { MenuState::default() } else { MenuState { open: Some(i), path: Vec::new() } };
                })
                .on_pointer_move_local(move |st: &mut AppState, _: PointerEvent, _| {
                    // When a menu is open, the pointer selects the menu.
                    if st.menu.open.is_some_and(|o| o != i) {
                        st.menu = MenuState { open: Some(i), path: Vec::new() };
                    }
                })
                .child(text(name).font(TY).color(if on { t.text } else { t.text2 })),
        )
    })
}

const ROW: f32 = size::MENU_ROW_H;
const SEP: f32 = 9.0;

pub fn view(ui: &Ui) -> Option<El> {
    let s = ui.s;
    let menu = s.menu.open?;
    let (_, _, x, _) = titles().nth(menu)?;
    let mut out = motion::layer(el().key("menu-layer"))
        .absolute(0.0, size::TITLE_H)
        .size(ui.win[0], ui.win[1] - size::TITLE_H)
        .hit()
        .on_press(|st: &mut AppState| st.menu.close());
    let mut list = lines(s, &LAYOUT[menu]);
    let mut at = [x, 0.0];
    for level in 0.. {
        let open = s.menu.path.get(level).copied();
        let (w, h) = extent(&list, ui.win[1] - size::TITLE_H - 12.0);
        // A submenu goes to the left side if there is no space at the right side.
        let pos = [
            if at[0] + w > ui.win[0] - 8.0 { (ui.win[0] - 8.0 - w).max(8.0) } else { at[0] },
            at[1].min(ui.win[1] - size::TITLE_H - h - 8.0).max(0.0),
        ];
        out = out.child(popover(ui, &list, level, open, pos, [w, h]));
        let Some(i) = open else { break };
        let y: f32 = list[..i.min(list.len())].iter().map(height).sum();
        at = [pos[0] + w - 6.0, pos[1] + y];
        list = match list.get(i).map(|l| &l.kind) {
            Some(Kind::Sub(items)) => lines(s, items),
            Some(Kind::RecentFiles) => recent_lines(s),
            _ => break,
        };
    }
    Some(out)
}

fn height(l: &Line) -> f32 {
    if matches!(l.kind, Kind::Sep) { SEP } else { ROW }
}

fn extent(list: &[Line], max_h: f32) -> (f32, f32) {
    let label = list.iter().map(|l| measure::ty(&l.label)).fold(100.0, f32::max);
    let keys = list.iter().map(|l| measure::ty(&l.keys)).fold(0.0, f32::max);
    let w = 5.0 + 8.0 + 22.0 + label + 28.0 + keys + 8.0 + 14.0 + 5.0;
    ((w.ceil()).max(200.0), (list.iter().map(height).sum::<f32>() + 10.0).min(max_h))
}

fn popover(ui: &Ui, list: &[Line], level: usize, open: Option<usize>, at: [f32; 2], dim: [f32; 2]) -> El {
    let t = ui.t;
    let w = dim[0] - 10.0;
    let mut out = col().w(w);
    for (i, l) in list.iter().enumerate() {
        if matches!(l.kind, Kind::Sep) {
            out = out.child(el().w(w).h(SEP).child(el().absolute(8.0, 4.0).size(w - 16.0, 1.0).fill(t.line)));
            continue;
        }
        let on = open == Some(i);
        let color = |c: Color| if l.enabled { c } else { crate::ui::kit::alpha(c, 0.45) };
        let is_sub = matches!(l.kind, Kind::Sub(_) | Kind::RecentFiles) && l.enabled;
        let mut r = row()
            .key(format!("mi-{level}-{i}"))
            .role("menuitem")
            .w(w)
            .h(ROW)
            .px(8.0)
            .gap(8.0)
            .radius(size::R_FIELD)
            .items_center()
            .fill(if on { t.press } else { Color::TRANSPARENT })
            .hit()
            .on_pointer_move_local(move |st: &mut AppState, _: PointerEvent, _| {
                if st.menu.path.get(level).copied() != is_sub.then_some(i) {
                    st.menu.path.truncate(level);
                    if is_sub {
                        st.menu.path.push(i);
                    }
                }
            });
        if l.enabled {
            r = r.hover(t.press);
        }
        r = match &l.kind {
            // A press on a line without an effect keeps the menu open.
            _ if !l.enabled => r.on_press(|_: &mut AppState| {}),
            Kind::Cmd(id) => {
                let id = *id;
                r.key(format!("cmd-{id}")).on_press(move |st: &mut AppState, tx: &mut Tx| {
                    st.menu.close();
                    st.cmd_tx(id, tx);
                })
            }
            Kind::File(p) => {
                let p = p.clone();
                r.on_press(move |st: &mut AppState| {
                    st.menu.close();
                    st.open_file(&p);
                })
            }
            Kind::Panel(p) => {
                let p = *p;
                r.on_press(move |st: &mut AppState| {
                    st.menu.close();
                    st.toggle_panel(p);
                })
            }
            Kind::Document(d) => {
                let d = *d;
                r.on_press(move |st: &mut AppState| {
                    st.menu.close();
                    st.activate(d);
                })
            }
            Kind::Sub(_) | Kind::RecentFiles | Kind::Sep => r.on_press(move |st: &mut AppState| {
                st.menu.path.truncate(level);
                st.menu.path.push(i);
            }),
        };
        let mark = if l.checked { ui.icon(&icons::CHECK, 14.0, color(t.text)) } else { el().size(14.0, 14.0) };
        r = r.child(mark).child(text(l.label.clone()).font(TY).color(color(t.text))).child(ui.spacer());
        if !l.keys.is_empty() {
            r = r.child(text(l.keys.clone()).font(TY_SMALL).color(color(t.text3)));
        }
        if is_sub || matches!(l.kind, Kind::Sub(_) | Kind::RecentFiles) {
            r = r.child(ui.icon(&icons::CHEVRON_RIGHT, 14.0, color(t.text3)));
        }
        out = out.child(r);
    }
    ui.card(&format!("menu-{level}"), at, dim, 5.0, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(items: &[Item], out: &mut Vec<&'static str>) {
        for i in items {
            match i {
                Item::Cmd(id) => out.push(id),
                Item::Sub(_, list) => collect(list, out),
                _ => {}
            }
        }
    }

    #[test]
    fn a_menu_or_a_panel_offers_each_command() {
        let mut seen = Vec::new();
        LAYOUT.iter().for_each(|m| collect(m, &mut seen));
        let unique: HashSet<_> = seen.iter().collect();
        assert_eq!(unique.len(), seen.len(), "a command is in the menus two times");
        let missing: Vec<_> = commands::all().map(|c| c.id).filter(|id| !seen.contains(id) && !HIDDEN.contains(id)).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }

    #[test]
    fn the_submenus_of_a_menu_have_different_names() {
        fn check(items: &[Item]) {
            let names: Vec<&String> = items.iter().filter_map(|i| if let Item::Sub(n, _) = i { Some(n) } else { None }).collect();
            assert_eq!(names.iter().collect::<HashSet<_>>().len(), names.len(), "{names:?}");
            items.iter().for_each(|i| {
                if let Item::Sub(_, list) = i {
                    check(list)
                }
            });
        }
        LAYOUT.iter().for_each(|m| check(m));
    }

    #[test]
    fn submenu_names_have_separate_words() {
        assert_eq!(words("newAdjustmentLayer"), "New Adjustment Layer");
        assert_eq!(words("blur"), "Blur");
        assert_eq!(words("ai"), "AI");
    }
}
