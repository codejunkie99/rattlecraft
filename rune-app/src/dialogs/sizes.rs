//! The windows Image Size and Canvas Size.
//!
//! Both keep the size in pixels. The unit changes only what the fields show, so a change of the unit loses nothing.

use std::cell::RefCell;
use std::rc::Rc;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::studio5::params::ParamKind;
use rune::{El, LineCap, Pixels, Shape, SurfaceFit, canvas, col, el, row};
use serde_json::{Value, json};

use super::{Dialog, Place};
use crate::app::AppState;
use crate::commands;
use crate::geometry::Fit;
use crate::scenes::Scene;
use crate::ui::kit::alpha;
use crate::ui::tokens::*;
use crate::ui::{Button, Edit, Num, Ui};
use crate::widgets::params::{self, color_of};

const W: f32 = 360.0;
const VIEW_H: f32 = 148.0;
const FIELD_W: f32 = 168.0;
const UNIT_W: f32 = 140.0;
const LIST_H: f32 = 224.0;
/// The largest side of a document.
const MAX_SIDE: f64 = 16384.0;
const ANCHORS: [&str; 9] = ["topLeft", "top", "topRight", "left", "center", "right", "bottomLeft", "bottom", "bottomRight"];
const ANCHOR_NAMES: [&str; 9] = ["Top left", "Top", "Top right", "Left", "Center", "Right", "Bottom left", "Bottom", "Bottom right"];
const EXTENSIONS: [&str; 6] = ["Transparent", "Foreground color", "Background color", "White", "Black", "Other color"];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    Pixels,
    Percent,
    Centimeters,
    Millimeters,
    Inches,
}

impl Unit {
    const ALL: [Unit; 5] = [Unit::Pixels, Unit::Percent, Unit::Centimeters, Unit::Millimeters, Unit::Inches];

    fn name(self) -> &'static str {
        match self {
            Unit::Pixels => "Pixels",
            Unit::Percent => "Percent",
            Unit::Centimeters => "Centimeters",
            Unit::Millimeters => "Millimeters",
            Unit::Inches => "Inches",
        }
    }

    fn short(self) -> &'static str {
        match self {
            Unit::Pixels => "px",
            Unit::Percent => "%",
            Unit::Centimeters => "cm",
            Unit::Millimeters => "mm",
            Unit::Inches => "in",
        }
    }

    /// Units of one inch. `None` for a unit that does not depend on the resolution.
    fn per_inch(self) -> Option<f64> {
        match self {
            Unit::Pixels | Unit::Percent => None,
            Unit::Centimeters => Some(2.54),
            Unit::Millimeters => Some(25.4),
            Unit::Inches => Some(1.0),
        }
    }

    fn from_px(self, px: f64, whole: f64, ppi: f64) -> f64 {
        match self.per_inch() {
            Some(k) => px / ppi * k,
            None if self == Unit::Percent => px / whole * 100.0,
            None => px,
        }
    }

    fn to_px(self, v: f64, whole: f64, ppi: f64) -> f64 {
        match self.per_inch() {
            Some(k) => v / k * ppi,
            None if self == Unit::Percent => v / 100.0 * whole,
            None => v,
        }
    }

    fn num(self, px: f64, min: f64, whole: f64, ppi: f64) -> Num {
        let at = |px: f64| self.from_px(px, whole, ppi) as f32;
        let (step, decimals) = match self {
            Unit::Pixels => (1.0, 0),
            Unit::Percent => (1.0, 1),
            Unit::Centimeters => (0.1, 2),
            Unit::Millimeters => (1.0, 1),
            Unit::Inches => (0.1, 2),
        };
        Num::new(at(px), at(min), at(MAX_SIDE), self.short()).step(step, decimals)
    }
}

