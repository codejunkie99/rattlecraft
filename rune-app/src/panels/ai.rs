//! The AI panel: image functions that run on this computer.
//!
//! The panel shows the commands of the engine areas `ai` and `neural`, and the base commands below `image.ai`. A function
//! that the engine does not have is not visible, and a new command of these areas is visible without a change here.
//!
//! The controls for parameters are in this file too ([`Control`], [`controls`]). The plug-ins and the shader editor use them.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::LazyLock;
use rune::time::Instant;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5;
use rattlecraft_engine::studio5::params::{ParamKind, ParamSpec, Unit, parse_color};
use rune::{El, Icon, Tx, col, el, row, text};
use serde_json::{Map, Value, json};

use super::W;
use crate::app::AppState;
use crate::commands;
use crate::dialogs::{self, color_picker};
use crate::geometry::Fit;
use crate::tools::Tool;
use crate::ui::tokens::*;
use crate::ui::{Button, Edit, Look, Num, Ui, icons, measure};

/// The values that a person set, by the key of the parameter. A missing key means the default value.
pub type Values = Map<String, Value>;

#[derive(Default)]
pub struct State {
    /// The function whose parameters are visible.
    pub open: Option<&'static str>,
    pub values: HashMap<&'static str, Values>,
    /// The function that ran last, and what it did.
    pub last: Option<(&'static str, String)>,
    /// The neural models, and the revision for which they are correct.
    models: RefCell<Option<(u64, Vec<Value>)>>,
}

// ---- Functions ----

const GROUPS: [&str; 4] = ["Select", "Remove and extend", "Improve", "More"];

struct Function {
    id: &'static str,
    group: usize,
    icon: &'static Icon,
    name: String,
    /// One line for the closed row.
    help: String,
    /// The complete text of the engine for the open row.
    about: &'static str,
}

/// This function starts the tool Quick Selection.
const QUICK_SELECT: &str = "select.quickSelect";

/// This function starts the object tool, which then corrects the object with strokes.
const CORRECT: &str = "ai.refineObject";
/// This function starts the spot healing brush as the remove tool.
const REMOVE: &str = "ai.removeStroke";

/// These functions select a tool. The person then drags or paints on the picture.
fn starts_tool(id: &str) -> bool {
    matches!(id, commands::OBJECT_SELECT | QUICK_SELECT | CORRECT | REMOVE)
}

/// These functions open a window with their own controls.
fn opens_window(id: &str) -> bool {
    matches!(id, "select.selectAndMask" | "ai.colorize")
}

/// Functions that work only with a model of this task. The program has its own model only for a larger size. The person loads
/// the other models from files.
const NEEDS_MODEL: &[(&str, &str)] =
    &[("neural.denoise", "denoise"), ("neural.jpegCleanup", "jpegCleanup"), ("neural.segment", "segmentation"), ("neural.superRes4x", "superResolution")];

/// The task of the model that a function needs and that is not loaded.
fn missing_model(s: &AppState, id: &str) -> Option<&'static str> {
    let task = NEEDS_MODEL.iter().find(|n| n.0 == id)?.1;
    (!model_list(s).iter().any(|m| m["task"] == task)).then_some(task)
}

/// Opens the file dialog for a model.
fn load_model(st: &mut AppState, tx: &mut Tx) {
    st.pick_file(|st, path| {
        if st.apply("neural.loadModel", &json!({"path": path.display().to_string()})).is_some() {
            st.info("Loaded the model. Functions that can use it find it automatically.");
        }
    });
    st.flush(tx);
}

