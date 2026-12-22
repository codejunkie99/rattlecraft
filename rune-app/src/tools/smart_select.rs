//! Object selection, quick selection and the magic wand.

use rune::{El, Shape};
use serde_json::{Value, json};

use super::marquee::{self, Combine, select_with};
use super::{StageInput, Tool, handles, heal};
use crate::app::AppState;
use crate::geometry::{Rect, ViewXform};
use crate::ui::tokens::rgba;
use crate::ui::{Bar, Num, Ui};

/// The command that adds a part to the last object, or removes a part.
const CORRECT: &str = "ai.refineObject";

/// Where the object tool puts its result: the value for the engine, and the name.
const OUTPUTS: [(&str, &str); 3] = [("selection", "Selection"), ("layerMask", "Layer mask"), ("newLayer", "New layer with mask")];

pub struct State {
    pub tolerance: f32,
    pub contiguous: bool,
    pub all_layers: bool,
    /// The object tool corrects the selected object with strokes. Without this, a drag selects a new object.
    pub correct: bool,
    /// The index in [`OUTPUTS`].
    pub output: usize,
    frame: Option<Rect>,
    /// The active stroke of a correction.
    stroke: Vec<[f32; 2]>,
}

impl Default for State {
    fn default() -> Self {
        Self { tolerance: 32.0, contiguous: true, all_layers: true, correct: false, output: 0, frame: None, stroke: Vec::new() }
    }
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    if e.down() {
        marquee::read_keys(st);
    }
    if marquee::drag_outline(st, tool, e) {
        return;
    }
    match tool {
        Tool::MagicWand => {
            let p = e.pixel();
            let size = st.doc_size();
            if e.up() && !e.cancelled && p[0] >= 0 && p[1] >= 0 && (p[0] as u32) < size[0] && (p[1] as u32) < size[1] {
                let o = &st.tools.smart_select;
                let params = json!({"x": p[0], "y": p[1], "tolerance": o.tolerance.round() as u32, "contiguous": o.contiguous, "allLayers": o.all_layers});
                select_with(st, "Magic Wand", "select.magicWand", params);
            }
        }
        Tool::QuickSelect => {
            if e.down() {
                let new = st.tools.marquee.mode() == Combine::New;
                st.session_mut().push_history("Quick Selection");
                if new {
                    st.session_mut().doc.has_selection = false;
                }
            }
            if e.cancelled {
                st.session_mut().cancel_step();
                st.touch();
                return;
            }
            let add = st.tools.marquee.mode() != Combine::Subtract;
            let radius = (st.tools.paint.tip(Tool::QuickSelect).size * 0.5).max(1.0) as u32;
            let tolerance = st.tools.smart_select.tolerance.round() as u8;
            let p = e.pixel();
            st.session_mut().quick_select_at(p[0], p[1], radius, tolerance, add);
            st.touch();
        }
        _ if corrects(st) => correct(st, e),
        _ => {
            let (a, b) = marquee::corners(st, e);
            let r = Rect::from_points(a, b);
            st.tools.smart_select.frame = (!e.up()).then_some(r);
            if !e.up() || e.cancelled {
                return;
            }
            if e.moved {
                let size = st.doc_size();
                if let Some(r) = r.intersect(&Rect::new(0.0, 0.0, size[0] as f32, size[1] as f32)) {
                    let params = json!({"rect": [r.x as u32, r.y as u32, r.w as u32, r.h as u32]});
                    find(st, "Object Selection", crate::commands::OBJECT_SELECT, params);
                }
            } else {
                find(st, "Object Selection", crate::commands::OBJECT_SELECT, json!({"points": [[e.doc[0], e.doc[1]]]}));
            }
        }
    }
}

/// Finds an object and puts the result in the selection, in a layer mask or in a new layer.
fn find(st: &mut AppState, label: &str, id: &str, mut params: Value) {
    match st.tools.smart_select.output {
        0 => select_with(st, label, id, params),
        i => {
            params["output"] = json!(OUTPUTS[i.min(OUTPUTS.len() - 1)].0);
            st.run(id, params);
        }
    }
}

/// Strokes can correct only an object that is selected.
fn corrects(st: &AppState) -> bool {
    st.tools.smart_select.correct && st.session().doc.has_selection
}

/// A stroke adds a part to the object. With Alt, or with the button Subtract of the options bar, it removes a part.
fn correct(st: &mut AppState, e: &StageInput) {
    let Some(points) = heal::collect(&mut st.tools.smart_select.stroke, e) else { return };
    let add = st.tools.marquee.mode() != Combine::Subtract;
    st.run(CORRECT, json!({"points": points, "add": add, "radius": correct_radius(st)}));
}

fn correct_radius(st: &AppState) -> f32 {
    (st.tools.paint.tip(Tool::ObjectSelect).size * 0.5).clamp(0.5, 500.0)
}

