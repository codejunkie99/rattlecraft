//! Rectangular and elliptical selection, and the options that all selection tools share.

use rune::{El, Shape};
use rattlecraft_engine::raster::Mask8;
use serde_json::json;

use super::{StageInput, Tool, handles};
use crate::app::AppState;
use crate::geometry::{Rect, ViewXform};
use crate::ui::{Bar, Num, Ui, icons};

/// How a new selection joins the selection that exists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Combine {
    #[default]
    New,
    Add,
    Subtract,
    Intersect,
}

pub const COMBINE: [Combine; 4] = [Combine::New, Combine::Add, Combine::Subtract, Combine::Intersect];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    #[default]
    Normal,
    /// The proportions stay the same.
    Ratio,
    /// The size is fixed. A press puts the frame.
    Size,
}

pub struct State {
    /// All selection tools use these two values.
    pub combine: Combine,
    pub feather: f32,
    pub style: Style,
    pub w: f32,
    pub h: f32,
    /// The frame of the active drag.
    frame: Option<Rect>,
}

impl Default for State {
    fn default() -> Self {
        Self { combine: Combine::New, feather: 0.0, style: Style::Normal, w: 1.0, h: 1.0, frame: None }
    }
}

/// Makes a selection and joins it with the selection that exists. One undo step.
pub fn select_with(st: &mut AppState, label: &str, id: &str, params: serde_json::Value) {
    let (combine, feather) = (st.tools.marquee.combine, st.tools.marquee.feather);
    let old = st.session().doc.has_selection.then(|| st.session().doc.selection.clone_mask());
    let steps = st.session().past.len();
    st.session_mut().push_history(label);
    if st.apply(id, &params).is_none() {
        return;
    }
    if feather > 0.0 {
        st.apply("select.modify.feather", &json!({"radius": feather.round() as u32}));
    }
    // The commands above can add their own steps. Only the first one stays.
    let s = st.session_mut();
    s.past.truncate(steps + 1);
    s.history_labels.truncate(s.past.len() + 1);
    if let Some(old) = old
        && combine != Combine::New
    {
        join(&mut s.doc.selection, &old, combine);
        s.doc.has_selection = s.doc.selection.data.iter().any(|v| *v > 0);
    } else if combine == Combine::Subtract || combine == Combine::Intersect {
        // Nothing was selected, so nothing can stay.
        s.doc.has_selection = false;
    }
    st.touch();
}

pub fn join(new: &mut Mask8, old: &Mask8, how: Combine) {
    if new.data.len() != old.data.len() {
        return;
    }
    for (n, o) in new.data.iter_mut().zip(&old.data) {
        *n = match how {
            Combine::New => *n,
            Combine::Add => (*n).max(*o),
            Combine::Subtract => (*o).min(255 - *n),
            Combine::Intersect => (*n).min(*o),
        };
    }
}

fn frame_of(st: &AppState, e: &StageInput) -> Rect {
    let m = &st.tools.marquee;
    let (a, b) = ([e.start[0].round(), e.start[1].round()], [e.doc[0].round(), e.doc[1].round()]);
    match m.style {
        Style::Normal => Rect::from_points(a, b),
        Style::Ratio => {
            let k = (m.w.max(0.01)) / m.h.max(0.01);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let w = dx.abs().max(dy.abs() * k);
            let sx = if dx < 0.0 { -1.0 } else { 1.0 };
            let sy = if dy < 0.0 { -1.0 } else { 1.0 };
            Rect::from_points(a, [a[0] + sx * w.round(), a[1] + sy * (w / k).round()])
        }
        Style::Size => Rect::new(b[0], b[1], m.w.round().max(1.0), m.h.round().max(1.0)),
    }
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    let r = frame_of(st, e);
    if !e.up() {
        st.tools.marquee.frame = Some(r);
        return;
    }
    st.tools.marquee.frame = None;
    if e.cancelled {
        return;
    }
    let size = st.doc_size();
    let Some(r) = r.intersect(&Rect::new(0.0, 0.0, size[0] as f32, size[1] as f32)).filter(|_| e.moved || st.tools.marquee.style == Style::Size) else {
        // A press without a drag removes the selection.
        if st.session().doc.has_selection && st.tools.marquee.combine == Combine::New {
            st.cmd("select.deselect");
        }
        return;
    };
    let (id, label) = if tool == Tool::EllipseMarquee { ("select.ellipse", "Elliptical Marquee") } else { ("select.rect", "Rectangular Marquee") };
    select_with(st, label, id, json!({"x": r.x as u32, "y": r.y as u32, "w": r.w as u32, "h": r.h as u32}));
}

