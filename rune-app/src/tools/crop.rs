//! Crop and slices.

use rattlecraft_engine::studio_pro3::WebSlice;
use rune::{El, Shape};
use serde_json::json;

use super::{StageInput, Tool, handles};
use crate::app::AppState;
use crate::geometry::{Rect, ViewXform};
use crate::ui::tokens::rgba;
use crate::ui::{Bar, Button, Look, Num, Ui, icons};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Handle(usize),
    Inside,
    /// A new frame from the start of the drag.
    New,
}

/// Width divided by height. Zero means free, and a negative value means the proportions of the document.
const RATIOS: [(&str, f32); 9] =
    [("Free", 0.0), ("Original", -1.0), ("1 : 1", 1.0), ("4 : 5", 0.8), ("3 : 2", 1.5), ("4 : 3", 4.0 / 3.0), ("16 : 9", 16.0 / 9.0), ("9 : 16", 9.0 / 16.0), ("2 : 1", 2.0)];

const GUIDES: [&str; 4] = ["Thirds", "Grid", "Diagonals", "None"];

pub struct State {
    /// The crop frame. None means that the frame is the canvas.
    rect: Option<Rect>,
    ratio: usize,
    guide: usize,
    /// Rotation of the picture in degrees.
    pub straighten: f32,
    pub delete_pixels: bool,
    drag: Option<(Grab, Rect)>,
    slice: Option<Rect>,
}

impl Default for State {
    fn default() -> Self {
        Self { rect: None, ratio: 0, guide: 0, straighten: 0.0, delete_pixels: true, drag: None, slice: None }
    }
}

impl State {
    fn ratio(&self, doc: [u32; 2]) -> Option<f32> {
        match RATIOS[self.ratio].1 {
            0.0 => None,
            k if k < 0.0 => Some(doc[0] as f32 / doc[1].max(1) as f32),
            k => Some(k),
        }
    }
}

fn canvas_rect(st: &AppState) -> Rect {
    let [w, h] = st.doc_size();
    Rect::new(0.0, 0.0, w as f32, h as f32)
}

fn frame(st: &AppState) -> Rect {
    st.tools.crop.rect.unwrap_or_else(|| canvas_rect(st))
}

/// The largest rectangle with this proportion around the center of `r`.
fn with_ratio(r: Rect, k: f32) -> Rect {
    let (w, h) = if r.w / r.h.max(1.0) > k { (r.h * k, r.h) } else { (r.w, r.w / k) };
    Rect::new((r.x + (r.w - w) * 0.5).round(), (r.y + (r.h - h) * 0.5).round(), w.round().max(1.0), h.round().max(1.0))
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    if tool == Tool::Slice {
        return slice(st, e);
    }
    if e.down() {
        let r = frame(st);
        let grips = handles::frame_handles(&e.xf.quad(r));
        let grab = match handles::caught(&grips, e.at) {
            Some(i) => Grab::Handle(i),
            None if st.tools.crop.rect.is_some() && r.contains(e.doc) => Grab::Inside,
            None => Grab::New,
        };
        st.tools.crop.drag = Some((grab, r));
    }
    let Some((grab, from)) = st.tools.crop.drag else { return };
    if e.cancelled {
        st.tools.crop.drag = None;
        return;
    }
    if e.moved {
        // Shift keeps the proportions of the frame, and Alt keeps its center.
        let k = st.tools.keys.now;
        let ratio = st.tools.crop.ratio(st.doc_size());
        let p = e.doc.map(f32::round);
        let r = match grab {
            Grab::Handle(i) => {
                let ratio = ratio.or(k.shift.then(|| from.w / from.h.max(1.0)));
                if k.alt { handles::drag_centered(from, i, p, ratio) } else { handles::drag_rect(from, i, p, ratio) }
            }
            Grab::Inside => {
                let d = e.delta();
                Rect::new((from.x + d[0]).round(), (from.y + d[1]).round(), from.w, from.h)
            }
            Grab::New => {
                let s = e.start.map(f32::round);
                let ratio = ratio.or(k.shift.then_some(1.0));
                let r = handles::drag_rect(Rect::new(s[0], s[1], 0.01, 0.01), 4, p, ratio);
                if k.alt { Rect::new(s[0] - r.w, s[1] - r.h, r.w * 2.0, r.h * 2.0) } else { r }
            }
        };
        let r = Rect::new(r.x.round(), r.y.round(), r.w.round().max(1.0), r.h.round().max(1.0));
        st.tools.crop.rect = Some(r);
    }
    if e.up() {
        st.tools.crop.drag = None;
    }
}

