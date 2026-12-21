//! The shader editor: a small program that calculates each pixel, with its settings and a live preview on the picture.
//!
//! The framework has only text fields with one line. So the editor is a list of lines, and the active line is a field:
//! Enter goes to a new line, a press on another line edits that line.

use std::time::Duration;

use rune::time::Instant;

use rune::{El, KeyEvent, LineCap, Shape, Tx, col, el, row, text};
use serde_json::{Value, json};

use super::{Dialog, Place};
use crate::app::AppState;
use crate::panels::ai::{Control, Kind, Values, all_values, controls, text_field};
use crate::panels::plugins::{self, Package};
use crate::tools::StageInput;
use crate::ui::kit::scroll;
use crate::ui::tokens::*;
use crate::ui::{Button, Edit, Look, Ui, icons, measure};

const W: f32 = 387.0;
const LINE: &str = "shader-line";
/// The width of the line numbers, the height of a line, and the width of one character of the code font.
const GUTTER: f32 = 36.0;
const LINE_H: f32 = 20.0;
const CHAR_W: f32 = 7.2;
const CODE_H: f32 = 300.0;
const RUN: &str = "filter.shaderPluginRun";

/// Name and source text of the examples.
pub const TEMPLATES: [(&str, &str); 6] = [
    (
        "Warm light",
        "// Moves the colors to a warm light.\nparam float amount = 0.5 [0, 1] \"Amount\";\nparam float lift = 0.04 [0, 0.2] \"Brighter shadows\";\n\nr = clamp(r * (1 + amount * 0.4) + lift, 0, 1);\ng = clamp(g + lift * 0.6, 0, 1);\nb = clamp(b * (1 - amount * 0.4), 0, 1);",
    ),
    (
        "Black and white",
        "// Mixes the channels to one gray value.\nparam float red = 0.4 [0, 1] \"Red\";\nparam float green = 0.4 [0, 1] \"Green\";\nparam float blue = 0.2 [0, 1] \"Blue\";\nparam float contrast = 1.2 [0.5, 2] \"Contrast\";\n\ngray = r * red + g * green + b * blue;\ngray = clamp((gray - 0.5) * contrast + 0.5, 0, 1);\nr = gray;\ng = gray;\nb = gray;",
    ),
    (
        "Scan lines",
        "// Dark lines like on an old screen.\nparam int lines = 120 [10, 400] \"Lines\";\nparam float strength = 0.25 [0, 1] \"Strength\";\n\nscan = 1 - strength * (0.5 + 0.5 * sin(y * lines * 6.2832));\nr = r * scan;\ng = g * scan;\nb = b * scan;",
    ),
    (
        "Vignette",
        "// Makes the corners darker.\nparam float amount = 0.6 [0, 1] \"Amount\";\nparam float size = 0.7 [0.2, 1.5] \"Size\";\n\ndx = x - 0.5;\ndy = y - 0.5;\nd = sqrt(dx * dx + dy * dy) / size;\nfall = clamp(1 - amount * pow(d, 2) * 2, 0, 1);\nr = r * fall;\ng = g * fall;\nb = b * fall;",
    ),
    (
        "Two colors",
        "// Dark areas get one color, bright areas get the other color.\nparam color dark = #1b2a49 \"Shadows\";\nparam color light = #ffd9a0 \"Highlights\";\n\nr = dark_r + (light_r - dark_r) * luma;\ng = dark_g + (light_g - dark_g) * luma;\nb = dark_b + (light_b - dark_b) * luma;",
    ),
    ("Empty", "// r, g, b, a are the color, x and y the position. All values go from 0 to 1.\nr = r;\ng = g;\nb = b;"),
];

// ---- The language ----

/// One message of the compiler. Lines and columns start at 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    pub column: usize,
    pub text: String,
}

/// A shader without errors.
#[derive(Clone, Debug)]
pub struct Shader {
    pub controls: Vec<Control>,
    /// The source text without comments and without the declarations of parameters.
    body: String,
}

