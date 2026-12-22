//! The shader editor: a small program that calculates each pixel, with its settings and a live preview on the picture.
//!
//! The engine has the language, the compiler and the examples (`studio5::shader`). The framework has only text fields with
//! one line. So the editor is a list of lines, and the active line is a field: Enter goes to a new line, a press on another
//! line edits that line.

use std::cell::RefCell;
use std::time::Duration;

use rune::time::Instant;

use rattlecraft_engine::doc::LayerKind;
use rattlecraft_engine::studio5::params::Unit;
use rattlecraft_engine::studio5::shader::diag::Diagnostic;
use rattlecraft_engine::studio5::shader::editor::{self as tools, TokenClass};
use rattlecraft_engine::studio5::shader::examples::EXAMPLES;
use rattlecraft_engine::studio5::shader::hir::{Param, ParamType};
use rattlecraft_engine::studio5::shader::{self as engine, Compiled, RunRequest};
use rune::{Color, El, KeyEvent, LineCap, Shape, Tx, col, el, row, text};
use serde_json::{Value, json};

use super::{Dialog, Place};
use crate::app::AppState;
use crate::panels::ai::{Control, Kind, Values, all_values, controls, text_field};
use crate::panels::{plugins, scene};
use crate::tools::StageInput;
use crate::ui::kit::scroll;
use crate::ui::tokens::*;
use crate::ui::{Edit, Look, Ui, icons};

const W: f32 = 387.0;
const LINE: &str = "shader-line";
/// The width of the line numbers, the height of a line, and the width of one character of the code font.
const GUTTER: f32 = 36.0;
const LINE_H: f32 = 20.0;
const CHAR_W: f32 = 7.2;
const CODE_H: f32 = 300.0;
const RUN: &str = "filter.shaderPluginRun";
/// The complete picture as the image of a texture.
const COMPOSITE: &str = "composite";
/// A layer with more pixels gets a preview from a smaller copy. Apply always uses all pixels.
const EXACT_PIXELS: usize = 1 << 20;
const PREVIEW_SIDE: u32 = 1024;
/// The example of the first start.
const FIRST: &str = "vignette";

// ---- The settings of a shader ----

/// The control for a setting that a shader or a plug-in declares.
pub fn control(p: &Param) -> Control {
    let unit = match p.unit {
        Unit::None => "",
        Unit::Pixels => "px",
        Unit::Percent => "%",
        Unit::Degrees => "°",
    };
    let d = p.default;
    let kind = match p.kind {
        ParamType::Float | ParamType::Int => Kind::Number { min: p.min, max: p.max, default: d[0], whole: p.kind == ParamType::Int, unit },
        ParamType::Bool => Kind::Switch { default: d[0] != 0.0 },
        ParamType::Color => Kind::Color { default: [0, 1, 2].map(|i| (d[i].clamp(0.0, 1.0) * 255.0).round() as u8) },
        ParamType::Choice => Kind::Choice { options: p.options.clone(), default: d[0].max(0.0) as usize, by_index: false },
    };
    Control { key: p.name.clone(), label: p.label.clone(), kind }
}

/// Only the values that agree with the shader. The engine refuses unknown names and values out of range, and a value can
/// come from an earlier version of the text.
fn fitting(params: &[Param], values: &Values) -> Values {
    let one = |(k, v): (&String, &Value)| {
        let one = Values::from_iter([(k.clone(), v.clone())]);
        engine::param_values(params, &one).is_ok().then_some(one)
    };
    values.iter().filter_map(one).flatten().collect()
}

fn errors(c: &Compiled) -> Vec<&Diagnostic> {
    c.diagnostics.iter().filter(|d| d.is_error()).collect()
}

fn example(id: &str) -> (&'static str, &'static str) {
    EXAMPLES.iter().find(|e| e.id == id).or(EXAMPLES.first()).map_or(("Shader", ""), |e| (e.name, e.code))
}

// ---- The editor ----

