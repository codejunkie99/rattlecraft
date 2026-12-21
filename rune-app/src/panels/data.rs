//! The Variables panel: variables of layers, and data sets that give each variable a value.
//!
//! The engine area `automate` has the variables and the data sets (`image.variables.*`). The panel remembers only which
//! data set is selected and which columns of the table are visible.

use std::sync::Arc;

use rattlecraft_engine::color_modes::DataSet;
use rattlecraft_engine::doc::LayerKind;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::automate::variables::{VarKind, Variable};
use rune::{Color, El, Tx, col, el, row};
use serde_json::{Value, json};

use super::W;
use super::actions::change;
use crate::app::AppState;
use crate::dialogs::batch::WriteFiles;
use crate::ui::tokens::*;
use crate::ui::{Button, Look, Ui, icons, measure};

/// The table shows the names of the sets and this number of variables.
const COLUMNS: usize = 2;
const NAME_W: f32 = 91.0;
const CELL_W: f32 = 86.0;
/// A longer list shows only its first sets, because each line is an element of the window.
const MAX_ROWS: usize = 200;
const NEW: &str = "data-new";

#[derive(Default)]
pub struct State {
    selected: usize,
    /// The first variable in the table.
    first_column: usize,
    /// What the engine reported about the last import. The person can close it.
    notes: Vec<String>,
}

/// What a variable changes. The engine type has more details for pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Visibility,
    Text,
    Picture,
}

impl Kind {
    fn of(v: &Variable) -> Self {
        if v.kind == VarKind::Visibility {
            Self::Visibility
        } else if v.kind == VarKind::Text {
            Self::Text
        } else {
            Self::Picture
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Visibility => "visibility",
            Self::Text => "text",
            Self::Picture => "pixels",
        }
    }

    fn icon(self) -> &'static rune::Icon {
        match self {
            Self::Visibility => &icons::EYE,
            Self::Text => &icons::TYPE,
            Self::Picture => &icons::IMAGE,
        }
    }
}

// ---- Data ----

/// The lists of the engine. The engine takes over the simple lists of the session at the first command of the area. Before
/// that, the simple lists are the source.
fn variables(s: &StudioSession) -> Vec<Variable> {
    let own = &s.v5.automate.variables;
    if !own.is_empty() {
        return own.to_vec();
    }
    let kind = |visibility| if visibility { VarKind::Visibility } else { VarKind::Text };
    s.variables.iter().map(|v| Variable { name: v.var_name.clone(), layer: v.layer_id, kind: kind(v.is_visibility) }).collect()
}

fn data_sets(s: &StudioSession) -> Arc<Vec<DataSet>> {
    let own = &s.v5.automate.data_sets;
    if own.is_empty() { Arc::new(s.data_sets.clone()) } else { own.clone() }
}

fn selected(s: &AppState, count: usize) -> usize {
    s.panels.data.selected.min(count.saturating_sub(1))
}

fn is_true(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "show" | "visible" | "on")
}

/// The kinds that the active layer can have.
fn kinds_of_layer(s: &AppState) -> Vec<Kind> {
    let Some(l) = s.active_layer() else { return Vec::new() };
    let mut out = vec![Kind::Visibility];
    if s.session().type_specs.contains_key(&l.id) {
        out.push(Kind::Text);
    } else if matches!(l.kind, LayerKind::Raster) {
        out.push(Kind::Picture);
    }
    out
}

// ---- Commands ----

/// Starts the text field for the name of a new variable of the active layer.
fn add_variable(st: &mut AppState, kind: Kind) {
    let session = st.session();
    let name = session.layer_name(session.active_layer_idx()).trim().to_lowercase().replace(' ', "_");
    st.begin_typing(NEW, &name, move |st, name| {
        // An older version of the command reads only `visibility`.
        let params = json!({"name": name, "kind": kind.id(), "visibility": kind == Kind::Visibility});
        change(st, "image.variables.define", params);
    });
}

fn remove_variable(st: &mut AppState, v: &Variable) {
    change(st, "image.variables.remove", json!({"name": v.name, "layer": v.layer}));
}