impl Shader {
    /// The command that runs the shader on the active layer.
    pub fn command(&self, values: &Values) -> (&'static str, Value) {
        let mut code = String::new();
        let all = all_values(&self.controls, values);
        for c in &self.controls {
            let v = &all[&c.key];
            if let Some(rgb) = v.as_array() {
                for (name, part) in ["r", "g", "b"].iter().zip(rgb) {
                    code += &format!("{}_{name} = {:.5};", c.key, part.as_f64().unwrap_or(0.0) / 255.0);
                }
            } else {
                let n = v.as_f64().or(v.as_bool().map(|b| b as u8 as f64)).unwrap_or(0.0);
                code += &format!("{} = {n:.5};", c.key);
            }
        }
        code += &self.body;
        (RUN, json!({"code": code}))
    }
}

const FUNCTIONS: [(&str, usize); 8] = [("sin", 1), ("cos", 1), ("abs", 1), ("sqrt", 1), ("min", 2), ("max", 2), ("clamp", 3), ("pow", 2)];
const INPUTS: [&str; 7] = ["r", "g", "b", "a", "x", "y", "luma"];
const MAX_SOURCE: usize = 40_000;
const MAX_DEPTH: usize = 40;

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f32),
    Name(String),
    Text(String),
    Color([u8; 3]),
    Sym(char),
    End,
}

struct Token {
    tok: Tok,
    /// Byte position in the source text.
    at: usize,
}

/// Checks the text and reads the parameters. The virtual machine of the engine ignores unknown names and characters, so
/// this function finds each mistake before the shader runs.
pub fn compile(source: &str) -> Result<Shader, Vec<Problem>> {
    if source.len() > MAX_SOURCE {
        return Err(vec![Problem { line: 1, column: 1, text: "The shader is too long. The limit is 40 000 characters.".into() }]);
    }
    let mut p = Compiler { source, tokens: Vec::new(), i: 0, depth: 0, names: INPUTS.iter().map(|s| s.to_string()).collect(), body: source.as_bytes().to_vec(), controls: Vec::new(), problems: Vec::new() };
    p.read_tokens();
    // A character that is not allowed is a hole in the list of words, so the parts after it give no useful messages.
    if p.problems.is_empty() {
        p.program();
    }
    if p.problems.is_empty() {
        // Only ASCII is left: comments and texts became spaces, and other characters are errors.
        Ok(Shader { controls: p.controls, body: String::from_utf8(p.body).unwrap_or_default() })
    } else {
        p.problems.sort_by_key(|p| (p.line, p.column));
        p.problems.dedup_by_key(|p| p.line);
        Err(p.problems)
    }
}

struct Compiler<'s> {
    source: &'s str,
    tokens: Vec<Token>,
    i: usize,
    depth: usize,
    names: Vec<String>,
    body: Vec<u8>,
    controls: Vec<Control>,
    problems: Vec<Problem>,
}