pub struct Editor {
    name: String,
    lines: Vec<String>,
    /// The line that is a text field now.
    active: Option<usize>,
    /// An empty line that Enter made. A press on another control removes it again.
    fresh: Option<usize>,
    /// Earlier versions of the text.
    before: Vec<Vec<String>>,
    values: Values,
    /// The image for each texture of the shader: the id of a layer. Without an entry: the complete picture.
    textures: Values,
    preview: bool,
    /// The time of the last preview, and when it ended.
    cost: Duration,
    ended: Option<Instant>,
    /// A problem of the engine that the compiler did not find.
    failed: Option<String>,
    /// The last text and its result, so that a new frame does not start the compiler.
    compiled: RefCell<Option<(String, Compiled)>>,
}

pub fn open(st: &mut AppState) {
    // The first start shows the first example. Later, the editor continues with the last text.
    let (name, code) = st.panels.plugins.draft.clone().unwrap_or_else(|| {
        let (name, code) = example(FIRST);
        (name.to_string(), code.to_string())
    });
    open_source(st, &name, &code, Values::new());
}

/// Opens the editor with a text, for example of a plug-in.
pub fn open_source(st: &mut AppState, name: &str, source: &str, values: Values) {
    let mut d = Editor {
        name: name.to_string(),
        lines: split(source),
        active: None,
        fresh: None,
        before: Vec::new(),
        values,
        textures: Values::new(),
        preview: true,
        cost: Duration::ZERO,
        ended: None,
        failed: None,
        compiled: RefCell::new(None),
    };
    st.cancel_dialog();
    d.show(st, Edit::End);
    // `open_dialog` ends an open preview only together with an open dialog.
    st.open_dialog(d);
}

fn split(source: &str) -> Vec<String> {
    let lines: Vec<String> = source.lines().map(|l| l.replace('\t', "  ")).collect();
    if lines.is_empty() { vec![String::new()] } else { lines }
}

/// Calls `f` with the editor, after the text of the active line is in the list.
fn with(st: &mut AppState, f: impl FnOnce(&mut Editor, &mut AppState)) {
    st.with_dialog(|d: &mut Editor, st| {
        d.leave_line(st);
        f(d, st);
    });
}

/// Makes a line the active text field.
fn edit_line(st: &mut AppState, line: usize) {
    let mut start = None;
    with(st, |d, _| {
        let line = line.min(d.lines.len() - 1);
        d.active = Some(line);
        start = Some((line, d.lines[line].clone()));
    });
    if let Some((line, now)) = start {
        type_in(st, line, &now);
    }
}

fn type_in(st: &mut AppState, line: usize, now: &str) {
    // The controls call this function for the Enter key, and also when a person presses another control. The editor cannot
    // see the difference, so the other controls remove the new line again.
    st.begin_typing(LINE, now, move |st, typed| {
        let typed = typed.to_string();
        let mut next = None;
        st.with_dialog(|d: &mut Editor, st| {
            next = d.enter(st, line, &typed);
        });
        if let Some((line, indent)) = next {
            type_in(st, line, &indent);
        }
    });
}

impl Editor {
    fn source(&self) -> String {
        self.lines.join("\n")
    }

    /// The text with the characters that are still in the text field.
    fn source_now(&self, st: &AppState) -> String {
        match (self.active, &st.controls.typing) {
            (Some(i), Some(t)) if t.key == LINE => {
                let typed = &st.controls.typing_edit.0.text;
                self.lines.iter().enumerate().map(|(n, l)| if n == i { typed.as_str() } else { l.as_str() }).collect::<Vec<_>>().join("\n")
            }
            _ => self.source(),
        }
    }

    fn compiled(&self, source: &str) -> Compiled {
        let Ok(mut cache) = self.compiled.try_borrow_mut() else {
            return engine::compile(source);
        };
        if cache.as_ref().is_none_or(|c| c.0 != source) {
            *cache = Some((source.to_string(), engine::compile(source)));
        }
        cache.as_ref().map(|c| c.1.clone()).unwrap_or_default()
    }

    fn request(&self, c: &Compiled) -> RunRequest {
        let image = |name: &str| self.textures.get(name).cloned().unwrap_or_else(|| json!(COMPOSITE));
        let textures = c.textures.iter().map(|t| (t.name.clone(), image(&t.name))).collect();
        RunRequest { params: fitting(&c.params, &self.values), textures, ..RunRequest::default() }
    }

