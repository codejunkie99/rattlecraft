//! The Liquify workspace: brushes that move the pixels of the active layer.
//!
//! A stroke changes only a displacement field. The engine then renders the changed area, and the workspace copies this
//! area to the canvas. So the time for one event depends on the brush and not on the picture.

use rattlecraft_engine::raster::Surface;
use rattlecraft_engine::studio5::warp::geom::{IRect, v2};
use rattlecraft_engine::studio5::warp::liquify::{Brush, MaskOp, Tool as Warp};
use rattlecraft_engine::studio5::warp::liquify_session::{LiquifySession, MaskSource};
use rayon::prelude::*;
use rune::{El, Icon, Key, KeyEvent, LineCap, Shape, col, row};

use super::workspace::{self as ws, INNER, W};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::geometry::ViewXform;
use crate::tools::{StageInput, Tool};
use crate::ui::kit::alpha;
use crate::ui::tokens::rgb;
use crate::ui::{Bar, Button, Look, Num, Ui, icons};

static TOOLS: [(Warp, &Icon, &str); 11] = [
    (Warp::ForwardWarp, &icons::LIQUIFY, "Forward warp"),
    (Warp::Reconstruct, &icons::RESET, "Reconstruct"),
    (Warp::Smooth, &icons::BLUR, "Smooth"),
    (Warp::TwirlClockwise, &icons::REDO, "Twirl right"),
    (Warp::TwirlCounterclockwise, &icons::UNDO, "Twirl left"),
    (Warp::Pucker, &icons::MINUS, "Pucker"),
    (Warp::Bloat, &icons::PLUS, "Bloat"),
    (Warp::PushLeft, &icons::ARROW_LEFT, "Push left"),
    (Warp::PushRight, &icons::CHEVRON_RIGHT, "Push right"),
    (Warp::FreezeMask, &icons::LOCK, "Freeze"),
    (Warp::ThawMask, &icons::UNLOCK, "Thaw"),
];

/// A press without a movement runs this number of time steps, so that it has a visible effect.
const PRESS_STEPS: usize = 6;
/// The color of frozen areas.
const FROZEN: [u8; 3] = [226, 60, 60];

pub struct Liquify {
    /// `None` only while the result goes to the document.
    work: Option<LiquifySession>,
    /// The picture of the other layers.
    below: Surface,
    tool: Warp,
    brush: Brush,
    pin: bool,
    mesh: bool,
    backdrop: bool,
    show_frozen: bool,
    /// How much the button "Reconstruct" removes, in percent.
    amount: f32,
}

pub fn open(st: &mut AppState) {
    ws::start(st, |st| {
        let work = LiquifySession::begin(st.session()).map_err(|e| format!("{}.", e.trim_end_matches('.')))?;
        let below = ws::without_active(st);
        let long = below.w.max(below.h) as f32;
        let brush = Brush { size: (long / 8.0).clamp(8.0, 600.0).round(), ..Brush::default() };
        let mut d = Liquify {
            work: Some(work),
            below,
            tool: Warp::ForwardWarp,
            brush,
            pin: true,
            mesh: false,
            backdrop: true,
            show_frozen: true,
            amount: 50.0,
        };
        d.paint_all(st);
        Ok(d)
    });
}

fn with(st: &mut AppState, f: impl FnOnce(&mut Liquify, &mut AppState)) {
    st.with_dialog::<Liquify>(f);
}

impl Liquify {
    fn paint_all(&mut self, st: &mut AppState) {
        let area = IRect::from_size(0, 0, self.below.w, self.below.h);
        self.paint(st, area);
    }

