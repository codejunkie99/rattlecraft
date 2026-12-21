//! Spot healing, healing brush, patch and red eye.

use rune::{El, Shape};
use serde_json::json;

use super::{StageInput, Tool, handles, live, paint, stamp};
use crate::app::AppState;
use crate::geometry::ViewXform;
use crate::ui::{Bar, Ui};

#[derive(Default)]
pub struct State {
    /// Distance from the selection to the area that replaces it.
    patch: Option<[f32; 2]>,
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
        _ => stroke(st, tool, e),
    }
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
    match tool {
        Tool::RedEye => bar.finish(),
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
    if tool == Tool::HealBrush { stamp::source_overlay(ui, xf, shape) } else { shape }
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    st.tools.heal.patch = None;
    live::stop(st)
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}
