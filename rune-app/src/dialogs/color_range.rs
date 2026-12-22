//! The Color Range window: it selects all pixels with a similar color.

use std::time::Duration;

use rune::time::Instant;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::raster::Mask8;
use rune::{El, SurfaceFit, col, el, row};
use serde_json::{Value, json};

use super::color_picker::{fill, hex, to_json};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::commands;
use crate::tools::{StageInput, Tool};
use crate::ui::tokens::size;
use crate::ui::{Edit, Look, Num, Ui, icons};

const ID: &str = "select.colorRange";
const DIM: [f32; 2] = [300.0, 400.0];
const PICTURE: [f32; 2] = [300.0, 168.0];

/// The ranges of the engine: value and name. The first one uses the samples.
const RANGES: [(&str, &str); 12] = [
    ("sampledColors", "Sampled colors"),
    ("reds", "Reds"),
    ("yellows", "Yellows"),
    ("greens", "Greens"),
    ("cyans", "Cyans"),
    ("blues", "Blues"),
    ("magentas", "Magentas"),
    ("highlights", "Highlights"),
    ("midtones", "Midtones"),
    ("shadows", "Shadows"),
    ("skinTones", "Skin tones"),
    ("outOfGamut", "Not printable colors"),
];

/// What a press on the picture does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Pick {
    #[default]
    Sample,
    Add,
    Remove,
}

struct ColorRange {
    range: usize,
    color: Rgba8,
    /// More samples: positions in the document.
    plus: Vec<[i32; 2]>,
    minus: Vec<[i32; 2]>,
    pick: Pick,
    fuzziness: f32,
    localized: bool,
    cluster: f32,
    invert: bool,
    /// The time of the last preview and its duration.
    last: Option<(Instant, Duration)>,
}

/// The engine has all options. The simple form of the command knows one color, the fuzziness and "Invert".
fn complete() -> bool {
    !commands::params(ID).is_empty()
}

pub fn open(st: &mut AppState) {
    let color = st.session().foreground;
    st.open_dialog(ColorRange {
        range: 0,
        color,
        plus: Vec::new(),
        minus: Vec::new(),
        pick: Pick::Sample,
        fuzziness: 45.0,
        localized: false,
        cluster: 100.0,
        invert: false,
        last: None,
    });
    change(st, Edit::End, |_| {});
}

/// Changes a setting and shows the result.
fn change(st: &mut AppState, phase: Edit, set: impl FnOnce(&mut ColorRange)) {
    st.with_dialog::<ColorRange>(|d, st| {
        set(d);
        d.show(st, phase == Edit::End);
    });
}

impl ColorRange {
    fn params(&self) -> Value {
        let c = self.color;
        let mut p = json!({"r": c.r, "g": c.g, "b": c.b, "fuzziness": self.fuzziness.round() as u32, "invert": self.invert});
        if complete() {
            p["select"] = json!(RANGES[self.range].0);
            p["color"] = to_json(c);
            p["localized"] = json!(self.localized && self.range == 0);
            p["clusterRange"] = json!(self.cluster);
            p["plus"] = json!(self.plus);
            p["minus"] = json!(self.minus);
        }
        p
    }

    /// Shows the selection on the canvas. A slow document gets fewer previews during a drag, but always the last one.
    fn show(&mut self, st: &mut AppState, last: bool) {
        let wait = self.last.is_some_and(|(at, took)| took > Duration::from_millis(80) && at.elapsed() < took * 2);
        if wait && !last {
            return;
        }
        let start = Instant::now();
        if let Err(e) = st.preview(ID, &self.params()) {
            st.error(format!("Cannot select the colors: {}.", e.trim_end_matches('.')));
        }
        self.last = Some((Instant::now(), start.elapsed()));
    }
}