    /// Copies an area of the result to the canvas.
    fn paint(&self, st: &mut AppState, area: IRect) {
        let Some(work) = &self.work else { return };
        let img = work.preview();
        let (w, h) = (self.below.w, self.below.h);
        let area = area.intersect(&IRect::from_size(0, 0, w, h));
        let mut view = st.override_view.take().filter(|v| (v.w, v.h) == (w, h)).unwrap_or_else(|| Surface::blank(w, h));
        if !area.is_empty() {
            let frozen = (self.show_frozen && work.liquify().is_frozen()).then(|| work.freeze_image(area));
            let line = w as usize * 4;
            let (x0, x1) = (area.x0 as usize, area.x1 as usize);
            view.data.par_chunks_mut(line).enumerate().skip(area.y0 as usize).take(area.h() as usize).for_each(|(y, out)| {
                for x in x0..x1 {
                    let i = x * 4;
                    let under = &self.below.data[y * line + i..][..4];
                    let mut c = if self.backdrop { [under[0], under[1], under[2], under[3]] } else { [0; 4] };
                    if img.rect.contains(x as i32, y as i32) {
                        let k = (y as i32 - img.rect.y0) as usize * img.rect.w() as usize + (x as i32 - img.rect.x0) as usize;
                        c = over(c, img.px.get(k).copied().unwrap_or_default());
                    }
                    if let Some(m) = &frozen {
                        let k = (y - area.y0 as usize) * (x1 - x0) + x - x0;
                        let a = m.px.get(k).copied().unwrap_or(0) / 2;
                        c = over(c, [FROZEN[0], FROZEN[1], FROZEN[2], a]);
                    }
                    out[i..i + 4].copy_from_slice(&c);
                }
            });
        }
        st.override_view = Some(view);
        st.touch();
    }

    /// Runs a change of the field and shows its area.
    fn change(&mut self, st: &mut AppState, f: impl FnOnce(&mut LiquifySession) -> IRect) {
        if let Some(work) = &mut self.work {
            let area = f(work);
            self.paint(st, area);
        }
    }

    fn undo(&mut self, st: &mut AppState, redo: bool) {
        self.change(st, |w| if redo { w.redo() } else { w.undo() }.unwrap_or(IRect::EMPTY));
        // The undo step can also change the freeze mask outside of the area of the pixels.
        self.paint_all(st);
    }

    fn reconstruct(&mut self, st: &mut AppState) {
        let percent = self.amount;
        self.change(st, |w| w.reconstruct(percent));
    }

    fn is_changed(&self) -> bool {
        self.work.as_ref().is_some_and(|w| w.liquify().field().max_displacement() > 0.01)
    }

    fn freeze(&mut self, st: &mut AppState, f: impl FnOnce(&mut LiquifySession, &AppState) -> Result<IRect, String>) {
        if let Some(work) = &mut self.work {
            if let Err(e) = f(work, st) {
                st.error(format!("{e}."));
            }
        }
        self.paint_all(st);
    }

    fn brush_slider(&self, ui: &Ui, key: &str, name: &str, n: Num, default: f32, set: fn(&mut Brush, f32)) -> El {
        ui.slider(key, name, n, default, INNER, move |st, v, _| with(st, |d, _| set(&mut d.brush, v)))
    }

    fn switch(&self, ui: &Ui, key: &str, name: &str, on: bool, set: fn(&mut Liquify, bool)) -> El {
        ui.switch_row(key, name, on, move |st, on| {
            with(st, |d, st| {
                set(d, on);
                if let Some(w) = &mut d.work {
                    w.set_pin_edges(d.pin);
                }
                d.paint_all(st);
            });
        })
    }
}

/// Puts a color with alpha over another color.
fn over(b: [u8; 4], t: [u8; 4]) -> [u8; 4] {
    match t[3] {
        0 => b,
        255 => t,
        a => {
            let (wa, wb) = (a as u32 * 255, b[3] as u32 * (255 - a as u32));
            let sum = (wa + wb).max(1);
            let mix = |k: usize| ((t[k] as u32 * wa + b[k] as u32 * wb + sum / 2) / sum) as u8;
            [mix(0), mix(1), mix(2), ((sum + 127) / 255) as u8]
        }
    }
}

impl Dialog for Liquify {
    fn title(&self, _st: &AppState) -> String {
        "Liquify".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Workspace { w: W }
    }

