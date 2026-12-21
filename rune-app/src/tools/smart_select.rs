//! Object selection, quick selection and the magic wand.

use rune::{El, Shape};
use serde_json::json;

use super::marquee::{self, Combine, select_with};
use super::{StageInput, Tool, handles, heal};
use crate::app::AppState;
use crate::geometry::{Rect, ViewXform};
use crate::ui::tokens::rgba;
use crate::ui::{Bar, Num, Ui};

/// The command that adds a part to the last object, or removes a part.
const CORRECT: &str = "ai.refineObject";

pub struct State {
    pub tolerance: f32,
    pub contiguous: bool,
    pub all_layers: bool,
    /// The object tool corrects the selected object with strokes. Without this, a drag selects a new object.
    pub correct: bool,
    frame: Option<Rect>,
    /// The active stroke of a correction.
    stroke: Vec<[f32; 2]>,
}

impl Default for State {
    fn default() -> Self {
        Self { tolerance: 32.0, contiguous: true, all_layers: true, correct: false, frame: None, stroke: Vec::new() }
    }
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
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
                let new = st.tools.marquee.combine == Combine::New;
                st.session_mut().push_history("Quick Selection");
                if new {
                    st.session_mut().doc.has_selection = false;
                }
            }
            if e.cancelled {
                st.session_mut().undo();
                st.touch();
                return;
            }
            let add = st.tools.marquee.combine != Combine::Subtract;
            let radius = (st.tools.paint.tip(Tool::QuickSelect).size * 0.5).max(1.0) as u32;
            let tolerance = st.tools.smart_select.tolerance.round() as u8;
            let p = e.pixel();
            st.session_mut().quick_select_at(p[0], p[1], radius, tolerance, add);
            st.touch();
        }
        _ if corrects(st) => correct(st, e),
        _ => {
            let r = Rect::from_points(e.start, e.doc);
            st.tools.smart_select.frame = (!e.up()).then_some(r);
            if !e.up() || e.cancelled {
                return;
            }
            if e.moved {
                let size = st.doc_size();
                if let Some(r) = r.intersect(&Rect::new(0.0, 0.0, size[0] as f32, size[1] as f32)) {
                    let params = json!({"rect": [r.x as u32, r.y as u32, r.w as u32, r.h as u32]});
                    select_with(st, "Object Selection", crate::commands::OBJECT_SELECT, params);
                }
            } else {
                select_with(st, "Object Selection", crate::commands::OBJECT_SELECT, json!({"points": [[e.doc[0], e.doc[1]]]}));
            }
        }
    }
}

/// Strokes can correct only an object that is selected.
fn corrects(st: &AppState) -> bool {
    st.tools.smart_select.correct && st.session().doc.has_selection
}

/// A stroke adds a part to the object. With the button Subtract of the options bar, it removes a part. The framework does
/// not tell which keys are down during a drag, so Shift and Alt cannot select the direction.
fn correct(st: &mut AppState, e: &StageInput) {
    let Some(points) = heal::collect(&mut st.tools.smart_select.stroke, e) else { return };
    let add = st.tools.marquee.combine != Combine::Subtract;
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
            st.cmd(crate::commands::SELECT_SUBJECT);
        })
        .button("select-and-mask", "Select and mask", crate::ui::Button::Secondary, crate::ui::Look::enabled(ui.s.session().doc.has_selection), |st| {
            st.cmd("select.selectAndMask");
        })
        .finish()
}

pub fn overlay(ui: &Ui, _tool: Tool, xf: &ViewXform, shape: Shape) -> Shape {
    let o = &ui.s.tools.smart_select;
    if !o.stroke.is_empty() {
        let color = if ui.s.tools.marquee.combine == Combine::Subtract { rgba(255, 64, 96, 0.45) } else { rgba(64, 200, 120, 0.45) };
        return heal::stroke_shape(shape, xf, &o.stroke, correct_radius(ui.s), color);
    }
    match o.frame {
        Some(r) => handles::frame(shape, &xf.quad(r), true),
        None => shape,
    }
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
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
