//! The window of a command that has parameters. The parameters come from the engine.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use rune::time::Instant;

use rattlecraft_engine::studio5::adjust::auto::Histogram;
use rattlecraft_engine::studio5::params::{ParamKind, ParamSpec};
use rune::{El, col, row};
use serde_json::{Map, Value, json};

use super::{Dialog, Place};
use crate::app::AppState;
use crate::commands;
use crate::geometry::Fit;
use crate::ui::kit::Button;
use crate::ui::{Edit, Ui, measure};
use crate::widgets::{adjust, params};

/// The width of the content.
pub const W: f32 = 320.0;
/// A longer list of controls scrolls.
const MAX_H: f32 = 520.0;
/// A preview that needs more time than this is not calculated for each step of a drag.
const FAST: Duration = Duration::from_millis(80);

/// What the window edits. The controls keep a reference to it, because the color picker takes the place of the window
/// while it is open.
struct Values {
    map: Map<String, Value>,
    /// The complete parameters of an image adjustment. They replace `map`.
    model: Option<adjust::Model>,
    /// The tones of the layer before the command.
    histogram: Option<Rc<Histogram>>,
    preview: bool,
    /// The parameters that the canvas shows now.
    shown: Option<Value>,
    cost: Duration,
    at: Option<Instant>,
    error: Option<String>,
}

impl Values {
    fn params(&self) -> Value {
        match &self.model {
            Some(m) => adjust::command_params(m),
            None => Value::Object(self.map.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect()),
        }
    }
}

type Shared = Rc<RefCell<Values>>;

pub struct Command {
    id: &'static str,
    specs: &'static [ParamSpec],
    /// False for a command that writes files or that needs much time.
    live: bool,
    values: Shared,
}

/// Commands with a name as their only parameter. The engine makes a good name, so they run at once, and a person can change
/// the name in the panel.
const NAME_ONLY: &[&str] =
    &["layer.new.layer", "layer.new.group", "layer.groupLayers", "paths.new", "select.saveToAlpha", "history.newSnapshot", "timeline.createGroup"];

/// Opens the window of a command. The result is false if the command needs no window.
pub fn open(st: &mut AppState, id: &str) -> bool {
    if NAME_ONLY.contains(&id) {
        return false;
    }
    let Some(spec) = commands::spec(id) else {
        return false;
    };
    let specs = commands::params(id);
    let kind = adjust::kind_of_command(id);
    if specs.is_empty() && kind.is_none() {
        return false;
    }
    let mut map = params::defaults(specs);
    let last = st.panels.properties.last.get(id).cloned();
    if let Some(Value::Object(last)) = &last {
        map.extend(last.iter().filter(|(k, _)| specs.iter().any(|s| s.key == *k)).map(|(k, v)| (k.clone(), v.clone())));
    }
    let model = kind.and_then(|k| last.as_ref().and_then(adjust::from_command_params).or_else(|| adjust::new(k)));
    let live = has_preview(id, specs);
    let histogram = model.as_ref().and_then(|_| st.active_layer()).filter(|l| l.has_pixels).map(|l| Rc::new(Histogram::new(&l.pixels, |_, _| true)));
    let values = Values { map, model, histogram, preview: live, shown: None, cost: Duration::ZERO, at: None, error: None };
    let d = Command { id: spec.id, specs, live, values: Rc::new(RefCell::new(values)) };
    let values = d.values.clone();
    st.open_dialog(d);
    if live {
        refresh(st, spec.id, &values, Edit::End);
    }
    true
}

/// A live preview is possible only for a command that changes nothing except the document. All other commands run one
/// time, when the person confirms.
fn has_preview(id: &str, specs: &[ParamSpec]) -> bool {
    let files = specs.iter().any(|s| matches!(s.kind, ParamKind::File { save: true, .. }));
    let pixels = id.starts_with("filter.") || id.starts_with("image.adjustments.") || matches!(id, "image.autoTone" | "edit.stroke" | "edit.fill");
    pixels && !files && !id.starts_with("filter.plugin.") && !id.contains("shader")
}

