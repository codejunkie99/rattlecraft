//! The Brushes panel: brush presets, the settings of the tip, the pressure curve and a test area for the pen.

use std::path::PathBuf;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::formats_pro::BrushPreset;
use rattlecraft_engine::pro_tools::{BrushDynamics, apply_dynamic_brush_segment};
use rattlecraft_engine::raster::{Mask8, Surface};
use rattlecraft_engine::studio_pro4::PressureCurve;
use rune::{Cursor, Drag, El, LineCap, Phase, Shape, Tx, canvas, col, el, row};
use serde_json::json;

use super::W;
use crate::app::AppState;
use crate::commands;
use crate::tools::input::{Pen, pen_of};
use crate::tools::paint::MAX_SIZE;
use crate::tools::Tool;
use crate::ui::kit::scroll;
use crate::ui::tokens::size;
use crate::ui::{Look, Num, Ui, icons, measure};

/// A point of a stroke in the test area: its position and the pressure after the curve.
type Sample = ([f32; 2], f32);

#[derive(Default)]
pub struct State {
    /// The preset that the person selected last.
    preset: Option<usize>,
    /// The points of a changed pressure curve, and the curve of the session that they replace.
    curve: Option<(PressureCurve, Vec<[f32; 2]>)>,
    /// The point of the curve that moves, and the curve before the drag.
    point: Option<usize>,
    before: Option<(PressureCurve, Vec<[f32; 2]>)>,
    /// The strokes in the test area.
    test: Vec<Vec<Sample>>,
    /// The pen data of the last event in the test area.
    pen: Option<Pen>,
}

impl State {
    /// The name of the preset that the person selected last. The brush engine has the complete brush under this name.
    pub fn selected_name(&self, st: &AppState) -> Option<String> {
        Some(st.session().brushes.get(self.preset?)?.name.clone())
    }
}

/// The tool that the sliders change. Tools without a tip show the brush.
fn tool(st: &AppState) -> Tool {
    if st.tools.tool.has_tip() { st.tools.tool } else { Tool::Brush }
}

// ---- Presets ----

fn dynamics(p: &BrushPreset, old: BrushDynamics) -> BrushDynamics {
    BrushDynamics {
        spacing_pct: p.spacing_pct,
        size_jitter_pct: p.size_jitter_pct,
        angle_jitter_deg: p.angle_jitter_deg,
        scatter_px: p.scatter_px,
        flow_pct: p.flow_pct,
        roundness_pct: p.roundness_pct,
        ..old
    }
}

fn select(st: &mut AppState, i: usize) {
    let Some(p) = st.session().brushes.get(i).cloned() else { return };
    if !st.tools.tool.has_tip() {
        st.set_tool(Tool::Brush);
    }
    let t = tool(st);
    st.tools.paint.set_tip(t, |tip| {
        tip.size = p.radius as f32 * 2.0;
        tip.hardness = p.hardness as f32;
        tip.flow = p.flow_pct as f32;
    });
    let s = st.session_mut();
    s.brush_dynamics = dynamics(&p, s.brush_dynamics);
    st.panels.brushes.preset = Some(i);
}

/// The brush engine keeps imported brushes in its own library. The panel needs a simple copy of each brush.
pub fn copy_from_engine(st: &mut AppState, names: &[String]) {
    let s = st.session_mut();
    let Ok(list) = s.dispatch("brush.list", &json!({})) else { return };
    for name in names {
        let Ok(r) = s.dispatch("brush.select", &json!({"brush": name})) else { continue };
        let number = |key: &str, default: f64| r["brush"][key].as_f64().unwrap_or(default);
        s.brushes.push(BrushPreset {
            name: name.clone(),
            radius: (number("size", 24.0) * 0.5).round().max(1.0) as u32,
            hardness: r["brush"]["tip"]["hardness"].as_f64().unwrap_or(100.0).clamp(0.0, 100.0) as u8,
            spacing_pct: number("spacing", 25.0).round().max(1.0) as u32,
            roundness_pct: number("roundness", 100.0).round().max(1.0) as u32,
            scatter_px: 0,
            size_jitter_pct: 0,
            angle_jitter_deg: 0,
            flow_pct: number("flow", 100.0).clamp(0.0, 100.0) as u32,
        });
    }
    // The question above changed the current brush of the engine.
    if let Some(name) = list["current"].as_str() {
        let _ = s.dispatch("brush.select", &json!({"brush": name}));
    }
}

