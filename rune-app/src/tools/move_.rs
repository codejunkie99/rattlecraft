//! Moves layers with their linked masks. With a selection, only the selected pixels of the active layer move. The edges and
//! the center stick to guides, to the canvas and to other layers.

use std::time::Duration;

use rune::time::Instant;

use rattlecraft_engine::doc::{Layer, LayerKind};
use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::studio5::layout::drag::Drag;
use rattlecraft_engine::studio5::layout::geom::Tree;
use rattlecraft_engine::studio5::layout::moves::check_unlocked;
use rattlecraft_engine::studio5::vector::is_shape_layer;
use rune::{El, Shape};
use serde_json::{Value, json};

use super::{StageInput, Tool, handles, marquee};
use crate::app::AppState;
use crate::commands;
use crate::dialogs::transform::{over, part_of, selected_bounds};
use crate::geometry::{Rect, ViewXform};
use crate::layers;
use crate::panels::layers::{Pick, choose, choose_list, linked, moving, selection};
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
    last_key: Option<Series>,
    artboard: Option<Rect>,
}

impl Default for State {
    fn default() -> Self {
        Self { auto_select: true, show_frame: true, drag: None, lines: Vec::new(), last_key: None, artboard: None }
    }
}

/// What the arrow keys move.
#[derive(Clone, PartialEq)]
enum Target {
    /// The outline of the selection.
    Outline,
    /// The selected pixels of the layer with this id.
    Pixels(u32),
    Layers(Vec<u32>),
}

/// The arrow keys of one undo step.
struct Series {
    at: Instant,
    /// The index of the document.
    doc: usize,
    target: Target,
    d: [i32; 2],
    /// The revision of the document after the last key.
    revision: u64,
}

/// The selected pixels of a layer and the other pixels.
struct Float {
    layer: Layer,
    rest: Surface,
    part: Surface,
}

struct Move {
    /// The layers at the start.
    layers: Drag,
    /// The layers and groups that the command at the end moves.
    ids: Vec<u32>,
    /// With a selection, its pixels move and the layers stay.
    float: Option<Float>,
    /// The last distance.
    d: [i32; 2],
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

/// An error if the person locked the position of a layer, of a group around it or of a layer inside it.
fn check(st: &AppState, ids: &[u32]) -> Result<(), String> {
    let tree = Tree::new(&st.session().doc);
    ids.iter().try_for_each(|id| check_unlocked(&tree, *id))
}

fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}

/// Copies the chosen layers for the preview. The copies get the drag, and the copy is the undo step of the drag.
fn copy(st: &mut AppState, m: &mut Move) -> bool {
    m.ids = selection(st);
    let Some(v) = st.apply("layer.duplicateLayer", &json!({"layers": m.ids})) else { return false };
    choose_copies(st, &v["layers"]);
    m.layers = Drag::new(st.session(), &moving(st));
    true
}

/// Chooses the copies in the result of the command.
fn choose_copies(st: &mut AppState, ids: &Value) {
    let ids = ids.as_array().into_iter().flatten().filter_map(|id| Some(id.as_u64()? as u32)).collect();
    choose_list(st, ids);
}

/// Moves layers, or copies of them, with the commands of the engine. They make one undo step. A layer goes into the
/// artboard below it, and an artboard takes its guides with it.
fn move_layers(st: &mut AppState, ids: &[u32], d: [i32; 2], copy: bool) -> bool {
    let to = |ids: &Value| json!({"ids": ids, "dx": d[0], "dy": d[1]});
    if !copy {
        return st.apply("layer.move", &to(&json!(ids))).is_some();
    }
    let copies = st.session_mut().transaction("Duplicate Layer", |s| {
        let copies = s.dispatch("layer.duplicateLayer", &json!({"layers": ids}))?["layers"].clone();
        s.dispatch("layer.move", &to(&copies))?;
        Ok(copies)
    });
    st.touch();
    copies.map(|ids| choose_copies(st, &ids)).map_err(|e| st.error(e)).is_ok()
}

/// True if the selection cuts pixels from the active layer. Type, shapes and smart objects always move completely.
fn cuts(st: &AppState) -> bool {
    let s = st.session();
    s.doc.has_selection && st.active_layer().is_some_and(|l| l.kind == LayerKind::Raster && l.has_pixels && !is_shape_layer(s, l.id))
}

