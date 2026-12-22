//! The Blur Gallery workspace: blur that changes from place to place, with pins and rings on the picture.
//!
//! Each mode is one filter command of the engine. The handles on the picture give its parameters. So an action can record the
//! result, and a smart object gets a smart filter.

use rune::{El, Key, KeyEvent, Shape, col, row};
use serde_json::{Value, json};

use super::workspace::{self as ws, INNER, Live, Source, W};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::geometry::{ViewXform, distance, distance_to_segment};
use crate::tools::{StageInput, Tool, handles};
use crate::ui::{Bar, Button, Edit, Look, Num, Ui, icons};

const MODES: [&str; 5] = ["Field", "Iris", "Tilt-shift", "Path", "Spin"];
const FIELD: usize = 0;
const IRIS: usize = 1;
const TILT: usize = 2;
const PATH: usize = 3;
const SPIN: usize = 4;
/// One pin of the field blur, in document pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Pin {
    at: [f32; 2],
    blur: f32,
}

/// All values, in document pixels and degrees.
#[derive(Clone, PartialEq, Debug)]
struct Values {
    mode: usize,
    pins: Vec<Pin>,
    center: [f32; 2],
    /// Half sizes of the ellipse for iris and spin.
    size: [f32; 2],
    angle: f32,
    /// The sharp part of the ellipse, 0 to 100.
    sharp: f32,
    /// Tilt-shift: half of the sharp band, and the distance where the blur is complete.
    band: [f32; 2],
    blur: f32,
    /// Spin: the angle of the movement. Path: the two ends of the line.
    turn: f32,
    path: [[f32; 2]; 2],
}

/// What a drag moves.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    Pin(usize),
    Center,
    Ring(usize),
    Band(usize),
    End(usize),
}

pub struct BlurGallery {
    /// The place and the size of the layer in the document.
    at: [i32; 2],
    size: [f32; 2],
    v: Values,
    start: Values,
    undo: Vec<Values>,
    selected: usize,
    held: Option<(Part, Values)>,
    live: Live,
    /// Why the engine cannot show the blur.
    problem: Option<String>,
}

pub fn open(st: &mut AppState) {
    ws::start(st, |st| {
        let src = Source::of(st)?;
        let (w, h) = (src.px.w as f32, src.px.h as f32);
        let at = |x: f32, y: f32| [src.at[0] as f32 + w * x, src.at[1] as f32 + h * y];
        let v = Values {
            mode: IRIS,
            pins: vec![Pin { at: at(0.35, 0.5), blur: 0.0 }, Pin { at: at(0.8, 0.25), blur: 15.0 }],
            center: at(0.5, 0.5),
            size: [w * 0.32, h * 0.32],
            angle: 0.0,
            sharp: 50.0,
            band: [h * 0.12, h * 0.3],
            blur: 15.0,
            turn: 15.0,
            path: [at(0.35, 0.6), at(0.65, 0.4)],
        };
        let mut d = BlurGallery {
            at: src.at,
            size: [w, h],
            start: v.clone(),
            v,
            undo: Vec::new(),
            selected: 0,
            held: None,
            live: Live::default(),
            problem: None,
        };
        d.refresh(st, Edit::End);
        Ok(d)
    });
}

fn with(st: &mut AppState, f: impl FnOnce(&mut BlurGallery, &mut AppState)) {
    st.with_dialog::<BlurGallery>(f);
}

/// The position relative to a center, in the axes of a rotated shape.
fn turned(p: [f32; 2], center: [f32; 2], angle: f32) -> [f32; 2] {
    let (s, c) = angle.to_radians().sin_cos();
    let (x, y) = (p[0] - center[0], p[1] - center[1]);
    [x * c + y * s, y * c - x * s]
}

/// The reverse of [`turned`].
fn placed(p: [f32; 2], center: [f32; 2], angle: f32) -> [f32; 2] {
    let (s, c) = angle.to_radians().sin_cos();
    [center[0] + p[0] * c - p[1] * s, center[1] + p[0] * s + p[1] * c]
}

