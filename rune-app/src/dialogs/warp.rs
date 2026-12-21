//! The warp workspaces: puppet warp with pins, perspective warp with planes, and warp with a grid or a style.
//!
//! The three workspaces send the parameters of their command to the engine for each change. The command gives the
//! picture for the canvas and, at the end, the result in the document.

use serde_json::{Value, json};

use rune::{El, Key, KeyEvent, LineCap, Shape, col, row};

use super::workspace::{self as ws, INNER, Live, Source, W};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::geometry::{ViewXform, distance};
use crate::tools::{StageInput, Tool, handles};
use crate::ui::kit::alpha;
use crate::ui::tokens::rgb;
use crate::ui::{Bar, Button, Edit, Look, Num, Ui, icons};

const STYLES: [(&str, &str); 16] = [
    ("custom", "Custom"),
    ("arc", "Arc"),
    ("arcLower", "Arc lower"),
    ("arcUpper", "Arc upper"),
    ("arch", "Arch"),
    ("bulge", "Bulge"),
    ("shellLower", "Shell lower"),
    ("shellUpper", "Shell upper"),
    ("flag", "Flag"),
    ("wave", "Wave"),
    ("fish", "Fish"),
    ("rise", "Rise"),
    ("fisheye", "Fisheye"),
    ("inflate", "Inflate"),
    ("squeeze", "Squeeze"),
    ("twist", "Twist"),
];
const GRIDS: [&str; 4] = ["1 × 1", "3 × 3", "4 × 4", "5 × 5"];
const GRID_SIZE: [usize; 4] = [1, 3, 4, 5];
const MODES: [(&str, &str); 3] = [("rigid", "Rigid"), ("normal", "Normal"), ("distort", "Distort")];
const DENSITIES: [(&str, &str); 3] = [("fewer", "Fewer"), ("normal", "Normal"), ("more", "More")];
const STRAIGHTEN: [(&str, &str); 4] = [("none", "None"), ("vertical", "Vertical"), ("horizontal", "Horizontal"), ("both", "Both")];
const UNDO: usize = 50;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Pin {
    from: [f32; 2],
    to: [f32; 2],
    /// `None` lets the mesh select the rotation.
    rotate: Option<f32>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Plane {
    src: [[f32; 2]; 4],
    dst: [[f32; 2]; 4],
}

/// The part of the state that the undo button changes.
#[derive(Clone, PartialEq)]
enum Work {
    Puppet {
        pins: Vec<Pin>,
    },
    /// `layout` is true while the person draws the planes. After that, the corners move the picture.
    Perspective {
        planes: Vec<Plane>,
        layout: bool,
    },
    Grid {
        style: usize,
        size: usize,
        points: Vec<[f32; 2]>,
    },
}

#[derive(Clone, PartialEq)]
struct Values {
    mode: usize,
    density: usize,
    expansion: f32,
    straighten: usize,
    bend: f32,
    horizontal: f32,
    vertical: f32,
    upright: bool,
}

pub struct WarpSpace {
    /// The area of the layer in the document: left, top, right, bottom.
    area: [f32; 4],
    work: Work,
    undo: Vec<Work>,
    v: Values,
    selected: Option<usize>,
    mesh: bool,
    /// The positions at the start of the drag.
    held: Option<Work>,
    live: Live,
    failed: bool,
}

pub fn open_puppet(st: &mut AppState) {
    start(st, |_| Work::Puppet { pins: Vec::new() });
}

pub fn open_perspective(st: &mut AppState) {
    start(st, |a| {
        let q = [[a[0], a[1]], [a[2], a[1]], [a[2], a[3]], [a[0], a[3]]];
        Work::Perspective { planes: vec![Plane { src: q, dst: q }], layout: false }
    });
}

pub fn open_cage(st: &mut AppState) {
    start(st, |a| Work::Grid { style: 0, size: 1, points: grid(a, GRID_SIZE[1]) });
}

fn start(st: &mut AppState, make: impl FnOnce([f32; 4]) -> Work) {
    ws::start(st, |st| {
        let src = Source::of(st)?;
        let area = visible(&src);
        Ok(WarpSpace {
            work: make(area),
            area,
            undo: Vec::new(),
            v: Values { mode: 1, density: 1, expansion: 2.0, straighten: 0, bend: 50.0, horizontal: 0.0, vertical: 0.0, upright: false },
            selected: None,
            mesh: true,
            held: None,
            live: Live::default(),
            failed: false,
        })
    });
}

fn with(st: &mut AppState, f: impl FnOnce(&mut WarpSpace, &mut AppState)) {
    st.with_dialog::<WarpSpace>(f);
}

/// The area of the pixels that are not transparent.
fn visible(src: &Source) -> [f32; 4] {
    let (w, h) = (src.px.w, src.px.h);
    let (mut lo, mut hi) = ([w, h], [0, 0]);
    for y in 0..h {
        for x in 0..w {
            if src.px.data[(y as usize * w as usize + x as usize) * 4 + 3] > 0 {
                lo = [lo[0].min(x), lo[1].min(y)];
                hi = [hi[0].max(x + 1), hi[1].max(y + 1)];
            }
        }
    }
    if lo[0] >= hi[0] {
        (lo, hi) = ([0, 0], [w, h]);
    }
    let at = |p: [u32; 2]| [p[0] as f32 + src.at[0] as f32, p[1] as f32 + src.at[1] as f32];
    let (a, b) = (at(lo), at(hi));
    [a[0], a[1], b[0], b[1]]
}

/// The control points of a grid without a change: `3 * n + 1` in each direction, line by line.
fn grid(a: [f32; 4], n: usize) -> Vec<[f32; 2]> {
    let side = 3 * n + 1;
    let k = |i: usize| i as f32 / (side - 1) as f32;
    (0..side * side).map(|i| [a[0] + (a[2] - a[0]) * k(i % side), a[1] + (a[3] - a[1]) * k(i / side)]).collect()
}

/// A point on a cubic curve with four control points.
fn cubic(p: [[f32; 2]; 4], t: f32) -> [f32; 2] {
    let s = 1.0 - t;
    let b = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
    std::array::from_fn(|k| (0..4).map(|i| p[i][k] * b[i]).sum())
}

fn inside(q: &[[f32; 2]; 4], p: [f32; 2]) -> bool {
    let mut odd = false;
    for i in 0..4 {
        let (a, b) = (q[i], q[(i + 3) % 4]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            odd = !odd;
        }
    }
    odd
}

fn list(q: &[[f32; 2]; 4]) -> Value {
    json!(q.iter().map(|p| json!([p[0], p[1]])).collect::<Vec<_>>())
}

impl WarpSpace {
    fn command(&self) -> &'static str {
        match self.work {
            Work::Puppet { .. } => "edit.puppetWarp",
            Work::Perspective { .. } => "edit.perspectiveWarp",
            Work::Grid { .. } => "edit.warpCage",
        }
    }

    /// The parameters of the command, or nothing if the picture does not change.
    fn params(&self) -> Option<Value> {
        let v = &self.v;
        match &self.work {
            Work::Puppet { pins } => {
                if pins.iter().all(|p| p.from == p.to && p.rotate.is_none()) {
                    return None;
                }
                let pins: Vec<Value> = pins
                    .iter()
                    .map(|p| {
                        let mut v = json!({"x": p.from[0], "y": p.from[1], "toX": p.to[0], "toY": p.to[1]});
                        if let Some(r) = p.rotate {
                            v["rotate"] = json!(r);
                        }
                        v
                    })
                    .collect();
                Some(json!({"pins": pins, "mode": MODES[v.mode].0, "density": DENSITIES[v.density].0, "expansion": v.expansion}))
            }
            Work::Perspective { planes, layout } => {
                if *layout || planes.is_empty() || (v.straighten == 0 && planes.iter().all(|p| p.src == p.dst)) {
                    return None;
                }
                let quads: Vec<Value> = planes.iter().map(|p| json!({"src": list(&p.src), "dst": list(&p.dst)})).collect();
                Some(json!({"quads": quads, "straighten": STRAIGHTEN[v.straighten].0}))
            }
            Work::Grid { style: 0, size, points } => {
                let n = GRID_SIZE[*size];
                if *points == grid(self.area, n) {
                    return None;
                }
                let points: Vec<Value> = points.iter().map(|p| json!([p[0], p[1]])).collect();
                Some(json!({"style": "custom", "columns": n, "rows": n, "points": points}))
            }
            Work::Grid { style, .. } => {
                if v.bend == 0.0 && v.horizontal == 0.0 && v.vertical == 0.0 {
                    return None;
                }
                let orientation = if v.upright { "vertical" } else { "horizontal" };
                Some(
                    json!({"style": STYLES[*style].0, "bend": v.bend, "horizontal": v.horizontal, "vertical": v.vertical, "orientation": orientation}),
                )
            }
        }
    }

    fn refresh(&mut self, st: &mut AppState, phase: Edit) {
        if phase == Edit::Begin || !self.live.due(phase) {
            return;
        }
        let id = self.command();
        let Some(p) = self.params() else {
            self.failed = false;
            st.preview_cancel();
            return;
        };
        let done = self.live.time(|| st.preview(id, &p));
        self.failed = done.is_err();
        // During a drag, a position that is not possible is normal. The message comes at the end.
        if let (Err(e), Edit::End) = (done, phase) {
            st.preview_cancel();
            st.error(format!("This shape is not possible. {e}."));
        }
    }

    fn remember(&mut self) {
        if self.undo.len() == UNDO {
            self.undo.remove(0);
        }
        self.undo.push(self.work.clone());
    }

    fn step_back(&mut self, st: &mut AppState) {
        if let Some(w) = self.undo.pop() {
            self.work = w;
            self.selected = None;
            self.refresh(st, Edit::End);
        }
    }

    fn reset(&mut self, st: &mut AppState) {
        self.remember();
        match &mut self.work {
            Work::Puppet { pins } => pins.clear(),
            Work::Perspective { planes, .. } => planes.iter_mut().for_each(|p| p.dst = p.src),
            Work::Grid { size, points, .. } => *points = grid(self.area, GRID_SIZE[*size]),
        }
        self.selected = None;
        self.refresh(st, Edit::End);
    }

    fn set(&mut self, st: &mut AppState, phase: Edit, f: impl FnOnce(&mut Values)) {
        if phase != Edit::Begin {
            f(&mut self.v);
            self.refresh(st, phase);
        }
    }

    fn edit(&mut self, st: &mut AppState, f: impl FnOnce(&mut Work)) {
        self.remember();
        f(&mut self.work);
        self.refresh(st, Edit::End);
    }

    /// The handles that a person can drag, in the document.
    fn handles(&self) -> Vec<[f32; 2]> {
        match &self.work {
            Work::Puppet { pins } => pins.iter().map(|p| p.to).collect(),
            Work::Perspective { planes, layout } => planes.iter().flat_map(|p| if *layout { p.src } else { p.dst }).collect(),
            Work::Grid { style: 0, points, .. } => points.clone(),
            Work::Grid { .. } => Vec::new(),
        }
    }

    fn move_handle(&mut self, i: usize, by: [f32; 2]) {
        let Some(held) = &self.held else { return };
        let add = |p: [f32; 2]| [p[0] + by[0], p[1] + by[1]];
        match (&mut self.work, held) {
            (Work::Puppet { pins }, Work::Puppet { pins: old }) => {
                if let (Some(p), Some(o)) = (pins.get_mut(i), old.get(i)) {
                    p.to = add(o.to);
                }
            }
            (Work::Perspective { planes, layout }, Work::Perspective { planes: old, .. }) => {
                let layout = *layout;
                let Some(at) = old.get(i / 4).map(|p| if layout { p.src[i % 4] } else { p.dst[i % 4] }) else { return };
                // Corners at the same position belong to two planes. They move together.
                for (p, o) in planes.iter_mut().zip(old) {
                    for k in 0..4 {
                        if distance(if layout { o.src[k] } else { o.dst[k] }, at) < 0.5 {
                            if layout {
                                p.src[k] = add(o.src[k]);
                                p.dst[k] = p.src[k];
                            } else {
                                p.dst[k] = add(o.dst[k]);
                            }
                        }
                    }
                }
            }
            (Work::Grid { size, points, .. }, Work::Grid { points: old, .. }) => {
                let side = 3 * GRID_SIZE[*size] + 1;
                let (x, y) = ((i % side) as i32, (i / side) as i32);
                // A corner of a cell takes its curve handles with it.
                let reach = if x % 3 == 0 && y % 3 == 0 { 1 } else { 0 };
                for (k, (p, o)) in points.iter_mut().zip(old).enumerate() {
                    let (a, b) = ((k % side) as i32, (k / side) as i32);
                    if (a - x).abs() <= reach && (b - y).abs() <= reach {
                        *p = add(*o);
                    }
                }
            }
            _ => {}
        }
    }

    fn slider(&self, ui: &Ui, key: &str, name: &str, n: Num, default: f32, set: fn(&mut Values, f32)) -> El {
        ui.slider(key, name, n, default, INNER, move |st, x, phase| with(st, |d, st| d.set(st, phase, |v| set(v, x))))
    }

    fn mesh_switch(&self, ui: &Ui) -> El {
        ui.switch_row("warp-mesh", "Show the mesh", self.mesh, |st, on| with(st, |d, _| d.mesh = on))
    }

    fn puppet(&self, ui: &Ui, pins: &[Pin]) -> El {
        let v = &self.v;
        let mut out = col()
            .w(INNER)
            .child(ui.section("Mesh"))
            .child(
                ws::group_body()
                    .child(ui.label2("Mode"))
                    .child(
                        ui.segmented("puppet-mode", &MODES.map(|m| m.1), v.mode, INNER, |st, i| {
                            with(st, |d, st| d.set(st, Edit::End, |v| v.mode = i))
                        }),
                    )
                    .child(ui.label2("Density"))
                    .child(ui.segmented("puppet-density", &DENSITIES.map(|m| m.1), v.density, INNER, |st, i| {
                        with(st, |d, st| d.set(st, Edit::End, |v| v.density = i))
                    }))
                    .child(self.slider(ui, "puppet-expansion", "Expansion", Num::new(v.expansion, 0.0, 100.0, "px"), 2.0, |v, x| v.expansion = x)),
            )
            .child(ws::divider(ui))
            .child(ui.section("Pins"));
        out =
            match self.selected.and_then(|i| pins.get(i)) {
                None if pins.is_empty() => {
                    out.child(ui.paragraph("Press on the picture to set a pin. Set pins on the parts that must stay, then drag another pin.", INNER))
                }
                None => out.child(ui.paragraph(format!("{} pins. Press on a pin to select it.", pins.len()), INNER)),
                Some(p) => {
                    let auto = p.rotate.is_none();
                    let mut body = ws::group_body().child(ui.switch_row("puppet-auto", "Automatic rotation", auto, |st, on| {
                        with(st, |d, st| {
                            let i = d.selected;
                            d.edit(st, |w| {
                                if let (Work::Puppet { pins }, Some(i)) = (w, i) {
                                    if let Some(p) = pins.get_mut(i) {
                                        p.rotate = if on { None } else { Some(0.0) };
                                    }
                                }
                            });
                        });
                    }));
                    if let Some(r) = p.rotate {
                        body = body.child(ui.slider("puppet-rotate", "Rotation", Num::new(r, -180.0, 180.0, "°"), 0.0, INNER, |st, v, phase| {
                            with(st, |d, st| {
                                if phase == Edit::Begin {
                                    d.remember();
                                    return;
                                }
                                let i = d.selected;
                                if let (Work::Puppet { pins }, Some(i)) = (&mut d.work, i) {
                                    if let Some(p) = pins.get_mut(i) {
                                        p.rotate = Some(v);
                                    }
                                }
                                d.refresh(st, phase);
                            });
                        }));
                    }
                    out.child(body.child(
                        ui.btn("puppet-delete", "Remove the pin", Button::Secondary).on_press(|st: &mut AppState| with(st, |d, st| d.remove(st))),
                    ))
                }
            };
        out
    }

    fn remove(&mut self, st: &mut AppState) {
        let Some(i) = self.selected.take() else { return };
        self.edit(st, |w| match w {
            Work::Puppet { pins } if i < pins.len() => {
                pins.remove(i);
            }
            Work::Perspective { planes, .. } if planes.len() > 1 && i / 4 < planes.len() => {
                planes.remove(i / 4);
            }
            _ => {}
        });
    }

    /// Adds a plane at the right side of the last plane. The two planes have a common edge.
    fn add_plane(&mut self, st: &mut AppState) {
        let [x0, y0, x1, y1] = self.area;
        self.edit(st, |w| {
            if let Work::Perspective { planes, layout } = w {
                *layout = true;
                match planes.last().copied() {
                    // The first plane covers the complete layer. It becomes the left half.
                    Some(p) if planes.len() == 1 && p.src[0] == [x0, y0] && p.src[2] == [x1, y1] => {
                        let m = (x0 + x1) * 0.5;
                        let q = |a: f32, b: f32| [[a, y0], [b, y0], [b, y1], [a, y1]];
                        *planes = vec![Plane { src: q(x0, m), dst: q(x0, m) }, Plane { src: q(m, x1), dst: q(m, x1) }];
                    }
                    Some(p) => {
                        let next = |a: [f32; 2], b: [f32; 2]| [b[0] + (b[0] - a[0]) * 0.5, b[1] + (b[1] - a[1]) * 0.5];
                        let q = [p.src[1], next(p.src[0], p.src[1]), next(p.src[3], p.src[2]), p.src[2]];
                        planes.push(Plane { src: q, dst: q });
                    }
                    None => {}
                }
                planes.iter_mut().for_each(|p| p.dst = p.src);
            }
        });
    }

    fn perspective(&self, ui: &Ui, planes: &[Plane], layout: bool) -> El {
        let mut buttons = row()
            .gap(8.0)
            .child(ui.btn("plane-add", "Add a plane", Button::Secondary).on_press(|st: &mut AppState| with(st, |d, st| d.add_plane(st))));
        if planes.len() > 1 && self.selected.is_some() {
            buttons = buttons
                .child(ui.btn("plane-delete", "Remove the plane", Button::Secondary).on_press(|st: &mut AppState| with(st, |d, st| d.remove(st))));
        }
        let help =
            if layout { "Move the corners to the edges of a building or another flat object." } else { "Move the corners. The picture follows." };
        let mut out = col().w(INNER).child(ui.section("Planes")).child(
            ws::group_body()
                .child(ui.segmented("plane-step", &["Layout", "Warp"], !layout as usize, INNER, |st, i| {
                    with(st, |d, st| {
                        d.edit(st, |w| {
                            if let Work::Perspective { planes, layout } = w {
                                *layout = i == 0;
                                planes.iter_mut().for_each(|p| p.dst = p.src);
                            }
                        });
                    });
                }))
                .child(ui.paragraph(help, INNER))
                .child(buttons),
        );
        if !layout {
            out = out.child(ws::divider(ui)).child(ui.section("Straighten")).child(ui.segmented(
                "plane-straighten",
                &STRAIGHTEN.map(|s| s.1),
                self.v.straighten,
                INNER,
                |st, i| {
                    with(st, |d, st| d.set(st, Edit::End, |v| v.straighten = i));
                },
            ));
        }
        out.child(ui.gap(8.0)).child(self.mesh_switch(ui))
    }

    fn grid_view(&self, ui: &Ui, style: usize, size: usize) -> El {
        let v = &self.v;
        let mut body = ws::group_body().child(ws::choice(ui, "warp-style", "Style", &STYLES.map(|s| s.1), style, |st, i| {
            with(st, |d, st| {
                d.edit(st, |w| {
                    if let Work::Grid { style, .. } = w {
                        *style = i;
                    }
                });
            });
        }));
        if style == 0 {
            body = body
                .child(ui.label2("Grid"))
                .child(ui.segmented("warp-grid", &GRIDS, size, INNER, |st, i| {
                    with(st, |d, st| {
                        let points = grid(d.area, GRID_SIZE[i]);
                        d.edit(st, |w| {
                            if let Work::Grid { size, points: p, .. } = w {
                                (*size, *p) = (i, points);
                            }
                        });
                    });
                }))
                .child(self.mesh_switch(ui))
                .child(ui.paragraph("Drag a point of the grid. A corner takes its curve handles with it.", INNER));
        } else {
            body = body
                .child(self.slider(ui, "warp-bend", "Bend", Num::new(v.bend, -100.0, 100.0, "%"), 50.0, |v, x| v.bend = x))
                .child(
                    self.slider(ui, "warp-horizontal", "Horizontal distortion", Num::new(v.horizontal, -100.0, 100.0, "%"), 0.0, |v, x| {
                        v.horizontal = x
                    }),
                )
                .child(self.slider(ui, "warp-vertical", "Vertical distortion", Num::new(v.vertical, -100.0, 100.0, "%"), 0.0, |v, x| v.vertical = x))
                .child(ui.segmented("warp-orientation", &["Horizontal", "Vertical"], v.upright as usize, INNER, |st, i| {
                    with(st, |d, st| d.set(st, Edit::End, |v| v.upright = i == 1))
                }));
        }
        col().w(INNER).child(ui.section("Shape")).child(body)
    }
}

