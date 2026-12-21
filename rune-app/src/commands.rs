//! Commands: the commands of the engine, and the commands that change only the interface.
//!
//! Menus, keys, buttons and the command search all call [`run`]. It decides if a command opens a dialog, changes the
//! view, or goes to the engine.

use std::collections::HashMap;
use std::sync::LazyLock;

use rattlecraft_engine::session::{CommandSpec, command_catalog};
use rattlecraft_engine::studio5;
use rune::Icon;
use serde_json::{Value, json};

use crate::app::AppState;
use crate::dialogs;
use crate::geometry::Fit;
use crate::panels::{Lower, Panel};
use crate::transfer;
use crate::ui::icons;
use crate::ui::tokens::Palette;

// Commands that the tools call. An area of the engine can replace a base command with a better one.
pub const OBJECT_SELECT: &str = "ai.selectObject";
pub const SELECT_SUBJECT: &str = "image.ai.autoSubject";
pub const ARTBOARD_NEW: &str = "layer.artboard.new";
pub const NOTE_NEW: &str = "note.add";

/// Key, icon, name and command of the align buttons.
pub const ALIGN: [(&str, &Icon, &str, &str); 6] = [
    ("al-left", &icons::ALIGN_LEFT, "Align left edges", "layer.align.leftEdges"),
    ("al-center", &icons::ALIGN_CENTER_H, "Align horizontal centers", "layer.align.horizontalCenters"),
    ("al-right", &icons::ALIGN_RIGHT, "Align right edges", "layer.align.rightEdges"),
    ("al-top", &icons::ALIGN_TOP, "Align top edges", "layer.align.topEdges"),
    ("al-middle", &icons::ALIGN_MIDDLE_V, "Align vertical centers", "layer.align.verticalCenters"),
    ("al-bottom", &icons::ALIGN_BOTTOM, "Align bottom edges", "layer.align.bottomEdges"),
];

/// A command that changes only the interface.
pub struct UiCommand {
    pub spec: CommandSpec,
    run: fn(&mut AppState),
    /// The state of a command that switches something on and off.
    checked: Option<fn(&AppState) -> bool>,
}

const fn ui(
    id: &'static str,
    label: &'static str,
    menu: &'static str,
    shortcut: Option<&'static str>,
    description: &'static str,
    run: fn(&mut AppState),
) -> UiCommand {
    UiCommand { spec: CommandSpec { id, label, menu, shortcut, description }, run, checked: None }
}

const fn switch(
    id: &'static str,
    label: &'static str,
    menu: &'static str,
    shortcut: Option<&'static str>,
    description: &'static str,
    run: fn(&mut AppState),
    checked: fn(&AppState) -> bool,
) -> UiCommand {
    UiCommand { spec: CommandSpec { id, label, menu, shortcut, description }, run, checked: Some(checked) }
}

macro_rules! palette_command {
    ($id:literal, $label:literal, $p:ident) => {
        switch(
            $id,
            $label,
            "Window",
            None,
            "Change the brightness of the interface",
            |st| {
                st.palette = Palette::$p;
                crate::prefs::save(st);
            },
            |st| st.palette == Palette::$p,
        )
    };
}