fn save_preset(st: &mut AppState) {
    let tip = st.tools.paint.tip(tool(st));
    let s = st.session_mut();
    let d = s.brush_dynamics;
    let n = (1..).find(|n| s.brushes.iter().all(|b| b.name != format!("Brush {n}"))).unwrap_or(1);
    s.brushes.push(BrushPreset {
        name: format!("Brush {n}"),
        radius: (tip.size * 0.5).round().max(1.0) as u32,
        hardness: tip.hardness.round() as u8,
        spacing_pct: d.spacing_pct,
        roundness_pct: d.roundness_pct,
        scatter_px: d.scatter_px,
        size_jitter_pct: d.size_jitter_pct,
        angle_jitter_deg: d.angle_jitter_deg,
        flow_pct: tip.flow.round() as u32,
    });
    let last = s.brushes.len() - 1;
    st.panels.brushes.preset = Some(last);
}

fn delete(st: &mut AppState, i: usize) {
    if i < st.session().brushes.len() {
        let p = st.session_mut().brushes.remove(i);
        st.panels.brushes.preset = None;
        st.info(format!("Deleted “{}”.", p.name));
    }
}

fn rename(st: &mut AppState, i: usize) {
    let Some(name) = st.session().brushes.get(i).map(|b| b.name.clone()) else { return };
    st.begin_typing("brush-name", &name, move |st, typed| {
        let typed = typed.trim().to_string();
        if let Some(b) = st.session_mut().brushes.get_mut(i).filter(|_| !typed.is_empty()) {
            b.name = typed;
        }
    });
}

fn export(st: &mut AppState, path: PathBuf) {
    let mut path = path;
    if path.extension().is_none() {
        path.set_extension("abr");
    }
    let shown = path.display().to_string();
    if st.apply("presets.exportAbr", &json!({"path": shown})).is_some() {
        st.info(format!("Saved {shown}"));
    }
}

/// A stroke in the form of an S, painted with the real tip of the engine. The size changes as with a pen.
fn stroke_picture(p: &BrushPreset, w: u32, h: u32, color: Rgba8) -> ([u32; 2], Vec<u8>) {
    let mut out = Surface::blank(w, h);
    let all = Mask8::new(1, 1, 255);
    let (fw, fh) = (w as f32, h as f32);
    let r = (p.radius as f32).min(fh * 0.3).max(1.0);
    // Scatter has pixels as its unit, so it becomes smaller together with the tip.
    let mut d = dynamics(p, BrushDynamics::default());
    d.scatter_px = (p.scatter_px as f32 * r / p.radius.max(1) as f32).min(fh * 0.4).round() as u32;
    let margin = r + d.scatter_px as f32 + 2.0;
    let at = |t: f32| [margin + (fw - 2.0 * margin) * t, fh * 0.5 - (t * std::f32::consts::TAU).sin() * fh * 0.17];
    let n = 28;
    for i in 0..n {
        let (a, b) = (at(i as f32 / n as f32), at((i + 1) as f32 / n as f32));
        let k = ((i as f32 + 0.5) / n as f32 * std::f32::consts::PI).sin();
        let radius = (r * (0.3 + 0.7 * k)).round().max(1.0) as u32;
        apply_dynamic_brush_segment(&mut out, a[0], a[1], b[0], b[1], radius, p.hardness, 255, color, d, 31 + i as u64 * 7, false, &all);
    }
    ([w, h], out.data)
}

// ---- Pressure ----

const CURVES: [PressureCurve; 4] = [PressureCurve::Off, PressureCurve::Soft, PressureCurve::Linear, PressureCurve::Firm];

/// Input and output from 0 to 1.
fn preset_points(c: PressureCurve) -> Vec<[f32; 2]> {
    match c {
        PressureCurve::Off => vec![[0.0, 1.0], [1.0, 1.0]],
        PressureCurve::Soft => vec![[0.0, 0.0], [0.3, 0.55], [1.0, 1.0]],
        PressureCurve::Linear => vec![[0.0, 0.0], [1.0, 1.0]],
        PressureCurve::Firm => vec![[0.0, 0.0], [0.55, 0.3], [1.0, 1.0]],
    }
}

fn points(st: &AppState) -> Vec<[f32; 2]> {
    let c = st.session().pressure_curve;
    match &st.panels.brushes.curve {
        Some((of, p)) if *of == c => p.clone(),
        _ => preset_points(c),
    }
}