    /// The parameters of the command. They have all settings, so a recorded step does not depend on the defaults.
    fn params(&self, c: &Compiled, source: &str) -> Value {
        let r = self.request(c);
        let list: Vec<Control> = c.params.iter().map(control).collect();
        json!({"code": source, "params": all_values(&list, &r.params), "textures": r.textures})
    }

    fn remember(&mut self) {
        if self.before.last() != Some(&self.lines) {
            self.before.push(self.lines.clone());
        }
        if self.before.len() > 200 {
            self.before.remove(0);
        }
    }

    /// Puts the typed text into the list and closes the text field.
    fn leave_line(&mut self, st: &mut AppState) {
        let fresh = self.fresh.take();
        let Some(i) = self.active.take() else { return };
        if !st.controls.typing.as_ref().is_some_and(|t| t.key == LINE) {
            return;
        }
        let typed = st.controls.typing_edit.0.text.clone();
        st.cancel_typing();
        if fresh == Some(i) && typed.trim().is_empty() && self.lines.len() > 1 {
            self.lines.remove(i);
        } else if self.lines.get(i).is_some_and(|l| *l != typed) {
            self.remember();
            self.lines[i] = typed;
            self.show(st, Edit::End);
        }
    }

    /// The Enter key in a line. The result is the next line and its first characters.
    fn enter(&mut self, st: &mut AppState, line: usize, typed: &str) -> Option<(usize, String)> {
        if line >= self.lines.len() {
            return None;
        }
        self.remember();
        // A text from the clipboard can have more lines.
        let new = split(typed);
        let count = new.len();
        let changed = count > 1 || self.lines[line] != new[0];
        self.lines.splice(line..=line, new);
        let at = line + count;
        let indent: String = self.lines[at - 1].chars().take_while(|c| *c == ' ').collect();
        self.lines.insert(at, indent.clone());
        self.active = Some(at);
        self.fresh = Some(at);
        if changed {
            self.show(st, Edit::End);
        }
        Some((at, indent))
    }

    fn undo(&mut self, st: &mut AppState) {
        if let Some(old) = self.before.pop() {
            self.lines = old;
            self.show(st, Edit::End);
        }
    }

    fn replace(&mut self, st: &mut AppState, name: &str, source: &str) {
        self.remember();
        self.name = name.to_string();
        self.lines = split(source);
        self.values.clear();
        self.textures.clear();
        self.show(st, Edit::End);
    }

    /// Shows the result on the picture. A slow shader does not run for each step of a slider, but always for the last one.
    fn show(&mut self, st: &mut AppState, phase: Edit) {
        if phase == Edit::Begin {
            return;
        }
        let slow = self.cost > Duration::from_millis(80);
        if phase == Edit::Change && slow && self.ended.is_some_and(|t| t.elapsed() < self.cost * 2) {
            return;
        }
        self.failed = None;
        let source = self.source();
        let c = self.compiled(&source);
        if c.ready().is_err() {
            st.preview_reset();
            return;
        }
        if !self.preview {
            st.preview_cancel();
            return;
        }
        let start = Instant::now();
        if let Err(e) = self.run_preview(st, &c, &source) {
            st.preview_reset();
            self.failed = Some(e);
        }
        self.cost = start.elapsed();
        self.ended = Some(Instant::now());
    }

    fn run_preview(&self, st: &mut AppState, c: &Compiled, source: &str) -> Result<(), String> {
        let large = st.active_layer().is_some_and(|l| {
            let pixels = l.pixels.w as usize * l.pixels.h as usize;
            l.has_pixels && l.kind == LayerKind::Raster && pixels > EXACT_PIXELS
        });
        // Only the command knows the selection and the layers without pixels.
        if !large || st.session().doc.has_selection {
            return st.preview(RUN, &self.params(c, source)).map(|_| ());
        }
        st.preview_reset();
        let small = tools::preview(st.session(), c, &self.request(c), PREVIEW_SIDE)?;
        let s = st.session_mut();
        let i = s.active_layer_idx();
        if let Some(l) = s.doc.layers.get_mut(i) {
            l.pixels = scene::enlarge(&small, &l.pixels);
        }
        st.touch();
        Ok(())
    }

    // ---- View ----