impl Compiler<'_> {
    fn problem(&mut self, at: usize, text: impl Into<String>) {
        let before = &self.source[..at.min(self.source.len())];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        self.problems.push(Problem { line, column, text: text.into() });
    }

    fn blank(&mut self, from: usize, to: usize) {
        for b in &mut self.body[from..to] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }

    fn read_tokens(&mut self) {
        let s = self.source;
        let bytes = s.as_bytes();
        let mut i = 0;
        while let Some(c) = s[i..].chars().next() {
            let start = i;
            i += c.len_utf8();
            let run = |from: usize, ok: fn(&u8) -> bool| from + bytes[from..].iter().take_while(|b| ok(b)).count();
            let tok = match c {
                c if c.is_ascii_whitespace() => continue,
                '/' if bytes.get(i) == Some(&b'/') => {
                    i = s[i..].find('\n').map_or(s.len(), |n| i + n);
                    self.blank(start, i);
                    continue;
                }
                '"' => {
                    let end = s[i..].find(['"', '\n']).map_or(s.len(), |n| i + n);
                    let content = s[i..end].to_string();
                    if bytes.get(end) == Some(&b'"') {
                        i = end + 1;
                    } else {
                        i = end;
                        self.problem(start, "This text has no end. Add a quotation mark.");
                    }
                    Tok::Text(content)
                }
                '#' => {
                    i = run(i, u8::is_ascii_hexdigit);
                    match u32::from_str_radix(&s[start + 1..i], 16) {
                        Ok(v) if i - start == 7 => Tok::Color([(v >> 16) as u8, (v >> 8) as u8, v as u8]),
                        _ => {
                            self.problem(start, "A color has six digits, for example #ff8800.");
                            Tok::Color([0; 3])
                        }
                    }
                }
                c if c.is_ascii_digit() || c == '.' => {
                    i = run(start, |b| b.is_ascii_alphanumeric() || *b == b'.');
                    match s[start..i].parse::<f32>() {
                        Ok(v) if s[start..i].bytes().all(|b| b.is_ascii_digit() || b == b'.') => Tok::Num(v),
                        _ => {
                            self.problem(start, format!("\"{}\" is not a number.", &s[start..i]));
                            Tok::Num(0.0)
                        }
                    }
                }
                c if c.is_ascii_alphabetic() || c == '_' => {
                    i = run(start, |b| b.is_ascii_alphanumeric() || *b == b'_');
                    // The virtual machine does not distinguish capital letters.
                    Tok::Name(s[start..i].to_ascii_lowercase())
                }
                '+' | '-' | '*' | '/' | '(' | ')' | '[' | ']' | ',' | ';' | '=' => Tok::Sym(c),
                _ => {
                    self.problem(start, format!("The character \"{c}\" has no meaning here."));
                    self.blank(start, i);
                    continue;
                }
            };
            self.tokens.push(Token { tok, at: start });
        }
        self.tokens.push(Token { tok: Tok::End, at: s.trim_end().len() });
    }

    fn peek(&self) -> &Tok {
        &self.tokens[self.i.min(self.tokens.len() - 1)].tok
    }

    fn at(&self) -> usize {
        self.tokens[self.i.min(self.tokens.len() - 1)].at
    }

    fn next(&mut self) -> Tok {
        let t = self.peek().clone();
        self.i = (self.i + 1).min(self.tokens.len() - 1);
        t
    }

    fn eat(&mut self, c: char) -> bool {
        let hit = *self.peek() == Tok::Sym(c);
        if hit {
            self.next();
        }
        hit
    }

    /// The position for a missing character: directly after the last token.
    fn after_last(&self) -> usize {
        let start = self.i.checked_sub(1).map_or(0, |i| self.tokens[i].at);
        let rest = &self.source[start..self.at().max(start)];
        start + rest.split("//").next().unwrap_or("").trim_end().len()
    }

    fn expect(&mut self, c: char, what: &str) -> Option<()> {
        if self.eat(c) {
            return Some(());
        }
        self.problem(self.after_last(), format!("Add \"{c}\" {what}."));
        None
    }

    /// One problem for each statement. The next statement starts after the semicolon.
    fn program(&mut self) {
        while *self.peek() != Tok::End {
            let start = self.at();
            let param = *self.peek() == Tok::Name("param".into());
            let ok = if param { self.param() } else { self.statement() };
            if ok.is_none() {
                while !matches!(self.peek(), Tok::Sym(';') | Tok::End) {
                    self.next();
                }
                self.eat(';');
            }
            if param {
                let end = self.at().min(self.body.len());
                self.blank(start, end);
            }
        }
        if self.problems.is_empty() && !self.body.contains(&b'=') {
            self.problem(self.source.len(), "The shader has no statement. Write for example r = r * 1.2;");
        }
    }

    fn statement(&mut self) -> Option<()> {
        let at = self.at();
        let Tok::Name(name) = self.next() else {
            self.problem(at, "A statement starts with a name, for example r = r * 1.2;");
            return None;
        };
        self.expect('=', &format!("after \"{name}\""))?;
        self.sum()?;
        if *self.peek() != Tok::End {
            self.expect(';', "at the end of the statement")?;
        }
        if !self.names.contains(&name) {
            self.names.push(name);
        }
        Some(())
    }

    /// `param float amount = 0.5 [0, 1] "Amount";`
    fn param(&mut self) -> Option<()> {
        self.next();
        let at = self.at();
        let Tok::Name(kind) = self.next() else {
            self.problem(at, "Write the type of the parameter: float, int, bool or color.");
            return None;
        };
        let name_at = self.at();
        let Tok::Name(key) = self.next() else {
            self.problem(name_at, "Write the name of the parameter after its type.");
            return None;
        };
        if self.names.contains(&key) || self.controls.iter().any(|c| c.key == key) {
            self.problem(name_at, format!("The name \"{key}\" exists already."));
            return None;
        }
        self.expect('=', "and a start value")?;
        let value_at = self.at();
        let minus = self.eat('-');
        let value = self.next();
        let (mut min, mut max) = (0.0, 1.0);
        if self.eat('[') {
            min = self.constant()?;
            self.expect(',', "between the smallest and the largest value")?;
            max = self.constant()?;
            self.expect(']', "after the range")?;
        }
        let label = match self.peek().clone() {
            Tok::Text(t) => {
                self.next();
                t
            }
            _ => crate::panels::ai::words(&key),
        };
        let kind = match (kind.as_str(), value) {
            ("float" | "int", Tok::Num(v)) => {
                let v = if minus { -v } else { v };
                if min >= max || v < min || v > max {
                    self.problem(value_at, format!("The start value {v} must be between {min} and {max}."));
                    return None;
                }
                Kind::Number { min, max, default: v, whole: kind == "int", unit: "" }
            }
            ("bool", Tok::Name(v)) if v == "true" || v == "false" => Kind::Switch { default: v == "true" },
            ("color", Tok::Color(c)) => {
                self.names.extend(["r", "g", "b"].map(|p| format!("{key}_{p}")));
                Kind::Color { default: c }
            }
            ("float" | "int" | "bool" | "color", _) => {
                self.problem(value_at, format!("This start value does not fit to the type {kind}."));
                return None;
            }
            _ => {
                self.problem(at, format!("The type \"{kind}\" does not exist. Use float, int, bool or color."));
                return None;
            }
        };
        self.expect(';', "at the end of the parameter")?;
        if !matches!(kind, Kind::Color { .. }) {
            self.names.push(key.clone());
        }
        self.controls.push(Control { key, label, kind });
        Some(())
    }

    fn constant(&mut self) -> Option<f32> {
        let at = self.at();
        let minus = self.eat('-');
        match self.next() {
            Tok::Num(v) => Some(if minus { -v } else { v }),
            _ => {
                self.problem(at, "Write a number here.");
                None
            }
        }
    }

    fn sum(&mut self) -> Option<()> {
        self.product()?;
        while self.eat('+') || self.eat('-') {
            self.product()?;
        }
        Some(())
    }

    fn product(&mut self) -> Option<()> {
        self.value()?;
        while self.eat('*') || self.eat('/') {
            self.value()?;
        }
        Some(())
    }

    fn value(&mut self) -> Option<()> {
        self.depth += 1;
        let result = if self.depth > MAX_DEPTH {
            self.problem(self.at(), "Too many brackets inside each other.");
            None
        } else {
            self.value_inside()
        };
        self.depth -= 1;
        result
    }

    fn value_inside(&mut self) -> Option<()> {
        let at = self.at();
        match self.peek().clone() {
            Tok::Sym('-') => {
                self.next();
                self.value()
            }
            Tok::Sym('(') => {
                self.next();
                self.sum()?;
                self.expect(')', "to close the bracket")
            }
            Tok::Num(_) => {
                self.next();
                Some(())
            }
            Tok::Name(name) => {
                self.next();
                if *self.peek() == Tok::Sym('(') { self.call(&name, at) } else { self.name(&name, at) }
            }
            Tok::End => {
                self.problem(self.after_last(), "A value is missing here.");
                None
            }
            _ => {
                self.problem(at, "Write a number, a name or a function here.");
                None
            }
        }
    }

    fn name(&mut self, name: &str, at: usize) -> Option<()> {
        if self.names.iter().any(|n| n == name) {
            return Some(());
        }
        let text = if FUNCTIONS.iter().any(|f| f.0 == name) {
            format!("\"{name}\" is a function. Write its value in brackets, for example {name}(r).")
        } else if self.controls.iter().any(|c| c.key == name) {
            format!("\"{name}\" is a color. Use {name}_r, {name}_g or {name}_b.")
        } else {
            format!("The name \"{name}\" does not exist. Give it a value before you use it.")
        };
        self.problem(at, text);
        None
    }

    fn call(&mut self, name: &str, at: usize) -> Option<()> {
        self.next();
        let Some((_, want)) = FUNCTIONS.iter().find(|f| f.0 == name) else {
            let list = FUNCTIONS.map(|f| f.0).join(", ");
            self.problem(at, format!("The function \"{name}\" does not exist. Functions: {list}."));
            return None;
        };
        let mut count = 0;
        while *self.peek() != Tok::Sym(')') {
            self.sum()?;
            count += 1;
            if !self.eat(',') {
                break;
            }
        }
        self.expect(')', &format!("after the values of {name}"))?;
        if count != *want {
            self.problem(at, format!("{name} needs {want} {}, but it has {count}.", if *want == 1 { "value" } else { "values" }));
            return None;
        }
        Some(())
    }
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
    preview: bool,
    /// The time of the last preview, and when it ended.
    cost: Duration,
    ended: Option<Instant>,
    /// A problem of the engine that the compiler did not find.
    failed: Option<String>,
}

