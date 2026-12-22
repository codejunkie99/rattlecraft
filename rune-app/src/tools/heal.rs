//! Spot healing, healing brush, patch and red eye.

use rune::{Color, El, LineCap, Shape};
use serde_json::json;

use super::{StageInput, Tool, handles, live, paint, stamp};
use crate::app::AppState;
use crate::geometry::{ViewXform, distance};
use crate::ui::tokens::rgba;
use crate::ui::{Bar, Ui};

/// The command that fills the place of a stroke with parts of the same picture.
const REMOVE: &str = "ai.removeStroke";
/// The color of a stroke that covers an object.
const COVER: Color = rgba(255, 64, 96, 0.45);

#[derive(Default)]
pub struct State {
    /// Distance from the selection to the area that replaces it.
    patch: Option<[f32; 2]>,
    /// The spot healing brush works as the remove tool.
    pub remove: bool,
    pub all_layers: bool,
    pub new_layer: bool,
    /// The active stroke of the remove tool.
    stroke: Vec<[f32; 2]>,
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    match tool {
        Tool::Patch => patch(st, e),
        Tool::RedEye => {
            if e.up() && !e.cancelled {
                if let Some(why) = paint::blocked(st.active_layer()) {
                    st.error(why);
                    return;
                }
                let radius = (st.tools.paint.tip(tool).size * 0.5).clamp(4.0, 1000.0) as u32;
                st.run("retouch.redEye", json!({"points": [[e.doc[0], e.doc[1]]], "searchRadius": radius}));
            }
        }
        Tool::SpotHeal if st.tools.heal.remove => remove(st, e),
        _ => stroke(st, tool, e),
    }
}

/// Keeps the positions of a stroke. The result has all positions after the release.
pub fn collect(stroke: &mut Vec<[f32; 2]>, e: &StageInput) -> Option<Vec<[f32; 2]>> {
    if e.down() || e.cancelled {
        stroke.clear();
    }
    if e.cancelled {
        return None;
    }
    if stroke.len() < 50_000 && stroke.last().is_none_or(|p| distance(*p, e.doc) >= 1.0) {
        stroke.push(e.doc);
    }
    e.up().then(|| std::mem::take(stroke))
}

/// Draws a stroke that is not in the document yet.
pub fn stroke_shape(shape: Shape, xf: &ViewXform, points: &[[f32; 2]], radius: f32, color: Color) -> Shape {
    let r = (radius * xf.zoom).max(1.0);
    match points {
        [] => shape,
        [p] => shape.stroke_with(handles::circle(xf.to_stage(*p), r * 0.5, 24), true, r, LineCap::Butt, color),
        _ => shape.stroke_with(points.iter().map(|p| xf.to_stage(*p)).collect::<Vec<_>>(), false, r * 2.0, LineCap::Round, color),
    }
}

/// The remove tool: the stroke covers an object. After the release, parts of the same picture fill its place.
fn remove(st: &mut AppState, e: &StageInput) {
    if e.down() && !st.tools.heal.new_layer {
        if let Some(why) = paint::blocked(st.active_layer()) {
            st.tools.gesture = None;
            st.error(why);
            return;
        }
    }
    let Some(points) = collect(&mut st.tools.heal.stroke, e) else { return };
    let o = &st.tools.heal;
    let output = if o.new_layer { "newLayer" } else { "current" };
    let params = json!({"points": points, "radius": remove_radius(st), "allLayers": o.all_layers, "output": output});
    st.run(REMOVE, params);
}

fn remove_radius(st: &AppState) -> f32 {
    (st.tools.paint.tip(Tool::SpotHeal).size * 0.5).clamp(0.5, 500.0)
}

fn patch(st: &mut AppState, e: &StageInput) {
    if !st.session().doc.has_selection {
        if e.down() {
            st.tools.gesture = None;
            st.error("The patch tool needs a selection around the defect.");
        }
        return;
    }
    st.tools.heal.patch = (!e.up()).then(|| e.delta());
    if e.up() && !e.cancelled && e.moved {
        if let Some(why) = paint::blocked(st.active_layer()) {
            st.error(why);
            return;
        }
        let d = e.delta();
        st.session_mut().patch_active_selection(d[0].round() as i32, d[1].round() as i32);
        st.touch();
    }
}

fn stroke(st: &mut AppState, tool: Tool, e: &StageInput) {
    if e.down() && tool == Tool::HealBrush && stamp::start(st, e).is_none() {
        return;
    }
    live::input(st, tool, e);
}

pub fn options(ui: &Ui, tool: Tool, bar: Bar) -> El {
    if tool == Tool::Patch {
        return bar.note("Drag the selection to an area without a defect.").finish();
    }
    let bar = paint::size_field(ui, tool, bar);
    let o = &ui.s.tools.heal;
    match tool {
        Tool::RedEye => bar.finish(),
        Tool::SpotHeal if o.remove => bar
            .sep()
            .check("heal-remove", "Remove tool", true, |st, on| st.tools.heal.remove = on)
            .check("heal-all-layers", "All layers", o.all_layers, |st, on| st.tools.heal.all_layers = on)
            .check("heal-new-layer", "New layer", o.new_layer, |st, on| st.tools.heal.new_layer = on)
            .finish(),
        Tool::SpotHeal => paint::hardness_field(ui, tool, bar).sep().check("heal-remove", "Remove tool", false, |st, on| st.tools.heal.remove = on).finish(),
        Tool::HealBrush => stamp::source_button(ui, paint::hardness_field(ui, tool, bar).sep()).finish(),
        _ => paint::hardness_field(ui, tool, bar).finish(),
    }
}

pub fn overlay(ui: &Ui, tool: Tool, xf: &ViewXform, shape: Shape) -> Shape {
    if tool == Tool::Patch {
        let Some(d) = ui.s.tools.heal.patch else { return shape };
        return ui.s.selection_outline(xf, ui.s.stage_size()).iter().fold(shape, |shape, line| {
            let moved: Vec<_> = line.iter().map(|p| xf.to_stage([p[0] + d[0], p[1] + d[1]])).collect();
            handles::clear_line(shape, &moved, true)
        });
    }
    match tool {
        Tool::HealBrush => stamp::source_overlay(ui, xf, shape),
        Tool::SpotHeal => stroke_shape(shape, xf, &ui.s.tools.heal.stroke, remove_radius(ui.s), COVER),
        _ => shape,
    }
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    st.tools.heal.patch = None;
    let stroke = !std::mem::take(&mut st.tools.heal.stroke).is_empty();
    if stroke {
        // The rest of this drag must not start a new stroke.
        st.tools.gesture = None;
    }
    live::stop(st) || stroke
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::simulate;

    #[test]
    fn the_remove_tool_fills_the_stroke_with_one_undo_step() {
        let mut st = AppState::new(true);
        st.select_layer(0);
        st.set_tool(Tool::SpotHeal);
        st.tools.heal.remove = true;
        st.tools.heal.new_layer = true;
        st.tools.heal.all_layers = true;
        let (steps, layers) = (st.session().past.len(), st.session().doc.layers.len());
        let [w, h] = st.doc_size();
        let (x, y) = (w as f32 * 0.5, h as f32 * 0.5);
        simulate(&mut st, &[[x, y], [x + 12.0, y], [x + 24.0, y + 6.0]]);
        assert_eq!(st.session().past.len(), steps + 1);
        assert_eq!(st.session().doc.layers.len(), layers + 1);
        assert!(st.tools.heal.stroke.is_empty());
        st.cmd("edit.undo");
        assert_eq!(st.session().doc.layers.len(), layers);
    }
}