    fn code(&self, ui: &Ui, problems: &[&Diagnostic]) -> El {
        let t = ui.t;
        let mut list = col().w(W).py(4.0);
        let typing = ui.is_typing(LINE);
        let source = self.source();
        let tokens = tools::highlight(&source);
        let (mut start, mut first) = (0, 0);
        for (i, line) in self.lines.iter().enumerate() {
            let problem = problems.iter().find(|p| p.line == i + 1);
            // The colors of this line. The positions of the tokens are bytes of the complete text.
            let from = start;
            start += line.len() + 1;
            while tokens.get(first).is_some_and(|k| k.end <= from) {
                first += 1;
            }
            let color = if problem.is_some() { t.danger } else { t.text3 };
            let number = row().w(GUTTER - 10.0).h(LINE_H).items_center().justify_end().child(text((i + 1).to_string()).font(TY_CODE).color(color));
            if typing && self.active == Some(i) {
                let remove = ui.icon_btn_sm("shader-line-remove", &icons::TRASH, "Remove this line", Look::enabled(self.lines.len() > 1));
                list = list.child(
                    row()
                        .w(W)
                        .h(32.0)
                        .gap(6.0)
                        .items_center()
                        .child(number)
                        .child(ui.input("typing-input", &ui.s.controls.typing_edit.0, "", W - GUTTER - 64.0, |st: &mut AppState| {
                            &mut st.controls.typing_edit.0
                        }))
                        .child(ui.spacer())
                        .child(if self.lines.len() > 1 { remove.on_press(move |st: &mut AppState| remove_line(st, i)) } else { remove })
                        .child(el().w(4.0)),
                );
                continue;
            }
            let room = ((W - GUTTER - 8.0) / CHAR_W) as usize;
            let mut parts: Vec<(&str, Color)> = Vec::new();
            let mut at = 0;
            for k in tokens[first.min(tokens.len())..].iter().take_while(|k| k.start < from + line.len()) {
                let (a, b) = (k.start.max(from) - from, (k.end - from).min(line.len()));
                if let (Some(gap), Some(word)) = (line.get(at..a), line.get(a..b)) {
                    parts.push((gap, t.text));
                    parts.push((word, ink(ui, k.class)));
                    at = b;
                }
            }
            parts.push((line.get(at..).unwrap_or_default(), t.text));
            let mut content = row().w(W - GUTTER).h(LINE_H).items_center();
            let mut left = room;
            for (part, color) in parts.into_iter().filter(|p| !p.0.is_empty()) {
                let count = part.chars().count();
                // Each part has the width of its characters, so the spaces between two words stay.
                let shown: String =
                    if count > left { part.chars().take(left.saturating_sub(1)).chain(std::iter::once('…')).collect() } else { part.to_string() };
                let width = shown.chars().count() as f32 * CHAR_W;
                content = content.child(row().w(width).h(LINE_H).items_center().child(text(shown).font(TY_CODE).color(color)));
                left = left.saturating_sub(count);
                if left == 0 {
                    break;
                }
            }
            if let Some(p) = problem {
                let x = (p.column.max(1) - 1).min(room) as f32 * CHAR_W;
                let mark = Shape::new().line([x, 1.0], [x + CHAR_W, 1.0], 2.0, LineCap::Butt, t.danger);
                content = content.child(el().absolute(0.0, LINE_H - 3.0).size(W - GUTTER, 2.0).inert().shape(mark));
            }
            list = list.child(
                row()
                    .key(format!("shader-line-{i}"))
                    .role("textbox")
                    .w(W)
                    .h(LINE_H)
                    .gap(10.0)
                    .items_center()
                    .hover(t.hover)
                    .hit()
                    .on_press(move |st: &mut AppState| edit_line(st, i))
                    .child(number)
                    .child(content),
            );
        }
        // The free area below the text adds a line, like in a text editor.
        let used = self.lines.len() as f32 * LINE_H + 8.0 + if typing { 12.0 } else { 0.0 };
        list = list.child(el().key("shader-end").w(W).h((CODE_H - used).max(24.0)).hit().on_press(add_line));
        col().key("shader-code").w(W).h(CODE_H).radius(size::R_BUTTON).fill(t.stage).border(1.0, t.line_strong).scroll(scroll()).child(list)
    }

