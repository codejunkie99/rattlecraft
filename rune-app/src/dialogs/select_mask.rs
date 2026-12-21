//! The Select and Mask workspace: tools that find an object, and controls for the edge of the selection.
//!
//! The brushes work on a private session with one layer, so the document does not change before the person confirms. The
//! edge functions of the engine then calculate the visible result from this selection.

use std::sync::Arc;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::raster::{Mask8, Surface};
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::studio5::ai::progress::Progress;
use rattlecraft_engine::studio5::ai::segment::{Hint, ImageModel, Object};
use rattlecraft_engine::studio5::ai::subject;
use rattlecraft_engine::studio5::select::mask::{self, Combine};
use rattlecraft_engine::studio5::select::{channels, quick, refine, sources, view};
use rayon::prelude::*;
use rune::{El, Key, KeyEvent, Shape, row};

use super::workspace::{self as ws, INNER, Live, W};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::geometry::{Rect, ViewXform};
use crate::tools::{StageInput, Tool, handles};
use crate::ui::{Bar, Button, Edit, Look, Num, Ui, icons};

const VIEWS: [&str; 7] = ["Overlay", "Onion skin", "Marching ants", "On black", "On white", "Black and white", "On layers"];
const OVERLAY: usize = 0;
const ONION: usize = 1;
const ANTS: usize = 2;
const BLACK: usize = 3;
const WHITE: usize = 4;
const GRAY: usize = 5;
const LAYERS: usize = 6;

const OUTPUTS: [&str; 4] = ["Selection", "Layer mask", "New layer", "New layer with layer mask"];

/// The largest side of the picture that the workspace calculates for the canvas.
const SIDE: u32 = 1600;
const UNDO: usize = 30;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Brush {
    Quick,
    Edge,
    Object,
    Paint,
}

const BRUSHES: [Brush; 4] = [Brush::Quick, Brush::Edge, Brush::Object, Brush::Paint];

/// The values of the panel.
#[derive(Clone, PartialEq)]
struct Values {
    radius: f32,
    smart: bool,
    smooth: f32,
    feather: f32,
    contrast: f32,
    shift: f32,
    clean: bool,
    clean_amount: f32,
}

impl Default for Values {
    fn default() -> Self {
        Self { radius: 0.0, smart: false, smooth: 0.0, feather: 0.0, contrast: 0.0, shift: 0.0, clean: false, clean_amount: 100.0 }
    }
}

/// The picture and the selection in the size of the preview.
struct Small {
    img: Surface,
    /// The layers below the active layer, for the view "On layers".
    below: Option<Surface>,
    base: Mask8,
    /// Preview pixels for one document pixel.
    scale: f32,
}

pub struct SelectMask {
    img: Arc<Surface>,
    /// A document with the picture as its only layer. Its selection is the result of the tools.
    work: StudioSession,
    small: Small,
    strokes: Vec<refine::Stroke>,
    undo: Vec<(Option<Mask8>, Vec<refine::Stroke>)>,
    model: Option<Arc<ImageModel>>,
    v: Values,
    view: usize,
    opacity: f32,
    original: bool,
    output: usize,
    brush: Brush,
    add: bool,
    size: f32,
    /// The rectangle of the object tool on the stage.
    area: Option<Rect>,
    live: Live,
}

pub fn open(st: &mut AppState) {
    ws::start(st, |st| {
        if st.session().doc.layers.is_empty() {
            return Err("The document has no layer. Add a layer first.".into());
        }
        SelectMask::new(st)
    });
}

fn with(st: &mut AppState, f: impl FnOnce(&mut SelectMask, &mut AppState)) {
    st.with_dialog::<SelectMask>(f);
}

/// Changes the size of a mask. Each pixel is the mean of an area.
fn mask_to(m: &Mask8, w: u32, h: u32) -> Mask8 {
    if (m.w, m.h) == (w, h) {
        return m.clone_mask();
    }
    let span = |i: u32, n: u32, from: u32| {
        let a = (i as u64 * from as u64 / n as u64) as u32;
        (a, (((i as u64 + 1) * from as u64).div_ceil(n as u64) as u32).clamp(a + 1, from.max(a + 1)))
    };
    let mut out = Mask8::new(w, h, 0);
    out.data.par_chunks_mut(w.max(1) as usize).enumerate().for_each(|(y, line)| {
        let (y0, y1) = span(y as u32, h, m.h);
        for (x, o) in line.iter_mut().enumerate() {
            let (x0, x1) = span(x as u32, w, m.w);
            let sum: u32 = (y0..y1.min(m.h)).map(|y| (x0..x1.min(m.w)).map(|x| m.get(x, y) as u32).sum::<u32>()).sum();
            *o = (sum / ((y1 - y0) * (x1 - x0)).max(1)) as u8;
        }
    });
    out
}

