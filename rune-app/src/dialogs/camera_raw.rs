//! The Camera Raw workspace: light, color, detail and optics of the active layer in one step.
//!
//! The workspace stores only the values that differ from the preset, with the keys of the command `filter.cameraRaw`. A
//! drag shows a picture with a reduced size if the full size needs too much time.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::sync::LazyLock;

use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::studio_fx::hsv_to_rgba;
use rattlecraft_engine::studio5;
use rattlecraft_engine::studio5::params::{ParamKind, ParamSpec, Unit};
use rattlecraft_engine::studio5::photo::develop::{self, DevelopParams, Frame, RenderOptions, auto, presets, tone::MonotoneCurve};
use rune::{Drag, El, LineCap, Phase, Pixels, Shape, SurfaceFit, canvas, col, el, row};
use serde_json::{Map, Value, json};

use super::workspace::{self as ws, DragSize, INNER, Live, Source, W};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::geometry::{ViewXform, distance};
use crate::tools::{StageInput, handles};
use crate::ui::kit::alpha;
use crate::ui::tokens::{rgb, rgba, size};
use crate::ui::{Bar, Button, Edit, Look, Num, Ui, icons, motion};

const SECTIONS: [&str; 9] = ["Light", "Color", "Effects", "Curve", "Color mixer", "Color grading", "Detail", "Optics", "Geometry"];
const LIGHT: usize = 0;
const COLOR: usize = 1;
const EFFECTS: usize = 2;
const CURVE: usize = 3;
const MIXER: usize = 4;
const GRADING: usize = 5;
const DETAIL: usize = 6;
const OPTICS: usize = 7;
const GEOMETRY: usize = 8;

/// The names of the keys that belong to a section start with one of these texts.
const KEYS: [&[&str]; 9] = [
    &["exposure", "contrast", "highlights", "shadows", "whites", "blacks"],
    &["temperature", "tint", "vibrance", "saturation", "profile"],
    &["texture", "clarity", "dehaze", "vignette", "grain"],
    &["pointCurve", "curve"],
    &["hue", "saturation", "luminance", "gray"],
    &["grade"],
    &["sharpen", "noise"],
    &["lens", "removeCa", "ca", "defringe"],
    &["transform", "upright", "fillFrame"],
];

const CURVES: [&str; 4] = ["pointCurve", "pointCurveRed", "pointCurveGreen", "pointCurveBlue"];
const COLORS: [&str; 8] = ["Red", "Orange", "Yellow", "Green", "Aqua", "Blue", "Purple", "Magenta"];
/// The same hues as in the engine.
const HUES: [f32; 8] = [0.0, 30.0, 60.0, 120.0, 180.0, 240.0, 270.0, 300.0];
const MIXES: [&str; 3] = ["hue", "saturation", "luminance"];
const WHEELS: [(&str, &str); 3] = [("gradeShadows", "Shadows"), ("gradeMidtones", "Midtones"), ("gradeHighlights", "Highlights")];
const UPRIGHT: [(&str, &str); 5] = [("off", "Off"), ("auto", "Auto"), ("level", "Level"), ("vertical", "Vertical"), ("full", "Full")];

/// Side of the longest edge of the picture for the automatic functions.
const SMALL: u32 = 720;
const CURVE_H: f32 = 200.0;
const WHEEL: f32 = 88.0;

static SPECS: LazyLock<HashMap<&'static str, &'static ParamSpec>> = LazyLock::new(|| develop::params::specs().iter().map(|s| (s.key, s)).collect());

/// The names of the presets. An empty name separates two groups.
static PRESETS: LazyLock<Vec<&'static str>> = LazyLock::new(|| {
    let mut list = Vec::new();
    let mut group = "";
    for p in presets::PRESETS {
        if !group.is_empty() && group != p.group {
            list.push("");
        }
        group = p.group;
        list.push(p.name);
    }
    list
});

/// Color strips for the sliders, and the picture of a color wheel.
struct Strips {
    temperature: Pixels,
    tint: Pixels,
    mix: [[Pixels; 8]; 3],
    wheel: Pixels,
}

pub struct CameraRaw {
    src: Source,
    /// Values that a person changed. They win over the values of the preset.
    own: Map<String, Value>,
    preset: &'static str,
    amount: f32,
    /// All values as they are now, for the controls.
    now: Map<String, Value>,
    open: [bool; SECTIONS.len()],
    channel: usize,
    point: Option<usize>,
    mix: usize,
    picking: bool,
    live: Live,
    drag: DragSize,
    compare_was: Option<f32>,
    strips: OnceCell<Strips>,
}

pub fn open(st: &mut AppState) {
    ws::start(st, |st| CameraRaw::new(Source::of(st)?, st));
}

fn with(st: &mut AppState, f: impl FnOnce(&mut CameraRaw, &mut AppState)) {
    st.with_dialog::<CameraRaw>(f);
}

impl CameraRaw {
    fn new(src: Source, st: &AppState) -> Result<Self, String> {
        let mut open = [false; SECTIONS.len()];
        open[LIGHT] = true;
        open[COLOR] = true;
        let mut d = Self {
            drag: DragSize::new(src.long_side()),
            src,
            own: Map::new(),
            preset: presets::PRESETS[0].name,
            amount: 100.0,
            now: Map::new(),
            open,
            channel: 0,
            point: None,
            mix: 0,
            picking: false,
            live: Live::default(),
            compare_was: st.view.compare,
            strips: OnceCell::new(),
        };
        d.read();
        Ok(d)
    }