/// The four ways to join a selection, and the feather width.
pub fn shared_options<'u, 'a>(ui: &Ui<'a>, bar: Bar<'u, 'a>) -> Bar<'u, 'a> {
    let m = &ui.s.tools.marquee;
    bar.icons(
        "sel-combine",
        &[(&icons::AREA_NEW, "New selection"), (&icons::AREA_ADD, "Add to the selection"), (&icons::AREA_SUBTRACT, "Remove from the selection"), (&icons::AREA_INTERSECT, "Keep the common part")],
        COMBINE.iter().position(|c| *c == m.combine).unwrap_or(0),
        |st, i| st.tools.marquee.combine = COMBINE[i],
    )
    .sep()
    .num("sel-feather", "Feather", Num::new(m.feather, 0.0, 250.0, "px"), "250 px", |st, v, _| st.tools.marquee.feather = v)
}

pub fn options(ui: &Ui, _tool: Tool, bar: Bar) -> El {
    let m = &ui.s.tools.marquee;
    let style = [Style::Normal, Style::Ratio, Style::Size].iter().position(|s| *s == m.style).unwrap_or(0);
    let mut bar = shared_options(ui, bar).choice("mq-style", "Style", &["Normal", "Fixed ratio", "Fixed size"], style, |st, i| {
        let m = &mut st.tools.marquee;
        m.style = [Style::Normal, Style::Ratio, Style::Size][i];
        (m.w, m.h) = if m.style == Style::Size { (256.0, 256.0) } else { (1.0, 1.0) };
    });
    if m.style != Style::Normal {
        let fixed = m.style == Style::Size;
        let n = |v: f32| if fixed { Num::new(v, 1.0, 16384.0, "px") } else { Num::new(v, 0.1, 100.0, "").step(0.1, 2) };
        bar = bar
            .num("mq-w", "W", n(m.w), "16384 px", |st, v, _| st.tools.marquee.w = v)
            .num("mq-h", "H", n(m.h), "16384 px", |st, v, _| st.tools.marquee.h = v);
    }
    bar.finish()
}

pub fn overlay(ui: &Ui, tool: Tool, xf: &ViewXform, shape: Shape) -> Shape {
    let Some(r) = ui.s.tools.marquee.frame.filter(|r| r.w > 0.0 && r.h > 0.0) else { return shape };
    if tool == Tool::EllipseMarquee { handles::dashes(shape, &handles::ellipse(r, xf), true) } else { handles::dashes(shape, &xf.quad(r), true) }
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    st.tools.marquee.frame.take().is_some()
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(on: &[u8]) -> Mask8 {
        let mut m = Mask8::new(on.len() as u32, 1, 0);
        m.data.copy_from_slice(on);
        m
    }

    #[test]
    fn selections_join_in_four_ways() {
        let old = mask(&[255, 255, 0, 0, 100]);
        for (how, want) in [
            (Combine::New, [0, 255, 255, 0, 60]),
            (Combine::Add, [255, 255, 255, 0, 100]),
            (Combine::Subtract, [255, 0, 0, 0, 100]),
            (Combine::Intersect, [0, 255, 0, 0, 60]),
        ] {
            let mut new = mask(&[0, 255, 255, 0, 60]);
            join(&mut new, &old, how);
            assert_eq!(new.data, want, "{how:?}");
        }
    }

    #[test]
    fn adding_to_a_selection_is_one_undo_step() {
        let mut s = AppState::new(true);
        select_with(&mut s, "A", "select.rect", json!({"x": 0, "y": 0, "w": 10, "h": 10}));
        s.tools.marquee.combine = Combine::Add;
        s.tools.marquee.feather = 2.0;
        let steps = s.session().past.len();
        select_with(&mut s, "B", "select.rect", json!({"x": 100, "y": 100, "w": 40, "h": 40}));
        assert_eq!(s.session().past.len(), steps + 1);
        let m = &s.session().doc.selection;
        assert_eq!((m.get(5, 5), m.get(120, 120), m.get(60, 60)), (255, 255, 0));
    }
}
