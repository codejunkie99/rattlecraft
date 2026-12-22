//! The tool rail at the left side and the options of the active tool.

use rune::{Color, El, col, el, row, text};

use super::frame;
use crate::app::AppState;
use crate::dialogs::Place;
use crate::dialogs::color_picker::{self, Target};
use crate::geometry::Rect;
use crate::tools::{self, GROUPS, Group, RAIL_GAPS, Tool};
use crate::ui::kit::alpha;
use crate::ui::tokens::*;
use crate::ui::{Bar, Ui, measure, motion};

const COLORS_H: f32 = 56.0;

/// Height of a tool button and of a gap. The buttons get smaller in a low window, so that all groups stay visible.
fn heights(h: f32) -> (f32, f32) {
    let room = h - 16.0 - COLORS_H;
    let n = GROUPS.len() as f32;
    let gap = if room > n * 28.0 + RAIL_GAPS.len() as f32 * 8.0 { 8.0 } else { 2.0 };
    (((room - RAIL_GAPS.len() as f32 * gap) / n).clamp(20.0, 32.0), gap)
}

fn flyout_key(g: Group) -> String {
    format!("tools-{}", g.index())
}

pub fn view(ui: &Ui, r: Rect) -> El {
    let (s, t) = (ui.s, ui.t);
    let (step, gap) = heights(r.h);
    let mut list = col().w(r.w - 1.0).pt(8.0).items_center();
    let mut y = r.y + 8.0;
    for (group, tools) in GROUPS {
        if RAIL_GAPS.contains(group) {
            list = list.child(ui.gap(gap));
            y += gap;
        }
        let tool = s.tools.shown(*group);
        let on = s.tools.tool.group() == *group;
        let key = flyout_key(*group);
        let open = ui.is_open(&key);
        if open {
            flyout(ui, tools, r, y - 5.0);
        }
        list = list.child(row().h(step).items_center().child(button(ui, tool, on, tools.len() > 1, open, key, step)));
        y += step;
    }
    let s2 = s.session();
    let c = |c: rattlecraft_engine::color::Rgba8| rgb(c.r, c.g, c.b);
    let colors = el()
        .size(r.w - 1.0, COLORS_H)
        .child(chip(ui, "bg-color", "Background color", c(s2.background), [17.0, 19.0], Target::Background))
        .child(chip(ui, "fg-color", "Foreground color", c(s2.foreground), [6.0, 8.0], Target::Foreground));
    col().w(r.w).h(r.h).justify_between().fill(t.chrome).border_sides([0.0, 1.0, 0.0, 0.0], t.line).hit().child(list).child(colors)
}

fn chip(ui: &Ui, key: &str, name: &str, c: Color, at: [f32; 2], target: Target) -> El {
    // A ring in the color of the rail separates the two colors.
    row()
        .key(key.to_string())
        .role("button")
        .help(name.to_string())
        .absolute(at[0], at[1])
        .size(24.0, 24.0)
        .radius(7.0)
        .center()
        .fill(ui.t.chrome)
        .hit()
        .on_press(move |st: &mut AppState| color_picker::open(st, target.clone()))
        .child(el().size(20.0, 20.0).radius(5.0).fill(c).border(1.0, ui.t.line_strong))
}

fn button(ui: &Ui, tool: Tool, on: bool, many: bool, open: bool, key: String, step: f32) -> El {
    let t = ui.t;
    let help = if tool.key().is_empty() { tool.name().to_string() } else { format!("{} ({})", tool.name(), tool.key().to_uppercase()) };
    let mut b = row()
        .key(format!("tool-{tool:?}"))
        .role("button")
        .help(help)
        .size(32.0, (step - 2.0).min(30.0))
        .radius(7.0)
        .center()
        .fill(if on {
            t.selection
        } else if open {
            t.press
        } else {
            Color::TRANSPARENT
        })
        .hover(if on { t.selection } else { t.hover })
        .hit()
        .on_press(move |st: &mut AppState| {
            // The first press selects the tool. A press on the active tool shows the other tools of the group.
            if on && many {
                st.controls.open_select = (!open).then(|| key.clone());
            } else {
                st.controls.open_select = None;
                st.set_tool(tool);
            }
        })
        .child(rune::icon(tool.icon(), 16.0).color(if on { t.accent_text } else { t.text2 }));
    if many {
        let mark = if on { t.accent_text } else { t.text3 };
        let y = (step - 2.0).min(30.0) - 5.0;
        // A small corner made from three lines.
        for i in 0..3 {
            let n = i as f32;
            b = b.child(el().absolute(27.0 - n, y - 2.0 + n).size(1.0 + n, 1.0).fill(alpha(mark, 0.9)));
        }
    }
    b
}