pub fn open(st: &mut AppState) {
    // The first start shows the first example. Later, the editor continues with the last text.
    let (name, code) = st.panels.plugins.draft.clone().unwrap_or_else(|| (TEMPLATES[0].0.to_string(), TEMPLATES[0].1.to_string()));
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
        preview: true,
        cost: Duration::ZERO,
        ended: None,
        failed: None,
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
        let Ok(shader) = compile(&self.source()) else {
            st.preview_reset();
            return;
        };
        if !self.preview {
            st.preview_cancel();
            return;
        }
        let (id, params) = shader.command(&self.values);
        let start = Instant::now();
        if let Err(e) = st.preview(id, &params) {
            st.preview_reset();
            self.failed = Some(e);
        }
        self.cost = start.elapsed();
        self.ended = Some(Instant::now());
    }

    fn package(&self) -> Package {
        Package { name: self.name.clone(), version: "1.0".into(), author: "You".into(), help: first_comment(&self.lines), source: self.source(), values: self.values.clone() }
    }

    // ---- View ----

    fn code(&self, ui: &Ui, problems: &[Problem]) -> El {
        let t = ui.t;
        let mut list = col().w(W).py(4.0);
        let typing = ui.is_typing(LINE);
        for (i, line) in self.lines.iter().enumerate() {
            let problem = problems.iter().find(|p| p.line == i + 1);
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
                        .child(ui.input("typing-input", &ui.s.controls.typing_edit.0, "", W - GUTTER - 64.0, |st: &mut AppState| &mut st.controls.typing_edit.0))
                        .child(ui.spacer())
                        .child(if self.lines.len() > 1 { remove.on_press(move |st: &mut AppState| remove_line(st, i)) } else { remove })
                        .child(el().w(4.0)),
                );
                continue;
            }
            let room = ((W - GUTTER - 8.0) / CHAR_W) as usize;
            let shown = if line.chars().count() > room { line.chars().take(room - 1).chain(std::iter::once('…')).collect() } else { line.clone() };
            let ink = if line.trim_start().starts_with("//") { t.text3 } else { t.text };
            let mut content = row().w(W - GUTTER).h(LINE_H).items_center().child(text(shown).font(TY_CODE).color(ink));
            if let Some(p) = problem {
                let x = (p.column - 1).min(room) as f32 * CHAR_W;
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
        el().key("shader-code").w(W).h(CODE_H).radius(size::R_BUTTON).fill(t.stage).border(1.0, t.line_strong).scroll(scroll()).child(list)
    }

    fn status(&self, ui: &Ui, problems: &[Problem]) -> El {
        let t = ui.t;
        let Some(p) = problems.first() else {
            if let Some(e) = &self.failed {
                return row().w(W).gap(8.0).child(ui.icon(&icons::WARNING, 14.0, t.danger)).child(ui.paragraph(e.as_str(), W - 24.0));
            }
            let time = if self.ended.is_some() && self.preview { format!("No problems. The last run needed {} ms.", self.cost.as_millis().max(1)) } else { "No problems.".into() };
            return row().w(W).h(20.0).gap(8.0).items_center().child(ui.icon(&icons::CHECK, 14.0, t.ok)).child(ui.hint(time));
        };
        let line = p.line - 1;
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
            .child(ui.icon(&icons::WARNING, 14.0, t.danger))
            .child(
                col()
                    .w(W - 24.0)
                    .gap(2.0)
                    .child(row().child(text(place).font(TY_MED).color(t.danger)).child(text(more).font(TY).color(t.text3)))
                    .child(ui.paragraph(p.text.as_str(), W - 24.0)),
            )
    }
}

