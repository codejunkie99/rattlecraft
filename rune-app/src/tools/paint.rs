//! Tools that paint with a tip: brush, pencil, eraser, blur, sharpen, smudge, dodge, burn, sponge and the history brushes.

use std::cell::RefCell;
use std::collections::HashMap;

use rattlecraft_engine::doc::Layer;
use rattlecraft_engine::paint::{BrushMode, BrushParams};
use rattlecraft_engine::raster::{Mask8, Surface};
use rattlecraft_engine::studio_pro3::{SymmetryMode, symmetry_points};
use rattlecraft_engine::studio_pro4::PressureCurve;
use rattlecraft_engine::tools_ext::RetouchMode;
use rayon::prelude::*;
use rune::{El, Pixels, Shape};

use super::{StageInput, Tool, handles};
use crate::app::AppState;
use crate::geometry::{ViewXform, distance};
use crate::ui::{Bar, Num, Ui, icons};

/// The size and the strength of a tip. Each tool has its own tip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tip {
    /// Diameter in document pixels.
    pub size: f32,
    /// Percent.
    pub hardness: f32,
    pub opacity: f32,
    pub flow: f32,
}

pub const MAX_SIZE: f32 = 2500.0;

fn default_tip(tool: Tool) -> Tip {
    let (size, hardness, opacity) = match tool {
        Tool::Pencil => (4.0, 100.0, 100.0),
        Tool::Eraser | Tool::BackgroundEraser => (48.0, 60.0, 100.0),
        Tool::Blur | Tool::Sharpen | Tool::Smudge => (48.0, 40.0, 50.0),
        Tool::Dodge | Tool::Burn | Tool::Sponge => (72.0, 0.0, 30.0),
        Tool::QuickSelect => (32.0, 100.0, 100.0),
        Tool::SpotHeal | Tool::HealBrush | Tool::RedEye => (28.0, 80.0, 100.0),
        Tool::CloneStamp | Tool::PatternStamp => (48.0, 60.0, 100.0),
        _ => (24.0, 80.0, 100.0),
    };
    Tip { size, hardness, opacity, flow: 100.0 }
}

pub struct State {
    tips: HashMap<Tool, Tip>,
    /// Percent. A larger value makes the line follow the pointer more slowly and more smoothly.
    pub smoothing: f32,
    pub pressure_size: bool,
    pub pressure_opacity: bool,
    pub tolerance: f32,
    pub contiguous: bool,
    pub desaturate: bool,
    stroke: Option<Stroke>,
    /// The red picture of the quick mask, with the document and the revision that it belongs to.
    mask_picture: RefCell<Option<((usize, u64), Pixels)>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            tips: HashMap::new(),
            smoothing: 10.0,
            pressure_size: true,
            pressure_opacity: false,
            tolerance: 32.0,
            contiguous: true,
            desaturate: false,
            stroke: None,
            mask_picture: RefCell::default(),
        }
    }
}

impl State {
    pub fn tip(&self, tool: Tool) -> Tip {
        self.tips.get(&tool).copied().unwrap_or_else(|| default_tip(tool))
    }

    pub fn set_tip(&mut self, tool: Tool, change: impl FnOnce(&mut Tip)) {
        let mut t = self.tip(tool);
        change(&mut t);
        t.size = t.size.clamp(1.0, MAX_SIZE);
        for v in [&mut t.hardness, &mut t.opacity, &mut t.flow] {
            *v = v.clamp(0.0, 100.0);
        }
        self.tips.insert(tool, t);
    }
}

struct Stroke {
    /// The position of the tip. With smoothing it is behind the pointer.
    tip: [f32; 2],
    seed: u64,
    /// The place of the last dab, and the length of the line from there to the tip.
    dab: [f32; 2],
    rest: f32,
    /// The pressure at the tip, 0 to 1.
    press: f32,
    /// The stroke changes the selection and not the layer.
    mask: bool,
}

/// The distance between two dabs as a part of the diameter.
const SPACING: f32 = 0.12;

/// The places of the dabs on a line, as a part of its length. The distance between two dabs is always `step`, so the
/// stroke does not depend on the number of events. `rest` is the distance from the last dab to the start of the line.
fn dabs(len: f32, step: f32, rest: &mut f32) -> Vec<f32> {
    let mut at = step - *rest;
    let mut out = Vec::new();
    while at <= len {
        out.push((at / len.max(1e-6)).clamp(0.0, 1.0));
        at += step;
    }
    *rest = len - (at - step);
    out
}