    fn view(&self, ui: &Ui) -> El {
        let cells = TOOLS.iter().map(|&(tool, ic, name)| {
            ws::tool_cell(ui, format!("liquify-{}", tool.name()), ic, name, self.tool == tool, ws::HALF, move |st| with(st, |d, _| d.tool = tool))
        });
        let b = &self.brush;
        let brush = ws::group_body()
            .child(self.brush_slider(ui, "liquify-size", "Size", Num::new(b.size, 1.0, 5000.0, "px").curve(3.0), 100.0, |b, v| b.size = v))
            .child(self.brush_slider(ui, "liquify-pressure", "Pressure", Num::new(b.pressure, 1.0, 100.0, ""), 100.0, |b, v| b.pressure = v))
            .child(self.brush_slider(ui, "liquify-density", "Density", Num::new(b.density, 0.0, 100.0, ""), 50.0, |b, v| b.density = v))
            .child(self.brush_slider(ui, "liquify-rate", "Rate", Num::new(b.rate, 0.0, 100.0, ""), 80.0, |b, v| b.rate = v));

        let changed = self.is_changed();
        let rebuild = ui.btn_look("liquify-reconstruct", "Reconstruct", Button::Secondary, Look::enabled(changed));
        let rebuild = if changed { rebuild.on_press(|st: &mut AppState| with(st, |d, st| d.reconstruct(st))) } else { rebuild };
        let restore = ui.btn_look("liquify-restore", "Restore all", Button::Secondary, Look::enabled(changed));
        let restore = if changed { restore.on_press(|st: &mut AppState| with(st, |d, st| d.change(st, |w| w.restore_all()))) } else { restore };
        let undo = ws::group_body()
            .child(ui.slider("liquify-amount", "Amount", Num::percent(self.amount), 50.0, INNER, |st, v, _| with(st, |d, _| d.amount = v)))
            .child(row().gap(8.0).child(rebuild).child(restore));

        let mut mask = row().gap(8.0);
        let frozen = self.work.as_ref().is_some_and(|w| w.liquify().is_frozen());
        mask = mask.child(
            ui.btn("liquify-freeze-all", "Freeze all", Button::Secondary)
                .on_press(|st: &mut AppState| with(st, |d, st| d.freeze(st, |w, _| Ok(w.freeze_all())))),
        );
        if frozen {
            mask = mask
                .child(
                    ui.btn("liquify-thaw-all", "Thaw all", Button::Secondary)
                        .on_press(|st: &mut AppState| with(st, |d, st| d.freeze(st, |w, _| Ok(w.thaw_all())))),
                )
                .child(
                    ui.btn("liquify-invert", "Invert", Button::Secondary)
                        .on_press(|st: &mut AppState| with(st, |d, st| d.freeze(st, |w, _| Ok(w.invert_freeze())))),
                );
        }
        let mut freeze = ws::group_body().child(mask);
        if ui.s.session().doc.has_selection {
            freeze =
                freeze.child(ui.btn("liquify-from-selection", "Freeze outside the selection", Button::Secondary).on_press(|st: &mut AppState| {
                    with(st, |d, st| {
                        d.freeze(st, |w, st| {
                            w.freeze_from(st.session(), MaskSource::Selection, MaskOp::Replace)?;
                            Ok(w.invert_freeze())
                        });
                    });
                }));
        }
        let look = ws::group_body()
            .gap(0.0)
            .child(self.switch(ui, "liquify-mesh", "Show the mesh", self.mesh, |d, on| d.mesh = on))
            .child(self.switch(ui, "liquify-frozen", "Show frozen areas", self.show_frozen, |d, on| d.show_frozen = on))
            .child(self.switch(ui, "liquify-backdrop", "Show the other layers", self.backdrop, |d, on| d.backdrop = on))
            .child(self.switch(ui, "liquify-pin", "Pin edges", self.pin, |d, on| d.pin = on));
        col()
            .w(INNER)
            .child(ui.section("Tool"))
            .child(ws::two_columns(cells.collect()))
            .child(ws::divider(ui))
            .child(ui.section("Brush"))
            .child(brush)
            .child(ws::divider(ui))
            .child(ui.section("Reconstruct"))
            .child(undo)
            .child(ws::divider(ui))
            .child(ui.section("Freeze mask"))
            .child(freeze)
            .child(ws::divider(ui))
            .child(ui.section("View"))
            .child(look)
            .child(ui.gap(16.0))
    }