    fn params(&self) -> DevelopParams {
        let mut v = self.own.clone();
        v.insert("preset".into(), json!(self.preset));
        v.insert("presetAmount".into(), json!(self.amount));
        DevelopParams::from_json(&Value::Object(v)).map(|p| p.0).unwrap_or_default()
    }

    /// Reads the values for the controls again.
    fn read(&mut self) {
        self.now = match json!(self.params()) {
            Value::Object(m) => m,
            _ => Map::new(),
        };
    }

    fn value(&self, key: &str) -> f32 {
        self.now.get(key).and_then(Value::as_f64).unwrap_or(0.0) as f32
    }

    fn on(&self, key: &str) -> bool {
        self.now.get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    fn text(&self, key: &str) -> &str {
        self.now.get(key).and_then(Value::as_str).unwrap_or("")
    }

    fn put(&mut self, key: &str, v: Value) {
        self.own.insert(key.to_string(), v);
        self.read();
    }

    /// The keys of a section that differ from the default values.
    fn changed(&self, section: usize) -> Vec<String> {
        static BASE: LazyLock<Value> = LazyLock::new(|| json!(DevelopParams::default()));
        let mine = |k: &str| {
            KEYS[section].iter().any(|p| match section {
                // The color mixer and the color section have keys with the same start.
                LIGHT | COLOR => k == *p,
                MIXER => k.starts_with(p) && k.len() > p.len(),
                _ => k.starts_with(p),
            })
        };
        self.now.iter().filter(|(k, v)| mine(k) && BASE.get(k.as_str()) != Some(*v)).map(|(k, _)| k.clone()).collect()
    }

    fn reset_section(&mut self, st: &mut AppState, section: usize) {
        static BASE: LazyLock<Value> = LazyLock::new(|| json!(DevelopParams::default()));
        for k in self.changed(section) {
            self.own.insert(k.clone(), BASE[k.as_str()].clone());
        }
        self.point = None;
        self.read();
        self.refresh(st, Edit::End);
    }

    /// Calculates the picture for the canvas.
    fn refresh(&mut self, st: &mut AppState, phase: Edit) {
        if phase == Edit::Begin || !self.live.due(phase) {
            return;
        }
        let p = self.params();
        let side = if phase == Edit::End { self.src.long_side() } else { self.drag.side() };
        let px = &self.src.px;
        let out = self.live.time(|| {
            let out = develop::preview(px, &p, &RenderOptions::default(), side).0;
            ws::resized(&out, px.w, px.h)
        });
        if phase == Edit::Change {
            self.drag.adapt(self.live.cost());
        }
        self.src.show(st, out);
    }

    fn small_frame(&self) -> Frame {
        Frame::from_surface(&ws::reduced(&self.src.px, SMALL))
    }

    /// Finds the values of the Light section from the picture.
    fn auto_light(&mut self, st: &mut AppState) {
        let found = json!(auto::tone(&self.small_frame(), false));
        for k in KEYS[LIGHT].iter().chain(&["vibrance"]) {
            self.own.insert(k.to_string(), found[*k].clone());
        }
        self.read();
        self.refresh(st, Edit::End);
    }

    fn set_white(&mut self, st: &mut AppState, (temperature, tint): (f32, f32)) {
        self.own.insert("temperature".into(), json!(temperature.round()));
        self.own.insert("tint".into(), json!(tint.round()));
        self.read();
        self.refresh(st, Edit::End);
    }

    fn set_preset(&mut self, st: &mut AppState, name: &'static str) {
        self.preset = name;
        self.own.clear();
        self.point = None;
        self.amount = 100.0;
        self.read();
        self.refresh(st, Edit::End);
    }

    // ---- Curve ----

    fn points(&self) -> Vec<[f32; 2]> {
        let list = self.now.get(CURVES[self.channel]).and_then(|v| serde_json::from_value::<Vec<[f32; 2]>>(v.clone()).ok()).unwrap_or_default();
        if list.len() < 2 { vec![[0.0, 0.0], [255.0, 255.0]] } else { list }
    }

    fn set_points(&mut self, points: &[[f32; 2]]) {
        let plain = points == [[0.0, 0.0], [255.0, 255.0]];
        self.put(CURVES[self.channel], if plain { json!([]) } else { json!(points) });
    }

    /// One event of a drag on the curve. `at` is the position on the graph.
    fn drag_curve(&mut self, st: &mut AppState, at: [f32; 2], phase: Phase) {
        let mut points = self.points();
        let value = [(at[0] / INNER * 255.0).clamp(0.0, 255.0).round(), (255.0 - at[1] / CURVE_H * 255.0).clamp(0.0, 255.0).round()];
        if phase == Phase::Down {
            let near = |p: &[f32; 2]| distance([p[0] / 255.0 * INNER, (1.0 - p[1] / 255.0) * CURVE_H], at);
            let hit = (0..points.len()).filter(|i| near(&points[*i]) < 12.0).min_by(|a, b| near(&points[*a]).total_cmp(&near(&points[*b])));
            self.point = hit.or_else(|| {
                if points.len() >= 16 || points.iter().any(|p| (p[0] - value[0]).abs() < 3.0) {
                    return None;
                }
                let i = points.iter().position(|p| p[0] > value[0]).unwrap_or(points.len());
                points.insert(i, value);
                Some(i)
            });
            if hit.is_some() {
                return;
            }
        }
        let Some(i) = self.point.filter(|i| *i < points.len()) else { return };
        let end = i == 0 || i + 1 == points.len();
        // A point that leaves the graph disappears. The two ends always stay.
        let far = at[0] < -24.0 || at[0] > INNER + 24.0 || at[1] < -24.0 || at[1] > CURVE_H + 24.0;
        if phase == Phase::Up && far && !end {
            points.remove(i);
            self.point = None;
        } else {
            let lo = if i == 0 { 0.0 } else { points[i - 1][0] + 1.0 };
            let hi = if i + 1 == points.len() { 255.0 } else { points[i + 1][0] - 1.0 };
            points[i] = [value[0].clamp(lo, hi.max(lo)), value[1]];
        }
        self.set_points(&points);
        self.refresh(st, if phase == Phase::Up { Edit::End } else { Edit::Change });
    }

    // ---- Views ----

    fn slide(&self, ui: &Ui, key: &'static str, name: &str) -> El {
        self.slide_on(ui, key, name, None)
    }

    fn slide_on(&self, ui: &Ui, key: &'static str, name: &str, strip: Option<&Pixels>) -> El {
        let Some(ParamSpec { kind: ParamKind::Float { min, max, default }, unit, .. }) = SPECS.get(key) else { return el() };
        let unit = match unit {
            Unit::Pixels => "px",
            Unit::Percent => "%",
            Unit::Degrees => "°",
            Unit::None => "",
        };
        let n = Num::new(self.value(key), *min, *max, unit);
        let n = if max - min <= 10.0 { n.step(0.05, 2) } else { n };
        let set = move |st: &mut AppState, v: f32, phase: Edit| {
            with(st, |d, st| {
                if phase != Edit::Begin {
                    d.put(key, json!((v as f64 * 100.0).round() / 100.0));
                    d.refresh(st, phase);
                }
            });
        };
        let id = format!("raw-{key}");
        match strip {
            Some(px) => ui.slider_on(&id, name, n, *default, INNER, px, set),
            None => ui.slider(&id, name, n, *default, INNER, set),
        }
    }

    fn switch(&self, ui: &Ui, key: &'static str, name: &str) -> El {
        ui.switch_row(format!("raw-{key}"), name, self.on(key), move |st, on| {
            with(st, |d, st| {
                d.put(key, json!(on));
                d.refresh(st, Edit::End);
            });
        })
    }

    fn presets(&self, ui: &Ui) -> El {
        let current = PRESETS.iter().position(|p| *p == self.preset).unwrap_or(0);
        let mut out = col().w(INNER).child(ws::choice(ui, "raw-preset", "Preset", &PRESETS, current, |st, i| {
            with(st, |d, st| {
                if let Some(name) = PRESETS.get(i).copied().filter(|n| !n.is_empty()) {
                    d.set_preset(st, name);
                }
            });
        }));
        if current != 0 {
            out = out.child(ui.slider("raw-amount", "Amount", Num::new(self.amount, 0.0, 200.0, "%"), 100.0, INNER, |st, v, phase| {
                with(st, |d, st| {
                    if phase != Edit::Begin {
                        d.amount = v;
                        d.read();
                        d.refresh(st, phase);
                    }
                });
            }));
        }
        out
    }

    fn histogram(&self, ui: &Ui) -> El {
        const H: f32 = 72.0;
        let t = ui.t;
        let h = ui.s.histogram();
        let channels = [(&h.r, rgba(235, 96, 88, 0.62)), (&h.g, rgba(104, 196, 116, 0.55)), (&h.b, rgba(88, 142, 240, 0.62))];
        // The two end values are often much higher than the rest. They must not make the rest small.
        let top = channels.iter().flat_map(|(c, _)| c.iter().skip(2).take(252)).copied().max().unwrap_or(1).max(1) as f32;
        let mut shape = Shape::new();
        for (c, color) in channels {
            for x in 0..INNER as usize {
                let i = (x * c.len() / INNER as usize).min(c.len().saturating_sub(1));
                let v = c.get(i).map_or(0.0, |v| (*v as f32 / top).min(1.0).sqrt()) * (H - 6.0);
                if v >= 0.5 {
                    shape = shape.rect([x as f32, H - v, 1.0, v], color);
                }
            }
        }
        el().size(INNER, H).radius(size::R_FIELD).clip_rounded(size::R_FIELD).fill(t.stage).child(canvas(shape))
    }

    fn light(&self, ui: &Ui) -> El {
        ws::group_body()
            .child(self.slide(ui, "exposure", "Exposure"))
            .child(self.slide(ui, "contrast", "Contrast"))
            .child(self.slide(ui, "highlights", "Highlights"))
            .child(self.slide(ui, "shadows", "Shadows"))
            .child(self.slide(ui, "whites", "Whites"))
            .child(self.slide(ui, "blacks", "Blacks"))
    }

    fn color(&self, ui: &Ui) -> El {
        let s = self.strips();
        let gray = self.text("profile") == "monochrome";
        let mut out = ws::group_body().child(ui.segmented("raw-profile", &["Color", "Black and white"], gray as usize, INNER, |st, i| {
            with(st, |d, st| {
                d.put("profile", json!(["color", "monochrome"][i]));
                d.refresh(st, Edit::End);
            });
        }));
        out = out
            .child(
                row().w(INNER).h(28.0).items_center().justify_between().child(ui.label2("White balance")).child(
                    row()
                        .gap(4.0)
                        .child(ui.icon_btn("raw-pick", &icons::EYEDROPPER, "Select a neutral gray in the picture", Look::on(self.picking)).on_press(
                            |st: &mut AppState| {
                                with(st, |d, _| d.picking ^= true);
                            },
                        ))
                        .child(ui.btn("raw-white-auto", "Auto", Button::Secondary).on_press(|st: &mut AppState| {
                            with(st, |d, st| {
                                let found = auto::white_balance_sliders(&d.small_frame());
                                d.set_white(st, found);
                            });
                        })),
                ),
            )
            .child(self.slide_on(ui, "temperature", "Temperature", Some(&s.temperature)))
            .child(self.slide_on(ui, "tint", "Tint", Some(&s.tint)));
        if !gray {
            out = out.child(self.slide(ui, "vibrance", "Vibrance")).child(self.slide(ui, "saturation", "Saturation"));
        }
        out
    }

    fn effects(&self, ui: &Ui) -> El {
        let mut out = ws::group_body()
            .child(self.slide(ui, "texture", "Texture"))
            .child(self.slide(ui, "clarity", "Clarity"))
            .child(self.slide(ui, "dehaze", "Dehaze"))
            .child(self.slide(ui, "vignetteAmount", "Vignette"));
        // The shape of an effect is useful only when the effect is visible.
        if self.value("vignetteAmount") != 0.0 {
            out = out
                .child(self.slide(ui, "vignetteMidpoint", "Vignette midpoint"))
                .child(self.slide(ui, "vignetteRoundness", "Vignette roundness"))
                .child(self.slide(ui, "vignetteFeather", "Vignette feather"))
                .child(self.slide(ui, "vignetteHighlights", "Keep highlights"));
        }
        out = out.child(self.slide(ui, "grainAmount", "Grain"));
        if self.value("grainAmount") != 0.0 {
            out = out.child(self.slide(ui, "grainSize", "Grain size")).child(self.slide(ui, "grainRoughness", "Grain roughness"));
        }
        out
    }

    fn curve(&self, ui: &Ui) -> El {
        let t = ui.t;
        let points = self.points();
        let color = [t.text, rgb(236, 104, 96), rgb(104, 196, 116), rgb(104, 152, 244)][self.channel];
        let place = |p: [f32; 2]| [p[0] / 255.0 * INNER, (1.0 - p[1] / 255.0) * CURVE_H];
        let mut shape = Shape::new();
        for i in 1..4 {
            let k = i as f32 / 4.0;
            shape = shape.line([k * INNER, 0.0], [k * INNER, CURVE_H], 1.0, LineCap::Butt, t.line).line(
                [0.0, k * CURVE_H],
                [INNER, k * CURVE_H],
                1.0,
                LineCap::Butt,
                t.line,
            );
        }
        {
            let h = ui.s.histogram();
            let c = [&h.luma, &h.r, &h.g, &h.b][self.channel];
            let top = c.iter().skip(2).take(252).copied().max().unwrap_or(1).max(1) as f32;
            for x in (0..INNER as usize).step_by(2) {
                let v = c.get(x * 255 / INNER as usize).map_or(0.0, |v| (*v as f32 / top).min(1.0).sqrt()) * CURVE_H * 0.7;
                shape = shape.rect([x as f32, CURVE_H - v, 2.0, v], alpha(t.text, 0.07));
            }
        }
        shape = shape.line([0.0, CURVE_H], [INNER, 0.0], 1.0, LineCap::Butt, t.line_strong);
        let c = MonotoneCurve::new(&points);
        let line: Vec<[f32; 2]> = (0..=76).map(|i| place([i as f32 / 76.0 * 255.0, c.eval(i as f64 / 76.0) as f32 * 255.0])).collect();
        shape = shape.stroke_with(line, false, 1.5, LineCap::Round, color);
        for (i, p) in points.iter().enumerate() {
            shape = handles::knob(shape, place(*p), self.point == Some(i));
        }
        let graph = el()
            .key("raw-curve")
            .role("img")
            .help("Curve. Press to add a point, drag a point out of the graph to remove it".to_string())
            .size(INNER, CURVE_H)
            .radius(size::R_FIELD)
            .fill(t.stage)
            .border(1.0, t.line)
            .hit()
            .on_drag(|st: &mut AppState, d: &mut Drag, _| {
                let (at, phase) = ([d.x, d.y], d.phase);
                with(st, |c, st| c.drag_curve(st, at, phase));
            })
            .child(canvas(shape));
        let mut out = ws::group_body()
            .child(ui.segmented("raw-channel", &["RGB", "Red", "Green", "Blue"], self.channel, INNER, |st, i| {
                with(st, |d, _| {
                    d.channel = i;
                    d.point = None;
                });
            }))
            .child(graph);
        if let Some(p) = self.point.and_then(|i| points.get(i)) {
            let field = |key: &'static str, name: &'static str, axis: usize| {
                ui.num_field(key, name, Num::new(p[axis], 0.0, 255.0, ""), 92.0, move |st, v, phase| {
                    with(st, |d, st| {
                        let mut points = d.points();
                        let Some(i) = d.point.filter(|i| *i < points.len()) else { return };
                        if phase == Edit::Begin {
                            return;
                        }
                        let lo = if i == 0 { 0.0 } else { points[i - 1][0] + 1.0 };
                        let hi = if i + 1 == points.len() { 255.0 } else { points[i + 1][0] - 1.0 };
                        points[i][axis] = if axis == 0 { v.clamp(lo, hi.max(lo)) } else { v };
                        d.set_points(&points);
                        d.refresh(st, phase);
                    });
                })
            };
            let inner = self.point.is_some_and(|i| i > 0 && i + 1 < points.len());
            out = out.child(
                row()
                    .w(INNER)
                    .h(size::BUTTON_H)
                    .gap(8.0)
                    .items_center()
                    .child(field("raw-in", "Input", 0))
                    .child(field("raw-out", "Output", 1))
                    .child(ui.spacer())
                    .child({
                        let b = ui.icon_btn("raw-point-delete", &icons::TRASH, "Remove the point", Look::enabled(inner));
                        if inner {
                            b.on_press(|st: &mut AppState| {
                                with(st, |d, st| {
                                    let mut points = d.points();
                                    if let Some(i) = d.point.take().filter(|i| *i > 0 && i + 1 < points.len()) {
                                        points.remove(i);
                                        d.set_points(&points);
                                        d.refresh(st, Edit::End);
                                    }
                                });
                            })
                        } else {
                            b
                        }
                    }),
            );
        }
        if self.channel == 0 {
            out = out
                .child(self.slide(ui, "curveHighlights", "Highlights"))
                .child(self.slide(ui, "curveLights", "Lights"))
                .child(self.slide(ui, "curveDarks", "Darks"))
                .child(self.slide(ui, "curveShadows", "Shadows"));
        }
        out
    }

    fn mixer(&self, ui: &Ui) -> El {
        static NAMES: LazyLock<[[&'static str; 8]; 4]> = LazyLock::new(|| {
            // The keys of the engine, for example `hueRed`.
            [MIXES[0], MIXES[1], MIXES[2], "gray"].map(|k| COLORS.map(|c| SPECS.get_key_value(format!("{k}{c}").as_str()).map_or("", |(k, _)| *k)))
        });
        let s = self.strips();
        if self.text("profile") == "monochrome" {
            return (0..8).fold(ws::group_body(), |out, i| out.child(self.slide_on(ui, NAMES[3][i], COLORS[i], Some(&s.mix[2][i]))));
        }
        let head =
            ws::group_body().child(ui.segmented("raw-mix", &["Hue", "Saturation", "Luminance"], self.mix, INNER, |st, i| with(st, |d, _| d.mix = i)));
        (0..8).fold(head, |out, i| out.child(self.slide_on(ui, NAMES[self.mix][i], COLORS[i], Some(&s.mix[self.mix][i]))))
    }

    fn wheel(&self, ui: &Ui, i: usize) -> El {
        let t = ui.t;
        let (key, name) = WHEELS[i];
        let (hue, sat) = (self.value(&format!("{key}Hue")), self.value(&format!("{key}Saturation")));
        let r = WHEEL * 0.5;
        let a = hue.to_radians();
        let at = [r + a.cos() * (r - 5.0) * sat / 100.0, r - a.sin() * (r - 5.0) * sat / 100.0];
        let set = move |st: &mut AppState, d: &mut Drag, _: &mut rune::Tx| {
            let (x, y) = (d.x - r, r - d.y);
            let phase = match d.phase {
                Phase::Up => Edit::End,
                _ => Edit::Change,
            };
            with(st, |c, st| {
                let s = (x.hypot(y) / (r - 5.0) * 100.0).min(100.0).round();
                c.own.insert(format!("{key}Hue"), json!(y.atan2(x).to_degrees().rem_euclid(360.0).round()));
                c.put(&format!("{key}Saturation"), json!(if s < 3.0 { 0.0 } else { s }));
                c.refresh(st, phase);
            });
        };
        col()
            .w(WHEEL)
            .gap(6.0)
            .items_center()
            .child(ui.label2(name))
            .child(
                el().key(format!("raw-wheel-{i}"))
                    .role("slider")
                    .help(format!("{name}: hue and saturation. Drag from the center"))
                    .size(WHEEL, WHEEL)
                    .hit()
                    .on_drag(set)
                    .child(
                        el().size(WHEEL, WHEEL)
                            .radius(r)
                            .clip_rounded(r)
                            .child(el().w_full().h_full().pixels_fit(&self.strips().wheel, SurfaceFit::Fill)),
                    )
                    .child(el().absolute(at[0] - 5.0, at[1] - 5.0).size(10.0, 10.0).radius(5.0).fill(t.knob).border(1.0, rgba(0, 0, 0, 0.5))),
            )
            .child(ui.hint(if sat == 0.0 { "Neutral".to_string() } else { format!("{hue:.0}° · {sat:.0}") }))
    }

    fn grading(&self, ui: &Ui) -> El {
        let wheels = (0..3).fold(row().w(INNER).justify_between(), |r, i| r.child(self.wheel(ui, i)));
        ws::group_body()
            .child(wheels)
            .child(self.slide(ui, "gradeShadowsLuminance", "Shadow luminance"))
            .child(self.slide(ui, "gradeMidtonesLuminance", "Midtone luminance"))
            .child(self.slide(ui, "gradeHighlightsLuminance", "Highlight luminance"))
            .child(self.slide(ui, "gradeBlending", "Blending"))
            .child(self.slide(ui, "gradeBalance", "Balance"))
    }

    fn detail(&self, ui: &Ui) -> El {
        let mut out = ws::group_body().child(self.slide(ui, "sharpenAmount", "Sharpening"));
        if self.value("sharpenAmount") != 0.0 {
            out = out.child(self.slide(ui, "sharpenRadius", "Radius")).child(self.slide(ui, "sharpenDetail", "Detail")).child(self.slide(
                ui,
                "sharpenMasking",
                "Masking",
            ));
        }
        out = out.child(self.slide(ui, "noiseLuminance", "Noise reduction"));
        if self.value("noiseLuminance") != 0.0 {
            out = out.child(self.slide(ui, "noiseDetail", "Keep detail")).child(self.slide(ui, "noiseContrast", "Keep contrast"));
        }
        out = out.child(self.slide(ui, "noiseColor", "Color noise reduction"));
        if self.value("noiseColor") != 0.0 {
            out = out.child(self.slide(ui, "noiseColorDetail", "Keep color detail"));
        }
        out
    }

    fn optics(&self, ui: &Ui) -> El {
        ws::group_body()
            .child(self.slide(ui, "lensDistortion", "Distortion"))
            .child(self.slide(ui, "lensVignette", "Vignetting"))
            .child(self.slide(ui, "lensVignetteMidpoint", "Vignetting midpoint"))
            .child(self.switch(ui, "removeCa", "Remove chromatic aberration"))
            .child(self.slide(ui, "caRedCyan", "Red and cyan fringe"))
            .child(self.slide(ui, "caBlueYellow", "Blue and yellow fringe"))
            .child(self.slide(ui, "defringePurple", "Remove purple edges"))
            .child(self.slide(ui, "defringeGreen", "Remove green edges"))
    }

    fn geometry(&self, ui: &Ui) -> El {
        let mode = UPRIGHT.iter().position(|(k, _)| *k == self.text("upright")).unwrap_or(0);
        ws::group_body()
            .child(ui.segmented("raw-upright", &UPRIGHT.map(|u| u.1), mode, INNER, |st, i| {
                with(st, |d, st| {
                    d.put("upright", json!(UPRIGHT[i].0));
                    d.refresh(st, Edit::End);
                });
            }))
            .child(self.slide(ui, "transformVertical", "Vertical"))
            .child(self.slide(ui, "transformHorizontal", "Horizontal"))
            .child(self.slide(ui, "transformRotate", "Rotate"))
            .child(self.slide(ui, "transformAspect", "Aspect"))
            .child(self.slide(ui, "transformScale", "Scale"))
            .child(self.slide(ui, "transformX", "Offset X"))
            .child(self.slide(ui, "transformY", "Offset Y"))
            .child(self.switch(ui, "fillFrame", "Fill the frame"))
    }

    fn strips(&self) -> &Strips {
        self.strips.get_or_init(|| {
            const N: u32 = 64;
            let strip = |f: &dyn Fn(f32) -> [u8; 3]| {
                let data = (0..N).flat_map(|i| {
                    let [r, g, b] = f(i as f32 / (N - 1) as f32);
                    [r, g, b, 255]
                });
                Pixels::from_rgba(N, 1, data.collect())
            };
            let mix3 = |a: [u8; 3], b: [u8; 3], k: f32| -> [u8; 3] {
                std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * k).round() as u8)
            };
            let through =
                |a: [u8; 3], b: [u8; 3], c: [u8; 3], k: f32| -> [u8; 3] { if k < 0.5 { mix3(a, b, k * 2.0) } else { mix3(b, c, k * 2.0 - 1.0) } };
            let hsv = |h: f32, s: f32, v: f32| {
                let c = hsv_to_rgba(h.rem_euclid(360.0), s, v);
                [c.r, c.g, c.b]
            };
            let hue = |i: usize| hsv(HUES[i], 0.62, 0.86);
            let gray = [150, 150, 150];
            Strips {
                temperature: strip(&|k| through([72, 120, 206], gray, [226, 178, 74], k)),
                tint: strip(&|k| through([92, 172, 98], gray, [198, 96, 188], k)),
                mix: [
                    std::array::from_fn(|i| {
                        let before = HUES[(i + 7) % 8] - if i == 0 { 360.0 } else { 0.0 };
                        let after = HUES[(i + 1) % 8] + if i == 7 { 360.0 } else { 0.0 };
                        let at = |k: f32| if k < 0.5 { before + (HUES[i] - before) * (0.5 + k) } else { HUES[i] + (after - HUES[i]) * (k - 0.5) };
                        strip(&|k| hsv(at(k), 0.62, 0.86))
                    }),
                    std::array::from_fn(|i| strip(&|k| mix3(gray, hue(i), k))),
                    std::array::from_fn(|i| strip(&|k| through([28, 28, 28], hue(i), [244, 244, 244], k))),
                ],
                wheel: {
                    let n = (WHEEL * 2.0) as u32;
                    let c = n as f32 * 0.5;
                    let data = (0..n * n).flat_map(|i| {
                        let (x, y) = ((i % n) as f32 + 0.5 - c, c - (i / n) as f32 - 0.5);
                        let s = (x.hypot(y) / c).min(1.0);
                        let [r, g, b] = hsv(y.atan2(x).to_degrees(), s * 0.72, 0.78);
                        [r, g, b, 255]
                    });
                    Pixels::from_rgba(n, n, data.collect())
                },
            }
        })
    }

    fn finish(&self, st: &mut AppState) {
        st.view.compare = self.compare_was;
    }
}

