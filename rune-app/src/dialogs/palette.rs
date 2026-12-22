//! The command search: commands, tools, panels, layers, documents and recent files in one list.
//!
//! [`search`] is a pure function on prepared texts, so it is fast and tests can check it without a window.

use std::cell::{Ref, RefCell};
use std::path::PathBuf;

use rune::{El, Icon, Key, KeyEvent, TextEdit, Tx, WheelEvent, col, row, text};

use super::path::{edit_of, file_name, key_name, stem, text_field};
use super::preferences::short_folder;
use super::{Dialog, Place};
use crate::app::AppState;
use crate::panels::{Lower, Panel};
use crate::tools::Tool;
use crate::ui::tokens::*;
use crate::ui::{Ui, icons, measure};
use crate::{commands, keymap, layers};

// ---- Search ----

/// The texts of one line of the list in lower case.
pub struct Texts {
    label: String,
    /// The menu, or the kind of the line. A match here counts less.
    detail: String,
    /// False for a command that has no function now.
    works: bool,
}

impl Texts {
    pub fn new(label: &str, detail: &str) -> Self {
        Self { label: label.to_lowercase(), detail: detail.to_lowercase(), works: true }
    }
}

/// How well one word fits a text. A larger number is better. `None` means that the word is not in the text.
fn fit(word: &str, text: &str) -> Option<i32> {
    let mut best = None;
    for (at, _) in text.match_indices(word) {
        let start = !text[..at].ends_with(char::is_alphanumeric);
        let end = !text[at + word.len()..].starts_with(char::is_alphanumeric);
        let score = 50 + if start { 30 } else { 0 } + if at == 0 { 15 } else { 0 } + if start && end { 15 } else { 0 };
        best = best.max(Some(score));
    }
    if best.is_some() {
        return best;
    }
    // Letters in the correct order are enough: "gbl" finds "gaussian blur". Letters at the start of a word count more.
    let (mut score, mut together, mut before) = (0, false, ' ');
    let mut rest = text.chars();
    for w in word.chars() {
        loop {
            let c = rest.next()?;
            let start = !before.is_alphanumeric();
            before = c;
            if c == w {
                score += if start {
                    8
                } else if together {
                    4
                } else {
                    0
                };
                together = true;
                break;
            }
            together = false;
        }
    }
    // Letters that are only somewhere in the text are not a useful result.
    (score >= 4 * word.chars().count() as i32).then_some(score.min(40))
}

/// The lines that fit all words of the query, the best first. Lines with the same result keep their order. An empty query
/// gives all lines.
pub fn search(query: &str, items: &[Texts]) -> Vec<usize> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return (0..items.len()).collect();
    }
    let mut found: Vec<(bool, i32, usize)> = Vec::new();
    'items: for (i, t) in items.iter().enumerate() {
        let mut sum = 0;
        for w in &words {
            let label = fit(w, &t.label).map(|s| s * 2);
            let detail = t.detail.contains(w).then_some(30);
            let Some(s) = label.max(detail) else { continue 'items };
            sum += s;
        }
        if t.label == query.trim() {
            sum += 100;
        }
        // Of two equal results, the shorter name is nearer to the query.
        // A command that does not work now comes last, except if the query is its name.
        found.push((!t.works && t.label != query.trim(), (t.label.len() as i32).min(80) - sum * 4, i));
    }
    found.sort_unstable();
    found.into_iter().map(|f| f.2).collect()
}

// ---- Lines ----

#[derive(Clone)]
enum Target {
    Command(&'static str),
    Tool(Tool),
    Panel(Panel),
    Lower(Lower),
    Layer(usize),
    Document(usize),
    File(PathBuf),
}

struct Item {
    target: Target,
    label: String,
    detail: String,
    keys: String,
    icon: &'static Icon,
}

fn command_icon(id: &str) -> &'static Icon {
    let part = id.split('.').next().unwrap_or("");
    match (part, id) {
        (_, "edit.undo") => &icons::UNDO,
        (_, "edit.redo") => &icons::REDO,
        (_, "file.print") => &icons::PRINT,
        (_, "file.save" | "file.saveAs") => &icons::SAVE,
        (_, "file.new") => &icons::PLUS,
        _ if id.starts_with("file.export") => &icons::EXPORT,
        _ if id.contains("adjustment") => &icons::ADJUSTMENTS,
        ("file", _) => &icons::FOLDER,
        ("image", _) => &icons::IMAGE,
        ("layer", _) => &icons::LAYERS,
        ("select", _) => &icons::RECT,
        ("type", _) => &icons::TYPE,
        ("view", _) => &icons::EYE,
        ("filter", _) => &icons::SLIDERS,
        ("window", _) => &icons::PROPERTIES,
        _ => &icons::MORE,
    }
}

