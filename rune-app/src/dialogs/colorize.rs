//! The Colorize window: color hints on the picture give a gray layer its colors.
//!
//! A press on the picture sets a hint. The engine spreads the color of each hint to the neighbors with a similar lightness.

use std::time::Duration;

use rattlecraft_engine::color::Rgba8;
use rune::time::Instant;
use rune::{El, LineCap, Shape, col, el, row};
use serde_json::{Value, json};

use super::color_picker::{fill, hex};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::geometry::{ViewXform, distance};
use crate::tools::{StageInput, Tool, handles, paint};
use crate::ui::{Edit, Look, Num, Ui, icons};

const ID: &str = "ai.colorize";
const DIM: [f32; 2] = [300.0, 420.0];
/// The number of hints that the list shows. The picture shows all hints.
const ROWS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Hint {
    /// Position in the document.
    at: [f32; 2],
    color: Rgba8,
}

struct Colorize {
    hints: Vec<Hint>,
    /// The color of the next hint.
    color: Rgba8,
    radius: f32,
    strength: f32,
    /// The hint that the pointer moves.
    held: Option<usize>,
    /// The time of the last preview and its duration.
    last: Option<(Instant, Duration)>,
}

pub fn open(st: &mut AppState) {
    if let Some(why) = paint::blocked(st.active_layer()) {
        st.error(why);
        return;
    }
    let c = st.session().foreground;
    let gray = c.r.abs_diff(c.g).max(c.g.abs_diff(c.b)) < 8;
    // A gray hint gives no color, so the first hint is a skin tone if the foreground color is gray.
    let color = if gray { Rgba8::new(214, 150, 118, 255) } else { Rgba8::new(c.r, c.g, c.b, 255) };
    st.open_dialog(Colorize { hints: Vec::new(), color, radius: 6.0, strength: 100.0, held: None, last: None });
}

/// Changes a setting and shows the result.
fn change(st: &mut AppState, phase: Edit, set: impl FnOnce(&mut Colorize)) {
    st.with_dialog::<Colorize>(|d, st| {
        set(d);
        d.show(st, phase == Edit::End);
    });
}

impl Colorize {
    fn params(&self) -> Value {
        let list: Vec<Value> = self.hints.iter().map(|h| json!({"color": format!("#{}", hex(h.color)), "points": [h.at]})).collect();
        json!({"scribbles": list, "radius": self.radius, "strength": self.strength.round() as u32})
    }

    /// Shows the colors on the canvas. A slow document gets fewer previews during a drag, but always the last one.
    fn show(&mut self, st: &mut AppState, last: bool) {
        let wait = self.last.is_some_and(|(at, took)| took > Duration::from_millis(80) && at.elapsed() < took * 2);
        if wait && !last {
            return;
        }
        if self.hints.is_empty() {
            if st.preview_active() {
                st.preview_reset();
            }
            return;
        }
        let start = Instant::now();
        if let Err(e) = st.preview(ID, &self.params()) {
            st.error(format!("Cannot color the picture: {}.", e.trim_end_matches('.')));
        }
        self.last = Some((Instant::now(), start.elapsed()));
    }
}

/// Opens the color picker for the next hint, or for a hint of the list.
fn edit_color(st: &mut AppState, hint: Option<usize>) {
    let Some(d) = st.dialog_ref::<Colorize>() else { return };
    let Some(start) = hint.map_or(Some(d.color), |i| d.hints.get(i).map(|h| h.color)) else { return };
    super::color_picker::pick(st, "Color of the hint", start, move |st, c, phase| {
        let c = Rgba8::new(c.r, c.g, c.b, 255);
        change(st, phase, |d| match hint.and_then(|i| d.hints.get_mut(i)) {
            Some(h) => h.color = c,
            None => d.color = c,
        });
    });
}

impl Dialog for Colorize {
    fn title(&self, _st: &AppState) -> String {
        "Colorize".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Inspector { w: DIM[0], h: DIM[1] }
    }