/// One dab on the selection. `strength` is 0 to 1. The edge is soft outside the hard core.
fn mask_dab(m: &mut Mask8, p: [f32; 2], radius: f32, hardness: f32, strength: f32, add: bool) {
    let r = radius.max(0.5);
    let core = r * hardness.clamp(0.0, 1.0);
    let range = |c: f32, size: u32| ((c - r).floor() as i32).max(0)..((c + r).ceil() as i32 + 1).min(size as i32);
    let goal = if add { 255.0 } else { 0.0 };
    for y in range(p[1], m.h) {
        for x in range(p[0], m.w) {
            let d = distance([x as f32 + 0.5, y as f32 + 0.5], p);
            let k = if d <= core { 1.0 } else { ((r - d) / (r - core).max(1.0)).clamp(0.0, 1.0) };
            if k > 0.0 {
                let old = m.get(x as u32, y as u32) as f32;
                m.set(x as u32, y as u32, (old + (goal - old) * k * strength).round() as u8);
            }
        }
    }
}

/// The longest side of the quick mask picture. The stage scales it to the size of the document.
const MASK_SIDE: u32 = 2048;

/// In quick mask mode: a red picture of the complete document, half transparent where nothing is selected. The stage puts
/// it above the canvas. The picture is calculated one time for each change of the document.
pub fn quick_mask_picture(st: &AppState) -> Option<Pixels> {
    if !st.quick_mask {
        return None;
    }
    let key = (st.active, st.revision);
    let cache = &st.tools.paint.mask_picture;
    if let Some((k, px)) = &*cache.borrow()
        && *k == key
    {
        return Some(px.clone());
    }
    let (pw, ph, rgba) = mask_rgba(st, MASK_SIDE);
    let px = Pixels::from_rgba(pw, ph, rgba);
    *cache.borrow_mut() = Some((key, px.clone()));
    Some(px)
}

/// The quick mask picture with the size of the document. The stage turns it with a turned view.
pub fn quick_mask_surface(st: &AppState) -> Surface {
    let (w, h, data) = mask_rgba(st, u32::MAX);
    let mut s = Surface::blank(w, h);
    s.data = data;
    s
}

/// The red picture of the selection. The longest side has at most `side` pixels.
fn mask_rgba(st: &AppState, side: u32) -> (u32, u32, Vec<u8>) {
    let doc = &st.session().doc;
    let (w, h) = (doc.w.max(1), doc.h.max(1));
    let shrink = w.max(h).div_ceil(side).max(1);
    let (pw, ph) = (w.div_ceil(shrink), h.div_ceil(shrink));
    let selected = |x: u32, y: u32| if doc.has_selection { doc.selection.get(x.min(w - 1), y.min(h - 1)) as u32 } else { 0 };
    let mut rgba = vec![0u8; pw as usize * ph as usize * 4];
    rgba.par_chunks_exact_mut(pw as usize * 4).enumerate().for_each(|(y, line)| {
        for (x, p) in line.chunks_exact_mut(4).enumerate() {
            // The mean of four samples is enough for a picture that is smaller than the document.
            let (x0, y0) = (x as u32 * shrink, y as u32 * shrink);
            let half = shrink / 2;
            let sum = selected(x0, y0) + selected(x0 + half, y0) + selected(x0, y0 + half) + selected(x0 + half, y0 + half);
            p.copy_from_slice(&[255, 0, 0, ((255 * 4 - sum) * 128 / (255 * 4)) as u8]);
        }
    });
    (pw, ph, rgba)
}

/// The reason why a layer cannot be painted, for the person.
pub fn blocked(layer: Option<&Layer>) -> Option<&'static str> {
    let Some(l) = layer else { return Some("The document has no layer.") };
    if l.flags.locked_all || l.flags.locked_pixels {
        Some("The layer is locked.")
    } else if !l.flags.visible {
        Some("The layer is hidden.")
    } else if !l.has_pixels || l.kind != rattlecraft_engine::doc::LayerKind::Raster {
        Some("This layer has no pixels to paint on. Add a new layer, or rasterize this one.")
    } else {
        None
    }
}

/// Starts an undo step for a stroke. The result is false if the active layer cannot be painted.
pub fn begin(st: &mut AppState, label: &str) -> bool {
    if let Some(why) = blocked(st.active_layer()) {
        st.error(why);
        st.tools.gesture = None;
        return false;
    }
    st.session_mut().push_history(label);
    true
}

