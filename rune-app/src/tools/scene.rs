//! The 3D tool: turns, moves and paints the objects of the active 3D layer on the stage.
//!
//! While the pointer moves, a small picture is visible. The command runs at the end of the drag, so a drag is one undo step.
//! With a modifier key, a drag always changes the view: Alt turns it, Shift moves it, Command or Control changes the distance.

use rattlecraft_engine::studio5::scene3d::commands as engine;
use rune::{Color, El, LineCap, Mods, Shape};
use serde_json::{Value, json};

use super::{StageInput, Tool, handles};
use crate::app::AppState;
use crate::geometry::{ViewXform, distance, distance_to_segment};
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
    /// The next press makes the surface below the pointer sharp. The panel starts this mode.
    Focus,
}

impl Mode {
    const ALL: [Mode; 5] = [Mode::Turn, Mode::Pan, Mode::Zoom, Mode::Move, Mode::Paint];

    /// The modifier keys change the view with all modes.
    fn with(self, m: Mods) -> Mode {
        if m.alt {
            Mode::Turn
        } else if m.shift {
            Mode::Pan
        } else if m.cmd || m.ctrl {
            Mode::Zoom
        } else {
            self
        }
    }
}

/// What the lines at the selected object change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Handle {
    #[default]
    Move,
    Rotate,
    Scale,
}

impl Handle {
    const ALL: [Handle; 3] = [Handle::Move, Handle::Rotate, Handle::Scale];

    /// The names of the values in the command for an object.
    fn keys(self) -> [&'static str; 3] {
        match self {
            Handle::Move => ["x", "y", "z"],
            Handle::Rotate => ["rotateX", "rotateY", "rotateZ"],
            Handle::Scale => ["scaleX", "scaleY", "scaleZ"],
        }
    }
}

#[derive(Default)]
pub struct State {
    pub mode: Mode,
    pub handle: Handle,
    drag: Option<Gesture>,
}

struct Gesture {
    mode: Mode,
    handle: Handle,
    /// The camera and the selected object at the start.
    eye: Eye,
    node: Option<Node>,
    /// The line that the pointer holds: 0 is X, 1 is Y, 2 is Z.
    axis: Option<usize>,
    stroke: Option<scene::Stroke>,
}

/// The place of an object.
#[derive(Clone, Copy, Debug)]
struct Node {
    id: u32,
    at: [f32; 3],
    turn: [f32; 3],
    /// Percent.
    scale: [f32; 3],
    /// The object is in no group, so its axes are the axes of the scene.
    free: bool,
}

impl Node {
    fn new(n: &Value) -> Node {
        Node {
            id: n["id"].as_u64().unwrap_or(0) as u32,
            at: scene::vec3(&n["position"]),
            turn: scene::vec3(&n["rotation"]),
            scale: scene::vec3(&n["scale"]).map(|v| v * 100.0),
            free: n["parent"].is_null(),
        }
    }
}

/// Degrees for each logical pixel of a drag.
const SPEED: f32 = 0.4;
/// The length of the lines at an object, and the distance at which the pointer holds a line, in logical pixels.
const REACH: f32 = 72.0;
const TOLERANCE: f32 = 8.0;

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

    /// The distance of a point from the camera along the direction of the view.
    pub fn depth(&self, at: [f32; 3]) -> f32 {
        (self.distance - dot(sub(at, self.target), self.back)).max(1e-3)
    }

    /// The size in the scene of one pixel of the document, at the depth of a point.
    fn pixel(&self, at: [f32; 3]) -> f32 {
        let depth = if self.flat { self.distance } else { self.depth(at) };
        depth * self.tan * 2.0 / self.size[1]
    }

    /// The movement in the scene for a movement in the document, at the depth of a point.
    fn movement(&self, at: [f32; 3], d: [f32; 2]) -> [f32; 3] {
        let k = self.pixel(at);
        [0, 1, 2].map(|i| (self.right[i] * d[0] - self.up[i] * d[1]) * k)
    }

    /// The length in the scene of the lines at an object.
    fn reach(&self, at: [f32; 3], xf: &ViewXform) -> f32 {
        let zoom = distance(xf.to_stage([0.0, 0.0]), xf.to_stage([1.0, 0.0])).max(1e-6);
        self.pixel(at) * REACH / zoom
    }

    /// The line of an axis on the stage, from the object to the end.
    fn axis(&self, at: [f32; 3], i: usize, xf: &ViewXform) -> Option<[[f32; 2]; 2]> {
        let mut end = at;
        end[i] += self.reach(at, xf);
        Some([xf.to_stage(self.project(at)?), xf.to_stage(self.project(end)?)])
    }

    /// The circle around an axis on the stage.
    fn ring(&self, at: [f32; 3], i: usize, xf: &ViewXform) -> Vec<[f32; 2]> {
        let (r, a, b) = (self.reach(at, xf), (i + 1) % 3, (i + 2) % 3);
        let point = |k: i32| {
            let (sin, cos) = (k as f32 * std::f32::consts::TAU / 48.0).sin_cos();
            let mut p = at;
            p[a] += cos * r;
            p[b] += sin * r;
            Some(xf.to_stage(self.project(p)?))
        };
        (0..=48).filter_map(point).collect()
    }
}