/// Id, group, icon, name and help of the functions with a known id.
const KNOWN: &[(&str, usize, &Icon, &str, &str)] = &[
    (commands::SELECT_SUBJECT, 0, &icons::SUBJECT, "Select subject", "Finds the main object"),
    (commands::OBJECT_SELECT, 0, &icons::OBJECT_SELECT, "Object from box", "Drag a box around an object"),
    (QUICK_SELECT, 0, &icons::QUICK_SELECT, "Quick selection", "Paint on an object"),
    (CORRECT, 0, &icons::BRUSH, "Correct the object", "Paint to add or remove a part"),
    ("ai.selectSky", 0, &icons::IMAGE, "Select sky", "Uses position and color"),
    ("ai.similarRegions", 0, &icons::WAND, "Similar regions", "Finds the same colors again"),
    ("select.selectAndMask", 0, &icons::MASK, "Refine edge", "For hair and soft edges"),
    ("ai.refineHair", 0, &icons::MASK, "Refine hair", "Finds soft edges automatically"),
    ("neural.segment", 0, &icons::AI, "Select with a model", "Needs a loaded model"),
    ("ai.removeBackground", 1, &icons::CUTOUT, "Remove background", "Hides it with a layer mask"),
    ("ai.removeObject", 1, &icons::HEAL_SPOT, "Remove object", "Fills the selected object"),
    (REMOVE, 1, &icons::HEAL_BRUSH, "Remove tool", "Paint over an object to remove it"),
    ("edit.contentAwareFill", 1, &icons::PATCH, "Content-aware fill", "Fills the selected area"),
    ("ai.fillTransparent", 1, &icons::BUCKET, "Fill transparent areas", "Continues the picture"),
    ("image.ai.generativeExpand", 1, &icons::CROP, "Expand canvas", "Continues the picture outside"),
    ("edit.contentAwareScale", 1, &icons::TRANSFORM, "Content-aware scale", "Keeps the areas with details"),
    ("image.ai.denoise", 2, &icons::BLUR, "Reduce noise", "Keeps edges and details"),
    ("neural.denoise", 2, &icons::BLUR, "Reduce noise with a model", "Uses a neural model"),
    ("ai.deblur", 2, &icons::SHARPEN, "Reduce blur", "For soft focus or motion"),
    ("ai.reduceJpegArtifacts", 2, &icons::GRID, "Reduce JPEG blocks", "Smooths blocks and ringing"),
    ("neural.jpegCleanup", 2, &icons::GRID, "Clean JPEG with a model", "Needs a loaded model"),
    ("image.ai.superRes2x", 2, &icons::ZOOM, "Double the size", "Keeps edges sharp"),
    ("neural.superRes4x", 2, &icons::ZOOM, "Four times the size", "Uses a neural model"),
    ("ai.autoTone", 2, &icons::CURVES, "Auto tone", "Opens shadows"),
    ("ai.lowLight", 2, &icons::BRIGHTNESS, "Brighten low light", "For dark pictures"),
    ("ai.dehaze", 2, &icons::CONTRAST, "Remove haze", "Makes distant areas clear"),
    ("ai.autoWhiteBalance", 2, &icons::BALANCE, "Auto white balance", "Removes a color cast"),
    ("ai.autoStraighten", 2, &icons::RULER, "Auto straighten", "Makes the horizon level"),
    ("ai.colorize", 3, &icons::MIXER_BRUSH, "Colorize", "Color hints for a gray picture"),
    ("ai.colorTransfer", 3, &icons::COLOR, "Match colors", "Uses the colors of an image file"),
    ("ai.autoCrop", 3, &icons::CROP, "Suggest crop", "Selects a good frame"),
    ("ai.palette", 3, &icons::SWATCHES, "Dominant colors", "Lists the main colors"),
];

/// Functions that work on the selection. The row of a function is not active without a selection.
const NEEDS_SELECTION: &[&str] = &[CORRECT, "ai.similarRegions", "ai.refineHair", "ai.removeObject"];

/// The parameters of base commands. The engine describes only the parameters of its new areas.
const BASE_PARAMS: &[(&str, &[ParamSpec])] = &[
    ("image.ai.generativeExpand", &[ParamSpec::int("pad_pct", "New border", Unit::Percent, 5, 50, 20)]),
    ("image.ai.denoise", &[ParamSpec::int("strength", "Strength", Unit::None, 5, 100, 36)]),
    (
        "edit.contentAwareFill",
        &[
            ParamSpec::choice("mode", "Method", &["diffusion", "exemplar", "colorAdapt"], 1),
            ParamSpec::int("margin", "Sample area", Unit::Pixels, 4, 200, 20),
        ],
    ),
];

/// Commands that need a model or a file. The list of models uses them.
const NOT_IN_LIST: &[&str] = &[
    "neural.runModel",
    "neural.loadModel",
    "neural.listModels",
    "neural.removeModel",
];

