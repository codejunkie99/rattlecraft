//! The 3D tool: turns, moves and paints the objects of the active 3D layer on the stage.
//!
//! While the pointer moves, a small picture is visible. The command runs at the end of the drag, so a drag is one undo step.

use rune::{El, LineCap, Shape};
use serde_json::{Value, json};

use super::{StageInput, Tool, handles};
use crate::app::AppState;
use crate::geometry::ViewXform;
use crate::panels::{Panel, scene};
use crate::ui::tokens::rgba;
use crate::ui::{Bar, Button, Edit, Look, Num, Ui, icons};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Turn,
    Pan,
    Zoom,
    Move,
    Paint,
}

impl Mode {
    const ALL: [Mode; 5] = [Mode::Turn, Mode::Pan, Mode::Zoom, Mode::Move, Mode::Paint];
}

#[derive(Default)]
pub struct State {
    pub mode: Mode,
    drag: Option<Gesture>,
}

struct Gesture {
    /// The camera and the selected object at the start.
    eye: Eye,
    node: Option<(u32, [f32; 3])>,
    stroke: Option<scene::Stroke>,
}

/// Degrees for each logical pixel of a drag.
const SPEED: f32 = 0.4;

/// The camera of the active 3D layer. It finds the place of a point in the document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eye {
    right: [f32; 3],
    up: [f32; 3],
    back: [f32; 3],
    target: [f32; 3],
    distance: f32,
    /// Tangent of half of the vertical field of view.
    tan: f32,
    flat: bool,
    size: [f32; 2],
    offset: [f32; 2],
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

impl Eye {
    pub fn new(s: &AppState) -> Option<Eye> {
        let info = scene::info(s)?;
        let l = s.active_layer()?;
        Some(Eye::from_camera(&info["camera"], [l.pixels.w.max(1) as f32, l.pixels.h.max(1) as f32], [l.offset_x as f32, l.offset_y as f32]))
    }

    fn from_camera(c: &Value, size: [f32; 2], offset: [f32; 2]) -> Eye {
        let angle = |k: &str| scene::num(&c[k]).to_radians().sin_cos();
        let ((sy, cy), (sp, cp), (sr, cr)) = (angle("yaw"), angle("pitch"), angle("roll"));
        let back = [cp * sy, sp, cp * cy];
        let right = [cy, 0.0, -sy];
        let up = cross(back, right);
        let mix = |a: [f32; 3], x: f32, b: [f32; 3], y: f32| [0, 1, 2].map(|i| a[i] * x + b[i] * y);
        Eye {
            right: mix(right, cr, up, sr),
            up: mix(up, cr, right, -sr),
            back,
            target: scene::vec3(&c["target"]),
            distance: scene::num(&c["distance"]).max(1e-4),
            tan: (scene::num(&c["fov"]).clamp(1.0, 170.0).to_radians() * 0.5).tan(),
            flat: c["projection"] == "orthographic",
            size,
            offset,
        }
    }

    /// The position in the document. Points behind the camera have none.
    pub fn project(&self, p: [f32; 3]) -> Option<[f32; 2]> {
        let d = sub(p, self.target);
        let depth = if self.flat { self.distance } else { self.distance - dot(d, self.back) };
        if depth < 1e-3 {
            return None;
        }
        let k = self.size[1] * 0.5 / (depth * self.tan);
        Some([self.offset[0] + self.size[0] * 0.5 + dot(d, self.right) * k, self.offset[1] + self.size[1] * 0.5 - dot(d, self.up) * k])
    }

    /// The movement in the scene for a movement in the document, at the depth of a point.
    fn movement(&self, at: [f32; 3], d: [f32; 2]) -> [f32; 3] {
        let depth = if self.flat { self.distance } else { (self.distance - dot(sub(at, self.target), self.back)).max(1e-3) };
        let k = depth * self.tan * 2.0 / self.size[1];
        [0, 1, 2].map(|i| (self.right[i] * d[0] - self.up[i] * d[1]) * k)
    }
}