/// Goes back to the state before a stroke that the system stopped.
pub fn abort(st: &mut AppState) {
    st.session_mut().undo();
    st.touch();
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    if tool == Tool::MagicEraser {
        let (p, size) = (e.pixel(), st.doc_size());
        if e.up() && !e.cancelled && p[0] >= 0 && p[1] >= 0 && (p[0] as u32) < size[0] && (p[1] as u32) < size[1] {
            if let Some(why) = blocked(st.active_layer()) {
                st.error(why);
                return;
            }
            let (t, c) = (st.tools.paint.tolerance.round() as u8, st.tools.paint.contiguous);
            st.session_mut().magic_erase(p[0] as u32, p[1] as u32, t, c);
            st.touch();
        }
        return;
    }
    if e.down() {
        // In quick mask mode these tools paint the selection, so the layer can be locked or have no pixels.
        let mask = st.quick_mask && matches!(tool, Tool::Brush | Tool::Pencil | Tool::Eraser);
        if mask {
            let [w, h] = st.doc_size();
            let s = st.session_mut();
            s.push_history("Quick Mask");
            if !s.doc.has_selection {
                s.doc.selection = Mask8::new(w, h, 0);
                s.doc.has_selection = true;
            }
        } else if !begin(st, tool.name()) {
            return;
        }
        let seed = st.revision;
        let press = pressure(st, e, e.doc, e.doc);
        st.tools.paint.stroke = Some(Stroke { tip: e.doc, seed, dab: e.doc, rest: 0.0, press, mask });
    }
    let Some(mut stroke) = st.tools.paint.stroke.take() else { return };
    if e.cancelled {
        abort(st);
        return;
    }
    let from = stroke.tip;
    // The tip moves a part of the way to the pointer. At the end of the stroke it reaches the pointer.
    let k = if e.down() || e.up() { 1.0 } else { 1.0 - st.tools.paint.smoothing / 100.0 * 0.92 };
    let to = [from[0] + (e.doc[0] - from[0]) * k, from[1] + (e.doc[1] - from[1]) * k];
    let (old, new) = (stroke.press, pressure(st, e, from, to));
    if e.down() {
        dab(st, tool, &mut stroke, e.doc, new);
    } else {
        let o = &st.tools.paint;
        let size = o.tip(tool).size * if o.pressure_size { ((old + new) * 0.5).max(0.05) } else { 1.0 };
        for t in dabs(distance(from, to), (size * SPACING).max(1.0), &mut stroke.rest) {
            let p = [from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t];
            dab(st, tool, &mut stroke, p, old + (new - old) * t);
        }
    }
    (stroke.tip, stroke.press) = (to, new);
    if e.up() {
        if stroke.mask {
            let doc = &mut st.session_mut().doc;
            doc.has_selection = doc.selection.data.iter().any(|v| *v > 0);
            st.session_mut().dirty = true;
        }
    } else {
        st.tools.paint.stroke = Some(stroke);
    }
    st.touch();
}

/// The pressure of the pen. Without a pen, the speed of the pointer gives a value if the pressure curve is on.
fn pressure(st: &AppState, e: &StageInput, from: [f32; 2], to: [f32; 2]) -> f32 {
    let curve = st.session().pressure_curve;
    let by_speed = || if curve == PressureCurve::Off { 1.0 } else { curve.factor_from_velocity(distance(from, to) * e.xf.zoom) };
    e.pen.pressure.map(|p| crate::panels::brushes::pressure(st, p)).unwrap_or_else(by_speed).clamp(0.0, 1.0)
}

/// Paints one dab on the layer or on the selection.
fn dab(st: &mut AppState, tool: Tool, stroke: &mut Stroke, p: [f32; 2], press: f32) {
    if stroke.mask {
        let o = &st.tools.paint;
        let tip = o.tip(tool);
        let radius = tip.size * 0.5 * if o.pressure_size { press.max(0.05) } else { 1.0 };
        let strength = tip.opacity * tip.flow / 1e4 * if o.pressure_opacity { press } else { 1.0 };
        let hardness = if tool == Tool::Pencil { 1.0 } else { tip.hardness / 100.0 };
        mask_dab(&mut st.session_mut().doc.selection, p, radius, hardness, strength, tool != Tool::Eraser);
    } else {
        // A brush needs only the place of the dab. A smudge also needs the way from the dab before it.
        let from = if matches!(tool, Tool::Brush | Tool::Pencil | Tool::Eraser | Tool::BackgroundEraser | Tool::Dodge | Tool::Burn) { p } else { stroke.dab };
        segment(st, tool, from, p, press, stroke.seed);
    }
    stroke.dab = p;
    stroke.seed = stroke.seed.wrapping_add(1);
}

