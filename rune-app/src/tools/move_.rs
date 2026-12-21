//! Moves layers. The edges and the center of the layer stick to guides, to the canvas and to other layers.

use std::time::Duration;

use rune::time::Instant;

use rattlecraft_engine::doc::Layer;
use rune::{El, Shape};
use serde_json::json;

use super::{StageInput, Tool, handles};
use crate::app::AppState;
use crate::commands;
use crate::geometry::{Rect, ViewXform};
use crate::layers;
use crate::panels::layers::{Pick, choose, choose_list, moving, selection};
use crate::ui::{Bar, Look, Ui, icons};

/// Distance on the stage at which an edge sticks.
pub const SNAP: f32 = 6.0;
/// The size of all layers is needed at the start of a drag. More layers than this would make the start slow.
const MAX_SNAP_LAYERS: usize = 40;

pub struct State {
    pub auto_select: bool,
    pub show_frame: bool,
    drag: Option<Move>,
    /// Lines that the layer sticks to now, in document positions.
    lines: Vec<[[f32; 2]; 2]>,
    last_nudge: Option<Instant>,
    artboard: Option<Rect>,
}

impl Default for State {
    fn default() -> Self {
        Self { auto_select: true, show_frame: true, drag: None, lines: Vec::new(), last_nudge: None, artboard: None }
    }
}

struct Move {
    /// Layer id and position at the start.
    parts: Vec<(u32, [i32; 2])>,
    bounds: Option<Rect>,
    /// Positions of vertical and horizontal lines that attract an edge.
    targets: [Vec<f32>; 2],
    changed: bool,
    /// Alt at the start: a copy moves, and the layer stays.
    copy: bool,
}

/// The lines that attract edges: canvas, guides, and the edges and centers of other visible layers.
pub fn snap_targets(st: &AppState, without: &[u32]) -> [Vec<f32>; 2] {
    let doc = &st.session().doc;
    let (w, h) = (doc.w as f32, doc.h as f32);
    let mut t = [vec![0.0, w * 0.5, w], vec![0.0, h * 0.5, h]];
    if !st.view.snap {
        return [Vec::new(), Vec::new()];
    }
    if st.view.guides {
        for g in &doc.guides {
            t[g.horizontal as usize].push(g.pos_px as f32);
        }
    }
    for l in doc.layers.iter().filter(|l| l.flags.visible && !without.contains(&l.id)).take(MAX_SNAP_LAYERS) {
        if let Some(r) = layers::bounds(doc, l.id) {
            t[0].extend([r.x, r.x + r.w * 0.5, r.right()]);
            t[1].extend([r.y, r.y + r.h * 0.5, r.bottom()]);
        }
    }
    t
}

/// The correction that puts one of the positions on the nearest target, and this target.
pub fn stick(positions: [f32; 3], targets: &[f32], reach: f32) -> Option<(f32, f32)> {
    positions
        .iter()
        .flat_map(|p| targets.iter().map(move |t| (t - p, *t)))
        .filter(|(d, _)| d.abs() <= reach)
        .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
}

/// True if the person locked the position of a layer.
fn fixed(l: &Layer) -> bool {
    l.flags.locked_all || l.flags.locked_position
}

fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}

/// Copies the chosen layers. The copies get the drag, and the copy is the undo step of the drag.
fn copy(st: &mut AppState, m: &mut Move) -> bool {
    let old: Vec<u32> = st.session().doc.layers.iter().map(|l| l.id).collect();
    let ids = selection(st);
    if !st.run("layer.duplicateLayer", json!({"layers": ids})) {
        return false;
    }
    let new: Vec<&Layer> = st.session().doc.layers.iter().filter(|l| !old.contains(&l.id)).collect();
    m.parts = new.iter().map(|l| (l.id, layers::position(l))).collect();
    let outer = new.iter().filter(|l| new.iter().all(|p| p.id != l.parent_id)).map(|l| l.id).collect();
    choose_list(st, outer);
    true
}