    fn view(&self, ui: &Ui) -> El {
        let w = DIM[0];
        let next = row()
            .gap(8.0)
            .items_center()
            .child(
                ui.swatch("co-next", fill(self.color), 20.0)
                    .role("button")
                    .help("Press to change the color of the next hint")
                    .hit()
                    .on_press(|st: &mut AppState| edit_color(st, None)),
            )
            .child(ui.label(format!("#{}", hex(self.color))));
        let mut out = col()
            .w(w)
            .child(ui.paragraph("Press the picture to set a color. Drag a hint to move it. The lightness of the picture stays.", w))
            .child(ui.gap(8.0))
            .child(row().w(w).h(32.0).items_center().justify_between().child(ui.label2("Next color")).child(next))
            .child(ui.slider("co-radius", "Hint size", Num::new(self.radius, 1.0, 200.0, "px").curve(2.0), 6.0, w, |st, v, phase| {
                change(st, phase, |d| d.radius = v)
            }))
            .child(ui.slider("co-strength", "Strength", Num::percent(self.strength), 100.0, w, |st, v, phase| change(st, phase, |d| d.strength = v)));
        // The newest hints are at the top.
        for (i, h) in self.hints.iter().enumerate().rev().take(ROWS) {
            let name = row()
                .gap(8.0)
                .items_center()
                .child(
                    ui.swatch(format!("co-hint-{i}"), fill(h.color), 16.0)
                        .role("button")
                        .help("Press to change the color of this hint")
                        .hit()
                        .on_press(move |st: &mut AppState| edit_color(st, Some(i))),
                )
                .child(ui.label(format!("Hint {}", i + 1)));
            let remove =
                ui.icon_btn_sm(format!("co-remove-{i}"), &icons::TRASH, "Remove this hint", Look::Idle).on_press(move |st: &mut AppState| {
                    change(st, Edit::End, |d| {
                        if i < d.hints.len() {
                            d.hints.remove(i);
                        }
                    });
                });
            out = out.child(row().w(w).h(26.0).items_center().justify_between().child(name).child(remove));
        }
        if self.hints.is_empty() {
            out = out.child(row().h(26.0).items_center().child(ui.hint("There is no hint yet.")));
        } else if self.hints.len() > ROWS {
            out = out.child(row().h(20.0).items_center().child(ui.hint(format!("{} older hints are on the picture.", self.hints.len() - ROWS))));
        }
        el().w(w).child(out)
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        (!self.hints.is_empty()).then(|| {
            ui.icon_btn("co-clear", &icons::RESET, "Remove all hints", Look::Idle)
                .on_press(|st: &mut AppState| change(st, Edit::End, |d| d.hints.clear()))
        })
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        !self.hints.is_empty()
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        if self.hints.is_empty() {
            st.error("Press the picture to set a color first.");
            return false;
        }
        match st.preview_commit(ID, &self.params()) {
            Ok(_) => true,
            Err(e) => {
                st.error(format!("Cannot color the picture: {}.", e.trim_end_matches('.')));
                false
            }
        }
    }

    fn stage_input(&mut self, st: &mut AppState, e: &StageInput) -> bool {
        if matches!(st.tools.tool, Tool::Hand | Tool::Zoom) {
            return false;
        }
        if e.down() {
            let near = |h: &Hint| distance(e.xf.to_stage(h.at), e.at) <= handles::CATCH;
            self.held = self.hints.iter().rposition(near);
            let [w, h] = st.doc_size();
            let inside = e.doc[0] >= 0.0 && e.doc[1] >= 0.0 && e.doc[0] < w as f32 && e.doc[1] < h as f32;
            if self.held.is_none() && inside && self.hints.len() < 1000 {
                self.hints.push(Hint { at: e.doc, color: self.color });
                self.held = Some(self.hints.len() - 1);
            }
        }
        let Some(h) = self.held.and_then(|i| self.hints.get_mut(i)) else { return true };
        if e.cancelled {
            // The start is the place of a new hint, and close to the old place of a hint that moved.
            h.at = e.start;
        } else if e.moved {
            h.at = e.doc;
        }
        if e.up() {
            self.held = None;
            self.show(st, true);
        } else if e.moved {
            self.show(st, false);
        }
        true
    }