/// The tools of a group beside the rail. A press outside closes the list, but the rail stays free: one press selects another
/// tool while the list is open.
fn flyout(ui: &Ui, tools: &'static [Tool], rail: Rect, y: f32) {
    let t = ui.t;
    let w = tools.iter().map(|x| measure::ty(x.name())).fold(120.0, f32::max).ceil() + 74.0;
    let mut list = col().w(w - 10.0);
    for tool in tools {
        let tool = *tool;
        let on = ui.s.tools.tool == tool;
        list = list.child(
            row()
                .key(format!("pick-{tool:?}"))
                .role("menuitem")
                .w(w - 10.0)
                .h(28.0)
                .px(8.0)
                .gap(10.0)
                .radius(size::R_FIELD)
                .items_center()
                .fill(if on { t.selection } else { Color::TRANSPARENT })
                .hover(t.press)
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.controls.open_select = None;
                    st.set_tool(tool);
                })
                .child(rune::icon(tool.icon(), 16.0).color(if on { t.accent_text } else { t.text2 }))
                .child(text(tool.name()).font(TY).color(t.text))
                .child(ui.spacer())
                .child(text(tool.key().to_uppercase()).font(TY_SMALL).color(t.text3)),
        );
    }
    let h = tools.len() as f32 * 28.0 + 12.0;
    let y = y.min(ui.win[1] - h - 12.0);
    let x = rail.right();
    let outside = |key: &str, at: [f32; 2], dim: [f32; 2]| {
        el().key(key.to_string())
            .absolute(at[0], at[1])
            .size(dim[0], dim[1])
            .hit()
            .on_press(|st: &mut AppState| st.controls.open_select = None)
    };
    ui.overlay(outside("tool-flyout-above", [0.0, 0.0], [x, rail.y]));
    ui.overlay(outside("tool-flyout-below", [0.0, rail.bottom()], [x, (ui.win[1] - rail.bottom()).max(0.0)]));
    let layer = motion::layer(outside("tool-flyout-layer", [x, 0.0], [ui.win[0] - x, ui.win[1]]));
    ui.overlay(layer.child(ui.card("tool-flyout", [4.0, y], [w, h], 5.0, list)));
}

/// The options bar: the controls of the active tool, or of a dialog that works in the bar.
pub fn options(ui: &Ui, r: Rect) -> El {
    let t = ui.t;
    let place = ui.s.dialog.as_ref().map(|d| d.place(ui.s));
    let content = if let (Some(Place::Bar), Some(d)) = (place, ui.s.dialog.as_deref()) {
        frame::bar(ui, r, d)
    } else if let (Some(Place::Workspace { .. }), Some(d)) = (place, ui.s.dialog.as_deref()) {
        d.bar(ui, Bar::new(ui, [r.x + 12.0, r.y], [r.w - 24.0, r.h - 1.0]))
    } else {
        let bar = Bar::new(ui, [r.x + 12.0, r.y], [r.w - 24.0, r.h - 1.0]);
        // A modal dialog or an inspector uses the stage. The options of the tool have no effect then.
        let tool = if ui.s.dialog.is_some() && !matches!(ui.s.tools.tool, Tool::Hand | Tool::Zoom) { Tool::Hand } else { ui.s.tools.tool };
        tools::options(ui, tool, bar.title(tool.icon(), tool.name()).sep())
    };
    row().w(r.w).h(r.h).px(12.0).items_center().fill(t.chrome).border_sides([0.0, 0.0, 1.0, 0.0], t.line).hit().child(content)
}
