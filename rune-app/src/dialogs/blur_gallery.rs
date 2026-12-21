//! The Blur Gallery workspace: blur that changes from place to place, with pins and rings on the picture.
//!
//! The engine makes some copies of the picture with a different blur. The workspace mixes these copies with the amount of
//! blur at each pixel. Spin and path take the mean of positions along a circle or a line.

use rattlecraft_engine::algo::gaussian_blur;
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::studio5::edit::edit_active;
use rayon::prelude::*;
use rune::{El, Key, KeyEvent, Shape, col, row};

use super::workspace::{self as ws, DragSize, INNER, Live, Source, W};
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
/// Copies of the picture with a different blur.
const LEVELS: usize = 5;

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
    src: Source,
    v: Values,
    start: Values,
    undo: Vec<Values>,
    selected: usize,
    held: Option<(Part, Values)>,
    live: Live,
    drag: DragSize,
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
            drag: DragSize::new(src.long_side()),
            src,
            start: v.clone(),
            v,
            undo: Vec::new(),
            selected: 0,
            held: None,
            live: Live::default(),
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

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Values {
    /// The radius of the blur at a position of the document.
    fn radius(&self, p: [f32; 2]) -> f32 {
        match self.mode {
            FIELD => {
                // The weight of a pin becomes smaller with the square of the distance.
                let mut sum = [0.0f32; 2];
                for pin in &self.pins {
                    let w = 1.0 / ((pin.at[0] - p[0]).powi(2) + (pin.at[1] - p[1]).powi(2)).max(1.0);
                    sum = [sum[0] + pin.blur * w, sum[1] + w];
                }
                if sum[1] > 0.0 { sum[0] / sum[1] } else { 0.0 }
            }
            IRIS => {
                let q = turned(p, self.center, self.angle);
                let d = (q[0] / self.size[0].max(1.0)).hypot(q[1] / self.size[1].max(1.0));
                let sharp = self.sharp / 100.0;
                self.blur * smooth((d - sharp) / (1.0 - sharp).max(0.01))
            }
            TILT => {
                let d = turned(p, self.center, self.angle)[1].abs();
                self.blur * smooth((d - self.band[0]) / (self.band[1] - self.band[0]).max(1.0))
            }
            _ => 0.0,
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

/// Reads a position between pixels. Colors have the weight of their alpha value.
fn sample(s: &Surface, x: f32, y: f32) -> [f32; 4] {
    let (x, y) = (x.clamp(0.0, s.w as f32 - 1.0), y.clamp(0.0, s.h as f32 - 1.0));
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(s.w as usize - 1), (y0 + 1).min(s.h as usize - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let mut out = [0.0; 4];
    for (x, y, w) in [(x0, y0, (1.0 - fx) * (1.0 - fy)), (x1, y0, fx * (1.0 - fy)), (x0, y1, (1.0 - fx) * fy), (x1, y1, fx * fy)] {
        let c = &s.data[(y * s.w as usize + x) * 4..][..4];
        let a = c[3] as f32 * w;
        for k in 0..3 {
            out[k] += c[k] as f32 * a;
        }
        out[3] += a;
    }
    out
}

fn finish(sum: [f32; 4], n: f32) -> [u8; 4] {
    if sum[3] <= 0.0 {
        return [0; 4];
    }
    let c = |k: usize| (sum[k] / sum[3] + 0.5) as u8;
    [c(0), c(1), c(2), (sum[3] / n + 0.5) as u8]
}

/// Calculates the blur. `at` is the position of the picture in the document, and `scale` is its size for one document pixel.
fn render(src: &Surface, at: [i32; 2], scale: f32, v: &Values) -> Surface {
    let mut out = src.clone_surface();
    if src.w == 0 || src.h == 0 || !v.has_effect() {
        return out;
    }
    let w = src.w as usize;
    let doc = |x: usize, y: usize| [(x as f32 + 0.5) / scale + at[0] as f32, (y as f32 + 0.5) / scale + at[1] as f32];
    let local = |p: [f32; 2]| [(p[0] - at[0] as f32) * scale, (p[1] - at[1] as f32) * scale];
    if v.mode < PATH {
        let most = (v.largest() * scale).max(0.5);
        let radii: Vec<u32> = (1..=LEVELS).map(|i| ((most * (i as f32 / LEVELS as f32).powi(2)).round() as u32).max(1)).collect();
        let levels: Vec<Surface> = radii.par_iter().map(|r| gaussian_blur(src, *r)).collect();
        out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, line)| {
            for (x, o) in line.chunks_exact_mut(4).enumerate() {
                // The level is the reverse of the square above.
                let t = (v.radius(doc(x, y)) * scale / most).clamp(0.0, 1.0).sqrt() * LEVELS as f32;
                let i = (t as usize).min(LEVELS - 1);
                let k = t - i as f32;
                let at = (y * w + x) * 4;
                let low = if i == 0 { &src.data[at..at + 4] } else { &levels[i - 1].data[at..at + 4] };
                let high = &levels[i].data[at..at + 4];
                for c in 0..4 {
                    o[c] = (low[c] as f32 + (high[c] as f32 - low[c] as f32) * k + 0.5) as u8;
                }
            }
        });
        return out;
    }
    let c = local(v.center);
    let delta = [(v.path[1][0] - v.path[0][0]) * scale, (v.path[1][1] - v.path[0][1]) * scale];
    let length = delta[0].hypot(delta[1]);
    out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, line)| {
        for (x, o) in line.chunks_exact_mut(4).enumerate() {
            let (px, py) = (x as f32 - c[0], y as f32 - c[1]);
            let (n, angle) = if v.mode == SPIN {
                let q = turned(doc(x, y), v.center, v.angle);
                let d = (q[0] / v.size[0].max(1.0)).hypot(q[1] / v.size[1].max(1.0));
                let a = v.turn.to_radians() * smooth((1.0 - d) * 4.0);
                // One position for each pixel of the arc is sufficient.
                ((a * px.hypot(py)).clamp(0.0, 64.0) as usize, a)
            } else {
                (length.clamp(1.0, 64.0) as usize, 0.0)
            };
            if n == 0 {
                continue;
            }
            let mut sum = [0.0f32; 4];
            for i in 0..=n {
                let t = i as f32 / n as f32 - 0.5;
                let p = if v.mode == SPIN {
                    let (s, k) = (t * angle).sin_cos();
                    [c[0] + px * k - py * s, c[1] + px * s + py * k]
                } else {
                    [x as f32 + delta[0] * t, y as f32 + delta[1] * t]
                };
                let s = sample(src, p[0], p[1]);
                (0..4).for_each(|k| sum[k] += s[k]);
            }
            o.copy_from_slice(&finish(sum, n as f32 + 1.0));
        }
    });
    out
}