pub static UI_COMMANDS: &[UiCommand] = &[
    ui("ui.saveAs", "Save As…", "File", Some("Cmd+Shift+S"), "Save the document with a new name", dialogs::path::save_as),
    ui("ui.closeTab", "Close", "File", Some("Cmd+W"), "Close the active document", dialogs::close::ask),
    ui("ui.quit", "Quit RattleCraft", "File", Some("Cmd+Q"), "Ask about documents with changes, and end the application", |st| st.quitting = true),
    ui("ui.preferences", "Preferences…", "Edit", Some("Cmd+,"), "Change the settings of the application", dialogs::preferences::open),
    switch("ui.rulers", "Rulers", "View", Some("Cmd+R"), "Show rulers at the edges of the stage", |st| st.view.rulers ^= true, |st| st.view.rulers),
    switch("ui.grid", "Grid", "View", Some("Cmd+'"), "Show a grid on the picture", |st| st.view.grid ^= true, |st| st.view.grid),
    switch(
        "ui.pixelGrid",
        "Pixel Grid",
        "View",
        None,
        "Show lines between pixels from 800 % on",
        |st| st.view.pixel_grid ^= true,
        |st| st.view.pixel_grid,
    ),
    switch(
        "ui.selectionEdges",
        "Selection Edges",
        "View",
        Some("Cmd+H"),
        "Show the border of the selection",
        |st| st.view.selection_edges ^= true,
        |st| st.view.selection_edges,
    ),
    switch(
        "ui.taskBar",
        "Task Bar",
        "Window",
        None,
        "Show the bar with the next useful actions",
        |st| st.view.task_bar ^= true,
        |st| st.view.task_bar,
    ),
    switch("ui.hidePanels", "Hide Panels", "Window", Some("Tab"), "Show only the picture", |st| st.view.clean ^= true, |st| st.view.clean),
    switch(
        "ui.mirrorView",
        "Mirror View",
        "View",
        None,
        "Mirror the view. The document does not change",
        |st| st.change_view(|v, _, _| v.flip ^= true),
        |st| st.tab().view.flip,
    ),
    ui("ui.resetRotation", "Reset View Rotation", "View", None, "Turn the view back to 0°", |st| {
        st.change_view(|v, _, _| (v.angle, v.flip) = (0.0, false));
    }),
    switch("ui.timeline", "Timeline", "Window", None, "Show the timeline below the stage", |st| st.timeline_open ^= true, |st| st.timeline_open),
    palette_command!("ui.palette.dark", "Dark", Dark),
    palette_command!("ui.palette.medium", "Medium", Medium),
    palette_command!("ui.palette.gray", "Gray", Gray),
    palette_command!("ui.palette.light", "Light", Light),
    ui("ui.about", "About RattleCraft", "Help", None, "Version, licenses and proofs", dialogs::about::open),
];

struct Entry {
    spec: &'static CommandSpec,
    ui: Option<&'static UiCommand>,
}

static INDEX: LazyLock<HashMap<&'static str, Entry>> = LazyLock::new(|| {
    let mut m: HashMap<_, _> = command_catalog().iter().map(|c| (c.id, Entry { spec: c, ui: None })).collect();
    m.extend(UI_COMMANDS.iter().map(|c| (c.spec.id, Entry { spec: &c.spec, ui: Some(c) })));
    m
});

pub fn exists(id: &str) -> bool {
    INDEX.contains_key(id)
}

pub fn spec(id: &str) -> Option<&'static CommandSpec> {
    INDEX.get(id).map(|e| e.spec)
}

/// All commands: the engine first, then the interface.
pub fn all() -> impl Iterator<Item = &'static CommandSpec> {
    command_catalog().iter().chain(UI_COMMANDS.iter().map(|c| &c.spec))
}

/// True if a command that switches something is on.
pub fn checked(st: &AppState, id: &str) -> bool {
    match id {
        "view.toggleGuides" => st.view.guides,
        "view.toggleSnap" => st.view.snap,
        "view.toggleCompare" => st.view.compare.is_some(),
        "view.toggleNavigator" => st.panel == Some(Panel::Info),
        "view.toggleQuickMask" => st.quick_mask,
        "window.timeline" => st.timeline_open,
        _ => INDEX.get(id).and_then(|e| e.ui).and_then(|u| u.checked).is_some_and(|c| c(st)),
    }
}

/// False if a command cannot have an effect now. Menus show it dimmed.
pub fn enabled(st: &AppState, id: &str) -> bool {
    if st.home {
        return matches!(
            id,
            "file.new" | "file.open" | "file.openRaw" | "edit.search" | "help.shortcuts" | "ui.preferences" | "ui.about" | "ui.quit"
        ) || id.starts_with("ui.palette");
    }
    let s = st.session();
    let selection = s.doc.has_selection;
    let layer = st.active_layer();
    match id {
        "edit.undo" => s.can_undo(),
        "edit.redo" => s.can_redo(),
        "edit.toggleLastState" => s.can_undo() || s.can_redo(),
        "select.deselect" | "select.grow" | "select.similar" | "select.selectAndMask" | "select.saveToAlpha" | "layer.layerMask.hideSelection" => {
            selection
        }
        "edit.contentAwareFill" => selection,
        "edit.paste" => st.system_clipboard || s.clipboard.is_some(),
        "layer.mergeDown" | "layer.arrange.sendBackward" | "layer.arrange.sendToBack" => s.active_layer_idx() > 0,
        "layer.arrange.bringForward" | "layer.arrange.bringToFront" => s.active_layer_idx() + 1 < s.doc.layers.len(),
        "layer.layerMask.delete" | "layer.layerMask.invert" => layer.is_some_and(|l| l.has_mask),
        "layer.layerStyle.paste" => s.copied_style.is_some(),
        "paths.delete"
        | "paths.toggleClosed"
        | "paths.stroke"
        | "paths.fill"
        | "paths.makeSelection"
        | "layer.vectorMask.fromPath"
        | "type.onPath" => !s.paths.is_empty(),
        "file.revert" => s.path.is_some(),
        "layer.smartObjects.commitContents" | "layer.smartObjects.cancelContents" => s.v5.smart.edit.is_some(),
        _ if id.starts_with("select.modify") => selection,
        _ => true,
    }
}

