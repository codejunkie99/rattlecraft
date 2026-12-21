//! The frame around a dialog: title, content and buttons.

use rune::{Cursor, El, col, el, row, text};

use super::Areas;
use crate::app::AppState;
use crate::dialogs::{Dialog, Place};
use crate::geometry::Rect;
use crate::ui::kit::scroll;
use crate::ui::tokens::*;
use crate::ui::{Bar, Button, Look, Ui, icons, motion};

const PAD: f32 = 16.0;
const HEAD: f32 = 44.0;
const FOOT: f32 = 52.0;

fn head(ui: &Ui, d: &dyn Dialog, w: f32) -> El {
    row()
        .w(w)
        .h(HEAD)
        .px(PAD)
        .items_center()
        .justify_between()
        .child(text(d.title(ui.s)).font(TY_TITLE).color(ui.t.text))
        .child(ui.icon_btn_sm("dialog-close", &icons::CLOSE, "Close (Esc)", Look::Idle).on_press(|st: &mut AppState| {
            st.cancel_dialog();
        }))
}

fn buttons(ui: &Ui, d: &dyn Dialog) -> El {
    let ok = d.can_confirm(ui.s);
    let confirm = ui.btn_look("dialog-ok", d.confirm_label(), Button::Primary, Look::enabled(ok));
    row()
        .gap(8.0)
        .items_center()
        .child(ui.btn("dialog-cancel", "Cancel", Button::Secondary).on_press(|st: &mut AppState| {
            st.cancel_dialog();
        }))
        .child(if ok {
            confirm.on_press(|st: &mut AppState| {
                st.confirm_dialog();
            })
        } else {
            confirm
        })
}

fn foot(ui: &Ui, d: &dyn Dialog, w: f32) -> El {
    row()
        .w(w)
        .h(FOOT)
        .px(PAD)
        .items_center()
        .justify_between()
        .border_sides([1.0, 0.0, 0.0, 0.0], ui.t.line)
        .child(d.footer(ui).unwrap_or_else(el))
        .child(buttons(ui, d))
}

/// A raised window. A press on it does not reach the layer behind it.
fn window(ui: &Ui, r: Rect, content: El) -> El {
    let t = ui.t;
    el().key("dialog")
        .role("dialog")
        .absolute(r.x.round(), r.y.round())
        .size(r.w, r.h)
        .radius(size::R_DIALOG)
        .fill(t.raised)
        .border(1.0, t.line_strong)
        .shadow(18.0, 48.0, t.shadow)
        .cursor(Cursor::Default)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(content)
}

fn framed(ui: &Ui, d: &dyn Dialog, w: f32, h: f32) -> El {
    let content = el().key("dialog-body").w(w + 2.0 * PAD).h(h).px(PAD).scroll(scroll()).child(d.view(ui));
    col().w(w + 2.0 * PAD).child(head(ui, d, w + 2.0 * PAD)).child(content).child(ui.gap(12.0)).child(foot(ui, d, w + 2.0 * PAD))
}

/// Dialogs that are in front of the window. Workspaces and dialogs in the options bar have their own functions.
pub fn view(ui: &Ui, a: &Areas) -> Option<El> {
    let d = ui.s.dialog.as_deref()?;
    let [win_w, win_h] = ui.win;
    let outer = |w: f32, h: f32| (w + 2.0 * PAD, h + HEAD + 12.0 + FOOT);
    // A dialog that is higher than the window gets a scroll area.
    let fit = |h: f32, room: f32| h.min(room - HEAD - 12.0 - FOOT).max(80.0);
    let scrim = || {
        el().key("dialog-scrim")
            .absolute(0.0, 0.0)
            .size(win_w, win_h)
            .fill(ui.t.scrim)
            .cursor(Cursor::Default)
            .hit()
    };
    match d.place(ui.s) {
        Place::Modal { w, h } => {
            let h = fit(h, win_h - 32.0);
            let (fw, fh) = outer(w, h);
            let r = Rect::new((win_w - fw) * 0.5, ((win_h - fh) * 0.45).max(16.0), fw, fh);
            // A press beside a window with settings must not lose them, so the layer only takes the press.
            Some(motion::layer(scrim().on_press(|_: &mut AppState| {})).child(motion::surface(window(ui, r, framed(ui, d, w, h)))))
        }
        Place::Plain { w, h } => {
            let r = Rect::new((win_w - w) * 0.5, (win_h * 0.14).max(24.0), w, h.min(win_h * 0.8));
            let layer = scrim().on_press(|st: &mut AppState| {
                st.cancel_dialog();
            });
            let front = window(ui, r, d.view(ui));
            // The command search is a tool for the keyboard, so it appears at once.
            let still = (d as &dyn std::any::Any).is::<crate::dialogs::palette::Palette>();
            Some(if still { motion::still(layer).child(motion::still(front)) } else { motion::layer(layer).child(motion::surface(front)) })
        }
        Place::Inspector { w, h } => {
            let h = fit(h, a.stage.h - 24.0);
            let (fw, fh) = outer(w, h);
            Some(motion::surface(window(ui, Rect::new(a.stage.right() - fw - 12.0, a.stage.y + 12.0, fw, fh), framed(ui, d, w, h))))
        }
        Place::Workspace { .. } | Place::Bar => None,
    }
}

/// A dialog that replaces the dock.
pub fn workspace(ui: &Ui, r: Rect) -> El {
    let Some(d) = ui.s.dialog.as_deref() else { return el() };
    let body = el().key("dialog-body").w(r.w - 1.0).h(r.h - HEAD - FOOT).px(PAD).scroll(scroll()).child(d.view(ui));
    super::at(
        r,
        col()
            .w(r.w)
            .h(r.h)
            .fill(ui.t.panel)
            .border_sides([0.0, 0.0, 0.0, 1.0], ui.t.line)
            .hit()
            .child(head(ui, d, r.w - 1.0))
            .child(body)
            .child(foot(ui, d, r.w - 1.0)),
    )
}

/// A dialog in the options bar: title, its controls, and the two buttons at the right end.
pub fn bar(ui: &Ui, r: Rect, d: &dyn Dialog) -> El {
    let used = 76.0;
    let bar = Bar::new(ui, [r.x + 12.0, r.y], [r.w - 24.0 - used, r.h - 1.0]);
    let icon = ui.s.tools.tool.icon();
    let ok = ui
        .icon_btn("dialog-ok", &icons::CHECK, "Apply (Enter)", Look::enabled(d.can_confirm(ui.s)))
        .on_press(|st: &mut AppState| {
            st.confirm_dialog();
        });
    row()
        .w(r.w - 24.0)
        .items_center()
        .justify_between()
        .child(d.bar(ui, bar.title(if d.title(ui.s).contains("ransform") { &icons::TRANSFORM } else { icon }, &d.title(ui.s)).sep()))
        .child(
            row()
                .gap(4.0)
                .child(ui.icon_btn("dialog-cancel", &icons::CLOSE, "Cancel (Esc)", Look::Idle).on_press(|st: &mut AppState| {
                    st.cancel_dialog();
                }))
                .child(ok),
        )
}
