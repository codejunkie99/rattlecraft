//! Rectangular and elliptical selection, and the options that all selection tools share.

use rune::{El, Shape};
use rattlecraft_engine::raster::Mask8;
use rattlecraft_engine::studio5::layout::canvas::remap_mask;
use serde_json::json;

use super::{Group, StageInput, Tool, handles};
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
    /// The mode of the active selection if Shift or Alt was down at its start.
    pub by_keys: Option<Combine>,
    pub feather: f32,
    pub style: Style,
    pub w: f32,
    pub h: f32,
    /// The frame of the active drag.
    frame: Option<Rect>,
    outline: Option<Outline>,
}

/// The selection whose outline the person drags.
struct Outline {
    first: Mask8,
    d: [i32; 2],
    changed: bool,
}

impl Default for State {
    fn default() -> Self {
        Self { combine: Combine::New, by_keys: None, feather: 0.0, style: Style::Normal, w: 1.0, h: 1.0, frame: None, outline: None }
    }
}

impl State {
    /// The mode of the active selection: from the keys, or from the options bar.
    pub fn mode(&self) -> Combine {
        self.by_keys.unwrap_or(self.combine)
    }
}

/// Reads the keys at the start of a selection: Shift adds, Alt removes, and both keep the common part.
pub fn read_keys(st: &mut AppState) {
    let m = st.tools.keys.press;
    st.tools.marquee.by_keys = match (m.shift, m.alt) {
        (true, true) => Some(Combine::Intersect),
        (true, false) => Some(Combine::Add),
        (false, true) => Some(Combine::Subtract),
        _ => None,
    };
}

/// The corners of the frame of a selection. Shift gives equal sides and Alt starts at the center. If these keys selected
/// the mode at the start, the person must release them and press them again.
pub fn corners(st: &AppState, e: &StageInput) -> ([f32; 2], [f32; 2]) {
    let k = if st.tools.marquee.by_keys.is_some() { st.tools.keys.later() } else { st.tools.keys.now };
    handles::corners(e.start.map(f32::round), e.doc.map(f32::round), k.shift && st.tools.marquee.style == Style::Normal, k.alt)
}