fn slice(st: &mut AppState, e: &StageInput) {
    let r = Rect::from_points(e.start.map(f32::round), e.doc.map(f32::round)).intersect(&canvas_rect(st));
    st.tools.crop.slice = r.filter(|_| !e.up());
    if let Some(r) = r.filter(|_| e.up() && !e.cancelled && e.moved) {
        st.edit_once("New Slice", |s| {
            let name = format!("slice_{}", s.web_slices.len() + 1);
            s.web_slices.push(WebSlice { name, x: r.x as u32, y: r.y as u32, w: r.w as u32, h: r.h as u32 });
        });
    }
}

pub fn options(ui: &Ui, tool: Tool, bar: Bar) -> El {
    if tool == Tool::Slice {
        let n = ui.s.session().web_slices.len();
        return bar
            .note(&format!("{n} slices"))
            .button("slice-export", "Export slices", Button::Secondary, Look::enabled(n > 0), |st| {
                st.cmd("file.export.webSlices");
            })
            .button("slice-clear", "Remove all", Button::Quiet, Look::enabled(n > 0), |st| st.edit_once("Remove Slices", |s| s.web_slices.clear()))
            .finish();
    }
    let o = &ui.s.tools.crop;
    let r = frame(ui.s);
    let size = |v: f32| Num::new(v, 1.0, 30000.0, "px");
    let changed = o.rect.is_some() || o.straighten != 0.0;
    bar.choice("crop-ratio", "Ratio", &RATIOS.map(|r| r.0), o.ratio, |st, i| {
        st.tools.crop.ratio = i;
        if let Some(k) = st.tools.crop.ratio(st.doc_size()) {
            st.tools.crop.rect = Some(with_ratio(frame(st), k));
        }
    })
    .num("crop-w", "W", size(r.w), "30000 px", |st, v, _| set_size(st, 0, v))
    .num("crop-h", "H", size(r.h), "30000 px", |st, v, _| set_size(st, 1, v))
    .sep()
    .num("crop-angle", "Straighten", Num::new(o.straighten, -45.0, 45.0, "°").step(0.1, 1), "+45.0°", |st, v, _| st.tools.crop.straighten = v)
    .choice("crop-guide", "Guides", &GUIDES, o.guide, |st, i| st.tools.crop.guide = i)
    .check("crop-delete", "Delete cropped pixels", o.delete_pixels, |st, on| st.tools.crop.delete_pixels = on)
    .sep()
    .icon_button("crop-cancel", &icons::CLOSE, "Cancel (Esc)", Look::enabled(changed), |st| {
        cancel(st, Tool::Crop);
    })
    .button("crop-apply", "Crop", Button::Primary, Look::enabled(changed), |st| {
        confirm(st, Tool::Crop);
    })
    .finish()
}

/// Changes one side from the options bar. The center stays in place.
fn set_size(st: &mut AppState, side: usize, v: f32) {
    let r = frame(st);
    let ratio = st.tools.crop.ratio(st.doc_size());
    let (w, h) = match (side, ratio) {
        (0, Some(k)) => (v, (v / k).round().max(1.0)),
        (0, None) => (v, r.h),
        (_, Some(k)) => ((v * k).round().max(1.0), v),
        (_, None) => (r.w, v),
    };
    let c = r.center();
    st.tools.crop.rect = Some(Rect::new((c[0] - w * 0.5).round(), (c[1] - h * 0.5).round(), w, h));
}

