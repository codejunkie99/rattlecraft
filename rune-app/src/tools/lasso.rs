//! Freehand, polygonal and magnetic selection.

use rune::{El, Shape};

use super::marquee::{self, Combine};
use super::{StageInput, Tool, handles};
use crate::app::AppState;
use crate::geometry::{ViewXform, distance};
use crate::ui::{Bar, Look, Num, Ui, kit::Button};

pub struct State {
    /// Document positions of the line. The polygonal tool keeps them between drags.
    points: Vec<[f32; 2]>,
    /// Search distance of the magnetic tool in document pixels.
    width: f32,
}

impl Default for State {
    fn default() -> Self {
        Self { points: Vec::new(), width: 12.0 }
    }
}

/// The polygonal tool has points, but the shape is not closed.
pub fn is_open(st: &AppState) -> bool {
    !st.tools.lasso.points.is_empty()
}

fn finish(st: &mut AppState) {
    let points = std::mem::take(&mut st.tools.lasso.points);
    if points.len() < 3 {
        // A press without an area removes the selection, as with the marquee.
        if st.session().doc.has_selection && st.tools.marquee.mode() == Combine::New && points.len() < 2 {
            st.cmd("select.deselect");
        }
        st.tools.marquee.by_keys = None;
        return;
    }
    let old = st.session().doc.has_selection.then(|| st.session().doc.selection.clone_mask());
    let combine = st.tools.marquee.mode();
    st.tools.marquee.by_keys = None;
    let points: Vec<(f32, f32)> = points.iter().map(|p| (p[0], p[1])).collect();
    st.edit_once("Lasso", |s| {
        s.doc.selection = rattlecraft_engine::tools_ext::rasterize_polygon_mask(s.doc.w, s.doc.h, &points);
        s.doc.has_selection = true;
        if let Some(old) = old {
            marquee::join(&mut s.doc.selection, &old, combine);
        }
        s.doc.has_selection = s.doc.selection.data.iter().any(|v| *v > 0);
    });
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    if e.cancelled {
        marquee::cancel_outline(st);
        st.tools.lasso.points.clear();
        return;
    }
    // The mode of a polygon comes from the keys at its first point.
    if e.down() && (tool != Tool::PolyLasso || !is_open(st)) {
        marquee::read_keys(st);
    }
    if marquee::drag_outline(st, tool, e) {
        return;
    }
    if tool == Tool::PolyLasso {
        if e.up() {
            let keys = st.tools.keys;
            let near_start = st.tools.lasso.points.first().is_some_and(|p| distance(e.xf.to_stage(*p), e.at) < handles::CATCH);
            if st.tools.lasso.points.len() > 2 && (near_start || keys.double()) {
                finish(st);
            } else {
                // Shift gives lines with steps of 45 degrees.
                let last = st.tools.lasso.points.last().filter(|_| keys.now.shift);
                let p = last.map_or(e.doc, |l| handles::snap_angle(*l, e.doc, 45.0));
                st.tools.lasso.points.push(p);
            }
        }
        return;
    }
    if e.down() {
        st.tools.lasso.points.clear();
    }
    let mut p = e.doc;
    if tool == Tool::MagneticLasso {
        let (x, y) = st.session().magnetic_snap(p[0], p[1]);
        p = [x, y];
    }
    // Points that are closer than one stage pixel add nothing.
    if st.tools.lasso.points.last().is_none_or(|q| distance(*q, p) * e.xf.zoom >= 1.0) {
        st.tools.lasso.points.push(p);
    }
    if e.up() {
        finish(st);
    }
}

pub fn options(ui: &Ui, tool: Tool, bar: Bar) -> El {
    let mut bar = marquee::shared_options(ui, bar);
    if tool == Tool::MagneticLasso {
        bar = bar.num("lasso-width", "Width", Num::new(ui.s.tools.lasso.width, 1.0, 64.0, "px"), "64 px", |st, v, _| st.tools.lasso.width = v);
    }
    if tool == Tool::PolyLasso && ui.s.tools.lasso.points.len() > 2 {
        bar = bar.sep().button("lasso-close", "Close shape", Button::Secondary, Look::Idle, finish);
    }
    bar.finish()
}

pub fn overlay(ui: &Ui, tool: Tool, xf: &ViewXform, shape: Shape) -> Shape {
    let points = &ui.s.tools.lasso.points;
    if points.is_empty() {
        return shape;
    }
    let mut line: Vec<[f32; 2]> = points.iter().map(|p| xf.to_stage(*p)).collect();
    if tool != Tool::PolyLasso {
        return handles::clear_line(shape, &line, false);
    }
    if let Some(h) = ui.s.hover {
        line.push(h);
    }
    let shape = handles::clear_line(shape, &line, false);
    handles::handle(shape, line[0], false)
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    let some = marquee::cancel_outline(st) || !st.tools.lasso.points.is_empty();
    st.tools.lasso.points.clear();
    st.tools.marquee.by_keys = None;
    some
}

pub fn confirm(st: &mut AppState, _tool: Tool) -> bool {
    if st.tools.lasso.points.len() < 3 {
        return false;
    }
    finish(st);
    true
}