fn begin(st: &mut AppState, e: &StageInput) {
    let mods = st.tools.mods;
    let command = mods.cmd || mods.ctrl;
    if (st.tools.move_.auto_select || command)
        && let Some(i) = layers::at(&st.session().doc, e.pixel())
        // A press on one of the chosen layers keeps the others.
        && !selection(st).contains(&st.session().doc.layers[i].id)
    {
        let id = st.session().doc.layers[i].id;
        choose(st, id, if command && mods.shift { Pick::Toggle } else { Pick::One });
    }
    let Some(l) = st.active_layer() else { return };
    if fixed(l) {
        st.error("The position of the layer is locked.");
        st.tools.gesture = None;
        return;
    }
    let doc = &st.session().doc;
    // The chosen layers and the layers with a link to them move together.
    let ids = moving(st);
    let parts = doc.layers.iter().filter(|l| ids.contains(&l.id) && !fixed(l)).map(|l| (l.id, layers::position(l))).collect();
    let bounds = ids.iter().filter_map(|id| layers::bounds(doc, *id)).reduce(union);
    let targets = snap_targets(st, &ids);
    st.tools.move_.drag = Some(Move { parts, bounds, targets, changed: false, copy: mods.alt });
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    if tool == Tool::Artboard {
        return artboard(st, e);
    }
    if e.down() {
        begin(st, e);
    }
    let Some(mut m) = st.tools.move_.drag.take() else { return };
    st.tools.move_.lines.clear();
    if e.cancelled {
        if m.changed {
            st.session_mut().undo();
            st.touch();
        }
        return;
    }
    if e.moved {
        let d = e.delta();
        let mut d = [d[0].round(), d[1].round()];
        // Shift keeps the direction with the larger distance.
        let still = st.tools.mods.shift.then(|| if d[0].abs() >= d[1].abs() { 1 } else { 0 });
        if let Some(axis) = still {
            d[axis] = 0.0;
        }
        if let Some(b) = m.bounds {
            let reach = SNAP / e.xf.zoom;
            let r = Rect::new(b.x + d[0], b.y + d[1], b.w, b.h);
            let x = stick([r.x, r.x + r.w * 0.5, r.right()], &m.targets[0], reach).filter(|_| still != Some(0));
            let y = stick([r.y, r.y + r.h * 0.5, r.bottom()], &m.targets[1], reach).filter(|_| still != Some(1));
            d = [d[0] + x.map_or(0.0, |s| s.0.round()), d[1] + y.map_or(0.0, |s| s.0.round())];
            let size = st.doc_size().map(|v| v as f32);
            st.tools.move_.lines.extend(x.map(|(_, at)| [[at, 0.0], [at, size[1]]]));
            st.tools.move_.lines.extend(y.map(|(_, at)| [[0.0, at], [size[0], at]]));
        }
        if !m.changed {
            m.changed = true;
            if m.copy {
                if !copy(st, &mut m) {
                    return;
                }
            } else {
                st.session_mut().push_history("Move");
            }
        }
        let doc = &mut st.session_mut().doc;
        for (id, from) in &m.parts {
            if let Some(i) = doc.find_layer_index(*id) {
                layers::set_position(&mut doc.layers[i], [from[0] + d[0] as i32, from[1] + d[1] as i32]);
            }
        }
        st.session_mut().dirty = true;
        st.touch();
    }
    if e.up() {
        st.tools.move_.lines.clear();
    } else {
        st.tools.move_.drag = Some(m);
    }
}

fn artboard(st: &mut AppState, e: &StageInput) {
    let r = Rect::from_points(e.start.map(f32::round), e.doc.map(f32::round));
    st.tools.move_.artboard = (!e.up()).then_some(r);
    if e.up() && !e.cancelled && e.moved && r.w >= 1.0 && r.h >= 1.0 {
        st.run(commands::ARTBOARD_NEW, json!({"x": r.x as i32, "y": r.y as i32, "width": r.w as u32, "height": r.h as u32}));
    }
}

impl AppState {
    /// The arrow keys. Steps that follow in a short time make one undo step.
    pub fn nudge(&mut self, dx: i32, dy: i32) -> bool {
        let Some(l) = self.active_layer() else { return false };
        if fixed(l) {
            return false;
        }
        let ids = moving(self);
        let again = self.tools.move_.last_nudge.is_some_and(|t| t.elapsed() < Duration::from_millis(900));
        self.tools.move_.last_nudge = Some(Instant::now());
        if !again {
            self.session_mut().push_history("Nudge");
        }
        for l in self.session_mut().doc.layers.iter_mut().filter(|l| ids.contains(&l.id) && !fixed(l)) {
            let p = layers::position(l);
            layers::set_position(l, [p[0] + dx, p[1] + dy]);
        }
        self.session_mut().dirty = true;
        self.touch();
        true
    }
}

pub fn options(ui: &Ui, tool: Tool, bar: Bar) -> El {
    if tool == Tool::Artboard {
        return bar.note("Drag to make an artboard.").finish();
    }
    let o = &ui.s.tools.move_;
    let mut bar = bar
        .check("mv-auto", "Auto-select", o.auto_select, |st, on| st.tools.move_.auto_select = on)
        .check("mv-frame", "Show frame", o.show_frame, |st, on| st.tools.move_.show_frame = on)
        .toggle("mv-snap", &icons::MAGNET, "Snap to guides and layers", ui.s.view.snap, |st, on| st.view.snap = on)
        .sep();
    for (key, ic, name, id) in commands::ALIGN {
        let look = Look::enabled(commands::exists(id));
        bar = bar.icon_button(key, ic, name, look, move |st| {
            let ids = selection(st);
            st.run(id, json!({"ids": ids}));
        });
    }
    bar.finish()
}