impl Dialog for WarpSpace {
    fn title(&self, _st: &AppState) -> String {
        match self.work {
            Work::Puppet { .. } => "Puppet Warp",
            Work::Perspective { .. } => "Perspective Warp",
            Work::Grid { .. } => "Warp",
        }
        .into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Workspace { w: W }
    }

    fn view(&self, ui: &Ui) -> El {
        let body = match &self.work {
            Work::Puppet { pins } => self.puppet(ui, pins),
            Work::Perspective { planes, layout } => self.perspective(ui, planes, *layout),
            Work::Grid { style, size, .. } => self.grid_view(ui, *style, *size),
        };
        col().w(INNER).child(body).child(ui.gap(16.0))
    }

    fn bar(&self, ui: &Ui, bar: Bar) -> El {
        let icon = match self.work {
            Work::Puppet { .. } => &icons::PUPPET,
            Work::Perspective { .. } => &icons::PERSPECTIVE,
            Work::Grid { .. } => &icons::WARP,
        };
        let note = match &self.work {
            Work::Puppet { .. } => "Press to set a pin, drag a pin to bend the picture. Backspace removes the selected pin.",
            Work::Perspective { layout: true, .. } => "Move the corners of the planes, then select Warp.",
            Work::Perspective { .. } => "Drag a corner. Common corners move together.",
            Work::Grid { style: 0, .. } => "Drag a point of the grid.",
            Work::Grid { .. } => "Change the values of the style.",
        };
        bar.title(icon, &self.title(ui.s)).sep().note(note).finish()
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let undo =
            ws::small_btn(ui, "warp-undo", &icons::UNDO, "Undo the last change", !self.undo.is_empty(), |st| with(st, |d, st| d.step_back(st)));
        let reset = ws::small_btn(ui, "warp-reset", &icons::RESET, "Reset the shape", self.params().is_some(), |st| with(st, |d, st| d.reset(st)));
        let compare = ui
            .icon_btn("warp-compare", &icons::COMPARE, "Show before and after side by side", Look::on(ui.s.view.compare.is_some()))
            .on_press(|st: &mut AppState| {
                st.view.compare = if st.view.compare.is_some() { None } else { Some(0.5) };
            });
        Some(row().gap(2.0).items_center().child(undo).child(reset).child(compare))
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        !self.failed
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        st.view.compare = None;
        let Some(p) = self.params() else {
            st.preview_cancel();
            return true;
        };
        match st.preview_commit(self.command(), &p) {
            Ok(_) => true,
            Err(e) => {
                st.error(format!("The warp did not run. {e}."));
                false
            }
        }
    }