/// Starts to move the selected pixels.
fn begin_float(st: &mut AppState) {
    let copy = st.tools.keys.now.alt;
    let Some(l) = st.active_layer().cloned() else { return };
    if l.flags.locked_all || l.flags.locked_position || l.flags.locked_pixels {
        st.error("The layer is locked.");
        st.tools.gesture = None;
        return;
    }
    let selection = &st.session().doc.selection;
    let Some(bounds) = selected_bounds(&l, selection) else {
        st.error("The selected area of the layer has no pixels.");
        st.tools.gesture = None;
        return;
    };
    let rest = if copy { l.pixels.clone_surface() } else { part_of(&l, selection, false) };
    let float = Some(Float { rest, part: part_of(&l, selection, true), layer: l });
    let targets = snap_targets(st, &[]);
    st.tools.move_.drag = Some(Move { layers: Drag::default(), ids: Vec::new(), float, d: [0, 0], bounds: Some(bounds), targets, changed: false, copy });
}

/// Shows the selected pixels at a new place. The preview has 8 bits, and the engine makes the exact result at the end.
fn show_float(st: &mut AppState, f: &Float, d: [i32; 2]) {
    let s = st.session_mut();
    let (l, w, h) = (&f.layer, s.doc.w as i32, s.doc.h as i32);
    let (x0, y0) = (l.offset_x.min(0), l.offset_y.min(0));
    let (x1, y1) = ((l.offset_x + l.pixels.w as i32).max(w), (l.offset_y + l.pixels.h as i32).max(h));
    let mut out = Surface::blank((x1 - x0) as u32, (y1 - y0) as u32);
    over(&mut out, &f.rest, l.offset_x - x0, l.offset_y - y0);
    over(&mut out, &f.part, l.offset_x + d[0] - x0, l.offset_y + d[1] - y0);
    s.v5.deep.layers.remove(&l.id);
    if let Some(l) = s.doc.layers.iter_mut().find(|n| n.id == l.id) {
        (l.pixels, l.offset_x, l.offset_y) = (out, x0, y0);
    }
}

/// Moves the selected pixels with the command of the engine. It makes one undo step, and the selection follows.
fn move_selected(st: &mut AppState, d: [i32; 2], copy: bool) -> bool {
    let m = [1, 0, d[0], 0, 1, d[1], 0, 0, 1];
    st.apply("edit.freeTransform", &json!({"matrix": m, "target": "selectedPixels", "copy": copy})).is_some()
}