static FUNCTIONS: LazyLock<Vec<Function>> = LazyLock::new(|| {
    let mut ids: Vec<&'static str> = KNOWN.iter().map(|k| k.0).filter(|id| commands::exists(id)).collect();
    for area in studio5::AREAS.iter().filter(|a| matches!(a.name(), "ai" | "neural")) {
        for id in area.commands().iter().map(|c| c.id).chain(area.overrides().iter().copied()) {
            if !ids.contains(&id) && !NOT_IN_LIST.contains(&id) {
                ids.push(id);
            }
        }
    }
    let mut list: Vec<Function> = ids.into_iter().filter_map(describe).collect();
    list.sort_by_key(|f| f.group);
    list
});

fn describe(id: &'static str) -> Option<Function> {
    let spec = commands::spec(id)?;
    if let Some((_, group, icon, name, help)) = KNOWN.iter().find(|k| k.0 == id) {
        return Some(Function { id, group: *group, icon, name: name.to_string(), help: help.to_string(), about: spec.description });
    }
    let has = |words: &[&str]| words.iter().any(|w| id.to_ascii_lowercase().contains(w));
    let (group, icon): (usize, &'static Icon) = if has(&["background", "matt", "cutout"]) {
        (0, &icons::CUTOUT)
    } else if id.starts_with("select.") || has(&["subject", "object", "mask", "edge"]) && !has(&["remove", "fill"]) {
        (0, &icons::OBJECT_SELECT)
    } else if has(&["fill", "remove", "inpaint", "heal"]) {
        (1, &icons::HEAL_SPOT)
    } else if has(&["expand", "outpaint", "extend"]) {
        (1, &icons::CROP)
    } else if has(&["noise", "deblur", "jpeg", "artifact", "restore"]) {
        (2, &icons::BLUR)
    } else if has(&["superres", "upscale", "enlarge", "resolution"]) {
        (2, &icons::ZOOM)
    } else if has(&["colori"]) {
        (2, &icons::COLOR)
    } else if has(&["depth"]) {
        (3, &icons::LAYERS)
    } else if has(&["style"]) {
        (3, &icons::STYLES)
    } else {
        (3, &icons::AI)
    };
    let name = spec.label.trim_start_matches("AI:").trim_end_matches('…').trim();
    Some(Function { id, group, icon, name: sentence(name), help: spec.description.to_string(), about: spec.description })
}

/// Labels of menus use capital letters for each word. A panel uses sentence case.
fn sentence(label: &str) -> String {
    let plain = |w: &str| w.chars().skip(1).all(|c| c.is_lowercase());
    label.split(' ').enumerate().map(|(i, w)| if i > 0 && plain(w) { w.to_lowercase() } else { w.to_string() }).collect::<Vec<_>>().join(" ")
}

pub fn specs(id: &str) -> &'static [ParamSpec] {
    if studio5::area_of(id).is_some() {
        return commands::params(id);
    }
    BASE_PARAMS.iter().find(|p| p.0 == id).map_or(&[], |p| p.1)
}

/// The complete parameters of a function: the values of the person, and the default values for the others.
fn params_of(st: &AppState, id: &str) -> Value {
    let list: Vec<Control> = specs(id).iter().map(Control::from).collect();
    let empty = Values::new();
    all_values(&list, st.panels.ai.values.get(id).unwrap_or(&empty))
}

/// Runs a function and keeps a short report for its row.
fn run_function(st: &mut AppState, id: &'static str) {
    st.commit_typing();
    if id == commands::OBJECT_SELECT {
        st.set_tool(Tool::ObjectSelect);
        st.tools.smart_select.correct = false;
        st.info("Drag a box around the object.");
        return;
    }
    if id == QUICK_SELECT {
        st.set_tool(Tool::QuickSelect);
        st.info("Paint on the object. The selection grows to its edges.");
        return;
    }
    if id == CORRECT {
        st.set_tool(Tool::ObjectSelect);
        st.tools.smart_select.correct = true;
        st.info("Paint to add a part. Select Subtract in the options bar to remove a part.");
        return;
    }
    if id == REMOVE {
        st.set_tool(Tool::SpotHeal);
        st.tools.heal.remove = true;
        st.info("Paint over the object. It disappears after the release.");
        return;
    }
    if opens_window(id) {
        // Without parameters, the command opens its window.
        st.cmd(id);
        return;
    }
    let mut params = params_of(st, id);
    if id == "edit.contentAwareFill" && studio5::area_of(id).is_none() {
        params["apply"] = json!(true);
    }
    let (size, start) = (st.doc_size(), Instant::now());
    let Some(result) = st.apply(id, &params) else {
        st.panels.ai.last = None;
        return;
    };
    if let Some(action) = result.get("ui_action").and_then(Value::as_str) {
        dialogs::open_action(st, action);
        return;
    }
    let mut note = format!("Done in {:.1} s.", start.elapsed().as_secs_f32().max(0.1));
    let now = st.doc_size();
    if now != size {
        st.tab_mut().view.fit = Fit::Open;
        note += &format!(" The new size is {} × {} px.", now[0], now[1]);
    } else if let Some(message) = result.get("message").and_then(Value::as_str) {
        note = message.to_string();
    } else if let Some(colors) = result.get("colors").and_then(Value::as_array) {
        note = color_list(colors);
    }
    st.panels.ai.last = Some((id, note));
    st.autosave_if_due();
}