pub fn options(ui: &Ui, tool: Tool, bar: Bar) -> El {
    let o = &ui.s.tools.smart_select;
    let mut bar = marquee::shared_options(ui, bar);
    if tool == Tool::QuickSelect {
        bar = super::paint::size_field(ui, tool, bar.sep());
    }
    if tool == Tool::ObjectSelect {
        bar = bar.sep().choice("object-output", "Output to", &OUTPUTS.map(|o| o.1), o.output, |st, i| st.tools.smart_select.output = i);
    }
    if tool == Tool::ObjectSelect && ui.s.session().doc.has_selection {
        bar = bar.sep().check("object-correct", "Correct with strokes", o.correct, |st, on| st.tools.smart_select.correct = on);
        if o.correct {
            bar = super::paint::size_field(ui, tool, bar);
        }
    }
    if tool != Tool::ObjectSelect {
        bar = bar.num("wand-tolerance", "Tolerance", Num::new(o.tolerance, 0.0, 255.0, ""), "255", |st, v, _| st.tools.smart_select.tolerance = v);
    }
    if tool == Tool::MagicWand {
        bar = bar
            .check("wand-contiguous", "Contiguous", o.contiguous, |st, on| st.tools.smart_select.contiguous = on)
            .check("wand-all", "All layers", o.all_layers, |st, on| st.tools.smart_select.all_layers = on);
    }
    bar.sep()
        .button("select-subject", "Select subject", crate::ui::Button::Secondary, crate::ui::Look::Idle, |st| {
            if st.tools.tool == Tool::ObjectSelect && st.tools.smart_select.output > 0 {
                find(st, "Select Subject", crate::commands::SELECT_SUBJECT, json!({}));
            } else {
                st.run_now(crate::commands::SELECT_SUBJECT, json!({}));
            }
        })
        .button("select-and-mask", "Select and mask", crate::ui::Button::Secondary, crate::ui::Look::enabled(ui.s.session().doc.has_selection), |st| {
            st.cmd("select.selectAndMask");
        })
        .finish()
}

pub fn overlay(ui: &Ui, _tool: Tool, xf: &ViewXform, shape: Shape) -> Shape {
    let o = &ui.s.tools.smart_select;
    if !o.stroke.is_empty() {
        let color = if ui.s.tools.marquee.mode() == Combine::Subtract { rgba(255, 64, 96, 0.45) } else { rgba(64, 200, 120, 0.45) };
        return heal::stroke_shape(shape, xf, &o.stroke, correct_radius(ui.s), color);
    }
    match o.frame {
        Some(r) => handles::frame(shape, &xf.quad(r), true),
        None => shape,
    }
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    if marquee::cancel_outline(st) {
        return true;
    }
    let o = &mut st.tools.smart_select;
    let stroke = !std::mem::take(&mut o.stroke).is_empty();
    let frame = o.frame.take().is_some();
    if stroke {
        // The rest of this drag must not start a new stroke.
        st.tools.gesture = None;
    }
    stroke || frame
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::simulate;

    /// A gray document with a red disc.
    fn state() -> AppState {
        let mut st = AppState::new(true);
        st.select_layer(0);
        st.edit_once("Fill", |s| {
            s.doc.layers.truncate(1);
            let l = &mut s.doc.layers[0];
            l.flags.visible = true;
            let (w, h) = (l.pixels.w, l.pixels.h as f32);
            for (i, px) in l.pixels.data.chunks_exact_mut(4).enumerate() {
                let (x, y) = ((i as u32 % w) as f32, (i as u32 / w) as f32);
                let inside = (x - w as f32 * 0.5).hypot(y - h * 0.5) < h * 0.2;
                let color: [u8; 4] = if inside { [210, 50, 40, 255] } else { [120, 125, 130, 255] };
                px.copy_from_slice(&color);
            }
        });
        st.set_tool(Tool::ObjectSelect);
        st
    }

    /// Drags a box around the disc.
    fn drag(st: &mut AppState) -> [f32; 2] {
        let [w, h] = st.doc_size().map(|v| v as f32);
        let r = h * 0.27;
        simulate(st, &[[w * 0.5 - r, h * 0.5 - r], [w * 0.5, h * 0.5], [w * 0.5 + r, h * 0.5 + r]]);
        [w * 0.5, h * 0.5]
    }

    #[test]
    fn strokes_add_and_remove_a_part_after_the_first_selection() {
        let mut st = state();
        let c = drag(&mut st);
        let at = |st: &AppState, p: [f32; 2]| st.session().doc.selection.get(p[0] as u32, p[1] as u32);
        let far = [20.0, 20.0];
        assert!(st.session().doc.has_selection && at(&st, c) > 200 && at(&st, far) < 50);
        st.tools.smart_select.correct = true;
        let steps = st.session().past.len();
        simulate(&mut st, &[far, [30.0, 20.0], [40.0, 24.0]]);
        assert!(at(&st, far) > 200, "a stroke adds");
        assert_eq!(st.session().past.len(), steps + 1);
        st.tools.marquee.combine = Combine::Subtract;
        simulate(&mut st, &[far, [30.0, 20.0], [40.0, 24.0]]);
        assert!(at(&st, far) < 50, "a stroke with Subtract removes");
        assert!(at(&st, c) > 200, "the other parts stay");
    }

    #[test]
    fn the_result_can_go_to_a_new_layer_with_a_mask() {
        let mut st = state();
        st.tools.smart_select.output = 2;
        drag(&mut st);
        let d = &st.session().doc;
        assert_eq!(d.layers.len(), 2);
        assert!(d.layers[1].has_mask && d.layers[1].flags.visible && !d.layers[0].flags.visible);
        st.cmd("edit.undo");
        assert_eq!(st.session().doc.layers.len(), 1);
    }
}
