//! The History panel: the steps of the document. A press on a step goes back or forward to it.

use rune::{Color, El, col, el, row, text};
use serde_json::{Value, json};

use super::W;
use crate::app::AppState;
use crate::commands;
use crate::scenes::Scene;
use crate::ui::tokens::*;
use crate::ui::{Look, Ui, icons, measure};

const ROW: f32 = 32.0;

#[derive(Default)]
pub struct State {
    /// Number and name of each snapshot that the engine keeps.
    snapshots: Vec<(u64, String)>,
}

// ---- Actions ----

fn go_to(st: &mut AppState, i: usize) {
    st.commit_typing();
    if i <= st.session().past.len() + st.session().future.len() && i != st.session().past.len() {
        st.session_mut().jump_to_history(i);
        st.touch();
    }
}

/// Removes all steps. The document stays.
fn clear(st: &mut AppState) {
    st.commit_typing();
    if commands::exists("history.clear") {
        st.run("history.clear", json!({}));
        return;
    }
    let s = st.session_mut();
    let current = s.history_labels.get(s.past.len()).cloned();
    s.past.clear();
    s.future.clear();
    s.history_labels = current.into_iter().collect();
    st.touch();
}

fn new_snapshot(st: &mut AppState) {
    let name = format!("Snapshot {}", st.panels.history.snapshots.len() + 1);
    if st.apply("history.newSnapshot", &json!({"name": name})).is_some() {
        read_snapshots(st);
    }
}

fn read_snapshots(st: &mut AppState) {
    let list = st.apply("history.list", &json!({})).unwrap_or(Value::Null);
    let items = list.get("snapshots").and_then(Value::as_array).cloned().unwrap_or_default();
    st.panels.history.snapshots = items.iter().filter_map(|v| Some((v.get("id")?.as_u64()?, v.get("name")?.as_str()?.to_string()))).collect();
}

// ---- View ----

pub fn header(ui: &Ui) -> Option<El> {
    let s = ui.s.session();
    let steps = !(s.past.is_empty() && s.future.is_empty());
    let clear_button = ui.icon_btn_sm("hist-clear", &icons::TRASH, "Clear history", Look::enabled(steps));
    let mut out = row().gap(2.0).items_center();
    if commands::exists("history.newSnapshot") {
        out = out.child(ui.icon_btn_sm("hist-snapshot", &icons::CAMERA, "New snapshot", Look::Idle).on_press(new_snapshot));
    }
    Some(out.child(if steps { clear_button.on_press(clear) } else { clear_button }))
}

pub fn view(ui: &Ui) -> El {
    let s = ui.s.session();
    let t = ui.t;
    let mut out = col().w(W);
    for (id, name) in &ui.s.panels.history.snapshots {
        let id = *id;
        out = out.child(step_row(ui, format!("hist-snap-{id}"), name, false, false, true).on_press(move |st: &mut AppState| {
            st.commit_typing();
            st.apply("history.restoreSnapshot", &json!({"id": id}));
        }));
    }
    if !ui.s.panels.history.snapshots.is_empty() {
        out = out.child(el().w(W).h(9.0).child(el().absolute(0.0, 4.0).size(W, 1.0).fill(t.line)));
    }
    let current = s.past.len();
    // The first label belongs to the opened document.
    for i in 0..=(current + s.future.len()) {
        let label = s.history_labels.get(i).map_or("Open document", String::as_str);
        out = out.child(step_row(ui, format!("hist-{i}"), label, i == current, i > current, false).on_press(move |st: &mut AppState| go_to(st, i)));
    }
    if current + s.future.len() == 0 {
        out = out.child(ui.gap(8.0)).child(ui.paragraph("Each change of the document adds a step here. Press a step to go back to it.", W));
    }
    out
}

/// One step. The steps after the current one are dim, because the next change removes them.
fn step_row(ui: &Ui, key: String, label: &str, current: bool, undone: bool, snapshot: bool) -> El {
    let t = ui.t;
    let color = if undone { t.text3 } else { t.text };
    let sign = if snapshot {
        ui.icon(&icons::CAMERA, 14.0, t.text2)
    } else {
        let dot = el().size(6.0, 6.0).radius(3.0);
        row().size(14.0, 14.0).center().child(if current { dot.fill(t.accent) } else { dot.border(1.0, t.text3) })
    };
    row()
        .key(key)
        .role("option")
        .w(W)
        .h(ROW)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .radius(size::R_FIELD)
        .fill(if current { t.selection } else { Color::TRANSPARENT })
        .hover(if current { t.selection } else { t.hover })
        .hit()
        .child(sign)
        .child(text(measure::fit(label, W - 40.0, 12.0, 450.0)).font(TY).color(color))
}

const SCENES: &[Scene] = &[
    ("history", |s| {
        s.panel = Some(super::Panel::History);
        s.select_layer(0);
        s.apply("image.adjustments.desaturate", &json!({}));
        s.edit_layer("Opacity", crate::ui::Edit::End, true, |l| l.opacity = 180);
        s.cmd("layer.new.layer");
        s.cmd("layer.duplicateLayer");
        let now = s.session().past.len();
        go_to(s, now.saturating_sub(2));
    }),
    ("history_empty", |s| s.panel = Some(super::Panel::History)),
];

pub fn scenes() -> Vec<Scene> {
    SCENES.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three_steps() -> AppState {
        let mut st = AppState::new(true);
        for v in [200, 150, 100] {
            st.edit_layer("Opacity", crate::ui::Edit::End, true, |l| l.opacity = v);
        }
        st
    }

    #[test]
    fn a_press_goes_back_and_forward() {
        let mut st = three_steps();
        let last = st.session().past.len();
        go_to(&mut st, last - 2);
        assert_eq!(st.active_layer().map(|l| l.opacity), Some(200));
        assert_eq!(st.session().future.len(), 2);
        go_to(&mut st, last);
        assert_eq!(st.active_layer().map(|l| l.opacity), Some(100));
        go_to(&mut st, 999);
        assert_eq!(st.session().past.len(), last);
    }

    #[test]
    fn clear_keeps_the_document() {
        let mut st = three_steps();
        clear(&mut st);
        assert_eq!(st.active_layer().map(|l| l.opacity), Some(100));
        assert!(st.session().past.is_empty() && st.session().future.is_empty());
        go_to(&mut st, 0);
        assert_eq!(st.active_layer().map(|l| l.opacity), Some(100));
    }
}