fn first_comment(lines: &[String]) -> String {
    lines.iter().find_map(|l| l.trim().strip_prefix("//")).map_or(String::new(), |l| l.trim().to_string())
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
    st.pick_file(|st, path| {
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        match plugins::read(st, &path) {
            Ok(p) => with(st, |d, st| {
                d.replace(st, if p.name.is_empty() { &name } else { &p.name }, &p.source);
                d.values = p.values;
            }),
            Err(e) => st.error(e),
        }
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
        let (list, problems) = match compile(&source) {
            Ok(s) => (s.controls, Vec::new()),
            Err(p) => (Vec::new(), p),
        };
        let names: Vec<String> = TEMPLATES.iter().map(|x| x.0.to_string()).collect();
        let current = TEMPLATES.iter().position(|x| x.1 == source);
        let undo = ui.icon_btn("shader-undo", &icons::UNDO, "Undo the last change of the text", Look::enabled(!self.before.is_empty()));
        let undo = if self.before.is_empty() { undo } else { undo.on_press(|st: &mut AppState| with(st, |d, st| d.undo(st))) };
        let keep = ui.icon_btn("shader-save", &icons::PLUGIN, "Save as plug-in", Look::enabled(problems.is_empty()));
        let bar = row()
            .w(W)
            .gap(4.0)
            .child(el().w(W - 3.0 * 28.0).child(row().h(28.0).items_center().child(text_field(ui, "shader-name", &self.name, 220.0, |st, v| {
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
        let examples = ui.select_inline("shader-templates", &names, current, W, |st, i| with(st, |d, st| d.replace(st, TEMPLATES[i].0, TEMPLATES[i].1)));
        let mut out = col().w(W).gap(8.0).child(bar).child(col().w(W).gap(4.0).child(ui.hint("Start from an example")).child(examples)).child(self.code(ui, &problems)).child(self.status(ui, &problems));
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
        compile(&self.source_now(st)).is_ok()
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        self.leave_line(st);
        let shader = match compile(&self.source()) {
            Ok(s) => s,
            Err(p) => {
                st.error(format!("Line {}, column {}: {}", p[0].line, p[0].column, p[0].text));
                return false;
            }
        };
        let (id, params) = shader.command(&self.values);
        match st.preview_commit(id, &params) {
            Ok(_) => {
                st.panels.plugins.draft = Some((self.name.clone(), self.source()));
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
    let mut package = None;
    with(st, |d, _| package = Some(d.package()));
    if let Some(p) = package {
        plugins::install(st, p);
    }
}

// ---- Scenes and tests ----

/// The states of the window for screenshots.
pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![
        ("shader-editor", |s| {
            s.select_layer(0);
            open_source(s, TEMPLATES[0].0, TEMPLATES[0].1, Values::new());
        }),
        ("shader-editor-error", |s| {
            s.select_layer(0);
            let source = TEMPLATES[3].1.replace("pow(d, 2)", "pow(d)").replace("dy = y - 0.5;", "dy = y - 0.5");
            open_source(s, "Vignette", &source, Values::new());
        }),
        ("shader-editor-typing", |s| {
            s.select_layer(0);
            open_source(s, TEMPLATES[4].0, TEMPLATES[4].1, Values::new());
            edit_line(s, 4);
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(st: &AppState) -> &Editor {
        st.dialog_ref::<Editor>().expect("the editor is open")
    }

    fn started() -> AppState {
        let mut s = AppState::new(true);
        s.select_layer(0);
        open_source(&mut s, TEMPLATES[0].0, TEMPLATES[0].1, Values::new());
        s
    }

    #[test]
    fn the_examples_compile_and_change_the_picture() {
        for (name, source) in TEMPLATES {
            let shader = compile(source).unwrap_or_else(|p| panic!("{name}: {p:?}"));
            assert_eq!(name == "Empty", shader.controls.is_empty(), "{name}");
            let mut s = AppState::new(true);
            s.select_layer(0);
            let before = s.session().doc.layers[0].pixels.data.clone();
            let (id, params) = shader.command(&Values::new());
            s.session_mut().dispatch(id, &params).unwrap();
            assert_eq!(name == "Empty", s.session().doc.layers[0].pixels.data == before, "{name}");
        }
    }

    #[test]
    fn a_problem_has_its_line_and_column() {
        for (source, line, column, part) in [
            ("r = r * 1.2\ng = g;", 1, 12, "\";\""),
            ("r = r;\ng = gg;", 2, 5, "gg"),
            ("r = clamp(r, 0);", 1, 5, "3 values"),
            ("r = blur(r);", 1, 5, "does not exist"),
            ("r = (r * 2;", 1, 11, "bracket"),
            ("r = 1.2.3;", 1, 5, "not a number"),
            ("// ä\nr = r € 2;", 2, 7, "€"),
            ("param float a = 5 [0, 1];\nr = a;", 1, 17, "between"),
            ("param vec5 a = 5;\nr = r;", 1, 7, "vec5"),
            ("r = ;", 1, 5, "Write a number"),
            ("r =", 1, 4, "missing"),
            ("", 1, 1, "no statement"),
        ] {
            let p = compile(source).expect_err(source);
            assert_eq!((p[0].line, p[0].column), (line, column), "{source}: {p:?}");
            assert!(p[0].text.contains(part), "{source}: {p:?}");
        }
        let two = compile("r = q;\ng = g;\nb = (b;").unwrap_err();
        assert_eq!(two.iter().map(|p| p.line).collect::<Vec<_>>(), [1, 3], "one run reports both");
    }

    #[test]
    fn any_text_gives_a_result_and_no_crash() {
        let text = TEMPLATES[4].1;
        for end in (0..=text.len()).filter(|i| text.is_char_boundary(*i)) {
            let _ = compile(&text[..end]);
        }
        for bad in ["(".repeat(5000), "-".repeat(5000), "\"ä".into(), "#12".into(), "param".into(), "param color c = ".into(), "ÄÖ🙂".into(), "r=[".into()] {
            assert!(compile(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn apply_makes_one_undo_step_and_cancel_changes_nothing() {
        let mut s = started();
        let steps = s.session().past.len();
        s.cancel_dialog();
        let original = s.session().doc.layers[0].pixels.data.clone();
        assert_eq!(s.session().past.len(), steps - 1, "the preview step is gone");

        let mut s = started();
        assert_ne!(s.session().doc.layers[0].pixels.data, original, "the preview is visible");
        assert!(s.confirm_dialog());
        assert!(s.dialog.is_none());
        assert_eq!(s.session().past.len(), steps);
        assert_ne!(s.session().doc.layers[0].pixels.data, original);
        s.cmd("edit.undo");
        assert_eq!(s.session().doc.layers[0].pixels.data, original);
        // The text stays for the next time.
        open(&mut s);
        assert_eq!(editor(&s).source(), TEMPLATES[0].1);
    }

    #[test]
    fn enter_adds_a_line_and_the_main_button_does_not() {
        let mut s = started();
        let count = editor(&s).lines.len();
        edit_line(&mut s, 0);
        s.controls.typing_edit.0.text = "// New text".into();
        s.commit_typing();
        assert_eq!(editor(&s).lines[0], "// New text");
        assert_eq!(editor(&s).lines.len(), count + 1);
        assert!(s.controls.typing.is_some(), "the new line is a field");
        s.controls.typing_edit.0.text = "a = 1;".into();
        s.commit_typing();
        assert_eq!(editor(&s).lines[1], "a = 1;");
        // The main button uses the text and removes the empty line that Enter would add.
        assert!(s.confirm_dialog());
        assert_eq!(s.panels.plugins.draft.as_ref().unwrap().1.lines().count(), count + 1);
    }

    #[test]
    fn a_shader_with_a_problem_keeps_the_editor_open() {
        let mut s = started();
        edit_line(&mut s, 4);
        s.controls.typing_edit.0.text = "r = q;".into();
        assert!(!editor(&s).can_confirm(&s));
        s.confirm_dialog();
        assert!(s.dialog.is_some());
        assert!(s.visible_toasts().any(|(_, t)| t.text.contains("Line 5, column 5")));
        s.with_dialog(|d: &mut Editor, st| d.undo(st));
        assert!(editor(&s).can_confirm(&s));
    }

    #[test]
    fn a_setting_changes_the_result() {
        let shader = compile(TEMPLATES[0].1).unwrap();
        let mut v = Values::new();
        v.insert("amount".into(), json!(1.0));
        let (_, a) = shader.command(&v);
        let (_, b) = shader.command(&Values::new());
        assert!(a["code"].as_str().unwrap().starts_with("amount = 1.00000;"));
        assert_ne!(a, b);
    }

    #[test]
    fn long_texts_from_the_clipboard_become_lines() {
        let mut s = started();
        edit_line(&mut s, 0);
        s.controls.typing_edit.0.text = "// one\n// two\r\n// three".into();
        s.commit_typing();
        assert_eq!(&editor(&s).lines[..3], ["// one", "// two", "// three"]);
    }
}