/// Dims everything outside of the quad `q`, which is a rectangle if the view is straight.
fn dim_outside(shape: Shape, q: &[[f32; 2]; 4], canvas: &[[f32; 2]; 4], straight: bool) -> Shape {
    let scrim = rgba(0, 0, 0, 0.55);
    if !straight {
        return shape;
    }
    let (Some(r), Some(c)) = (Rect::around(q), Rect::around(canvas)) else { return shape };
    let Some(i) = r.intersect(&c) else { return shape.rect([c.x, c.y, c.w, c.h], scrim) };
    [
        Rect::new(c.x, c.y, c.w, i.y - c.y),
        Rect::new(c.x, i.bottom(), c.w, c.bottom() - i.bottom()),
        Rect::new(c.x, i.y, i.x - c.x, i.h),
        Rect::new(i.right(), i.y, c.right() - i.right(), i.h),
    ]
    .into_iter()
    .filter(|p| p.w > 0.0 && p.h > 0.0)
    .fold(shape, |s, p| s.rect([p.x, p.y, p.w, p.h], scrim))
}

pub fn overlay(ui: &Ui, tool: Tool, xf: &ViewXform, mut shape: Shape) -> Shape {
    if tool == Tool::Slice {
        let made = ui.s.session().web_slices.iter().map(|s| Rect::new(s.x as f32, s.y as f32, s.w as f32, s.h as f32));
        return made.chain(ui.s.tools.crop.slice).fold(shape, |s, r| handles::frame(s, &xf.quad(r), true));
    }
    let r = frame(ui.s);
    let q = xf.quad(r);
    shape = dim_outside(shape, &q, &xf.quad(canvas_rect(ui.s)), xf.straight);
    let at = |x: f32, y: f32| xf.to_stage([r.x + r.w * x, r.y + r.h * y]);
    let faint = rgba(255, 255, 255, 0.45);
    let mut inner: Vec<([f32; 2], [f32; 2])> = Vec::new();
    match ui.s.tools.crop.guide {
        0 | 1 => {
            let n = if ui.s.tools.crop.guide == 0 { 3 } else { 8 };
            for i in 1..n {
                let k = i as f32 / n as f32;
                inner.push((at(k, 0.0), at(k, 1.0)));
                inner.push((at(0.0, k), at(1.0, k)));
            }
        }
        2 => {
            inner.push((at(0.0, 0.0), at(1.0, 1.0)));
            inner.push((at(1.0, 0.0), at(0.0, 1.0)));
        }
        _ => {}
    }
    shape = inner.into_iter().fold(shape, |s, (a, b)| handles::line(s, a, b, faint));
    shape = handles::clear_line(shape, &q, true);
    handles::frame_handles(&q).into_iter().fold(shape, |s, p| handles::handle(s, p, false))
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    let o = &mut st.tools.crop;
    let some = o.rect.is_some() || o.straighten != 0.0 || o.slice.is_some();
    (o.rect, o.straighten, o.drag, o.slice) = (None, 0.0, None, None);
    some
}

pub fn confirm(st: &mut AppState, tool: Tool) -> bool {
    let o = &st.tools.crop;
    if tool != Tool::Crop || (o.rect.is_none() && o.straighten == 0.0) {
        return false;
    }
    let r = frame(st);
    let params = json!({
        "x": r.x as i32, "y": r.y as i32, "w": r.w as u32, "h": r.h as u32,
        "angle": o.straighten, "deletePixels": o.delete_pixels,
    });
    cancel(st, tool);
    if st.apply("image.crop", &params).is_some() {
        st.tab_mut().view.fit = crate::geometry::Fit::Open;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ratio_keeps_the_center() {
        assert_eq!(with_ratio(Rect::new(0.0, 0.0, 300.0, 100.0), 1.0), Rect::new(100.0, 0.0, 100.0, 100.0));
        assert_eq!(with_ratio(Rect::new(0.0, 0.0, 100.0, 300.0), 2.0), Rect::new(0.0, 125.0, 100.0, 50.0));
    }

    #[test]
    fn enter_crops_and_escape_brings_the_frame_back() {
        let mut s = AppState::new(true);
        s.set_tool(Tool::Crop);
        assert!(!confirm(&mut s, Tool::Crop), "nothing to crop");
        s.tools.crop.rect = Some(Rect::new(10.0, 20.0, 300.0, 200.0));
        assert!(cancel(&mut s, Tool::Crop));
        assert_eq!(s.tools.crop.rect, None);
        s.tools.crop.rect = Some(Rect::new(10.0, 20.0, 300.0, 200.0));
        assert!(confirm(&mut s, Tool::Crop));
        assert_eq!(s.doc_size(), [300, 200]);
        assert_eq!(s.tools.crop.rect, None);
    }
}