    fn bar(&self, _ui: &Ui, bar: Bar) -> El {
        let name = TOOLS.iter().find(|t| t.0 == self.tool).map_or("", |t| t.2);
        let help = match self.tool {
            Warp::FreezeMask => "Paint on areas that must not change.",
            Warp::ThawMask => "Paint on frozen areas to change them again.",
            Warp::Reconstruct => "Paint to bring the original picture back.",
            t if t.needs_movement() => "Drag on the picture to move its pixels.",
            _ => "Press or paint on the picture. More movement gives a stronger effect.",
        };
        bar.title(&icons::LIQUIFY, "Liquify").sep().note(&format!("{name}. {help}")).finish()
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let can = |f: fn(&LiquifySession) -> bool| self.work.as_ref().is_some_and(f);
        Some(
            row()
                .gap(2.0)
                .items_center()
                .child(ws::small_btn(ui, "liquify-undo", &icons::UNDO, "Undo the last stroke", can(|w| w.liquify().can_undo()), |st| {
                    with(st, |d, st| d.undo(st, false))
                }))
                .child(ws::small_btn(ui, "liquify-redo", &icons::REDO, "Redo the stroke", can(|w| w.liquify().can_redo()), |st| {
                    with(st, |d, st| d.undo(st, true))
                })),
        )
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        if !self.is_changed() {
            return true;
        }
        let Some(work) = self.work.take() else { return true };
        match work.commit(st.session_mut()) {
            Ok(_) => {
                st.touch();
                true
            }
            Err(e) => {
                st.error(format!("Liquify did not run. {e}."));
                self.work = LiquifySession::begin(st.session()).ok();
                self.paint_all(st);
                false
            }
        }
    }

    fn stage_input(&mut self, st: &mut AppState, e: &StageInput) -> bool {
        if matches!(st.tools.tool, Tool::Hand | Tool::Zoom) {
            return false;
        }
        let at = v2(e.doc[0] as f64, e.doc[1] as f64);
        let pressure = e.pen.pressure.unwrap_or(1.0);
        let (tool, brush) = (self.tool, self.brush);
        self.change(st, |w| {
            if e.cancelled {
                return w.cancel_stroke();
            }
            let mut area = if e.down() { w.begin_stroke(tool, brush, at, pressure) } else { w.stroke_to(at, pressure) };
            if !tool.needs_movement() && brush.rate > 0.0 {
                for _ in 0..if e.down() { PRESS_STEPS } else { 1 } {
                    area = area.union(&w.stroke_hold());
                }
            }
            if e.up() { area.union(&w.end_stroke()) } else { area }
        });
        if matches!(tool, Warp::FreezeMask | Warp::ThawMask) {
            // The mask has no pixels, so the engine can give an empty area. The brush gives the area to draw again.
            let r = (brush.size * 0.5 + 2.0) as i32;
            let (a, b) = (e.last, e.doc);
            let (lo, hi) = ([a[0].min(b[0]) as i32 - r, a[1].min(b[1]) as i32 - r], [a[0].max(b[0]) as i32 + r, a[1].max(b[1]) as i32 + r]);
            self.paint(st, IRect::new(lo[0], lo[1], hi[0], hi[1]));
        }
        true
    }

    fn overlay(&self, ui: &Ui, xf: &ViewXform, mut shape: Shape) -> Shape {
        if let Some(w) = self.work.as_ref().filter(|_| self.mesh) {
            // The lines have a distance of about 24 pixels on the screen.
            let spacing = (24.0 / xf.zoom.max(0.001)).clamp(4.0, 1000.0) as u32;
            for line in w.mesh_lines(spacing) {
                let points: Vec<[f32; 2]> = line.iter().map(|p| xf.to_stage([p.0, p.1])).collect();
                shape = shape.stroke_with(points, false, 1.0, LineCap::Butt, alpha(rgb(255, 255, 255), 0.45));
            }
        }
        ws::brush_ring(ui, xf, shape, self.brush.size)
    }

    fn key(&mut self, st: &mut AppState, e: &KeyEvent) -> bool {
        match &e.key {
            Key::Command('z') => self.undo(st, e.mods.shift),
            Key::Text(t) if t == "[" => self.brush.size = (self.brush.size * 0.85 - 0.5).max(1.0).round(),
            Key::Text(t) if t == "]" => self.brush.size = (self.brush.size * 1.18 + 0.5).min(5000.0).round(),
            _ => return false,
        }
        true
    }
}