impl Dialog for CameraRaw {
    fn title(&self, _st: &AppState) -> String {
        "Camera Raw".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Workspace { w: W }
    }

    fn view(&self, ui: &Ui) -> El {
        let mut body = col().w(INNER).child(self.presets(ui)).child(ui.gap(8.0)).child(self.histogram(ui)).child(ui.gap(12.0));
        for (i, name) in SECTIONS.iter().enumerate() {
            let changed = !self.changed(i).is_empty();
            let mut tools = row().gap(4.0).items_center();
            if changed {
                tools = tools.child(ws::reset_btn(ui, &format!("raw-reset-{i}"), &format!("Reset {}", name.to_lowercase()), move |st| {
                    with(st, |d, st| d.reset_section(st, i))
                }));
            }
            if i == LIGHT && self.open[i] {
                tools = tools.child(ui.btn("raw-auto", "Auto", Button::Secondary).on_press(|st: &mut AppState| with(st, |d, st| d.auto_light(st))));
            }
            body = body.child(ui.hr()).child(ws::group_head(ui, &format!("raw-section-{i}"), name, self.open[i], Some(tools), move |st| {
                with(st, |d, _| d.open[i] ^= true)
            }));
            let mut part = motion::fold(col().key(format!("raw-fold-{i}")).w(INNER), self.open[i]);
            if self.open[i] {
                let content = match i {
                    LIGHT => self.light(ui),
                    COLOR => self.color(ui),
                    EFFECTS => self.effects(ui),
                    CURVE => self.curve(ui),
                    MIXER => self.mixer(ui),
                    GRADING => self.grading(ui),
                    DETAIL => self.detail(ui),
                    OPTICS => self.optics(ui),
                    GEOMETRY => self.geometry(ui),
                    _ => el(),
                };
                part = part.child(content).child(ui.gap(16.0));
            }
            body = body.child(part);
        }
        body
    }