/// The command for a drag.
fn command(mode: Mode, g: &Gesture, e: &StageInput) -> Option<(&'static str, Value)> {
    let d = [e.at[0] - e.start_at[0], e.at[1] - e.start_at[1]];
    let doc = [e.doc[0] - e.start[0], e.doc[1] - e.start[1]];
    let percent = |v: f32| (v / g.eye.size[1] * 100.0).clamp(-1000.0, 1000.0);
    match mode {
        // The object follows the pointer, so the camera goes to the other side.
        Mode::Turn => Some(("scene3d.orbit", json!({"yaw": (-d[0] * SPEED) % 360.0, "pitch": (d[1] * SPEED).clamp(-180.0, 180.0)}))),
        Mode::Pan => Some(("scene3d.pan", json!({"x": percent(doc[0]), "y": percent(doc[1])}))),
        Mode::Zoom => Some(("scene3d.dolly", json!({"distance": ((d[1] * 0.006).exp() * 100.0).clamp(1.0, 10_000.0)}))),
        Mode::Move => {
            let (id, at) = g.node?;
            let m = g.eye.movement(at, doc);
            Some(("scene3d.setNode", json!({"node": id, "x": at[0] + m[0], "y": at[1] + m[1], "z": at[2] + m[2]})))
        }
        Mode::Paint => None,
    }
}

pub fn input(st: &mut AppState, _tool: Tool, e: &StageInput) {
    let mode = st.tools.scene.mode;
    if e.down() {
        st.tools.scene.drag = None;
        let (Some(info), Some(eye)) = (scene::info(st), Eye::new(st)) else {
            st.show_panel(Panel::Scene);
            st.info("Select a 3D layer, or add a shape in the 3D panel.");
            return;
        };
        let node = scene::selected(st, &info).map(|n| (n["id"].as_u64().unwrap_or(0) as u32, scene::vec3(&n["position"])));
        let mut g = Gesture { eye, node, stroke: None };
        if mode == Mode::Paint {
            g.stroke = scene::stroke(st);
            if let Some(s) = &mut g.stroke {
                s.to(st, e.doc);
            }
        }
        st.tools.scene.drag = Some(g);
        return;
    }
    let Some(mut g) = st.tools.scene.drag.take() else { return };
    if e.cancelled {
        stop(st, g);
        return;
    }
    if let Some(s) = &mut g.stroke {
        s.to(st, e.doc);
    } else if !e.moved {
        if e.up() {
            pick(st, e.doc);
        }
    } else if let Some((id, p)) = command(mode, &g, e) {
        scene::live(st, id, &p, if e.up() { Edit::End } else { Edit::Change });
    }
    if !e.up() {
        st.tools.scene.drag = Some(g);
    } else if let Some(s) = g.stroke {
        s.finish(st, true);
    }
}

fn stop(st: &mut AppState, g: Gesture) {
    match g.stroke {
        Some(s) => s.finish(st, false),
        None => {
            scene::live_cancel(st);
        }
    }
}

/// Selects the object below the pointer.
fn pick(st: &mut AppState, at: [f32; 2]) {
    let hit = st.session_mut().dispatch("scene3d.pick", &json!({"x": at[0], "y": at[1]}));
    if let Some(id) = hit.ok().and_then(|h| h["node"].as_u64()) {
        st.panels.scene.node = Some(id as u32);
        st.touch();
    }
}

/// A number field for one value of a command. Angles have whole numbers.
#[allow(clippy::too_many_arguments)]
fn number<'u, 'a>(bar: Bar<'u, 'a>, name: &str, id: &'static str, base: Value, key: &'static str, v: f32, limit: [f32; 2], unit: &'static str) -> Bar<'u, 'a> {
    let (widest, step, decimals) = if unit == "°" { ("-180°", 1.0, 0) } else { ("-1000.00", 0.01, 2) };
    let n = Num::new(v, limit[0], limit[1], unit).step(step, decimals);
    bar.num(&format!("scene-tool-{key}"), name, n, widest, scene::setter(id, base, key, v))
}

