//! The bar above the lower edge of the stage. It shows the next useful actions for the active layer and the selection.

use rattlecraft_engine::doc::LayerKind;
use rune::{El, Icon, row};
use serde_json::json;

use super::Areas;
use crate::app::AppState;
use crate::commands;
use crate::panels::Panel;
use crate::tools::Tool;
use crate::ui::{Look, Ui, icons, measure};

type Action = (&'static str, &'static Icon, &'static str, fn(&mut AppState));

fn cmd_action(id: &'static str) -> fn(&mut AppState) {
    match id {
        "subject" => |st| {
            st.run_now(commands::SELECT_SUBJECT, json!({}));
        },
        "cutout" => |st| {
            if st.run_now(commands::SELECT_SUBJECT, json!({})) && st.session().doc.has_selection {
                st.cmd("layer.layerMask.hideSelection");
                st.cmd("layer.layerMask.invert");
                st.cmd("select.deselect");
            }
        },
        _ => |st| st.show_panel(Panel::Adjustments),
    }
}

fn actions(s: &AppState) -> Vec<Action> {
    let mask: Action = ("tb-mask", &icons::MASK, "Mask", |st| {
        st.cmd("layer.layerMask.hideSelection");
        st.cmd("layer.layerMask.invert");
    });
    let adjust: Action = ("tb-adjust", &icons::ADJUSTMENTS, "Adjust", cmd_action("adjust"));
    let transform: Action = ("tb-transform", &icons::TRANSFORM, "Transform", |st| {
        st.cmd("edit.freeTransform");
    });
    if s.session().doc.has_selection {
        return vec![
            mask,
            ("tb-fill", &icons::BUCKET, "Fill", |st| {
                st.cmd("edit.fill");
            }),
            ("tb-refine", &icons::SLIDERS, "Refine edge", |st| {
                st.cmd("select.selectAndMask");
            }),
            ("tb-invert", &icons::SWAP, "Invert", |st| {
                st.cmd("select.inverse");
            }),
            ("tb-deselect", &icons::CLOSE, "Deselect", |st| {
                st.cmd("select.deselect");
            }),
        ];
    }
    match s.active_layer().map(|l| l.kind) {
        Some(LayerKind::Text) => vec![
            ("tb-type", &icons::TYPE, "Edit text", |st| st.set_tool(Tool::Type)),
            ("tb-character", &icons::CHARACTER, "Character", |st| st.show_panel(Panel::Character)),
            transform,
        ],
        Some(LayerKind::Adjustment | LayerKind::Fill | LayerKind::Shape) => {
            vec![("tb-properties", &icons::PROPERTIES, "Properties", |st| st.show_panel(Panel::Properties)), transform]
        }
        Some(LayerKind::SmartObject) => {
            vec![("tb-properties", &icons::PROPERTIES, "Properties", |st| st.show_panel(Panel::Properties)), transform, adjust]
        }
        _ => vec![
            ("tb-subject", &icons::SUBJECT, "Select subject", cmd_action("subject")),
            ("tb-cutout", &icons::CUTOUT, "Remove background", cmd_action("cutout")),
            adjust,
        ],
    }
}

pub fn view(ui: &Ui, a: &Areas) -> Option<El> {
    let (s, t) = (ui.s, ui.t);
    if !s.view.task_bar || s.dialog.is_some() || s.quick_mask || s.tools.gesture.is_some() || s.is_typing_text() {
        return None;
    }
    let list = actions(s);
    let w = list.iter().map(|x| (measure::ty(x.2) + 40.0).ceil()).sum::<f32>() + 12.0 + 38.0 + list.len() as f32 * 2.0;
    if w > a.stage.w - 24.0 || a.stage.h < 240.0 {
        return None;
    }
    let mut out = row()
        .key("task-bar")
        .role("toolbar")
        .absolute(((a.stage.w - w) * 0.5).round(), a.stage.h - 60.0)
        .size(w, 40.0)
        .px(6.0)
        .gap(2.0)
        .radius(10.0)
        .items_center()
        .fill(t.raised)
        .border(1.0, t.line_strong)
        .shadow(12.0, 32.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {});
    for (key, ic, name, run) in list {
        out = out.child(ui.action_btn(key, ic, name).on_press(move |st: &mut AppState| run(st)));
    }
    Some(out.child(ui.vr()).child(ui.icon_btn("tb-hide", &icons::CLOSE, "Hide this bar (Window menu shows it again)", Look::Idle).on_press(
        |st: &mut AppState| {
            st.view.task_bar = false;
            crate::prefs::save(st);
        },
    )))
}