fn unit_field(ui: &Ui, key: &str, now: Unit, pick: impl Fn(&mut AppState, Unit) + Clone + 'static) -> El {
    let names: Vec<String> = Unit::ALL.iter().map(|u| u.name().to_string()).collect();
    let at = Unit::ALL.iter().position(|u| *u == now);
    ui.select_inline(key, &names, at, UNIT_W, move |st, i| pick(st, Unit::ALL.get(i).copied().unwrap_or(Unit::Pixels)))
}

fn list_height(st: &AppState, keys: &[&str]) -> f32 {
    let open = st.controls.open_select.as_deref().is_some_and(|k| keys.contains(&k));
    if open { LIST_H } else { 0.0 }
}

fn resolution(st: &AppState) -> f64 {
    (st.session().doc.ppi as f64).clamp(1.0, 9999.0)
}

fn whole(px: [f64; 2]) -> [u32; 2] {
    px.map(|v| v.round().clamp(1.0, MAX_SIDE) as u32)
}

fn dimensions(s: [u32; 2]) -> String {
    format!("{} × {} px", s[0], s[1])
}

fn memory(s: [u32; 2]) -> String {
    let mb = s[0] as f64 * s[1] as f64 * 4.0 / (1024.0 * 1024.0);
    if mb >= 100.0 { format!("{mb:.0} MB") } else { format!("{mb:.1} MB") }
}

/// The old and the new size below the picture.
fn change_line(ui: &Ui, old: [u32; 2], new: [u32; 2]) -> El {
    row().w(W).h(20.0).items_center().justify_between().child(ui.label(dimensions(new))).child(ui.hint(if new == old {
        memory(new)
    } else {
        format!("{}, was {}", memory(new), memory(old))
    }))
}

// ---- Image size ----

struct Image {
    old: [f64; 2],
    px: [f64; 2],
    old_ppi: f64,
    ppi: f64,
    unit: Unit,
    linked: bool,
    resample: bool,
    method: usize,
    styles: bool,
    thumb: Option<Pixels>,
}

pub struct ImageSize(Rc<RefCell<Image>>);

/// The resample methods that the engine has.
fn methods() -> &'static [&'static str] {
    commands::params("image.imageSize")
        .iter()
        .find_map(|s| match s.kind {
            ParamKind::Choice { options, .. } if s.key == "method" => Some(options),
            _ => None,
        })
        .unwrap_or(&[])
}

impl Image {
    fn num(&self, i: usize) -> Num {
        self.unit.num(self.px[i], 1.0, self.old[i], self.ppi)
    }

    fn set(&mut self, i: usize, v: f64) {
        if !self.resample {
            // The pixels stay. A new print size is a new resolution.
            if let Some(k) = self.unit.per_inch()
                && v > 0.0
            {
                self.ppi = (self.old[i] * k / v).clamp(1.0, 9999.0);
            }
            return;
        }
        self.px[i] = self.unit.to_px(v, self.old[i], self.ppi).clamp(1.0, MAX_SIDE);
        if self.linked {
            let other = 1 - i;
            self.px[other] = (self.px[i] * self.old[other] / self.old[i]).clamp(1.0, MAX_SIDE);
        }
    }

    fn set_ppi(&mut self, v: f64) {
        let v = v.clamp(1.0, 9999.0);
        // With a print unit the print size stays, so the number of pixels follows the resolution.
        if self.resample && self.unit.per_inch().is_some() {
            self.px = self.px.map(|p| (p * v / self.ppi).clamp(1.0, MAX_SIDE));
        }
        self.ppi = v;
    }

    fn set_resample(&mut self, on: bool) {
        self.resample = on;
        if !on {
            self.px = self.old;
        }
    }

    fn params(&self) -> Value {
        let [w, h] = whole(self.px);
        let mut v = json!({ "width": w, "height": h, "unit": "pixels", "resolution": self.ppi, "resample": self.resample, "constrain": false, "scaleStyles": self.styles });
        if let Some(m) = methods().get(self.method) {
            v["method"] = json!(m);
        }
        v
    }
}

