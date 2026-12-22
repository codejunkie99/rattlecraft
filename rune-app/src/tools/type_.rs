//! Type layers. A person types on the picture: the keys go to the text at the caret, and the layer changes at once.

use rattlecraft_engine::text_engine::{TextAlign, TypeFont, TypeLayerSpec};
use rune::{El, Key, KeyEvent, LineCap, Shape};

use super::{StageInput, Tool, handles, input::key_name};
use crate::app::AppState;
use crate::dialogs::color_picker::{self, Target};
use crate::geometry::{Rect, ViewXform};
use crate::layers;
use crate::ui::kit::{Edit, alpha};
use crate::ui::tokens::rgb;
use crate::ui::{Bar, Button, Look, Num, Ui, icons, measure};

pub const FONTS: [TypeFont; 4] = [TypeFont::InterRegular, TypeFont::InterMedium, TypeFont::InterSemiBold, TypeFont::JetBrainsMono];
pub const ALIGN: [TextAlign; 3] = [TextAlign::Left, TextAlign::Center, TextAlign::Right];

/// The text that a person types now.
struct Typing {
    layer: u32,
    /// Position in characters.
    caret: usize,
    /// The other end of the selected text. It is the same as the caret if nothing is selected.
    anchor: usize,
}

pub struct State {
    pub font: TypeFont,
    pub size: f32,
    pub align: TextAlign,
    typing: Option<Typing>,
}

impl Default for State {
    fn default() -> Self {
        Self { font: TypeFont::InterSemiBold, size: 64.0, align: TextAlign::Left, typing: None }
    }
}

impl AppState {
    /// The text of the active layer, if it is a type layer.
    pub fn active_type(&self) -> Option<(u32, &TypeLayerSpec)> {
        let id = self.active_layer_id()?;
        self.session().type_specs.get(&id).map(|s| (id, s))
    }

    /// Changes the text style of the active type layer, or the style for new layers.
    pub fn edit_type(&mut self, label: &str, phase: Edit, change: impl Fn(&mut TypeLayerSpec)) {
        let Some((id, spec)) = self.active_type().map(|(id, s)| (id, s.clone())) else {
            let mut spec = TypeLayerSpec { font: self.tools.type_.font, size_px: self.tools.type_.size, align: self.tools.type_.align, ..Default::default() };
            change(&mut spec);
            let o = &mut self.tools.type_;
            (o.font, o.size, o.align) = (spec.font, spec.size_px, spec.align);
            return;
        };
        let mut new = spec.clone();
        change(&mut new);
        let changed = !same(&spec, &new);
        self.edit(label, phase, changed, |s| {
            s.type_specs.insert(id, new);
            s.rerasterize_type_layer(id);
        });
    }

    pub fn is_typing_text(&self) -> bool {
        self.tools.type_.typing.is_some()
    }
}

