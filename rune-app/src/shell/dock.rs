//! The dock at the right side: one upper panel, the layers below it, and the rail that selects the upper panel.

use rune::{El, col, el, row, text};

use super::TIMELINE_H;
use crate::app::AppState;
use crate::geometry::Rect;
use crate::panels::{Lower, Panel};
use crate::ui::tokens::*;
use crate::ui::{Look, Ui};

/// The height of the upper panel with its header.
pub fn upper_height(h: f32) -> f32 {
    size::DOCK_TOP_H.min(h * 0.5).round()
}

pub fn view(ui: &Ui, r: Rect) -> El {
    let (s, t) = (ui.s, ui.t);
    let w = r.w - 1.0;
    let mut out = col().w(r.w).h(r.h).fill(t.panel).border_sides([0.0, 0.0, 0.0, 1.0], t.line).hit();
    let mut room = r.h;
    if let Some(p) = s.panel {
        let h = upper_height(r.h);
        room -= h + 1.0;
        let body = col()
            .key(format!("panel-{}", p.name()))
            .w(w)
            .h(h - size::HEADER_H)
            .px(size::PAD)
            .scroll(crate::ui::kit::scroll())
            .child(col().w(crate::panels::W).child(p.view(ui)).child(ui.gap(12.0)));
        out = out
            .child(el().w(w).h(h).child(col().w(w).child(ui.panel_header(p.name(), p.header(ui).unwrap_or_else(el))).child(body)))
            .child(el().w(w).h(1.0).fill(t.line));
    }
    let mut names = row().h(size::HEADER_H).gap(14.0).items_center();
    for l in Lower::ALL {
        let l = *l;
        let on = l == s.lower;
        names = names.child(
            row()
                .key(format!("lower-{}", l.name()))
                .role("tab")
                .h(size::HEADER_H)
                .items_center()
                .hit()
                .on_press(move |st: &mut AppState| st.show_lower(l))
                .child(text(l.name()).font(TY_MED).color(if on { t.text } else { t.text3 })),
        );
    }
    let header =
        row().w(w).h(size::HEADER_H).px(size::PAD).items_center().justify_between().child(names).child(s.lower.header(ui).unwrap_or_else(el));
    // The lower panels have their own scroll area and a fixed footer, so they get the complete space.
    out.child(col().w(w).h(room).child(header).child(el().w(w).h(room - size::HEADER_H).child(s.lower.view(ui))))
}

pub fn rail(ui: &Ui, r: Rect) -> El {
    let (s, t) = (ui.s, ui.t);
    let group = |bottom: bool| {
        Panel::ALL.iter().filter(|p| p.at_bottom() == bottom).fold(col().w(r.w - 1.0).gap(4.0).items_center(), |c, p| {
            let p = *p;
            let on = if p == Panel::Timeline { s.timeline_open } else { s.panel == Some(p) };
            c.child(ui.icon_btn(format!("rail-{}", p.name()), p.icon(), p.name(), Look::on(on)).on_press(move |st: &mut AppState| st.toggle_panel(p)))
        })
    };
    col()
        .w(r.w)
        .h(r.h)
        .py(8.0)
        .justify_between()
        .fill(t.chrome)
        .border_sides([0.0, 0.0, 0.0, 1.0], t.line)
        .hit()
        .child(group(false))
        .child(group(true))
}

pub fn timeline(ui: &Ui) -> El {
    el().w_full().h(TIMELINE_H).fill(ui.t.panel).border_sides([1.0, 0.0, 0.0, 0.0], ui.t.line).hit().child(Panel::Timeline.view(ui))
}