/// One complete stroke, for scenes and tests.
fn stroke(d: &mut Liquify, st: &mut AppState, tool: Warp, points: &[[f64; 2]]) {
    let brush = d.brush;
    d.change(st, |w| {
        let mut points = points.iter().map(|p| v2(p[0], p[1]));
        let mut area = points.next().map_or(IRect::EMPTY, |p| w.begin_stroke(tool, brush, p, 1.0));
        for p in points {
            area = area.union(&w.stroke_to(p, 1.0));
        }
        area.union(&w.end_stroke())
    });
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn scene(st: &mut AppState, mesh: bool) {
        ws::flatten(st);
        open(st);
        with(st, |d, st| {
            let (w, h) = (d.below.w as f64, d.below.h as f64);
            d.brush.size = (w * 0.3) as f32;
            stroke(d, st, Warp::ForwardWarp, &[[w * 0.3, h * 0.7], [w * 0.36, h * 0.6], [w * 0.4, h * 0.45]]);
            stroke(d, st, Warp::ForwardWarp, &[[w * 0.72, h * 0.4], [w * 0.7, h * 0.52], [w * 0.66, h * 0.62]]);
            d.mesh = mesh;
            if mesh {
                d.brush.size = (w * 0.16) as f32;
                stroke(d, st, Warp::FreezeMask, &[[w * 0.5, h * 0.2], [w * 0.7, h * 0.2]]);
                d.tool = Warp::Bloat;
                d.paint_all(st);
            }
            st.hover = Some(st.xform().to_stage([w as f32 * 0.45, h as f32 * 0.4]));
        });
    }
    vec![("liquify", |st| scene(st, false)), ("liquify_mesh", |st| scene(st, true))]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(st: &AppState) -> Vec<u8> {
        st.session().doc.layers[0].pixels.data.clone()
    }

    fn warp(st: &mut AppState) {
        with(st, |d, st| stroke(d, st, Warp::ForwardWarp, &[[300.0, 300.0], [340.0, 300.0], [390.0, 310.0]]));
    }

    #[test]
    fn a_stroke_is_visible_and_confirm_makes_one_undo_step() {
        let mut st = ws::picture();
        let (before, steps) = (pixels(&st), st.session().past.len());
        open(&mut st);
        let view = st.override_view.as_ref().map(|v| v.data.clone());
        assert_eq!(view.as_ref(), Some(&before), "without a stroke the canvas shows the picture");
        warp(&mut st);
        assert_ne!(st.override_view.as_ref().map(|v| v.data.clone()), view);
        assert_eq!(pixels(&st), before, "the document stays until the person confirms");
        assert!(st.confirm_dialog());
        assert_ne!(pixels(&st), before);
        assert_eq!((st.session().past.len(), st.override_view.is_none()), (steps + 1, true));
        st.cmd("edit.undo");
        assert_eq!(pixels(&st), before);
    }

    #[test]
    fn cancel_and_confirm_without_a_change_keep_the_document() {
        for change in [true, false] {
            let mut st = ws::picture();
            let (before, steps) = (pixels(&st), st.session().past.len());
            open(&mut st);
            if change {
                warp(&mut st);
                assert!(st.cancel_dialog());
            } else {
                assert!(st.confirm_dialog());
            }
            assert!(st.dialog.is_none() && st.override_view.is_none());
            assert_eq!((pixels(&st), st.session().past.len()), (before, steps));
        }
    }

    #[test]
    fn undo_restore_and_freeze_work_in_the_window() {
        let mut st = ws::picture();
        let before = pixels(&st);
        open(&mut st);
        warp(&mut st);
        with(&mut st, |d, st| {
            assert!(d.is_changed());
            assert!(d.key(st, &KeyEvent { key: Key::Command('z'), mods: Default::default() }));
            assert!(!d.is_changed());
            d.undo(st, true);
            assert!(d.is_changed());
            d.change(st, |w| w.restore_all());
            assert!(!d.is_changed());
            d.freeze(st, |w, _| Ok(w.freeze_all()));
        });
        warp(&mut st);
        with(&mut st, |d, _| assert!(!d.is_changed(), "frozen pixels do not move"));
        st.confirm_dialog();
        assert_eq!(pixels(&st), before);
    }

    #[test]
    fn a_layer_without_pixels_gives_a_message() {
        let mut st = AppState::new(true);
        let i = st.session().doc.layers.iter().position(|l| !l.has_pixels).unwrap();
        st.select_layer(i);
        open(&mut st);
        assert!(st.dialog.is_none());
        assert_eq!(st.visible_toasts().count(), 1);
        st.session_mut().doc.layers.clear();
        open(&mut st);
        assert!(st.dialog.is_none());
    }

    #[test]
    fn a_color_over_a_color() {
        assert_eq!(over([10, 20, 30, 255], [0, 0, 0, 0]), [10, 20, 30, 255]);
        assert_eq!(over([0, 0, 0, 255], [255, 255, 255, 128]), [128, 128, 128, 255]);
        assert_eq!(over([9, 9, 9, 0], [200, 100, 50, 128]), [200, 100, 50, 128]);
    }
}