fn set_value(st: &mut AppState, set: usize, variable: &str, value: &str) {
    change(st, "image.variables.setValue", json!({"index": set, "variable": variable, "value": value}));
}

/// Makes a data set with the values that the document has now.
fn add_set(st: &mut AppState) {
    let n = data_sets(st.session()).len();
    if change(st, "image.variables.addDataSet", json!({"name": format!("Set {}", n + 1), "values": {}})).is_some() {
        st.panels.data.selected = n;
        rename_set(st);
    }
}

fn rename_set(st: &mut AppState) {
    let sets = data_sets(st.session());
    let i = selected(st, sets.len());
    let Some(old) = sets.get(i).map(|d| d.name.clone()) else { return };
    st.begin_typing("data-set-name", &old.clone(), move |st, name| {
        let name = name.trim();
        if !name.is_empty() && name != old {
            change(st, "image.variables.renameDataSet", json!({"index": i, "newName": name}));
        }
    });
}

fn delete_set(st: &mut AppState) {
    let count = data_sets(st.session()).len();
    if count > 0 {
        let i = selected(st, count);
        change(st, "image.variables.deleteDataSet", json!({"index": i}));
        st.panels.data.selected = i.saturating_sub((i + 1 == count) as usize);
    }
}

/// Shows a data set in the document. The engine makes one undo step.
fn show(st: &mut AppState, id: &str, params: Value) {
    st.commit_typing();
    let Some(v) = st.apply(id, &params) else { return };
    st.panels.data.selected = st.session().v5.automate.active_data_set;
    st.panels.data.notes = texts(&v["warnings"]);
}

fn apply_selected(st: &mut AppState) {
    let i = selected(st, data_sets(st.session()).len());
    show(st, "image.variables.applyDataSet", json!({"index": i}));
}

fn texts(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
}

/// Reads a table, and then reports values that are missing or wrong, with their row and column.
fn import(st: &mut AppState, path: &std::path::Path) {
    st.panels.data.notes.clear();
    let Some(v) = change(st, "image.variables.importDataSets", json!({"path": path.display().to_string()})) else { return };
    st.panels.data.selected = 0;
    st.info(format!("Imported {} data sets.", v["imported"].as_u64().unwrap_or(0)));
    let mut notes = texts(&v["warnings"]);
    if let Some(check) = change(st, "image.variables.check", json!({})) {
        notes.extend(texts(&check["messages"]));
    }
    st.panels.data.notes = notes;
}

fn export_all(st: &mut AppState) {
    let sample = data_sets(st.session()).first().map(|d| d.name.clone()).unwrap_or_default();
    WriteFiles::open(st, "Export data sets", "image.variables.exportAll", "data-sets", sample);
}

fn save_table(st: &mut AppState) {
    let note = "The ending of the name selects the format: csv, tsv or json.";
    super::actions::ask_path(st, "Save data sets", "image.variables.exportDataSets", "data-sets.csv", note);
}

// ---- View ----

fn quiet_field(ui: &Ui, key: String, value: &str, empty: &str, w: f32) -> El {
    let t = ui.t;
    let (shown, color) = if value.is_empty() { (empty, t.text3) } else { (value, t.text) };
    row()
        .key(key)
        .role("textbox")
        .w(w)
        .h(size::FIELD_H)
        .px(8.0)
        .radius(size::R_FIELD)
        .items_center()
        .fill(t.control)
        .hover(t.control_hover)
        .hit()
        .child(ui.text(measure::fit(shown, w - 18.0, 12.0, 450.0), TY, color))
}