/// Paints one part of a stroke, and its copies if symmetry is on.
fn segment(st: &mut AppState, tool: Tool, from: [f32; 2], to: [f32; 2], press: f32, seed: u64) {
    let o = &st.tools.paint;
    let tip = o.tip(tool);
    let size = tip.size * if o.pressure_size { press.max(0.05) } else { 1.0 };
    let opacity = tip.opacity / 100.0 * if o.pressure_opacity { press } else { 1.0 };
    let desaturate = o.desaturate;
    let radius = (size * 0.5).round().max(1.0) as u32;
    let strength = (opacity * 255.0).round() as u8;
    let tolerance = o.tolerance.round() as u8;
    let [w, h] = st.doc_size();
    let s = st.session_mut();
    let mode = if tool == Tool::Smudge { SymmetryMode::Off } else { s.symmetry_mode };
    let starts = symmetry_points(mode, from[0], from[1], w, h);
    let ends = symmetry_points(mode, to[0], to[1], w, h);
    let foreground = s.foreground;
    let brush = |mode: BrushMode| BrushParams {
        mode,
        radius,
        hardness: tip.hardness.round() as u8,
        opacity: strength,
        flow: (tip.flow * 2.55).round() as u8,
        color: foreground,
        spacing_pct: 12,
    };
    for ((ax, ay), (bx, by)) in starts.into_iter().zip(ends) {
        let i = |v: f32| v.floor() as i32;
        let (x0, y0, x1, y1) = (i(ax), i(ay), i(bx), i(by));
        match tool {
            Tool::Brush => s.paint_stroke(x0, y0, x1, y1, brush(BrushMode::Brush)),
            Tool::Pencil => s.paint_stroke(x0, y0, x1, y1, brush(BrushMode::Pencil)),
            Tool::Eraser | Tool::BackgroundEraser => s.paint_stroke(x0, y0, x1, y1, brush(BrushMode::Eraser)),
            Tool::Dodge => s.paint_stroke(x0, y0, x1, y1, brush(BrushMode::Dodge)),
            Tool::Burn => s.paint_stroke(x0, y0, x1, y1, brush(BrushMode::Burn)),
            Tool::MixerBrush => s.mixer_stroke(ax, ay, bx, by, radius),
            Tool::ColorReplace => s.color_replace_stroke(x1, y1, radius, tolerance),
            Tool::HistoryBrush | Tool::ArtHistory => s.art_history_stroke_seg(ax, ay, bx, by, radius, seed),
            Tool::Blur => s.retouch_stroke(x0, y0, x1, y1, RetouchMode::Blur, radius, strength),
            Tool::Sharpen => s.retouch_stroke(x0, y0, x1, y1, RetouchMode::Sharpen, radius, strength),
            Tool::Smudge => s.retouch_stroke(x0, y0, x1, y1, RetouchMode::Smudge, radius, strength),
            _ => {
                let mode = if desaturate { RetouchMode::SpongeDesat } else { RetouchMode::SpongeSat };
                s.retouch_stroke(x0, y0, x1, y1, mode, radius, strength);
            }
        }
    }
}

/// The size field of a tool with a tip.
pub fn size_field<'u, 'a>(ui: &Ui<'a>, tool: Tool, bar: Bar<'u, 'a>) -> Bar<'u, 'a> {
    let tip = ui.s.tools.paint.tip(tool);
    bar.num("tip-size", "Size", Num::new(tip.size, 1.0, MAX_SIZE, "px").curve(3.0), "2500 px", move |st, v, _| st.tools.paint.set_tip(tool, |t| t.size = v))
}

pub fn hardness_field<'u, 'a>(ui: &Ui<'a>, tool: Tool, bar: Bar<'u, 'a>) -> Bar<'u, 'a> {
    let tip = ui.s.tools.paint.tip(tool);
    bar.num("tip-hardness", "Hardness", Num::percent(tip.hardness), "100%", move |st, v, _| st.tools.paint.set_tip(tool, |t| t.hardness = v))
}