fn same(a: &TypeLayerSpec, b: &TypeLayerSpec) -> bool {
    a.text == b.text && a.font == b.font && a.size_px == b.size_px && a.color == b.color && (a.x, a.y) == (b.x, b.y) && a.line_height == b.line_height && a.tracking == b.tracking && a.align == b.align
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    // While a person types, a drag on the text selects a part of it.
    if let Some(t) = &st.tools.type_.typing
        && let Some(spec) = st.session().type_specs.get(&t.layer)
        && !spec.text.is_empty()
        && text_box(spec, 0.0).inset(-6.0 / e.xf.zoom).contains(e.start)
    {
        let caret = caret_at(spec, e.doc);
        // Shift and a press select the text from the caret to the pointer.
        let extend = st.tools.keys.press.shift;
        if let Some(t) = &mut st.tools.type_.typing {
            t.caret = caret;
            if e.down() && !extend {
                t.anchor = caret;
            }
        }
        return;
    }
    if !e.up() || e.cancelled {
        return;
    }
    // A press on a type layer continues its text.
    let doc = &st.session().doc;
    let hit = doc.layers.iter().enumerate().rev().find(|(_, l)| {
        l.flags.visible && st.session().type_specs.contains_key(&l.id) && layers::bounds(doc, l.id).is_some_and(|r| r.inset(-6.0).contains(e.doc))
    });
    if let Some((i, id)) = hit.map(|(i, l)| (i, l.id)) {
        finish(st);
        st.select_layer(i);
        let caret = caret_at(&st.session().type_specs[&id], e.doc);
        st.session_mut().push_history("Edit Type");
        st.tools.type_.typing = Some(Typing { layer: id, caret, anchor: caret });
        return;
    }
    if finish(st) {
        return;
    }
    let o = &st.tools.type_;
    let (font, size, align) = (o.font, o.size, o.align);
    let p = e.pixel();
    let id = st.session_mut().add_type_layer(String::new(), p[0], p[1] - (size * 0.8) as i32, size);
    let s = st.session_mut();
    if let Some(spec) = s.type_specs.get_mut(&id) {
        (spec.font, spec.align) = (font, align);
    }
    if let Some(i) = s.doc.find_layer_index(id) {
        s.doc.layers[i].name = b"Type".to_vec();
    }
    if tool == Tool::VerticalType {
        st.info("The text runs from left to right until the typography area is active.");
    }
    st.tools.type_.typing = Some(Typing { layer: id, caret: 0, anchor: 0 });
    st.touch();
}

/// Ends the typing. A new layer without text goes away.
pub fn finish(st: &mut AppState) -> bool {
    let Some(t) = st.tools.type_.typing.take() else { return false };
    let empty = st.session().type_specs.get(&t.layer).is_some_and(|s| s.text.is_empty());
    if empty {
        st.session_mut().cancel_step();
    }
    st.touch();
    true
}

/// A key while a person types on the picture. The result is false if the key has no meaning for the text.
pub fn key(st: &mut AppState, ev: &KeyEvent) -> bool {
    let Some(t) = &st.tools.type_.typing else { return false };
    let (id, mut caret, mut anchor) = (t.layer, t.caret, t.anchor);
    let Some(spec) = st.session().type_specs.get(&id) else {
        st.tools.type_.typing = None;
        return false;
    };
    let mut text: Vec<char> = spec.text.chars().collect();
    (caret, anchor) = (caret.min(text.len()), anchor.min(text.len()));
    // The selected text is from `a` to `b`. A new letter replaces it.
    let (a, b) = (caret.min(anchor), caret.max(anchor));
    let command = ev.mods.cmd || ev.mods.ctrl;
    let mut extend = false;
    let mut changed = false;
    match &ev.key {
        Key::Escape => return finish(st),
        Key::Enter if command => return finish(st),
        Key::Enter => {
            text.splice(a..b, ['\n']);
            (caret, changed) = (a + 1, true);
        }
        Key::Backspace => {
            let from = if a == b { a.saturating_sub(1) } else { a };
            text.drain(from..b);
            (caret, changed) = (from, from < b);
        }
        Key::Text(s) if command => {
            if !s.eq_ignore_ascii_case("a") {
                return false;
            }
            (anchor, caret, extend) = (0, text.len(), true);
        }
        Key::Text(s) => {
            let new: Vec<char> = s.chars().filter(|c| !c.is_control()).collect();
            if !new.is_empty() {
                (caret, changed) = (a + new.len(), true);
                text.splice(a..b, new);
            }
        }
        other => {
            let name = key_name(other).unwrap_or_default();
            let line_start = text[..caret].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
            let line_end = text[caret..].iter().position(|c| *c == '\n').map_or(text.len(), |i| caret + i);
            extend = ev.mods.shift;
            match name.as_str() {
                "left" if a < b && !extend => caret = a,
                "right" if a < b && !extend => caret = b,
                "left" => caret = caret.saturating_sub(1),
                "right" => caret = (caret + 1).min(text.len()),
                "up" | "down" => {
                    let column = caret - line_start;
                    if name == "up" {
                        if line_start == 0 {
                            caret = 0;
                        } else {
                            let start = text[..line_start - 1].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
                            caret = (start + column).min(line_start - 1);
                        }
                    } else if line_end == text.len() {
                        caret = text.len();
                    } else {
                        let end = text[line_end + 1..].iter().position(|c| *c == '\n').map_or(text.len(), |i| line_end + 1 + i);
                        caret = (line_end + 1 + column).min(end);
                    }
                }
                "home" => caret = line_start,
                "end" => caret = line_end,
                "delete" => {
                    let to = if a == b { (b + 1).min(text.len()) } else { b };
                    text.drain(a..to);
                    (caret, changed, extend) = (a, a < to, false);
                }
                _ => return false,
            }
        }
    }
    if let Some(t) = &mut st.tools.type_.typing {
        t.caret = caret;
        t.anchor = if extend { anchor } else { caret };
    }
    if changed {
        let s = st.session_mut();
        if let Some(spec) = s.type_specs.get_mut(&id) {
            spec.text = text.into_iter().collect();
        }
        s.rerasterize_type_layer(id);
        st.touch();
    }
    true
}

