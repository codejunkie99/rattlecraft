//! The start screen: new document, open a file, recent files.

use rattlecraft_engine::session::StudioSession;
use rune::{El, Tx, col, el, row, text};

use crate::app::AppState;
use crate::geometry::Rect;
use crate::ui::tokens::*;
use crate::ui::{Button, Ui, icons, measure};

const W: f32 = 640.0;

pub fn view(ui: &Ui, area: Rect) -> El {
    let t = ui.t;
    let mut c = col().w(W).gap(8.0);
    c = c
        .child(row().h(28.0).items_center().child(text("RattleCraft").font(TY_HEAD).color(t.text)))
        .child(
            row()
                .gap(8.0)
                .child(ui.btn("home-new", "New document", Button::Primary).on_press(|st: &mut AppState| {
                    st.cmd("file.new");
                }))
                .child(ui.btn("home-open", "Open…", Button::Secondary).on_press(|st: &mut AppState, tx: &mut Tx| {
                    st.cmd_tx("file.open", tx);
                }))
                .child(ui.btn("home-sample", "Open sample picture", Button::Quiet).on_press(|st: &mut AppState| st.add_doc(StudioSession::new_showcase_doc()))),
        )
        .child(ui.gap(16.0))
        .child(ui.section("Recent files"));
    if ui.s.recent.is_empty() {
        c = c.child(ui.hint("Files that you open or save are listed here."));
    }
    for (i, p) in ui.s.recent.iter().take(8).enumerate() {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let folder = p.parent().map(|d| d.display().to_string()).unwrap_or_default();
        let path = p.clone();
        c = c.child(
            row()
                .key(format!("recent-{i}"))
                .role("button")
                .w(W)
                .h(36.0)
                .px(8.0)
                .gap(10.0)
                .radius(size::R_BUTTON)
                .items_center()
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.open_file(&path);
                })
                .child(ui.icon(&icons::IMAGE, 16.0, t.text3))
                .child(text(measure::fit(&name, 240.0, 12.0, 450.0)).font(TY).color(t.text))
                .child(ui.spacer())
                .child(text(measure::fit(&folder, 300.0, 11.0, 450.0)).font(TY_SMALL).color(t.text3)),
        );
    }
    el().absolute(area.x, area.y).size(area.w, area.h).child(el().absolute(((area.w - W) * 0.5).round(), (area.h * 0.18).round()).w(W).child(c))
}