/// The strength of a tip. Its name depends on the tool.
pub fn strength_field<'u, 'a>(ui: &Ui<'a>, tool: Tool, name: &str, bar: Bar<'u, 'a>) -> Bar<'u, 'a> {
    let tip = ui.s.tools.paint.tip(tool);
    bar.num("tip-opacity", name, Num::percent(tip.opacity), "100%", move |st, v, _| st.tools.paint.set_tip(tool, |t| t.opacity = v))
}

const SYMMETRY: [(SymmetryMode, &str); 6] = [
    (SymmetryMode::Off, "No symmetry"),
    (SymmetryMode::Vertical, "Left and right"),
    (SymmetryMode::Horizontal, "Top and bottom"),
    (SymmetryMode::Dual, "Four parts"),
    (SymmetryMode::Radial6, "Six rays"),
    (SymmetryMode::Radial8, "Eight rays"),
];

pub fn options(ui: &Ui, tool: Tool, bar: Bar) -> El {
    let o = &ui.s.tools.paint;
    if tool == Tool::MagicEraser {
        return bar
            .num("wand-tolerance", "Tolerance", Num::new(o.tolerance, 0.0, 255.0, ""), "255", |st, v, _| st.tools.paint.tolerance = v)
            .check("wand-contiguous", "Contiguous", o.contiguous, |st, on| st.tools.paint.contiguous = on)
            .finish();
    }
    let mut bar = size_field(ui, tool, bar);
    if tool != Tool::Pencil {
        bar = hardness_field(ui, tool, bar);
    }
    let strength = match tool.group() {
        super::Group::Focus => "Strength",
        super::Group::Tone => "Exposure",
        _ => "Opacity",
    };
    bar = strength_field(ui, tool, strength, bar);
    if matches!(tool, Tool::Brush | Tool::Eraser) {
        let tip = o.tip(tool);
        bar = bar.num("tip-flow", "Flow", Num::percent(tip.flow), "100%", move |st, v, _| st.tools.paint.set_tip(tool, |t| t.flow = v));
    }
    if tool == Tool::ColorReplace {
        bar = bar.num("wand-tolerance", "Tolerance", Num::new(o.tolerance, 0.0, 255.0, ""), "255", |st, v, _| st.tools.paint.tolerance = v);
    }
    if tool == Tool::Sponge {
        bar = bar.choice("sponge-mode", "Mode", &["Saturate", "Desaturate"], o.desaturate as usize, |st, i| st.tools.paint.desaturate = i == 1);
    }
    bar = bar.num("tip-smoothing", "Smoothing", Num::percent(o.smoothing), "100%", |st, v, _| st.tools.paint.smoothing = v).sep();
    bar = bar
        .toggle("pen-size", &icons::PRESSURE, "Pen pressure changes the size", o.pressure_size, |st, on| st.tools.paint.pressure_size = on)
        .toggle("pen-opacity", &icons::AIRBRUSH, "Pen pressure changes the opacity", o.pressure_opacity, |st, on| st.tools.paint.pressure_opacity = on);
    if tool != Tool::Smudge {
        let mode = ui.s.session().symmetry_mode;
        let at = SYMMETRY.iter().position(|(m, _)| *m == mode).unwrap_or(0);
        bar = bar.choice("symmetry", "Symmetry", &SYMMETRY.map(|(_, n)| n), at, |st, i| st.session_mut().symmetry_mode = SYMMETRY[i].0);
    }
    bar.finish()
}

/// The outline of the tip under the pointer.
pub fn tip_outline(ui: &Ui, tool: Tool, xf: &ViewXform, shape: Shape) -> Shape {
    let Some(at) = ui.s.hover else { return shape };
    let r = ui.s.tools.paint.tip(tool).size * 0.5 * xf.zoom;
    if r < 2.0 {
        return handles::clear_line(handles::clear_line(shape, &[[at[0] - 5.0, at[1]], [at[0] + 5.0, at[1]]], false), &[[at[0], at[1] - 5.0], [at[0], at[1] + 5.0]], false);
    }
    handles::clear_line(shape, &handles::circle(at, r, (r.sqrt() * 8.0).clamp(20.0, 120.0) as usize), true)
}

