//! The window: bars, panels, stage and dialogs.
//!
//! All areas are rectangles that [`areas`] calculates from the window size. Handlers use the same function, so that they
//! know where the stage is.

use rune::{Cx, El, el};
use rune_kit::Kit;

use crate::app::AppState;
use crate::dialogs::Place;
use crate::geometry::Rect;
use crate::ui::Ui;
use crate::ui::tokens::size;

pub mod dock;
pub mod frame;
pub mod home;
pub mod menus;
pub mod stage;
pub mod statusbar;
pub mod tabs;
pub mod taskbar;
pub mod titlebar;
pub mod toolbar;

pub use menus::MenuState;

/// Height of the timeline below the stage.
pub const TIMELINE_H: f32 = 232.0;

/// The areas of the window in window coordinates. An area that is not visible has the size zero.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Areas {
    pub title: Rect,
    pub options: Rect,
    pub tabs: Rect,
    pub tools: Rect,
    /// The place of the picture, without the rulers.
    pub stage: Rect,
    /// The complete dock, or the workspace that replaces it.
    pub dock: Rect,
    /// The content of the lower panel, below its header.
    pub lower: Rect,
    pub rail: Rect,
    pub timeline: Rect,
    pub status: Rect,
}

pub fn areas(s: &AppState) -> Areas {
    let [w, h] = s.win.get();
    let mut a = Areas::default();
    if s.view.clean && !s.home {
        a.stage = Rect::new(0.0, 0.0, w, h);
        return a;
    }
    a.title = Rect::new(0.0, 0.0, w, size::TITLE_H);
    if s.home {
        a.stage = Rect::new(0.0, size::TITLE_H, w, h - size::TITLE_H);
        return a;
    }
    a.options = Rect::new(0.0, size::TITLE_H, w, size::OPTIONS_H);
    let top = size::TITLE_H + size::OPTIONS_H;
    a.status = Rect::new(0.0, h - size::STATUS_H, w, size::STATUS_H);
    let main_h = h - top - size::STATUS_H;
    a.tools = Rect::new(0.0, top, size::TOOLS_W, main_h);
    let side = match s.workspace.get() {
        Some(side) => {
            a.dock = Rect::new(w - side, top, side, main_h);
            side
        }
        None => {
            a.rail = Rect::new(w - size::RAIL_W, top, size::RAIL_W, main_h);
            a.dock = Rect::new(a.rail.x - size::DOCK_W, top, size::DOCK_W, main_h);
            let upper = if s.panel.is_some() { dock::upper_height(main_h) + 1.0 } else { 0.0 };
            a.lower = Rect::new(a.dock.x + 1.0, top + upper + size::HEADER_H, size::DOCK_W - 1.0, main_h - upper - size::HEADER_H);
            size::RAIL_W + size::DOCK_W
        }
    };
    let center = w - size::TOOLS_W - side;
    a.tabs = Rect::new(size::TOOLS_W, top, center, size::TABS_H);
    let below = if s.timeline_open { TIMELINE_H } else { 0.0 };
    a.timeline = Rect::new(size::TOOLS_W, a.status.y - below, center, below);
    let ruler = if s.view.rulers { size::RULER } else { 0.0 };
    let stage_y = a.tabs.bottom() + ruler;
    a.stage = Rect::new(size::TOOLS_W + ruler, stage_y, (center - ruler).max(1.0), (a.timeline.y - stage_y).max(1.0));
    a
}

pub fn stage_rect(s: &AppState) -> Rect {
    areas(s).stage
}

/// Puts an element at an area.
pub fn at(r: Rect, e: El) -> El {
    el().absolute(r.x, r.y).size(r.w, r.h).child(e)
}

pub fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let (w, h) = cx.window_size();
    s.win.set([w, h]);
    let place = s.dialog.as_ref().map(|d| d.place(s));
    s.workspace.set(match place {
        Some(Place::Workspace { w }) => Some(w),
        _ => None,
    });
    let kit = Kit::neutral(s.palette.theme().dark);
    // The setting of the system stays valid while ours is off.
    if s.settings.reduce_motion {
        cx.reduced_motion(true);
    }
    let mut ui = Ui::new(s, &kit, [w, h]);
    ui.moves = !s.settings.reduce_motion && !cx.is_reduced_motion() && cx.window_focused();
    let a = areas(s);
    let mut root = el().key("root").w_full().h_full().fill(ui.t.stage).on_drop_files(|st: &mut AppState, files: &[std::path::PathBuf], _| {
        crate::transfer::drop_files(st, files, crate::transfer::Target::Tabs);
    });

    if s.home {
        root = root.child(home::view(&ui, a.stage));
    } else {
        // The stage is first, so that the bars cover lines that go over its edge.
        root = root.child(stage::view(&ui, &a));
        if !s.view.clean {
            root = root.child(at(a.tabs, tabs::view(&ui, a.tabs))).child(at(a.tools, toolbar::view(&ui, a.tools)));
            if a.timeline.h > 0.0 {
                root = root.child(at(a.timeline, dock::timeline(&ui)));
            }
            root = root.child(match place {
                Some(Place::Workspace { .. }) => frame::workspace(&ui, a.dock),
                _ => at(a.dock, dock::view(&ui, a.dock)),
            });
            if a.rail.w > 0.0 {
                root = root.child(at(a.rail, dock::rail(&ui, a.rail)));
            }
            root = root.child(at(a.options, toolbar::options(&ui, a.options))).child(at(a.status, statusbar::view(&ui, a.status)));
        }
    }
    if a.title.h > 0.0 {
        root = root.child(at(a.title, titlebar::view(&ui, a.title)));
    }
    if let Some(e) = frame::view(&ui, &a) {
        root = root.child(e);
    }
    // The messages are above the dialogs and below the menus, because a person uses an open menu now.
    if let Some(e) = statusbar::toasts(&ui, &a) {
        root = root.child(e);
    }
    if let Some(e) = menus::view(&ui) {
        root = root.child(e);
    }
    for e in ui.take_overlays() {
        root = root.child(e);
    }
    root
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::Panel;

    #[test]
    fn the_areas_fill_the_window_without_overlap() {
        let s = AppState::new(true);
        for (win, rulers, timeline, panel) in [
            ([1440.0, 900.0], false, false, Some(Panel::Properties)),
            ([1080.0, 680.0], true, true, None),
            ([2560.0, 1440.0], true, false, Some(Panel::Color)),
        ] {
            let mut s2 = AppState::new(true);
            s2.view.rulers = rulers;
            s2.timeline_open = timeline;
            s2.panel = panel;
            s2.win.set(win);
            let a = areas(&s2);
            let list = [a.title, a.options, a.tabs, a.tools, a.stage, a.dock, a.rail, a.timeline, a.status];
            for (i, r) in list.iter().enumerate() {
                assert!(r.x >= 0.0 && r.y >= 0.0 && r.right() <= win[0] + 0.01 && r.bottom() <= win[1] + 0.01, "{r:?}");
                for o in &list[i + 1..] {
                    assert!(r.w * r.h * o.w * o.h == 0.0 || r.intersect(o).is_none(), "{r:?} {o:?}");
                }
            }
            let ruler = if rulers { size::RULER } else { 0.0 };
            let used: f32 = list.iter().map(|r| r.w * r.h).sum::<f32>() + ruler * (a.stage.w + a.stage.h + ruler);
            assert!((used - win[0] * win[1]).abs() < 1.0, "{used}");
        }
        assert!(areas(&s).stage.w > 600.0);
    }
}
