//! Turns the 3D object.

use rune::{El, Shape};

use super::{StageInput, Tool};
use crate::app::AppState;
use crate::geometry::ViewXform;
use crate::panels::Panel;
use crate::ui::{Bar, Button, Look, Num, Ui};

#[derive(Default)]
pub struct State {
    /// Yaw and pitch at the start of the drag.
    from: Option<[f32; 2]>,
}

/// Degrees for each logical pixel of a drag.
const SPEED: f32 = 0.4;

pub fn input(st: &mut AppState, _tool: Tool, e: &StageInput) {
    if e.down() {
        let c = &st.session().scene_3d;
        st.tools.scene.from = Some([c.yaw_deg, c.pitch_deg]);
    }
    let Some(from) = st.tools.scene.from else { return };
    let d = if e.cancelled { [0.0, 0.0] } else { [e.at[0] - e.start_at[0], e.at[1] - e.start_at[1]] };
    let c = &mut st.session_mut().scene_3d;
    c.yaw_deg = (from[0] + d[0] * SPEED).rem_euclid(360.0);
    c.pitch_deg = (from[1] + d[1] * SPEED).clamp(-90.0, 90.0);
    if e.up() {
        st.tools.scene.from = None;
    }
    st.touch();
}

pub fn options(ui: &Ui, _tool: Tool, bar: Bar) -> El {
    let c = &ui.s.session().scene_3d;
    let angle = |v: f32, limit: f32| Num::new(v, -limit, limit, "°");
    bar.num("scene-yaw", "Turn", Num::new(c.yaw_deg, 0.0, 360.0, "°"), "360°", |st, v, _| st.session_mut().scene_3d.yaw_deg = v)
        .num("scene-pitch", "Tilt", angle(c.pitch_deg, 90.0), "+90°", |st, v, _| st.session_mut().scene_3d.pitch_deg = v)
        .num("scene-zoom", "Size", Num::new(c.zoom * 100.0, 20.0, 400.0, "%"), "400%", |st, v, _| st.session_mut().scene_3d.zoom = v / 100.0)
        .sep()
        .button("scene-panel", "Open 3D panel", Button::Secondary, Look::Idle, |st| st.show_panel(Panel::Scene))
        .finish()
}

pub fn overlay(_ui: &Ui, _tool: Tool, _xf: &ViewXform, shape: Shape) -> Shape {
    shape
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    st.tools.scene.from.take().is_some()
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}
