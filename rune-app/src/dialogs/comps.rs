//! Layer comps: stored states of the layers, in a window beside the picture.
//!
//! The engine has the comps (`layer.comps.*`). The window keeps a copy of the list and reads it again after each command,
//! because no other part of the program can change the list while the window is open.

use rune::time::Instant;

use rune::{Color, El, col, el, row};
use serde_json::{Value, json};

use super::batch::WriteFiles;
use super::{Dialog, Place};
use crate::app::AppState;
use crate::ui::tokens::*;
use crate::ui::{Button, Look, Ui, icons, measure};

const W: f32 = 272.0;

#[derive(Clone, Debug, PartialEq)]
struct Comp {
    id: u64,
    name: String,
    applied: bool,
    visibility: bool,
    position: bool,
    appearance: bool,
    /// Layers of the comp that the document does not have now.
    missing: usize,
}

#[derive(Default)]
pub struct Comps {
    list: Vec<Comp>,
    selected: Option<u64>,
    /// The engine has the state of the layers from before the first comp.
    has_last_state: bool,
    /// Undo steps that this window made. Cancel removes them.
    steps: usize,
    problem: Option<String>,
    last_press: Option<(u64, Instant)>,
}

fn read(st: &mut AppState) -> Result<(Vec<Comp>, bool), String> {
    let v = st.session_mut().dispatch("layer.comps.list", &json!({}))?;
    let on = |c: &Value, key: &str| c[key].as_bool().unwrap_or(false);
    let list = v["comps"].as_array().map(Vec::as_slice).unwrap_or_default().iter().map(|c| Comp {
        id: c["id"].as_u64().unwrap_or(0),
        name: c["name"].as_str().unwrap_or_default().to_string(),
        applied: on(c, "applied"),
        visibility: on(c, "visibility"),
        position: on(c, "position"),
        appearance: on(c, "appearance"),
        missing: c["missingLayers"].as_array().map_or(0, Vec::len),
    });
    Ok((list.collect(), on(&v, "hasLastState")))
}

pub fn open(st: &mut AppState) {
    let mut d = Comps::default();
    d.refresh(st);
    d.selected = d.list.iter().find(|c| c.applied).or(d.list.first()).map(|c| c.id);
    st.open_dialog(d);
}

impl Comps {
    fn refresh(&mut self, st: &mut AppState) {
        match read(st) {
            Ok((list, last)) => (self.list, self.has_last_state) = (list, last),
            Err(e) => self.problem = Some(e),
        }
        if self.current().is_none() {
            self.selected = self.list.last().map(|c| c.id);
        }
    }

    fn current(&self) -> Option<&Comp> {
        self.list.iter().find(|c| Some(c.id) == self.selected)
    }

    /// Runs a command and reads the list again. `edits` is true for a command that changes the layers.
    fn send(&mut self, st: &mut AppState, id: &str, params: Value, edits: bool) -> Option<Value> {
        let result = st.session_mut().dispatch(id, &params);
        st.touch();
        self.problem = None;
        let value = match result {
            Ok(v) => {
                self.steps += edits as usize;
                Some(v)
            }
            Err(e) => {
                self.problem = Some(e);
                None
            }
        };
        let problem = self.problem.take();
        self.refresh(st);
        self.problem = problem.or(self.problem.take());
        value
    }

    fn apply(&mut self, st: &mut AppState, id: u64) {
        self.selected = Some(id);
        self.send(st, "layer.comps.apply", json!({"id": id}), true);
    }

    fn create(&mut self, st: &mut AppState) {
        if let Some(id) = self.send(st, "layer.comps.new", json!({}), false).and_then(|v| v["id"].as_u64()) {
            self.selected = Some(id);
        }
    }

    fn step(&mut self, st: &mut AppState, id: &str) {
        if let Some(id) = self.send(st, id, json!({}), true).and_then(|v| v["id"].as_u64()) {
            self.selected = Some(id);
        }
    }

    fn line(&self, ui: &Ui, c: &Comp) -> El {
        let t = ui.t;
        let id = c.id;
        let key = format!("comp-{id}");
        let selected = self.selected == Some(id);
        let mark = row().size(14.0, 14.0).radius(7.0).center().fill(t.control).border(1.0, t.line_strong);
        let mark = if c.applied { mark.child(el().size(8.0, 8.0).radius(4.0).fill(t.accent)) } else { mark };
        let apply = row()
            .key(format!("{key}-apply"))
            .role("radio")
            .help(if c.applied { "This comp is active" } else { "Apply this comp" })
            .size(28.0, 32.0)
            .center()
            .hit()
            .on_press(move |st: &mut AppState| st.with_dialog::<Comps>(|d, st| d.apply(st, id)))
            .child(mark);
        let line = row()
            .key(key.clone())
            .role("listitem")
            .w(W)
            .h(32.0)
            .radius(size::R_FIELD)
            .items_center()
            .fill(if selected { t.selection } else { Color::TRANSPARENT })
            .hover(if selected { t.selection } else { t.hover })
            .hit()
            .on_press(move |st: &mut AppState| press(st, id))
            .child(apply);
        if ui.is_typing(&key) {
            return line.child(ui.input(&format!("{key}-name"), &ui.s.controls.typing_edit.0, "Name", W - 36.0, |st| &mut st.controls.typing_edit.0));
        }
        let warn = if c.missing > 0 { 22.0 } else { 0.0 };
        let mut line = line.child(row().w(W - 36.0 - warn).child(ui.label(measure::fit(&c.name, W - 40.0 - warn, 12.0, 450.0))));
        if c.missing > 0 {
            let help = if c.missing == 1 {
                "1 layer of this comp does not exist now".to_string()
            } else {
                format!("{} layers of this comp do not exist now", c.missing)
            };
            line = line.child(row().size(18.0, 18.0).center().help(help).child(ui.icon(&icons::WARNING, 14.0, t.text2)));
        }
        line
    }

