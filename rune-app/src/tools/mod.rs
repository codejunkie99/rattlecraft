//! Tools: what a drag on the stage does, the controls in the options bar, and the lines that a tool draws on the picture.
//!
//! Each family module has the same functions:
//! - `input`: one event of a drag on the stage.
//! - `options`: the controls for the options bar, from left to right.
//! - `overlay`: lines and handles above the picture.
//! - `confirm` and `cancel`: the Enter key and the Escape key. The result tells if there was something to do.

use rune::time::Instant;

use rune::{Drag, El, Mods, Phase, Shape, Tx};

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
            /// The modifier keys that are down at the last event of the stage.
            pub mods: Mods,
            $(pub $module: $module::State,)+
        }

        impl Default for ToolState {
            fn default() -> Self {
                Self { tool: Tool::Move, last: [None; GROUPS.len()], gesture: None, mods: Mods::default(), $($module: Default::default(),)+ }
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
            let tool = st.tools.tool;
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

impl ToolState {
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
    st.tools.mods = tx.mods();
    if d.phase == Phase::Down {
        st.commit_typing();
        st.controls.open_select = None;
        st.tools.gesture = Some(Gesture { tool: st.tools.tool, start: doc, start_at: at, last: doc, moved: false });
    }
    let Some(mut g) = st.tools.gesture else { return };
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
        st.tools.gesture = None;
        st.touch();
        st.autosave_if_due();
    }
    st.flush(tx);
}

/// Runs the active tool along positions of the document: press at the first one, release at the last one. Scenes and tests
/// use it, because only the framework can make a drag event.
pub fn simulate(st: &mut AppState, points: &[[f32; 2]]) {
    play(st, points, |_| {});
}

/// The same as [`simulate`]. `frame` runs after each event, as the window draws a frame after an event.
fn play(st: &mut AppState, points: &[[f32; 2]], mut frame: impl FnMut(&AppState)) {
    let (Some(&start), Some(&end)) = (points.first(), points.last()) else { return };
    let (tool, xf) = (st.tools.tool, st.xform());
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
        let e = StageInput { doc, at, last: g.last, start, start_at, phase, moved: g.moved, cancelled: false, pen: Pen::default(), time: Instant::now(), xf };
        g.last = doc;
        input_for(st, tool, &e);
        frame(st);
    }
    st.tools.gesture = None;
    st.touch();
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
}