fn begin(st: &mut AppState, e: &StageInput) {
    let mods = st.tools.keys.now;
    // With another tool, this key gives the Move tool and has no second function.
    let command = super::command(mods) && st.tools.tool == Tool::Move;
    if cuts(st) {
        return begin_float(st);
    }
    if (st.tools.move_.auto_select || command)
        && let Some(i) = layers::at(&st.session().doc, e.pixel())
        // A press on one of the chosen layers keeps the others.
        && !selection(st).contains(&st.session().doc.layers[i].id)
    {
        let id = st.session().doc.layers[i].id;
        choose(st, id, if command && mods.shift { Pick::Toggle } else { Pick::One });
    }
    if st.active_layer().is_none() {
        return;
    }
    // The chosen layers and the layers with a link to them move together.
    let ids = linked(st);
    if let Err(e) = check(st, &ids) {
        st.error(e);
        st.tools.gesture = None;
        return;
    }
    let all = moving(st);
    let bounds = all.iter().filter_map(|id| layers::bounds(&st.session().doc, *id)).reduce(union);
    let targets = snap_targets(st, &all);
    let layers = Drag::new(st.session(), &all);
    st.tools.move_.drag = Some(Move { layers, ids, float: None, d: [0, 0], bounds, targets, changed: false, copy: mods.alt });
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
            st.session_mut().cancel_step();
            st.touch();
        }
        return;
    }
    if e.moved {
        let d = e.delta();
        let mut d = [d[0].round(), d[1].round()];
        // Shift keeps the direction with the larger distance.
        let still = st.tools.keys.now.shift.then(|| if d[0].abs() >= d[1].abs() { 1 } else { 0 });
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
            if m.copy && m.float.is_none() {
                if !copy(st, &mut m) {
                    return;
                }
            } else {
                st.session_mut().push_history("Move");
            }
        }
        m.d = d.map(|v| v as i32);
        match &m.float {
            Some(f) => show_float(st, f, m.d),
            None => m.layers.to(st.session_mut(), m.d[0], m.d[1]),
        }
        st.session_mut().dirty = true;
        st.touch();
    }
    if e.up() {
        st.tools.move_.lines.clear();
        if m.changed {
            // The preview ends, and a command of the engine makes the result.
            st.session_mut().cancel_step();
            st.touch();
            if m.d == [0, 0] {
                return;
            }
            if m.float.is_some() {
                move_selected(st, m.d, m.copy);
            } else {
                move_layers(st, &m.ids, m.d, m.copy);
            }
        }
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
    /// An arrow key. A selection tool moves the outline of the selection. The Move tool, or Cmd or Ctrl with another tool,
    /// moves the selected pixels or the layers. The result is false if nothing moved.
    pub fn arrow_key(&mut self, d: [i32; 2], command: bool) -> bool {
        let tool = self.tools.tool;
        if command || tool == Tool::Move {
            return self.nudge(d[0], d[1]);
        }
        marquee::selects(tool) && self.session().doc.has_selection && self.nudge_target(Target::Outline, d)
    }

    /// Moves the selected pixels or the chosen layers.
    pub fn nudge(&mut self, dx: i32, dy: i32) -> bool {
        let Some(id) = self.active_layer_id() else { return false };
        if cuts(self) {
            return self.nudge_target(Target::Pixels(id), [dx, dy]);
        }
        let ids = linked(self);
        if let Err(e) = check(self, &ids) {
            self.error(e);
            return false;
        }
        self.nudge_target(Target::Layers(ids), [dx, dy])
    }

    /// Keys that follow in a short time make one undo step.
    fn nudge_target(&mut self, target: Target, by: [i32; 2]) -> bool {
        let (now, doc) = (Instant::now(), self.active);
        // Another change between two keys ends the series, so this function never removes a step of another command.
        let old = self.tools.move_.last_key.take().filter(|s| {
            now.duration_since(s.at) < Duration::from_millis(900) && s.doc == doc && s.target == target && s.revision == self.session().revision()
        });
        if old.is_some() {
            // The series starts again from its first place. So the pixels below a selection do not change, and a mask does
            // not lose its parts outside of the canvas.
            self.session_mut().cancel_step();
            self.touch();
        }
        let d = old.map_or(by, |s| [s.d[0] + by[0], s.d[1] + by[1]]);
        if d == [0, 0] {
            return true;
        }
        let done = match &target {
            Target::Outline => marquee::move_outline(self, d),
            Target::Pixels(_) => move_selected(self, d, false),
            Target::Layers(ids) => move_layers(self, ids, d, false),
        };
        self.tools.move_.last_key = done.then(|| Series { at: now, doc, target, d, revision: self.session().revision() });
        done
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
        st.session_mut().cancel_step();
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
    use rune::{Mods, Phase};

    use super::*;

    #[test]
    fn the_nearest_edge_sticks() {
        assert_eq!(stick([10.0, 60.0, 110.0], &[0.0, 58.0, 200.0], 6.0), Some((-2.0, 58.0)));
        assert_eq!(stick([10.0, 60.0, 110.0], &[0.0, 200.0], 6.0), None);
    }

    /// Drags on the stage while modifier keys are down. The positions are document pixels.
    fn drag(s: &mut AppState, from: [f32; 2], to: [f32; 2], mods: Mods) {
        s.tools.keys = crate::tools::Keys::new(mods, 1);
        crate::tools::simulate(s, &[from, to]);
    }

    #[test]
    fn modifier_keys_copy_keep_the_axis_and_select_the_layer() {
        let mut s = AppState::new(true);
        s.view.snap = false;
        s.tools.move_.auto_select = false;
        s.select_layer(3);
        let none = Mods::default();
        let at = |s: &AppState, i: usize| layers::position(&s.session().doc.layers[i]);
        let (count, steps, start) = (s.session().doc.layers.len(), s.session().past.len(), at(&s, 3));

        drag(&mut s, [300.0, 300.0], [380.0, 320.0], Mods { shift: true, ..none });
        assert_eq!(at(&s, 3), [start[0] + 80, start[1]], "Shift keeps the axis");
        assert_eq!(s.session().past.len(), steps + 1);

        drag(&mut s, [300.0, 300.0], [380.0, 320.0], Mods { alt: true, ..none });
        assert_eq!(s.session().doc.layers.len(), count + 1, "Alt makes a copy");
        assert_eq!(s.session().past.len(), steps + 2, "the copy and the move are one step");
        assert_eq!(at(&s, 3), [start[0] + 80, start[1]], "the layer stays");
        assert_eq!(at(&s, 4), [start[0] + 160, start[1] + 20], "the copy moves");

        let under = layers::at(&s.session().doc, [120, 520]).expect("a layer");
        drag(&mut s, [120.0, 520.0], [120.0, 520.0], Mods { ctrl: true, ..none });
        assert_eq!(s.session().active_layer_idx(), under);
    }

    /// A white document with a red layer of 40 x 20 pixels at (30, 40).
    fn red_layer() -> AppState {
        use rattlecraft_engine::color::Rgba8;
        use rattlecraft_engine::session::StudioSession;
        let mut s = AppState::new(true);
        s.add_doc(StudioSession::new_blank("T", 200, 160, Rgba8::white()));
        s.run_now("layer.new.layer", json!({}));
        let i = s.session().active_layer_idx();
        for (x, y) in (40..60).flat_map(|y| (30..70).map(move |x| (x, y))) {
            s.session_mut().doc.layers[i].pixels.set_pixel(x, y, Rgba8::new(255, 0, 0, 255));
        }
        s.view.snap = false;
        s.tools.move_.auto_select = false;
        s.touch();
        s
    }

    fn red(s: &AppState, x: u32, y: u32) -> bool {
        let p = s.session().composite_output().get_pixel(x, y);
        (p.r, p.g) == (255, 0)
    }

    #[test]
    fn with_a_selection_only_the_selected_pixels_move() {
        let mut s = red_layer();
        // The right half of the layer.
        s.apply("select.rect", &json!({"x": 50, "y": 30, "w": 60, "h": 60}));
        let steps = s.session().past.len();
        drag(&mut s, [60.0, 50.0], [120.0, 100.0], Mods::default());
        assert_eq!([red(&s, 35, 50), red(&s, 60, 50), red(&s, 120, 100)], [true, false, true]);
        assert_eq!((s.session().past.len(), s.session().future.len()), (steps + 1, 0), "one undo step, and no step to redo");
        assert!(s.session().doc.selection.get(120, 100) > 200, "the selection moves too");
        // The arrow keys move the same pixels. Many keys make one step.
        for _ in 0..4 {
            assert!(s.nudge(5, 0));
        }
        assert_eq!(s.session().past.len(), steps + 2);
        assert_eq!([red(&s, 112, 100), red(&s, 131, 100), red(&s, 149, 100), red(&s, 151, 100)], [false, true, true, false]);
        // Alt leaves the original pixels.
        s.cmd("select.deselect");
        s.apply("select.rect", &json!({"x": 30, "y": 40, "w": 10, "h": 20}));
        drag(&mut s, [35.0, 50.0], [35.0, 120.0], Mods { alt: true, ..Default::default() });
        assert_eq!([red(&s, 35, 50), red(&s, 35, 120)], [true, true]);
        // An empty area gives a message and changes nothing.
        s.apply("select.rect", &json!({"x": 150, "y": 10, "w": 10, "h": 10}));
        let steps = s.session().past.len();
        drag(&mut s, [155.0, 15.0], [100.0, 15.0], Mods::default());
        assert_eq!(s.session().past.len(), steps);
    }

    #[test]
    fn an_arrow_key_without_a_result_does_not_undo_an_older_step() {
        let mut s = red_layer();
        s.apply("select.rect", &json!({"x": 150, "y": 10, "w": 10, "h": 10}));
        let steps = s.session().past.len();
        for _ in 0..3 {
            s.nudge(5, 0);
        }
        assert_eq!(s.session().past.len(), steps, "the selected area has no pixels");
        // After Undo, the next key makes a new step.
        s.cmd("select.deselect");
        assert!(s.nudge(5, 0) && s.nudge(5, 0));
        assert_eq!((s.session().past.len(), red(&s, 79, 50), red(&s, 81, 50)), (steps + 2, true, false));
        s.cmd("edit.undo");
        assert!(s.nudge(1, 0));
        assert_eq!((s.session().past.len(), red(&s, 70, 50), red(&s, 71, 50)), (steps + 2, true, false));
        // Back at the first place, no step stays.
        assert!(s.nudge(-1, 0));
        assert_eq!((s.session().past.len(), s.session().future.len()), (steps + 1, 0));
        assert!(red(&s, 30, 50));
    }

    /// The events of a drag that the person did not end.
    fn hold(s: &mut AppState, from: [f32; 2], to: [f32; 2]) {
        let xf = s.xform();
        for (phase, doc) in [(Phase::Down, from), (Phase::Move, to)] {
            let e = StageInput {
                doc,
                at: xf.to_stage(doc),
                last: from,
                start: from,
                start_at: xf.to_stage(from),
                phase,
                moved: doc != from,
                cancelled: false,
                pen: Default::default(),
                time: Instant::now(),
                xf,
            };
            input(s, Tool::Move, &e);
        }
    }

    #[test]
    fn ctrl_gives_the_move_tool_for_one_drag() {
        let ctrl = Mods { ctrl: true, ..Default::default() };
        let mut s = red_layer();
        for (tool, x) in [(Tool::Brush, 20.0), (Tool::RectMarquee, 40.0), (Tool::Eyedropper, 60.0)] {
            s.set_tool(tool);
            let steps = s.session().past.len();
            drag(&mut s, [15.0 + x, 50.0], [35.0 + x, 50.0], ctrl);
            assert_eq!([red(&s, 29 + x as u32, 50), red(&s, 31 + x as u32, 50)], [false, true], "{tool:?}");
            assert_eq!((s.session().past.len(), s.tools.tool), (steps + 1, tool));
        }
        // The keys: with a selection tool, Ctrl moves the pixels, and without Ctrl the outline moves.
        s.set_tool(Tool::RectMarquee);
        s.apply("select.rect", &json!({"x": 80, "y": 30, "w": 100, "h": 60}));
        assert!(s.arrow_key([0, 10], true));
        assert_eq!([red(&s, 100, 45), red(&s, 100, 65)], [false, true]);
        assert!(s.arrow_key([0, 10], false));
        assert_eq!([red(&s, 100, 65), red(&s, 100, 75)], [true, false]);
        // The hand tool has no function for this key, but its drag must not move a layer.
        s.cmd("select.deselect");
        s.set_tool(Tool::Hand);
        let steps = s.session().past.len();
        drag(&mut s, [100.0, 60.0], [120.0, 60.0], ctrl);
        assert_eq!(s.session().past.len(), steps);
    }

    #[test]
    fn a_layer_goes_into_the_artboard_below_it() {
        let mut s = red_layer();
        let red_id = s.active_layer_id().unwrap();
        let Some(v) = s.apply(commands::ARTBOARD_NEW, &json!({"x": 100, "y": 60, "width": 90, "height": 90})) else { panic!("an artboard") };
        let board = v["id"].as_u64().unwrap() as u32;
        let parent = |s: &AppState| s.session().layer_by_id(red_id).unwrap().parent_id;
        choose(&mut s, red_id, Pick::One);
        let steps = s.session().past.len();
        drag(&mut s, [35.0, 45.0], [125.0, 95.0], Mods::default());
        assert_eq!((parent(&s), s.session().past.len()), (board, steps + 1));
        assert!(red(&s, 125, 95));
        // The artboard moves with the layers inside it. A cancelled drag changes nothing and leaves no step for Redo.
        choose(&mut s, board, Pick::One);
        let rect = |s: &AppState| rattlecraft_engine::studio5::layout::artboards::required_rect(s.session(), board).unwrap();
        let first = rect(&s);
        s.tools.keys = crate::tools::Keys::new(Mods::default(), 1);
        hold(&mut s, [125.0, 95.0], [95.0, 85.0]);
        assert_ne!(rect(&s), first);
        assert!(super::cancel(&mut s, Tool::Move));
        assert_eq!((rect(&s), s.session().past.len(), s.session().future.len()), (first, steps + 1, 0));
    }

    #[test]
    fn a_layer_mask_moves_with_its_layer() {
        let mut s = red_layer();
        s.apply("select.rect", &json!({"x": 30, "y": 40, "w": 10, "h": 20}));
        assert!(s.run_now("layer.layerMask.revealSelection", json!({})) && s.cmd("select.deselect"));
        assert_eq!([red(&s, 35, 50), red(&s, 60, 50)], [true, false]);
        drag(&mut s, [35.0, 50.0], [95.0, 80.0], Mods::default());
        assert_eq!([red(&s, 35, 50), red(&s, 95, 80), red(&s, 120, 80)], [false, true, false], "the hidden part stays hidden");
        s.nudge(0, 10);
        assert_eq!([red(&s, 95, 71), red(&s, 95, 98)], [false, true]);
        assert!(s.cmd("edit.undo") && s.cmd("edit.undo"));
        assert_eq!([red(&s, 35, 50), red(&s, 60, 50)], [true, false]);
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
