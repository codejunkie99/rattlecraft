//! Tools: what a drag on the stage does, the controls in the options bar, and the lines that a tool draws on the picture.
//!
//! Each family module has the same functions:
//! - `input`: one event of a drag on the stage.
//! - `options`: the controls for the options bar, from left to right.
//! - `overlay`: lines and handles above the picture.
//! - `confirm` and `cancel`: the Enter key and the Escape key. The result tells if there was something to do.

use rune::time::Instant;

use rune::{Cursor, Drag, El, Mods, Phase, Shape, Tx};

use crate::app::AppState;
use crate::geometry::ViewXform;
use crate::ui::{Bar, Ui};

pub mod catalog;
pub mod handles;
pub mod input;

pub mod live;

pub use catalog::{GROUPS, Group, RAIL_GAPS, Tool};
pub use input::Pen;

/// One event of a drag on the stage.
#[derive(Clone, Copy, Debug)]
pub struct StageInput {
    /// Position in the document.
    pub doc: [f32; 2],
    /// Position on the stage in logical pixels.
    pub at: [f32; 2],
    /// Document position of the previous event of this drag, and of its start.
    pub last: [f32; 2],
    pub start: [f32; 2],
    pub start_at: [f32; 2],
    pub phase: Phase,
    /// The pointer moved more than three pixels since the start. Before that, a drag is a press.
    pub moved: bool,
    /// The system stopped the drag. The tool must go back to the state before the drag.
    pub cancelled: bool,
    pub pen: Pen,
    pub time: Instant,
    pub xf: ViewXform,
}

impl StageInput {
    /// The pixel under the pointer.
    pub fn pixel(&self) -> [i32; 2] {
        [self.doc[0].floor() as i32, self.doc[1].floor() as i32]
    }

    pub fn down(&self) -> bool {
        self.phase == Phase::Down
    }

    pub fn up(&self) -> bool {
        self.phase == Phase::Up
    }

    /// The distance from the start in document pixels.
    pub fn delta(&self) -> [f32; 2] {
        [self.doc[0] - self.start[0], self.doc[1] - self.start[1]]
    }
}

/// The modifier keys of the active drag.
#[derive(Clone, Copy, Debug, Default)]
pub struct Keys {
    /// The keys at the start of the drag.
    pub press: Mods,
    /// The keys that are down now. A person can press and release keys during the drag.
    pub now: Mods,
    /// The keys that are down since the start of the drag.
    held: Mods,
    /// 2 for a double press.
    pub clicks: u32,
}

impl Keys {
    pub fn new(press: Mods, clicks: u32) -> Self {
        Self { press, now: press, held: press, clicks }
    }

    fn update(&mut self, now: Mods) {
        self.now = now;
        let h = &mut self.held;
        *h = Mods { shift: h.shift && now.shift, alt: h.alt && now.alt, cmd: h.cmd && now.cmd, ctrl: h.ctrl && now.ctrl, logo: h.logo && now.logo };
    }

    /// The keys that the person pressed after the start of the drag. A key can have one function at the start and
    /// another function later.
    pub fn later(&self) -> Mods {
        let (n, h) = (self.now, self.held);
        Mods { shift: n.shift && !h.shift, alt: n.alt && !h.alt, cmd: n.cmd && !h.cmd, ctrl: n.ctrl && !h.ctrl, logo: n.logo && !h.logo }
    }

    pub fn double(&self) -> bool {
        self.clicks == 2
    }
}

/// Cmd on a Mac, Ctrl on other systems.
pub fn command(m: Mods) -> bool {
    m.cmd || m.ctrl
}

/// The drag that is active now.
#[derive(Clone, Copy, Debug)]
pub struct Gesture {
    pub tool: Tool,
    pub start: [f32; 2],
    pub start_at: [f32; 2],
    pub last: [f32; 2],
    pub moved: bool,
}