/// Puts `top` with the mask over `below`.
fn over(below: &Surface, top: &Surface, m: &Mask8) -> Surface {
    let mut out = below.clone_surface();
    out.data.par_chunks_exact_mut(4).with_min_len(4096).zip(top.data.par_chunks_exact(4).with_min_len(4096)).zip(m.data.par_iter().with_min_len(4096)).for_each(|((o, t), m)| {
        let a = mask::mul(t[3], *m) as f32 / 255.0;
        let b = o[3] as f32 / 255.0 * (1.0 - a);
        if a + b > 0.0 {
            for k in 0..3 {
                o[k] = ((t[k] as f32 * a + o[k] as f32 * b) / (a + b)).round() as u8;
            }
            o[3] = ((a + b) * 255.0).round() as u8;
        }
    });
    out
}

/// The picture of the other layers. The visibility of the active layer changes only during the calculation.
fn without_active(st: &mut AppState) -> Surface {
    let i = st.session().active_layer_idx();
    let s = st.session_mut();
    let was = s.doc.layers.get_mut(i).map(|l| std::mem::replace(&mut l.flags.visible, false));
    let out = s.composite_output();
    if let (Some(l), Some(was)) = (s.doc.layers.get_mut(i), was) {
        l.flags.visible = was;
    }
    out
}

impl SelectMask {
    fn new(st: &mut AppState) -> Result<Self, String> {
        let s = st.session();
        // A layer without pixels, for example a shape or a group, shows the merged picture.
        let img = sources::image(s, false).or_else(|_| sources::image(s, true))?;
        let start = mask::current(s);
        let mut work = StudioSession::new_blank("Select and Mask", img.w, img.h, Rgba8::transparent());
        if let Some(l) = work.doc.layers.first_mut() {
            l.pixels = img.clone_surface();
        }
        let long = img.w.max(img.h);
        let small = ws::reduced(&img, SIDE);
        let mut d = Self {
            small: Small { below: None, base: Mask8::new(small.w, small.h, 0), scale: small.w as f32 / img.w.max(1) as f32, img: small },
            work,
            strokes: Vec::new(),
            undo: Vec::new(),
            model: None,
            v: Values::default(),
            view: OVERLAY,
            opacity: 60.0,
            original: false,
            output: 0,
            brush: Brush::Quick,
            add: true,
            size: (long as f32 / 24.0).clamp(4.0, 300.0).round(),
            area: None,
            live: Live::default(),
            img: Arc::new(img),
        };
        d.set_base(start);
        Ok(d)
    }

    fn base(&self) -> Option<Mask8> {
        mask::current(&self.work)
    }

    fn set_base(&mut self, m: Option<Mask8>) {
        let (w, h) = (self.small.img.w, self.small.img.h);
        self.small.base = m.as_ref().map_or_else(|| Mask8::new(w, h, 0), |m| mask_to(m, w, h));
        self.work.doc.has_selection = m.is_some();
        self.work.doc.selection = m.unwrap_or_else(|| Mask8::new(1, 1, 0));
    }

    /// Reads the selection of the tools again after a stroke.
    fn read(&mut self) {
        let m = self.base();
        self.set_base(m);
    }

    fn remember(&mut self) {
        if self.undo.len() == UNDO {
            self.undo.remove(0);
        }
        self.undo.push((self.base(), self.strokes.clone()));
    }

    fn step_back(&mut self, st: &mut AppState) {
        if let Some((m, strokes)) = self.undo.pop() {
            self.strokes = strokes;
            self.set_base(m);
            self.refresh(st, Edit::End);
        }
    }

    fn is_empty(&self) -> bool {
        self.strokes.is_empty() && !self.work.doc.has_selection
    }