impl Values {
    /// The command of the engine and its parameters. The engine uses percent of the size of the layer. `at` and `size` are the
    /// place and the size of the layer.
    fn command(&self, at: [i32; 2], size: [f32; 2]) -> (&'static str, Value) {
        let x = |p: [f32; 2]| ((p[0] - at[0] as f32) / size[0] * 100.0).clamp(-100.0, 200.0);
        let y = |p: [f32; 2]| ((p[1] - at[1] as f32) / size[1] * 100.0).clamp(-100.0, 200.0);
        let part = |v: f32, of: f32| (v / of * 100.0).clamp(0.0, 400.0);
        let ellipse = json!({
            "centerX": x(self.center),
            "centerY": y(self.center),
            "radiusX": part(self.size[0], size[0]).max(1.0),
            "radiusY": part(self.size[1], size[1]).max(1.0),
            // The engine turns to the left, and the handles turn to the right.
            "rotation": -self.angle,
        });
        let with = |mut p: Value, more: &[(&str, f32)]| {
            more.iter().for_each(|(k, v)| p[*k] = json!(v));
            p
        };
        match self.mode {
            FIELD => {
                let pins: Vec<Value> = self.pins.iter().map(|p| json!({"x": x(p.at), "y": y(p.at), "blur": p.blur})).collect();
                ("filter.blur.fieldBlur", json!({"pins": pins}))
            }
            IRIS => ("filter.blur.irisBlur", with(ellipse, &[("radius", self.blur), ("sharpArea", self.sharp)])),
            TILT => (
                "filter.blur.tiltShift",
                json!({
                    "radius": self.blur,
                    "centerX": x(self.center),
                    "focus": y(self.center),
                    "band": part(self.band[0] * 2.0, size[1]),
                    "transition": part(self.band[1] - self.band[0], size[1]),
                    "angle": -self.angle,
                }),
            ),
            PATH => {
                let ends = self.path.map(|p| [x(p), y(p)]);
                ("filter.blur.pathBlur", json!({"path": ends, "speed": distance(self.path[0], self.path[1]).min(500.0)}))
            }
            _ => ("filter.blur.spinBlur", with(ellipse, &[("angle", self.turn), ("fullArea", 75.0)])),
        }
    }

    fn largest(&self) -> f32 {
        if self.mode == FIELD { self.pins.iter().map(|p| p.blur).fold(0.0, f32::max) } else { self.blur }
    }

    /// Without this, the picture does not change.
    fn has_effect(&self) -> bool {
        match self.mode {
            SPIN => self.turn > 0.0,
            PATH => distance(self.path[0], self.path[1]) >= 1.0,
            _ => self.largest() >= 0.5,
        }
    }
}

impl BlurGallery {
    fn refresh(&mut self, st: &mut AppState, phase: Edit) {
        if phase == Edit::Begin || !self.live.due(phase) {
            return;
        }
        self.problem = None;
        if !self.v.has_effect() {
            st.preview_cancel();
            return;
        }
        let (id, params) = self.v.command(self.at, self.size);
        // Without a window, tests and scenes get the exact result at once.
        let result = self.live.time(|| {
            let quick = !st.headless && st.quick_preview(id, &params, phase == Edit::End);
            if quick { Ok(Value::Null) } else { st.preview(id, &params) }
        });
        if let Err(e) = result {
            st.preview_reset();
            self.problem = Some(e);
        }
    }

    fn remember(&mut self) {
        if self.undo.len() == 50 {
            self.undo.remove(0);
        }
        self.undo.push(self.v.clone());
    }

    fn step_back(&mut self, st: &mut AppState) {
        if let Some(v) = self.undo.pop() {
            self.v = v;
            self.selected = self.selected.min(self.v.pins.len().saturating_sub(1));
            self.refresh(st, Edit::End);
        }
    }

    /// The handles of the mode, in the document.
    fn parts(&self) -> Vec<(Part, [f32; 2])> {
        let v = &self.v;
        let on = |x: f32, y: f32| placed([x, y], v.center, v.angle);
        match v.mode {
            FIELD => v.pins.iter().enumerate().map(|(i, p)| (Part::Pin(i), p.at)).collect(),
            IRIS | SPIN => vec![
                (Part::Center, v.center),
                (Part::Ring(0), on(v.size[0], 0.0)),
                (Part::Ring(1), on(0.0, v.size[1])),
                (Part::Ring(2), on(-v.size[0], 0.0)),
                (Part::Ring(3), on(0.0, -v.size[1])),
            ],
            TILT => vec![
                (Part::Center, v.center),
                (Part::Band(0), on(0.0, v.band[0])),
                (Part::Band(1), on(0.0, v.band[1])),
                (Part::Band(2), on(0.0, -v.band[0])),
                (Part::Band(3), on(0.0, -v.band[1])),
            ],
            _ => vec![(Part::End(0), v.path[0]), (Part::End(1), v.path[1])],
        }
    }

