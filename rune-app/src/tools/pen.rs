//! Paths: pen, freeform pen, path selection and direct selection.

use rattlecraft_engine::pro_tools::{BezierNode, VectorPath};
use rune::{El, Mods, Shape};
use serde_json::json;

use super::{StageInput, Tool, command, handles};
use crate::app::AppState;
use crate::geometry::{ViewXform, distance, distance_to_segment};
use crate::ui::{Bar, Button, Look, Num, Ui};

/// The part of a path that a drag changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// Both handles of a new point.
    NewHandles(usize),
    Point(usize),
    In(usize),
    Out(usize),
    Path,
}

pub struct State {
    /// The next press adds a point to the active path.
    drawing: bool,
    selected: Option<usize>,
    /// The path before the drag. The new shape is always calculated from it.
    drag: Option<(Part, VectorPath)>,
    free: Vec<[f32; 2]>,
    /// Press a line to add a point, press a point to remove it.
    auto: bool,
    stroke: f32,
}

impl Default for State {
    fn default() -> Self {
        Self { drawing: false, selected: None, drag: None, free: Vec::new(), auto: true, stroke: 4.0 }
    }
}

fn point(n: &BezierNode) -> [f32; 2] {
    [n.x, n.y]
}

fn out_handle(n: &BezierNode) -> [f32; 2] {
    [n.x + n.out_dx, n.y + n.out_dy]
}

fn in_handle(n: &BezierNode) -> [f32; 2] {
    [n.x + n.in_dx, n.y + n.in_dy]
}

fn active(st: &AppState) -> Option<&VectorPath> {
    let s = st.session();
    s.paths.get(s.active_path_idx)
}

fn active_mut(st: &mut AppState) -> Option<&mut VectorPath> {
    let s = st.session_mut();
    s.paths.get_mut(s.active_path_idx)
}

/// The point of the path under the pointer.
fn point_at(p: &VectorPath, e: &StageInput) -> Option<usize> {
    let on_stage: Vec<_> = p.nodes.iter().map(|n| e.xf.to_stage(point(n))).collect();
    handles::caught(&on_stage, e.at)
}

fn segments(p: &VectorPath) -> usize {
    if p.closed { p.nodes.len() } else { p.nodes.len().saturating_sub(1) }
}

/// A position on the curve from point `i` to the next point.
fn curve(p: &VectorPath, i: usize, t: f32) -> [f32; 2] {
    let (a, b) = (&p.nodes[i], &p.nodes[(i + 1) % p.nodes.len()]);
    let (p0, p1, p2, p3) = (point(a), out_handle(a), in_handle(b), point(b));
    let u = 1.0 - t;
    let k = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    [0, 1].map(|c| k[0] * p0[c] + k[1] * p1[c] + k[2] * p2[c] + k[3] * p3[c])
}

/// The line of the path under a stage position: the number of the segment and the position on it.
fn segment_at(p: &VectorPath, xf: &ViewXform, at: [f32; 2]) -> Option<(usize, f32)> {
    const STEPS: usize = 24;
    let mut best: Option<(usize, f32, f32)> = None;
    for i in 0..segments(p) {
        let mut last = xf.to_stage(curve(p, i, 0.0));
        for s in 1..=STEPS {
            let next = xf.to_stage(curve(p, i, s as f32 / STEPS as f32));
            let d = distance_to_segment(at, last, next);
            if d < 7.0 && best.is_none_or(|b| d < b.2) {
                let len = distance(last, next).max(1e-3);
                let k = (((at[0] - last[0]) * (next[0] - last[0]) + (at[1] - last[1]) * (next[1] - last[1])) / (len * len)).clamp(0.0, 1.0);
                best = Some((i, (s as f32 - 1.0 + k) / STEPS as f32, d));
            }
            last = next;
        }
    }
    best.map(|(i, t, _)| (i, t))
}

/// Adds a point to a curve. The shape stays the same (de Casteljau).
pub fn split(p: &mut VectorPath, i: usize, t: f32) -> usize {
    let j = (i + 1) % p.nodes.len();
    let mix = |a: [f32; 2], b: [f32; 2]| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    let (p0, p1, p2, p3) = (point(&p.nodes[i]), out_handle(&p.nodes[i]), in_handle(&p.nodes[j]), point(&p.nodes[j]));
    let (a, b, c) = (mix(p0, p1), mix(p1, p2), mix(p2, p3));
    let (d, e) = (mix(a, b), mix(b, c));
    let m = mix(d, e);
    (p.nodes[i].out_dx, p.nodes[i].out_dy) = (a[0] - p0[0], a[1] - p0[1]);
    (p.nodes[j].in_dx, p.nodes[j].in_dy) = (c[0] - p3[0], c[1] - p3[1]);
    let node = BezierNode { x: m[0], y: m[1], in_dx: d[0] - m[0], in_dy: d[1] - m[1], out_dx: e[0] - m[0], out_dy: e[1] - m[1] };
    p.nodes.insert(i + 1, node);
    i + 1
}