pub fn open_image_size(st: &mut AppState) {
    let old = st.doc_size().map(|v| v.max(1) as f64);
    let ppi = resolution(st);
    let thumb = st.navigator_image([W as u32, VIEW_H as u32]);
    let d = Image { old, px: old, old_ppi: ppi, ppi, unit: Unit::Pixels, linked: true, resample: true, method: 0, styles: true, thumb };
    st.open_dialog(ImageSize(Rc::new(RefCell::new(d))));
}

/// The picture with the new proportions.
fn result_picture(ui: &Ui, d: &Image) -> El {
    let [w, h] = d.px.map(|v| v as f32);
    let k = ((W - 16.0) / w).min((VIEW_H - 16.0) / h);
    let (dw, dh) = ((w * k).max(1.0).round(), (h * k).max(1.0).round());
    let mut out = el().size(W, VIEW_H).radius(size::R_BUTTON).fill(ui.t.stage);
    if let Some(p) = &d.thumb {
        out = out.child(el().absolute(((W - dw) * 0.5).round(), ((VIEW_H - dh) * 0.5).round()).size(dw, dh).pixels_fit(p, SurfaceFit::Fill));
    }
    out
}

impl Dialog for ImageSize {
    fn title(&self, _st: &AppState) -> String {
        "Image size".into()
    }

    fn place(&self, st: &AppState) -> Place {
        let d = self.0.borrow();
        let method = if d.resample && !methods().is_empty() { 32.0 + 8.0 } else { 0.0 };
        let h = VIEW_H + 8.0 + 20.0 + 12.0 + 3.0 * (size::BUTTON_H + 8.0) + 2.0 * 40.0 + method + list_height(st, &["size-unit", "size-method"]);
        Place::Modal { w: W, h }
    }

    fn view(&self, ui: &Ui) -> El {
        let d = self.0.borrow();
        let field = |i: usize, key: &str, name: &str| {
            let s = self.0.clone();
            let fixed = !d.resample && d.unit.per_inch().is_none();
            let f = ui.num_field(key, name, d.num(i), FIELD_W, move |_: &mut AppState, v, phase| {
                if phase != Edit::Begin {
                    s.borrow_mut().set(i, v as f64);
                }
            });
            row().h(size::BUTTON_H).items_center().child(if fixed { f.inert() } else { f })
        };
        let (link, unit, ppi, resample) = (self.0.clone(), self.0.clone(), self.0.clone(), self.0.clone());
        let linked = d.linked;
        let mut out = col()
            .w(W)
            .gap(8.0)
            .child(result_picture(ui, &d))
            .child(change_line(ui, whole(d.old), whole(d.px)))
            .child(ui.gap(4.0))
            .child(row().w(W).justify_between().child(field(0, "size-width", "Width")).child(row().py(2.0).child(unit_field(
                ui,
                "size-unit",
                d.unit,
                move |_, u| unit.borrow_mut().unit = u,
            ))))
            .child(
                row().w(W).items_center().justify_between().child(field(1, "size-height", "Height")).child(
                    row()
                        .key("size-link")
                        .role("switch")
                        .help("Keep the proportions when the width or the height changes")
                        .w(UNIT_W)
                        .h(size::BUTTON_H)
                        .gap(8.0)
                        .items_center()
                        .hit()
                        .on_press(move |_: &mut AppState| {
                            let mut d = link.borrow_mut();
                            d.linked = !linked;
                            if d.linked {
                                let w = d.px[0];
                                d.px[1] = (w * d.old[1] / d.old[0]).clamp(1.0, MAX_SIDE);
                            }
                        })
                        .child(ui.switch(linked))
                        .child(ui.label2("Linked")),
                ),
            )
            .child(row().w(W).h(size::BUTTON_H).items_center().child(ui.num_field(
                "size-resolution",
                "Resolution",
                Num::new(d.ppi as f32, 1.0, 9999.0, "ppi").step(1.0, 1),
                FIELD_W,
                move |_: &mut AppState, v, phase| {
                    if phase != Edit::Begin {
                        ppi.borrow_mut().set_ppi(v as f64);
                    }
                },
            )))
            .child(ui.switch_row("size-resample", "Resample", d.resample, move |_, on| resample.borrow_mut().set_resample(on)));
        let names = methods();
        if d.resample && !names.is_empty() {
            let method = self.0.clone();
            out = out.child(params::choice(ui, "size-method", "Method", names, d.method, W, move |_, i| method.borrow_mut().method = i));
        }
        let styles = self.0.clone();
        out.child(ui.switch_row("size-styles", "Scale styles", d.styles, move |_, on| styles.borrow_mut().styles = on))
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let d = self.0.clone();
        Some(ui.btn("size-reset", "Reset", Button::Quiet).on_press(move |st: &mut AppState| {
            st.commit_typing();
            let mut d = d.borrow_mut();
            (d.px, d.ppi, d.resample, d.linked) = (d.old, d.old_ppi, true, true);
        }))
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        let d = self.0.borrow();
        whole(d.px) != whole(d.old) || (d.ppi - d.old_ppi).abs() > 1e-3
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let p = self.0.borrow().params();
        finish(st, "image.imageSize", p)
    }
}

