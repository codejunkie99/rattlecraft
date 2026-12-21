//! Moves and zooms the view. These tools never change the document, so they also work while a dialog is open.

use rune::{El, Shape};

use super::{StageInput, Tool};
use crate::app::AppState;
use crate::geometry::{DocView, Fit, ViewXform};
use crate::ui::{Bar, Button, Look, Num, Ui, icons};

#[derive(Default)]
pub struct State {
    zoom_out: bool,
    /// Stage position of the previous event.
    last: Option<[f32; 2]>,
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
