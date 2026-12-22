//! The top bar: menus, undo, command search, workspace layouts and export.

use rune::{El, col, el, row, text};

use super::menus;
use crate::app::AppState;
use crate::commands;
use crate::geometry::Rect;
use crate::keymap;
use crate::panels::{Lower, Panel};
use crate::tools::Tool;
use crate::ui::tokens::*;
use crate::ui::{Button, Look, Ui, icons, measure};

const SEARCH_W: f32 = 220.0;
const LAYOUTS: &str = "layouts";

/// A layout sets the panels and the tool for one kind of work.
struct Layout {
    name: &'static str,
    panel: Panel,
    timeline: bool,
    tool: Option<Tool>,
}

const LIST: [Layout; 5] = [
    Layout { name: "Essentials", panel: Panel::Properties, timeline: false, tool: None },
    Layout { name: "Painting", panel: Panel::Brushes, timeline: false, tool: Some(Tool::Brush) },
    Layout { name: "Photography", panel: Panel::Adjustments, timeline: false, tool: Some(Tool::Move) },
    Layout { name: "Motion", panel: Panel::Properties, timeline: true, tool: Some(Tool::Move) },
    Layout { name: "3D", panel: Panel::Scene, timeline: false, tool: Some(Tool::Scene) },
];

impl AppState {
    fn use_layout(&mut self, i: usize) {
        let l = &LIST[i];
        self.commit_typing();
        self.panel = Some(l.panel);
        self.lower = Lower::Layers;
        self.timeline_open = l.timeline;
        if let Some(t) = l.tool {
            self.set_tool(t);
        }
    }

    /// The layout that has the same panels, or the first one.
    fn layout(&self) -> usize {
        LIST.iter().position(|l| self.panel == Some(l.panel) && self.timeline_open == l.timeline).unwrap_or(0)
    }
}

fn logo(ui: &Ui) -> El {
    let t = ui.t;
    row().size(20.0, 20.0).radius(6.0).center().fill(t.primary).child(text("R").font(TY_SEMI).color(t.on_primary))
}

pub fn view(ui: &Ui, r: Rect) -> El {
    let (s, t) = (ui.s, ui.t);
    let mut left = row().h_full().gap(12.0).items_center().child(logo(ui)).child(menus::bar(ui));
    if s.home {
        left = left.child(el());
    }
    let search = row()
        .key("search")
        .role("button")
        .w(SEARCH_W)
        .h(size::BUTTON_H)
        .px(10.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .justify_between()
        .fill(t.control)
        .hover(t.control_hover)
        .hit()
        .on_press(|st: &mut AppState| {
            st.cmd("edit.search");
        })
        .child(row().gap(8.0).items_center().child(ui.icon(&icons::SEARCH, 14.0, t.text3)).child(ui.text("Search commands", TY, t.text3)))
        .child(ui.text(keymap::shortcut("edit.search").unwrap_or_default(), TY_SMALL, t.text3));
    let step = |key: &str, ic, name: &str, id: &'static str| {
        let on = commands::enabled(s, id);
        let help = keymap::shortcut(id).map_or(name.to_string(), |k| format!("{name} ({k})"));
        let b = ui.icon_btn(key, ic, &help, Look::enabled(on));
        if on {
            b.on_press(move |st: &mut AppState| {
                st.cmd(id);
            })
        } else {
            b
        }
    };
    let export = ui.btn_look("export", "Export", Button::Primary, Look::enabled(!s.home));
    let export = if s.home {
        export
    } else {
        export.on_press(|st: &mut AppState| {
            st.cmd("file.export.exportAs");
        })
    };
    let mut right = row().h_full().gap(8.0).items_center();
    if !s.home {
        right = right.child(step("undo", &icons::UNDO, "Undo", "edit.undo")).child(step("redo", &icons::REDO, "Redo", "edit.redo"));
    }
    right = right.child(search);
    if !s.home {
        right = right.child(layouts(ui, r));
    }
    right = right.child(export);
    row()
        .w(r.w)
        .h(r.h)
        .pt(0.0)
        .px(12.0)
        .items_center()
        .justify_between()
        .fill(t.chrome)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.line)
        .child(left)
        .child(right)
}

fn layouts(ui: &Ui, r: Rect) -> El {
    let t = ui.t;
    let name = LIST[ui.s.layout()].name;
    let w = (measure::ty(name) + 34.0).ceil();
    let open = ui.is_open(LAYOUTS);
    if open {
        let list = LIST.iter().enumerate().fold(col().w(170.0), |c, (i, l)| {
            c.child(ui.check_row(format!("layout-{i}"), l.name, i == ui.s.layout(), 170.0).on_press(move |st: &mut AppState| {
                st.controls.open_select = None;
                st.use_layout(i);
            }))
        });
        let export_w = Ui::btn_w("Export");
        let x = r.w - 12.0 - export_w - 8.0 - w;
        ui.popover("layouts-list", [x, r.h - 4.0], [180.0, LIST.len() as f32 * size::MENU_ROW_H + 12.0], list, |st| st.controls.open_select = None);
    }
    row()
        .key(LAYOUTS)
        .role("button")
        .help("Panel layout")
        .w(w)
        .h(size::BUTTON_H)
        .px(8.0)
        .gap(4.0)
        .radius(size::R_BUTTON)
        .items_center()
        .fill(if open { t.press } else { rune::Color::TRANSPARENT })
        .hover(t.hover)
        .hit()
        .on_press(move |st: &mut AppState| st.controls.open_select = (!open).then(|| LAYOUTS.to_string()))
        .child(ui.text(name, TY, t.text2))
        .child(ui.icon(&icons::CHEVRON_DOWN, 14.0, t.text3))
}