    /// The options of the engine for a picture with this scale.
    fn options(&self, scale: f32) -> refine::Options {
        let strokes = self.strokes.iter().map(|s| refine::Stroke {
            brush: s.brush,
            radius: s.radius * scale,
            points: s.points.iter().map(|p| (p.0 * scale, p.1 * scale)).collect(),
        });
        refine::Options {
            radius: self.v.radius * scale,
            smart_radius: self.v.smart,
            strokes: strokes.collect(),
            smooth: self.v.smooth * scale,
            feather: self.v.feather * scale,
            contrast: self.v.contrast,
            shift_edge: self.v.shift,
            decontaminate: (self.v.clean && self.output > 1).then_some(self.v.clean_amount / 100.0),
        }
    }

    /// Calculates the picture for the canvas.
    fn refresh(&mut self, st: &mut AppState, phase: Edit) {
        if phase == Edit::Begin || !self.live.due(phase) {
            return;
        }
        if self.view == LAYERS && self.small.below.is_none() {
            let below = without_active(st);
            self.small.below = Some(ws::resized(&ws::reduced(&below, SIDE), self.small.img.w, self.small.img.h));
        }
        let out = self.live.time(|| {
            if self.original {
                return self.img.clone_surface();
            }
            let o = self.options(self.small.scale);
            let s = &self.small;
            let m = refine::refine(&s.img, &s.base, &o);
            let clean = o.decontaminate.map(|k| refine::decontaminate(&s.img, &m, k));
            let img = clean.as_ref().unwrap_or(&s.img);
            let faded = |k: f32| mask::map(&m, |v| (255.0 - (255 - v) as f32 * k).round() as u8);
            let k = self.opacity / 100.0;
            let out = match self.view {
                ONION => view::render(view::View::OnLayers, img, &faded(k), Rgba8::black()),
                ANTS => view::render(view::View::MarchingAnts, img, &m, Rgba8::black()),
                BLACK => view::render(view::View::OnBlack, img, &faded(k), Rgba8::black()),
                WHITE => view::render(view::View::OnWhite, img, &faded(k), Rgba8::black()),
                GRAY => view::render(view::View::BlackWhite, img, &m, Rgba8::black()),
                LAYERS => over(s.below.as_ref().unwrap_or(&Surface::blank(img.w, img.h)), img, &m),
                _ => view::render(view::View::Overlay, img, &m, Rgba8::new(226, 60, 60, (k * 255.0) as u8)),
            };
            ws::resized(&out, self.img.w, self.img.h)
        });
        st.override_view = Some(out);
        st.touch();
    }

    fn set(&mut self, st: &mut AppState, phase: Edit, f: impl FnOnce(&mut Values)) {
        if phase != Edit::Begin {
            f(&mut self.v);
            self.refresh(st, phase);
        }
    }

    // ---- Tools ----

    fn combine(&mut self, st: &mut AppState, m: &Mask8) {
        let op = if self.add { Combine::Add } else { Combine::Subtract };
        let old = self.base().unwrap_or_else(|| Mask8::new(self.img.w, self.img.h, 0));
        let out = mask::combine(&old, m, op);
        let some = out.data.par_iter().any(|v| *v > 0);
        self.set_base(some.then_some(out));
        self.refresh(st, Edit::End);
    }

    fn model(&mut self) -> Arc<ImageModel> {
        let img = &self.img;
        self.model.get_or_insert_with(|| Arc::new(ImageModel::new(img.clone_surface()))).clone()
    }

    fn select_object(&mut self, st: &mut AppState, hint: Hint) {
        let found = Object::select(self.model(), vec![hint]);
        match found {
            Ok(o) => {
                self.remember();
                let m = o.mask().clone();
                self.combine(st, &m);
            }
            Err(e) => st.error(format!("No object found. {e}")),
        }
    }

    fn select_subject(&mut self, st: &mut AppState) {
        let model = self.model();
        let found = subject::find(&model, 1, &Progress::default().whole());
        match found.map(|list| list.into_iter().next()) {
            Ok(Some(c)) => {
                self.remember();
                let m = c.object.mask().clone();
                self.add = true;
                self.set_base(None);
                self.combine(st, &m);
            }
            Ok(None) => st.info("No clear subject found. Draw a rectangle around the object with the object tool."),
            Err(e) => st.error(format!("The subject search stopped. {e}")),
        }
    }