/// The main colors of the image as text, for example `dark blue #102040, 35 %`.
fn color_list(colors: &[Value]) -> String {
    let line = |c: &Value| {
        let share = c["share"].as_f64().unwrap_or(0.0) * 100.0;
        format!("{} {}, {share:.0} %", c["name"].as_str().unwrap_or_default(), c["hex"].as_str().unwrap_or_default())
    };
    colors.iter().map(line).collect::<Vec<_>>().join("; ")
}

// ---- View ----

pub fn header(_ui: &Ui) -> Option<El> {
    None
}

pub fn view(ui: &Ui) -> El {
    let t = ui.t;
    let mut list = col().w(W).pt(2.0).gap(2.0).child(
        row()
            .w(W)
            .h(28.0)
            .gap(6.0)
            .items_center()
            .child(ui.icon(&icons::LOCK, 14.0, t.text3))
            .child(ui.hint("Runs on this computer. No data leaves it.")),
    );
    for (g, name) in GROUPS.iter().enumerate() {
        let mut rows = FUNCTIONS.iter().filter(|f| f.group == g).peekable();
        if rows.peek().is_none() {
            continue;
        }
        list = list.child(ui.section(name));
        for f in rows {
            list = list.child(function_row(ui, f));
        }
    }
    list.child(models(ui))
}

/// The neural models of the engine: what they are for, how large they are, and what they cannot do.
fn models(ui: &Ui) -> El {
    let t = ui.t;
    if !commands::exists("neural.listModels") {
        return el();
    }
    let load = ui.icon_btn_sm("ai-model-load", &icons::PLUS, "Load a model file (.rcmodel)", Look::Idle).on_press(load_model);
    let mut out = col().w(W).gap(4.0).child(row().w(W).h(28.0).items_center().justify_between().child(ui.section("Models")).child(load));
    let list = model_list(ui.s);
    if list.is_empty() {
        return out.child(ui.paragraph("No model is loaded. The functions above use classical methods. Load a model file for better results with noise and enlargement.", W));
    }
    for m in &list {
        let word = |k: &str| m[k].as_str().unwrap_or_default();
        let size = match m["parameters"].as_u64().unwrap_or(0) {
            0 => "no weights".to_string(),
            n if n < 1000 => format!("{n} weights"),
            n if n < 1_000_000 => format!("{} thousand weights", (n + 500) / 1000),
            n => format!("{:.1} million weights", n as f64 / 1e6),
        };
        let mut lines = col().w(W - 16.0).gap(2.0);
        lines = lines.child(ui.text(measure::fit(word("name"), W - 48.0, 12.0, 450.0), TY, t.text));
        lines = lines.child(ui.hint(measure::fit(&format!("{}, {size}", words(word("task"))), W - 48.0, 11.0, 450.0)));
        if !word("description").is_empty() {
            lines = lines.child(ui.paragraph(word("description"), W - 16.0));
        }
        let mut card = row().w(W).child(lines);
        // A model of the program has another source than a file.
        if word("source") != "built-in" {
            let id = word("id").to_string();
            let remove = ui.icon_btn_sm(format!("ai-model-remove-{id}"), &icons::TRASH, "Remove the model from the memory", Look::Idle);
            card = card.child(el().absolute(W - 24.0, 0.0).child(remove.on_press(move |st: &mut AppState| drop(st.apply("neural.removeModel", &json!({"model": id}))))));
        }
        out = out.child(card).child(ui.gap(4.0));
    }
    out
}