/// Runs the command. The new picture is completely visible after it.
fn finish(st: &mut AppState, id: &str, p: Value) -> bool {
    let done = st.apply(id, &p).is_some();
    if done {
        st.tab_mut().view.fit = Fit::Open;
    }
    done
}

// ---- Canvas size ----

struct Canvas {
    old: [f64; 2],
    px: [f64; 2],
    ppi: f64,
    unit: Unit,
    relative: bool,
    anchor: usize,
    extension: usize,
    other: Rgba8,
    thumb: Option<Pixels>,
}

pub struct CanvasSize(Rc<RefCell<Canvas>>);

impl Canvas {
    /// The value of a field. With the relative switch it is the difference to the old size.
    fn num(&self, i: usize) -> Num {
        if self.relative {
            let n = self.unit.num(self.px[i] - self.old[i], 1.0 - self.old[i], self.old[i], self.ppi);
            Num { signed: true, ..n }
        } else {
            self.unit.num(self.px[i], 1.0, self.old[i], self.ppi)
        }
    }

    fn set(&mut self, i: usize, v: f64) {
        let px = self.unit.to_px(v, self.old[i], self.ppi);
        self.px[i] = if self.relative { self.old[i] + px } else { px }.clamp(1.0, MAX_SIDE);
    }

    /// The left upper corner of the old picture in the new canvas.
    fn offset(&self) -> [f64; 2] {
        let a = [(self.anchor % 3) as f64 * 0.5, (self.anchor / 3) as f64 * 0.5];
        [0, 1].map(|i| ((self.px[i] - self.old[i]) * a[i]).round())
    }

    fn color(&self, st: &AppState) -> Option<Rgba8> {
        match self.extension {
            1 => Some(st.session().foreground),
            2 => Some(st.session().background),
            3 => Some(Rgba8::white()),
            4 => Some(Rgba8::new(0, 0, 0, 255)),
            5 => Some(self.other),
            _ => None,
        }
    }

    fn params(&self, st: &AppState) -> Value {
        let [w, h] = whole(self.px);
        let c = self.color(st);
        let rgb = c.map_or([255, 255, 255], |c| [c.r, c.g, c.b]);
        json!({
            "width": w,
            "height": h,
            "unit": "pixels",
            "relative": false,
            "anchor": ANCHORS[self.anchor.min(8)],
            // The base command reads the anchor as two numbers.
            "ax": self.anchor % 3,
            "ay": self.anchor / 3,
            "extension": if c.is_some() { "color" } else { "transparent" },
            "color": rgb,
        })
    }
}

pub fn open_canvas_size(st: &mut AppState) {
    let old = st.doc_size().map(|v| v.max(1) as f64);
    let thumb = st.navigator_image([W as u32, VIEW_H as u32]);
    let d = Canvas { old, px: old, ppi: resolution(st), unit: Unit::Pixels, relative: false, anchor: 4, extension: 0, other: Rgba8::white(), thumb };
    st.open_dialog(CanvasSize(Rc::new(RefCell::new(d))));
}