/// Shows the present values on the canvas. A slow preview does not follow each step of a drag, but the last step always.
fn refresh(st: &mut AppState, id: &str, values: &Shared, phase: Edit) {
    let next = {
        let v = values.borrow();
        let wait = v.cost > FAST && v.at.is_some_and(|t| t.elapsed() < v.cost * 2);
        if !v.preview || phase == Edit::Begin || (phase == Edit::Change && wait) {
            return;
        }
        let next = v.params();
        if v.shown.as_ref() == Some(&next) {
            drop(v);
            // The end of a movement has the value of its last step. The fast preview needs its exact picture now.
            if phase == Edit::End {
                st.quick_exact();
            }
            return;
        }
        next
    };
    let start = Instant::now();
    // Without a window, tests and scenes get the exact result at once.
    if !st.headless && st.quick_preview(id, &next, phase == Edit::End) {
        let mut v = values.borrow_mut();
        (v.cost, v.at, v.shown, v.error) = (start.elapsed(), Some(Instant::now()), Some(next), None);
        return;
    }
    let result = st.preview(id, &next);
    let mut v = values.borrow_mut();
    v.cost = start.elapsed();
    v.at = Some(Instant::now());
    v.error = result.err();
    if v.error.is_some() {
        drop(v);
        st.preview_reset();
        values.borrow_mut().shown = None;
    } else {
        v.shown = Some(next);
    }
}

/// A change of one parameter from any control.
fn change(st: &mut AppState, id: &str, values: &Shared, key: &str, v: Value, phase: Edit) {
    if phase != Edit::Begin {
        values.borrow_mut().map.insert(key.to_string(), v);
    }
    refresh(st, id, values, phase);
}

impl Command {
    fn content_h(&self, st: &AppState) -> f32 {
        let v = self.values.borrow();
        let h = match &v.model {
            Some(m) => adjust::height(st, m, v.histogram.is_some()),
            None => params::height(self.specs, W),
        };
        h + if v.error.is_some() { 48.0 } else { 0.0 }
    }
}

impl Dialog for Command {
    fn title(&self, _st: &AppState) -> String {
        commands::spec(self.id).map_or(self.id, |s| s.label).trim_end_matches('…').to_string()
    }

    fn place(&self, st: &AppState) -> Place {
        let room = (st.win.get()[1] - 260.0).max(160.0);
        Place::Inspector { w: W, h: self.content_h(st).clamp(36.0, MAX_H).min(room) }
    }

    fn view(&self, ui: &Ui) -> El {
        let v = self.values.borrow();
        let w = W;
        let (id, values) = (self.id, self.values.clone());
        let mut out = col().w(w).gap(12.0);
        if let Some(e) = &v.error {
            out = out.child(row().w(w).child(ui.paragraph(format!("No preview. {e}"), w)));
        }
        out = out.child(match &v.model {
            Some(m) => adjust::editor(ui, "command", m, w, v.histogram.clone(), move |st, phase, f| {
                if phase != Edit::Begin
                    && let Some(m) = &mut values.borrow_mut().model
                {
                    f(m);
                }
                refresh(st, id, &values, phase);
            }),
            None => {
                let map = Value::Object(v.map.clone());
                params::controls(ui, "command", self.specs, &map, w, move |st, key, v, phase| change(st, id, &values, key, v, phase))
            }
        });
        // The frame of the window has the scroll area.
        out
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let on = self.values.borrow().preview;
        let id = self.id;
        let (toggle, reset) = (self.values.clone(), self.values.clone());
        let mut out = row().gap(12.0).items_center();
        if self.live {
            let name_w = measure::ty("Preview").ceil();
            out = out.child(
                row()
                    .key("command-preview")
                    .role("switch")
                    .w(name_w + 36.0)
                    .h(28.0)
                    .gap(8.0)
                    .items_center()
                    .hit()
                    .on_press(move |st: &mut AppState| {
                        {
                            let mut v = toggle.borrow_mut();
                            v.preview = !on;
                            v.shown = None;
                            v.error = None;
                        }
                        if on { st.preview_reset() } else { refresh(st, id, &toggle, Edit::End) }
                    })
                    .child(ui.switch(on))
                    .child(ui.label2("Preview")),
            );
        }
        let specs = self.specs;
        out = out.child(ui.btn("command-reset", "Reset", Button::Quiet).on_press(move |st: &mut AppState| {
            st.commit_typing();
            {
                let mut v = reset.borrow_mut();
                v.map = params::defaults(specs);
                v.model = adjust::kind_of_command(id).and_then(adjust::new);
            }
            refresh(st, id, &reset, Edit::End);
        }));
        Some(out)
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        // A file that the command must read has no default value.
        let v = self.values.borrow();
        self.specs.iter().all(|s| match s.kind {
            ParamKind::File { save: false, .. } if v.model.is_none() && self.specs.len() == 1 => v.map.get(s.key).is_some_and(|f| !f.is_null()),
            _ => true,
        })
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let given = self.values.borrow().params();
        match st.preview_commit(self.id, &given) {
            Ok(result) => {
                let mut keep = given;
                // A path is for one use only. The next use must not write over the same file.
                if let Some(o) = keep.as_object_mut() {
                    for s in self.specs.iter().filter(|s| matches!(s.kind, ParamKind::File { .. })) {
                        o.remove(s.key);
                    }
                }
                st.panels.properties.last.insert(self.id, keep);
                report(st, self.id, &result);
                true
            }
            Err(e) => {
                self.values.borrow_mut().error = Some(e.clone());
                st.error(e);
                false
            }
        }
    }
}