    fn overlay(&self, _ui: &Ui, xf: &ViewXform, shape: Shape) -> Shape {
        self.hints.iter().fold(shape, |shape, h| {
            let p = xf.to_stage(h.at);
            shape
                .stroke_with(handles::circle(p, 3.5, 20), true, 7.0, LineCap::Butt, handles::DARK)
                .stroke_with(handles::circle(p, 3.0, 20), true, 6.0, LineCap::Butt, handles::LIGHT)
                .stroke_with(handles::circle(p, 2.2, 20), true, 4.4, LineCap::Butt, fill(h.color))
        })
    }
}

/// States for screenshots.
pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![("colorize", |st| {
        st.select_layer(0);
        open(st);
        let [w, h] = st.doc_size().map(|v| v as f32);
        change(st, Edit::End, |d| {
            d.hints.push(Hint { at: [w * 0.3, h * 0.25], color: Rgba8::new(90, 140, 210, 255) });
            d.hints.push(Hint { at: [w * 0.6, h * 0.75], color: Rgba8::new(190, 120, 70, 255) });
        });
    })]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::input::Pen;
    use rune::Phase;

    /// A document with one gray layer: the left half is darker.
    fn state() -> AppState {
        let mut st = AppState::new(true);
        st.select_layer(0);
        st.edit_once("Fill", |s| {
            s.doc.layers.truncate(1);
            let l = &mut s.doc.layers[0];
            l.flags.visible = true;
            let w = l.pixels.w;
            for (i, px) in l.pixels.data.chunks_exact_mut(4).enumerate() {
                let v = if i as u32 % w >= w / 2 { 170 } else { 90 };
                px.copy_from_slice(&[v, v, v, 255]);
            }
        });
        st
    }

    fn press(st: &mut AppState, at: [f32; 2]) {
        for phase in [Phase::Down, Phase::Up] {
            let xf = st.xform();
            let stage = xf.to_stage(at);
            let e = StageInput {
                doc: at,
                at: stage,
                last: at,
                start: at,
                start_at: stage,
                phase,
                moved: false,
                cancelled: false,
                pen: Pen::default(),
                time: Instant::now(),
                xf,
            };
            let mut used = false;
            st.with_dialog::<Colorize>(|d, st| used = d.stage_input(st, &e));
            assert!(used);
        }
    }

    #[test]
    fn a_hint_colors_the_layer_with_one_undo_step() {
        let mut st = state();
        let steps = st.session().past.len();
        open(&mut st);
        assert!(!st.preview_active(), "without a hint, there is no change");
        st.with_dialog::<Colorize>(|d, _| d.color = Rgba8::new(200, 60, 40, 255));
        let h = st.doc_size()[1] as f32;
        press(&mut st, [20.0, h * 0.5]);
        let color = |st: &AppState| st.session().doc.layers[0].pixels.get_pixel(20, h as u32 / 2);
        assert!(color(&st).r > color(&st).b + 20, "{:?}", color(&st));
        assert!(st.confirm_dialog());
        assert_eq!(st.session().past.len(), steps + 1);
        assert!(color(&st).r > color(&st).b + 20);
        st.cmd("edit.undo");
        assert_eq!(color(&st).r, color(&st).b);
    }

    #[test]
    fn no_hint_means_no_change() {
        let mut st = state();
        let steps = st.session().past.len();
        open(&mut st);
        press(&mut st, [-40.0, 5.0]);
        st.confirm_dialog();
        assert!(st.dialog_ref::<Colorize>().is_some(), "without a hint, the window stays open");
        press(&mut st, [20.0, 20.0]);
        change(&mut st, Edit::End, |d| d.hints.clear());
        assert_eq!(st.session().doc.layers[0].pixels.get_pixel(20, 20).r, 90);
        st.cancel_dialog();
        assert_eq!(st.session().past.len(), steps);
    }
}