macro_rules! families {
    ($($module:ident: $($group:ident)|+),+ $(,)?) => {
        $(pub mod $module;)+

        /// The active tool, the last tool of each group, and the options of all tools.
        pub struct ToolState {
            pub tool: Tool,
            last: [Option<Tool>; GROUPS.len()],
            pub gesture: Option<Gesture>,
            pub keys: Keys,
            /// The dialog wants its main action after this event, for example after a double press.
            pub confirm_dialog: bool,
            $(pub $module: $module::State,)+
        }

        impl Default for ToolState {
            fn default() -> Self {
                Self { tool: Tool::Move, last: [None; GROUPS.len()], gesture: None, keys: Keys::default(), confirm_dialog: false, $($module: Default::default(),)+ }
            }
        }

        fn input_for(st: &mut AppState, tool: Tool, e: &StageInput) {
            match tool.group() { $($(Group::$group)|+ => $module::input(st, tool, e),)+ }
        }

        pub fn options(ui: &Ui, tool: Tool, bar: Bar) -> El {
            match tool.group() { $($(Group::$group)|+ => $module::options(ui, tool, bar),)+ }
        }

        fn family_overlay(ui: &Ui, tool: Tool, xf: &ViewXform, shape: Shape) -> Shape {
            match tool.group() { $($(Group::$group)|+ => $module::overlay(ui, tool, xf, shape),)+ }
        }

        /// The Escape key. The result is false if the tool has nothing to cancel.
        pub fn cancel(st: &mut AppState) -> bool {
            let tool = st.tools.working();
            match tool.group() { $($(Group::$group)|+ => $module::cancel(st, tool),)+ }
        }

        /// The Enter key. The result is false if the tool has nothing to confirm.
        pub fn confirm(st: &mut AppState) -> bool {
            let tool = st.tools.tool;
            match tool.group() { $($(Group::$group)|+ => $module::confirm(st, tool),)+ }
        }
    };
}

families! {
    move_: Move,
    marquee: Marquee,
    lasso: Lasso,
    smart_select: SmartSelect,
    crop: Crop,
    sample: Sample,
    heal: Heal,
    paint: Paint | Erase | Focus | Tone | HistoryPaint,
    stamp: Stamp,
    fill: Fill,
    pen: Pen | PathSelect,
    type_: Type,
    shape: Shape,
    scene: Scene,
    navigate: Hand | Zoom,
}

/// The lines and handles of the active tool, and the guide that comes from a ruler.
pub fn overlay(ui: &Ui, tool: Tool, xf: &ViewXform, shape: Shape) -> Shape {
    navigate::guide_overlay(ui, xf, family_overlay(ui, tool, xf, shape))
}

/// The tool of a drag. Cmd or Ctrl at the start gives the Move tool for this drag. A tool with another function for this key
/// keeps it.
fn tool_at_press(st: &AppState, m: Mods) -> Tool {
    let tool = st.tools.tool;
    let own = matches!(
        tool.group(),
        Group::Move | Group::Crop | Group::Pen | Group::PathSelect | Group::Type | Group::Shape | Group::Scene | Group::Hand | Group::Zoom
    );
    if command(m) && !own && st.dialog.is_none() && !lasso::is_open(st) { Tool::Move } else { tool }
}

/// The pointer for a position on the stage.
pub fn cursor(st: &AppState) -> Cursor {
    let tool = st.tools.working();
    let outline = st.hover.is_some_and(|at| marquee::holds_outline(st, tool, st.xform().to_doc(at)));
    if outline { Tool::Move.cursor() } else { tool.cursor() }
}

impl ToolState {
    /// The tool of the active drag, or the selected tool.
    pub fn working(&self) -> Tool {
        self.gesture.map_or(self.tool, |g| g.tool)
    }

    /// The tool that the rail shows for a group.
    pub fn shown(&self, group: Group) -> Tool {
        self.last[group.index()].unwrap_or(group.tools()[0])
    }
}

impl AppState {
    pub fn set_tool(&mut self, tool: Tool) {
        self.menu.close();
        if self.tools.tool == tool {
            return;
        }
        self.commit_typing();
        cancel(self);
        self.tools.gesture = None;
        self.tools.last[tool.group().index()] = Some(tool);
        self.tools.tool = tool;
    }

    /// The key of a group selects the last used tool of the group. The next press selects the next tool.
    pub fn cycle_tool(&mut self, group: Group) {
        let list = group.tools();
        let next = match list.iter().position(|t| *t == self.tools.tool) {
            Some(i) => list[(i + 1) % list.len()],
            None => self.tools.shown(group),
        };
        self.set_tool(next);
    }
}