/// The value of a curve. Between two points it is a cubic line that never goes above or below them.
fn eval(p: &[[f32; 2]], x: f32) -> f32 {
    let (Some(first), Some(last)) = (p.first(), p.last()) else { return x };
    if x <= first[0] {
        return first[1];
    }
    if x >= last[0] {
        return last[1];
    }
    let slope = |i: usize| (p[i + 1][1] - p[i][1]) / (p[i + 1][0] - p[i][0]).max(1e-4);
    let tangent = |i: usize| {
        if i == 0 {
            return slope(0);
        }
        if i == p.len() - 1 {
            return slope(i - 1);
        }
        let (a, b) = (slope(i - 1), slope(i));
        // The harmonic mean keeps the line between the points.
        if a * b <= 0.0 { 0.0 } else { 2.0 * a * b / (a + b) }
    };
    let i = p.windows(2).position(|w| x < w[1][0]).unwrap_or(p.len() - 2);
    let h = (p[i + 1][0] - p[i][0]).max(1e-4);
    let t = (x - p[i][0]) / h;
    let (t2, t3) = (t * t, t * t * t);
    let v = (2.0 * t3 - 3.0 * t2 + 1.0) * p[i][1] + (t3 - 2.0 * t2 + t) * h * tangent(i) + (3.0 * t2 - 2.0 * t3) * p[i + 1][1] + (t3 - t2) * h * tangent(i + 1);
    v.clamp(0.0, 1.0)
}

/// The pressure of the pen after the curve of this panel. Tools that paint use it.
pub fn pressure(st: &AppState, p: f32) -> f32 {
    eval(&points(st), p.clamp(0.0, 1.0))
}

fn set_curve(st: &mut AppState, c: PressureCurve) {
    st.panels.brushes.curve = None;
    st.session_mut().pressure_curve = c;
    send_curve(st);
}

/// Gives the points to the brush engine, if it has a curve of its own.
fn send_curve(st: &mut AppState) {
    const ID: &str = "paint.pressureCurve";
    if commands::exists(ID) {
        let (c, p) = (st.session().pressure_curve, points(st));
        st.apply(ID, &json!({"name": "custom", "points": p}));
        // The command also changes the simple setting. The panel needs the old one to know its points.
        st.session_mut().pressure_curve = c;
    }
}

const CURVE_H: f32 = 124.0;
const MAX_POINTS: usize = 16;

/// A drag in the graph moves a point, or adds one. A point that leaves the graph disappears.
fn curve_drag(st: &mut AppState, at: [f32; 2], phase: Phase, cancelled: bool) {
    if cancelled {
        let o = &mut st.panels.brushes;
        o.curve = o.before.take();
        o.point = None;
        return;
    }
    let mut p = points(st);
    let v = [(at[0] / W).clamp(0.0, 1.0), (1.0 - at[1] / CURVE_H).clamp(0.0, 1.0)];
    if phase == Phase::Down {
        st.panels.brushes.before = st.panels.brushes.curve.clone();
        let near = p.iter().position(|q| ((q[0] * W - at[0]).powi(2) + ((1.0 - q[1]) * CURVE_H - at[1]).powi(2)).sqrt() < 14.0);
        st.panels.brushes.point = near.or_else(|| {
            let i = p.iter().position(|q| q[0] > v[0]).unwrap_or(p.len() - 1).max(1);
            (p.len() < MAX_POINTS).then(|| {
                p.insert(i, v);
                i
            })
        });
    }
    let Some(i) = st.panels.brushes.point.filter(|i| *i < p.len()) else { return };
    let end = i == 0 || i == p.len() - 1;
    // The ends stay at the sides, and a point stays between its neighbors.
    let x = if end { p[i][0] } else { v[0].clamp(p[i - 1][0] + 0.02, (p[i + 1][0] - 0.02).max(p[i - 1][0] + 0.02)) };
    p[i] = [x, v[1]];
    let away = at[1] < -28.0 || at[1] > CURVE_H + 28.0 || at[0] < -28.0 || at[0] > W + 28.0;
    if phase == Phase::Up {
        st.panels.brushes.point = None;
        if away && !end {
            p.remove(i);
        }
    }
    st.panels.brushes.curve = Some((st.session().pressure_curve, p));
    if phase == Phase::Up {
        send_curve(st);
    }
}

// ---- Test area ----