/// Runs a command. Empty parameters mean that the person did not give any values yet.
pub fn run(st: &mut AppState, id: &str, params: Value) -> bool {
    let ask = params.as_object().is_none_or(|o| o.is_empty());
    if let Some(u) = INDEX.get(id).and_then(|e| e.ui) {
        (u.run)(st);
        return true;
    }
    if ask && run_view(st, id) {
        return true;
    }
    if ask && dialogs::open_for(st, id) {
        return true;
    }
    if ask && st.system_clipboard && transfer::is_paste(id) {
        // Another program can hold a newer picture. `AppState::flush` reads it and then runs the command.
        st.clipboard_request = Some(transfer::Request::Read(id.to_string()));
        return true;
    }
    execute(st, id, &params)
}

/// The parameter with a list of layers of a command. None: the command has no list.
fn layers_key(id: &str) -> Option<&'static str> {
    const LISTS: &[&str] = &[
        "layer.delete.layer",
        "layer.duplicateLayer",
        "layer.groupLayers",
        "layer.ungroupLayers",
        "layer.mergeDown",
        "layer.linkLayers",
        "layer.unlinkLayers",
        "layer.toggleVisible",
        "layer.hideOthers",
        "layer.setLocks",
        "layer.setColorLabel",
        "layer.clippingMask",
        "layer.layerStyle.paste",
        "layer.layerStyle.clearLayerStyle",
        "layer.layerStyle.applyPreset",
    ];
    if LISTS.contains(&id) || id.starts_with("layer.arrange.") {
        return Some("layers");
    }
    (id == "layer.align" || id.starts_with("layer.align.") || id.starts_with("layer.distribute")).then_some("ids")
}

/// Adds the chosen layers of the Layers panel to a command that names no layer.
fn with_chosen_layers(st: &AppState, id: &str, params: &Value) -> Value {
    let mut p = params.clone();
    if let (Some(key), Some(o)) = (layers_key(id), p.as_object_mut())
        && !["layer", "layers", "layerIds", "id", "ids"].iter().any(|k| o.contains_key(*k))
    {
        let ids = crate::panels::layers::selection(st);
        if ids.len() > 1 {
            o.insert(key.into(), json!(ids));
        }
    }
    p
}

/// Sends a command to the engine, and shows its window or its message.
pub fn execute(st: &mut AppState, id: &str, params: &Value) -> bool {
    let steps = st.session().past.len();
    let params = with_chosen_layers(st, id, params);
    let Some(result) = st.apply(id, &params) else { return false };
    st.settings.note_command(id);
    if st.system_clipboard && transfer::is_copy(id) {
        st.clipboard_request = Some(transfer::Request::Write);
    }
    if let Some(action) = result.get("ui_action").and_then(Value::as_str) {
        let action = action.to_string();
        if !dialogs::open_action(st, &action) {
            st.error(format!("{} has no window yet.", spec(id).map_or(id, |s| s.label.trim_end_matches('…'))));
        }
        return true;
    }
    if result.get("ok").and_then(Value::as_bool) == Some(false) {
        st.info(result.get("message").and_then(Value::as_str).unwrap_or("The command had nothing to change.").to_string());
    } else if let Some(path) = result.get("path").and_then(Value::as_str) {
        st.info(format!("Saved {path}"));
    }
    // A command that changes the canvas size shows the complete picture again.
    if st.session().past.len() != steps && matches!(id, "image.crop" | "image.trim") {
        st.tab_mut().view.fit = Fit::Open;
    }
    // These commands show another document.
    if matches!(id, "layer.smartObjects.editContents" | "layer.smartObjects.commitContents" | "layer.smartObjects.cancelContents") {
        st.tab_mut().view.fit = Fit::Open;
    }
    st.autosave_if_due();
    true
}