/// The old picture on the new canvas. The parts that the command cuts are dim.
fn canvas_picture(ui: &Ui, d: &Canvas) -> El {
    let off = d.offset().map(|v| v as f32);
    let (new, old) = (d.px.map(|v| v as f32), d.old.map(|v| v as f32));
    // The box around both rectangles, in pixels of the new canvas.
    let lo = [0, 1].map(|i| off[i].min(0.0));
    let hi = [0, 1].map(|i| (off[i] + old[i]).max(new[i]));
    let k = ((W - 24.0) / (hi[0] - lo[0])).min((VIEW_H - 24.0) / (hi[1] - lo[1]));
    let start = [(W - (hi[0] - lo[0]) * k) * 0.5, (VIEW_H - (hi[1] - lo[1]) * k) * 0.5];
    let place = |p: [f32; 2], s: [f32; 2]| ([0, 1].map(|i| (start[i] + (p[i] - lo[i]) * k).round()), s.map(|v| (v * k).round().max(1.0)));
    let (cp, cs) = place([0.0, 0.0], new);
    let (ip, is) = place(off, old);
    let paper = d.color(ui.s).map_or(alpha(ui.t.text, 0.14), color_of);
    let mut out = el()
        .size(W, VIEW_H)
        .radius(size::R_BUTTON)
        .clip_rounded(size::R_BUTTON)
        .fill(ui.t.stage)
        .child(el().absolute(cp[0], cp[1]).size(cs[0], cs[1]).fill(paper));
    if let Some(p) = &d.thumb {
        out = out.child(el().absolute(ip[0], ip[1]).size(is[0], is[1]).pixels_fit(p, SurfaceFit::Fill));
    }
    // Four dim strips around the new canvas.
    let dim = alpha(ui.t.stage, 0.72);
    let (r, b) = (cp[0] + cs[0], cp[1] + cs[1]);
    for (x, y, w, h) in [(0.0, 0.0, W, cp[1]), (0.0, b, W, VIEW_H - b), (0.0, cp[1], cp[0], cs[1]), (r, cp[1], W - r, cs[1])] {
        if w >= 1.0 && h >= 1.0 {
            out = out.child(el().absolute(x, y).size(w, h).fill(dim));
        }
    }
    out.child(el().absolute(cp[0], cp[1]).size(cs[0], cs[1]).border(1.0, ui.t.accent))
}

const CELL: f32 = 28.0;

/// A small arrow in a cell of the anchor control. It shows to which side the canvas becomes larger or smaller.
fn arrow(ui: &Ui, dir: [f32; 2]) -> El {
    let (c, color) = (CELL * 0.5, ui.t.text2);
    let len = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt().max(1e-3);
    let [x, y] = [dir[0] / len, dir[1] / len];
    let tip = [c + x * 6.0, c + y * 6.0];
    let side = |s: f32| [tip[0] - x * 4.0 - y * 3.5 * s, tip[1] - y * 4.0 + x * 3.5 * s];
    let shape = Shape::new().line([c - x * 6.0, c - y * 6.0], tip, 1.4, LineCap::Round, color).line(tip, side(1.0), 1.4, LineCap::Round, color).line(
        tip,
        side(-1.0),
        1.4,
        LineCap::Round,
        color,
    );
    canvas(shape).size(CELL, CELL)
}