    fn paint(&mut self, from: [f32; 2], to: [f32; 2]) {
        let (w, h) = (self.img.w, self.img.h);
        if !self.work.doc.has_selection {
            self.work.doc.selection = Mask8::new(w, h, 0);
            self.work.doc.has_selection = true;
        }
        let r = self.size * 0.5;
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        let len = dx * dx + dy * dy;
        let m = &mut self.work.doc.selection;
        let range = |a: f32, b: f32, n: u32| ((a.min(b) - r - 1.0).clamp(0.0, n as f32) as u32, (a.max(b) + r + 2.0).clamp(0.0, n as f32) as u32);
        let ((x0, x1), (y0, y1)) = (range(from[0], to[0], w), range(from[1], to[1], h));
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f32 + 0.5 - from[0], y as f32 + 0.5 - from[1]);
                let t = if len > 0.0 { ((px * dx + py * dy) / len).clamp(0.0, 1.0) } else { 0.0 };
                let cover = ((r + 0.5 - (px - t * dx).hypot(py - t * dy)).clamp(0.0, 1.0) * 255.0) as u8;
                if cover > 0 {
                    let old = m.get(x, y);
                    m.set(x, y, if self.add { old.max(cover) } else { old.min(255 - cover) });
                }
            }
        }
    }

    fn stroke(&mut self, st: &mut AppState, e: &StageInput) {
        let phase = if e.up() { Edit::End } else { Edit::Change };
        match self.brush {
            Brush::Quick => {
                if e.down() {
                    self.remember();
                    if !self.add && !self.work.doc.has_selection {
                        st.info("There is no selection to remove from. Select an area first.");
                        return;
                    }
                    let mode = if self.add { Combine::Add } else { Combine::Subtract };
                    if let Err(e) = quick::begin(&mut self.work, quick::Options { mode, auto_enhance: true, sample_all_layers: false }) {
                        st.error(format!("The brush did not start. {e}"));
                        return;
                    }
                }
                // Without a stroke, for example after a message, the rest of the drag has no effect.
                if self.work.v5.select.stroke.is_none() {
                    return;
                }
                let _ = quick::extend(&mut self.work, &[(e.last[0], e.last[1]), (e.doc[0], e.doc[1])], self.size * 0.5);
                if e.up() {
                    let _ = quick::finish(&mut self.work);
                    self.work.past.clear();
                }
                self.read();
            }
            Brush::Edge => {
                if e.down() {
                    self.remember();
                    let brush = if self.add { refine::Brush::Refine } else { refine::Brush::Restore };
                    self.strokes.push(refine::Stroke { brush, radius: self.size * 0.5, points: Vec::new() });
                }
                if let Some(s) = self.strokes.last_mut() {
                    s.points.push((e.doc[0], e.doc[1]));
                }
            }
            Brush::Paint => {
                if e.down() {
                    self.remember();
                }
                self.paint(if e.down() { e.doc } else { e.last }, e.doc);
                self.read();
            }
            Brush::Object => {
                self.area = Some(Rect::from_points(e.start_at, e.at));
                if e.up() {
                    self.area = None;
                    let (a, b) = (e.start, e.doc);
                    let hint = if e.moved {
                        Hint::Rect([a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])])
                    } else {
                        Hint::Stroke { points: vec![b], radius: self.size * 0.25, add: true }
                    };
                    self.select_object(st, hint);
                }
                return;
            }
        }
        self.refresh(st, phase);
    }

    fn slider(&self, ui: &Ui, key: &str, name: &str, n: Num, default: f32, set: fn(&mut Values, f32)) -> El {
        ui.slider(key, name, n, default, INNER, move |st, v, phase| with(st, |d, st| d.set(st, phase, |values| set(values, v))))
    }

    fn write(&self, st: &mut AppState, m: Mask8) -> Result<(), String> {
        const LABEL: &str = "Select and Mask";
        if self.output == 0 {
            st.edit_once(LABEL, |s| {
                s.doc.has_selection = true;
                s.doc.selection = m;
            });
            return Ok(());
        }
        let l = st.active_layer().ok_or("The document has no layer.")?;
        if self.output == 1 && l.flags.locked_all {
            return Err("The layer is locked. Unlock it, or select another output.".into());
        }
        let name = format!("{} cut-out", String::from_utf8_lossy(&l.name));
        let clean = (self.v.clean && self.output > 1).then(|| refine::decontaminate(&self.img, &m, self.v.clean_amount / 100.0));
        let mut px = clean.unwrap_or_else(|| self.img.clone_surface());
        let output = self.output;
        st.edit_once(LABEL, |s| {
            let i = s.active_layer_idx();
            s.doc.has_selection = false;
            s.doc.selection = Mask8::new(1, 1, 0);
            if output == 2 {
                px.data.par_chunks_exact_mut(4).with_min_len(4096).zip(m.data.par_iter().with_min_len(4096)).for_each(|(c, a)| c[3] = mask::mul(c[3], *a));
            }
            if output > 1 {
                if let Some(l) = s.doc.layers.get_mut(i) {
                    l.flags.visible = false;
                }
                channels::add_layer(s, &name, px);
            }
            let i = s.active_layer_idx();
            if let Some(l) = s.doc.layers.get_mut(i).filter(|_| output != 2) {
                l.has_mask = true;
                l.flags.mask_enabled = true;
                l.mask = m;
            }
        });
        Ok(())
    }
}