/// All lines, the last used commands first.
fn items(st: &AppState) -> Vec<Item> {
    let mut out = Vec::new();
    let command = |c: &'static rattlecraft_engine::session::CommandSpec| Item {
        target: Target::Command(c.id),
        label: c.label.to_string(),
        detail: c.menu.replace('/', " › "),
        keys: keymap::shortcut(c.id).unwrap_or_default(),
        icon: command_icon(c.id),
    };
    let recent = &st.settings.commands;
    out.extend(recent.iter().filter_map(|id| commands::spec(id)).map(command));
    out.extend(commands::all().filter(|c| c.id != "edit.search" && !recent.iter().any(|r| r == c.id)).map(command));
    let mut add = |target, label: String, detail: String, keys: &str, icon| out.push(Item { target, label, detail, keys: keys.to_string(), icon });
    if !st.home {
        for t in Tool::all() {
            add(Target::Tool(t), t.name().to_string(), "Tool".into(), t.key(), t.icon());
        }
        for &p in Panel::ALL {
            add(Target::Panel(p), p.name().to_string(), "Panel".into(), "", p.icon());
        }
        for &l in Lower::ALL {
            add(Target::Lower(l), l.name().to_string(), "Panel".into(), "", &icons::LAYERS);
        }
        for (i, l) in st.session().doc.layers.iter().enumerate().rev() {
            add(Target::Layer(i), layers::name(l), format!("{}, layer of this document", layers::kind_label(l)), "", layers::kind_icon(l));
        }
        for (i, d) in st.docs.iter().enumerate() {
            if i != st.active {
                add(Target::Document(i), stem(&d.session.title), "Open document".into(), "", &icons::IMAGE);
            }
        }
    }
    for p in &st.recent {
        let folder = p.parent().map(short_folder).unwrap_or_default();
        add(Target::File(p.clone()), file_name(p), format!("Recent file in {folder}"), "", &icons::FOLDER);
    }
    out
}

/// Why a command does not work now. `None` means that it works.
pub fn why_not(st: &AppState, id: &str) -> Option<&'static str> {
    if commands::enabled(st, id) {
        return None;
    }
    Some(if st.home {
        "Open a document first"
    } else if id == "edit.redo" {
        "There is no step to redo"
    } else if id == "edit.undo" || id == "edit.toggleLastState" {
        "There is no step to undo"
    } else if id == "file.revert" {
        "The document has no file yet"
    } else if id.contains("layerStyle.paste") {
        "Copy a layer style first"
    } else if id.contains("paste") {
        "The clipboard is empty"
    } else if id.starts_with("select.") || id.ends_with("hideSelection") || id.ends_with("contentAwareFill") {
        "Needs a selection"
    } else if id.contains("layerMask") {
        "The layer has no mask"
    } else if id.contains("ath") {
        "Needs a path"
    } else if id.contains("Forward") || id.contains("Front") {
        "The layer is at the top already"
    } else if id.contains("mergeDown") || id.contains("Back") {
        "There is no layer below"
    } else {
        "Not possible with this layer"
    })
}

// ---- Window ----

const W: f32 = 620.0;
const ROWS: usize = 10;
const ROW: f32 = 36.0;
const TOP: f32 = 52.0;

pub struct Palette {
    query: TextEdit,
    items: Vec<Item>,
    texts: Vec<Texts>,
    /// The result, and the query that it belongs to. The text field changes the query without a call to this module.
    found: RefCell<(String, Vec<usize>)>,
    /// The active line, and the query that it belongs to. A new query starts at the first line.
    chosen: (String, usize),
    /// The first visible line.
    first: usize,
    /// The part of a row that two fingers moved after the last complete row.
    turned: f32,
}