    fn bar(&self, _ui: &Ui, bar: Bar) -> El {
        let note = if self.picking { "Press on an area that must be neutral gray." } else { "Drag a value, or press a number to type it." };
        bar.title(&icons::CAMERA, "Camera Raw").sep().note(note).finish()
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let comparing = ui.s.view.compare.is_some();
        let edited = !self.params().is_neutral();
        let reset = ui.icon_btn("raw-reset", &icons::RESET, "Reset all values", Look::enabled(edited));
        let reset = if edited { reset.on_press(|st: &mut AppState| with(st, |d, st| d.set_preset(st, presets::PRESETS[0].name))) } else { reset };
        Some(
            row()
                .gap(2.0)
                .items_center()
                .child(ui.icon_btn("raw-compare", &icons::COMPARE, "Show before and after side by side", Look::on(comparing)).on_press(
                    move |st: &mut AppState| {
                        st.view.compare = if comparing { None } else { Some(0.5) };
                    },
                ))
                .child(reset),
        )
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let p = self.params();
        if p.is_neutral() {
            self.finish(st);
            st.preview_cancel();
            return true;
        }
        let done = if studio5::area_of("filter.cameraRaw").is_some() {
            st.preview_commit("filter.cameraRaw", &p.to_compact_json()).map(|_| ())
        } else {
            st.preview_cancel();
            studio5::edit::edit_active(st.session_mut(), "Camera Raw Filter", |s: &Surface| {
                Ok(develop::develop_surface(s, &p, &RenderOptions::default()).0)
            })
        };
        match done {
            Ok(()) => {
                self.finish(st);
                true
            }
            Err(e) => {
                st.error(format!("The filter did not run. {e}"));
                false
            }
        }
    }