/// The selection as a small gray picture: white is selected.
fn mask_picture(m: Option<&Mask8>, dim: [u32; 2]) -> ([u32; 2], Vec<u8>) {
    let [w, h] = dim;
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let v = m.filter(|m| m.w > 0 && m.h > 0).map_or(0, |m| {
                // Four samples for each pixel are enough for a preview.
                let at = |k: f32, n: u32, side: u32| ((k / n as f32 * side as f32) as u32).min(side - 1);
                let sum: u32 = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)]
                    .into_iter()
                    .map(|(dx, dy)| m.get(at(x as f32 + dx, w, m.w), at(y as f32 + dy, h, m.h)) as u32)
                    .sum();
                (sum / 4) as u8
            });
            out.extend_from_slice(&[v, v, v, 255]);
        }
    }
    (dim, out)
}

/// The size of the document inside of the space for the picture.
fn fit(doc: [u32; 2]) -> [f32; 2] {
    let (w, h) = (doc[0].max(1) as f32, doc[1].max(1) as f32);
    let k = (PICTURE[0] / w).min(PICTURE[1] / h);
    [(w * k).round().max(1.0), (h * k).round().max(1.0)]
}

impl Dialog for ColorRange {
    fn title(&self, _st: &AppState) -> String {
        "Color range".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        // The simple form of the command has fewer rows.
        Place::Inspector { w: DIM[0], h: if complete() { DIM[1] } else { DIM[1] - 100.0 } }
    }

    fn view(&self, ui: &Ui) -> El {
        let (st, t) = (ui.s, ui.t);
        let w = DIM[0];
        let dim = fit(st.doc_size());
        let doc = &st.session().doc;
        let px = st
            .panels
            .color
            .pictures
            .get("cr-mask", st.revision, || mask_picture(Some(&doc.selection).filter(|_| doc.has_selection), [dim[0] as u32, dim[1] as u32]));
        let at = [((PICTURE[0] - dim[0]) * 0.5).round(), ((PICTURE[1] - dim[1]) * 0.5).round()];
        let picture = el()
            .key("cr-mask")
            .role("img")
            .help("The selection: white is selected, black is not")
            .size(PICTURE[0], PICTURE[1])
            .radius(size::R_BUTTON)
            .clip_rounded(size::R_BUTTON)
            .fill(t.control)
            .child(el().absolute(at[0], at[1]).size(dim[0], dim[1]).pixels_fit(&px, SurfaceFit::Fill));

        let mut out = col().w(w).child(picture).child(ui.gap(8.0));
        if complete() {
            let names: Vec<String> = RANGES.iter().map(|r| r.1.to_string()).collect();
            let list = ui.select_inline("cr-range", &names, Some(self.range), 184.0, |st, i| {
                st.controls.open_select = None;
                change(st, Edit::End, |d| d.range = i.min(RANGES.len() - 1));
            });
            out = out.child(row().w(w).py(4.0).justify_between().child(row().h(size::FIELD_H).items_center().child(ui.label2("Select"))).child(list));
        }
        if self.range == 0 {
            let color = row()
                .gap(8.0)
                .items_center()
                .child(ui.swatch("cr-color", fill(self.color), 20.0).role("button").help("Press to change the color").hit().on_press(edit_color))
                .child(ui.label(format!("#{}", hex(self.color))));
            let more = if complete() {
                let options = [(&icons::EYEDROPPER, "Take a new color"), (&icons::PLUS, "Add a color"), (&icons::MINUS, "Remove a color")];
                ui.segmented_icons("cr-pick", &options, self.pick as usize, |st, i| {
                    st.with_dialog::<ColorRange>(|d, _| d.pick = [Pick::Sample, Pick::Add, Pick::Remove][i.min(2)]);
                })
            } else {
                ui.icon(&icons::EYEDROPPER, 14.0, t.text3)
            };
            out = out.child(row().w(w).h(32.0).items_center().justify_between().child(color).child(more));
        }
        out = out.child(ui.slider("cr-fuzziness", "Fuzziness", Num::new(self.fuzziness, 0.0, 255.0, ""), 45.0, w, |st, v, phase| {
            change(st, phase, |d| d.fuzziness = v)
        }));
        if complete() && self.range == 0 {
            out = out
                .child(ui.switch_row("cr-localized", "Only near the samples", self.localized, |st, on| change(st, Edit::End, |d| d.localized = on)));
            if self.localized {
                out = out.child(
                    ui.slider("cr-cluster", "Distance", Num::percent(self.cluster), 100.0, w, |st, v, phase| change(st, phase, |d| d.cluster = v)),
                );
            }
        }
        out = out.child(ui.switch_row("cr-invert", "Invert", self.invert, |st, on| change(st, Edit::End, |d| d.invert = on)));
        let hint = match (self.range, self.pick) {
            (0, Pick::Sample) => "Press the picture to take a color from it.",
            (0, Pick::Add) => "Press the picture to add colors to the selection.",
            (0, Pick::Remove) => "Press the picture to remove colors from the selection.",
            _ => "The range uses the colors of the visible picture.",
        };
        out.child(row().h(24.0).items_center().child(ui.hint(hint)))
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        // Samples add up, so there must be a way back to the first one.
        let used = self.plus.len() > 1 || !self.minus.is_empty();
        used.then(|| {
            ui.icon_btn("cr-clear", &icons::RESET, "Forget the added and removed colors", Look::Idle).on_press(|st: &mut AppState| {
                change(st, Edit::End, |d| {
                    d.plus.truncate(1);
                    d.minus.clear();
                });
            })
        })
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        match st.preview_commit(ID, &self.params()) {
            Ok(_) => true,
            Err(e) => {
                st.error(format!("Cannot select the colors: {}.", e.trim_end_matches('.')));
                false
            }
        }
    }