impl Dialog for SelectMask {
    fn title(&self, _st: &AppState) -> String {
        "Select and Mask".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Workspace { w: W }
    }

    fn view(&self, ui: &Ui) -> El {
        let names: Vec<String> = VIEWS.map(String::from).to_vec();
        let mut look = ws::group_body().child(ui.prop_row(
            "Show",
            ui.select_inline("sm-view", &names, Some(self.view), 200.0, |st, i| {
                with(st, |d, st| {
                    d.view = i;
                    d.original = false;
                    d.refresh(st, Edit::End);
                });
            }),
        ));
        if matches!(self.view, OVERLAY | ONION | BLACK | WHITE) {
            let name = if self.view == ONION { "Transparency" } else { "Opacity" };
            look = look.child(ui.slider("sm-opacity", name, Num::percent(self.opacity), 60.0, INNER, |st, v, phase| {
                with(st, |d, st| {
                    if phase != Edit::Begin {
                        d.opacity = v;
                        d.refresh(st, phase);
                    }
                });
            }));
        }
        look = look.child(ui.switch_row("sm-original", "Show the original picture", self.original, |st, on| {
            with(st, |d, st| {
                d.original = on;
                d.refresh(st, Edit::End);
            });
        }));

        let v = &self.v;
        let edge = ws::group_body()
            .child(self.slider(ui, "sm-radius", "Radius", Num::new(v.radius, 0.0, 250.0, "px").step(0.5, 1).curve(3.0), 0.0, |v, x| v.radius = x))
            .child(ui.switch_row("sm-smart", "Smart radius", v.smart, |st, on| with(st, |d, st| d.set(st, Edit::End, |v| v.smart = on))));
        let global = ws::group_body()
            .child(self.slider(ui, "sm-smooth", "Smooth", Num::new(v.smooth, 0.0, 100.0, ""), 0.0, |v, x| v.smooth = x))
            .child(self.slider(ui, "sm-feather", "Feather", Num::new(v.feather, 0.0, 250.0, "px").step(0.1, 1).curve(3.0), 0.0, |v, x| v.feather = x))
            .child(self.slider(ui, "sm-contrast", "Contrast", Num::percent(v.contrast), 0.0, |v, x| v.contrast = x))
            .child(self.slider(ui, "sm-shift", "Shift edge", Num::new(v.shift, -100.0, 100.0, "%"), 0.0, |v, x| v.shift = x))
            .child(
                row()
                    .gap(8.0)
                    .pt(4.0)
                    .child(ui.btn("sm-clear", "Clear", Button::Secondary).on_press(|st: &mut AppState| {
                        with(st, |d, st| {
                            d.remember();
                            d.strokes.clear();
                            d.set_base(None);
                            d.refresh(st, Edit::End);
                        });
                    }))
                    .child(ui.btn("sm-invert", "Invert", Button::Secondary).on_press(|st: &mut AppState| {
                        with(st, |d, st| {
                            d.remember();
                            let m = d.base().unwrap_or_else(|| Mask8::new(d.img.w, d.img.h, 0));
                            d.set_base(Some(mask::inverse(&m)));
                            d.refresh(st, Edit::End);
                        });
                    })),
            );
        let outputs: Vec<String> = OUTPUTS.map(String::from).to_vec();
        let mut output = ws::group_body().child(ui.prop_row(
            "Output to",
            ui.select_inline("sm-output", &outputs, Some(self.output), 200.0, |st, i| {
                with(st, |d, st| {
                    d.output = i;
                    d.refresh(st, Edit::End);
                });
            }),
        ));
        if self.output > 1 {
            output = output.child(ui.switch_row("sm-clean", "Decontaminate colors", v.clean, |st, on| with(st, |d, st| d.set(st, Edit::End, |v| v.clean = on))));
            if v.clean {
                output = output.child(self.slider(ui, "sm-clean-amount", "Amount", Num::percent(v.clean_amount), 100.0, |v, x| v.clean_amount = x));
            }
        }
        let body = rune::col()
            .w(W)
            .child(ui.section("View"))
            .child(look)
            .child(ui.gap(12.0))
            .child(ui.hr())
            .child(ui.section("Edge detection"))
            .child(edge)
            .child(ui.gap(12.0))
            .child(ui.hr())
            .child(ui.section("Global refinements"))
            .child(global)
            .child(ui.gap(12.0))
            .child(ui.hr())
            .child(ui.section("Output"))
            .child(output)
            .child(ui.gap(16.0));
        ui.panel_body("sm-body", body).h_full()
    }