pub fn open(st: &mut AppState) {
    // The same key opens and closes the window.
    if st.dialog_ref::<Palette>().is_some() {
        st.cancel_dialog();
        return;
    }
    let items = items(st);
    let works = |i: &Item| if let Target::Command(id) = i.target { commands::enabled(st, id) } else { true };
    let texts: Vec<Texts> = items.iter().map(|i| Texts { works: works(i), ..Texts::new(&i.label, &i.detail) }).collect();
    let found = RefCell::new((String::new(), search("", &texts)));
    st.open_dialog(Palette { query: TextEdit::new(""), items, texts, found, chosen: (String::new(), 0), first: 0, turned: 0.0 });
}

impl Palette {
    fn results(&self) -> Ref<'_, Vec<usize>> {
        if self.found.borrow().0 != self.query.text {
            *self.found.borrow_mut() = (self.query.text.clone(), search(&self.query.text, &self.texts));
        }
        Ref::map(self.found.borrow(), |f| &f.1)
    }

    fn current(&self) -> usize {
        if self.chosen.0 == self.query.text { self.chosen.1 } else { 0 }
    }

    fn first(&self, n: usize) -> usize {
        if self.chosen.0 == self.query.text { self.first.min(n.saturating_sub(ROWS)) } else { 0 }
    }

    /// Moves the active line and keeps it visible. The list goes on at the other end.
    fn step(&mut self, by: isize) {
        let n = self.results().len();
        if n == 0 {
            return;
        }
        let now = self.current() as isize + by;
        let to = if by.abs() == 1 { now.rem_euclid(n as isize) } else { now.clamp(0, n as isize - 1) } as usize;
        let first = self.first(n);
        self.first = if to < first { to } else { first.max((to + 1).saturating_sub(ROWS)) };
        self.chosen = (self.query.text.clone(), to);
    }

    /// One step of the wheel moves the list by two rows. Two fingers on a touchpad move it by the rows that they pass.
    fn scroll(&mut self, ev: &WheelEvent) {
        self.turned -= if ev.precise || ev.dy == 0.0 { ev.dy / ROW } else { 2.0 * ev.dy.signum() };
        let rows = self.turned.trunc();
        self.turned -= rows;
        let n = self.results().len();
        let (current, first) = (self.current(), self.first(n));
        self.first = first.saturating_add_signed(rows as isize).min(n.saturating_sub(ROWS));
        self.chosen = (self.query.text.clone(), current);
    }

    fn line(&self, ui: &Ui, place: usize, item: usize) -> El {
        let t = ui.t;
        let it = &self.items[item];
        let on = place == self.current();
        let why = match it.target {
            Target::Command(id) => why_not(ui.s, id),
            _ => None,
        };
        let keys_w = if it.keys.is_empty() { 0.0 } else { measure::small(&it.keys) + 12.0 };
        let label = measure::fit(&it.label, 320.0, 12.0, 450.0);
        let room = W - 16.0 - 20.0 - 26.0 - measure::ty(&label) - 12.0 - keys_w - 8.0;
        let detail = measure::fit(why.unwrap_or(&it.detail), room, 11.0, 450.0);
        let mut r = row()
            .key(format!("palette-{place}"))
            .role("option")
            .w(W - 16.0)
            .h(ROW)
            .px(10.0)
            .gap(10.0)
            .radius(size::R_BUTTON)
            .items_center()
            .hit()
            .on_press(move |st: &mut AppState, tx: &mut Tx| {
                st.with_dialog::<Palette>(|d, _| d.chosen = (d.query.text.clone(), place));
                st.confirm_dialog();
                st.flush(tx);
            })
            .child(ui.icon(it.icon, 16.0, if why.is_some() { t.text3 } else { t.text2 }))
            .child(text(label).font(TY).color(if why.is_some() { t.text3 } else { t.text }))
            .child(text(detail).font(TY_SMALL).color(t.text3))
            .child(ui.spacer());
        if !it.keys.is_empty() {
            r = r.child(text(it.keys.clone()).font(TY_SMALL).color(t.text2));
        }
        if on { r.fill(t.selection) } else { r.hover(t.hover) }
    }
}

impl Dialog for Palette {
    fn title(&self, _st: &AppState) -> String {
        "Search".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        let rows = self.results().len().clamp(2, ROWS);
        Place::Plain { w: W, h: TOP + 8.0 + rows as f32 * ROW + 8.0 + 32.0 }
    }

