//! Tools: what a drag on the stage does, the controls in the options bar, and the lines that a tool draws on the picture.
//!
//! Each family module has the same functions:
//! - `input`: one event of a drag on the stage.
//! - `options`: the controls for the options bar, from left to right.
//! - `overlay`: lines and handles above the picture.
//! - `confirm` and `cancel`: the Enter key and the Escape key. The result tells if there was something to do.

use std::time::Instant;

use rune::{Drag, El, Phase, Shape, Tx};

use crate::app::AppState;
use crate::geometry::ViewXform;
use crate::ui::{Bar, Ui};

pub mod catalog;
pub mod handles;
pub mod input;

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
            $(pub $module: $module::State,)+
        }

        impl Default for ToolState {
            fn default() -> Self {
                Self { tool: Tool::Move, last: [None; GROUPS.len()], gesture: None, $($module: Default::default(),)+ }
            }
        }

        fn input_for(st: &mut AppState, tool: Tool, e: &StageInput) {
            match tool.group() { $($(Group::$group)|+ => $module::input(st, tool, e),)+ }
        }

        pub fn options(ui: &Ui, tool: Tool, bar: Bar) -> El {
            match tool.group() { $($(Group::$group)|+ => $module::options(ui, tool, bar),)+ }
        }

        pub fn overlay(ui: &Ui, tool: Tool, xf: &ViewXform, shape: Shape) -> Shape {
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