    fn cancel(&mut self, st: &mut AppState) {
        st.view.compare = None;
    }

    fn stage_input(&mut self, st: &mut AppState, e: &StageInput) -> bool {
        if matches!(st.tools.tool, Tool::Hand | Tool::Zoom) {
            return false;
        }
        if e.cancelled {
            if self.held.take().is_some() {
                self.step_back(st);
            }
            return true;
        }
        if e.down() {
            let points: Vec<[f32; 2]> = self.handles().iter().map(|p| e.xf.to_stage(*p)).collect();
            let near = |i: &usize| distance(points[*i], e.at);
            self.selected = (0..points.len()).filter(|i| near(i) <= handles::CATCH).min_by(|a, b| near(a).total_cmp(&near(b)));
            if let (Work::Puppet { pins }, None) = (&self.work, self.selected) {
                let [x0, y0, x1, y1] = self.area;
                let on_layer = e.doc[0] >= x0 && e.doc[1] >= y0 && e.doc[0] < x1 && e.doc[1] < y1;
                // The position under the pointer already has a warp. The mesh is not available here, so the nearest pins give
                // the movement of this place.
                let shift = pins_shift(pins, e.doc);
                if on_layer && pins.len() < 500 {
                    self.remember();
                    let pin = Pin { from: [e.doc[0] - shift[0], e.doc[1] - shift[1]], to: e.doc, rotate: None };
                    if let Work::Puppet { pins } = &mut self.work {
                        pins.push(pin);
                        self.selected = Some(pins.len() - 1);
                    }
                    self.held = Some(self.work.clone());
                }
                return true;
            }
            if let (Work::Perspective { planes, layout }, None) = (&self.work, self.selected) {
                // A press in a plane selects it.
                self.selected = planes.iter().position(|p| inside(if *layout { &p.src } else { &p.dst }, e.doc)).map(|i| i * 4);
                return true;
            }
            if self.selected.is_some() {
                self.remember();
                self.held = Some(self.work.clone());
            }
            return true;
        }
        if let (Some(i), true) = (self.selected, self.held.is_some()) {
            if e.moved {
                self.move_handle(i, e.delta());
                self.refresh(st, if e.up() { Edit::End } else { Edit::Change });
            }
            if e.up() {
                // A press without a movement is not a step for the undo button, except when it made a pin.
                if self.undo.last() == Some(&self.work) {
                    self.undo.pop();
                }
                self.held = None;
            }
        }
        true
    }