    fn bar(&self, ui: &Ui, bar: Bar) -> El {
        let _ = ui;
        let current = BRUSHES.iter().position(|b| *b == self.brush).unwrap_or(0);
        let (plus, minus) = if self.brush == Brush::Edge { ("Refine the edge", "Restore the edge") } else { ("Add to the selection", "Remove from the selection") };
        let bar = bar
            .title(&icons::MASK, "Select and Mask")
            .sep()
            .icons(
                "sm-tool",
                &[
                    (&icons::QUICK_SELECT, "Quick selection brush"),
                    (&icons::SMUDGE, "Refine edge brush"),
                    (&icons::OBJECT_SELECT, "Object selection"),
                    (&icons::BRUSH, "Brush"),
                ],
                current,
                |st, i| with(st, |d, _| d.brush = BRUSHES[i.min(3)]),
            )
            .icons("sm-mode", &[(&icons::AREA_ADD, plus), (&icons::AREA_SUBTRACT, minus)], !self.add as usize, |st, i| with(st, |d, _| d.add = i == 0));
        let bar = if self.brush == Brush::Object {
            bar
        } else {
            bar.num("sm-size", "Size", Num::new(self.size, 1.0, 1000.0, "px").curve(3.0), "1000px", |st, v, _| with(st, |d, _| d.size = v))
        };
        bar.sep()
            .button("sm-subject", "Select subject", Button::Secondary, Look::Idle, |st| with(st, |d, st| d.select_subject(st)))
            .note(match self.brush {
                Brush::Quick => "Paint on the object. The selection grows to its edges.",
                Brush::Edge => "Paint on hair, fur or another soft edge.",
                Brush::Object => "Draw a rectangle around the object, or press on it.",
                Brush::Paint => "Paint the selection.",
            })
            .finish()
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let button = |key: &str, icon, name: &str, on: bool, f: fn(&mut SelectMask, &mut AppState)| {
            let b = ui.icon_btn(key, icon, name, Look::enabled(on));
            if on { b.on_press(move |st: &mut AppState| with(st, f)) } else { b }
        };
        let changed = self.v != Values::default();
        Some(row().gap(2.0).items_center().child(button("sm-undo", &icons::UNDO, "Undo the last stroke", !self.undo.is_empty(), |d, st| d.step_back(st))).child(button(
            "sm-reset",
            &icons::RESET,
            "Reset the edge values",
            changed,
            |d, st| d.set(st, Edit::End, |v| *v = Values::default()),
        )))
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        !self.is_empty()
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        let base = self.base().unwrap_or_else(|| Mask8::new(self.img.w, self.img.h, 0));
        let m = refine::refine(&self.img, &base, &self.options(1.0));
        if m.data.par_iter().all(|v| *v == 0) {
            st.error("The selection is empty. Select an object, or cancel.");
            return false;
        }
        match self.write(st, m) {
            Ok(()) => true,
            Err(e) => {
                st.error(e);
                false
            }
        }
    }