/// The models as the engine describes them. The command changes nothing, so it runs in an empty session with the same models.
fn model_list(s: &AppState) -> Vec<Value> {
    let state = &s.panels.ai;
    let Ok(mut cache) = state.models.try_borrow_mut() else { return Vec::new() };
    if cache.as_ref().is_none_or(|c| c.0 != s.revision) {
        let mut m = StudioSession::new_blank("Models", 1, 1, Rgba8::white());
        m.v5.neural = s.session().v5.neural.clone();
        let list = m.dispatch("neural.listModels", &json!({})).ok().and_then(|v| v["models"].as_array().cloned()).unwrap_or_default();
        *cache = Some((s.revision, list));
    }
    cache.as_ref().map(|c| c.1.clone()).unwrap_or_default()
}

fn function_row(ui: &Ui, f: &'static Function) -> El {
    let (t, s) = (ui.t, &ui.s.panels.ai);
    let open = s.open == Some(f.id);
    let enabled = commands::enabled(ui.s, f.id) && !ui.s.home && (!NEEDS_SELECTION.contains(&f.id) || ui.s.session().doc.has_selection);
    let id = f.id;
    let missing = missing_model(ui.s, f.id).filter(|_| enabled);
    let action = if missing.is_some() {
        "Load model"
    } else if starts_tool(f.id) {
        "Use tool"
    } else if opens_window(f.id) {
        "Open"
    } else {
        "Run"
    };
    let button = ui.btn_look(format!("ai-run-{id}"), action, Button::Secondary, Look::enabled(enabled));
    let button = if missing.is_some() {
        button.on_press(load_model)
    } else if enabled {
        button.on_press(move |st: &mut AppState| run_function(st, id))
    } else {
        button
    };
    let text_w = W - 8.0 - 16.0 - 8.0 - 8.0 - Ui::btn_w(action) - 4.0;
    let head = row()
        .key(format!("ai-row-{id}"))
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
            let ai = &mut st.panels.ai;
            ai.open = (ai.open != Some(id)).then_some(id);
        })
        .child(ui.icon(f.icon, 16.0, if enabled { t.text2 } else { t.text3 }))
        .child(
            col()
                .w(text_w)
                .gap(1.0)
                .child(ui.text(measure::fit(&f.name, text_w, 12.0, 450.0), TY, if enabled { t.text } else { t.text2 }))
                .child(ui.hint(measure::fit(&f.help, text_w, 11.0, 450.0))),
        )
        .child(ui.spacer())
        .child(button);
    let mut out = col().w(W).child(head);
    if open {
        out = out.child(details(ui, f, enabled));
    } else if let Some((_, note)) = s.last.as_ref().filter(|(l, _)| *l == id) {
        out = out.child(el().w(W).px(28.0).child(ui.paragraph(note.as_str(), W - 36.0)));
    }
    out
}

/// What the function does, its method and its parameters.
fn details(ui: &Ui, f: &'static Function, enabled: bool) -> El {
    let s = &ui.s.panels.ai;
    let w = W - 36.0;
    let id = f.id;
    let mut out = col().w(w).gap(8.0).child(ui.paragraph(f.about, w));
    if !enabled {
        out = out.child(ui.paragraph("Make a selection first. The function works on the selected area.", w));
    }
    let missing = missing_model(ui.s, id);
    if let Some(task) = missing {
        let what = words(task).to_lowercase();
        out = out.child(ui.paragraph(format!("This function needs a model file (.rcmodel) for the task \"{what}\". The program has no such model. Press \"Load model\" to select a file."), w));
    }
    // A tool has its own options in the bar above the picture, and a window has its own controls.
    let list: Vec<Control> = if starts_tool(id) || opens_window(id) || missing.is_some() { Vec::new() } else { specs(id).iter().map(Control::from).collect() };
    if !list.is_empty() {
        let empty = Values::new();
        let values = s.values.get(id).unwrap_or(&empty);
        out = out.child(controls(ui, &format!("ai-{id}"), &list, values, w, move |st, key, v, _| {
            st.panels.ai.values.entry(id).or_default().insert(key.to_string(), v);
        }));
        if !values.is_empty() {
            out = out.child(row().child(ui.btn(format!("ai-reset-{id}"), "Reset values", Button::Quiet).on_press(move |st: &mut AppState| {
                st.panels.ai.values.remove(id);
            })));
        }
    }
    if let Some((_, note)) = s.last.as_ref().filter(|(l, _)| *l == id) {
        out = out.child(ui.paragraph(note.as_str(), w));
    }
    col().w(W).px(28.0).pt(4.0).child(out).child(ui.gap(12.0))
}