fn anchor_grid(ui: &Ui, d: &Canvas, shared: &Rc<RefCell<Canvas>>) -> El {
    let (ax, ay) = ((d.anchor % 3) as f32, (d.anchor / 3) as f32);
    let smaller = d.px[0] < d.old[0] || d.px[1] < d.old[1];
    (0..3).fold(col().gap(2.0), |c, y| {
        c.child((0..3).fold(row().gap(2.0), |r, x| {
            let i = y * 3 + x;
            let on = i == d.anchor;
            let v = [x as f32 - ax, y as f32 - ay];
            let near = v[0].abs() <= 1.0 && v[1].abs() <= 1.0;
            let mark = if on {
                el().size(CELL, CELL).child(el().absolute(CELL * 0.5 - 4.0, CELL * 0.5 - 4.0).size(8.0, 8.0).radius(4.0).fill(ui.t.on_accent))
            } else if near {
                arrow(ui, if smaller { [-v[0], -v[1]] } else { v })
            } else {
                el().size(CELL, CELL)
            };
            let s = shared.clone();
            let cell = el()
                .key(format!("canvas-anchor-{i}"))
                .role("radio")
                .help(format!("Keep the picture at this place: {}", ANCHOR_NAMES[i].to_lowercase()))
                .size(CELL, CELL)
                .radius(size::R_FIELD)
                .fill(if on { ui.t.accent } else { ui.t.control })
                .hit()
                .on_press(move |_: &mut AppState| s.borrow_mut().anchor = i)
                .child(mark);
            r.child(if on { cell } else { cell.hover(ui.t.control_hover) })
        }))
    })
}

impl Dialog for CanvasSize {
    fn title(&self, _st: &AppState) -> String {
        "Canvas size".into()
    }

    fn place(&self, st: &AppState) -> Place {
        let other = if self.0.borrow().extension == 5 { 40.0 } else { 0.0 };
        let h = VIEW_H
            + 8.0
            + 20.0
            + 12.0
            + 2.0 * (size::BUTTON_H + 8.0)
            + 40.0
            + 3.0 * CELL
            + 4.0
            + 8.0
            + 40.0
            + other
            + list_height(st, &["canvas-unit", "canvas-color"]);
        Place::Modal { w: W, h }
    }

    fn view(&self, ui: &Ui) -> El {
        let d = self.0.borrow();
        let field = |i: usize, key: &str, name: &str| {
            let s = self.0.clone();
            row().h(size::BUTTON_H).items_center().child(ui.num_field(key, name, d.num(i), FIELD_W, move |_: &mut AppState, v, phase| {
                if phase != Edit::Begin {
                    s.borrow_mut().set(i, v as f64);
                }
            }))
        };
        let (unit, relative, extension) = (self.0.clone(), self.0.clone(), self.0.clone());
        let mut out = col()
            .w(W)
            .gap(8.0)
            .child(canvas_picture(ui, &d))
            .child(change_line(ui, whole(d.old), whole(d.px)))
            .child(ui.gap(4.0))
            .child(row().w(W).justify_between().child(field(0, "canvas-width", "Width")).child(row().py(2.0).child(unit_field(
                ui,
                "canvas-unit",
                d.unit,
                move |_, u| unit.borrow_mut().unit = u,
            ))))
            .child(field(1, "canvas-height", "Height"))
            .child(ui.switch_row("canvas-relative", "Relative to the present size", d.relative, move |_, on| relative.borrow_mut().relative = on))
            .child(row().w(W).justify_between().child(row().h(CELL).items_center().child(ui.label2("Anchor"))).child(anchor_grid(ui, &d, &self.0)))
            .child(params::choice(ui, "canvas-color", "New area", &EXTENSIONS, d.extension, W, move |_, i| extension.borrow_mut().extension = i));
        if d.extension == 5 {
            let other = self.0.clone();
            out = out.child(params::color_row(ui, "canvas-other", "Color", d.other, move |_, c, phase| {
                if phase != Edit::Begin {
                    other.borrow_mut().other = c;
                }
            }));
        }
        out
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let d = self.0.clone();
        Some(ui.btn("canvas-reset", "Reset", Button::Quiet).on_press(move |st: &mut AppState| {
            st.commit_typing();
            let mut d = d.borrow_mut();
            (d.px, d.anchor) = (d.old, 4);
        }))
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        let d = self.0.borrow();
        whole(d.px) != whole(d.old)
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let p = self.0.borrow().params(st);
        finish(st, "image.canvasSize", p)
    }
}