    /// The pointer takes the color of the picture. The preview changes only the selection, so the colors stay.
    fn stage_input(&mut self, st: &mut AppState, e: &StageInput) -> bool {
        if matches!(st.tools.tool, Tool::Hand | Tool::Zoom) {
            return false;
        }
        let at = e.pixel();
        let [w, h] = st.doc_size();
        let inside = at[0] >= 0 && at[1] >= 0 && (at[0] as u32) < w && (at[1] as u32) < h;
        if e.cancelled || self.range != 0 || !inside {
            return true;
        }
        match self.pick {
            Pick::Sample => {
                let Some(c) = st.pick_color(at) else { return true };
                if c != self.color || !self.plus.is_empty() || !self.minus.is_empty() || e.up() {
                    self.color = Rgba8::new(c.r, c.g, c.b, 255);
                    self.minus.clear();
                    self.plus.clear();
                    // "Only near the samples" needs a place, not only a color.
                    if complete() {
                        self.plus.push(at);
                    }
                    self.show(st, e.up());
                }
            }
            Pick::Add | Pick::Remove if e.down() => {
                let list = if self.pick == Pick::Add { &mut self.plus } else { &mut self.minus };
                if list.len() < 256 {
                    list.push(at);
                }
                self.show(st, true);
            }
            Pick::Add | Pick::Remove => {}
        }
        true
    }
}

/// Opens the color picker for the sampled color.
fn edit_color(st: &mut AppState) {
    let Some(start) = st.dialog_ref::<ColorRange>().map(|d| d.color) else { return };
    super::color_picker::pick(st, "Sampled color", start, |st, c, phase| {
        change(st, phase, |d| {
            // The samples belong to the old color.
            d.color = c;
            d.plus.clear();
            d.minus.clear();
        })
    });
}