pub fn options(ui: &Ui, _tool: Tool, bar: Bar) -> El {
    let s = ui.s;
    let Some(info) = scene::info(s) else {
        return bar
            .note("The active layer is not a 3D layer.")
            .button("scene-panel", "Open 3D panel", Button::Secondary, Look::Idle, |st| st.show_panel(Panel::Scene))
            .finish();
    };
    let mode = s.tools.scene.mode;
    let modes = [
        (&icons::ROTATE_VIEW, "Turn the view"),
        (&icons::HAND, "Move the view"),
        (&icons::ZOOM, "Go nearer or farther"),
        (&icons::MOVE, "Move the object"),
        (&icons::BRUSH, "Paint on the object"),
    ];
    let bar = bar.icons("scene-mode", &modes, mode as usize, |st, i| st.tools.scene.mode = Mode::ALL[i.min(4)]).sep();
    let c = &info["camera"];
    let bar = match mode {
        Mode::Turn | Mode::Pan => {
            let bar = number(bar, "Turn", "scene3d.setCamera", json!({}), "yaw", scene::num(&c["yaw"]), [-180.0, 180.0], "°");
            number(bar, "Tilt", "scene3d.setCamera", json!({}), "pitch", scene::num(&c["pitch"]), [-90.0, 90.0], "°")
        }
        Mode::Zoom => {
            let bar = number(bar, "Distance", "scene3d.setCamera", json!({}), "distance", scene::num(&c["distance"]), [0.01, 1000.0], "");
            number(bar, "Field of view", "scene3d.setCamera", json!({}), "fov", scene::num(&c["fov"]), [5.0, 120.0], "°")
        }
        Mode::Move => match scene::selected(s, &info) {
            Some(n) => {
                let p = scene::vec3(&n["position"]);
                let axes: [(&str, &'static str); 3] = [("X", "x"), ("Y", "y"), ("Z", "z")];
                axes.iter().enumerate().fold(bar, |bar, (i, (name, key))| number(bar, name, "scene3d.setNode", json!({"node": n["id"]}), *key, p[i], [-1000.0, 1000.0], ""))
            }
            None => bar.note("The scene has no object."),
        },
        Mode::Paint => {
            let p = &s.panels.scene.paint;
            let c = p.color;
            let bar = bar
                .num("scene-tool-brush", "Size", Num::new(p.brush, 1.0, 500.0, "px").step(1.0, 0).curve(2.0), "500 px", |st, v, _| st.panels.scene.paint.brush = v)
                .num("scene-tool-opacity", "Opacity", Num::percent(p.opacity * 100.0), "100%", |st, v, _| st.panels.scene.paint.opacity = v / 100.0);
            if p.channel == 0 {
                bar.color("scene-tool-color", "Brush color", crate::ui::tokens::rgb(c.r, c.g, c.b), move |st| {
                    crate::dialogs::color_picker::pick(st, "Brush color", c, |st, c, _| st.panels.scene.paint.color = c);
                })
            } else {
                bar
            }
        }
    };
    bar.sep()
        .button("scene-frame-tool", "Show all", Button::Secondary, Look::Idle, |st| {
            st.apply("scene3d.frame", &json!({}));
        })
        .button("scene-panel", "Open 3D panel", Button::Secondary, Look::Idle, |st| st.show_panel(Panel::Scene))
        .finish()
}

/// The corners of a box are numbered by bits: x is 1, y is 2, z is 4.
const EDGES: [(usize, usize); 12] = [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)];

pub fn overlay(ui: &Ui, _tool: Tool, xf: &ViewXform, mut shape: Shape) -> Shape {
    let s = ui.s;
    let (Some(info), Some(eye)) = (scene::info(s), Eye::new(s)) else { return shape };
    if s.tools.scene.mode != Mode::Paint
        && let Some(id) = scene::selected(s, &info).and_then(|n| n["id"].as_u64())
        && let Some(b) = scene::bounds(s, id as u32)
    {
        let corners: Vec<_> = (0..8).map(|i| eye.project([b[i & 1][0], b[(i >> 1) & 1][1], b[(i >> 2) & 1][2]]).map(|p| xf.to_stage(p))).collect();
        for (a, b) in EDGES {
            if let (Some(a), Some(b)) = (corners[a], corners[b]) {
                shape = handles::line(shape, a, b, handles::FRAME);
            }
        }
    }
    axes(shape, &eye, [46.0, s.stage_size()[1] - 46.0])
}

/// The directions of the scene: X is red, Y (up) is green, Z is blue.
fn axes(mut shape: Shape, eye: &Eye, c: [f32; 2]) -> Shape {
    // Lines of the letters from the center of the letter.
    const LETTERS: [&[[f32; 4]]; 3] = [
        &[[-2.5, -3.5, 2.5, 3.5], [2.5, -3.5, -2.5, 3.5]],
        &[[-2.5, -3.5, 0.0, 0.0], [2.5, -3.5, 0.0, 0.0], [0.0, 0.0, 0.0, 3.5]],
        &[[-2.5, -3.5, 2.5, -3.5], [2.5, -3.5, -2.5, 3.5], [-2.5, 3.5, 2.5, 3.5]],
    ];
    let colors = [rgba(232, 92, 78, 1.0), rgba(104, 186, 98, 1.0), rgba(86, 142, 236, 1.0)];
    let mut order = [0usize, 1, 2];
    // The axis that points away from the camera is behind the others.
    order.sort_by(|a, b| eye.back[*a].total_cmp(&eye.back[*b]));
    for i in order {
        let d = [eye.right[i], -eye.up[i]];
        let to = [c[0] + d[0] * 24.0, c[1] + d[1] * 24.0];
        shape = shape.line(c, to, 4.0, LineCap::Butt, rgba(0, 0, 0, 0.35)).line(c, to, 2.0, LineCap::Butt, colors[i]);
        let at = [c[0] + d[0] * 33.0, c[1] + d[1] * 33.0];
        for l in LETTERS[i] {
            let (a, b) = ([at[0] + l[0], at[1] + l[1]], [at[0] + l[2], at[1] + l[3]]);
            shape = shape.line(a, b, 3.0, LineCap::Butt, rgba(0, 0, 0, 0.35)).line(a, b, 1.25, LineCap::Butt, colors[i]);
        }
    }
    shape
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    match st.tools.scene.drag.take() {
        Some(g) => {
            stop(st, g);
            true
        }
        None => false,
    }
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eye(flat: bool) -> Eye {
        let projection = if flat { "orthographic" } else { "perspective" };
        Eye::from_camera(&json!({"target": [0.0, 0.0, 0.0], "yaw": 0.0, "pitch": 0.0, "roll": 0.0, "distance": 5.0, "fov": 90.0, "projection": projection}), [400.0, 200.0], [10.0, 20.0])
    }

    #[test]
    fn the_target_is_in_the_middle_and_up_is_up() {
        for flat in [false, true] {
            let e = eye(flat);
            assert_eq!(e.project([0.0; 3]), Some([210.0, 120.0]));
            let up = e.project([0.0, 5.0, 0.0]).unwrap();
            assert!((up[1] - 20.0).abs() < 1e-3 && (up[0] - 210.0).abs() < 1e-3);
            assert!(e.project([1.0, 0.0, 0.0]).unwrap()[0] > 210.0);
        }
        assert_eq!(eye(false).project([0.0, 0.0, 6.0]), None);
    }

    #[test]
    fn a_moved_object_stays_below_the_pointer() {
        for flat in [false, true] {
            let e = eye(flat);
            let from = [1.0, 0.5, 2.0];
            let m = e.movement(from, [30.0, -12.0]);
            let (a, b) = (e.project(from).unwrap(), e.project([from[0] + m[0], from[1] + m[1], from[2] + m[2]]).unwrap());
            assert!((b[0] - a[0] - 30.0).abs() < 1e-2 && (b[1] - a[1] + 12.0).abs() < 1e-2);
        }
    }

    #[test]
    fn the_box_of_the_selected_object_is_on_the_picture() {
        if !scene::available() {
            return;
        }
        let mut s = AppState::new(true);
        scene::example(&mut s);
        let id = s.panels.scene.node.unwrap();
        let (e, b) = (Eye::new(&s).unwrap(), scene::bounds(&s, id).unwrap());
        let [w, h] = s.doc_size().map(|v| v as f32);
        for i in 0..8 {
            let p = e.project([b[i & 1][0], b[(i >> 1) & 1][1], b[(i >> 2) & 1][2]]).unwrap();
            assert!(p[0] > 0.0 && p[1] > 0.0 && p[0] < w && p[1] < h, "{p:?}");
        }
    }
}
