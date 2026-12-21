//! The line at the bottom of the window, and short messages above the stage.

use rune::{El, col, el, row, text};

use super::Areas;
use crate::app::{AppState, ToastKind};
use crate::geometry::Rect;
use crate::ui::tokens::*;
use crate::ui::{Ui, icons, measure, motion};

pub fn view(ui: &Ui, r: Rect) -> El {
    let (s, t) = (ui.s, ui.t);
    let [w, h] = s.doc_size();
    let v = s.doc_view();
    let small = |x: String| text(x).font(TY_SMALL).color(t.text3);
    let mut left = row().gap(14.0).items_center();
    left = left.child(
        row()
            .key("status-zoom")
            .role("button")
            .help("Zoom. Press to type a value.")
            .h(18.0)
            .items_center()
            .hit()
            .on_press(|st: &mut AppState| {
                let now = st.doc_view().zoom * 100.0;
                st.begin_typing("status-zoom", &format!("{now:.0}"), |st, typed| {
                    if let Some(p) = crate::ui::number::parse(typed) {
                        st.change_view(|v, stage, _| v.zoom_at(p / 100.0, [stage[0] * 0.5, stage[1] * 0.5], stage));
                    }
                });
            })
            .child(if ui.is_typing("status-zoom") {
                small(format!("{}| %", s.controls.typing_edit.0.text)).color(t.text)
            } else {
                small(v.zoom_label()).color(t.text2)
            }),
    );
    if v.angle != 0.0 {
        left = left.child(small(format!("{:.0}°", v.angle)));
    }
    left = left.child(small(format!("{w} × {h} px"))).child(small(s.session().mode_badge().replace('/', " ")));
    if let Some(p) = s.hover.map(|p| s.xform().to_doc(p)).filter(|p| p[0] >= 0.0 && p[1] >= 0.0 && p[0] < w as f32 && p[1] < h as f32) {
        left = left.child(small(format!("X {}  Y {}", p[0].floor(), p[1].floor())));
    }
    let hint = if let Some(d) = &s.dialog { format!("{}: Enter applies, Esc cancels.", d.title(s)) } else { s.tools.tool.hint().to_string() };
    row()
        .w(r.w)
        .h(r.h)
        .px(12.0)
        .items_center()
        .justify_between()
        .fill(t.chrome)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.line)
        .hit()
        .child(left)
        // The progress of long work is more important than the hint of the tool.
        .child(crate::jobs::line(ui).unwrap_or_else(|| small(hint)))
}

/// Messages. A press removes a message before its time ends.
pub fn toasts(ui: &Ui, a: &Areas) -> Option<El> {
    let t = ui.t;
    let list: Vec<_> = ui.s.visible_toasts().collect();
    if list.is_empty() {
        return None;
    }
    let max_w = (a.stage.w - 48.0).clamp(200.0, 560.0);
    let mut y = a.stage.bottom() - if ui.s.home { 24.0 } else { 72.0 };
    let mut out = motion::layer(el().key("toasts").absolute(0.0, 0.0).size(1.0, 1.0));
    for (i, toast) in list.into_iter().rev() {
        let lines = wrap(&toast.text, max_w - 60.0);
        let text_w = lines.iter().map(|l| measure::ty(l)).fold(0.0, f32::max).ceil() + 2.0;
        let (w, h) = (text_w + 46.0, lines.len() as f32 * 16.0 + 16.0);
        y -= h + 8.0;
        let (ic, color) = if toast.kind == ToastKind::Error { (&icons::WARNING, t.danger) } else { (&icons::INFO, t.text2) };
        let body = lines.into_iter().fold(col().w(text_w), |c, l| c.child(row().h(16.0).items_center().child(text(l).font(TY).color(t.text))));
        out = out.child(
            motion::toast(row().key(format!("toast-{i}")))
                .role("status")
                .absolute((a.stage.x + (a.stage.w - w) * 0.5).round(), y.round())
                .size(w, h)
                .px(12.0)
                .gap(8.0)
                .radius(size::R_POPOVER)
                .items_center()
                .fill(t.raised)
                .border(1.0, t.line_strong)
                .shadow(8.0, 24.0, t.shadow)
                .hit()
                .on_press(move |st: &mut AppState| {
                    if i < st.toasts.len() {
                        st.toasts.remove(i);
                    }
                })
                .child(ui.icon(ic, 14.0, color))
                .child(body),
        );
    }
    Some(out)
}

fn wrap(s: &str, w: f32) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in s.split_whitespace() {
        match out.last_mut() {
            Some(l) if measure::ty(&format!("{l} {word}")) <= w => {
                l.push(' ');
                l.push_str(word);
            }
            // A path can be longer than one line.
            _ => out.push(measure::fit(word, w, 12.0, 450.0)),
        }
    }
    out.truncate(4);
    out
}