/// States for screenshots.
pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![("color_range", |st| {
        open(st);
        let [w, h] = st.doc_size();
        if let Some(c) = st.pick_color([w as i32 / 3, h as i32 / 5]) {
            change(st, Edit::End, |d| (d.color, d.fuzziness) = (c, 90.0));
        }
    })]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::input::Pen;
    use rune::Phase;

    /// A document with two colors, side by side.
    fn state() -> AppState {
        let mut st = AppState::new(true);
        st.select_layer(0);
        st.edit_once("Fill", |s| {
            s.doc.layers.truncate(1);
            let l = &mut s.doc.layers[0];
            l.flags.visible = true;
            l.pixels.fill_all(Rgba8::new(200, 30, 30, 255));
            let w = l.pixels.w;
            for (i, px) in l.pixels.data.chunks_exact_mut(4).enumerate() {
                if i as u32 % w >= w / 2 {
                    px.copy_from_slice(&[30, 30, 200, 255]);
                }
            }
        });
        st
    }

    fn press(st: &mut AppState, at: [f32; 2]) {
        for phase in [Phase::Down, Phase::Up] {
            let e = StageInput {
                doc: at,
                at,
                last: at,
                start: at,
                start_at: at,
                phase,
                moved: false,
                cancelled: false,
                pen: Pen::default(),
                time: Instant::now(),
                xf: st.xform(),
            };
            let mut used = false;
            st.with_dialog::<ColorRange>(|d, st| used = d.stage_input(st, &e));
            assert!(used);
        }
    }

    fn selected(st: &AppState, x: u32) -> u8 {
        let d = &st.session().doc;
        if d.has_selection { d.selection.get(x, d.h / 2) } else { 0 }
    }

    #[test]
    fn confirm_selects_the_color_with_one_undo_step() {
        let mut st = state();
        let (steps, w) = (st.session().past.len(), st.doc_size()[0]);
        open(&mut st);
        assert!(st.preview_active());
        press(&mut st, [w as f32 - 4.0, 8.0]);
        change(&mut st, Edit::End, |d| d.fuzziness = 20.0);
        assert_eq!((selected(&st, 4), selected(&st, w - 4)), (0, 255));
        assert!(st.confirm_dialog());
        assert!(st.dialog.is_none() && !st.preview_active());
        assert_eq!((selected(&st, 4), selected(&st, w - 4)), (0, 255));
        assert_eq!(st.session().past.len(), steps + 1);
        st.cmd("edit.undo");
        assert!(!st.session().doc.has_selection);
    }

    #[test]
    fn cancel_keeps_the_old_selection() {
        let mut st = state();
        st.apply("select.all", &json!({}));
        let (steps, w) = (st.session().past.len(), st.doc_size()[0]);
        open(&mut st);
        press(&mut st, [4.0, 4.0]);
        change(&mut st, Edit::End, |d| (d.fuzziness, d.invert) = (20.0, true));
        assert_eq!((selected(&st, 4), selected(&st, w - 4)), (0, 255));
        st.cancel_dialog();
        assert_eq!((selected(&st, 4), selected(&st, w - 4)), (255, 255));
        assert_eq!(st.session().past.len(), steps);
    }

    #[test]
    fn the_color_picker_changes_the_sample_and_the_window_comes_back() {
        let mut st = state();
        let steps = st.session().past.len();
        open(&mut st);
        edit_color(&mut st);
        assert!(st.dialog_ref::<ColorRange>().is_none());
        st.cancel_dialog();
        assert!(st.dialog_ref::<ColorRange>().is_some() && st.preview_active());
        st.cancel_dialog();
        assert!(st.dialog.is_none());
        assert_eq!(st.session().past.len(), steps);
    }

    #[test]
    fn small_and_empty_documents_do_not_stop_the_window() {
        let mut st = AppState::new(true);
        st.session_mut().doc.layers.clear();
        open(&mut st);
        press(&mut st, [-5.0, 2.0]);
        press(&mut st, [2.0, 2.0]);
        st.cancel_dialog();
        assert_eq!(mask_picture(Some(&Mask8::new(1, 1, 255)), [2, 2]).1, vec![255; 16]);
        assert_eq!(mask_picture(None, [1, 1]).1, [0, 0, 0, 255]);
        assert_eq!(fit([4000, 1]), [300.0, 1.0]);
    }
}