fn variable_rows(ui: &Ui, list: &[Variable]) -> El {
    let (s, t) = (ui.s, ui.t);
    let mut out = col().w(W);
    for (i, v) in list.iter().enumerate() {
        let layer = s.session().doc.find_layer_index(v.layer).map(|i| s.session().layer_name(i));
        let (note, color) = match &layer {
            Some(name) => (name.as_str(), t.text3),
            None => ("Layer is gone", t.danger),
        };
        let note = measure::fit(note, 92.0, 11.0, 450.0);
        let name_w = W - 30.0 - 28.0 - 8.0 - measure::small(&note).ceil();
        let gone = v.clone();
        out = out.child(
            row()
                .key(format!("data-var-{i}"))
                .role("listitem")
                .w(W)
                .h(32.0)
                .gap(8.0)
                .items_center()
                .child(ui.icon(Kind::of(v).icon(), 14.0, t.text2))
                .child(row().w(name_w).child(ui.label(measure::fit(&v.name, name_w, 12.0, 450.0))))
                .child(ui.text(note, TY_SMALL, color))
                .child(ui.icon_btn_sm(format!("data-var-{i}-remove"), &icons::CLOSE, "Remove variable", Look::Idle).on_press(move |st: &mut AppState| remove_variable(st, &gone))),
        );
    }
    out
}

/// "Add for “Headline”" with one button for each kind that the active layer can have.
fn add_row(ui: &Ui) -> El {
    let s = ui.s;
    if ui.is_typing(NEW) {
        return col().w(W).h(32.0).child(ui.input("data-new-name", &s.controls.typing_edit.0, "Name of the variable", W, |st| &mut st.controls.typing_edit.0));
    }
    let kinds = kinds_of_layer(s);
    if kinds.is_empty() {
        return row().w(W).h(32.0).items_center().child(ui.hint("Select a layer to add a variable."));
    }
    let name = s.session().layer_name(s.session().active_layer_idx());
    let mut out = row().w(W).h(32.0).gap(2.0).items_center().child(row().w(W - 78.0).child(ui.label2(measure::fit(&format!("Add for “{name}”"), W - 82.0, 12.0, 450.0))));
    for (kind, help) in [(Kind::Visibility, "Add a visibility variable"), (Kind::Text, "Add a text variable"), (Kind::Picture, "Add a picture variable")] {
        let on = kinds.contains(&kind);
        let b = ui.icon_btn_sm(format!("data-add-{}", kind.id()), kind.icon(), help, Look::enabled(on));
        out = out.child(if on { b.on_press(move |st: &mut AppState| add_variable(st, kind)) } else { b });
    }
    out
}

fn table(ui: &Ui, list: &[Variable], sets: &[DataSet]) -> El {
    let t = ui.t;
    let p = &ui.s.panels.data;
    let first = p.first_column.min(list.len().saturating_sub(1));
    let columns: Vec<&Variable> = list.iter().skip(first).take(COLUMNS).collect();
    let cell = |text: &str, w: f32, color: Color| row().w(w).h(28.0).px(6.0).items_center().child(ui.text(measure::fit(text, w - 12.0, 11.0, 450.0), TY_SMALL, color));
    let mut head = row().w(W).child(cell("Data set", NAME_W, t.text3));
    for v in &columns {
        head = head.child(cell(&v.name, CELL_W, t.text3));
    }
    let mut out = col().w(W).child(head).child(ui.hr());
    let now = selected(ui.s, sets.len());
    for (i, d) in sets.iter().take(MAX_ROWS).enumerate() {
        let on = i == now;
        let mut line = row()
            .key(format!("data-set-{i}"))
            .role("row")
            .w(W)
            .h(28.0)
            .radius(size::R_FIELD)
            .fill(if on { t.selection } else { Color::TRANSPARENT })
            .hover(if on { t.selection } else { t.hover })
            .hit()
            .on_press(move |st: &mut AppState| {
                st.commit_typing();
                st.panels.data.selected = i;
            })
            .child(cell(&d.name, NAME_W, t.text));
        for v in &columns {
            let value = d.values.get(&v.name).map_or("", String::as_str);
            let text = match Kind::of(v) {
                Kind::Visibility => if is_true(value) { "Shown" } else { "Hidden" },
                _ => value,
            };
            line = line.child(cell(text, CELL_W, t.text2));
        }
        out = out.child(line);
    }
    if sets.len() > MAX_ROWS {
        out = out.child(ui.hint(format!("{} more data sets", sets.len() - MAX_ROWS)));
    }
    if list.len() > COLUMNS {
        let last = list.len() - COLUMNS;
        let page = |key: &str, ic: &'static rune::Icon, name: &str, on: bool, to: usize| {
            let b = ui.icon_btn_sm(key, ic, name, Look::enabled(on));
            if on { b.on_press(move |st: &mut AppState| st.panels.data.first_column = to) } else { b }
        };
        out = out.child(
            row()
                .w(W)
                .h(28.0)
                .gap(2.0)
                .items_center()
                .child(ui.hint(format!("Variables {} to {} of {}", first + 1, (first + COLUMNS).min(list.len()), list.len())))
                .child(ui.spacer())
                .child(page("data-columns-back", &icons::CHEVRON_LEFT, "Show earlier variables", first > 0, first.saturating_sub(1)))
                .child(page("data-columns-next", &icons::CHEVRON_RIGHT, "Show later variables", first < last, first + 1)),
        );
    }
    out
}