fn advance(spec: &TypeLayerSpec, line: &str) -> f32 {
    let weight = match spec.font {
        TypeFont::InterRegular => 400.0,
        TypeFont::InterMedium => 500.0,
        TypeFont::InterSemiBold => 600.0,
        TypeFont::JetBrainsMono => return line.chars().count() as f32 * (spec.size_px * 0.6 + spec.tracking),
    };
    measure::width(line, spec.size_px, weight) + line.chars().count() as f32 * spec.tracking
}

fn line_step(spec: &TypeLayerSpec) -> f32 {
    (spec.size_px * spec.line_height.clamp(0.8, 3.0)).round()
}

fn line_left(spec: &TypeLayerSpec, line: &str) -> f32 {
    let w = advance(spec, line);
    spec.x as f32
        - match spec.align {
            TextAlign::Left => 0.0,
            TextAlign::Center => w * 0.5,
            TextAlign::Right => w,
        }
}

/// The box around all lines of a text, with a smallest width.
fn text_box(spec: &TypeLayerSpec, smallest: f32) -> Rect {
    let rows = spec.text.split('\n').count() as f32;
    let widest = spec.text.split('\n').map(|l| advance(spec, l)).fold(smallest, f32::max);
    let left = spec.text.split('\n').map(|l| line_left(spec, l)).fold(f32::MAX, f32::min);
    Rect::new(left, spec.y as f32, widest, rows * line_step(spec))
}

/// The parts of the lines between two positions in the text: the center of the left edge, and the width.
fn selected_parts(spec: &TypeLayerSpec, a: usize, b: usize) -> Vec<([f32; 2], f32)> {
    let mut start = 0;
    let mut out = Vec::new();
    for (row, line) in spec.text.split('\n').enumerate() {
        let n = line.chars().count();
        let (from, to) = (a.max(start), b.min(start + n));
        // A selected line end is a narrow bar, so that empty lines are visible too.
        let end = if b > start + n && a <= start + n { spec.size_px * 0.25 } else { 0.0 };
        if from <= to && (from < to || end > 0.0) {
            let x = |k: usize| line_left(spec, line) + advance(spec, &line.chars().take(k - start).collect::<String>());
            out.push(([x(from), spec.y as f32 + row as f32 * line_step(spec) + spec.size_px * 0.59], x(to) - x(from) + end));
        }
        start += n + 1;
    }
    out
}

/// The document position of the top of the caret, and its height.
fn caret_place(spec: &TypeLayerSpec, caret: usize) -> ([f32; 2], f32) {
    let head: String = spec.text.chars().take(caret).collect();
    let row = head.matches('\n').count();
    let line = spec.text.split('\n').nth(row).unwrap_or("");
    let part = head.rsplit('\n').next().unwrap_or("");
    ([line_left(spec, line) + advance(spec, part), spec.y as f32 + row as f32 * line_step(spec)], spec.size_px * 1.18)
}

