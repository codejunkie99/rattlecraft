//! Clone stamp and pattern stamp, and the source point that the healing brush also uses.

use rattlecraft_engine::raster::Surface;
use rune::{El, Shape};

use super::{StageInput, Tool, handles, paint};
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
    snapshot: Option<Surface>,
}

impl Default for State {
    fn default() -> Self {
        Self { source: None, aligned: true, all_layers: false, offset: None, snapshot: None }
    }
}

/// Handles the source point at the start of a stroke. The result is the distance from the target to the source, or
/// `None` if this press only set the source.
pub fn start(st: &mut AppState, e: &StageInput) -> Option<[f32; 2]> {
    let Some(source) = st.tools.stamp.source else {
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
    if tool == Tool::PatternStamp {
        // The pattern stamp paints the active pattern through the paint tools of the engine.
        if e.up() && !e.cancelled {
            st.run("presets.fillPattern", serde_json::json!({"index": st.panels.library.pattern}));
        }
        return;
    }
    if e.down() {
        if start(st, e).is_none() || !paint::begin(st, tool.name()) {
            return;
        }
        let all = st.tools.stamp.all_layers;
        let source = if all { st.flat().clone_surface() } else { st.active_layer().map(|l| l.pixels.clone_surface()).unwrap_or_else(|| Surface::blank(1, 1)) };
        st.tools.stamp.snapshot = Some(source);
    }
    let (Some(snapshot), Some(d)) = (st.tools.stamp.snapshot.take(), st.tools.stamp.offset) else { return };
    if e.cancelled {
        paint::abort(st);
        return;
    }
    let tip = st.tools.paint.tip(tool);
    let i = |v: f32| v.floor() as i32;
    let radius = (tip.size * 0.5).round().max(1.0) as u32;
    st.session_mut().clone_stamp(&snapshot, i(e.last[0]), i(e.last[1]), i(e.doc[0]), i(e.doc[1]), i(d[0]), i(d[1]), radius, (tip.opacity * 2.55).round() as u8);
    if !e.up() {
        st.tools.stamp.snapshot = Some(snapshot);
    }
    st.touch();
}

/// The button that sets a new source point. The healing brush uses it too.
pub fn source_button<'u, 'a>(ui: &Ui<'a>, bar: Bar<'u, 'a>) -> Bar<'u, 'a> {
    let waiting = ui.s.tools.stamp.source.is_none();
    let bar = bar.button("stamp-source", "Set source", Button::Secondary, Look::on(waiting), |st| {
        st.tools.stamp.source = None;
        st.tools.stamp.offset = None;
    });
    if waiting { bar.note("Press the picture to set the source point.") } else { bar }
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
    if st.tools.stamp.snapshot.take().is_some() {
        paint::abort(st);
        return true;
    }
    false
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}