/// The values of the selected data set, with a control for each variable.
fn values(ui: &Ui, list: &[Variable], set: usize, d: &DataSet) -> El {
    const VALUE_W: f32 = 156.0;
    let mut out = col().w(W);
    let mut done: Vec<&str> = Vec::new();
    for (i, v) in list.iter().enumerate() {
        // Two layers can share a variable. It has one value.
        if done.contains(&v.name.as_str()) {
            continue;
        }
        done.push(&v.name);
        let value = d.values.get(&v.name).cloned().unwrap_or_default();
        let key = format!("data-value-{i}");
        let name = v.name.clone();
        if Kind::of(v) == Kind::Visibility {
            out = out.child(ui.switch_row(key, &measure::fit(&v.name, W - 40.0, 12.0, 450.0), is_true(&value), move |st, on| set_value(st, set, &name, if on { "true" } else { "false" })));
            continue;
        }
        let picture = Kind::of(v) == Kind::Picture;
        let w = if picture { VALUE_W - 28.0 } else { VALUE_W };
        let field = if ui.is_typing(&key) {
            ui.input(&format!("{key}-text"), &ui.s.controls.typing_edit.0, "Value", w, |st| &mut st.controls.typing_edit.0)
        } else {
            let (typing, name, start) = (key.clone(), name.clone(), value.clone());
            quiet_field(ui, key.clone(), &value, if picture { "No picture" } else { "No text" }, w).on_press(move |st: &mut AppState| {
                let name = name.clone();
                st.begin_typing(&typing, &start, move |st, text| set_value(st, set, &name, text));
            })
        };
        let mut control = row().gap(4.0).items_center().child(field);
        if picture {
            control = control.child(ui.icon_btn_sm(format!("{key}-file"), &icons::FOLDER, "Select a picture file", Look::Idle).on_press(move |st: &mut AppState, tx: &mut Tx| {
                let name = name.clone();
                st.pick_file(move |st, path| set_value(st, set, &name, &path.display().to_string()));
                st.flush(tx);
            }));
        }
        out = out.child(ui.prop_row(&measure::fit(&v.name, W - VALUE_W - 12.0, 12.0, 450.0), control));
    }
    out
}