// ---- Controls for parameters ----

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Number { min: f32, max: f32, default: f32, whole: bool, unit: &'static str },
    Switch { default: bool },
    /// The value is the text of the option, or its number if `by_index` is true.
    Choice { options: Vec<String>, default: usize, by_index: bool },
    Color { default: [u8; 3] },
    Text { default: String },
    File,
}

/// One value that a person can change. A command and a shader describe their parameters with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    pub key: String,
    pub label: String,
    pub kind: Kind,
}

impl From<&ParamSpec> for Control {
    fn from(p: &ParamSpec) -> Self {
        let unit = match p.unit {
            Unit::None => "",
            Unit::Pixels => "px",
            Unit::Percent => "%",
            Unit::Degrees => "°",
        };
        let kind = match p.kind {
            ParamKind::Int { min, max, default } => Kind::Number { min: min as f32, max: max as f32, default: default as f32, whole: true, unit },
            ParamKind::Float { min, max, default } => Kind::Number { min, max, default, whole: false, unit },
            ParamKind::Bool { default } => Kind::Switch { default },
            ParamKind::Choice { options, default } => Kind::Choice { options: options.iter().map(|o| o.to_string()).collect(), default, by_index: false },
            ParamKind::Color { default } => Kind::Color { default },
            ParamKind::Text { default } => Kind::Text { default: default.to_string() },
            ParamKind::File { .. } => Kind::File,
        };
        Control { key: p.key.to_string(), label: p.label.to_string(), kind }
    }
}

impl Control {
    pub fn default_value(&self) -> Value {
        match &self.kind {
            Kind::Number { default, whole, .. } => number(*default, *whole),
            Kind::Switch { default } => json!(default),
            Kind::Choice { default, by_index: true, .. } => json!(default),
            Kind::Choice { options, default, .. } => json!(options.get(*default)),
            Kind::Color { default } => json!(default),
            Kind::Text { default } => json!(default),
            Kind::File => Value::Null,
        }
    }
}

/// A number without the rounding error of the conversion to 64 bits.
fn number(v: f32, whole: bool) -> Value {
    if whole { json!(v.round() as i64) } else { json!((v as f64 * 1e4).round() / 1e4) }
}

/// The parameters for a command: a value for each control.
pub fn all_values(list: &[Control], values: &Values) -> Value {
    let pairs = list.iter().map(|c| (c.key.clone(), values.get(&c.key).cloned().unwrap_or_else(|| c.default_value())));
    Value::Object(pairs.filter(|(_, v)| !v.is_null()).collect())
}

/// "colorAdapt" becomes "Color adapt".
pub fn words(id: &str) -> String {
    let mut out = String::new();
    for (i, c) in id.chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(if c == '_' { ' ' } else { c });
        }
    }
    out
}