/// Commands of the engine catalog that belong to the interface.
fn run_view(st: &mut AppState, id: &str) -> bool {
    match id {
        "file.open" | "file.openRaw" => st.pick_file(|st, p| {
            st.open_file(p);
        }),
        // The contents of a smart object go back into their document.
        "file.save" if st.session().v5.smart.edit.is_some() => {
            // After an error, the contents stay open. The engine must not save them as a file.
            st.cmd("layer.smartObjects.commitContents");
        }
        "file.save" => dialogs::path::save(st),
        "edit.colorPicker" => dialogs::color_picker::open(st, dialogs::color_picker::Target::Foreground),
        "edit.clear" if !st.session().doc.has_selection && st.active_layer().is_some_and(|l| !l.has_pixels) => return st.cmd("layer.delete.layer"),
        "view.zoomIn" => st.zoom_step(true),
        "view.zoomOut" => st.zoom_step(false),
        "view.fitOnScreen" => st.change_view(|v, _, _| v.fit = Fit::Screen),
        "view.actualPixels" => st.change_view(|v, stage, _| v.zoom_at(1.0, [stage[0] * 0.5, stage[1] * 0.5], stage)),
        "view.toggleGuides" => st.view.guides ^= true,
        "view.toggleSnap" => st.view.snap ^= true,
        "view.toggleCompare" => st.view.compare = if st.view.compare.is_some() { None } else { Some(0.5) },
        "view.toggleNavigator" => st.toggle_panel(Panel::Info),
        "view.toggleQuickMask" => st.toggle_quick_mask(),
        "window.timeline" => st.timeline_open ^= true,
        "window.studio3d" => st.show_panel(Panel::Scene),
        "image.ai.studio" => st.show_panel(Panel::Ai),
        "filter.shaderPluginLab" => st.show_panel(Panel::Plugins),
        _ => return false,
    }
    true
}

impl AppState {
    pub fn show_panel(&mut self, p: Panel) {
        if p == Panel::Timeline {
            self.timeline_open = true;
        } else {
            self.panel = Some(p);
        }
    }

    /// A button of the rail: shows a panel, or hides it if it is visible.
    pub fn toggle_panel(&mut self, p: Panel) {
        self.commit_typing();
        self.controls.open_select = None;
        if p == Panel::Timeline {
            self.timeline_open ^= true;
        } else {
            self.panel = (self.panel != Some(p)).then_some(p);
        }
    }

    pub fn show_lower(&mut self, l: Lower) {
        self.commit_typing();
        self.controls.open_select = None;
        self.lower = l;
    }

    /// In quick mask mode the brush paints the selection. A red layer shows what is not selected.
    pub fn toggle_quick_mask(&mut self) {
        self.quick_mask ^= true;
        if self.quick_mask && !self.session().doc.has_selection {
            self.apply("select.all", &json!({}));
        }
        self.touch();
    }
}

/// The parameters that a command describes.
pub fn params(id: &str) -> &'static [studio5::params::ParamSpec] {
    studio5::params(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_ids_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for c in all() {
            assert!(seen.insert(c.id), "{} is defined two times", c.id);
        }
    }

    #[test]
    fn view_commands_do_not_reach_the_engine() {
        let mut s = AppState::new(true);
        let steps = s.session().past.len();
        for id in ["view.toggleGuides", "view.toggleSnap", "ui.rulers", "view.zoomIn", "view.fitOnScreen"] {
            assert!(s.cmd(id), "{id}");
        }
        assert_eq!(s.session().past.len(), steps);
        assert!(!s.view.guides && !s.view.snap && s.view.rulers);
        assert!(checked(&s, "ui.rulers") && !checked(&s, "view.toggleGuides"));
        assert_eq!(s.doc_view().fit, Fit::Screen);
    }

    #[test]
    fn a_command_without_effect_is_dimmed() {
        let mut s = AppState::new(true);
        assert!(!enabled(&s, "select.deselect"));
        s.cmd("select.all");
        assert!(enabled(&s, "select.deselect"));
        s.home = true;
        assert!(!enabled(&s, "select.all") && enabled(&s, "file.open"));
    }
}
