//! Clone stamp and pattern stamp, and the source point that the healing brush also uses.

use rune::{El, Shape};

use super::{StageInput, Tool, handles, live, paint};
use crate::app::AppState;
use crate::geometry::ViewXform;
use crate::ui::{Bar, Button, Look, Ui};

pub struct State {
    /// The source point in the document. The next press on the stage sets it if there is none.
    pub source: Option<[f32; 2]>,
    /// The distance from the target to the source stays the same for all strokes.
    pub aligned: bool,
    pub all_layers: bool,
    pub offset: Option<[f32; 2]>,
}

impl Default for State {
    fn default() -> Self {
        Self { source: None, aligned: true, all_layers: false, offset: None }
    }
}

/// Handles the source point at the start of a stroke. The result is the distance from the target to the source, or
/// `None` if this press only set the source.
pub fn start(st: &mut AppState, e: &StageInput) -> Option<[f32; 2]> {
    // Alt sets a new source point.
    let Some(source) = st.tools.stamp.source.filter(|_| !st.tools.keys.press.alt) else {
        st.tools.stamp.source = Some(e.doc);
        st.tools.stamp.offset = None;
        st.tools.gesture = None;
        st.info("Source point set. Paint to copy from it.");
        return None;
    };
    let keep = st.tools.stamp.offset.filter(|_| st.tools.stamp.aligned);
    let d = keep.unwrap_or([source[0] - e.doc[0], source[1] - e.doc[1]]);
    st.tools.stamp.offset = Some(d);
    Some(d)
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    if e.down() && tool == Tool::CloneStamp && start(st, e).is_none() {
        return;
    }
    live::input(st, tool, e);
}

/// The button that sets a new source point. The healing brush uses it too.
pub fn source_button<'u, 'a>(ui: &Ui<'a>, bar: Bar<'u, 'a>) -> Bar<'u, 'a> {
    let waiting = ui.s.tools.stamp.source.is_none();
    let bar = bar.button("stamp-source", "Set source", Button::Secondary, Look::on(waiting), |st| {
        st.tools.stamp.source = None;
        st.tools.stamp.offset = None;
    });
    if waiting { bar.note("Press the picture to set the source point. Later, use Alt and a press.") } else { bar }
}

pub fn options(ui: &Ui, tool: Tool, bar: Bar) -> El {
    let o = &ui.s.tools.stamp;
    let bar = paint::size_field(ui, tool, bar);
    let bar = paint::hardness_field(ui, tool, bar);
    let bar = paint::strength_field(ui, tool, "Opacity", bar);
    if tool == Tool::PatternStamp {
        return bar.finish();
    }
    let bar = bar
        .sep()
        .check("stamp-aligned", "Aligned", o.aligned, |st, on| st.tools.stamp.aligned = on)
        .check("stamp-all", "All layers", o.all_layers, |st, on| st.tools.stamp.all_layers = on);
    source_button(ui, bar).finish()
}

/// Shows where the tool copies from.
pub fn source_overlay(ui: &Ui, xf: &ViewXform, shape: Shape) -> Shape {
    let o = &ui.s.tools.stamp;
    let at = match (o.offset, ui.s.hover, o.source) {
        (Some(d), Some(h), _) if o.aligned || ui.s.tools.gesture.is_some() => {
            let p = xf.to_doc(h);
            [p[0] + d[0], p[1] + d[1]]
        }
        (_, _, Some(p)) => p,
        _ => return shape,
    };
    let c = xf.to_stage(at);
    let shape = handles::clear_line(shape, &[[c[0] - 7.0, c[1]], [c[0] + 7.0, c[1]]], false);
    handles::clear_line(shape, &[[c[0], c[1] - 7.0], [c[0], c[1] + 7.0]], false)
}

pub fn overlay(ui: &Ui, tool: Tool, xf: &ViewXform, shape: Shape) -> Shape {
    if tool == Tool::CloneStamp { source_overlay(ui, xf, shape) } else { shape }
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    live::stop(st)
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}
