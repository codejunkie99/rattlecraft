//! One tab for each open document.

use rune::{Color, El, el, row, text};

use crate::app::AppState;
use crate::geometry::Rect;
use crate::ui::tokens::*;
use crate::ui::{Look, Ui, icons, measure};

pub fn view(ui: &Ui, r: Rect) -> El {
    let (s, t) = (ui.s, ui.t);
    // All tabs stay visible: the names get shorter when there are many documents.
    let room = ((r.w - 44.0) / s.docs.len().max(1) as f32 - 78.0).clamp(24.0, 180.0);
    let mut out = row().w(r.w).h(r.h).px(8.0).gap(2.0).items_center().fill(t.chrome).border_sides([0.0, 0.0, 1.0, 0.0], t.line);
    for (i, d) in s.docs.iter().enumerate() {
        let on = i == s.active;
        let name = measure::fit(&d.session.title, room, 12.0, 450.0);
        let zoom = if on { s.doc_view().zoom_label() } else { String::new() };
        let mut tab = row()
            .key(format!("tab-{i}"))
            .role("tab")
            .help(d.session.path.as_ref().map_or_else(|| d.session.title.clone(), |p| p.display().to_string()))
            .h(24.0)
            .px(8.0)
            .gap(8.0)
            .radius(size::R_BUTTON)
            .items_center()
            .fill(if on { t.press } else { Color::TRANSPARENT })
            .hover(if on { t.press } else { t.hover })
            .hit()
            .on_press(move |st: &mut AppState| st.activate(i))
            .child(text(name).font(TY).color(if on { t.text } else { t.text3 }));
        if on {
            tab = tab.child(text(zoom).font(TY_SMALL).color(t.text3));
        }
        if d.session.dirty {
            tab = tab.child(row().size(8.0, 14.0).center().child(el().size(6.0, 6.0).radius(3.0).fill(t.text3)));
        }
        let close = row()
            .key(format!("tab-close-{i}"))
            .role("button")
            .help("Close")
            .size(16.0, 16.0)
            .radius(4.0)
            .center()
            .hover(t.press)
            .hit()
            .on_press(move |st: &mut AppState| {
                st.activate(i);
                crate::dialogs::close::ask(st);
            })
            .child(rune::icon(&icons::CLOSE, 12.0).color(t.text3));
        out = out.child(tab.child(close));
    }
    out.child(ui.icon_btn_sm("tab-new", &icons::PLUS, "New document", Look::Idle).on_press(|st: &mut AppState| {
        st.cmd("file.new");
    }))
}
