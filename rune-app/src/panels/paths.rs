//! The Paths panel: the vector paths of the document with their actions.


use rattlecraft_engine::pro_tools::{BezierNode, VectorPath};
use rattlecraft_engine::session::StudioSession;
use rune::time::Instant;
use rune::{Color, El, Icon, LineCap, Mods, Shape, Tx, canvas, col, el, row, text};
use serde_json::json;

use super::W;
use super::layers::{command, way};
use crate::app::AppState;
use crate::commands;
use crate::render;
use crate::scenes::Scene;
use crate::ui::tokens::*;
use crate::ui::{Button, Look, Ui, icons, measure};

const ROW: f32 = 36.0;
const PICTURE: [f32; 2] = [34.0, 24.0];
/// A selection with many parts gives at most this number of paths.
const MAX_PATHS: usize = 24;

#[derive(Default)]
pub struct State {
    last_press: Option<(usize, Instant)>,
}

// ---- Actions ----

fn select(st: &mut AppState, i: usize) {
    if i < st.session().paths.len() {
        st.session_mut().active_path_idx = i;
        st.touch();
    }
}

/// A press on a row. With the command key, the path becomes a selection: Shift adds it, and Alt subtracts it. The second
/// press in a short time opens the text field for the name.
fn press_row(st: &mut AppState, i: usize, mods: Mods) {
    if command(mods) {
        select(st, i);
        st.run("paths.makeSelection", json!({"operation": way(mods)}));
        return;
    }
    let now = Instant::now();
    let double = st.panels.paths.last_press.is_some_and(|(k, t)| k == i && now.duration_since(t).as_millis() < 400);
    st.panels.paths.last_press = (!double).then_some((i, now));
    select(st, i);
    let Some(old) = st.session().paths.get(i).filter(|_| double).map(|p| p.name.clone()) else { return };
    st.begin_typing(&format!("path-name-{i}"), &old, move |st, text| rename(st, i, text));
}

fn rename(st: &mut AppState, i: usize, name: &str) {
    let name = name.trim().to_string();
    if !name.is_empty() && st.session().paths.get(i).is_some_and(|p| p.name != name) {
        st.edit_once("Rename Path", |s| {
            if let Some(p) = s.paths.get_mut(i) {
                p.name = name;
            }
        });
    }
}

fn new_path(st: &mut AppState) {
    st.run("paths.new", json!({}));
}

fn delete_path(st: &mut AppState) {
    st.run("paths.delete", json!({}));
}

fn fill_path(st: &mut AppState) {
    st.run_now("paths.fill", json!({}));
}

/// Draws the path with the foreground color and a radius of 3 pixels.
fn stroke_path(st: &mut AppState) {
    st.run("paths.stroke", json!({"radius": 3}));
}

fn path_to_selection(st: &mut AppState) {
    st.run_now("paths.makeSelection", json!({}));
}

fn toggle_closed(st: &mut AppState) {
    st.run("paths.toggleClosed", json!({}));
}

fn selection_to_path(st: &mut AppState) {
    if commands::exists("paths.makeWorkPath") {
        st.run_now("paths.makeWorkPath", json!({}));
        return;
    }
    let s = st.session();
    if !s.doc.has_selection {
        return;
    }
    let paths = outline_paths(render::mask_outline(&s.doc.selection, [0, 0, s.doc.w as i32, s.doc.h as i32], 1));
    if paths.is_empty() {
        st.info("The selection has no edge that can become a path.");
        return;
    }
    st.edit_once("Make Path from Selection", |s| {
        s.active_path_idx = s.paths.len();
        s.paths.extend(paths);
    });
}

/// One closed path for each line of an outline. The largest lines come first.
fn outline_paths(mut lines: Vec<Vec<[f32; 2]>>) -> Vec<VectorPath> {
    lines.sort_by_key(|l| std::cmp::Reverse(l.len()));
    let node = |p: &[f32; 2]| BezierNode { x: p[0], y: p[1], in_dx: 0.0, in_dy: 0.0, out_dx: 0.0, out_dy: 0.0 };
    lines
        .iter()
        .map(|l| simplify(l, 0.75))
        .filter(|l| l.len() >= 3)
        .take(MAX_PATHS)
        .enumerate()
        .map(|(i, l)| VectorPath { name: if i == 0 { "Selection".into() } else { format!("Selection {}", i + 1) }, nodes: l.iter().map(node).collect(), closed: true })
        .collect()
}