/// The caret position that is nearest to a document position.
fn caret_at(spec: &TypeLayerSpec, p: [f32; 2]) -> usize {
    let lines: Vec<&str> = spec.text.split('\n').collect();
    let row = (((p[1] - spec.y as f32) / line_step(spec)).floor().max(0.0) as usize).min(lines.len() - 1);
    let before: usize = lines[..row].iter().map(|l| l.chars().count() + 1).sum();
    let line = lines[row];
    let x = p[0] - line_left(spec, line);
    let n = line.chars().count();
    let at = |k: usize| advance(spec, &line.chars().take(k).collect::<String>());
    let best = (0..=n).min_by(|a, b| (at(*a) - x).abs().total_cmp(&(at(*b) - x).abs())).unwrap_or(n);
    before + best
}

pub fn options(ui: &Ui, _tool: Tool, bar: Bar) -> El {
    let o = &ui.s.tools.type_;
    let session = ui.s.session();
    let (font, size, align, color) = match ui.s.active_type() {
        Some((_, s)) => (s.font, s.size_px, s.align, s.color),
        None => (o.font, o.size, o.align, session.foreground),
    };
    let at = FONTS.iter().position(|f| *f == font).unwrap_or(0);
    let mut bar = bar
        .choice("type-font", "", &FONTS.map(|f| f.label()), at, |st, i| set_once(st, "Font", move |s| s.font = FONTS[i]))
        .num("type-size", "Size", Num::new(size, 6.0, 1296.0, "px").step(1.0, 1).curve(2.0), "1296 px", |st, v, phase| st.edit_type("Font Size", phase, move |s| s.size_px = v))
        .icons(
            "type-align",
            &[(&icons::TEXT_LEFT, "Align left"), (&icons::TEXT_CENTER, "Center"), (&icons::TEXT_RIGHT, "Align right")],
            ALIGN.iter().position(|a| *a == align).unwrap_or(0),
            |st, i| set_once(st, "Align Type", move |s| s.align = ALIGN[i]),
        )
        .color("type-color", "Text color", rgb(color.r, color.g, color.b), |st| color_picker::open(st, Target::Type))
        .icon_button("type-panel", &icons::CHARACTER, "Character panel", Look::Idle, |st| st.show_panel(crate::panels::Panel::Character));
    if o.typing.is_some() {
        bar = bar.sep().button("type-done", "Done", Button::Primary, Look::Idle, |st| {
            finish(st);
        });
    }
    bar.finish()
}

/// One change of the text style with its own undo step.
pub fn set_once(st: &mut AppState, label: &str, change: impl Fn(&mut TypeLayerSpec)) {
    st.edit_type(label, Edit::Begin, &change);
    st.edit_type(label, Edit::Change, &change);
    st.edit_type(label, Edit::End, &change);
}

pub fn overlay(ui: &Ui, _tool: Tool, xf: &ViewXform, mut shape: Shape) -> Shape {
    let Some(t) = &ui.s.tools.type_.typing else { return shape };
    let Some(spec) = ui.s.session().type_specs.get(&t.layer) else { return shape };
    let (top, h) = caret_place(spec, t.caret);
    // The line below the text shows where the layer is while it is empty.
    let q = xf.quad(text_box(spec, 24.0 / xf.zoom).inset(-4.0 / xf.zoom));
    for (p, w) in selected_parts(spec, t.caret.min(t.anchor), t.caret.max(t.anchor)) {
        shape = shape.line(xf.to_stage(p), xf.to_stage([p[0] + w, p[1]]), h * xf.zoom, LineCap::Butt, alpha(ui.t.accent, 0.4));
    }
    let shape = handles::frame(shape, &q, true);
    let (a, b) = (xf.to_stage(top), xf.to_stage([top[0], top[1] + h]));
    shape.line(a, b, 3.0, LineCap::Butt, handles::DARK).line(a, b, 1.5, LineCap::Butt, handles::LIGHT)
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    finish(st)
}