    fn status(&self, ui: &Ui, c: &Compiled) -> El {
        let t = ui.t;
        // Errors come first. A warning does not stop the shader.
        let problems: Vec<&Diagnostic> = errors(c).into_iter().chain(c.diagnostics.iter().filter(|d| !d.is_error())).collect();
        let Some(p) = problems.first() else {
            if let Some(e) = &self.failed {
                return row().w(W).gap(8.0).child(ui.icon(&icons::WARNING, 14.0, t.danger)).child(ui.paragraph(e.as_str(), W - 24.0));
            }
            let time = if self.ended.is_some() && self.preview {
                format!("No problems. The last run needed {} ms.", self.cost.as_millis().max(1))
            } else {
                "No problems.".into()
            };
            return row().w(W).h(20.0).gap(8.0).items_center().child(ui.icon(&icons::CHECK, 14.0, t.ok)).child(ui.hint(time));
        };
        let line = p.line.saturating_sub(1);
        let color = if p.is_error() { t.danger } else { t.text2 };
        let place = format!("Line {}, column {}", p.line, p.column);
        let more = if problems.len() > 1 { format!(" · {} more", problems.len() - 1) } else { String::new() };
        row()
            .key("shader-problem")
            .role("button")
            .help("Edit this line")
            .w(W)
            .gap(8.0)
            .hit()
            .on_press(move |st: &mut AppState| edit_line(st, line))
            .child(ui.icon(&icons::WARNING, 14.0, color))
            .child(
                col()
                    .w(W - 24.0)
                    .gap(2.0)
                    .child(row().child(text(place).font(TY_MED).color(color)).child(text(more).font(TY).color(t.text3)))
                    .child(ui.paragraph(format!("{} {}", p.message, p.hint).trim().to_string(), W - 24.0)),
            )
    }
}

/// The color of a part of the text.
fn ink(ui: &Ui, class: TokenClass) -> Color {
    let t = ui.t;
    match class {
        TokenClass::Comment => t.text3,
        TokenClass::Keyword | TokenClass::Type => t.accent_text,
        TokenClass::Number | TokenClass::Color | TokenClass::Text => t.ok,
        _ => t.text,
    }
}

/// The first comment of a shader describes it.
pub fn first_comment(source: &str) -> String {
    source.lines().find_map(|l| l.trim().strip_prefix("//")).map_or(String::new(), |l| l.trim().to_string())
}

fn remove_line(st: &mut AppState, line: usize) {
    with(st, |d, st| {
        if d.lines.len() > 1 && line < d.lines.len() {
            d.remember();
            d.lines.remove(line);
            d.show(st, Edit::End);
        }
    });
}

fn add_line(st: &mut AppState) {
    let mut last = 0;
    with(st, |d, _| {
        if d.lines.last().is_some_and(|l| !l.trim().is_empty()) {
            d.lines.push(String::new());
            d.fresh = Some(d.lines.len() - 1);
        }
        last = d.lines.len() - 1;
    });
    let fresh = st.dialog_ref::<Editor>().and_then(|d| (d.lines[last].is_empty()).then_some(last));
    edit_line(st, last);
    st.with_dialog(|d: &mut Editor, _| d.fresh = fresh);
}

fn load(st: &mut AppState, tx: &mut Tx) {
    with(st, |_, _| {});
    st.pick_file(|st, path| match plugins::read_shader(&path) {
        Ok((name, source)) => with(st, |d, st| d.replace(st, &name, &source)),
        Err(e) => st.error(e),
    });
    st.flush(tx);
}

impl Dialog for Editor {
    fn title(&self, _st: &AppState) -> String {
        "Shader editor".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Workspace { w: 420.0 }
    }

