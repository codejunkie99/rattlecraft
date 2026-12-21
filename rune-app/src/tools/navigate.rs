//! Moves and zooms the view. These tools never change the document, so they also work while a dialog is open.

use rattlecraft_engine::doc::Guide;
use rune::{Drag, El, Phase, Shape};

use super::{StageInput, Tool, handles};
use crate::app::AppState;
use crate::geometry::{DocView, Fit, ViewXform};
use crate::ui::tokens::size;
use crate::ui::{Bar, Button, Look, Num, Ui, icons};

#[derive(Default)]
pub struct State {
    zoom_out: bool,
    /// Stage position of the previous event.
    last: Option<[f32; 2]>,
    /// The guide that a person drags from a ruler now: true for a vertical line, and its position in the document.
    guide: Option<(bool, f32)>,
}

/// The drag handler of the rulers. The left ruler makes vertical guides and the top ruler makes horizontal guides. A
/// release on the ruler or outside of the document makes no guide.
pub fn ruler_drag(st: &mut AppState, vertical: bool, d: &Drag) {
    // The position is relative to the ruler. The stage starts at its other edge.
    let at = if vertical { [d.x - size::RULER, d.y] } else { [d.x, d.y - size::RULER] };
    guide_to(st, vertical, at, d.phase, d.cancelled());
}

fn guide_to(st: &mut AppState, vertical: bool, at: [f32; 2], phase: Phase, cancelled: bool) {
    let i = !vertical as usize;
    let pos = st.xform().to_doc(at)[i].round();
    let limit = st.doc_size()[i] as f32;
    let valid = !cancelled && at[i] >= 0.0 && (0.0..=limit).contains(&pos);
    st.tools.navigate.guide = valid.then_some((vertical, pos));
    if phase == Phase::Up
        && let Some((_, pos)) = st.tools.navigate.guide.take()
    {
        st.view.guides = true;
        st.edit_once("New Guide", move |s| s.doc.guides.push(Guide { horizontal: !vertical, pos_px: pos as i32 }));
    }
    st.touch();
}

/// The line of the guide that a person drags from a ruler now.
pub fn guide_overlay(ui: &Ui, xf: &ViewXform, shape: Shape) -> Shape {
    let Some((vertical, p)) = ui.s.tools.navigate.guide else { return shape };
    let far = 1e5;
    let (a, b) = if vertical { ([p, -far], [p, far]) } else { ([-far, p], [far, p]) };
    handles::line(shape, xf.to_stage(a), xf.to_stage(b), handles::GUIDE)
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    let last = st.tools.navigate.last.replace(e.at).filter(|_| !e.down()).unwrap_or(e.at);
    if e.up() {
        st.tools.navigate.last = None;
    }
    if tool == Tool::Hand {
        let d = [e.at[0] - last[0], e.at[1] - last[1]];
        if d != [0.0, 0.0] {
            st.change_view(|v, stage, doc| v.pan_by(d, stage, doc));
        }
        return;
    }
    if e.moved {
        // A drag to the right makes the picture larger, around the place where the drag started.
        let k = ((e.at[0] - last[0]) * 0.01).exp();
        st.change_view(|v, stage, _| v.zoom_at(v.zoom * k, e.start_at, stage));
    } else if e.up() && !e.cancelled {
        let larger = !st.tools.navigate.zoom_out;
        st.change_view(|v, stage, _| v.zoom_at(DocView::next_step(v.zoom, larger), e.at, stage));
    }
}

pub fn options(ui: &Ui, tool: Tool, mut bar: Bar) -> El {
    let v = ui.s.doc_view();
    if tool == Tool::Zoom {
        let out = ui.s.tools.navigate.zoom_out;
        bar = bar.icons("zoom-mode", &[(&icons::PLUS, "Zoom in"), (&icons::MINUS, "Zoom out")], out as usize, |st, i| st.tools.navigate.zoom_out = i == 1);
    }
    let zoom = Num { decimals: 1, ..Num::new(v.zoom * 100.0, 1.0, 6400.0, "%").curve(3.0) };
    bar.num("view-zoom", "Zoom", zoom, "6400.0%", |st, p, _| st.change_view(|v, stage, _| v.zoom_at(p / 100.0, [stage[0] * 0.5, stage[1] * 0.5], stage)))
        .button("view-fit", "Fit screen", Button::Secondary, Look::on(v.fit == Fit::Screen), |st| {
            st.cmd("view.fitOnScreen");
        })
        .button("view-100", "100%", Button::Secondary, Look::on(v.zoom == 1.0), |st| {
            st.cmd("view.actualPixels");
        })
        .sep()
        .num("view-angle", "Rotate", Num::new(v.angle, -180.0, 180.0, "°"), "+180°", |st, a, _| st.change_view(|v, _, _| v.angle = a))
        .toggle("view-mirror", &icons::SYMMETRY, "Mirror the view", v.flip, |st, on| st.change_view(|v, _, _| v.flip = on))
        .finish()
}

pub fn overlay(_ui: &Ui, _tool: Tool, _xf: &ViewXform, shape: Shape) -> Shape {
    shape
}

pub fn cancel(_st: &mut AppState, _tool: Tool) -> bool {
    false
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_from_a_ruler_makes_a_guide_with_one_undo_step() {
        for vertical in [true, false] {
            let mut s = AppState::new(true);
            let (guides, steps) = (s.session().doc.guides.len(), s.session().past.len());
            let at = s.xform().to_stage([120.0, 90.0]);
            guide_to(&mut s, vertical, [at[0] - 40.0, at[1] - 40.0], Phase::Down, false);
            guide_to(&mut s, vertical, at, Phase::Move, false);
            assert!(s.tools.navigate.guide.is_some());
            guide_to(&mut s, vertical, at, Phase::Up, false);
            let g = *s.session().doc.guides.last().unwrap();
            assert_eq!((g.horizontal, g.pos_px), (!vertical, if vertical { 120 } else { 90 }));
            assert_eq!(s.session().past.len(), steps + 1);
            s.cmd("edit.undo");
            assert_eq!(s.session().doc.guides.len(), guides);
        }
    }

    #[test]
    fn a_release_on_the_ruler_makes_no_guide() {
        let mut s = AppState::new(true);
        let guides = s.session().doc.guides.len();
        guide_to(&mut s, true, [-5.0, 50.0], Phase::Up, false);
        guide_to(&mut s, false, [50.0, 60.0], Phase::Up, true);
        assert_eq!(s.session().doc.guides.len(), guides);
    }
}