/// The drag handler of the stage. A dialog gets the event first, then the active tool.
pub fn on_stage_drag(st: &mut AppState, d: &mut Drag, tx: &mut Tx) {
    let at = [d.x, d.y];
    let xf = st.xform();
    let doc = xf.to_doc(at);
    st.hover = Some(at);
    if d.phase == Phase::Down {
        st.commit_typing();
        st.controls.open_select = None;
        let tool = tool_at_press(st, d.press_mods());
        st.tools.gesture = Some(Gesture { tool, start: doc, start_at: at, last: doc, moved: false });
        st.tools.keys = Keys::new(d.press_mods(), d.clicks);
    }
    st.tools.keys.update(tx.mods());
    let Some(mut g) = st.tools.gesture else {
        if d.phase == Phase::Up {
            end_drag(st);
        }
        return;
    };
    g.moved |= crate::geometry::distance(at, g.start_at) > 3.0;
    let e = StageInput {
        doc,
        at,
        last: g.last,
        start: g.start,
        start_at: g.start_at,
        phase: d.phase,
        moved: g.moved,
        cancelled: d.cancelled(),
        pen: input::pen_of(d),
        time: Instant::now(),
        xf,
    };
    g.last = doc;
    st.tools.gesture = Some(g);

    if let Some(mut dialog) = st.dialog.take() {
        let used = dialog.stage_input(st, &e);
        if st.dialog.is_none() {
            st.dialog = Some(dialog);
        }
        if std::mem::take(&mut st.tools.confirm_dialog) {
            st.confirm_dialog();
        }
        if !used {
            // The hand and the zoom tool work while a dialog is open. Other tools would change the document.
            if matches!(g.tool, Tool::Hand | Tool::Zoom) {
                navigate::input(st, g.tool, &e);
            }
        }
    } else if !st.home {
        input_for(st, g.tool, &e);
    }
    if e.up() {
        end_drag(st);
        st.autosave_if_due();
    }
    st.flush(tx);
}

fn end_drag(st: &mut AppState) {
    st.tools.gesture = None;
    st.tools.keys = Keys::default();
    // A polygon keeps its mode until its last point.
    if !lasso::is_open(st) {
        st.tools.marquee.by_keys = None;
    }
    st.touch();
}

/// Runs the active tool along positions of the document: press at the first one, release at the last one. Scenes and tests
/// use it, because only the framework can make a drag event. The modifier keys are the ones in `st.tools.keys`.
pub fn simulate(st: &mut AppState, points: &[[f32; 2]]) {
    play(st, points, |_| {});
}

/// The same as [`simulate`]. `frame` runs after each event, as the window draws a frame after an event.
fn play(st: &mut AppState, points: &[[f32; 2]], mut frame: impl FnMut(&AppState)) {
    let (Some(&start), Some(&end)) = (points.first(), points.last()) else { return };
    let (tool, xf) = (tool_at_press(st, st.tools.keys.press), st.xform());
    let start_at = xf.to_stage(start);
    let mut g = Gesture { tool, start, start_at, last: start, moved: false };
    st.tools.gesture = Some(g);
    let moves = points.iter().skip(1).map(|p| (Phase::Move, *p));
    for (phase, doc) in std::iter::once((Phase::Down, start)).chain(moves).chain([(Phase::Up, end)]) {
        // A tool that refuses the drag clears the gesture.
        if st.tools.gesture.is_none() {
            break;
        }
        let at = xf.to_stage(doc);
        g.moved |= crate::geometry::distance(at, start_at) > 3.0;
        let e = StageInput {
            doc,
            at,
            last: g.last,
            start,
            start_at,
            phase,
            moved: g.moved,
            cancelled: false,
            pen: Pen::default(),
            time: Instant::now(),
            xf,
        };
        g.last = doc;
        input_for(st, tool, &e);
        frame(st);
    }
    end_drag(st);
}