    fn view(&self, ui: &Ui) -> El {
        let t = ui.t;
        let found = self.results();
        let first = self.first(found.len());
        let field = row()
            .w(W)
            .h(TOP)
            .px(16.0)
            .gap(10.0)
            .items_center()
            .border_sides([0.0, 0.0, 1.0, 0.0], t.line)
            .child(ui.icon(&icons::SEARCH, 16.0, t.text2))
            .child(text_field(ui, "palette-query", &self.query, "Search commands, tools, panels and layers", W - 58.0, |st| {
                edit_of(st, |d: &mut Palette| &mut d.query)
            }));
        let mut list = col().key("palette-list").role("listbox").w(W).px(8.0).py(8.0).on_wheel(|st: &mut AppState, w: WheelEvent, _: &mut Tx| {
            st.with_dialog::<Palette>(|d, _| d.scroll(&w));
            true
        });
        for (place, item) in found.iter().enumerate().skip(first).take(ROWS) {
            list = list.child(self.line(ui, place, *item));
        }
        if found.is_empty() {
            let words = measure::fit(self.query.text.trim(), 300.0, 12.0, 500.0);
            list = list.child(
                col()
                    .w(W - 16.0)
                    .h(2.0 * ROW)
                    .px(10.0)
                    .py(16.0)
                    .gap(4.0)
                    .child(text(format!("Nothing has the name \"{words}\".")).font(TY_MED).color(t.text))
                    .child(ui.hint("Try a shorter word, or the name of a menu.")),
            );
        }
        let count = match found.len() {
            1 => "1 result".to_string(),
            n => format!("{n} results"),
        };
        let foot = row()
            .w(W)
            .h(32.0)
            .px(18.0)
            .items_center()
            .justify_between()
            .border_sides([1.0, 0.0, 0.0, 0.0], t.line)
            .child(ui.hint("Up and Down select, Enter runs, Esc closes"))
            .child(ui.hint(count));
        col().w(W).child(field).child(list).child(foot)
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        !self.results().is_empty()
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let Some(item) = self.results().get(self.current()).copied() else { return false };
        match self.items[item].target.clone() {
            Target::Command(id) => {
                if let Some(why) = why_not(st, id) {
                    st.info(format!("{}: {why}.", self.items[item].label));
                    return false;
                }
                st.settings.note_command(id);
                crate::prefs::save(st);
                st.cmd(id);
            }
            Target::Tool(t) => st.set_tool(t),
            Target::Panel(p) => st.show_panel(p),
            Target::Lower(l) => st.show_lower(l),
            Target::Layer(i) => st.select_layer(i),
            Target::Document(i) => {
                if i < st.docs.len() {
                    st.activate(i);
                }
            }
            Target::File(p) => {
                st.open_file(&p);
            }
        }
        true
    }