pub fn confirm(st: &mut AppState, _tool: Tool) -> bool {
    finish(st)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    fn press(s: &mut AppState, k: Key) -> bool {
        key(s, &KeyEvent { key: k, mods: Mods::default() })
    }

    fn typing(s: &mut AppState) -> u32 {
        let id = s.session_mut().add_type_layer(String::new(), 40, 40, 32.0);
        s.tools.type_.typing = Some(Typing { layer: id, caret: 0, anchor: 0 });
        id
    }

    #[test]
    fn keys_change_the_text_at_the_caret() {
        let mut s = AppState::new(true);
        let id = typing(&mut s);
        for c in ["R", "a", "x"] {
            assert!(press(&mut s, Key::Text(c.into())));
        }
        press(&mut s, Key::Backspace);
        press(&mut s, Key::Enter);
        press(&mut s, Key::Text("t".into()));
        assert_eq!(s.session().type_specs[&id].text, "Ra\nt");
        assert!(layers::bounds(&s.session().doc, id).is_some(), "the layer has pixels");
        assert!(press(&mut s, Key::Escape));
        assert!(!s.is_typing_text());
        assert!(!press(&mut s, Key::Escape), "nothing to end");
    }

    #[test]
    fn a_new_letter_replaces_the_selected_text() {
        let mut s = AppState::new(true);
        let id = typing(&mut s);
        press(&mut s, Key::Text("one".into()));
        press(&mut s, Key::Enter);
        press(&mut s, Key::Text("two".into()));
        let all = KeyEvent { key: Key::Text("a".into()), mods: Mods { ctrl: true, ..Default::default() } };
        assert!(key(&mut s, &all));
        let parts = selected_parts(&s.session().type_specs[&id], 0, 7);
        assert_eq!(parts.len(), 2, "one bar for each line");
        press(&mut s, Key::Text("x".into()));
        assert_eq!(s.session().type_specs[&id].text, "x");
        key(&mut s, &all);
        press(&mut s, Key::Backspace);
        assert_eq!(s.session().type_specs[&id].text, "");
        assert!(press(&mut s, Key::Backspace), "nothing to remove is no error");
    }

    #[test]
    fn a_drag_on_the_text_selects_letters() {
        let mut s = AppState::new(true);
        s.set_tool(Tool::Type);
        let id = typing(&mut s);
        press(&mut s, Key::Text("Rattle".into()));
        let spec = s.session().type_specs[&id].clone();
        let y = spec.y as f32 + 10.0;
        super::super::simulate(&mut s, &[[spec.x as f32 + 1.0, y], [spec.x as f32 + 900.0, y]]);
        let t = s.tools.type_.typing.as_ref().unwrap();
        assert_eq!((t.anchor, t.caret), (0, 6));
    }

    #[test]
    fn an_empty_text_leaves_no_layer() {
        let mut s = AppState::new(true);
        let n = s.session().doc.layers.len();
        typing(&mut s);
        assert_eq!(s.session().doc.layers.len(), n + 1);
        finish(&mut s);
        assert_eq!(s.session().doc.layers.len(), n);
    }

    #[test]
    fn a_press_puts_the_caret_between_the_nearest_letters() {
        let spec = TypeLayerSpec { text: "wide\nil".into(), x: 0, y: 0, size_px: 100.0, ..Default::default() };
        assert_eq!(caret_at(&spec, [-50.0, 10.0]), 0);
        assert_eq!(caret_at(&spec, [999.0, 10.0]), 4);
        assert_eq!(caret_at(&spec, [999.0, 500.0]), 7);
        let (p, _) = caret_place(&spec, 6);
        assert_eq!(caret_at(&spec, [p[0], p[1] + 20.0]), 6);
    }
}