/// One control for each parameter, below each other. `set` gets the key, the new value and the part of the gesture.
pub fn controls(ui: &Ui, prefix: &str, list: &[Control], values: &Values, w: f32, set: impl Fn(&mut AppState, &str, Value, Edit) + Clone + 'static) -> El {
    let mut out = col().w(w).gap(4.0);
    for c in list {
        let key = format!("{prefix}-{}", c.key);
        let now = values.get(&c.key).cloned().unwrap_or_else(|| c.default_value());
        let (set, name) = (set.clone(), c.key.clone());
        let once = {
            let name = name.clone();
            let set = set.clone();
            move |st: &mut AppState, v: Value| {
                set(st, &name, v.clone(), Edit::Begin);
                set(st, &name, v.clone(), Edit::Change);
                set(st, &name, v, Edit::End);
            }
        };
        out = out.child(match &c.kind {
            Kind::Number { min, max, default, whole, unit } => {
                let decimals = match max - min {
                    _ if *whole => 0,
                    r if r <= 2.5 => 2,
                    r if r <= 25.0 => 1,
                    _ => 0,
                };
                let whole = *whole;
                let n = Num::new(now.as_f64().unwrap_or(*default as f64) as f32, *min, *max, unit).step(10f32.powi(-decimals), decimals as u8);
                ui.slider(&key, &c.label, n, *default, w, move |st, v, e| set(st, &name, number(v, whole), e))
            }
            Kind::Switch { default } => el().w(w).child(ui.switch_row(key, &c.label, now.as_bool().unwrap_or(*default), move |st, on| once(st, json!(on)))),
            Kind::Choice { options, default, by_index } => {
                let by_index = *by_index;
                let at = if by_index { now.as_u64().map(|i| i as usize) } else { options.iter().position(|o| now.as_str() == Some(o)) }.unwrap_or(*default);
                let labels: Vec<String> = options.iter().map(|o| words(o)).collect();
                let ids = options.clone();
                let pick = move |st: &mut AppState, i: usize| once(st, if by_index { json!(i) } else { json!(ids.get(i)) });
                // Short options are visible at the same time. Long lists open.
                let room = (w - 4.0) / labels.len().max(1) as f32 - 10.0;
                let field = if labels.len() <= 4 && labels.iter().all(|l| measure::ty(l) <= room) {
                    ui.segmented(&key, &labels.iter().map(String::as_str).collect::<Vec<_>>(), at, w, pick)
                } else {
                    ui.select_inline(&key, &labels, Some(at), w, pick)
                };
                col().w(w).gap(4.0).child(row().h(18.0).items_center().child(ui.label2(c.label.as_str()))).child(field)
            }
            Kind::Color { default } => {
                let color = parse_color(&now).unwrap_or(Rgba8::new(default[0], default[1], default[2], 255));
                let title = c.label.clone();
                ui_row(ui, &c.label, w, ui.swatch(key, rgb(color.r, color.g, color.b), 20.0).help(format!("{title}: change the color")).hit().on_press(move |st: &mut AppState| {
                    let (set, name) = (set.clone(), name.clone());
                    color_picker::pick(st, &title, color, move |st, c, e| set(st, &name, json!([c.r, c.g, c.b]), e));
                }))
            }
            Kind::Text { .. } => {
                let shown = now.as_str().unwrap_or_default().to_string();
                col().w(w).gap(4.0).child(row().h(18.0).items_center().child(ui.label2(c.label.as_str()))).child(text_field(ui, &key, &shown, w, move |st, v| once(st, json!(v))))
            }
            Kind::File => {
                let name = now.as_str().map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p).to_string());
                let label = name.map_or("Choose a file".to_string(), |n| measure::fit_middle(&n, w - 90.0, 12.0, 500.0));
                ui_row(ui, &c.label, w, ui.btn(key, &label, Button::Secondary).on_press(move |st: &mut AppState, tx: &mut Tx| {
                    let once = once.clone();
                    st.pick_file(move |st, p| once(st, json!(p.display().to_string())));
                    st.flush(tx);
                }))
            }
        });
    }
    out
}

fn ui_row(ui: &Ui, name: &str, w: f32, control: El) -> El {
    el().w(w).child(ui.prop_row(name, control))
}

/// A field for one line of text. A press starts the edit, and Enter or a press on another control uses the text.
pub fn text_field(ui: &Ui, key: &str, value: &str, w: f32, set: impl Fn(&mut AppState, &str) + Clone + 'static) -> El {
    if ui.is_typing(key) {
        return ui.input("typing-input", &ui.s.controls.typing_edit.0, "", w, |st: &mut AppState| &mut st.controls.typing_edit.0);
    }
    let (t, name, current) = (ui.t, key.to_string(), value.to_string());
    row()
        .key(key.to_string())
        .role("textbox")
        .w(w)
        .h(size::BUTTON_H)
        .px(8.0)
        .radius(size::R_FIELD)
        .items_center()
        .fill(t.control)
        .hover(t.control_hover)
        .hit()
        .on_press(move |st: &mut AppState| {
            let set = set.clone();
            st.begin_typing(&name, &current, move |st, v| set(st, v));
        })
        .child(text(measure::fit(value, w - 16.0, 12.0, 450.0)).font(TY).color(t.text))
}

// ---- Scenes and tests ----