/// Removes points that are close to the line between their neighbors (Douglas-Peucker).
fn simplify(points: &[[f32; 2]], tolerance: f32) -> Vec<[f32; 2]> {
    let n = points.len();
    if n < 3 {
        return points.to_vec();
    }
    let (mut at, mut far) = (0, 0.0);
    for (i, p) in points.iter().enumerate().take(n - 1).skip(1) {
        let d = distance_to_segment(*p, points[0], points[n - 1]);
        if d > far {
            (at, far) = (i, d);
        }
    }
    if far <= tolerance {
        return vec![points[0], points[n - 1]];
    }
    let mut out = simplify(&points[..=at], tolerance);
    out.pop();
    out.extend(simplify(&points[at..], tolerance));
    out
}

/// A smooth path through the points: Catmull-Rom tangents, one third as the handle length.
fn smooth_path(points: &[[f32; 2]], closed: bool) -> Vec<BezierNode> {
    let n = points.len();
    (0..n)
        .map(|i| {
            let prev = if i > 0 { points[i - 1] } else if closed { points[n - 1] } else { points[i] };
            let next = if i + 1 < n { points[i + 1] } else if closed { points[0] } else { points[i] };
            let (a, b) = (distance(prev, points[i]), distance(points[i], next));
            let dir = [next[0] - prev[0], next[1] - prev[1]];
            let len = dir[0].hypot(dir[1]).max(1e-3);
            let k = |d: f32| [dir[0] / len * d / 3.0, dir[1] / len * d / 3.0];
            let (i_h, o_h) = (k(a), k(b));
            BezierNode { x: points[i][0], y: points[i][1], in_dx: -i_h[0], in_dy: -i_h[1], out_dx: o_h[0], out_dy: o_h[1] }
        })
        .collect()
}

fn new_path(st: &mut AppState, nodes: Vec<BezierNode>, closed: bool) {
    let s = st.session_mut();
    let name = format!("Path {}", s.paths.len() + 1);
    s.paths.push(VectorPath { name, nodes, closed });
    s.active_path_idx = s.paths.len() - 1;
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    if e.cancelled {
        if st.tools.pen.drag.take().is_some() {
            st.session_mut().cancel_step();
            st.touch();
        }
        st.tools.pen.free.clear();
        return;
    }
    if tool == Tool::FreePen {
        return free(st, e);
    }
    if e.down() {
        // Cmd or Ctrl changes to direct selection for this drag. The direct selection changes to path selection.
        let tool = match tool {
            Tool::DirectSelect if command(st.tools.keys.press) => Tool::PathSelect,
            _ if command(st.tools.keys.press) => Tool::DirectSelect,
            t => t,
        };
        match tool {
            Tool::Pen => pen_down(st, e),
            Tool::PathSelect => {
                let s = st.session();
                let hit = s.paths.iter().enumerate().rev().find(|(_, p)| segment_at(p, &e.xf, e.at).is_some() || point_at(p, e).is_some());
                if let Some((i, p)) = hit.map(|(i, p)| (i, p.clone())) {
                    st.session_mut().active_path_idx = i;
                    st.tools.pen.drag = Some((Part::Path, p));
                }
            }
            _ => direct_down(st, e),
        }
        return;
    }
    let Some((part, from)) = st.tools.pen.drag.clone() else { return };
    if e.moved {
        let step = !matches!(part, Part::NewHandles(_)) && st.tools.pen.drag.is_some();
        // The first move of an existing part makes the undo step. A new point has its own step already.
        if step && active(st).is_some_and(|p| *p == from) {
            st.session_mut().push_history(if part == Part::Path { "Move Path" } else { "Edit Path" });
        }
        let mut p = from.clone();
        let mut k = st.tools.keys.now;
        if matches!(part, Part::NewHandles(_)) {
            // Alt at the start had another function: it made a corner from the point.
            k.alt = st.tools.keys.later().alt;
        }
        change(&mut p, part, e, k);
        if let Some(a) = active_mut(st) {
            *a = p;
        }
        st.session_mut().dirty = true;
        st.touch();
    }
    if e.up() {
        st.tools.pen.drag = None;
    }
}