const TEST_H: f32 = 96.0;

fn test_drag(st: &mut AppState, at: [f32; 2], pen: Pen, phase: Phase) {
    let at = [at[0].clamp(0.0, W), at[1].clamp(0.0, TEST_H)];
    let force = pen.pressure.map_or(0.5, |p| pressure(st, p));
    let o = &mut st.panels.brushes;
    // The release has no pressure, so it does not replace the last data.
    if phase != Phase::Up {
        o.pen = Some(pen);
    }
    if phase == Phase::Down {
        if o.test.len() >= 24 {
            o.test.remove(0);
        }
        o.test.push(Vec::new());
    }
    if let Some(line) = o.test.last_mut().filter(|l| l.len() < 4000 && phase != Phase::Up) {
        line.push((at, force));
    }
}

/// The text below the test area.
fn pen_text(pen: Option<Pen>) -> [String; 2] {
    let Some(p) = pen else { return ["Draw here to test your pen.".into(), String::new()] };
    if p.pressure.is_none() && p.tilt.is_none() && p.twist.is_none() {
        return ["This device sends no pen data.".into(), "The speed of the pointer replaces the pressure.".into()];
    }
    let part = |name: &str, v: Option<String>| format!("{name} {}", v.unwrap_or_else(|| "not sent".into()));
    [
        part("Pressure", p.pressure.map(|v| format!("{:.0}%", v * 100.0))),
        format!("{}, {}", part("Tilt", p.tilt.map(|t| format!("{:.0}° {:.0}°", t[0], t[1]))), part("twist", p.twist.map(|v| format!("{v:.0}°")))),
    ]
}

// ---- View ----

pub fn header(ui: &Ui) -> Option<El> {
    Some(
        row()
            .gap(2.0)
            .items_center()
            .child(ui.icon_btn_sm("brush-new", &icons::PLUS, "Save the current brush as a preset", Look::Idle).on_press(|st: &mut AppState| {
                st.commit_typing();
                save_preset(st);
            }))
            .child(ui.icon_btn_sm("brush-import", &icons::IMPORT, "Import brushes from an ABR file", Look::Idle).on_press(|st: &mut AppState, tx: &mut Tx| {
                st.commit_typing();
                st.pick_file(super::library::import_file);
                st.flush(tx);
            }))
            .child(ui.icon_btn_sm("brush-export", &icons::EXPORT, "Export all brushes to an ABR file", Look::Idle).on_press(|st: &mut AppState, tx: &mut Tx| {
                st.commit_typing();
                crate::dialogs::path::ask_new(st, "brushes", "Brushes", "abr", Box::new(export));
                st.flush(tx);
            })),
    )
}

pub fn view(ui: &Ui) -> El {
    col().w(W).child(presets(ui)).child(tip(ui)).child(shape_dynamics(ui)).child(pen(ui)).child(test_area(ui))
}

const ROW_H: f32 = 36.0;

