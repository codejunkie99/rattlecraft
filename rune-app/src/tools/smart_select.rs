//! Object selection, quick selection and the magic wand.

use rune::{El, Shape};
use serde_json::json;

use super::marquee::{self, Combine, select_with};
use super::{StageInput, Tool, handles};
use crate::app::AppState;
use crate::geometry::{Rect, ViewXform};
use crate::ui::{Bar, Num, Ui};

pub struct State {
    pub tolerance: f32,
    pub contiguous: bool,
    pub all_layers: bool,
    frame: Option<Rect>,
}

impl Default for State {
    fn default() -> Self {
        Self { tolerance: 32.0, contiguous: true, all_layers: true, frame: None }
    }
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    match tool {
        Tool::MagicWand => {
            let p = e.pixel();
            let size = st.doc_size();
            if e.up() && !e.cancelled && p[0] >= 0 && p[1] >= 0 && (p[0] as u32) < size[0] && (p[1] as u32) < size[1] {
                let o = &st.tools.smart_select;
                let params = json!({"x": p[0], "y": p[1], "tolerance": o.tolerance.round() as u32, "contiguous": o.contiguous, "allLayers": o.all_layers});
                select_with(st, "Magic Wand", "select.magicWand", params);
            }
        }
        Tool::QuickSelect => {
            if e.down() {
                let new = st.tools.marquee.combine == Combine::New;
                st.session_mut().push_history("Quick Selection");
                if new {
                    st.session_mut().doc.has_selection = false;
                }
            }
            if e.cancelled {
                st.session_mut().undo();
                st.touch();
                return;
            }
            let add = st.tools.marquee.combine != Combine::Subtract;
            let radius = (st.tools.paint.tip(Tool::QuickSelect).size * 0.5).max(1.0) as u32;
            let tolerance = st.tools.smart_select.tolerance.round() as u8;
            let p = e.pixel();
            st.session_mut().quick_select_at(p[0], p[1], radius, tolerance, add);
            st.touch();
        }
        _ => {
            let r = Rect::from_points(e.start, e.doc);
            st.tools.smart_select.frame = (!e.up()).then_some(r);
            if !e.up() || e.cancelled {
                return;
            }
            if e.moved {
                let size = st.doc_size();
                if let Some(r) = r.intersect(&Rect::new(0.0, 0.0, size[0] as f32, size[1] as f32)) {
                    let params = json!({"rect": [r.x as u32, r.y as u32, r.w as u32, r.h as u32]});
                    select_with(st, "Object Selection", crate::commands::OBJECT_SELECT, params);
                }
            } else {
                select_with(st, "Object Selection", crate::commands::OBJECT_SELECT, json!({"points": [[e.doc[0], e.doc[1]]]}));
            }
        }
    }
}

pub fn options(ui: &Ui, tool: Tool, bar: Bar) -> El {
    let o = &ui.s.tools.smart_select;
    let mut bar = marquee::shared_options(ui, bar);
    if tool == Tool::QuickSelect {
        bar = super::paint::size_field(ui, tool, bar.sep());
    }
    if tool != Tool::ObjectSelect {
        bar = bar.num("wand-tolerance", "Tolerance", Num::new(o.tolerance, 0.0, 255.0, ""), "255", |st, v, _| st.tools.smart_select.tolerance = v);
    }
    if tool == Tool::MagicWand {
        bar = bar
            .check("wand-contiguous", "Contiguous", o.contiguous, |st, on| st.tools.smart_select.contiguous = on)
            .check("wand-all", "All layers", o.all_layers, |st, on| st.tools.smart_select.all_layers = on);
    }
    bar.sep()
        .button("select-subject", "Select subject", crate::ui::Button::Secondary, crate::ui::Look::Idle, |st| {
            st.cmd(crate::commands::SELECT_SUBJECT);
        })
        .button("select-and-mask", "Select and mask", crate::ui::Button::Secondary, crate::ui::Look::enabled(ui.s.session().doc.has_selection), |st| {
            st.cmd("select.selectAndMask");
        })
        .finish()
}

pub fn overlay(ui: &Ui, _tool: Tool, xf: &ViewXform, shape: Shape) -> Shape {
    match ui.s.tools.smart_select.frame {
        Some(r) => handles::frame(shape, &xf.quad(r), true),
        None => shape,
    }
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    st.tools.smart_select.frame.take().is_some()
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}