    fn stage_input(&mut self, st: &mut AppState, e: &StageInput) -> bool {
        if matches!(st.tools.tool, Tool::Hand | Tool::Zoom) {
            return false;
        }
        if e.cancelled {
            // A stroke that the system stopped must not stay.
            self.area = None;
            self.work.v5.select.stroke = None;
            if self.brush != Brush::Object {
                self.step_back(st);
            }
            return true;
        }
        self.stroke(st, e);
        true
    }

    fn overlay(&self, ui: &Ui, xf: &ViewXform, shape: Shape) -> Shape {
        if self.brush != Brush::Object {
            return ws::brush_ring(ui, xf, shape, self.size);
        }
        match self.area {
            Some(r) => handles::dashes(shape, &r.corners(), true),
            None => shape,
        }
    }

    fn key(&mut self, st: &mut AppState, e: &KeyEvent) -> bool {
        match &e.key {
            Key::Command('z') if !self.undo.is_empty() => self.step_back(st),
            Key::Text(t) if t == "[" => self.size = (self.size * 0.85 - 0.5).max(1.0).round(),
            Key::Text(t) if t == "]" => self.size = (self.size * 1.18 + 0.5).min(1000.0).round(),
            Key::Text(t) if t.eq_ignore_ascii_case("f") => {
                self.view = (self.view + 1) % VIEWS.len();
                self.refresh(st, Edit::End);
            }
            _ => return false,
        }
        true
    }
}