    fn cancel(&mut self, st: &mut AppState) {
        self.finish(st);
    }

    fn stage_input(&mut self, st: &mut AppState, e: &StageInput) -> bool {
        if !self.picking {
            return false;
        }
        if e.up() && !e.cancelled {
            let p = self.src.local(e.doc);
            let at = [p[0] / self.src.px.w as f32, p[1] / self.src.px.h as f32];
            if at.iter().all(|v| (0.0..1.0).contains(v)) {
                self.picking = false;
                let found = auto::picked_white_balance(&self.small_frame(), at);
                self.set_white(st, found);
            }
        }
        true
    }

    fn overlay(&self, ui: &Ui, _xf: &ViewXform, shape: Shape) -> Shape {
        match ui.s.hover {
            Some(at) if self.picking => handles::clear_line(shape, &handles::circle(at, 9.0, 32), true),
            _ => shape,
        }
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn scene(st: &mut AppState, f: impl FnOnce(&mut CameraRaw)) {
        ws::flatten(st);
        open(st);
        with(st, |d, st| {
            f(d);
            d.read();
            d.refresh(st, Edit::End);
        });
    }
    vec![
        ("camera_raw", |st| {
            scene(st, |d| {
                for (k, v) in [("exposure", 0.35), ("contrast", 18.0), ("shadows", 40.0), ("temperature", 14.0), ("vibrance", 26.0)] {
                    d.put(k, json!(v));
                }
            });
        }),
        ("camera_raw_curve", |st| {
            scene(st, |d| {
                d.open = std::array::from_fn(|i| i == CURVE || i == GRADING);
                d.set_points(&[[0.0, 14.0], [70.0, 54.0], [180.0, 206.0], [255.0, 250.0]]);
                d.point = Some(2);
                for (k, v) in
                    [("gradeShadowsHue", 215.0), ("gradeShadowsSaturation", 42.0), ("gradeHighlightsHue", 38.0), ("gradeHighlightsSaturation", 34.0)]
                {
                    d.put(k, json!(v));
                }
            });
        }),
        ("camera_raw_mixer", |st| {
            scene(st, |d| {
                d.open = std::array::from_fn(|i| i == MIXER || i == DETAIL);
                d.preset = "Teal and Orange";
                d.put("hueBlue", json!(-30.0));
                d.put("saturationOrange", json!(24.0));
                d.put("sharpenAmount", json!(60.0));
            });
        }),
        ("camera_raw_optics", |st| {
            scene(st, |d| {
                d.open = std::array::from_fn(|i| i == OPTICS || i == GEOMETRY);
                d.put("transformRotate", json!(3.0));
                d.put("fillFrame", json!(true));
            });
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(st: &AppState) -> Vec<u8> {
        st.session().doc.layers[0].pixels.data.clone()
    }

    fn slide(st: &mut AppState, key: &'static str, values: &[f32]) {
        for v in values {
            with(st, |d, st| {
                d.put(key, json!(v));
                d.refresh(st, Edit::Change);
            });
        }
        with(st, |d, st| d.refresh(st, Edit::End));
    }

    #[test]
    fn a_change_is_visible_and_confirm_makes_one_undo_step() {
        let mut st = ws::picture();
        let (before, steps) = (pixels(&st), st.session().past.len());
        open(&mut st);
        assert_eq!(pixels(&st), before, "a new workspace changes nothing");
        slide(&mut st, "exposure", &[0.5, 1.0, 1.5]);
        assert_ne!(pixels(&st), before);
        assert_eq!(st.session().past.len(), steps);
        assert!(st.confirm_dialog());
        assert!(st.dialog.is_none());
        assert_ne!(pixels(&st), before);
        assert_eq!(st.session().past.len(), steps + 1);
        st.cmd("edit.undo");
        assert_eq!(pixels(&st), before);
    }

    #[test]
    fn cancel_brings_the_document_and_the_view_back() {
        let mut st = ws::picture();
        let before = pixels(&st);
        open(&mut st);
        slide(&mut st, "clarity", &[60.0]);
        st.view.compare = Some(0.5);
        assert!(st.cancel_dialog());
        assert_eq!(pixels(&st), before);
        assert!(!st.session().dirty && st.view.compare.is_none());
    }

    #[test]
    fn confirm_without_a_change_makes_no_undo_step() {
        let mut st = ws::picture();
        let steps = st.session().past.len();
        open(&mut st);
        slide(&mut st, "exposure", &[1.0, 0.0]);
        st.confirm_dialog();
        assert_eq!(st.session().past.len(), steps);
        assert!(st.dialog.is_none());
    }

    #[test]
    fn each_section_knows_its_values_and_can_reset_them() {
        let mut st = ws::picture();
        open(&mut st);
        for (section, key) in [
            (LIGHT, "exposure"),
            (COLOR, "saturation"),
            (EFFECTS, "grainAmount"),
            (MIXER, "saturationRed"),
            (GRADING, "gradeBalance"),
            (DETAIL, "noiseColor"),
            (OPTICS, "lensDistortion"),
            (GEOMETRY, "transformX"),
            (CURVE, "curveLights"),
        ] {
            with(&mut st, |d, st| {
                d.put(key, json!(3.0));
                assert!((0..9).filter(|s| !d.changed(*s).is_empty()).eq([section]), "{key}");
                d.reset_section(st, section);
                assert!(d.params().is_neutral(), "{key}");
            });
        }
    }

    #[test]
    fn a_preset_gives_values_and_own_values_win() {
        let mut st = ws::picture();
        open(&mut st);
        with(&mut st, |d, st| {
            d.set_preset(st, "Golden Hour");
            let contrast = d.value("contrast");
            assert!(contrast > 0.0);
            d.put("exposure", json!(-1.0));
            assert_eq!((d.value("exposure"), d.value("contrast")), (-1.0, contrast));
            d.amount = 50.0;
            d.read();
            assert_eq!((d.value("exposure"), d.value("contrast")), (-1.0, contrast * 0.5));
        });
        assert!(PRESETS.len() > 40 && PRESETS.contains(&""));
    }

    #[test]
    fn the_curve_gets_moves_and_loses_points() {
        let mut st = ws::picture();
        open(&mut st);
        with(&mut st, |d, st| {
            let at = |x: f32, y: f32| [x / 255.0 * INNER, (1.0 - y / 255.0) * CURVE_H];
            d.drag_curve(st, at(100.0, 160.0), Phase::Down);
            d.drag_curve(st, at(110.0, 170.0), Phase::Up);
            assert_eq!(d.points(), vec![[0.0, 0.0], [110.0, 170.0], [255.0, 255.0]]);
            // A press on the point does not move it. A drag past a neighbor stops before it.
            d.drag_curve(st, at(112.0, 168.0), Phase::Down);
            assert_eq!(d.points()[1], [110.0, 170.0]);
            d.drag_curve(st, at(300.0, 170.0), Phase::Move);
            assert_eq!(d.points()[1][0], 254.0);
            d.drag_curve(st, [INNER + 80.0, 10.0], Phase::Up);
            assert_eq!(d.points().len(), 2);
            assert!(d.params().is_neutral());
        });
    }

    #[test]
    fn automatic_functions_and_the_gray_picker_set_values() {
        let mut st = ws::picture();
        open(&mut st);
        with(&mut st, |d, st| {
            d.auto_light(st);
            assert!(!d.changed(LIGHT).is_empty());
            let found = auto::picked_white_balance(&d.small_frame(), [0.5, 0.9]);
            d.set_white(st, found);
            assert!(d.value("temperature") != 0.0 || d.value("tint") != 0.0);
        });
    }

    #[test]
    fn every_control_exists_in_the_engine() {
        for k in COLORS {
            for m in MIXES {
                assert!(SPECS.contains_key(format!("{m}{k}").as_str()), "{m}{k}");
            }
        }
    }

    #[test]
    fn small_and_unusual_documents_are_safe() {
        let mut st = AppState::new(true);
        st.add_doc(rattlecraft_engine::session::StudioSession::new_blank("One", 1, 1, rattlecraft_engine::color::Rgba8::white()));
        open(&mut st);
        slide(&mut st, "exposure", &[-2.0]);
        slide(&mut st, "transformRotate", &[10.0]);
        st.confirm_dialog();
        st.session_mut().doc.layers.clear();
        open(&mut st);
        assert!(st.dialog.is_none(), "no layer: a message and no window");
        assert_eq!(st.visible_toasts().count(), 1);
    }
}