/// The axes of the symmetry. The stage draws the outline of the tip.
pub fn overlay(ui: &Ui, _tool: Tool, xf: &ViewXform, mut shape: Shape) -> Shape {
    let [w, h] = ui.s.doc_size();
    let (w, h) = (w as f32, h as f32);
    let axes: &[[[f32; 2]; 2]] = match ui.s.session().symmetry_mode {
        SymmetryMode::Off => &[],
        SymmetryMode::Vertical => &[[[w * 0.5, 0.0], [w * 0.5, h]]],
        SymmetryMode::Horizontal => &[[[0.0, h * 0.5], [w, h * 0.5]]],
        _ => &[[[w * 0.5, 0.0], [w * 0.5, h]], [[0.0, h * 0.5], [w, h * 0.5]]],
    };
    for a in axes {
        shape = handles::frame(shape, &a.map(|p| xf.to_stage(p)), false);
    }
    shape
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    if st.tools.paint.stroke.take().is_some() {
        abort(st);
        return true;
    }
    false
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}

impl AppState {
    /// The `[` and `]` keys.
    pub fn step_tip_size(&mut self, larger: bool) {
        let tool = self.tools.tool;
        if !tool.has_tip() {
            return;
        }
        self.tools.paint.set_tip(tool, |t| {
            let step = match t.size {
                s if s < 10.0 => 1.0,
                s if s < 50.0 => 5.0,
                s if s < 100.0 => 10.0,
                s if s < 200.0 => 25.0,
                s if s < 300.0 => 50.0,
                _ => 100.0,
            };
            t.size = if larger { ((t.size / step).floor() + 1.0) * step } else { ((t.size / step).ceil() - 1.0) * step };
        });
    }

    /// The `{` and `}` keys.
    pub fn step_tip_hardness(&mut self, harder: bool) {
        let tool = self.tools.tool;
        if tool.has_tip() {
            self.tools.paint.set_tip(tool, |t| t.hardness += if harder { 25.0 } else { -25.0 });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_tool_keeps_its_own_tip() {
        let mut s = AppState::new(true);
        s.set_tool(Tool::Brush);
        s.tools.paint.set_tip(Tool::Brush, |t| t.size = 49.0);
        s.step_tip_size(true);
        assert_eq!(s.tools.paint.tip(Tool::Brush).size, 50.0);
        s.step_tip_size(true);
        assert_eq!(s.tools.paint.tip(Tool::Brush).size, 60.0);
        assert_eq!(s.tools.paint.tip(Tool::Eraser), default_tip(Tool::Eraser));
        s.tools.paint.set_tip(Tool::Brush, |t| t.size = 0.0);
        assert_eq!(s.tools.paint.tip(Tool::Brush).size, 1.0);
    }

    #[test]
    fn a_locked_or_hidden_layer_gives_a_reason() {
        let mut s = AppState::new(true);
        s.select_layer(0);
        assert_eq!(blocked(s.active_layer()), None);
        s.session_mut().doc.layers[0].flags.locked_all = true;
        assert!(!begin(&mut s, "Brush"));
        assert_eq!(s.toasts.len(), 1);
    }

    #[test]
    fn the_distance_between_dabs_does_not_depend_on_the_events() {
        let places = |parts: &[f32]| {
            let (mut rest, mut start, mut all) = (0.0, 0.0, Vec::new());
            for len in parts {
                all.extend(dabs(*len, 3.0, &mut rest).into_iter().map(|t| start + t * len));
                start += len;
            }
            all
        };
        let (one, many) = (places(&[30.0]), places(&[1.0, 0.5, 7.5, 0.0, 11.0, 10.0]));
        assert_eq!((one.len(), many.len()), (10, 10));
        assert!(one.iter().zip(&many).all(|(a, b)| (a - b).abs() < 1e-3), "{one:?} {many:?}");
    }

    #[test]
    fn a_soft_dab_changes_the_selection_only_in_its_circle() {
        let mut m = Mask8::new(40, 40, 0);
        mask_dab(&mut m, [20.0, 20.0], 10.0, 0.5, 1.0, true);
        assert_eq!((m.get(20, 20), m.get(20, 5), m.get(0, 0)), (255, 0, 0));
        assert!((1..255).contains(&m.get(27, 20)));
        mask_dab(&mut m, [20.0, 20.0], 10.0, 1.0, 1.0, false);
        assert_eq!(m.data.iter().map(|v| *v as u32).sum::<u32>(), 0);
        // A dab outside the document changes nothing.
        mask_dab(&mut m, [-50.0, 900.0], 10.0, 1.0, 1.0, true);
        assert!(m.data.iter().all(|v| *v == 0));
    }
}