fn presets(ui: &Ui) -> El {
    let st = ui.s;
    let list = &st.session().brushes;
    if list.is_empty() {
        let add = ui.action_btn("brush-first", &icons::PLUS, "Save the current brush").on_press(save_preset);
        return ui.empty("No brush presets", "A preset keeps the size, the shape and the dynamics of a brush.", Some(add));
    }
    let ink = if st.palette.theme().dark { Rgba8::new(226, 226, 226, 255) } else { Rgba8::new(38, 38, 38, 255) };
    let at = st.panels.brushes.preset.filter(|i| *i < list.len());
    // The list has its own scroll area, so that the sliders below stay visible.
    let many = list.len() > 5;
    let w = if many { W - 8.0 } else { W };
    let mut rows = col().w(w);
    for (i, b) in list.iter().enumerate() {
        let input = (&b.name, b.radius, b.hardness, b.spacing_pct, b.roundness_pct, b.scatter_px, b.size_jitter_pct, (b.angle_jitter_deg, b.flow_pct, ink.r));
        let px = st.panels.color.pictures.get(&format!("brush-{i}"), input, || stroke_picture(b, 224, 56, ink));
        let name_w = w - 8.0 - 112.0 - 10.0 - 44.0;
        rows = rows.child(
            row()
                .key(format!("brush-{i}"))
                .role("option")
                .help(b.name.clone())
                .w(w)
                .h(ROW_H)
                .px(4.0)
                .gap(10.0)
                .radius(size::R_BUTTON)
                .items_center()
                .fill(if at == Some(i) { ui.t.selection } else { rune::Color::TRANSPARENT })
                .hover(if at == Some(i) { ui.t.selection } else { ui.t.hover })
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.commit_typing();
                    select(st, i);
                })
                .child(el().size(112.0, 28.0).inert().pixels_fit(&px, rune::SurfaceFit::Fill))
                .child(el().w(name_w).child(ui.label(measure::fit(&b.name, name_w, 12.0, 450.0))))
                .child(row().w(34.0).justify_end().child(ui.hint((b.radius * 2).to_string()))),
        );
    }
    let list_el = if many { col().key("brush-list").w(W).h(5.0 * ROW_H).scroll(scroll()).child(rows) } else { rows };
    let mut out = col().w(W).gap(4.0).child(list_el);
    if let Some(i) = at {
        let name = &list[i].name;
        let title = if ui.is_typing("brush-name") {
            ui.input("typing-input", &st.controls.typing_edit.0, "", W - 34.0, |st: &mut AppState| &mut st.controls.typing_edit.0)
        } else {
            row()
                .key("brush-name")
                .role("textbox")
                .help("Press to change the name")
                .w(W - 34.0)
                .h(size::FIELD_H)
                .px(8.0)
                .radius(size::R_FIELD)
                .items_center()
                .fill(ui.t.control)
                .hover(ui.t.control_hover)
                .hit()
                .on_press(move |st: &mut AppState| rename(st, i))
                .child(ui.label(measure::fit(name, W - 54.0, 12.0, 450.0)))
        };
        out = out.child(
            row()
                .w(W)
                .h(32.0)
                .items_center()
                .justify_between()
                .child(title)
                .child(ui.icon_btn_sm("brush-delete", &icons::TRASH, "Delete the preset", Look::Idle).on_press(move |st: &mut AppState| delete(st, i))),
        );
    }
    out
}

/// A slider for one number of the tip.
fn tip_slider(ui: &Ui, key: &str, name: &str, n: Num, default: f32, set: fn(&mut crate::tools::paint::Tip, f32)) -> El {
    ui.slider(key, name, n, default, W, move |st, v, _| {
        let t = tool(st);
        st.tools.paint.set_tip(t, |tip| set(tip, v));
    })
}

fn tip(ui: &Ui) -> El {
    let st = ui.s;
    let t = tool(st);
    let tip = st.tools.paint.tip(t);
    col()
        .w(W)
        .child(ui.section(&format!("{} tip", t.name())))
        .child(tip_slider(ui, "brush-size", "Size", Num::new(tip.size, 1.0, MAX_SIZE, "px").curve(3.0), 24.0, |t, v| t.size = v))
        .child(tip_slider(ui, "brush-hardness", "Hardness", Num::percent(tip.hardness), 80.0, |t, v| t.hardness = v))
        .child(tip_slider(ui, "brush-opacity", "Opacity", Num::percent(tip.opacity), 100.0, |t, v| t.opacity = v))
        .child(tip_slider(ui, "brush-flow", "Flow", Num::percent(tip.flow), 100.0, |t, v| t.flow = v))
        .child(ui.slider("brush-smoothing", "Smoothing", Num::percent(st.tools.paint.smoothing), 10.0, W, |st, v, _| st.tools.paint.smoothing = v))
}

/// A slider for one number of the dynamics. The engine keeps them for the complete session.
fn dynamic_slider(ui: &Ui, key: &str, name: &str, n: Num, default: f32, set: fn(&mut BrushDynamics, f32)) -> El {
    ui.slider(key, name, n, default, W, move |st, v, _| set(&mut st.session_mut().brush_dynamics, v))
}