/// Shift gives steps of 45 degrees. Alt changes only one of the two handles of a point.
fn change(p: &mut VectorPath, part: Part, e: &StageInput, k: Mods) {
    let snap = |d: [f32; 2]| if k.shift { handles::snap_angle([0.0, 0.0], d, 45.0) } else { d };
    let d = snap(e.delta());
    match part {
        Part::NewHandles(i) => {
            let n = &mut p.nodes[i];
            let h = snap([e.doc[0] - n.x, e.doc[1] - n.y]);
            (n.out_dx, n.out_dy) = (h[0], h[1]);
            if !k.alt {
                (n.in_dx, n.in_dy) = (-h[0], -h[1]);
            }
        }
        Part::Point(i) => {
            p.nodes[i].x += d[0];
            p.nodes[i].y += d[1];
        }
        Part::In(i) | Part::Out(i) => {
            let n = &mut p.nodes[i];
            // The opposite handle keeps its length and stays on the same line, if it was on it before.
            let cross = n.in_dx * n.out_dy - n.in_dy * n.out_dx;
            let smooth = !k.alt && cross.abs() < 0.05 * (n.in_dx.hypot(n.in_dy) * n.out_dx.hypot(n.out_dy)).max(1.0);
            let h = snap([e.doc[0] - n.x, e.doc[1] - n.y]);
            let len = h[0].hypot(h[1]).max(1e-3);
            let outward = matches!(part, Part::Out(_));
            let other = if outward { n.in_dx.hypot(n.in_dy) } else { n.out_dx.hypot(n.out_dy) };
            let o = [-h[0] / len * other, -h[1] / len * other];
            if outward {
                (n.out_dx, n.out_dy) = (h[0], h[1]);
                if smooth {
                    (n.in_dx, n.in_dy) = (o[0], o[1]);
                }
            } else {
                (n.in_dx, n.in_dy) = (h[0], h[1]);
                if smooth {
                    (n.out_dx, n.out_dy) = (o[0], o[1]);
                }
            }
        }
        Part::Path => {
            for n in &mut p.nodes {
                n.x += d[0];
                n.y += d[1];
            }
        }
    }
}

fn pen_down(st: &mut AppState, e: &StageInput) {
    let path = active(st).cloned();
    let keys = st.tools.keys;
    if st.tools.pen.drawing && keys.double() {
        // The first press of a double press added the last point.
        st.tools.pen.drawing = false;
        st.tools.pen.selected = None;
        st.touch();
        return;
    }
    // Alt and a press on a point makes a corner. A drag from there makes a curve.
    if keys.press.alt
        && let Some(i) = path.as_ref().and_then(|p| point_at(p, e))
    {
        st.edit_once("Convert Point", |s| {
            let a = s.active_path_idx;
            let n = &mut s.paths[a].nodes[i];
            *n = BezierNode::corner(n.x, n.y);
        });
        st.tools.pen.selected = Some(i);
        st.tools.pen.drag = active(st).map(|p| (Part::NewHandles(i), p.clone()));
        return;
    }
    if st.tools.pen.drawing
        && let Some(p) = &path
    {
        if p.nodes.len() > 1 && point_at(p, e) == Some(0) {
            st.edit_once("Close Path", |s| {
                let i = s.active_path_idx;
                s.paths[i].closed = true;
            });
            st.tools.pen.drawing = false;
            st.tools.pen.selected = None;
            return;
        }
        // With Shift, the line from the last point has steps of 45 degrees.
        let last = p.nodes.last().filter(|_| keys.press.shift);
        let at = last.map_or(e.doc, |n| handles::snap_angle(point(n), e.doc, 45.0));
        st.edit_once("Add Point", |s| {
            let i = s.active_path_idx;
            s.paths[i].nodes.push(BezierNode::corner(at[0], at[1]));
        });
        let last = p.nodes.len();
        st.tools.pen.selected = Some(last);
        st.tools.pen.drag = active(st).map(|p| (Part::NewHandles(last), p.clone()));
        return;
    }
    if st.tools.pen.auto
        && let Some(p) = &path
    {
        if let Some(i) = point_at(p, e) {
            st.edit_once("Remove Point", |s| {
                let a = s.active_path_idx;
                s.paths[a].nodes.remove(i);
                if s.paths[a].nodes.len() < 3 {
                    s.paths[a].closed = false;
                }
            });
            st.tools.pen.selected = None;
            return;
        }
        if let Some((i, t)) = segment_at(p, &e.xf, e.at) {
            st.edit_once("Add Point", |s| {
                let a = s.active_path_idx;
                split(&mut s.paths[a], i, t);
            });
            st.tools.pen.selected = Some(i + 1);
            st.tools.pen.drag = active(st).map(|p| (Part::Point(i + 1), p.clone()));
            return;
        }
    }
    st.session_mut().push_history("New Path");
    new_path(st, vec![BezierNode::corner(e.doc[0], e.doc[1])], false);
    st.tools.pen.drawing = true;
    st.tools.pen.selected = Some(0);
    st.tools.pen.drag = active(st).map(|p| (Part::NewHandles(0), p.clone()));
    st.touch();
}