impl BlurGallery {
    fn refresh(&mut self, st: &mut AppState, phase: Edit) {
        if phase == Edit::Begin || !self.live.due(phase) {
            return;
        }
        if !self.v.has_effect() {
            st.preview_cancel();
            return;
        }
        let side = if phase == Edit::End { self.src.long_side() } else { self.drag.side() };
        let (px, at, v) = (&self.src.px, self.src.at, &self.v);
        let out = self.live.time(|| {
            let small = ws::reduced(px, side);
            let scale = small.w as f32 / px.w.max(1) as f32;
            ws::resized(&render(&small, at, scale, v), px.w, px.h)
        });
        if phase == Edit::Change {
            self.drag.adapt(self.live.cost());
        }
        self.src.show(st, out);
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
        st.preview_cancel();
        if !self.v.has_effect() {
            return true;
        }
        let (at, v) = (self.src.at, &self.v);
        match edit_active(st.session_mut(), "Blur Gallery", |s| Ok(render(s, at, 1.0, v))) {
            Ok(_) => {
                st.touch();
                true
            }
            Err(e) => {
                st.error(format!("The blur did not run. {e}."));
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
                let far = (self.src.px.w + self.src.px.h) as f32;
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
        open(&mut st);
        with(&mut st, |d, _| {
            let v = &d.v;
            assert_eq!(v.radius(v.center), 0.0);
            assert_eq!(v.radius([v.center[0] + v.size[0] * 1.01, v.center[1]]), v.blur);
            let far = placed([0.0, v.size[1]], v.center, 40.0);
            assert!((turned(far, v.center, 40.0)[1] - v.size[1]).abs() < 0.01);
        });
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