    fn key(&mut self, _st: &mut AppState, ev: &KeyEvent) -> bool {
        // Letters come here if the text field does not have the focus. They go into the query, so a person can type at once.
        match key_name(ev).as_str() {
            "up" => self.step(-1),
            "down" => self.step(1),
            "pageup" => self.step(-(ROWS as isize)),
            "pagedown" => self.step(ROWS as isize),
            "backspace" => {
                self.query.text.pop();
            }
            _ => match &ev.key {
                Key::Text(t) if !ev.mods.cmd && !ev.mods.ctrl => self.query.text.push_str(t),
                _ => return false,
            },
        }
        true
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn at(st: &mut AppState, query: &str) {
        for id in ["filter.blur.gaussianBlur", "image.adjustments.curves", "layer.new.layer"] {
            if commands::exists(id) {
                st.settings.note_command(id);
            }
        }
        open(st);
        st.with_dialog::<Palette>(|d, _| d.query.text = query.into());
    }
    vec![
        ("palette", |st| at(st, "")),
        ("palette-search", |st| at(st, "mask")),
        ("palette-fuzzy", |st| at(st, "gbl")),
        ("palette-none", |st| at(st, "zzzz")),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> Vec<Texts> {
        [
            ("Gaussian Blur…", "Filter › Blur"),
            ("Motion Blur…", "Filter › Blur"),
            ("Brightness/Contrast…", "Image › Adjustments"),
            ("Blur tool", "Tool"),
            ("New Layer", "Layer"),
            ("Layer Mask", "Layer"),
        ]
        .map(|(a, b)| Texts::new(a, b))
        .into()
    }

    #[test]
    fn the_best_line_is_first() {
        let l = list();
        assert_eq!(search("blur", &l)[0], 3, "a name that starts with the word");
        assert_eq!(search("gaussian", &l), [0]);
        assert_eq!(search("gbl", &l), [0], "the first letters of the words");
        assert_eq!(search("contrast", &l), [2]);
        assert_eq!(search("filter motion", &l), [1], "a word of the menu and a word of the name");
        assert_eq!(search("LAYER MASK", &l)[0], 5);
        assert!(search("zzzz", &l).is_empty());
        assert_eq!(search("  ", &l), [0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_command_that_does_not_work_now_comes_last() {
        let off = |a: &str| Texts { works: false, ..Texts::new(a, "Layer") };
        let l = [off("Mask"), Texts::new("Add Filter Mask", "Layer"), Texts::new("Link Mask…", "Layer"), off("Mask from Selection")];
        assert_eq!(search("mask", &l)[0], 0, "the exact name shows why the command does not work");
        assert_eq!(search("mas", &l)[2..], [0, 3]);
    }

    #[test]
    fn letters_of_other_alphabets_do_not_stop_the_search() {
        let l = [Texts::new("Größe ändern", "Ä"), Texts::new("画像", "")];
        assert_eq!(search("ände", &l), [0]);
        assert_eq!(search("画", &l), [1]);
        assert!(search("é", &l).is_empty());
    }

    #[test]
    fn a_search_in_1500_lines_is_fast() {
        let l: Vec<Texts> = (0..1500).map(|i| Texts::new(&format!("Command number {i} with a usual name"), "Filter › Blur gallery")).collect();
        let start = rune::time::Instant::now();
        for q in ["blur", "cnu 14", "usual name 7", "xq"] {
            std::hint::black_box(search(q, &l));
        }
        let each = start.elapsed() / 4;
        // A build without optimization is much slower and says nothing about the application.
        let limit = if cfg!(debug_assertions) { 60 } else { 5 };
        assert!(each.as_millis() < limit, "{each:?}");
    }

    #[test]
    fn enter_runs_the_active_line() {
        let mut st = AppState::new(true);
        let before = st.session().doc.layers.len();
        open(&mut st);
        st.with_dialog::<Palette>(|d, _| d.query.text = "duplicate layer".into());
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        assert_eq!(st.session().doc.layers.len(), before + 1);
        assert_eq!(st.settings.commands.len(), 1);
    }

    #[test]
    fn a_command_that_does_not_work_says_why_and_the_window_stays_open() {
        let mut st = AppState::new(true);
        st.apply("select.deselect", &serde_json::json!({}));
        assert_eq!(why_not(&st, "select.grow"), Some("Needs a selection"));
        open(&mut st);
        st.with_dialog::<Palette>(|d, _| {
            let i = d.items.iter().position(|i| matches!(i.target, Target::Command("select.grow"))).unwrap();
            d.chosen = (String::new(), i);
        });
        let steps = st.session().past.len();
        st.confirm_dialog();
        assert!(st.dialog.is_some());
        assert_eq!(st.session().past.len(), steps);
    }

    #[test]
    fn the_active_line_stays_visible_and_a_new_query_starts_at_the_first_line() {
        let mut st = AppState::new(true);
        open(&mut st);
        st.with_dialog::<Palette>(|d, _| {
            for _ in 0..25 {
                d.step(1);
            }
            let n = d.results().len();
            assert_eq!(d.current(), 25);
            assert!((d.first(n)..d.first(n) + ROWS).contains(&25));
            d.query.text = "layer".into();
            assert_eq!((d.current(), d.first(n)), (0, 0));
            d.step(-1);
            assert_eq!(d.current(), d.results().len() - 1);
        });
    }

    #[test]
    fn tools_and_layers_are_in_the_list() {
        let mut st = AppState::new(true);
        open(&mut st);
        st.with_dialog::<Palette>(|d, _| {
            d.chosen = (String::new(), d.items.iter().position(|i| matches!(i.target, Target::Tool(Tool::Brush))).unwrap());
        });
        st.confirm_dialog();
        assert_eq!(st.tools.tool, Tool::Brush);
        open(&mut st);
        st.with_dialog::<Palette>(|d, _| {
            d.chosen = (String::new(), d.items.iter().position(|i| matches!(i.target, Target::Layer(0))).unwrap());
        });
        st.confirm_dialog();
        assert_eq!(st.session().doc.active_layer, 0);
    }
}