fn direct_down(st: &mut AppState, e: &StageInput) {
    let near = |p: [f32; 2]| distance(e.xf.to_stage(p), e.at) <= handles::CATCH;
    if let (Some(i), Some(p)) = (st.tools.pen.selected, active(st))
        && let Some(n) = p.nodes.get(i)
    {
        let part = if (n.out_dx, n.out_dy) != (0.0, 0.0) && near(out_handle(n)) {
            Some(Part::Out(i))
        } else if (n.in_dx, n.in_dy) != (0.0, 0.0) && near(in_handle(n)) {
            Some(Part::In(i))
        } else {
            None
        };
        if let Some(part) = part {
            st.tools.pen.drag = Some((part, p.clone()));
            return;
        }
    }
    let s = st.session();
    let hit = s.paths.iter().enumerate().rev().find_map(|(k, p)| point_at(p, e).map(|i| (k, i, p.clone())));
    st.tools.pen.selected = hit.as_ref().map(|h| h.1);
    if let Some((k, i, p)) = hit {
        st.session_mut().active_path_idx = k;
        st.tools.pen.drag = Some((Part::Point(i), p));
    }
}

fn free(st: &mut AppState, e: &StageInput) {
    if e.down() {
        st.tools.pen.free.clear();
    }
    if st.tools.pen.free.last().is_none_or(|p| distance(*p, e.doc) * e.xf.zoom >= 2.0) {
        st.tools.pen.free.push(e.doc);
    }
    if e.up() {
        let points = std::mem::take(&mut st.tools.pen.free);
        if points.len() < 3 {
            return;
        }
        let closed = distance(points[0], points[points.len() - 1]) * e.xf.zoom < 12.0;
        let mut line = simplify(&points, 1.5 / e.xf.zoom);
        if closed {
            line.pop();
        }
        st.session_mut().push_history("Freeform Path");
        new_path(st, smooth_path(&line, closed), closed);
        st.touch();
    }
}

/// The active path can be stroked or filled only on a layer with pixels.
fn on_pixels(st: &mut AppState, f: impl FnOnce(&mut AppState)) {
    match super::paint::blocked(st.active_layer()) {
        Some(why) => st.error(why),
        None => f(st),
    }
}

pub fn options(ui: &Ui, tool: Tool, mut bar: Bar) -> El {
    let o = &ui.s.tools.pen;
    let nodes = active(ui.s).map_or(0, |p| p.nodes.len());
    if tool == Tool::Pen {
        bar = bar.check("pen-auto", "Add and remove points", o.auto, |st, on| st.tools.pen.auto = on).sep();
    }
    bar.button("path-select", "Make selection", Button::Secondary, Look::enabled(nodes > 2), |st| {
        st.run_now("paths.makeSelection", json!({}));
    })
    .button("path-mask", "Vector mask", Button::Secondary, Look::enabled(nodes > 2), |st| {
        st.cmd("layer.vectorMask.fromPath");
    })
    .button("path-fill", "Fill", Button::Secondary, Look::enabled(nodes > 2), |st| {
        on_pixels(st, |st| {
            st.session_mut().fill_active_path();
            st.touch();
        })
    })
    .button("path-stroke", "Stroke", Button::Secondary, Look::enabled(nodes > 1), |st| {
        on_pixels(st, |st| {
            let r = (st.tools.pen.stroke * 0.5).round().max(1.0) as u32;
            st.session_mut().stroke_active_path(r);
            st.touch();
        })
    })
    .num("path-width", "Width", Num::new(o.stroke, 1.0, 200.0, "px"), "200 px", |st, v, _| st.tools.pen.stroke = v)
    .finish()
}