    fn view(&self, ui: &Ui) -> El {
        let source = self.source_now(ui.s);
        let c = self.compiled(&source);
        let problems = errors(&c);
        let list: Vec<Control> = c.params.iter().map(control).collect();
        let undo = ui.icon_btn("shader-undo", &icons::UNDO, "Undo the last change of the text", Look::enabled(!self.before.is_empty()));
        let undo = if self.before.is_empty() { undo } else { undo.on_press(|st: &mut AppState| with(st, |d, st| d.undo(st))) };
        let keep = ui.icon_btn("shader-save", &icons::PLUGIN, "Save as plug-in", Look::enabled(problems.is_empty()));
        let bar = row()
            .w(W)
            .gap(4.0)
            .child(el().w(W - 3.0 * 32.0).child(row().h(28.0).items_center().child(text_field(ui, "shader-name", &self.name, 220.0, |st, v| {
                let v = v.trim().to_string();
                with(st, |d, _| {
                    if !v.is_empty() {
                        d.name = v;
                    }
                });
            }))))
            .child(undo)
            .child(ui.icon_btn("shader-load", &icons::FOLDER, "Open a shader file", Look::Idle).on_press(load))
            .child(if problems.is_empty() { keep.on_press(save) } else { keep });
        let mut out = col().w(W).gap(8.0).child(bar).child(presets(ui, &source)).child(self.code(ui, &problems)).child(self.status(ui, &c));
        for t in &c.textures {
            out = out.child(self.texture(ui, &t.name, &t.label));
        }
        if !list.is_empty() {
            out = out.child(ui.section("Settings")).child(controls(ui, "shader", &list, &self.values, W, |st, key, v, e| {
                let key = key.to_string();
                with(st, |d, st| {
                    if e != Edit::Begin {
                        d.values.insert(key, v);
                    }
                    d.show(st, e);
                });
            }));
        } else if problems.is_empty() {
            out = out.child(ui.paragraph("Add a line like  param float amount = 0.5 [0, 1] \"Amount\";  to get a slider here.", W));
        }
        out
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let on = self.preview;
        Some(
            row()
                .key("shader-preview")
                .role("switch")
                .h(28.0)
                .gap(8.0)
                .items_center()
                .hit()
                .on_press(move |st: &mut AppState| {
                    with(st, |d, st| {
                        d.preview = !on;
                        d.show(st, Edit::End);
                    });
                })
                .child(ui.switch(on))
                .child(ui.label2("Preview")),
        )
    }

    fn confirm_label(&self) -> &str {
        "Apply"
    }

    fn can_confirm(&self, st: &AppState) -> bool {
        self.compiled(&self.source_now(st)).ready().is_ok()
    }

    // The Enter key adds a line, and the main button must not.
    fn takes_text(&self) -> bool {
        true
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        self.leave_line(st);
        let source = self.source();
        let c = self.compiled(&source);
        if let Err(e) = c.ready() {
            st.error(errors(&c).first().map_or(e, |d| d.to_string()));
            return false;
        }
        match st.preview_commit(RUN, &self.params(&c, &source)) {
            Ok(_) => {
                st.panels.plugins.draft = Some((self.name.clone(), source));
                true
            }
            Err(e) => {
                st.error(format!("The shader cannot run. {e}"));
                false
            }
        }
    }

    fn cancel(&mut self, st: &mut AppState) {
        if st.controls.typing.as_ref().is_some_and(|t| t.key == LINE) {
            st.cancel_typing();
        }
    }

    fn stage_input(&mut self, st: &mut AppState, e: &StageInput) -> bool {
        if e.down() {
            self.leave_line(st);
        }
        false
    }

    fn key(&mut self, st: &mut AppState, ev: &KeyEvent) -> bool {
        let undo = matches!(ev.key, rune::Key::Command('z')) || matches!(&ev.key, rune::Key::Text(t) if t == "z" && (ev.mods.cmd || ev.mods.ctrl));
        if undo && !ev.mods.shift {
            self.leave_line(st);
            self.undo(st);
        }
        undo
    }
}

fn save(st: &mut AppState) {
    let mut own = None;
    with(st, |d, _| own = Some((d.name.clone(), d.source(), d.values.clone())));
    if let Some((name, source, values)) = own {
        plugins::from_shader(st, &name, &source, &values);
    }
}

// ---- Presets and textures ----