pub fn overlay(ui: &Ui, tool: Tool, xf: &ViewXform, mut shape: Shape) -> Shape {
    let o = &ui.s.tools.move_;
    if let Some(r) = o.artboard {
        return handles::frame(shape, &xf.quad(r), true);
    }
    if tool == Tool::Move
        && o.show_frame
        && let Some(r) = selection(ui.s).into_iter().filter_map(|id| ui.s.layer_bounds(id)).reduce(union)
    {
        shape = handles::frame(shape, &xf.quad(r), true);
    }
    for l in &o.lines {
        shape = handles::line(shape, xf.to_stage(l[0]), xf.to_stage(l[1]), handles::GUIDE);
    }
    shape
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    st.tools.move_.lines.clear();
    st.tools.move_.artboard = None;
    if st.tools.move_.drag.take().is_some_and(|m| m.changed) {
        st.session_mut().undo();
        st.touch();
        return true;
    }
    false
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_edge_sticks() {
        assert_eq!(stick([10.0, 60.0, 110.0], &[0.0, 58.0, 200.0], 6.0), Some((-2.0, 58.0)));
        assert_eq!(stick([10.0, 60.0, 110.0], &[0.0, 200.0], 6.0), None);
    }

    /// Drags on the stage of the complete window. The positions are document pixels.
    fn drag(rt: &mut rune::Runtime<AppState>, from: [f32; 2], to: [f32; 2], mods: rune::Mods) {
        let (r, xf) = (crate::shell::stage_rect(&rt.state), rt.state.xform());
        let [a, b] = [from, to].map(|p| xf.to_stage(p)).map(|p| (r.x + p[0], r.y + p[1]));
        rt.set_mods(mods);
        rt.pointer_down(a.0, a.1);
        rt.pointer_move((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
        rt.pointer_move(b.0, b.1);
        rt.pointer_up(b.0, b.1);
        rt.set_mods(rune::Mods::default());
        rt.frame(0.0);
    }

    #[test]
    fn modifier_keys_copy_keep_the_axis_and_select_the_layer() {
        let mut s = AppState::new(true);
        s.view.snap = false;
        s.tools.move_.auto_select = false;
        s.select_layer(3);
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1440.0, 900.0), rune::Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);
        let none = rune::Mods::default();
        let at = |rt: &rune::Runtime<AppState>, i: usize| layers::position(&rt.state.session().doc.layers[i]);
        let (count, steps, start) = (rt.state.session().doc.layers.len(), rt.state.session().past.len(), at(&rt, 3));

        drag(&mut rt, [300.0, 300.0], [380.0, 320.0], rune::Mods { shift: true, ..none });
        assert_eq!(at(&rt, 3)[1], start[1], "Shift keeps the axis");
        let x = at(&rt, 3)[0];
        assert!(x > start[0]);
        assert_eq!(rt.state.session().past.len(), steps + 1);

        drag(&mut rt, [300.0, 300.0], [380.0, 320.0], rune::Mods { alt: true, ..none });
        assert_eq!(rt.state.session().doc.layers.len(), count + 1, "Alt makes a copy");
        assert_eq!(rt.state.session().past.len(), steps + 2, "the copy and the move are one step");
        assert_eq!(at(&rt, 3), [x, start[1]], "the layer stays");
        assert!(at(&rt, 4)[0] > x, "the copy moves");

        // The layer with the number 5 covers the lower part of the picture.
        let under = layers::at(&rt.state.session().doc, [480, 590]).expect("a layer");
        drag(&mut rt, [480.0, 590.0], [480.0, 590.0], rune::Mods { ctrl: true, ..none });
        assert_eq!(rt.state.session().active_layer_idx(), under);
    }

    #[test]
    fn linked_layers_move_with_the_arrow_keys() {
        let mut s = AppState::new(true);
        choose(&mut s, 4, Pick::One);
        choose(&mut s, 5, Pick::Toggle);
        let at = |s: &AppState, i: usize| layers::position(&s.session().doc.layers[i])[0];
        let before = [at(&s, 3), at(&s, 4), at(&s, 5)];
        assert!(s.nudge(3, 0));
        assert_eq!([at(&s, 3), at(&s, 4), at(&s, 5)], [before[0] + 3, before[1] + 3, before[2]]);
    }

    #[test]
    fn many_arrow_keys_make_one_undo_step() {
        let mut s = AppState::new(true);
        s.select_layer(0);
        s.session_mut().doc.layers[0].flags.locked_all = false;
        s.session_mut().doc.layers[0].flags.locked_position = false;
        let steps = s.session().past.len();
        for _ in 0..5 {
            assert!(s.nudge(1, 0));
        }
        assert_eq!(s.session().past.len(), steps + 1);
        assert_eq!(layers::position(&s.session().doc.layers[0])[0], 5);
        s.session_mut().doc.layers[0].flags.locked_position = true;
        assert!(!s.nudge(1, 0));
    }
}