    fn move_part(&mut self, part: Part, old: &Values, p: [f32; 2], by: [f32; 2]) {
        let add = |q: [f32; 2]| [q[0] + by[0], q[1] + by[1]];
        let v = &mut self.v;
        match part {
            Part::Pin(i) => {
                if let (Some(pin), Some(o)) = (v.pins.get_mut(i), old.pins.get(i)) {
                    pin.at = add(o.at);
                }
            }
            Part::Center => v.center = add(old.center),
            Part::Ring(i) => {
                // The handle gives the size of its axis and the rotation of the ellipse.
                let d = [p[0] - v.center[0], p[1] - v.center[1]];
                v.size[i % 2] = d[0].hypot(d[1]).max(4.0);
                v.angle = (d[1].atan2(d[0]).to_degrees() - 90.0 * i as f32 + 180.0).rem_euclid(360.0) - 180.0;
            }
            Part::Band(i) => {
                let d = turned(p, v.center, v.angle)[1].abs();
                if i % 2 == 0 {
                    v.band[0] = d;
                    v.band[1] = v.band[1].max(d + 1.0);
                } else {
                    v.band[1] = d.max(1.0);
                    v.band[0] = v.band[0].min(d - 1.0).max(0.0);
                }
            }
            Part::End(i) => v.path[i] = add(old.path[i]),
        }
    }

    fn slider(&self, ui: &Ui, key: &str, name: &str, n: Num, default: f32, set: fn(&mut BlurGallery, f32)) -> El {
        ui.slider(key, name, n, default, INNER, move |st, x, phase| {
            with(st, |d, st| {
                if phase == Edit::Begin {
                    d.remember();
                } else {
                    set(d, x);
                    d.refresh(st, phase);
                }
            });
        })
    }

    fn blur_slider(&self, ui: &Ui) -> El {
        self.slider(ui, "blur-amount", "Blur", Num::new(self.v.blur, 0.0, 200.0, "px").curve(2.0), 15.0, |d, x| d.v.blur = x)
    }

    fn angle_slider(&self, ui: &Ui) -> El {
        self.slider(ui, "blur-angle", "Rotation", Num::new(self.v.angle, -180.0, 180.0, "°"), 0.0, |d, x| d.v.angle = x)
    }

    fn remove(&mut self, st: &mut AppState) {
        if self.v.mode == FIELD && self.v.pins.len() > 1 && self.selected < self.v.pins.len() {
            self.remember();
            self.v.pins.remove(self.selected);
            self.selected = self.selected.saturating_sub(1);
            self.refresh(st, Edit::End);
        }
    }
}

impl Dialog for BlurGallery {
    fn title(&self, _st: &AppState) -> String {
        "Blur Gallery".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Workspace { w: W }
    }

    fn view(&self, ui: &Ui) -> El {
        let v = &self.v;
        let modes = ui.segmented("blur-mode", &MODES, v.mode, INNER, |st, i| {
            with(st, |d, st| {
                d.remember();
                d.v.mode = i;
                d.refresh(st, Edit::End);
            });
        });
        let mut body = ws::group_body();
        if let Some(e) = &self.problem {
            body = body.child(ui.paragraph(format!("No preview. {e}"), INNER));
        }
        body = match v.mode {
            FIELD => {
                let blur = v.pins.get(self.selected).map_or(0.0, |p| p.blur);
                let one = v.pins.len() > 1;
                let delete = ui.btn_look("blur-pin-delete", "Remove the pin", Button::Secondary, Look::enabled(one));
                body.child(ui.paragraph("Press on the picture to set a pin. Each pin has its own blur.", INNER))
                    .child(self.slider(ui, "blur-pin", "Blur of the pin", Num::new(blur, 0.0, 200.0, "px").curve(2.0), 15.0, |d, x| {
                        let i = d.selected;
                        if let Some(p) = d.v.pins.get_mut(i) {
                            p.blur = x;
                        }
                    }))
                    .child(if one { delete.on_press(|st: &mut AppState| with(st, |d, st| d.remove(st))) } else { delete })
            }
            IRIS => body
                .child(self.blur_slider(ui))
                .child(self.slider(ui, "blur-sharp", "Sharp area", Num::percent(v.sharp), 50.0, |d, x| d.v.sharp = x.min(99.0)))
                .child(self.angle_slider(ui)),
            TILT => body.child(self.blur_slider(ui)).child(self.angle_slider(ui)),
            PATH => body.child(ui.paragraph("Drag the two ends of the line. Its length and direction give the movement.", INNER)),
            _ => body
                .child(self.slider(ui, "blur-turn", "Blur angle", Num::new(v.turn, 0.0, 180.0, "°"), 15.0, |d, x| d.v.turn = x))
                .child(self.angle_slider(ui)),
        };
        col().w(INNER).child(modes).child(ui.gap(12.0)).child(ui.section(MODES[v.mode.min(4)])).child(body).child(ui.gap(16.0))
    }