fn shape_dynamics(ui: &Ui) -> El {
    let d = ui.s.session().brush_dynamics;
    let mut out = col()
        .w(W)
        .child(ui.section("Shape and dynamics"))
        .child(dynamic_slider(ui, "brush-spacing", "Spacing", Num::new(d.spacing_pct as f32, 1.0, 200.0, "%"), 20.0, |d, v| d.spacing_pct = v.round().max(1.0) as u32))
        .child(dynamic_slider(ui, "brush-roundness", "Roundness", Num::new(d.roundness_pct as f32, 1.0, 100.0, "%"), 100.0, |d, v| d.roundness_pct = v.round().max(1.0) as u32))
        .child(dynamic_slider(ui, "brush-angle", "Angle", Num::new(d.angle_deg, -180.0, 180.0, "°"), 0.0, |d, v| d.angle_deg = v))
        .child(dynamic_slider(ui, "brush-size-jitter", "Size variation", Num::percent(d.size_jitter_pct as f32), 0.0, |d, v| d.size_jitter_pct = v.round() as u32))
        .child(dynamic_slider(ui, "brush-angle-jitter", "Angle variation", Num::new(d.angle_jitter_deg as f32, 0.0, 180.0, "°"), 0.0, |d, v| d.angle_jitter_deg = v.round() as u32))
        .child(dynamic_slider(ui, "brush-scatter", "Scatter", Num::new(d.scatter_px as f32, 0.0, 200.0, "px").curve(2.0), 0.0, |d, v| d.scatter_px = v.round() as u32));
    if ui.s.tools.tool == Tool::MixerBrush {
        out = out
            .child(ui.section("Paint"))
            .child(dynamic_slider(ui, "brush-wet", "Wet", Num::percent(d.wet_pct as f32), 50.0, |d, v| d.wet_pct = v.round() as u32))
            .child(dynamic_slider(ui, "brush-load", "Load", Num::percent(d.load_pct as f32), 70.0, |d, v| d.load_pct = v.round() as u32))
            .child(dynamic_slider(ui, "brush-mix", "Mix", Num::percent(d.mix_pct as f32), 50.0, |d, v| d.mix_pct = v.round() as u32));
    }
    out
}

fn pen(ui: &Ui) -> El {
    let st = ui.s;
    let t = ui.t;
    let now = st.session().pressure_curve;
    let p = points(st);
    let at = CURVES.iter().position(|c| *c == now).unwrap_or(2);
    let mut graph = Shape::new();
    for i in 1..4 {
        let k = i as f32 / 4.0;
        graph = graph.line([(W * k).round() + 0.5, 0.0], [(W * k).round() + 0.5, CURVE_H], 1.0, LineCap::Butt, t.line);
        graph = graph.line([0.0, (CURVE_H * k).round() + 0.5], [W, (CURVE_H * k).round() + 0.5], 1.0, LineCap::Butt, t.line);
    }
    let line: Vec<[f32; 2]> = (0..=64).map(|i| i as f32 / 64.0).map(|x| [x * W, 1.0 + (1.0 - eval(&p, x)) * (CURVE_H - 2.0)]).collect();
    graph = graph.stroke_with(line, false, 1.5, LineCap::Round, t.text);
    let mut area = el()
        .key("brush-curve")
        .help("Pressure of the pen to the right, result to the top. Drag a point, press the line to add one")
        .size(W, CURVE_H)
        .radius(size::R_BUTTON)
        .fill(t.control)
        .cursor(Cursor::Crosshair)
        .hit()
        .on_drag(|st: &mut AppState, d: &mut Drag, _: &mut Tx| {
            if d.phase == Phase::Down {
                st.commit_typing();
            }
            let cancelled = d.cancelled();
            curve_drag(st, [d.x, d.y], d.phase, cancelled);
        })
        .child(el().absolute(0.0, 0.0).size(W, CURVE_H).inert().child(canvas(graph).w(W).h(CURVE_H)));
    for q in &p {
        let (x, y) = ((q[0] * W).round().clamp(4.0, W - 4.0), ((1.0 - q[1]) * CURVE_H).round().clamp(4.0, CURVE_H - 4.0));
        area = area.child(el().absolute(x - 4.0, y - 4.0).size(8.0, 8.0).radius(4.0).fill(t.text).border(1.0, t.control).inert());
    }
    let names = ["Off", "Soft", "Linear", "Firm"];
    col()
        .w(W)
        .child(ui.section("Pen pressure"))
        .child(ui.segmented("brush-pressure", &names, at, W, |st, i| set_curve(st, CURVES[i.min(3)])))
        .child(ui.gap(8.0))
        .child(area)
        .child(ui.gap(4.0))
        .child(ui.switch_row("brush-pressure-size", "Pressure changes the size", st.tools.paint.pressure_size, |st, on| st.tools.paint.pressure_size = on))
        .child(ui.switch_row("brush-pressure-opacity", "Pressure changes the opacity", st.tools.paint.pressure_opacity, |st, on| st.tools.paint.pressure_opacity = on))
        .child(ui.switch_row("brush-pressure-speed", "A fast mouse has less pressure", st.tools.paint.speed_pressure, |st, on| st.tools.paint.speed_pressure = on))
}