    fn options(&self, ui: &Ui, c: &Comp) -> El {
        let id = c.id;
        let switch = |key: &'static str, name: &str, on: bool| {
            ui.switch_row(format!("comps-{key}"), name, on, move |st, on| {
                st.with_dialog::<Comps>(|d, st| {
                    let mut params = json!({"id": id});
                    params[key] = json!(on);
                    d.send(st, "layer.comps.setOptions", params, false);
                });
            })
        };
        let update = ui.btn("comps-update", "Update", Button::Secondary).help("Store the layers as they are now in this comp").on_press(
            move |st: &mut AppState| {
                st.with_dialog::<Comps>(|d, st| {
                    d.send(st, "layer.comps.update", json!({"id": id}), false);
                });
            },
        );
        let export = ui.btn("comps-export", "Export files…", Button::Secondary).on_press(export);
        col()
            .w(W)
            .child(ui.section("The comp stores"))
            .child(switch("visibility", "Visibility of layers", c.visibility))
            .child(switch("position", "Position of layers", c.position))
            .child(switch("appearance", "Opacity, blending and effects", c.appearance))
            .child(ui.gap(8.0))
            .child(row().gap(8.0).child(update).child(export))
    }

    fn buttons(&self, ui: &Ui) -> El {
        let some = !self.list.is_empty();
        let button = |key: &str, ic: &'static rune::Icon, name: &str, on: bool, f: fn(&mut Comps, &mut AppState)| {
            let b = ui.icon_btn(key, ic, name, Look::enabled(on));
            if on { b.on_press(move |st: &mut AppState| st.with_dialog::<Comps>(f)) } else { b }
        };
        row()
            .w(W)
            .h(size::HEADER_H)
            .gap(2.0)
            .items_center()
            .child(button("comps-previous", &icons::CHEVRON_LEFT, "Apply the previous comp", some, |d, st| d.step(st, "layer.comps.previous")))
            .child(button("comps-next", &icons::CHEVRON_RIGHT, "Apply the next comp", some, |d, st| d.step(st, "layer.comps.next")))
            .child(button("comps-last", &icons::RESET, "Back to the layers before the first comp", self.has_last_state, |d, st| {
                d.send(st, "layer.comps.restoreLast", json!({}), true);
            }))
            .child(ui.spacer())
            .child(button("comps-new", &icons::PLUS, "New comp", true, Comps::create))
            .child(button("comps-copy", &icons::COPY, "Duplicate comp", some, |d, st| {
                let params = json!({"id": d.selected});
                d.send(st, "layer.comps.duplicate", params, false);
            }))
            .child(button("comps-delete", &icons::TRASH, "Delete comp", some, |d, st| {
                let params = json!({"id": d.selected});
                d.send(st, "layer.comps.delete", params, false);
            }))
    }
}

/// One press selects a comp, and a second press changes its name. The round mark applies it. So a person can select a comp
/// and update it without a change of the layers.
fn press(st: &mut AppState, id: u64) {
    st.commit_typing();
    let mut rename = None;
    st.with_dialog::<Comps>(|d, _| {
        let double = d.last_press.take().is_some_and(|(p, t)| p == id && t.elapsed().as_millis() < 400);
        d.selected = Some(id);
        if double {
            rename = d.current().map(|c| c.name.clone());
        } else {
            d.last_press = Some((id, Instant::now()));
        }
    });
    let Some(old) = rename else { return };
    st.begin_typing(&format!("comp-{id}"), &old.clone(), move |st, name| {
        if name.trim() != old {
            let params = json!({"id": id, "name": name});
            st.with_dialog::<Comps>(|d, st| {
                d.send(st, "layer.comps.setOptions", params, false);
            });
        }
    });
}

/// Opens the window for the files. The layers keep the comp that is active.
fn export(st: &mut AppState) {
    let mut sample = String::new();
    st.with_dialog::<Comps>(|d, _| {
        d.steps = 0;
        sample = d.list.first().map(|c| c.name.clone()).unwrap_or_default();
    });
    WriteFiles::open(st, "Export layer comps", "layer.comps.export", "layer-comps", sample);
}