    fn bar(&self, _ui: &Ui, bar: Bar) -> El {
        let note = match self.v.mode {
            FIELD => "Press to set a pin, drag a pin to move it.",
            IRIS => "Drag the ring to change the size, drag the center to move it.",
            TILT => "Drag the solid lines for the sharp area, and the dashed lines for the soft area.",
            PATH => "Drag the ends of the line.",
            _ => "Drag the ring to change the size, drag the center to move it.",
        };
        bar.title(&icons::BLUR, "Blur Gallery").sep().note(note).finish()
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let undo =
            ws::small_btn(ui, "blur-undo", &icons::UNDO, "Undo the last change", !self.undo.is_empty(), |st| with(st, |d, st| d.step_back(st)));
        let reset = ws::small_btn(ui, "blur-reset", &icons::RESET, "Reset all values", self.v != self.start, |st| {
            with(st, |d, st| {
                d.remember();
                d.v = Values { mode: d.v.mode, ..d.start.clone() };
                d.selected = 0;
                d.refresh(st, Edit::End);
            });
        });
        Some(row().gap(2.0).items_center().child(undo).child(reset))
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        if !self.v.has_effect() {
            return true;
        }
        let (id, params) = self.v.command(self.at, self.size);
        match st.preview_commit(id, &params) {
            Ok(_) => true,
            Err(e) => {
                st.error(format!("The blur did not run. {e}"));
                false
            }
        }
    }