/// The list of the saved presets and the examples, with buttons to save and to delete.
fn presets(ui: &Ui, source: &str) -> El {
    let own = plugins::presets(ui.s);
    let mut names: Vec<String> = own.iter().map(|p| p.name.clone()).collect();
    if !names.is_empty() {
        // An empty name is a separator.
        names.push(String::new());
    }
    let offset = names.len();
    names.extend(EXAMPLES.iter().map(|e| e.name.to_string()));
    let saved = own.iter().position(|p| p.code == source);
    let current = saved.or_else(|| EXAMPLES.iter().position(|e| e.code.trim_end() == source.trim_end()).map(|i| i + offset));
    let list = own.clone();
    let choose = ui.select_inline("shader-presets", &names, current, W - 72.0, move |st, i| {
        let (name, code, values) = match list.get(i) {
            Some(p) => (p.name.clone(), p.code.clone(), p.params.clone()),
            None => match EXAMPLES.get(i.wrapping_sub(offset)) {
                Some(e) => (e.name.to_string(), e.code.to_string(), Values::new()),
                None => return,
            },
        };
        with(st, |d, st| {
            d.replace(st, &name, &code);
            d.values = values;
            d.show(st, Edit::End);
        });
    });
    let keep = ui.icon_btn("shader-preset-save", &icons::SAVE, "Save as preset", Look::Idle).on_press(save_preset);
    let delete = ui.icon_btn("shader-preset-delete", &icons::TRASH, "Delete the preset", Look::enabled(saved.is_some()));
    let delete = match saved.and_then(|i| own.get(i)) {
        Some(p) => {
            let name = p.name.clone();
            delete.on_press(move |st: &mut AppState| plugins::delete_preset(st, &name))
        }
        None => delete,
    };
    col().w(W).gap(4.0).child(ui.hint("Presets and examples")).child(row().w(W).gap(8.0).child(choose).child(keep).child(delete))
}

fn save_preset(st: &mut AppState) {
    let mut own = None;
    with(st, |d, _| {
        let source = d.source();
        let values = fitting(&d.compiled(&source).params, &d.values);
        // The names of the examples are not free.
        if EXAMPLES.iter().any(|e| e.name.eq_ignore_ascii_case(&d.name)) {
            d.name = format!("{} copy", d.name);
        }
        own = Some((d.name.clone(), source, values));
    });
    if let Some((name, source, values)) = own {
        plugins::save_preset(st, &name, &source, &json!(values));
    }
}

impl Editor {
    /// The list with the images for one texture of the shader.
    fn texture(&self, ui: &Ui, name: &str, label: &str) -> El {
        let mut names = vec!["Complete picture".to_string()];
        let mut values = vec![json!(COMPOSITE)];
        for l in ui.s.session().doc.layers.iter().rev().filter(|l| l.has_pixels) {
            names.push(String::from_utf8_lossy(&l.name).into_owned());
            values.push(json!(l.id));
        }
        let current = self.textures.get(name).map_or(Some(0), |v| values.iter().position(|x| x == v));
        let key = name.to_string();
        let list = ui.select_inline(&format!("shader-texture-{name}"), &names, current, W, move |st, i| {
            let (key, value) = (key.clone(), values.get(i).cloned());
            with(st, |d, st| {
                if let Some(v) = value {
                    d.textures.insert(key, v);
                    d.show(st, Edit::End);
                }
            });
        });
        col().w(W).gap(4.0).child(ui.hint(format!("Image for {label}"))).child(list)
    }
}

// ---- Scenes and tests ----

/// The states of the window for screenshots.
pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![
        ("shader-editor", |s| start(s, FIRST)),
        ("shader-editor-error", |s| {
            s.select_layer(0);
            let (name, code) = example(FIRST);
            open_source(s, name, &code.replace("length(p)", "length(q)"), Values::new());
        }),
        ("shader-editor-typing", |s| {
            start(s, "duotone");
            edit_line(s, 1);
        }),
    ]
}

fn start(s: &mut AppState, id: &str) {
    s.select_layer(0);
    let (name, code) = example(id);
    open_source(s, name, code, Values::new());
}

#[cfg(test)]
mod tests {
    use super::*;

    const HALF: &str = "param float amount = 0.5 [0, 1] \"Amount\";\nvec4 c = src(coord);\ncolor = vec4(c.rgb * amount, c.a);";

    fn editor(st: &AppState) -> &Editor {
        st.dialog_ref::<Editor>().expect("the editor is open")
    }

    fn started() -> AppState {
        let mut s = AppState::new(true);
        s.select_layer(0);
        open_source(&mut s, "Half", HALF, Values::new());
        s
    }