impl Dialog for Comps {
    fn title(&self, _st: &AppState) -> String {
        "Layer comps".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Inspector { w: W, h: 420.0 }
    }

    fn confirm_label(&self) -> &str {
        "Done"
    }

    fn view(&self, ui: &Ui) -> El {
        let mut out = col().w(W);
        if let Some(e) = &self.problem {
            out =
                out.child(row().w(W).gap(6.0).child(ui.icon(&icons::WARNING, 14.0, ui.t.danger)).child(ui.paragraph(e, W - 20.0))).child(ui.gap(8.0));
        }
        if self.list.is_empty() {
            let new = ui.btn("comps-first", "New comp", Button::Secondary).on_press(|st: &mut AppState| st.with_dialog::<Comps>(Comps::create));
            return out.child(ui.empty("No layer comps", "A comp stores which layers are visible, where they are and how they look.", Some(new)));
        }
        for c in &self.list {
            out = out.child(self.line(ui, c));
        }
        out = out.child(self.buttons(ui)).child(ui.hr());
        match self.current() {
            Some(c) => out.child(self.options(ui, c)),
            None => out,
        }
    }

    fn confirm(&mut self, _st: &mut AppState) -> bool {
        true
    }

    /// The layers get their state from before the window.
    fn cancel(&mut self, st: &mut AppState) {
        for _ in 0..std::mem::take(&mut self.steps) {
            st.session_mut().cancel_step();
        }
        st.touch();
    }
}

// ---- Scenes ----

pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![("comps", scene), ("comps-empty", open)]
}

/// Three comps. In the second one the top layer is hidden.
fn scene(st: &mut AppState) {
    open(st);
    for (i, name) in ["Complete poster", "Without the top layer", "Print version"].into_iter().enumerate() {
        if let Some(l) = st.session_mut().doc.layers.last_mut() {
            l.flags.visible = i != 1;
        }
        st.with_dialog::<Comps>(|d, st| {
            d.send(st, "layer.comps.new", json!({"name": name}), false);
        });
    }
    let second = st.dialog_ref::<Comps>().and_then(|d| d.list.get(1)).map(|c| c.id);
    if let Some(id) = second {
        st.with_dialog::<Comps>(|d, st| d.apply(st, id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visible(st: &AppState) -> Vec<bool> {
        st.session().doc.layers.iter().map(|l| l.flags.visible).collect()
    }

    fn act(st: &mut AppState, f: impl FnOnce(&mut Comps, &mut AppState)) {
        st.with_dialog::<Comps>(f);
    }

    #[test]
    fn a_comp_brings_back_the_layers_and_cancel_removes_the_change() {
        let mut st = AppState::new(true);
        let before = visible(&st);
        open(&mut st);
        act(&mut st, Comps::create);
        let id = st.dialog_ref::<Comps>().and_then(|d| d.selected).expect("the new comp is selected");
        st.session_mut().doc.layers[0].flags.visible ^= true;
        let changed = visible(&st);
        assert_ne!(changed, before);
        let steps = st.session().past.len();
        act(&mut st, |d, st| d.apply(st, id));
        assert_eq!(visible(&st), before);
        assert_eq!(st.session().past.len(), steps + 1);
        st.cancel_dialog();
        assert_eq!(visible(&st), changed);
        assert!(st.dialog.is_none());
    }

    #[test]
    fn done_keeps_one_undo_step() {
        let mut st = AppState::new(true);
        open(&mut st);
        act(&mut st, Comps::create);
        let id = st.dialog_ref::<Comps>().and_then(|d| d.selected).expect("the new comp is selected");
        let steps = st.session().past.len();
        act(&mut st, |d, st| d.apply(st, id));
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        assert_eq!(st.session().past.len(), steps + 1);
    }

    #[test]
    fn rename_options_and_delete_change_the_list() {
        let mut st = AppState::new(true);
        open(&mut st);
        act(&mut st, Comps::create);
        let id = st.dialog_ref::<Comps>().and_then(|d| d.selected).expect("the new comp is selected");
        press(&mut st, id);
        press(&mut st, id);
        st.controls.typing_edit.0 = rune::TextEdit::new("Cover");
        st.commit_typing();
        act(&mut st, |d, st| {
            d.send(st, "layer.comps.setOptions", json!({"id": id, "position": false}), false);
        });
        let c = st.dialog_ref::<Comps>().and_then(|d| d.current().cloned()).expect("the comp exists");
        assert_eq!((c.name.as_str(), c.position, c.visibility), ("Cover", false, true));
        act(&mut st, |d, st| {
            d.send(st, "layer.comps.delete", json!({"id": id}), false);
        });
        assert!(st.dialog_ref::<Comps>().is_some_and(|d| d.list.is_empty() && d.selected.is_none()));
    }
}