/// Removes points of a closed line that are not more than `tolerance` pixels away from the shorter line.
fn simplify(line: &[[f32; 2]], tolerance: f32) -> Vec<[f32; 2]> {
    if line.len() < 4 {
        return line.to_vec();
    }
    // The point with the largest distance from the start divides the closed line into two open lines.
    let far = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let middle = (0..line.len()).max_by(|a, b| far(line[*a], line[0]).total_cmp(&far(line[*b], line[0]))).unwrap_or(0);
    let mut keep = vec![false; line.len()];
    keep[0] = true;
    keep[middle] = true;
    let point = |i: usize| line[i % line.len()];
    let mut stack = vec![(0, middle), (middle, line.len())];
    while let Some((a, b)) = stack.pop() {
        let (pa, pb) = (point(a), point(b));
        let length = far(pa, pb).max(1e-6);
        let distance = |i: usize| {
            let p = point(i);
            ((pb[0] - pa[0]) * (pa[1] - p[1]) - (pa[0] - p[0]) * (pb[1] - pa[1])).abs() / length
        };
        let Some(worst) = (a + 1..b).max_by(|x, y| distance(*x).total_cmp(&distance(*y))) else { continue };
        if distance(worst) > tolerance {
            keep[worst] = true;
            stack.push((a, worst));
            stack.push((worst, b));
        }
    }
    line.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

// ---- View ----

pub fn header(_ui: &Ui) -> Option<El> {
    None
}

pub fn view(ui: &Ui) -> El {
    let s = ui.s.session();
    let mut rows = col().w_full().px(size::PAD).pt(4.0);
    if s.paths.is_empty() {
        let new = ui.btn("path-new", "New path", Button::Secondary).on_press(new_path);
        rows = rows.child(ui.empty("No paths", "A path is a line that you can fill, stroke or change into a selection. Draw one with the pen tool.", Some(new)));
    }
    let active = active(s);
    for (i, p) in s.paths.iter().enumerate() {
        rows = rows.child(path_row(ui, i, p, active == Some(i)));
    }
    col().w_full().h_full().child(ui.panel_body("path-list", rows)).child(ui.hr()).child(footer(ui, s, active))
}

fn active(s: &StudioSession) -> Option<usize> {
    (!s.paths.is_empty()).then(|| s.active_path_idx.min(s.paths.len() - 1))
}

fn path_row(ui: &Ui, i: usize, p: &VectorPath, on: bool) -> El {
    let t = ui.t;
    let note = if p.nodes.is_empty() { "Empty" } else if p.closed { "Closed" } else { "Open" };
    let note_w = measure::small(note).ceil();
    let name = measure::fit(&p.name, W - PICTURE[0] - note_w - 36.0, 12.0, 450.0);
    let r = row()
        .key(format!("path-row-{i}"))
        .role("option")
        .w(W)
        .h(ROW)
        .px(6.0)
        .gap(8.0)
        .items_center()
        .radius(size::R_FIELD)
        .fill(if on { t.selection } else { Color::TRANSPARENT })
        .hover(if on { t.selection } else { t.hover })
        .hit()
        .on_press(move |st: &mut AppState, tx: &mut Tx| press_row(st, i, tx.mods()));
    let r = r.child(picture(ui, p));
    if ui.is_typing(&format!("path-name-{i}")) {
        let w = W - PICTURE[0] - 24.0;
        return r.child(ui.input("typing-input", &ui.s.controls.typing_edit.0, "Name", w, |st: &mut AppState| &mut st.controls.typing_edit.0));
    }
    r.child(row().grow(1.0).child(text(name).font(TY).color(t.text))).child(text(note).font(TY_SMALL).color(t.text3))
}

/// A small drawing of the path in the frame of the document.
fn picture(ui: &Ui, p: &VectorPath) -> El {
    let t = ui.t;
    let [w, h] = ui.s.doc_size();
    let scale = ((PICTURE[0] - 6.0) / w.max(1) as f32).min((PICTURE[1] - 6.0) / h.max(1) as f32);
    let (dx, dy) = ((PICTURE[0] - w as f32 * scale) * 0.5, (PICTURE[1] - h as f32 * scale) * 0.5);
    let line: Vec<[f32; 2]> = p
        .flatten(8)
        .into_iter()
        .map(|(x, y)| [(dx + x * scale).clamp(1.0, PICTURE[0] - 1.0), (dy + y * scale).clamp(1.0, PICTURE[1] - 1.0)])
        .collect();
    let frame = el().size(PICTURE[0], PICTURE[1]).radius(3.0).fill(t.control).border(1.0, t.line_strong);
    if line.len() < 2 {
        return frame;
    }
    let shape = Shape::new().stroke_with(line, p.closed, 1.5, LineCap::Round, t.text);
    frame.child(canvas(shape).absolute(0.0, 0.0).size(PICTURE[0], PICTURE[1]).inert())
}

fn footer(ui: &Ui, s: &StudioSession, active: Option<usize>) -> El {
    let path = active.and_then(|i| s.paths.get(i));
    let usable = path.is_some_and(|p| p.nodes.len() >= 2);
    let area = path.is_some_and(|p| p.nodes.len() >= 3);
    let closed = path.is_some_and(|p| p.closed);
    let button = |key: &str, ic: &'static Icon, help: &str, on: bool, act: fn(&mut AppState)| {
        let b = ui.icon_btn(key, ic, help, Look::enabled(on));
        if on { b.on_press(act) } else { b }
    };
    let new = if s.paths.is_empty() { el().size(28.0, 28.0) } else { button("path-new", &icons::PLUS, "New path", true, new_path) };
    row()
        .w_full()
        .h(ROW)
        .px(size::PAD)
        .items_center()
        .justify_between()
        .child(button("path-fill", &icons::BUCKET, "Fill path with the foreground color", area, fill_path))
        .child(button("path-stroke", &icons::BRUSH, "Stroke path with the foreground color", usable, stroke_path))
        .child(button("path-select", &icons::MARQUEE, "Make selection from path", area, path_to_selection))
        .child(button("path-from-selection", &icons::PATHS, "Make path from selection", s.doc.has_selection, selection_to_path))
        .child(button("path-close", if closed { &icons::UNLOCK } else { &icons::LOOP }, if closed { "Open path" } else { "Close path" }, usable, toggle_closed))
        .child(new)
        .child(button("path-delete", &icons::TRASH, "Delete path", path.is_some(), delete_path))
}