    fn pixels(s: &AppState) -> Vec<u8> {
        s.session().doc.layers[0].pixels.data.clone()
    }

    #[test]
    fn each_example_opens_without_errors_and_has_its_settings() {
        for e in EXAMPLES {
            let mut s = AppState::new(true);
            start(&mut s, e.id);
            let d = editor(&s);
            let c = d.compiled(&d.source());
            assert!(d.can_confirm(&s), "{}: {:?}", e.id, c.diagnostics);
            assert_eq!(d.failed, None, "{}", e.id);
            // The defaults of the controls are values that the engine accepts.
            let list: Vec<Control> = c.params.iter().map(control).collect();
            engine::param_values(&c.params, all_values(&list, &Values::new()).as_object().unwrap()).unwrap_or_else(|x| panic!("{}: {x}", e.id));
        }
    }

    #[test]
    fn apply_makes_one_undo_step_and_cancel_changes_nothing() {
        let mut s = AppState::new(true);
        s.select_layer(0);
        let (steps, original) = (s.session().past.len(), pixels(&s));
        open_source(&mut s, "Half", HALF, Values::new());
        assert_ne!(pixels(&s), original, "the preview is visible");
        s.cancel_dialog();
        assert_eq!((s.session().past.len(), pixels(&s) == original), (steps, true));

        open_source(&mut s, "Half", HALF, Values::new());
        assert!(s.confirm_dialog());
        assert!(s.dialog.is_none());
        assert_eq!(s.session().past.len(), steps + 1);
        assert_ne!(pixels(&s), original);
        s.cmd("edit.undo");
        assert_eq!(pixels(&s), original);
        // The text stays for the next time.
        open(&mut s);
        assert_eq!(editor(&s).source(), HALF);
    }

    #[test]
    fn a_setting_changes_the_result_and_an_old_value_does_not_stop_the_shader() {
        let mut s = started();
        let half = pixels(&s);
        s.with_dialog(|d: &mut Editor, st| {
            d.values.insert("amount".into(), json!(1.0));
            d.values.insert("removed".into(), json!(3));
            d.show(st, Edit::End);
        });
        assert_ne!(pixels(&s), half);
        assert_eq!(editor(&s).failed, None);
    }

    #[test]
    fn enter_adds_a_line_and_the_main_button_does_not() {
        let mut s = started();
        let count = editor(&s).lines.len();
        edit_line(&mut s, 0);
        s.controls.typing_edit.0.text = format!("// New text\n{}", HALF.lines().next().unwrap());
        s.commit_typing();
        assert_eq!(editor(&s).lines[0], "// New text");
        assert_eq!(editor(&s).lines.len(), count + 2, "a text with two lines, and the new line");
        assert!(s.controls.typing.is_some(), "the new line is a field");
        // The main button removes the empty line that Enter made.
        assert!(s.confirm_dialog());
        assert_eq!(s.panels.plugins.draft.as_ref().unwrap().1.lines().count(), count + 1);
    }

    #[test]
    fn a_shader_with_a_problem_keeps_the_editor_open() {
        let mut s = started();
        edit_line(&mut s, 2);
        s.controls.typing_edit.0.text = "color = q;".into();
        assert!(!editor(&s).can_confirm(&s));
        s.confirm_dialog();
        assert!(s.dialog.is_some());
        assert!(s.visible_toasts().any(|(_, t)| t.text.contains("Line 3, column 9")));
        s.with_dialog(|d: &mut Editor, st| d.undo(st));
        assert!(editor(&s).can_confirm(&s));
    }

    #[test]
    fn a_saved_preset_is_in_the_list_and_a_plug_in_gets_the_text() {
        let mut s = started();
        save_preset(&mut s);
        assert_eq!(plugins::presets(&s).iter().map(|p| p.code.as_str()).collect::<Vec<_>>(), [HALF]);
        plugins::delete_preset(&mut s, "Half");
        assert!(plugins::presets(&s).is_empty());
        save(&mut s);
        assert!(s.visible_toasts().any(|(_, t)| t.text.contains("Plug-ins panel")));
        assert!(s.dialog.is_some());
    }
}