fn test_area(ui: &Ui) -> El {
    let t = ui.t;
    let o = &ui.s.panels.brushes;
    let mut ink = Shape::new();
    for line in &o.test {
        if let [(p, f)] = line[..] {
            let r = 1.0 + f * 5.0;
            ink = ink.line([p[0] - 0.1, p[1]], [p[0] + 0.1, p[1]], r * 2.0, LineCap::Round, t.text);
        }
        for w in line.windows(2) {
            ink = ink.line(w[0].0, w[1].0, 1.0 + (w[0].1 + w[1].1) * 5.0, LineCap::Round, t.text);
        }
    }
    let [first, second] = pen_text(o.pen);
    let clear = ui.icon_btn_sm("brush-test-clear", &icons::RESET, "Clear the test area", Look::enabled(!o.test.is_empty())).on_press(|st: &mut AppState| {
        let o = &mut st.panels.brushes;
        o.test.clear();
        o.pen = None;
    });
    col()
        .w(W)
        .child(row().w(W).items_center().justify_between().child(el().w(W - 30.0).child(ui.section("Test the pen"))).child(clear))
        .child(
            el().key("brush-test")
                .size(W, TEST_H)
                .radius(size::R_BUTTON)
                .clip_rounded(size::R_BUTTON)
                .fill(t.control)
                .cursor(Cursor::Crosshair)
                .hit()
                .on_drag(|st: &mut AppState, d: &mut Drag, _: &mut Tx| {
                    let pen = pen_of(d);
                    test_drag(st, [d.x, d.y], pen, d.phase);
                })
                .child(el().absolute(0.0, 0.0).size(W, TEST_H).inert().child(canvas(ink).w(W).h(TEST_H))),
        )
        .child(ui.gap(6.0))
        .child(ui.label2(first))
        .child(ui.hint(second))
}