/// The line at an object that is below the pointer.
fn caught(eye: &Eye, n: &Node, handle: Handle, at: [f32; 2], xf: &ViewXform) -> Option<usize> {
    let near = |line: &[[f32; 2]]| line.windows(2).map(|w| distance_to_segment(at, w[0], w[1])).fold(f32::INFINITY, f32::min);
    let far = [0, 1, 2].map(|i| {
        if handle == Handle::Rotate {
            return near(&eye.ring(n.at, i, xf));
        }
        match eye.axis(n.at, i, xf) {
            // All lines start in the middle, so the middle belongs to no line. A line to the camera has no direction.
            Some([a, b]) if distance(at, a) > TOLERANCE && distance(a, b) > TOLERANCE => near(&[a, b]),
            _ => f32::INFINITY,
        }
    });
    (0..3).filter(|i| far[*i] <= TOLERANCE).min_by(|a, b| far[*a].total_cmp(&far[*b]))
}

/// The change of an object along one axis. The values of the other axes stay.
fn along(g: &Gesture, n: &Node, i: usize, e: &StageInput) -> Option<Value> {
    let [from, to] = g.eye.axis(n.at, i, &e.xf)?;
    let (v, d) = ([to[0] - from[0], to[1] - from[1]], [e.at[0] - e.start_at[0], e.at[1] - e.start_at[1]]);
    // The part of the line that the pointer moved.
    let part = (d[0] * v[0] + d[1] * v[1]) / (v[0] * v[0] + v[1] * v[1]).max(1.0);
    let value = match g.handle {
        Handle::Move => n.at[i] + part * g.eye.reach(n.at, &e.xf),
        Handle::Scale => (n.scale[i] * (1.0 + part).max(0.01)).clamp(-10_000.0, 10_000.0),
        Handle::Rotate => {
            let angle = |p: [f32; 2]| (p[1] - from[1]).atan2(p[0] - from[0]).to_degrees();
            // The angle on the stage goes to the right. An axis to the person turns to the left.
            let turn = if g.eye.back[i] >= 0.0 { angle(e.start_at) - angle(e.at) } else { angle(e.at) - angle(e.start_at) };
            (n.turn[i] + turn + 180.0).rem_euclid(360.0) - 180.0
        }
    };
    let mut p = json!({"node": n.id});
    p[g.handle.keys()[i]] = json!(value);
    Some(p)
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
            let n = g.node?;
            if let Some(i) = g.axis {
                return Some(("scene3d.setNode", along(g, &n, i, e)?));
            }
            // A drag beside the lines moves the object with the pointer, turns it, or changes its size.
            let p = match g.handle {
                Handle::Move => {
                    let m = g.eye.movement(n.at, doc);
                    json!({"node": n.id, "x": n.at[0] + m[0], "y": n.at[1] + m[1], "z": n.at[2] + m[2]})
                }
                Handle::Rotate => json!({"node": n.id, "rotateY": (n.turn[1] + d[0] * SPEED + 180.0).rem_euclid(360.0) - 180.0}),
                Handle::Scale => {
                    let v = n.scale.map(|v| (v * (-d[1] * 0.006).exp()).clamp(-10_000.0, 10_000.0));
                    json!({"node": n.id, "scaleX": v[0], "scaleY": v[1], "scaleZ": v[2]})
                }
            };
            Some(("scene3d.setNode", p))
        }
        Mode::Paint | Mode::Focus => None,
    }
}