/// The states of the panel for screenshots.
pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![
        ("ai-panel", |s| s.panel = Some(super::Panel::Ai)),
        ("ai-panel-open", |s| {
            s.panel = Some(super::Panel::Ai);
            s.panels.ai.open = Some("image.ai.denoise");
            run_function(s, "image.ai.denoise");
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_has_only_commands_that_exist_and_no_command_two_times() {
        let mut seen = std::collections::HashSet::new();
        for f in FUNCTIONS.iter() {
            assert!(commands::exists(f.id), "{}", f.id);
            assert!(seen.insert(f.id), "{} is in the list two times", f.id);
            assert!(!f.name.is_empty() && !f.name.contains('…') && f.group < GROUPS.len());
        }
        assert!(seen.contains(commands::SELECT_SUBJECT));
        assert!(!seen.contains("image.ai.studio"), "this command opens the panel");
    }

    #[test]
    fn all_functions_without_points_are_in_the_list() {
        let ids: Vec<&str> = FUNCTIONS.iter().map(|f| f.id).collect();
        for (id, ..) in KNOWN {
            assert!(ids.contains(id), "the engine does not have {id}");
        }
        for id in NOT_IN_LIST {
            assert!(!ids.contains(id) && commands::exists(id), "{id}");
        }
        assert!(NEEDS_SELECTION.iter().all(|id| ids.contains(id)));
    }

    #[test]
    fn a_function_of_a_tool_selects_the_tool() {
        let mut s = AppState::new(true);
        run_function(&mut s, QUICK_SELECT);
        assert!(s.tools.tool == Tool::QuickSelect);
        run_function(&mut s, commands::OBJECT_SELECT);
        assert!(s.tools.tool == Tool::ObjectSelect && !s.tools.smart_select.correct);
        run_function(&mut s, CORRECT);
        assert!(s.tools.tool == Tool::ObjectSelect && s.tools.smart_select.correct);
        run_function(&mut s, REMOVE);
        assert!(s.tools.tool == Tool::SpotHeal && s.tools.heal.remove);
    }

    #[test]
    fn a_function_without_its_model_tells_the_task() {
        let s = AppState::new(true);
        for (id, _) in NEEDS_MODEL {
            assert!(commands::exists(id), "{id}");
        }
        // The program has only its own model for a larger size.
        assert_eq!(missing_model(&s, "neural.segment"), Some("segmentation"));
        assert_eq!(missing_model(&s, "neural.jpegCleanup"), Some("jpegCleanup"));
        assert_eq!(missing_model(&s, "neural.superRes4x"), None);
        assert_eq!(missing_model(&s, "ai.dehaze"), None);
    }

    #[test]
    fn the_report_of_the_palette_has_the_colors() {
        let list = [json!({"name": "dark blue", "hex": "#102040", "share": 0.35}), json!({"name": "white", "hex": "#ffffff", "share": 0.1})];
        assert_eq!(color_list(&list), "dark blue #102040, 35 %; white #ffffff, 10 %");
        let mut s = AppState::new(true);
        run_function(&mut s, "ai.palette");
        assert!(s.panels.ai.last.as_ref().is_some_and(|(l, note)| *l == "ai.palette" && note.contains('#')));
    }

    #[test]
    fn a_function_uses_the_values_of_the_panel_and_makes_one_undo_step() {
        let mut s = AppState::new(true);
        let (steps, size) = (s.session().past.len(), s.doc_size());
        let id = "image.ai.generativeExpand";
        if studio5::area_of(id).is_none() {
            s.panels.ai.values.entry(id).or_default().insert("pad_pct".into(), json!(10));
            assert_eq!(params_of(&s, id), json!({"pad_pct": 10}));
        }
        run_function(&mut s, id);
        assert_eq!(s.session().past.len(), steps + 1);
        assert!(s.doc_size()[0] > size[0]);
        assert!(s.panels.ai.last.as_ref().is_some_and(|(l, note)| *l == id && note.contains("new size")));
        s.cmd("edit.undo");
        assert_eq!(s.doc_size(), size);
    }

    #[test]
    fn select_subject_makes_a_selection() {
        let mut s = AppState::new(true);
        run_function(&mut s, commands::SELECT_SUBJECT);
        assert!(s.session().doc.has_selection);
    }

    #[test]
    fn a_control_gives_its_default_value_and_the_value_of_the_person() {
        let list: Vec<Control> = specs("image.ai.denoise").iter().map(Control::from).collect();
        assert!(!list.is_empty());
        let mut v = Values::new();
        assert!(all_values(&list, &v)[&list[0].key].is_number());
        v.insert(list[0].key.clone(), json!(7));
        assert_eq!(all_values(&list, &v)[&list[0].key], json!(7));
        assert_eq!(words("colorAdapt"), "Color adapt");
        assert_eq!(sentence("Super Resolution 2×"), "Super resolution 2×");
        assert_eq!(number(0.3, false), json!(0.3));
    }
}