/// States for screenshots.
pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn open(st: &mut AppState) {
        st.set_tool(Tool::Brush);
        st.panel = Some(super::Panel::Brushes);
    }
    vec![
        ("brushes", |st| {
            open(st);
            select(st, 4);
        }),
        ("brushes_pen", |st| {
            open(st);
            // Only the lower part, because the panel is higher than the dock.
            st.session_mut().brushes.clear();
            curve_drag(st, [90.0, 90.0], Phase::Down, false);
            curve_drag(st, [90.0, 90.0], Phase::Up, false);
            for i in 0..40 {
                let k = i as f32 / 39.0;
                let pen = Pen { pressure: Some((k * std::f32::consts::PI).sin()), tilt: Some([12.0, -30.0]), ..Pen::default() };
                test_drag(st, [20.0 + 220.0 * k, 48.0 + 24.0 * (k * 9.0).sin()], pen, if i == 0 { Phase::Down } else { Phase::Move });
            }
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preset_sets_the_tip_and_the_dynamics() {
        let mut st = AppState::new(true);
        let p = st.session().brushes[4].clone();
        select(&mut st, 4);
        assert_eq!(st.tools.tool, Tool::Brush);
        let tip = st.tools.paint.tip(Tool::Brush);
        assert_eq!((tip.size, tip.hardness, tip.flow), (p.radius as f32 * 2.0, p.hardness as f32, p.flow_pct as f32));
        let d = st.session().brush_dynamics;
        assert_eq!((d.spacing_pct, d.scatter_px, d.roundness_pct), (p.spacing_pct, p.scatter_px, p.roundness_pct));
        // Another tool with a tip keeps its place.
        st.set_tool(Tool::Eraser);
        select(&mut st, 1);
        assert_eq!(st.tools.tool, Tool::Eraser);
        assert_eq!(st.tools.paint.tip(Tool::Eraser).size, st.session().brushes[1].radius as f32 * 2.0);
        select(&mut st, 999);
        assert_eq!(st.panels.brushes.preset, Some(1));
    }

    #[test]
    fn the_current_brush_becomes_a_preset() {
        let mut st = AppState::new(true);
        let n = st.session().brushes.len();
        st.set_tool(Tool::Brush);
        st.tools.paint.set_tip(Tool::Brush, |t| (t.size, t.hardness) = (61.0, 33.0));
        st.session_mut().brush_dynamics.scatter_px = 9;
        save_preset(&mut st);
        let b = st.session().brushes[n].clone();
        assert_eq!((b.radius, b.hardness, b.scatter_px, b.name.as_str()), (31, 33, 9, "Brush 1"));
        rename(&mut st, n);
        st.controls.typing_edit.0 = rune::TextEdit::new("Ink");
        st.commit_typing();
        assert_eq!(st.session().brushes[n].name, "Ink");
        delete(&mut st, n);
        delete(&mut st, 999);
        assert_eq!((st.session().brushes.len(), st.panels.brushes.preset), (n, None));
    }

    #[test]
    fn the_preview_shows_a_stroke_and_differs_between_brushes() {
        let st = AppState::new(true);
        let ink = Rgba8::new(255, 255, 255, 255);
        let list: Vec<Vec<u8>> = st.session().brushes.iter().map(|b| stroke_picture(b, 112, 28, ink).1).collect();
        for (i, a) in list.iter().enumerate() {
            let used = a.chunks_exact(4).filter(|p| p[3] > 0).count();
            assert!(used > 60, "brush {i}: {used}");
            assert!(list[i + 1..].iter().all(|b| a != b), "brush {i}");
        }
    }

    #[test]
    fn the_curve_goes_through_its_points_and_stays_between_them() {
        for c in CURVES {
            let p = preset_points(c);
            for q in &p {
                assert!((eval(&p, q[0]) - q[1]).abs() < 1e-3, "{c:?}");
            }
            let v: Vec<f32> = (0..=50).map(|i| eval(&p, i as f32 / 50.0)).collect();
            assert!(v.windows(2).all(|w| w[1] >= w[0] - 1e-4), "{c:?}");
        }
        assert!(eval(&preset_points(PressureCurve::Soft), 0.5) > 0.55);
        assert!(eval(&preset_points(PressureCurve::Firm), 0.5) < 0.45);
        assert_eq!(eval(&[], 0.4), 0.4);
    }

    #[test]
    fn points_of_the_curve_move_and_disappear() {
        let mut st = AppState::new(true);
        set_curve(&mut st, PressureCurve::Linear);
        assert!((pressure(&st, 0.5) - 0.5).abs() < 1e-3);
        curve_drag(&mut st, [W * 0.5, CURVE_H * 0.2], Phase::Down, false);
        curve_drag(&mut st, [W * 0.5, CURVE_H * 0.1], Phase::Move, false);
        curve_drag(&mut st, [W * 0.5, CURVE_H * 0.1], Phase::Up, false);
        assert_eq!(points(&st).len(), 3);
        assert!((pressure(&st, 0.5) - 0.9).abs() < 1e-3);
        // A point cannot pass its neighbor, and the ends stay at the sides.
        curve_drag(&mut st, [0.0, CURVE_H], Phase::Down, false);
        curve_drag(&mut st, [W * 0.8, CURVE_H * 0.5], Phase::Up, false);
        assert_eq!(points(&st)[0], [0.0, 0.5]);
        curve_drag(&mut st, [W * 0.5, CURVE_H * 0.1], Phase::Down, false);
        curve_drag(&mut st, [W * 0.5, CURVE_H + 60.0], Phase::Up, false);
        assert_eq!(points(&st).len(), 2);
        // Another preset replaces the points.
        set_curve(&mut st, PressureCurve::Off);
        assert_eq!(pressure(&st, 0.1), 1.0);
    }

    #[test]
    fn the_test_area_shows_what_the_device_sends() {
        let mut st = AppState::new(true);
        assert!(pen_text(st.panels.brushes.pen)[0].contains("Draw"));
        test_drag(&mut st, [10.0, 10.0], Pen::default(), Phase::Down);
        test_drag(&mut st, [900.0, 900.0], Pen::default(), Phase::Move);
        test_drag(&mut st, [900.0, 900.0], Pen::default(), Phase::Up);
        assert_eq!(st.panels.brushes.test[0].last().map(|s| s.0), Some([W, TEST_H]));
        assert!(pen_text(st.panels.brushes.pen)[0].contains("no pen data"));
        test_drag(&mut st, [10.0, 10.0], Pen { pressure: Some(0.62), tilt: Some([12.0, -8.0]), ..Pen::default() }, Phase::Down);
        let [a, b] = pen_text(st.panels.brushes.pen);
        assert_eq!(a, "Pressure 62%");
        assert_eq!(b, "Tilt 12° -8°, twist not sent");
    }
}