pub fn overlay(ui: &Ui, tool: Tool, xf: &ViewXform, mut shape: Shape) -> Shape {
    let o = &ui.s.tools.pen;
    if !o.free.is_empty() {
        let line: Vec<_> = o.free.iter().map(|p| xf.to_stage(*p)).collect();
        return handles::frame(shape, &line, false);
    }
    let s = ui.s.session();
    for (k, p) in s.paths.iter().enumerate() {
        let on = k == s.active_path_idx;
        if !on && tool == Tool::Pen {
            continue;
        }
        shape = path_lines(shape, p, xf);
        if !on {
            continue;
        }
        if let Some(n) = o.selected.and_then(|i| p.nodes.get(i)) {
            for h in [in_handle(n), out_handle(n)] {
                if h != point(n) {
                    let (a, b) = (xf.to_stage(point(n)), xf.to_stage(h));
                    shape = handles::frame(shape, &[a, b], false);
                    shape = handles::knob(shape, b, false);
                }
            }
        }
        for (i, n) in p.nodes.iter().enumerate() {
            shape = handles::handle(shape, xf.to_stage(point(n)), o.selected == Some(i));
        }
        // The line to the pointer shows what the next press makes.
        if tool == Tool::Pen
            && o.drawing
            && o.drag.is_none()
            && let (Some(n), Some(h)) = (p.nodes.last(), ui.s.hover)
        {
            let preview = VectorPath {
                name: String::new(),
                nodes: vec![*n, { let d = xf.to_doc(h); BezierNode::corner(d[0], d[1]) }],
                closed: false,
            };
            shape = path_lines(shape, &preview, xf);
        }
    }
    shape
}

pub fn path_lines(shape: Shape, p: &VectorPath, xf: &ViewXform) -> Shape {
    if p.nodes.len() < 2 {
        return shape;
    }
    let mut line = vec![xf.to_stage(point(&p.nodes[0]))];
    for i in 0..segments(p) {
        let straight = {
            let (a, b) = (&p.nodes[i], &p.nodes[(i + 1) % p.nodes.len()]);
            (a.out_dx, a.out_dy, b.in_dx, b.in_dy) == (0.0, 0.0, 0.0, 0.0)
        };
        let steps = if straight { 1 } else { 20 };
        line.extend((1..=steps).map(|s| xf.to_stage(curve(p, i, s as f32 / steps as f32))));
    }
    handles::frame(shape, &line, false)
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    let o = &mut st.tools.pen;
    o.free.clear();
    o.drag = None;
    let some = o.drawing || o.selected.is_some();
    (o.drawing, o.selected) = (false, None);
    some
}

/// Ends the path without closing it.
pub fn confirm(st: &mut AppState, _tool: Tool) -> bool {
    std::mem::take(&mut st.tools.pen.drawing)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path() -> VectorPath {
        VectorPath {
            name: "p".into(),
            nodes: vec![BezierNode::smooth(0.0, 0.0, 30.0, 0.0), BezierNode::smooth(100.0, 100.0, 0.0, 40.0), BezierNode::corner(0.0, 100.0)],
            closed: true,
        }
    }

    #[test]
    fn a_new_point_does_not_change_the_shape() {
        let before = path();
        let mut after = before.clone();
        assert_eq!(split(&mut after, 0, 0.3), 1);
        for s in 0..=10 {
            let t = s as f32 / 10.0;
            let want = curve(&before, 0, t);
            let got = if t <= 0.3 { curve(&after, 0, t / 0.3) } else { curve(&after, 1, (t - 0.3) / 0.7) };
            assert!(distance(want, got) < 1e-2, "{want:?} {got:?}");
        }
    }

    #[test]
    fn a_line_from_the_hand_becomes_few_points() {
        let points: Vec<[f32; 2]> = (0..200).map(|i| [i as f32, (i as f32 * 0.05).sin() * 40.0]).collect();
        let line = simplify(&points, 1.5);
        assert!((4..30).contains(&line.len()), "{}", line.len());
        assert_eq!((line[0], line[line.len() - 1]), (points[0], points[199]));
        let nodes = smooth_path(&line, false);
        assert_eq!(nodes.len(), line.len());
        assert_eq!((nodes[0].in_dx, nodes[0].in_dy), (0.0, 0.0));
    }
}
