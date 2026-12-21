//! Tools that paint with a tip: brush, pencil, eraser, blur, sharpen, smudge, dodge, burn, sponge and the history brushes.

use std::cell::RefCell;
use std::collections::HashMap;

use rattlecraft_engine::doc::Layer;
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::studio_pro3::SymmetryMode;
use rayon::prelude::*;
use rune::{El, Pixels, Shape};
use serde_json::json;

use super::{StageInput, Tool, handles, live};
use crate::app::AppState;
use crate::geometry::ViewXform;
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
    /// The brush, the pencil and the eraser paint on the mask of the layer.
    pub on_mask: bool,
    pub live: Option<live::Live>,
    /// The document and the position where the last stroke ended.
    pub last_end: Option<(usize, [f32; 2])>,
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
            on_mask: false,
            live: None,
            last_end: None,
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

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    // Alt takes a color for the tools that paint with it.
    if st.tools.keys.press.alt && matches!(tool, Tool::Brush | Tool::Pencil | Tool::ColorReplace | Tool::MixerBrush) {
        return super::sample::pick(st, e, false);
    }
    if tool != Tool::MagicEraser {
        live::input(st, tool, e);
        return;
    }
    let (p, size) = (e.pixel(), st.doc_size());
    if e.up() && !e.cancelled && p[0] >= 0 && p[1] >= 0 && (p[0] as u32) < size[0] && (p[1] as u32) < size[1] {
        if let Some(why) = blocked(st.active_layer()) {
            st.error(why);
            return;
        }
        let o = &st.tools.paint;
        let params = json!({"points": [[e.doc[0], e.doc[1]]], "tolerance": o.tolerance.round() as u32, "contiguous": o.contiguous});
        st.run("retouch.magicEraser", params);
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
    if live::paints_masks(tool) && ui.s.active_layer().is_some_and(|l| l.has_mask) {
        bar = bar.choice("paint-target", "Paint on", &["Pixels", "Layer mask"], o.on_mask as usize, |st, i| st.tools.paint.on_mask = i == 1);
    }
    bar = bar.num("tip-smoothing", "Smoothing", Num::percent(o.smoothing), "100%", |st, v, _| st.tools.paint.smoothing = v).sep();
    bar = bar
        .toggle("pen-size", &icons::PRESSURE, "Pen pressure changes the size", o.pressure_size, |st, on| st.tools.paint.pressure_size = on)
        .toggle("pen-opacity", &icons::AIRBRUSH, "Pen pressure changes the opacity", o.pressure_opacity, |st, on| st.tools.paint.pressure_opacity = on);
    if matches!(tool, Tool::Brush | Tool::Pencil | Tool::Eraser | Tool::MixerBrush) {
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
    live::stop(st)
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
        assert_eq!(blocked(s.active_layer()), Some("The layer is locked."));
    }
}