    fn stage_input(&mut self, st: &mut AppState, e: &StageInput) -> bool {
        if matches!(st.tools.tool, Tool::Hand | Tool::Zoom) {
            return false;
        }
        if e.cancelled {
            if self.held.take().is_some() {
                self.step_back(st);
            }
            return true;
        }
        if e.down() {
            let near = self.parts().into_iter().map(|(p, at)| (p, distance(e.xf.to_stage(at), e.at))).filter(|p| p.1 <= handles::CATCH + 2.0);
            let mut part = near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|p| p.0);
            self.remember();
            if part.is_none() && self.v.mode == FIELD {
                let blur = self.v.pins.get(self.selected).map_or(15.0, |p| p.blur);
                self.v.pins.push(Pin { at: e.doc, blur });
                part = Some(Part::Pin(self.v.pins.len() - 1));
                self.refresh(st, Edit::End);
            } else if part.is_none()
                && self.v.mode == PATH
                && distance_to_segment(e.at, e.xf.to_stage(self.v.path[0]), e.xf.to_stage(self.v.path[1])) > 12.0
            {
                // A drag on a free place draws a new line.
                self.v.path = [e.doc, e.doc];
                part = Some(Part::End(1));
            }
            match part {
                Some(p) => {
                    if let Part::Pin(i) = p {
                        self.selected = i;
                    }
                    self.held = Some((p, self.v.clone()));
                }
                None => {
                    self.undo.pop();
                }
            }
            return true;
        }
        if let Some((part, old)) = self.held.clone() {
            if e.moved {
                self.move_part(part, &old, e.doc, e.delta());
                self.refresh(st, if e.up() { Edit::End } else { Edit::Change });
            }
            if e.up() {
                self.held = None;
                if self.undo.last() == Some(&self.v) {
                    self.undo.pop();
                }
            }
        }
        true
    }

    fn overlay(&self, _ui: &Ui, xf: &ViewXform, mut shape: Shape) -> Shape {
        let v = &self.v;
        let at = |p: [f32; 2]| xf.to_stage(p);
        let ring = |k: f32| -> Vec<[f32; 2]> {
            (0..72)
                .map(|i| {
                    let (s, c) = (i as f32 / 72.0 * std::f32::consts::TAU).sin_cos();
                    at(placed([v.size[0] * c * k, v.size[1] * s * k], v.center, v.angle))
                })
                .collect()
        };
        match v.mode {
            IRIS => {
                shape = handles::clear_line(shape, &ring(1.0), true);
                shape = handles::dashes(shape, &ring(v.sharp / 100.0), true);
            }
            SPIN => shape = handles::clear_line(shape, &ring(1.0), true),
            TILT => {
                // The lines are longer than the picture at each rotation.
                let far = self.size[0] + self.size[1];
                for (i, y) in [v.band[0], -v.band[0], v.band[1], -v.band[1]].into_iter().enumerate() {
                    let line = [at(placed([-far, y], v.center, v.angle)), at(placed([far, y], v.center, v.angle))];
                    shape = if i < 2 { handles::clear_line(shape, &line, false) } else { handles::dashes(shape, &line, false) };
                }
            }
            PATH => shape = handles::clear_line(shape, &v.path.map(at), false),
            _ => {}
        }
        for (part, p) in self.parts() {
            let on = part == Part::Pin(self.selected) || self.held.as_ref().is_some_and(|h| h.0 == part);
            shape = handles::knob(shape, at(p), on);
        }
        shape
    }

    fn key(&mut self, st: &mut AppState, e: &KeyEvent) -> bool {
        match &e.key {
            Key::Command('z') if !self.undo.is_empty() => self.step_back(st),
            Key::Backspace if self.v.mode == FIELD => self.remove(st),
            _ => return false,
        }
        true
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn scene(st: &mut AppState, mode: usize) {
        ws::flatten(st);
        open(st);
        with(st, |d, st| {
            d.v.mode = mode;
            d.v.angle = if mode == TILT { -8.0 } else { 0.0 };
            d.refresh(st, Edit::End);
        });
    }
    vec![
        ("blur_gallery", |st| scene(st, IRIS)),
        ("blur_gallery_field", |st| scene(st, FIELD)),
        ("blur_gallery_tilt", |st| scene(st, TILT)),
        ("blur_gallery_spin", |st| scene(st, SPIN)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Phase;

    fn pixels(st: &AppState) -> Vec<u8> {
        st.session().doc.layers[0].pixels.data.clone()
    }

    fn drag(st: &mut AppState, from: [f32; 2], to: [f32; 2]) {
        let xf = st.xform();
        for (doc, phase, moved) in [(from, Phase::Down, false), (to, Phase::Move, from != to), (to, Phase::Up, from != to)] {
            let e = StageInput {
                doc,
                at: xf.to_stage(doc),
                last: from,
                start: from,
                start_at: xf.to_stage(from),
                phase,
                moved,
                cancelled: false,
                pen: Default::default(),
                time: rune::time::Instant::now(),
                xf,
            };
            with(st, |d, st| assert!(d.stage_input(st, &e)));
        }
    }

    #[test]
    fn each_mode_changes_the_picture_in_one_undo_step() {
        for mode in 0..MODES.len() {
            let mut st = ws::picture();
            let (before, steps) = (pixels(&st), st.session().past.len());
            open(&mut st);
            with(&mut st, |d, st| {
                d.v.mode = mode;
                d.refresh(st, Edit::End);
            });
            assert_ne!(pixels(&st), before, "{mode}");
            let shown = pixels(&st);
            assert!(st.confirm_dialog());
            assert_eq!((pixels(&st) == shown, st.session().past.len()), (true, steps + 1), "{mode}");
            st.cmd("edit.undo");
            assert_eq!(pixels(&st), before);
        }
    }

    #[test]
    fn cancel_and_a_blur_of_zero_keep_the_document() {
        let mut st = ws::picture();
        let (before, steps) = (pixels(&st), st.session().past.len());
        open(&mut st);
        assert!(st.cancel_dialog());
        assert_eq!(pixels(&st), before);
        open(&mut st);
        with(&mut st, |d, st| {
            d.v.blur = 0.0;
            d.refresh(st, Edit::End);
        });
        assert!(st.confirm_dialog());
        assert_eq!((pixels(&st) == before, st.session().past.len()), (true, steps));
    }

    #[test]
    fn the_center_of_the_iris_stays_sharp() {
        let mut st = ws::picture();
        let old = st.session().doc.layers[0].pixels.clone_surface();
        open(&mut st);
        let mut center = [0.0; 2];
        with(&mut st, |d, st| {
            let v = &mut d.v;
            let far = placed([0.0, v.size[1]], v.center, 40.0);
            assert!((turned(far, v.center, 40.0)[1] - v.size[1]).abs() < 0.01);
            (v.angle, center) = (30.0, v.center);
            d.refresh(st, Edit::End);
        });
        let new = &st.session().doc.layers[0].pixels;
        for k in 0..5 {
            let (x, y) = (center[0] as u32 + k * 9, center[1] as u32 + k * 7);
            assert_eq!(new.get_pixel(x, y), old.get_pixel(x, y));
        }
        let changed = (0..new.w).filter(|x| new.get_pixel(*x, 3) != old.get_pixel(*x, 3)).count();
        assert!(changed > new.w as usize / 4, "{changed} pixels of the upper edge change");
    }

    #[test]
    fn the_lines_on_the_picture_are_the_limits_of_the_blur() {
        // Columns with a width of one pixel lose their contrast in each blur.
        let mut st = ws::picture();
        let l = &mut st.session_mut().doc.layers[0].pixels;
        let w = l.w;
        l.data.chunks_exact_mut(4).enumerate().for_each(|(i, p)| p.copy_from_slice(if i as u32 % w % 2 == 0 { &[0, 0, 0, 255] } else { &[255; 4] }));
        open(&mut st);
        with(&mut st, |d, st| {
            // A vertical band to the left of the middle.
            (d.v.mode, d.v.center, d.v.angle, d.v.band) = (TILT, [300.0, 200.0], 90.0, [50.0, 100.0]);
            d.refresh(st, Edit::End);
        });
        let px = &st.session().doc.layers[0].pixels;
        let contrast = |x: u32| px.get_pixel(x, 300).r.abs_diff(px.get_pixel(x + 1, 300).r);
        assert_eq!([260, 300, 340].map(contrast), [255; 3], "the band is sharp");
        assert!([150, 190, 410, 700].map(contrast).iter().all(|c| *c < 60), "{:?}", [150, 190, 410, 700].map(contrast));
    }

    #[test]
    fn a_smart_object_gets_a_smart_filter() {
        let mut st = ws::picture();
        st.cmd("layer.smartObjects.convertToSmartObject");
        let steps = st.session().past.len();
        for mode in 0..MODES.len() {
            open(&mut st);
            with(&mut st, |d, st| {
                d.v.mode = mode;
                d.refresh(st, Edit::End);
                assert_eq!(d.problem, None);
            });
            assert!(st.confirm_dialog());
        }
        let s = st.session();
        let l = &s.doc.layers[s.active_layer_idx()];
        assert_eq!((l.kind, s.past.len()), (rattlecraft_engine::doc::LayerKind::SmartObject, steps + MODES.len()));
        assert_eq!(s.v5.smart.objects[&l.id].filters.filters.len(), MODES.len());
    }

    #[test]
    fn pins_rings_and_lines_move_with_the_pointer() {
        let mut st = ws::picture();
        open(&mut st);
        let mut v = None;
        with(&mut st, |d, _| v = Some(d.v.clone()));
        let v = v.unwrap();
        drag(&mut st, v.center, [v.center[0] + 40.0, v.center[1]]);
        with(&mut st, |d, _| assert!((d.v.center[0] - v.center[0] - 40.0).abs() < 0.1));
        with(&mut st, |d, st| d.step_back(st));
        drag(&mut st, [v.center[0] + v.size[0], v.center[1]], [v.center[0], v.center[1] + 200.0]);
        with(&mut st, |d, _| assert!((d.v.size[0] - 200.0).abs() < 1.0 && (d.v.angle - 90.0).abs() < 0.5, "{:?}", d.v));
        with(&mut st, |d, st| {
            d.v.mode = FIELD;
            d.refresh(st, Edit::End);
        });
        drag(&mut st, [100.0, 500.0], [120.0, 500.0]);
        with(&mut st, |d, st| {
            assert_eq!((d.v.pins.len(), d.selected), (3, 2));
            d.remove(st);
            assert_eq!(d.v.pins.len(), 2);
        });
    }

    #[test]
    fn small_and_unusual_documents_are_safe() {
        let mut st = AppState::new(true);
        st.add_doc(rattlecraft_engine::session::StudioSession::new_blank("One", 1, 1, rattlecraft_engine::color::Rgba8::white()));
        open(&mut st);
        for mode in 0..MODES.len() {
            with(&mut st, |d, st| {
                d.v.mode = mode;
                d.refresh(st, Edit::End);
            });
        }
        st.cancel_dialog();
        st.session_mut().doc.layers.clear();
        open(&mut st);
        assert!(st.dialog.is_none());
    }
}