const SCENES: &[Scene] = &[
    ("paths_list", |s| {
        s.show_lower(super::Lower::Paths);
        s.cmd("select.all");
        s.apply("select.modify.contract", &json!({"radius": 120, "applyAtCanvasBounds": true}));
        s.session_mut().paths.extend(outline_paths(vec![vec![[120.0, 120.0], [840.0, 120.0], [840.0, 480.0], [120.0, 480.0]]]));
        new_path(s);
        select(s, 1);
    }),
    ("paths_empty", |s| {
        s.show_lower(super::Lower::Paths);
        s.session_mut().paths.clear();
    }),
];

pub fn scenes() -> Vec<Scene> {
    SCENES.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_select_close_and_delete() {
        let mut st = AppState::new(true);
        let count = st.session().paths.len();
        new_path(&mut st);
        assert_eq!(st.session().paths.len(), count + 1);
        assert_eq!(active(st.session()), Some(count));
        select(&mut st, 0);
        let closed = st.session().paths[0].closed;
        toggle_closed(&mut st);
        assert_eq!(st.session().paths[0].closed, !closed);
        select(&mut st, 99);
        assert_eq!(st.session().active_path_idx, 0);
        delete_path(&mut st);
        delete_path(&mut st);
        delete_path(&mut st);
        assert_eq!(active(st.session()), None);
    }

    #[test]
    fn the_command_key_loads_a_path_as_a_selection() {
        let mut st = AppState::new(true);
        st.show_lower(crate::panels::Lower::Paths);
        let mut rt = rune::Runtime::new(st, crate::shell::view, (1440.0, 900.0), rune::Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);
        let (x, y) = rt.find("path-row-0").expect("the row of the first path");
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods { ctrl: true, ..Mods::default() }));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.0);
        assert!(rt.state.session().doc.has_selection);
        assert!(rt.state.controls.typing.is_none());
    }

    #[test]
    fn two_fast_presses_open_the_name_field() {
        let mut st = AppState::new(true);
        press_row(&mut st, 0, Mods::default());
        assert!(st.controls.typing.is_none());
        press_row(&mut st, 0, Mods::default());
        assert!(st.controls.typing.is_some());
        rename(&mut st, 0, " Arc ");
        rename(&mut st, 0, "  ");
        assert_eq!(st.session().paths[0].name, "Arc");
    }

    #[test]
    fn a_selection_becomes_a_path_with_few_points() {
        let mut st = AppState::new(true);
        st.cmd("select.all");
        st.apply("select.modify.contract", &json!({"radius": 100, "applyAtCanvasBounds": true}));
        let s = st.session();
        let paths = outline_paths(render::mask_outline(&s.doc.selection, [0, 0, s.doc.w as i32, s.doc.h as i32], 1));
        assert!(!paths.is_empty());
        assert!(paths[0].closed);
        assert!((4..=40).contains(&paths[0].nodes.len()), "{} points", paths[0].nodes.len());
    }

    #[test]
    fn the_shorter_line_keeps_the_corners() {
        let mut square = Vec::new();
        for i in 0..10 {
            square.push([i as f32, 0.0]);
        }
        for i in 0..10 {
            square.push([10.0, i as f32]);
        }
        for i in 0..10 {
            square.push([10.0 - i as f32, 10.0]);
        }
        for i in 0..10 {
            square.push([0.0, 10.0 - i as f32]);
        }
        let short = simplify(&square, 0.5);
        assert_eq!(short, [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
        assert_eq!(simplify(&[[1.0, 1.0]], 0.5).len(), 1);
    }
}