    fn overlay(&self, _ui: &Ui, xf: &ViewXform, mut shape: Shape) -> Shape {
        let at = |p: [f32; 2]| xf.to_stage(p);
        match &self.work {
            Work::Puppet { pins } => {
                for (i, p) in pins.iter().enumerate() {
                    if let Some(r) = p.rotate {
                        let c = at(p.to);
                        let a = r.to_radians();
                        shape = handles::clear_line(shape, &handles::circle(c, 16.0, 32), true);
                        shape = handles::clear_line(shape, &[c, [c[0] + a.sin() * 16.0, c[1] - a.cos() * 16.0]], false);
                    }
                    shape = handles::knob(shape, at(p.to), self.selected == Some(i));
                }
            }
            Work::Perspective { planes, layout } => {
                for (n, p) in planes.iter().enumerate() {
                    let q = if *layout { &p.src } else { &p.dst };
                    let on = self.selected.map(|i| i / 4) == Some(n);
                    if self.mesh {
                        // Lines at the thirds show the direction of the plane.
                        let mix = |a: [f32; 2], b: [f32; 2], k: f32| [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k];
                        for k in [1.0 / 3.0, 2.0 / 3.0] {
                            for (a, b, c, d) in [(0, 1, 3, 2), (0, 3, 1, 2)] {
                                shape = shape.line(
                                    at(mix(q[a], q[b], k)),
                                    at(mix(q[c], q[d], k)),
                                    1.0,
                                    LineCap::Butt,
                                    alpha(rgb(255, 255, 255), if on { 0.6 } else { 0.35 }),
                                );
                            }
                        }
                    }
                    shape = handles::frame(shape, &q.map(at), true);
                }
                for (i, p) in self.handles().iter().enumerate() {
                    shape = handles::handle(shape, at(*p), self.selected == Some(i));
                }
            }
            Work::Grid { style: 0, size, points } => {
                let side = 3 * GRID_SIZE[*size] + 1;
                if points.len() != side * side {
                    return shape;
                }
                for line in 0..side {
                    // Only the lines through the corners are curves of the surface.
                    if line % 3 != 0 || (!self.mesh && line != 0 && line + 1 != side) {
                        continue;
                    }
                    for turned in [false, true] {
                        let p = |i: usize| points[if turned { i * side + line } else { line * side + i }];
                        let curve: Vec<[f32; 2]> = (0..side / 3)
                            .flat_map(|c| (0..=8).map(move |k| (c, k as f32 / 8.0)))
                            .map(|(c, t)| at(cubic([p(c * 3), p(c * 3 + 1), p(c * 3 + 2), p(c * 3 + 3)], t)))
                            .collect();
                        shape = handles::clear_line(shape, &curve, false);
                    }
                }
                for (i, p) in points.iter().enumerate() {
                    let (x, y) = (i % side, i / side);
                    let corner = x % 3 == 0 && y % 3 == 0;
                    // The curve handles are visible only near the selected corner, so that the picture stays visible.
                    let near = self.selected.is_some_and(|s| (s % side).abs_diff(x) <= 1 && (s / side).abs_diff(y) <= 1);
                    if corner {
                        shape = handles::handle(shape, at(*p), self.selected == Some(i));
                    } else if near {
                        shape = handles::knob(shape, at(*p), self.selected == Some(i));
                    }
                }
            }
            Work::Grid { .. } => {
                let [x0, y0, x1, y1] = self.area;
                shape = handles::dashes(shape, &[[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(at), true);
            }
        }
        shape
    }

    fn key(&mut self, st: &mut AppState, e: &KeyEvent) -> bool {
        match &e.key {
            Key::Command('z') if !self.undo.is_empty() => self.step_back(st),
            Key::Backspace if self.selected.is_some() && !matches!(self.work, Work::Grid { .. }) => self.remove(st),
            _ => return false,
        }
        true
    }
}

/// The movement of the nearest pins at a position, weighted by the distance.
fn pins_shift(pins: &[Pin], at: [f32; 2]) -> [f32; 2] {
    let mut sum = [0.0f32; 3];
    for p in pins {
        let w = 1.0 / distance(p.to, at).max(1.0).powi(2);
        sum = [sum[0] + (p.to[0] - p.from[0]) * w, sum[1] + (p.to[1] - p.from[1]) * w, sum[2] + w];
    }
    if sum[2] == 0.0 { [0.0; 2] } else { [sum[0] / sum[2], sum[1] / sum[2]] }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    vec![
        ("warp_grid", |st| {
            ws::flatten(st);
            open_cage(st);
            with(st, |d, st| {
                d.held = Some(d.work.clone());
                let side = 3 * GRID_SIZE[1] + 1;
                let [x0, y0, x1, y1] = d.area;
                d.move_handle(3 * side + 3, [(x1 - x0) * 0.08, (y1 - y0) * -0.1]);
                d.held = Some(d.work.clone());
                d.move_handle(6 * side + 6, [(x1 - x0) * -0.06, (y1 - y0) * 0.1]);
                d.held = None;
                d.selected = Some(3 * side + 3);
                d.refresh(st, Edit::End);
            });
        }),
        ("warp_style", |st| {
            ws::flatten(st);
            open_cage(st);
            with(st, |d, st| {
                d.v.bend = 30.0;
                d.edit(st, |w| {
                    if let Work::Grid { style, .. } = w {
                        *style = 8;
                    }
                });
            });
        }),
        ("warp_puppet", |st| {
            ws::flatten(st);
            open_puppet(st);
            with(st, |d, st| {
                let [x0, y0, x1, y1] = d.area;
                let at = |x: f32, y: f32| [x0 + (x1 - x0) * x, y0 + (y1 - y0) * y];
                let still = |p: [f32; 2]| Pin { from: p, to: p, rotate: None };
                let pins = vec![still(at(0.1, 0.9)), still(at(0.9, 0.9)), Pin { from: at(0.5, 0.5), to: at(0.55, 0.38), rotate: Some(20.0) }];
                d.edit(st, |w| *w = Work::Puppet { pins });
                d.selected = Some(2);
            });
        }),
        ("warp_perspective", |st| {
            ws::flatten(st);
            open_perspective(st);
            with(st, |d, st| {
                d.add_plane(st);
                let dy = (d.area[3] - d.area[1]) * 0.12;
                d.edit(st, |w| {
                    if let Work::Perspective { planes, layout } = w {
                        *layout = false;
                        planes[0].dst[0][1] += dy;
                        planes[0].dst[3][1] -= dy;
                        planes[1].dst[1][1] += dy;
                        planes[1].dst[2][1] -= dy;
                    }
                });
                d.selected = Some(0);
            });
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Phase;

    fn pixels(st: &AppState) -> Vec<u8> {
        st.session().doc.layers[0].pixels.data.clone()
    }

    fn drag(st: &mut AppState, from: [f32; 2], to: [f32; 2]) {
        let xf = st.xform();
        for (doc, phase, moved) in [(from, Phase::Down, false), (to, Phase::Move, from != to), (to, Phase::Up, from != to)] {
            let e = StageInput {
                doc,
                at: xf.to_stage(doc),
                last: from,
                start: from,
                start_at: xf.to_stage(from),
                phase,
                moved,
                cancelled: false,
                pen: Default::default(),
                time: rune::time::Instant::now(),
                xf,
            };
            with(st, |d, st| assert!(d.stage_input(st, &e)));
        }
    }

    /// Opens a workspace, runs a change, and checks confirm, undo and cancel.
    fn check(open: fn(&mut AppState), change: impl Fn(&mut AppState)) {
        let mut st = ws::picture();
        let (before, steps) = (pixels(&st), st.session().past.len());
        open(&mut st);
        assert!(st.dialog.is_some());
        change(&mut st);
        assert_ne!(pixels(&st), before, "the preview is visible");
        assert!(st.confirm_dialog());
        assert_ne!(pixels(&st), before);
        assert_eq!(st.session().past.len(), steps + 1);
        st.cmd("edit.undo");
        assert_eq!(pixels(&st), before);
        open(&mut st);
        change(&mut st);
        assert!(st.cancel_dialog());
        assert_eq!(pixels(&st), before);
        // Without a change there is no undo step.
        let steps = st.session().past.len();
        open(&mut st);
        assert!(st.confirm_dialog());
        assert_eq!((st.session().past.len(), pixels(&st) == before), (steps, true));
    }

    #[test]
    fn puppet_pins_bend_the_picture() {
        check(open_puppet, |st| {
            drag(st, [100.0, 500.0], [100.0, 500.0]);
            drag(st, [800.0, 500.0], [800.0, 500.0]);
            drag(st, [450.0, 300.0], [480.0, 240.0]);
            with(st, |d, _| assert!(matches!(&d.work, Work::Puppet { pins } if pins.len() == 3 && pins[2].to != pins[2].from)));
        });
    }

    #[test]
    fn a_corner_of_the_plane_moves_the_picture() {
        check(open_perspective, |st| drag(st, [0.0, 0.0], [80.0, 60.0]));
    }

    #[test]
    fn a_point_of_the_grid_and_a_style_change_the_picture() {
        check(open_cage, |st| drag(st, [320.0, 200.0], [360.0, 170.0]));
        check(open_cage, |st| {
            with(st, |d, st| {
                d.edit(st, |w| {
                    if let Work::Grid { style, .. } = w {
                        *style = 8;
                    }
                });
            });
        });
    }

    #[test]
    fn pins_can_go_away_and_come_back() {
        let mut st = ws::picture();
        open_puppet(&mut st);
        drag(&mut st, [200.0, 200.0], [200.0, 200.0]);
        with(&mut st, |d, st| {
            assert!(d.key(st, &KeyEvent { key: Key::Backspace, mods: Default::default() }));
            assert!(d.handles().is_empty());
            d.step_back(st);
            assert_eq!(d.handles(), vec![[200.0, 200.0]]);
            d.reset(st);
            assert!(d.handles().is_empty());
        });
    }

    #[test]
    fn a_second_plane_shares_an_edge_with_the_first() {
        let mut st = ws::picture();
        open_perspective(&mut st);
        with(&mut st, |d, st| {
            d.add_plane(st);
            d.edit(st, |w| {
                if let Work::Perspective { layout, .. } = w {
                    *layout = false;
                }
            });
        });
        drag(&mut st, [480.0, 0.0], [480.0, 40.0]);
        with(&mut st, |d, _| {
            let Work::Perspective { planes, .. } = &d.work else { return };
            assert_eq!((planes[0].dst[1], planes[1].dst[0]), ([480.0, 40.0], [480.0, 40.0]));
        });
    }

    #[test]
    fn small_and_unusual_documents_are_safe() {
        for open in [open_puppet, open_perspective, open_cage] {
            let mut st = AppState::new(true);
            st.add_doc(rattlecraft_engine::session::StudioSession::new_blank("One", 1, 1, rattlecraft_engine::color::Rgba8::white()));
            open(&mut st);
            drag(&mut st, [0.5, 0.5], [0.8, 0.6]);
            st.cancel_dialog();
            st.session_mut().doc.layers.clear();
            open(&mut st);
            assert!(st.dialog.is_none());
        }
    }

    #[test]
    fn a_cubic_curve_goes_through_its_ends() {
        let p = [[0.0, 0.0], [1.0, 2.0], [3.0, 2.0], [4.0, 0.0]];
        assert_eq!((cubic(p, 0.0), cubic(p, 1.0)), (p[0], p[3]));
        assert!(inside(&[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]], [2.0, 2.0]));
        assert_eq!(grid([0.0, 0.0, 9.0, 9.0], 1).len(), 16);
    }
}