fn sets_section(ui: &Ui, list: &[Variable], sets: &[DataSet]) -> El {
    let some = !sets.is_empty();
    let button = |key: &str, ic: &'static rune::Icon, name: &str, on: bool, f: fn(&mut AppState)| {
        let b = ui.icon_btn_sm(key, ic, name, Look::enabled(on));
        if on { b.on_press(f) } else { b }
    };
    let head = row()
        .w(W)
        .h(32.0)
        .gap(2.0)
        .items_center()
        .child(ui.text("Data sets", TY_MED, ui.t.text))
        .child(ui.spacer())
        .child(button("data-previous", &icons::CHEVRON_LEFT, "Show the previous data set", some, |st| show(st, "image.variables.previousDataSet", json!({}))))
        .child(button("data-next", &icons::CHEVRON_RIGHT, "Show the next data set", some, |st| show(st, "image.variables.nextDataSet", json!({}))))
        .child(button("data-add-set", &icons::PLUS, "New data set from the document", !list.is_empty(), add_set));
    let import = ui.btn("data-import", "Import…", Button::Secondary).help("Read data sets from a CSV, TSV or JSON file").on_press(|st: &mut AppState, tx: &mut Tx| {
        st.pick_file(|st, path| import(st, &path));
        st.flush(tx);
    });
    let mut files = row().w(W).gap(8.0).child(import);
    if some {
        files = files
            .child(ui.btn("data-save", "Save…", Button::Secondary).help("Save the data sets as a table").on_press(save_table))
            .child(ui.btn("data-export", "Export all…", Button::Secondary).help("Write one picture for each data set").on_press(export_all));
    }
    let mut out = col().w(W).child(head);
    let notes = &ui.s.panels.data.notes;
    if !notes.is_empty() {
        let mut card = col().key("data-notes").role("status").w(W).padding(size::PAD).gap(6.0).radius(size::R_BUTTON).fill(ui.t.control);
        for n in notes.iter().take(4) {
            card = card.child(ui.paragraph(n, W - 2.0 * size::PAD));
        }
        if notes.len() > 4 {
            card = card.child(ui.hint(format!("{} more messages", notes.len() - 4)));
        }
        card = card.child(row().child(ui.btn("data-notes-close", "Close", Button::Quiet).on_press(|st: &mut AppState| st.panels.data.notes.clear())));
        out = out.child(card).child(ui.gap(8.0));
    }
    if !some {
        let help = if list.is_empty() { "Add a variable first. Then a data set can store its value." } else { "A data set has one value for each variable. Import a table, or make a set from the document." };
        return out.child(ui.paragraph(help, W)).child(ui.gap(8.0)).child(files);
    }
    out = out.child(table(ui, list, sets)).child(ui.gap(8.0));
    let now = selected(ui.s, sets.len());
    if let Some(d) = sets.get(now) {
        let name = if ui.is_typing("data-set-name") {
            ui.input("data-set-name-text", &ui.s.controls.typing_edit.0, "Name", W - 98.0, |st| &mut st.controls.typing_edit.0)
        } else {
            quiet_field(ui, "data-set-name".into(), &d.name, "No name", W - 98.0).on_press(rename_set)
        };
        let title = row()
            .w(W)
            .h(32.0)
            .gap(4.0)
            .items_center()
            .child(name)
            .child(ui.spacer())
            .child(ui.icon_btn_sm("data-delete-set", &icons::TRASH, "Delete data set", Look::Idle).on_press(delete_set))
            .child(ui.btn("data-apply", "Apply", Button::Secondary).help("Show this data set in the document").on_press(apply_selected));
        out = out.child(title).child(values(ui, list, now, d)).child(ui.gap(8.0));
    }
    out.child(files)
}

pub fn header(_ui: &Ui) -> Option<El> {
    None
}

pub fn view(ui: &Ui) -> El {
    let list = variables(ui.s.session());
    let sets = data_sets(ui.s.session());
    let mut out = col().w(W).child(ui.section("Variables"));
    if list.is_empty() {
        out = out.child(ui.paragraph("A variable connects a layer with a column of a table. Each row of the table makes one version of the document.", W));
    } else {
        out = out.child(variable_rows(ui, &list));
    }
    out.child(add_row(ui)).child(ui.gap(8.0)).child(ui.hr()).child(ui.gap(4.0)).child(sets_section(ui, &list, &sets)).child(el().w(1.0).h(4.0))
}

// ---- Scenes ----

pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![("variables", scene_two_sets), ("variables-notes", scene_notes), ("variables-empty", scene_empty)]
}