pub fn scenes() -> Vec<Scene> {
    vec![
        ("image-size", |s| {
            open_image_size(s);
            s.with_dialog::<ImageSize>(|d, _| d.0.borrow_mut().set(0, 640.0));
        }),
        ("canvas-size", |s| {
            open_canvas_size(s);
            s.with_dialog::<CanvasSize>(|d, _| {
                let mut d = d.0.borrow_mut();
                d.set(0, 1400.0);
                d.set(1, 640.0);
                (d.anchor, d.extension) = (3, 3);
            });
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AppState {
        AppState::new(true)
    }

    #[test]
    fn a_new_image_size_is_one_step() {
        let mut st = state();
        let (old, steps) = (st.doc_size(), st.session().past.len());
        open_image_size(&mut st);
        st.with_dialog::<ImageSize>(|d, _| d.0.borrow_mut().set(0, old[0] as f64 / 2.0));
        st.confirm_dialog();
        assert!(st.dialog.is_none());
        assert_eq!(st.doc_size(), old.map(|v| (v as f64 / 2.0).round() as u32));
        assert_eq!(st.session().past.len(), steps + 1);
    }

    #[test]
    fn cancel_keeps_the_document() {
        let mut st = state();
        let (old, steps) = (st.doc_size(), st.session().past.len());
        open_image_size(&mut st);
        st.with_dialog::<ImageSize>(|d, _| d.0.borrow_mut().set(1, 99.0));
        st.cancel_dialog();
        open_canvas_size(&mut st);
        st.with_dialog::<CanvasSize>(|d, _| d.0.borrow_mut().set(1, 99.0));
        st.cancel_dialog();
        assert_eq!((st.doc_size(), st.session().past.len()), (old, steps));
    }

    #[test]
    fn a_new_canvas_size_is_one_step() {
        let mut st = state();
        let (old, steps) = (st.doc_size(), st.session().past.len());
        open_canvas_size(&mut st);
        st.with_dialog::<CanvasSize>(|d, _| {
            let mut d = d.0.borrow_mut();
            d.relative = true;
            d.set(0, 100.0);
            d.set(1, -20.0);
        });
        st.confirm_dialog();
        assert_eq!(st.doc_size(), [old[0] + 100, old[1] - 20]);
        assert_eq!(st.session().past.len(), steps + 1);
    }

    #[test]
    fn units_and_links_are_exact() {
        for u in Unit::ALL {
            let v = u.from_px(300.0, 1200.0, 96.0);
            assert!((u.to_px(v, 1200.0, 96.0) - 300.0).abs() < 1e-6, "{u:?}");
        }
        let mut st = state();
        open_image_size(&mut st);
        st.with_dialog::<ImageSize>(|d, _| {
            let mut d = d.0.borrow_mut();
            (d.old, d.px, d.ppi) = ([1200.0, 600.0], [1200.0, 600.0], 300.0);
            d.set(0, 600.0);
            assert_eq!(d.px, [600.0, 300.0]);
            d.linked = false;
            d.set(1, 200.0);
            assert_eq!(d.px, [600.0, 200.0]);
            // Without resampling the pixels stay and the print size changes the resolution.
            d.set_resample(false);
            d.unit = Unit::Inches;
            d.set(0, 8.0);
            assert_eq!((d.px, d.ppi), ([1200.0, 600.0], 150.0));
        });
    }

    #[test]
    fn the_anchor_places_the_picture() {
        let mut st = state();
        open_canvas_size(&mut st);
        st.with_dialog::<CanvasSize>(|d, _| {
            let mut d = d.0.borrow_mut();
            (d.old, d.px) = ([100.0, 100.0], [200.0, 300.0]);
            for (anchor, at) in [(0, [0.0, 0.0]), (4, [50.0, 100.0]), (8, [100.0, 200.0]), (5, [100.0, 100.0])] {
                d.anchor = anchor;
                assert_eq!(d.offset(), at);
            }
        });
    }
}