/// The states of the tools for screenshots.
pub fn scenes() -> Vec<crate::scenes::Scene> {
    use serde_json::json;

    fn select(s: &mut AppState) {
        s.apply("select.ellipse", &json!({"x": 200, "y": 120, "w": 360, "h": 240}));
    }
    vec![
        ("tool_quick_mask", |s| {
            select(s);
            s.set_tool(Tool::Brush);
            s.toggle_quick_mask();
            s.tools.paint.set_tip(Tool::Brush, |t| t.size = 60.0);
            simulate(s, &[[180.0, 380.0], [300.0, 420.0], [420.0, 380.0]]);
            s.hover = Some(s.xform().to_stage([420.0, 380.0]));
        }),
        ("tool_marching_ants", |s| {
            s.set_tool(Tool::EllipseMarquee);
            select(s);
        }),
        ("tool_type", |s| {
            s.set_tool(Tool::Type);
            s.show_panel(crate::panels::Panel::Character);
            simulate(s, &[[120.0, 160.0]]);
            for (key, shift) in [("Open light", false), ("a", false)] {
                let mods = rune::Mods { ctrl: key == "a", shift, ..Default::default() };
                type_::key(s, &rune::KeyEvent { key: rune::Key::Text(key.into()), mods });
            }
        }),
        ("tool_pen", |s| {
            s.set_tool(Tool::Pen);
            for drag in [[[160.0, 320.0], [220.0, 220.0]], [[360.0, 200.0], [440.0, 200.0]], [[560.0, 340.0], [600.0, 440.0]]] {
                simulate(s, &drag);
            }
        }),
        ("tool_crop", |s| {
            s.set_tool(Tool::Crop);
            let [w, h] = s.doc_size().map(|v| v as f32);
            simulate(s, &[[w, h], [w * 0.75, h * 0.8]]);
        }),
        ("tool_guides", |s| {
            s.view.rulers = true;
            s.set_tool(Tool::Move);
            s.apply("view.addGuideH", &json!({"pos": 160}));
            s.apply("view.addGuideV", &json!({"pos": 240}));
            s.apply("view.addGuideV", &json!({"pos": 480}));
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattlecraft_engine::color::Rgba8;
    use rattlecraft_engine::doc::LayerFlags;
    use rattlecraft_engine::session::StudioSession;

    /// A white document with a red square from (100, 80) to (200, 160).
    fn state(tool: Tool) -> AppState {
        let mut s = AppState::new(true);
        s.add_doc(StudioSession::new_blank("T", 320, 240, Rgba8::white()));
        s.view.snap = false;
        let session = s.session_mut();
        session.foreground = Rgba8::new(0, 60, 0, 255);
        let l = &mut session.doc.layers[0];
        l.flags = LayerFlags::default_flags();
        for y in 80..160 {
            for x in 100..200 {
                l.pixels.set_pixel(x, y, Rgba8::new(200, 40, 40, 255));
            }
        }
        s.set_tool(tool);
        s.touch();
        s
    }

    fn pixels(s: &AppState) -> Vec<u8> {
        s.flat().data.clone()
    }

    fn selected(s: &AppState) -> usize {
        let d = &s.session().doc;
        if d.has_selection { d.selection.data.iter().filter(|v| **v > 127).count() } else { 0 }
    }

    #[test]
    fn a_drag_with_a_painting_tool_changes_pixels_and_undo_brings_them_back() {
        use Tool::*;
        for tool in [Brush, Pencil, Eraser, Blur, Smudge, Dodge, Burn, Sponge, Gradient, Rectangle] {
            let mut s = state(tool);
            let before = pixels(&s);
            simulate(&mut s, &[[90.0, 100.0], [120.0, 110.0], [170.0, 120.0]]);
            assert!(pixels(&s) != before, "{tool:?} changes the picture");
            s.cmd("edit.undo");
            assert!(pixels(&s) == before, "undo of {tool:?}");
        }
    }

    #[test]
    fn a_stroke_is_one_undo_step() {
        let mut s = state(Tool::Brush);
        let steps = s.session().past.len();
        let points: Vec<_> = (0..60).map(|i| [20.0 + i as f32 * 4.0, 50.0]).collect();
        simulate(&mut s, &points);
        assert_eq!(s.session().past.len(), steps + 1);
    }

    /// During a stroke a frame draws only the part that the tool changed. The stage must show the complete result.
    #[test]
    fn each_frame_of_a_stroke_shows_the_document() {
        let points: Vec<_> = (0..14).map(|i| [30.0 + i as f32 * 18.0, 60.0 + (i % 5) as f32 * 20.0]).collect();
        for tool in [Tool::Brush, Tool::Pencil, Tool::Eraser, Tool::MixerBrush, Tool::Smudge, Tool::Dodge, Tool::Blur] {
            let mut s = state(tool);
            let start = s.flat().data.clone();
            let mut frames = 0;
            play(&mut s, &points, |s| {
                assert!(s.flat().data == s.session().composite_rgba().data, "{tool:?}, frame {frames}");
                frames += 1;
            });
            assert_eq!(frames, points.len() + 1, "{tool:?}");
            assert!(s.flat().data != start, "{tool:?} must change the picture");
        }
    }

    #[test]
    fn a_drag_with_a_selection_tool_changes_the_selection() {
        for tool in [Tool::RectMarquee, Tool::EllipseMarquee, Tool::Lasso] {
            let mut s = state(tool);
            simulate(&mut s, &[[50.0, 50.0], [150.0, 60.0], [160.0, 150.0]]);
            assert!(selected(&s) > 500, "{tool:?}: {}", selected(&s));
            s.cmd("edit.undo");
            assert_eq!(selected(&s), 0, "undo of {tool:?}");
        }
        let mut s = state(Tool::MagicWand);
        simulate(&mut s, &[[150.0, 120.0]]);
        assert_eq!(selected(&s), 100 * 80);
    }

    #[test]
    fn the_move_tool_moves_the_layer() {
        let mut s = state(Tool::Move);
        let before = pixels(&s);
        simulate(&mut s, &[[150.0, 120.0], [170.0, 130.0]]);
        assert_eq!(crate::layers::position(&s.session().doc.layers[0]), [20, 10]);
        s.cmd("edit.undo");
        assert!(pixels(&s) == before);
    }

    #[test]
    fn quick_mask_paints_the_selection_and_not_the_layer() {
        let mut s = state(Tool::Eraser);
        // A locked layer is no problem, because the pixels do not change.
        s.session_mut().doc.layers[0].flags.locked_all = true;
        let before = s.session().doc.layers[0].pixels.data.clone();
        assert!(paint::quick_mask_picture(&s).is_none());
        // Without a selection, the mode starts with everything selected.
        s.toggle_quick_mask();
        assert!(paint::quick_mask_picture(&s).is_some());
        let all = selected(&s);
        let line = [[60.0, 60.0], [120.0, 60.0], [200.0, 60.0]];
        simulate(&mut s, &line);
        let erased = selected(&s);
        assert!(erased + 1000 < all, "{erased} of {all}");
        s.set_tool(Tool::Brush);
        simulate(&mut s, &line[1..]);
        assert!(selected(&s) > erased);
        s.cmd("edit.undo");
        assert_eq!(selected(&s), erased);
        s.cmd("edit.undo");
        assert_eq!(selected(&s), all);
        assert!(s.session().doc.layers[0].pixels.data == before);
    }

    #[test]
    fn a_layer_that_cannot_be_painted_gives_one_message() {
        let mut s = state(Tool::Brush);
        s.session_mut().doc.layers[0].flags.locked_all = true;
        let (steps, before) = (s.session().past.len(), s.toasts.len());
        simulate(&mut s, &[[50.0, 50.0], [90.0, 90.0], [120.0, 90.0]]);
        assert_eq!((s.session().past.len(), s.toasts.len()), (steps, before + 1));
    }

    #[test]
    fn no_tool_panics_on_a_document_with_one_pixel_or_without_layers() {
        for layers in [true, false] {
            for (_, tools) in GROUPS {
                for tool in *tools {
                    let mut s = AppState::new(true);
                    s.add_doc(StudioSession::new_blank("1", 1, 1, Rgba8::white()));
                    if !layers {
                        s.session_mut().doc.layers.clear();
                    }
                    s.touch();
                    s.set_tool(*tool);
                    simulate(&mut s, &[[0.5, 0.5]]);
                    simulate(&mut s, &[[-20.0, -20.0], [0.5, 0.5], [40.0, 30.0]]);
                    confirm(&mut s);
                    cancel(&mut s);
                }
            }
        }
    }

    const SHIFT: Mods = Mods::SHIFT;
    const ALT: Mods = Mods::ALT;
    const BOTH: Mods = Mods { shift: true, alt: true, ..Mods::NONE };
    const CTRL: Mods = Mods { ctrl: true, ..Mods::NONE };

    /// A drag with keys that are down from the start to the end.
    fn with_keys(s: &mut AppState, keys: Mods, clicks: u32, points: &[[f32; 2]]) {
        s.tools.keys = Keys::new(keys, clicks);
        simulate(s, points);
    }

    /// A drag in the window. The keys can change between the press and the first move.
    fn in_window(s: AppState, press: Mods, later: Mods, from: [f32; 2], to: [f32; 2]) -> AppState {
        let mut rt = rune::Runtime::new(s, crate::shell::view, (1440.0, 900.0), rune::Env { system_dark: true, scale: 1.0 });
        rt.frame(0.0);
        let (r, xf) = (crate::shell::stage_rect(&rt.state), rt.state.xform());
        let at = |p: [f32; 2]| {
            let p = xf.to_stage(p);
            (r.x + p[0], r.y + p[1])
        };
        let (a, b) = (at(from), at(to));
        rt.physical_input(rune::PhysicalInput::Modifiers(press));
        rt.pointer_down(a.0, a.1);
        rt.physical_input(rune::PhysicalInput::Modifiers(later));
        rt.pointer_move(b.0, b.1);
        rt.pointer_up(b.0, b.1);
        rt.frame(0.0);
        std::mem::replace(&mut rt.state, AppState::new(true))
    }

    #[test]
    fn a_key_at_the_start_is_not_a_later_key() {
        let mut k = Keys::new(SHIFT, 1);
        k.update(SHIFT);
        assert!(k.now.shift && !k.later().shift);
        k.update(Mods::default());
        k.update(SHIFT);
        assert!(k.later().shift, "the person pressed the key again");
    }

    #[test]
    fn shift_and_alt_join_selections() {
        for (keys, want) in [(Mods::default(), 1600), (SHIFT, 1600 + 1600 - 400), (ALT, 1600 - 400), (BOTH, 400)] {
            let mut s = state(Tool::RectMarquee);
            simulate(&mut s, &[[20.0, 20.0], [60.0, 60.0]]);
            let mut s = in_window(s, keys, keys, [40.0, 40.0], [80.0, 80.0]);
            assert_eq!(selected(&s), want, "{keys:?}");
            assert_eq!(s.tools.marquee.mode(), marquee::Combine::New, "the keys have no effect after the drag");
            s.cmd("edit.undo");
            assert_eq!(selected(&s), 1600);
        }
    }

    #[test]
    fn a_later_key_changes_the_form_of_the_marquee() {
        for (keys, want) in [(Mods::default(), 60 * 30), (SHIFT, 60 * 60), (ALT, 120 * 60), (BOTH, 120 * 120)] {
            let s = in_window(state(Tool::RectMarquee), Mods::default(), keys, [100.0, 100.0], [160.0, 130.0]);
            assert_eq!(selected(&s), want, "{keys:?}");
        }
    }

    #[test]
    fn a_polygon_keeps_its_mode_and_a_double_press_closes_it() {
        let mut s = state(Tool::RectMarquee);
        simulate(&mut s, &[[20.0, 20.0], [120.0, 120.0]]);
        s.set_tool(Tool::PolyLasso);
        with_keys(&mut s, ALT, 1, &[[20.0, 20.0]]);
        assert_eq!(s.tools.marquee.mode(), marquee::Combine::Subtract);
        for p in [[70.0, 20.0], [70.0, 120.0], [20.0, 120.0]] {
            simulate(&mut s, &[p]);
        }
        with_keys(&mut s, Mods::default(), 2, &[[20.0, 120.0]]);
        assert!((4500..=5500).contains(&selected(&s)), "{}", selected(&s));
        assert_eq!(s.tools.marquee.mode(), marquee::Combine::New);
    }

    #[test]
    fn shift_and_alt_change_the_form_of_a_shape() {
        for (keys, want) in [(Mods::default(), (100, 100, 60, 30)), (SHIFT, (100, 100, 60, 60)), (ALT, (40, 70, 120, 60)), (BOTH, (40, 40, 120, 120))]
        {
            let s = in_window(state(Tool::Rectangle), Mods::default(), keys, [100.0, 100.0], [160.0, 130.0]);
            let l = s.active_layer().unwrap();
            assert_eq!((l.shape.x, l.shape.y, l.shape.w, l.shape.h), want, "{keys:?}");
        }
    }

    #[test]
    fn shift_and_alt_change_the_crop_frame() {
        for (keys, want) in [(Mods::default(), [160, 200]), (SHIFT, [200, 150]), (ALT, [40, 160])] {
            let mut s = state(Tool::Crop);
            // The handle at the lower right corner of the canvas. With Shift, the larger change of the two sides decides.
            let to = if keys == SHIFT { [200.0, 100.0] } else { [160.0, 200.0] };
            let to = if keys == ALT { [180.0, 200.0] } else { to };
            with_keys(&mut s, keys, 1, &[[320.0, 240.0], to]);
            assert!(confirm(&mut s));
            assert_eq!(s.doc_size(), want, "{keys:?}");
        }
    }

    #[test]
    fn the_keys_of_the_pen() {
        let mut s = state(Tool::Pen);
        let paths = s.session().paths.len();
        simulate(&mut s, &[[50.0, 50.0]]);
        // Shift: the next point is on a horizontal line.
        with_keys(&mut s, SHIFT, 1, &[[120.0, 58.0]]);
        // A drag makes two handles.
        with_keys(&mut s, Mods::default(), 1, &[[120.0, 150.0], [150.0, 150.0]]);
        let path = |s: &AppState| s.session().paths[paths].clone();
        let n = path(&s).nodes;
        assert_eq!((n.len(), n[1].y), (3, 50.0));
        assert!(n[2].out_dx > 20.0 && n[2].in_dx < -20.0);
        // Ctrl: direct selection of the first point, without a new point.
        with_keys(&mut s, CTRL, 1, &[[50.0, 50.0], [60.0, 80.0]]);
        let n = path(&s).nodes;
        assert_eq!((n.len(), n[0].x, n[0].y), (3, 60.0, 80.0));
        // Alt on a point removes its handles.
        with_keys(&mut s, ALT, 1, &[[120.0, 150.0]]);
        assert_eq!((path(&s).nodes[2].out_dx, path(&s).nodes[2].in_dx), (0.0, 0.0));
        // A double press ends the path. The next press starts a new one.
        with_keys(&mut s, Mods::default(), 2, &[[200.0, 200.0]]);
        assert_eq!(path(&s).nodes.len(), 3);
        simulate(&mut s, &[[250.0, 20.0]]);
        assert_eq!(s.session().paths.len(), paths + 2);
    }

    #[test]
    fn alt_during_the_drag_moves_only_one_handle_of_a_new_point() {
        let handles = |later| {
            let s = in_window(state(Tool::Pen), Mods::default(), later, [120.0, 150.0], [150.0, 150.0]);
            let n = &s.session().paths.last().unwrap().nodes[0];
            (n.in_dx.round(), n.out_dx.round())
        };
        assert_eq!((handles(Mods::default()), handles(ALT)), ((-30.0, 30.0), (0.0, 30.0)));
    }

    #[test]
    fn shift_paints_a_straight_line_from_the_last_stroke() {
        let mut s = state(Tool::Pencil);
        s.tools.paint.pressure_size = false;
        let dark = |s: &AppState, x: u32, y: u32| s.flat().get_pixel(x, y).r < 100;
        simulate(&mut s, &[[20.0, 20.0], [30.0, 20.0]]);
        let steps = s.session().past.len();
        with_keys(&mut s, SHIFT, 1, &[[30.0, 220.0]]);
        assert!((25..215).step_by(10).all(|y| dark(&s, 30, y)), "the line has no gap");
        assert_eq!(s.session().past.len(), steps + 1);
        // Without Shift there is no line.
        simulate(&mut s, &[[300.0, 220.0]]);
        assert!(!dark(&s, 160, 220));
    }

    #[test]
    fn alt_takes_a_color_and_paints_nothing() {
        for tool in [Tool::Brush, Tool::Pencil, Tool::Gradient] {
            let before = pixels(&state(tool));
            let s = in_window(state(tool), ALT, ALT, [150.0, 120.0], [152.0, 122.0]);
            let c = s.session().foreground;
            assert_eq!((c.r, c.g, c.b), (200, 40, 40), "{tool:?}");
            assert!(pixels(&s) == before, "{tool:?}");
        }
        let mut s = state(Tool::Eyedropper);
        with_keys(&mut s, ALT, 1, &[[150.0, 120.0]]);
        let (f, b) = (s.session().foreground, s.session().background);
        assert_eq!(((f.r, f.g), (b.r, b.g)), ((0, 60), (200, 40)));
    }

    #[test]
    fn alt_sets_the_source_of_the_clone_stamp() {
        let mut s = state(Tool::CloneStamp);
        with_keys(&mut s, ALT, 1, &[[150.0, 120.0]]);
        assert_eq!(s.tools.stamp.source, Some([150.0, 120.0]));
        let before = pixels(&s);
        simulate(&mut s, &[[40.0, 40.0], [44.0, 40.0]]);
        assert_eq!(s.flat().get_pixel(40, 40).g, 40, "a copy of the red square");
        with_keys(&mut s, ALT, 1, &[[10.0, 200.0]]);
        assert_eq!((s.tools.stamp.source, s.tools.stamp.offset), (Some([10.0, 200.0]), None));
        s.cmd("edit.undo");
        assert!(pixels(&s) == before, "a new source makes no undo step");
    }

    #[test]
    fn alt_changes_dodge_to_burn_and_back() {
        let light = |tool, keys| {
            let mut s = state(tool);
            with_keys(&mut s, keys, 1, &[[130.0, 120.0], [150.0, 120.0], [170.0, 120.0]]);
            let c = s.flat().get_pixel(150, 120);
            c.r as i32 + c.g as i32 + c.b as i32
        };
        let none = Mods::default();
        assert!(light(Tool::Dodge, none) > 280 && light(Tool::Dodge, ALT) < 280);
        assert!(light(Tool::Burn, none) < 280 && light(Tool::Burn, ALT) > 280);
    }

    #[test]
    fn alt_keeps_the_center_of_a_free_transform_and_a_double_press_confirms() {
        let mut s = state(Tool::Move);
        crate::dialogs::transform::open(&mut s);
        let mut s = in_window(s, ALT, ALT, [320.0, 240.0], [300.0, 225.0]);
        assert!(s.dialog.is_some(), "one press does not confirm");
        // The double of the framework has no double press, so this part has no window.
        let (doc, xf) = ([100.0, 80.0], s.xform());
        let at = xf.to_stage(doc);
        s.tools.keys = Keys::new(Mods::default(), 2);
        for phase in [Phase::Down, Phase::Up] {
            let e = StageInput {
                doc,
                at,
                last: doc,
                start: doc,
                start_at: at,
                phase,
                moved: false,
                cancelled: false,
                pen: Pen::default(),
                time: Instant::now(),
                xf,
            };
            let mut d = s.dialog.take().unwrap();
            assert!(d.stage_input(&mut s, &e));
            s.dialog = Some(d);
        }
        assert!(std::mem::take(&mut s.tools.confirm_dialog));
        assert!(s.confirm_dialog());
        let doc = &s.session().doc;
        let r = crate::layers::bounds(doc, doc.layers[0].id).unwrap();
        assert!((r.center()[0] - 160.0).abs() <= 1.0 && (r.center()[1] - 120.0).abs() <= 1.0 && (r.w - 280.0).abs() <= 2.0, "{r:?}");
    }

    #[test]
    fn alt_zooms_out_and_a_double_press_of_the_hand_fits_the_picture() {
        let zoom = |keys| {
            let s = state(Tool::Zoom);
            let before = s.doc_view().zoom;
            let s = in_window(s, keys, keys, [150.0, 120.0], [150.0, 120.0]);
            (before, s.doc_view().zoom)
        };
        let ((a, larger), (b, smaller)) = (zoom(Mods::default()), zoom(ALT));
        assert!(larger > a && smaller < b, "{larger} {smaller}");
        let mut s = state(Tool::Hand);
        s.change_view(|v, stage, _| v.zoom_at(9.0, [10.0, 10.0], stage));
        with_keys(&mut s, Mods::default(), 2, &[[20.0, 20.0]]);
        assert!(s.doc_view().fit == crate::geometry::Fit::Screen);
    }
}