/// The messages and the windows that follow a command.
fn report(st: &mut AppState, id: &str, result: &Value) {
    if let Some(action) = result.get("ui_action").and_then(Value::as_str) {
        super::open_action(st, action);
        return;
    }
    if result.get("ok") == Some(&json!(false)) {
        st.info(result.get("message").and_then(Value::as_str).unwrap_or("The command had nothing to change.").to_string());
    } else if let Some(path) = result.get("path").and_then(Value::as_str) {
        st.info(format!("Saved {path}"));
    }
    if id.starts_with("image.") && result.get("width").is_some() {
        st.tab_mut().view.fit = Fit::Open;
    }
    st.autosave_if_due();
}

/// The windows for the pictures in the documentation and for the tests of the complete window.
pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn with(st: &mut AppState, id: &str) {
        st.select_layer(0);
        open(st, id);
    }
    vec![
        ("command-gaussian-blur", |s| with(s, "filter.blur.gaussianBlur")),
        ("command-levels", |s| with(s, "image.adjustments.levels")),
        ("command-curves", |s| with(s, "image.adjustments.curves")),
        ("command-hue-saturation", |s| with(s, "image.adjustments.hueSaturation")),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattlecraft_engine::color::Rgba8;
    use rattlecraft_engine::session::StudioSession;

    /// The document without the parts that a preview may calculate again.
    fn print(st: &AppState) -> (Vec<Vec<u8>>, usize, bool, [u32; 2]) {
        let s = st.session();
        (s.doc.layers.iter().map(|l| l.pixels.data.clone()).collect(), s.past.len(), s.dirty, st.doc_size())
    }

    fn with_parameters() -> impl Iterator<Item = &'static str> {
        commands::all().map(|c| c.id).filter(|id| !commands::params(id).is_empty() || adjust::kind_of_command(id).is_some())
    }

    #[test]
    fn each_window_opens_and_cancel_changes_nothing() {
        let mut count = 0;
        // A small document makes the previews fast. All windows use the same state, because Cancel must not change it.
        let mut small = StudioSession::new_blank("Small", 96, 64, Rgba8::white());
        for (i, p) in small.doc.layers[0].pixels.data.chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(&[(i % 96 * 2) as u8, (i / 96 * 4) as u8, (i % 7 * 30) as u8, 255]);
        }
        let mut st = AppState::with_document(true, small);
        let before = print(&st);
        for id in with_parameters().filter(|id| !NAME_ONLY.contains(id)) {
            assert!(open(&mut st, id), "{id}");
            let d = st.dialog_ref::<Command>().unwrap_or_else(|| panic!("{id} has no window"));
            assert!(!d.title(&st).is_empty() && !d.title(&st).ends_with('…'), "{id}");
            assert!(matches!(d.place(&st), Place::Inspector { h, .. } if h.is_finite() && h > 0.0), "{id}");
            assert!(st.cancel_dialog());
            assert!(print(&st) == before, "{id} changed the document");
            count += 1;
        }
        assert!(count >= 16, "only {count} commands have parameters");
    }

    #[test]
    fn confirm_makes_one_undo_step_and_the_next_window_has_the_same_values() {
        let mut st = AppState::new(true);
        st.select_layer(0);
        let before = print(&st);
        assert!(open(&mut st, "image.adjustments.brightnessContrast"));
        let values = st.dialog_ref::<Command>().unwrap().values.clone();
        if let Some(m) = &mut values.borrow_mut().model {
            adjust::set_value(m, "brightness", json!(60));
        }
        refresh(&mut st, "image.adjustments.brightnessContrast", &values, Edit::End);
        assert_ne!(print(&st).0, before.0, "the preview shows the change");
        assert!(st.confirm_dialog());
        assert!(st.dialog.is_none());
        assert_eq!(st.session().past.len(), before.1 + 1);
        assert_ne!(print(&st).0, before.0);
        st.cmd("edit.undo");
        assert_eq!(print(&st).0, before.0);
        assert!(open(&mut st, "image.adjustments.brightnessContrast"));
        let now = st.dialog_ref::<Command>().unwrap().values.borrow().params();
        assert!(now.to_string().contains("60"), "{now}");
    }

    #[test]
    fn a_command_that_writes_files_has_no_preview() {
        assert!(!has_preview("file.export.exportGif", &[]));
        assert!(!has_preview("layer.duplicateLayer", &[]));
        assert!(!has_preview("filter.x", &[ParamSpec::file("path", "Path", &[], true)]));
        assert!(has_preview("filter.blur.gaussianBlur", &[]));
    }
}