/// Makes a selection and joins it with the selection that exists. One undo step.
pub fn select_with(st: &mut AppState, label: &str, id: &str, params: serde_json::Value) {
    let (combine, feather) = (st.tools.marquee.mode(), st.tools.marquee.feather);
    let result = st.session_mut().transaction(label, |s| {
        let old = s.doc.has_selection.then(|| s.doc.selection.clone_mask());
        s.dispatch(id, &params)?;
        if feather > 0.0 {
            s.dispatch("select.modify.feather", &json!({"radius": feather.round() as u32}))?;
        }
        if let Some(old) = old {
            if combine != Combine::New {
                join(&mut s.doc.selection, &old, combine);
                s.doc.has_selection = s.doc.selection.data.iter().any(|v| *v > 0);
            }
        } else if combine == Combine::Subtract || combine == Combine::Intersect {
            // Nothing was selected, so nothing can stay.
            s.doc.has_selection = false;
        }
        Ok(())
    });
    st.touch();
    if let Err(e) = result {
        st.error(e);
    }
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

/// True for the tools that make a selection.
pub fn selects(tool: Tool) -> bool {
    matches!(tool.group(), Group::Marquee | Group::Lasso | Group::SmartSelect)
}

/// True if a drag from this position moves the outline of the selection. The mode must make a new selection. The quick
/// selection and the object selection start their own work inside a selection.
pub fn holds_outline(st: &AppState, tool: Tool, at: [f32; 2]) -> bool {
    let doc = &st.session().doc;
    let [x, y] = at.map(|v| v.floor() as i64);
    let inside = (0..doc.w as i64).contains(&x) && (0..doc.h as i64).contains(&y);
    doc.has_selection
        && inside
        && doc.selection.get(x as u32, y as u32) >= 128
        && st.tools.marquee.mode() == Combine::New
        && (matches!(tool.group(), Group::Marquee | Group::Lasso) || tool == Tool::MagicWand)
        && !super::lasso::is_open(st)
}

/// A drag that starts inside the selection moves its outline and not the pixels. The result is true if the event is a part
/// of such a drag. After a press without a movement, the tool gets the last event.
pub fn drag_outline(st: &mut AppState, tool: Tool, e: &StageInput) -> bool {
    if e.down() {
        let first = holds_outline(st, tool, e.doc).then(|| st.session().doc.selection.clone_mask());
        st.tools.marquee.outline = first.map(|first| Outline { first, d: [0, 0], changed: false });
        return st.tools.marquee.outline.is_some();
    }
    let Some(mut o) = st.tools.marquee.outline.take() else { return false };
    if e.cancelled {
        end_outline(st, &o);
        return true;
    }
    if e.moved {
        let mut d = e.delta().map(f32::round);
        // Shift keeps the direction with the larger distance.
        if st.tools.keys.now.shift {
            d[if d[0].abs() >= d[1].abs() { 1 } else { 0 }] = 0.0;
        }
        if !std::mem::replace(&mut o.changed, true) {
            st.session_mut().push_history("Move Selection");
        }
        o.d = d.map(|v| v as i32);
        let doc = &mut st.session_mut().doc;
        let canvas = (doc.w, doc.h);
        doc.selection = remap_mask(&o.first, canvas, (o.d[0], o.d[1]), canvas, false);
        st.touch();
    }
    if !e.up() {
        st.tools.marquee.outline = Some(o);
        return true;
    }
    end_outline(st, &o);
    if o.changed && o.d != [0, 0] {
        move_outline(st, o.d);
    }
    o.changed
}

/// Ends the preview of the outline.
fn end_outline(st: &mut AppState, o: &Outline) {
    if o.changed {
        st.session_mut().cancel_step();
        st.touch();
    }
}

pub fn cancel_outline(st: &mut AppState) -> bool {
    let o = st.tools.marquee.outline.take();
    o.iter().for_each(|o| end_outline(st, o));
    o.is_some()
}

/// Moves the outline of the selection with the command of the engine.
pub fn move_outline(st: &mut AppState, d: [i32; 2]) -> bool {
    st.apply("select.move", &json!({"dx": d[0], "dy": d[1]})).is_some()
}

fn frame_of(st: &AppState, e: &StageInput) -> Rect {
    let m = &st.tools.marquee;
    let (a, b) = corners(st, e);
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
    if e.down() {
        // Without a selection there is nothing to add to. Then the keys only change the form of the frame.
        read_keys(st);
        if !st.session().doc.has_selection {
            st.tools.marquee.by_keys = None;
        }
    }
    if drag_outline(st, tool, e) {
        return;
    }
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
        if st.session().doc.has_selection && st.tools.marquee.mode() == Combine::New {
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
        COMBINE.iter().position(|c| *c == m.mode()).unwrap_or(0),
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
    cancel_outline(st) || st.tools.marquee.frame.take().is_some()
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
    fn a_drag_inside_the_selection_moves_the_outline() {
        let mut s = AppState::new(true);
        let before = s.session().composite_output().data;
        for tool in [Tool::RectMarquee, Tool::Lasso, Tool::PolyLasso, Tool::MagicWand] {
            s.set_tool(tool);
            s.apply("select.rect", &json!({"x": 100, "y": 100, "w": 60, "h": 40}));
            let steps = s.session().past.len();
            s.tools.keys = crate::tools::Keys::default();
            crate::tools::simulate(&mut s, &[[120.0, 120.0], [150.0, 125.0], [170.0, 130.0]]);
            let m = &s.session().doc.selection;
            assert_eq!((m.get(110, 105), m.get(151, 111), m.get(209, 149), m.get(211, 149)), (0, 255, 255, 0), "{tool:?}");
            assert_eq!((s.session().past.len(), s.session().future.len()), (steps + 1, 0), "{tool:?}");
        }
        assert!(s.session().composite_output().data == before, "the pixels stay");
        // The arrow keys move the outline too.
        let steps = s.session().past.len();
        s.set_tool(Tool::RectMarquee);
        for _ in 0..3 {
            assert!(s.arrow_key([-10, 0], false));
        }
        let m = &s.session().doc.selection;
        assert_eq!((m.get(121, 115), m.get(119, 115), m.get(181, 115), s.session().past.len()), (255, 0, 0, steps + 1));
        // A press removes the selection, and a drag from outside makes a new one.
        crate::tools::simulate(&mut s, &[[140.0, 120.0], [140.0, 120.0]]);
        assert!(!s.session().doc.has_selection);
        assert!(!s.arrow_key([1, 0], false), "without a selection, the key has no function for this tool");
        s.apply("select.rect", &json!({"x": 100, "y": 100, "w": 60, "h": 40}));
        crate::tools::simulate(&mut s, &[[300.0, 300.0], [350.0, 340.0]]);
        let m = &s.session().doc.selection;
        assert_eq!((m.get(120, 120), m.get(320, 320)), (0, 255));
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