pub fn scenes() -> Vec<(&'static str, fn() -> AppState)> {
    fn scene(f: impl FnOnce(&mut SelectMask, &mut AppState)) -> AppState {
        let mut st = ws::picture();
        open(&mut st);
        with(&mut st, |d, st| {
            let (w, h) = (d.img.w as f32, d.img.h as f32);
            d.select_object(st, Hint::Rect([w * 0.04, h * 0.48, w * 0.96, h * 0.98]));
            f(d, st);
            d.refresh(st, Edit::End);
        });
        st
    }
    vec![
        ("select-mask", || scene(|d, _| (d.v.radius, d.v.smart, d.v.contrast) = (6.0, true, 12.0))),
        ("select-mask-output", || {
            scene(|d, _| {
                (d.view, d.output, d.v.clean) = (BLACK, 3, true);
                (d.v.radius, d.brush) = (4.0, Brush::Object);
            })
        }),
        ("select-mask-empty", || {
            let mut st = ws::picture();
            open(&mut st);
            st
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A red disc on a green area.
    fn disc() -> AppState {
        let mut st = AppState::new(true);
        let mut s = StudioSession::new_blank("Disc", 160, 120, Rgba8::new(40, 140, 60, 255));
        for y in 0..120 {
            for x in 0..160 {
                if (x as f32 - 80.0).hypot(y as f32 - 60.0) < 30.0 {
                    s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(210, 40, 30, 255));
                }
            }
        }
        st.add_doc(s);
        st
    }

    fn area(m: &Mask8) -> f32 {
        m.data.iter().map(|v| *v as f32 / 255.0).sum()
    }

    fn drag(st: &mut AppState, from: [f32; 2], to: [f32; 2]) {
        let xf = st.xform();
        let input = |doc: [f32; 2], last: [f32; 2], phase, moved| StageInput {
            doc,
            at: xf.to_stage(doc),
            last,
            start: from,
            start_at: xf.to_stage(from),
            phase,
            moved,
            cancelled: false,
            pen: Default::default(),
            time: std::time::Instant::now(),
            xf,
        };
        let mid = [(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5];
        for e in [input(from, from, rune::Phase::Down, false), input(mid, from, rune::Phase::Move, true), input(to, mid, rune::Phase::Up, from != to)] {
            with(st, |d, st| assert!(d.stage_input(st, &e)));
        }
    }

    #[test]
    fn the_quick_brush_finds_the_disc_and_confirm_is_one_undo_step() {
        let mut st = disc();
        let steps = st.session().past.len();
        open(&mut st);
        with(&mut st, |d, _| d.size = 16.0);
        drag(&mut st, [66.0, 60.0], [94.0, 60.0]);
        assert!(!st.session().doc.has_selection && st.override_view.is_some());
        assert!(st.confirm_dialog());
        let s = st.session();
        let want = std::f32::consts::PI * 900.0;
        assert!((area(&s.doc.selection) - want).abs() < want * 0.12, "{} {want}", area(&s.doc.selection));
        assert_eq!((s.past.len(), st.override_view.is_none()), (steps + 1, true));
        st.cmd("edit.undo");
        assert!(!st.session().doc.has_selection);
    }

    #[test]
    fn each_output_makes_the_expected_layer() {
        for output in 0..4 {
            let mut st = disc();
            open(&mut st);
            with(&mut st, |d, _| (d.brush, d.output) = (Brush::Object, output));
            drag(&mut st, [40.0, 20.0], [120.0, 100.0]);
            assert!(st.confirm_dialog(), "{output}");
            let doc = &st.session().doc;
            let l = &doc.layers[doc.active_layer];
            assert_eq!((doc.has_selection, doc.layers.len(), l.has_mask), (output == 0, if output > 1 { 2 } else { 1 }, output % 2 == 1), "{output}");
            if output > 1 {
                assert!(!doc.layers[0].flags.visible);
            }
            if output == 2 {
                assert_eq!((l.pixels.get_pixel(2, 2).a, l.pixels.get_pixel(80, 60).a), (0, 255));
            }
            assert_eq!(st.session().past.len(), 1, "{output}");
        }
    }

    #[test]
    fn the_brush_paints_removes_and_goes_back() {
        let mut st = disc();
        open(&mut st);
        with(&mut st, |d, _| (d.brush, d.size) = (Brush::Paint, 20.0));
        drag(&mut st, [30.0, 30.0], [60.0, 30.0]);
        let one = with_area(&mut st);
        assert!((one - (30.0 * 20.0 + 314.0)).abs() < 30.0, "{one}");
        with(&mut st, |d, _| d.add = false);
        drag(&mut st, [30.0, 30.0], [30.0, 30.0]);
        assert!(with_area(&mut st) < one - 250.0);
        with(&mut st, |d, st| assert!(d.key(st, &KeyEvent { key: Key::Command('z'), mods: Default::default() })));
        assert_eq!(with_area(&mut st), one);
        assert!(st.cancel_dialog());
        assert!(!st.session().doc.has_selection && st.override_view.is_none() && !st.session().dirty);
    }

    fn with_area(st: &mut AppState) -> f32 {
        let mut out = 0.0;
        with(st, |d, _| out = d.base().map_or(0.0, |m| area(&m)));
        out
    }

    #[test]
    fn the_edge_values_change_the_result_and_all_views_work() {
        let mut st = disc();
        st.run("select.rect", serde_json::json!({"x": 50, "y": 30, "w": 60, "h": 60}));
        open(&mut st);
        assert_eq!(with_area(&mut st), 3600.0, "the workspace starts with the selection of the document");
        with(&mut st, |d, st| {
            d.set(st, Edit::End, |v| v.shift = 100.0);
            for i in 0..VIEWS.len() {
                d.view = i;
                d.refresh(st, Edit::End);
                let v = st.override_view.as_ref().map(|v| (v.w, v.h));
                assert_eq!(v, Some((160, 120)));
            }
        });
        st.confirm_dialog();
        assert!(area(&st.session().doc.selection) > 5000.0);
    }

    #[test]
    fn small_and_unusual_documents_are_safe() {
        let mut st = AppState::new(true);
        st.add_doc(StudioSession::new_blank("One", 1, 1, Rgba8::white()));
        open(&mut st);
        drag(&mut st, [0.5, 0.5], [0.5, 0.5]);
        with(&mut st, |d, _| d.brush = Brush::Object);
        drag(&mut st, [0.0, 0.0], [1.0, 1.0]);
        st.cancel_dialog();
        st.session_mut().doc.layers.clear();
        open(&mut st);
        assert!(st.dialog.is_none());
        assert_eq!(mask_to(&Mask8::new(5, 3, 200), 2, 2).data, [200; 4]);
    }

    #[test]
    fn an_empty_selection_cannot_be_confirmed() {
        let mut st = disc();
        open(&mut st);
        with(&mut st, |d, st| assert!(!d.can_confirm(st)));
        assert!(st.dialog.is_some());
    }
}