pub fn input(st: &mut AppState, _tool: Tool, e: &StageInput) {
    if e.down() {
        st.tools.scene.drag = None;
        let (Some(info), Some(eye)) = (scene::info(st), Eye::new(st)) else {
            st.show_panel(Panel::Scene);
            st.info("Select a 3D layer, or add a shape in the 3D panel.");
            return;
        };
        let (mode, handle) = (st.tools.scene.mode.with(e.pen.mods), st.tools.scene.handle);
        let node = scene::selected(st, &info).map(Node::new);
        let axis = node.filter(|n| mode == Mode::Move && n.free).and_then(|n| caught(&eye, &n, handle, e.at, &e.xf));
        let mut g = Gesture { mode, handle, eye, node, axis, stroke: None };
        if mode == Mode::Paint {
            g.stroke = scene::stroke(st, e.pen.eraser);
            if let Some(s) = &mut g.stroke {
                s.to(st, e.doc, e.pen.pressure.unwrap_or(1.0));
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
        // The pen has no pressure when it leaves the surface.
        let pressure = if e.up() { e.pen.pressure.filter(|p| *p > 0.0) } else { e.pen.pressure };
        if !e.up() || pressure.is_some() || e.pen.pressure.is_none() {
            s.to(st, e.doc, pressure.unwrap_or(1.0));
        }
    } else if g.mode == Mode::Focus {
        if e.up() {
            focus(st, &g.eye, e.doc);
        }
    } else if !e.moved {
        if e.up() && g.axis.is_none() {
            pick(st, e.doc);
        }
    } else if let Some((id, p)) = command(g.mode, &g, e) {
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

/// Makes the surface below the pointer sharp, and goes back to the view.
fn focus(st: &mut AppState, eye: &Eye, at: [f32; 2]) {
    let Some(layer) = st.active_layer_id() else { return };
    match engine::pick(st.session(), layer, at[0], at[1]) {
        Ok(Some(hit)) => {
            let depth = eye.depth([hit.point.x, hit.point.y, hit.point.z]);
            st.apply("scene3d.setCamera", &json!({"focusDistance": depth}));
            st.tools.scene.mode = Mode::Turn;
        }
        Ok(None) => st.info("No object is below the pointer."),
        Err(e) => st.error(e),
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
        Mode::Move => match scene::selected(s, &info).map(Node::new) {
            Some(n) => {
                let handle = s.tools.scene.handle;
                let kinds = [(&icons::MOVE, "Move the object"), (&icons::RESET, "Turn the object"), (&icons::FULLSCREEN, "Change the size of the object")];
                let bar = bar.icons("scene-handle", &kinds, handle as usize, |st, i| st.tools.scene.handle = Handle::ALL[i.min(2)]);
                let (v, limit, unit) = match handle {
                    Handle::Move => (n.at, 1000.0, ""),
                    Handle::Rotate => (n.turn, 360.0, "°"),
                    Handle::Scale => (n.scale, 10_000.0, "%"),
                };
                let base = json!({"node": n.id});
                let names = ["X", "Y", "Z"];
                (0..3).fold(bar, |bar, i| number(bar, names[i], "scene3d.setNode", base.clone(), handle.keys()[i], v[i], [-limit, limit], unit))
            }
            None => bar.note("The scene has no object."),
        },
        Mode::Paint => {
            let p = &s.panels.scene.paint;
            let names = scene::CHANNELS.map(|c| c.0);
            let size = Num::new(p.brush, 1.0, 1000.0, "px").step(1.0, 0).curve(2.0);
            let bar = bar
                .note(names[p.channel.min(5)])
                .num("scene-tool-brush", "Size", size, "1000 px", |st, v, _| st.panels.scene.paint.brush = v)
                .num("scene-tool-hardness", "Hardness", Num::percent(p.hardness * 100.0), "100%", |st, v, _| st.panels.scene.paint.hardness = v / 100.0)
                .num("scene-tool-opacity", "Opacity", Num::percent(p.opacity * 100.0), "100%", |st, v, _| st.panels.scene.paint.opacity = v / 100.0);
            if p.has_color() {
                let c = s.session().foreground;
                bar.color("scene-tool-color", "Foreground color", crate::ui::tokens::rgb(c.r, c.g, c.b), scene::pick_color)
            } else {
                bar.num("scene-tool-level", "Value", Num::percent(p.level * 100.0), "100%", |st, v, _| st.panels.scene.paint.level = v / 100.0)
            }
        }
        Mode::Focus => bar.note("Press the point that must be sharp."),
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
    let node = scene::selected(s, &info).map(Node::new).filter(|n| n.free && s.tools.scene.mode == Mode::Move);
    if let Some(n) = node {
        let held = s.tools.scene.drag.as_ref().and_then(|g| g.axis);
        shape = lines(shape, &eye, &n, s.tools.scene.handle, held, xf);
    }
    axes(shape, &eye, [46.0, s.stage_size()[1] - 46.0])
}

/// The colors of the axes: X is red, Y is green, Z is blue.
fn colors() -> [Color; 3] {
    [rgba(232, 92, 78, 1.0), rgba(104, 186, 98, 1.0), rgba(86, 142, 236, 1.0)]
}

/// The lines at the selected object. A drag along a line changes only this axis.
fn lines(mut shape: Shape, eye: &Eye, n: &Node, handle: Handle, held: Option<usize>, xf: &ViewXform) -> Shape {
    let shadow = rgba(0, 0, 0, 0.35);
    for (i, color) in colors().into_iter().enumerate() {
        let w = if held == Some(i) { 3.5 } else { 2.0 };
        if handle == Handle::Rotate {
            for p in eye.ring(n.at, i, xf).windows(2) {
                shape = shape.line(p[0], p[1], w + 2.0, LineCap::Butt, shadow).line(p[0], p[1], w, LineCap::Butt, color);
            }
            continue;
        }
        let Some([a, b]) = eye.axis(n.at, i, xf) else { continue };
        let length = distance(a, b);
        // A line to the camera is only a point.
        if length <= TOLERANCE {
            continue;
        }
        let d = [(b[0] - a[0]) / length, (b[1] - a[1]) / length];
        let end = [b[0] + d[0] * 5.0, b[1] + d[1] * 5.0];
        shape = shape.line(a, end, w + 2.0, LineCap::Butt, shadow).line(a, b, w, LineCap::Butt, color);
        if handle == Handle::Scale {
            let start = [b[0] - d[0] * 5.0, b[1] - d[1] * 5.0];
            shape = shape.line(start, end, 10.0, LineCap::Butt, color);
        } else {
            // The point of an arrow, from three short lines.
            for (k, width) in [(-7.0, 9.0), (-3.0, 6.0), (1.0, 3.0)] {
                let at = |v: f32| [b[0] + d[0] * v, b[1] + d[1] * v];
                shape = shape.line(at(k), at(k + 4.0), width, LineCap::Butt, color);
            }
        }
    }
    shape
}

/// The directions of the scene: X is red, Y (up) is green, Z is blue.
fn axes(mut shape: Shape, eye: &Eye, c: [f32; 2]) -> Shape {
    // Lines of the letters from the center of the letter.
    const LETTERS: [&[[f32; 4]]; 3] = [
        &[[-2.5, -3.5, 2.5, 3.5], [2.5, -3.5, -2.5, 3.5]],
        &[[-2.5, -3.5, 0.0, 0.0], [2.5, -3.5, 0.0, 0.0], [0.0, 0.0, 0.0, 3.5]],
        &[[-2.5, -3.5, 2.5, -3.5], [2.5, -3.5, -2.5, 3.5], [-2.5, 3.5, 2.5, 3.5]],
    ];
    let colors = colors();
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
    use rune::Phase;
    use rune::time::Instant;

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

    /// One drag of the 3D tool between two points of the stage.
    fn drag(s: &mut AppState, from: [f32; 2], to: [f32; 2], mods: Mods) {
        let xf = s.xform();
        let pen = crate::tools::input::Pen { mods, ..Default::default() };
        for (at, phase) in [(from, Phase::Down), (to, Phase::Move), (to, Phase::Up)] {
            let e = StageInput {
                doc: xf.to_doc(at),
                at,
                last: xf.to_doc(from),
                start: xf.to_doc(from),
                start_at: from,
                phase,
                moved: phase != Phase::Down,
                cancelled: false,
                pen,
                time: Instant::now(),
                xf,
            };
            input(s, Tool::Scene, &e);
        }
    }

    fn camera(s: &AppState) -> [f32; 3] {
        let i = scene::info(s).unwrap();
        ["yaw", "distance", "target"].map(|k| if k == "target" { scene::vec3(&i["camera"][k])[0] } else { scene::num(&i["camera"][k]) })
    }

    #[test]
    fn the_modifier_keys_change_the_view_with_each_mode() {
        if !scene::available() {
            return;
        }
        for mode in Mode::ALL {
            for (n, mods) in [Mods { alt: true, ..Default::default() }, Mods { ctrl: true, ..Default::default() }, Mods { shift: true, ..Default::default() }].into_iter().enumerate() {
                let mut s = AppState::new(true);
                scene::example(&mut s);
                s.tools.scene.mode = mode;
                let (steps, before) = (s.session().past.len(), camera(&s));
                drag(&mut s, [300.0, 300.0], [340.0, 330.0], mods);
                let after = camera(&s);
                let changed = [0, 1, 2].map(|i| (after[i] - before[i]).abs() > 1e-4);
                assert_eq!(changed, [n == 0, n == 1, n == 2], "{mode:?}");
                assert_eq!(s.session().past.len(), steps + 1);
            }
        }
    }

    #[test]
    fn alt_and_a_drag_in_the_window_turn_the_view() {
        if !scene::available() {
            return;
        }
        let mut s = AppState::new(true);
        scene::example(&mut s);
        s.tools.scene.mode = Mode::Paint;
        let (steps, before) = (s.session().past.len(), camera(&s));
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1440.0, 900.0), rune::Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);
        let r = crate::shell::stage_rect(&rt.state);
        rt.physical_input(rune::PhysicalInput::Modifiers(Mods { alt: true, ..Default::default() }));
        rt.pointer_move(r.x + 300.0, r.y + 300.0);
        rt.pointer_down(r.x + 300.0, r.y + 300.0);
        rt.pointer_move(r.x + 340.0, r.y + 330.0);
        rt.pointer_up(r.x + 340.0, r.y + 330.0);
        rt.frame(1.0 / 60.0);
        assert!((camera(&rt.state)[0] - before[0]).abs() > 1.0);
        assert_eq!(rt.state.session().past.len(), steps + 1);
    }

    #[test]
    fn a_drag_along_a_line_changes_only_its_axis() {
        if !scene::available() {
            return;
        }
        for handle in Handle::ALL {
            for i in 0..3 {
                let mut s = AppState::new(true);
                scene::example(&mut s);
                (s.tools.scene.mode, s.tools.scene.handle) = (Mode::Move, handle);
                let node = |s: &AppState| Node::new(scene::selected(s, &scene::info(s).unwrap()).unwrap());
                let (eye, xf, old) = (Eye::new(&s).unwrap(), s.xform(), node(&s));
                let line = if handle == Handle::Rotate { eye.ring(old.at, i, &xf) } else { eye.axis(old.at, i, &xf).unwrap().to_vec() };
                // A place that belongs only to this line.
                let mut points = line.windows(2).flat_map(|w| [0.3, 0.6, 0.9].map(|k| [w[0][0] + (w[1][0] - w[0][0]) * k, w[0][1] + (w[1][1] - w[0][1]) * k]));
                let Some(from) = points.find(|p| caught(&eye, &old, handle, *p, &xf) == Some(i)) else { continue };
                let center = xf.to_stage(eye.project(old.at).unwrap());
                let to = if handle == Handle::Rotate { [from[0] + (from[1] - center[1]) * 0.3, from[1] - (from[0] - center[0]) * 0.3] } else { [from[0] * 1.5 - center[0] * 0.5, from[1] * 1.5 - center[1] * 0.5] };
                drag(&mut s, from, to, Mods::default());
                let new = node(&s);
                for (kind, a, b) in [(Handle::Move, old.at, new.at), (Handle::Rotate, old.turn, new.turn), (Handle::Scale, old.scale, new.scale)] {
                    for k in 0..3 {
                        assert_eq!((a[k] - b[k]).abs() > 1e-3, kind == handle && k == i, "{handle:?} {i}: {kind:?} {k}, {a:?} {b:?}");
                    }
                }
            }
        }
    }
}