/// A text variable, a visibility variable and two data sets.
fn scene_two_sets(st: &mut AppState) {
    st.panel = Some(super::Panel::Data);
    let layer = st.session().doc.layers.first().map(|l| l.id);
    let s = st.session_mut();
    s.data_sets.truncate(2);
    if let Some(layer_id) = layer {
        s.variables.push(rattlecraft_engine::color_modes::TemplateVar { layer_id, var_name: "background".into(), is_visibility: true });
    }
    for (i, d) in s.data_sets.iter_mut().enumerate() {
        d.values.insert("background".into(), (i == 0).to_string());
    }
    // The engine takes over the two lists at the next command of its area.
    change(st, "actions.list", json!({"builtIn": false}));
}

fn scene_notes(st: &mut AppState) {
    scene_two_sets(st);
    st.panels.data.notes = vec![
        "No variable has the name of these columns: price".into(),
        "Row 3, column 2 (data set \"Night Edition\", variable \"background\"): \"maybe\" is not true or false".into(),
    ];
}

fn scene_empty(st: &mut AppState) {
    st.panel = Some(super::Panel::Data);
    let s = st.session_mut();
    s.variables.clear();
    s.data_sets.clear();
    change(st, "actions.list", json!({"builtIn": false}));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AppState {
        let mut st = AppState::new(true);
        scene_two_sets(&mut st);
        st
    }

    #[test]
    fn a_value_goes_to_the_selected_set_and_apply_makes_one_undo_step() {
        let mut st = state();
        st.panels.data.selected = 1;
        set_value(&mut st, 1, "background", "false");
        let layer = st.session().doc.layers[0].id;
        let steps = st.session().past.len();
        apply_selected(&mut st);
        let shown = |st: &AppState| st.session().doc.find_layer_index(layer).map(|i| st.session().doc.layers[i].flags.visible);
        assert_eq!(shown(&st), Some(false));
        assert_eq!(st.session().past.len(), steps + 1);
        st.session_mut().undo();
        assert_eq!(shown(&st), Some(true));
    }

    #[test]
    fn next_and_previous_follow_the_list() {
        let mut st = state();
        show(&mut st, "image.variables.applyDataSet", json!({"index": 0}));
        show(&mut st, "image.variables.nextDataSet", json!({}));
        assert_eq!(st.panels.data.selected, 1);
        show(&mut st, "image.variables.previousDataSet", json!({}));
        assert_eq!(st.panels.data.selected, 0);
    }

    #[test]
    fn sets_and_variables_can_be_added_and_removed() {
        let mut st = state();
        let count = data_sets(st.session()).len();
        add_set(&mut st);
        st.controls.typing_edit.0 = rune::TextEdit::new("Summer");
        st.commit_typing();
        assert_eq!(data_sets(st.session()).last().map(|d| d.name.clone()).as_deref(), Some("Summer"));
        delete_set(&mut st);
        assert_eq!(data_sets(st.session()).len(), count);

        st.select_layer(0);
        let before = variables(st.session()).len();
        add_variable(&mut st, Kind::Visibility);
        st.controls.typing_edit.0 = rune::TextEdit::new("sky");
        st.commit_typing();
        let list = variables(st.session());
        let new = list.iter().find(|v| v.name == "sky").expect("the new variable is in the list");
        assert_eq!(Kind::of(new), Kind::Visibility);
        // A layer has one visibility variable, so the new one replaces the old one.
        assert_eq!(list.len(), before);
        remove_variable(&mut st, &new.clone());
        assert!(variables(st.session()).iter().all(|v| v.name != "sky"));
    }

    #[test]
    fn a_document_without_data_has_no_active_buttons() {
        let mut st = AppState::new(true);
        scene_empty(&mut st);
        assert!(variables(st.session()).is_empty() && data_sets(st.session()).is_empty());
        rename_set(&mut st);
        delete_set(&mut st);
        assert!(st.controls.typing.is_none());
        assert_eq!(selected(&st, 0), 0);
    }

    #[test]
    fn only_words_for_yes_show_a_layer() {
        assert!(is_true(" Yes ") && is_true("1") && is_true("TRUE"));
        assert!(!is_true("") && !is_true("false") && !is_true("maybe"));
    }
}
