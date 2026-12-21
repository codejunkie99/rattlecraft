//! The Content-Aware Fill workspace: fills the selection with parts of the same picture.
//!
//! A brush changes the area where the parts come from. The workspace calculates a small result for the canvas, and the
//! complete result at the end.

use rattlecraft_engine::raster::{Mask8, Surface};
use rattlecraft_engine::studio5::ai::fill::{self, ColorMatch, Options};
use rattlecraft_engine::studio5::ai::progress::Progress;
use rattlecraft_engine::studio5::edit::edit_active;
use rattlecraft_engine::studio5::select::{channels, mask, sources};
use rayon::prelude::*;
use rune::{El, Key, KeyEvent, Shape, col, row};

use super::workspace::{self as ws, INNER, W};
use super::{Dialog, Place};
use crate::app::AppState;
use crate::geometry::ViewXform;
use crate::tools::{StageInput, Tool};
use crate::ui::{Bar, Edit, Num, Ui, icons};

/// The longest side of the picture for the preview.
const SIDE: u32 = 640;
const SAMPLING: [&str; 3] = ["Auto", "Near", "Custom"];
const AUTO: usize = 0;
const NEAR: usize = 1;
const CUSTOM: usize = 2;
const MATCH: [&str; 3] = ["None", "Default", "High"];
/// The largest rotation of a part, in degrees.
const ROTATIONS: [(&str, f32); 5] = [("None", 0.0), ("Low", 15.0), ("Medium", 45.0), ("High", 90.0), ("Full", 180.0)];
const OUTPUTS: [&str; 3] = ["Current layer", "New layer", "Duplicate layer"];
/// The color of the sampling area.
const TINT: [u8; 3] = [64, 176, 96];

pub struct ContentFill {
    /// The active layer and all layers, in document size.
    layer: Surface,
    merged: Surface,
    hole: Mask8,
    /// The sampling area of the brush.
    source: Mask8,
    undo: Vec<Mask8>,
    sampling: usize,
    margin: f32,
    color: usize,
    rotation: usize,
    scale: bool,
    mirror: bool,
    output: usize,
    all_layers: bool,
    add: bool,
    size: f32,
    overlay: bool,
    opacity: f32,
    show_result: bool,
    /// The last result for the canvas, in document size.
    result: Option<Surface>,
}

pub fn open(st: &mut AppState) {
    ws::start(st, |st| {
        let s = st.session();
        let hole = mask::current(s).ok_or("Select the area to fill first. Use a selection tool, for example the lasso.")?;
        let layer = sources::image(s, false).map_err(|_| "This layer has no pixels. Select a pixel layer, or rasterize this layer first.")?;
        let merged = sources::image(s, true)?;
        let long = layer.w.max(layer.h) as f32;
        let mut d = ContentFill {
            // Everything except the hole is the start of the custom area.
            source: mask::inverse(&hole),
            layer,
            merged,
            hole,
            undo: Vec::new(),
            sampling: AUTO,
            margin: (long / 8.0).clamp(8.0, 1000.0).round(),
            color: 1,
            rotation: 0,
            scale: false,
            mirror: false,
            output: 0,
            all_layers: false,
            add: false,
            size: (long / 14.0).clamp(4.0, 500.0).round(),
            overlay: true,
            opacity: 40.0,
            show_result: true,
            result: None,
        };
        d.calculate(st);
        Ok(d)
    });
}

fn with(st: &mut AppState, f: impl FnOnce(&mut ContentFill, &mut AppState)) {
    st.with_dialog::<ContentFill>(f);
}

/// A mask in the size of a reduced picture. A pixel is set if one of its pixels is set, or only if all are set.
fn flags(m: &Mask8, w: u32, h: u32, any: bool) -> Vec<bool> {
    // The reduced size is rounded down, so this division gives the same factor again.
    let n = (m.w.max(m.h) / w.max(h).max(1)).max(1);
    (0..w as usize * h as usize)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i as u32 % w * n, i as u32 / w * n);
            let mut cells = (y..(y + n).min(m.h)).flat_map(|y| (x..(x + n).min(m.w)).map(move |x| m.get(x, y) >= 64));
            if any { cells.any(|v| v) } else { cells.all(|v| v) }
        })
        .collect()
}

impl ContentFill {
    fn image(&self) -> &Surface {
        if self.all_layers { &self.merged } else { &self.layer }
    }

    fn options(&self) -> Options {
        Options {
            color: [ColorMatch::None, ColorMatch::Default, ColorMatch::High][self.color.min(2)],
            rotation: ROTATIONS[self.rotation.min(4)].1,
            scale: self.scale,
            mirror: self.mirror,
        }
    }

    /// Fills the hole of a picture with this longest side. The result has the size of the document.
    fn fill(&self, side: u32) -> Result<Surface, String> {
        let img = self.image();
        let small = ws::reduced(img, side);
        let k = small.w as f32 / img.w.max(1) as f32;
        let hole = flags(&self.hole, small.w, small.h, true);
        let source: Vec<bool> = match self.sampling {
            CUSTOM => flags(&self.source, small.w, small.h, false),
            _ => vec![true; hole.len()],
        };
        let source: Vec<bool> = source.iter().zip(&hole).enumerate().map(|(i, (s, h))| *s && !*h && small.data[i * 4 + 3] > 0).collect();
        if !source.iter().any(|v| *v) {
            return Err("The sampling area is empty. Add an area with the brush.".into());
        }
        let reach = (self.sampling == NEAR).then_some((self.margin * k).max(8.0) as usize);
        let out = fill::fill_near(&small, &hole, &source, reach, &self.options(), &Progress::default().whole())?;
        Ok(ws::resized(&out, img.w, img.h))
    }

    /// Calculates the small result, then shows it.
    fn calculate(&mut self, st: &mut AppState) {
        match self.fill(SIDE) {
            Ok(s) => self.result = Some(s),
            Err(e) => {
                self.result = None;
                st.error(e);
            }
        }
        self.show(st);
    }

    /// True if the parts can come from this pixel.
    fn is_source(&self, bounds: [i32; 4], x: i32, y: i32) -> bool {
        match self.sampling {
            CUSTOM => self.source.get(x as u32, y as u32) >= 128,
            NEAR => x >= bounds[0] && y >= bounds[1] && x < bounds[2] && y < bounds[3],
            _ => true,
        }
    }

    /// Draws the canvas: the picture, the result in the hole, and the sampling area.
    fn show(&self, st: &mut AppState) {
        let mut out = self.merged.clone_surface();
        let m = self.margin as i32;
        let bounds =
            mask::stats(&self.hole).bounds.map_or([0; 4], |(x, y, w, h)| [x as i32 - m, y as i32 - m, (x + w) as i32 + m, (y + h) as i32 + m]);
        let k = self.opacity / 100.0;
        let result = self.result.as_ref().filter(|r| self.show_result && (r.w, r.h) == (out.w, out.h));
        let w = out.w.max(1) as usize;
        out.data.par_chunks_mut(w * 4).enumerate().for_each(|(y, line)| {
            for (x, c) in line.chunks_exact_mut(4).enumerate() {
                let i = y * w + x;
                let inside = self.hole.data.get(i).copied().unwrap_or(0) as f32 / 255.0;
                if let Some(r) = result.filter(|_| inside > 0.0) {
                    for (c, r) in c.iter_mut().zip(&r.data[i * 4..]) {
                        *c = (*c as f32 + (*r as f32 - *c as f32) * inside).round() as u8;
                    }
                }
                if self.overlay && inside < 0.5 && self.is_source(bounds, x as i32, y as i32) {
                    for (c, t) in c.iter_mut().zip(TINT) {
                        *c = (*c as f32 + (t as f32 - *c as f32) * k).round() as u8;
                    }
                    c[3] = c[3].max((k * 255.0) as u8);
                }
            }
        });
        st.override_view = Some(out);
        st.touch();
    }

    fn paint(&mut self, from: [f32; 2], to: [f32; 2]) {
        let (w, h) = (self.source.w as usize, self.source.h as usize);
        let value = if self.add { 255 } else { 0 };
        let data = &mut self.source.data;
        rattlecraft_engine::studio5::ai::segment::for_stroke(&[from, to], self.size * 0.5, 1.0, w, h, |i| data[i] = value);
    }

    fn write(&self, st: &mut AppState) -> Result<(), String> {
        const LABEL: &str = "Content-Aware Fill";
        let long = self.layer.w.max(self.layer.h);
        let full = self.fill(long)?;
        if self.output == 0 {
            let l = st.active_layer().ok_or("The document has no layer.")?;
            let (ox, oy) = (l.offset_x, l.offset_y);
            // The engine limits the change to the selection and keeps the locks of the layer.
            edit_active(st.session_mut(), LABEL, |s| {
                let mut out = s.clone_surface();
                for y in 0..out.h {
                    for x in 0..out.w {
                        let (dx, dy) = (x as i32 + ox, y as i32 + oy);
                        if dx >= 0 && dy >= 0 && (dx as u32) < full.w && (dy as u32) < full.h && self.hole.get(dx as u32, dy as u32) > 0 {
                            out.set_pixel(x, y, full.get_pixel(dx as u32, dy as u32));
                        }
                    }
                }
                Ok(out)
            })?;
            st.touch();
            return Ok(());
        }
        let name = st.active_layer().map(|l| String::from_utf8_lossy(&l.name).into_owned()).unwrap_or_default();
        let copy = self.output == 2;
        let mut px = if copy { self.layer.clone_surface() } else { Surface::blank(full.w, full.h) };
        px.data.par_chunks_exact_mut(4).zip(full.data.par_chunks_exact(4)).zip(&self.hole.data).for_each(|((o, f), m)| {
            if *m > 0 {
                let k = *m as f32 / 255.0;
                if copy {
                    o.iter_mut().zip(f).for_each(|(o, f)| *o = (*o as f32 + (*f as f32 - *o as f32) * k).round() as u8);
                } else {
                    o.copy_from_slice(&[f[0], f[1], f[2], mask::mul(f[3], *m)]);
                }
            }
        });
        let name = if copy { format!("{name} copy") } else { "Content-Aware Fill".to_string() };
        st.edit_once(LABEL, |s| {
            channels::add_layer(s, &name, px);
        });
        Ok(())
    }

    fn switch(&self, ui: &Ui, key: &str, name: &str, on: bool, set: fn(&mut ContentFill, bool)) -> El {
        ui.switch_row(key, name, on, move |st, on| {
            with(st, |d, st| {
                set(d, on);
                d.calculate(st);
            });
        })
    }
}

impl Dialog for ContentFill {
    fn title(&self, _st: &AppState) -> String {
        "Content-Aware Fill".into()
    }

    fn place(&self, _st: &AppState) -> Place {
        Place::Workspace { w: W }
    }

    fn view(&self, ui: &Ui) -> El {
        let mut area = ws::group_body().child(ui.segmented("fill-sampling", &SAMPLING, self.sampling, INNER, |st, i| {
            with(st, |d, st| {
                d.sampling = i;
                d.calculate(st);
            });
        }));
        area = match self.sampling {
            CUSTOM => area
                .child(ui.segmented("fill-brush", &["Add area", "Remove area"], !self.add as usize, INNER, |st, i| with(st, |d, _| d.add = i == 0)))
                .child(ui.slider("fill-size", "Brush size", Num::new(self.size, 1.0, 1000.0, "px").curve(3.0), 60.0, INNER, |st, v, _| {
                    with(st, |d, _| d.size = v)
                })),
            NEAR => {
                area.child(ui.slider("fill-margin", "Distance", Num::new(self.margin, 8.0, 2000.0, "px").curve(3.0), 200.0, INNER, |st, v, phase| {
                    with(st, |d, st| {
                        d.margin = v;
                        if phase == Edit::End { d.calculate(st) } else { d.show(st) }
                    });
                }))
            }
            _ => area.child(ui.hint("The engine uses all of the picture.")),
        };
        let look = |key: &str, name: &str, on: bool, set: fn(&mut ContentFill, bool)| {
            ui.switch_row(key, name, on, move |st, on| {
                with(st, |d, st| {
                    set(d, on);
                    d.show(st);
                });
            })
        };
        let mut view = ws::group_body().child(look("fill-result", "Show the result", self.show_result, |d, on| d.show_result = on)).child(look(
            "fill-overlay",
            "Show the sampling area",
            self.overlay,
            |d, on| d.overlay = on,
        ));
        if self.overlay {
            view = view.child(ui.slider("fill-opacity", "Opacity", Num::percent(self.opacity), 40.0, INNER, |st, v, phase| {
                with(st, |d, st| {
                    if phase != Edit::Begin {
                        d.opacity = v;
                        d.show(st);
                    }
                });
            }));
        }
        let settings = ws::group_body()
            .child(ui.label2("Color adaptation"))
            .child(ui.segmented("fill-color", &MATCH, self.color, INNER, |st, i| {
                with(st, |d, st| {
                    d.color = i;
                    d.calculate(st);
                });
            }))
            .child(ws::choice(ui, "fill-rotation", "Rotation", &ROTATIONS.map(|r| r.0), self.rotation, |st, i| {
                with(st, |d, st| {
                    d.rotation = i;
                    d.calculate(st);
                });
            }))
            .child(self.switch(ui, "fill-scale", "Change the size of the parts", self.scale, |d, on| d.scale = on))
            .child(self.switch(ui, "fill-mirror", "Mirror the parts", self.mirror, |d, on| d.mirror = on));
        let output = ws::group_body()
            .child(ws::choice(ui, "fill-output", "Output to", &OUTPUTS, self.output, |st, i| with(st, |d, _| d.output = i)))
            .child(self.switch(ui, "fill-all", "Sample all layers", self.all_layers, |d, on| d.all_layers = on));
        col()
            .w(INNER)
            .child(ui.section("Sampling area"))
            .child(area)
            .child(ws::divider(ui))
            .child(ui.section("Fill"))
            .child(settings)
            .child(ws::divider(ui))
            .child(ui.section("Output"))
            .child(output)
            .child(ws::divider(ui))
            .child(ui.section("View"))
            .child(view)
            .child(ui.gap(16.0))
    }

    fn bar(&self, _ui: &Ui, bar: Bar) -> El {
        let note = if self.sampling == CUSTOM {
            "Paint on the picture to add or remove areas for the fill."
        } else {
            "The green area gives the parts for the fill."
        };
        bar.title(&icons::CUTOUT, "Content-Aware Fill").sep().note(note).finish()
    }

    fn footer(&self, ui: &Ui) -> Option<El> {
        let changed = !self.undo.is_empty();
        let reset = ws::small_btn(ui, "fill-reset", &icons::RESET, "Reset the sampling area", changed, |st| {
            with(st, |d, st| {
                d.undo.clear();
                d.source = mask::inverse(&d.hole);
                d.calculate(st);
            });
        });
        let undo = ws::small_btn(ui, "fill-undo", &icons::UNDO, "Undo the last stroke", changed, |st| with(st, |d, st| d.step_back(st)));
        Some(row().gap(2.0).items_center().child(undo).child(reset))
    }

    fn can_confirm(&self, _st: &AppState) -> bool {
        self.result.is_some()
    }

    fn confirm(&mut self, st: &mut AppState) -> bool {
        self.write(st).map_err(|e| st.error(format!("The fill did not run. {e}"))).is_ok()
    }

    fn stage_input(&mut self, st: &mut AppState, e: &StageInput) -> bool {
        if matches!(st.tools.tool, Tool::Hand | Tool::Zoom) {
            return false;
        }
        if e.cancelled {
            self.step_back(st);
            return true;
        }
        if e.down() {
            // The first stroke in another mode starts with the complete picture.
            self.sampling = CUSTOM;
            self.undo.push(self.source.clone_mask());
            if self.undo.len() > 30 {
                self.undo.remove(0);
            }
        }
        self.paint(if e.down() { e.doc } else { e.last }, e.doc);
        if e.up() {
            self.calculate(st)
        } else {
            self.show(st)
        }
        true
    }

    fn overlay(&self, ui: &Ui, xf: &ViewXform, shape: Shape) -> Shape {
        ws::brush_ring(ui, xf, shape, self.size)
    }

    fn key(&mut self, st: &mut AppState, e: &KeyEvent) -> bool {
        match &e.key {
            Key::Command('z') if !self.undo.is_empty() => self.step_back(st),
            Key::Text(t) if t == "[" => self.size = (self.size * 0.85 - 0.5).max(1.0).round(),
            Key::Text(t) if t == "]" => self.size = (self.size * 1.18 + 0.5).min(1000.0).round(),
            _ => return false,
        }
        true
    }
}

impl ContentFill {
    fn step_back(&mut self, st: &mut AppState) {
        if let Some(m) = self.undo.pop() {
            self.source = m;
            self.calculate(st);
        }
    }
}

pub fn scenes() -> Vec<crate::scenes::Scene> {
    fn scene(st: &mut AppState, f: impl FnOnce(&mut ContentFill)) {
        ws::flatten(st);
        let [w, h] = st.doc_size();
        st.run("select.rect", serde_json::json!({"x": w * 6 / 10, "y": h * 2 / 10, "w": w * 2 / 10, "h": h * 3 / 10}));
        open(st);
        with(st, |d, st| {
            f(d);
            d.calculate(st);
        });
    }
    vec![
        ("content_fill", |st| scene(st, |d| d.sampling = NEAR)),
        ("content_fill_custom", |st| {
            scene(st, |d| {
                let (w, h) = (d.layer.w as f32, d.layer.h as f32);
                d.sampling = CUSTOM;
                d.size = h * 0.3;
                d.paint([w * 0.1, h * 0.8], [w * 0.9, h * 0.85]);
            });
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattlecraft_engine::color::Rgba8;
    use rattlecraft_engine::session::StudioSession;

    /// Vertical stripes with a gray hole.
    fn stripes() -> AppState {
        let mut st = AppState::new(true);
        let mut s = StudioSession::new_blank("Stripes", 120, 90, Rgba8::new(40, 60, 200, 255));
        for y in 0..90 {
            for x in 0..120 {
                let hole = (50..70).contains(&x) && (35..55).contains(&y);
                if hole {
                    s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(128, 128, 128, 255));
                } else if x / 6 % 2 == 0 {
                    s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(230, 200, 40, 255));
                }
            }
        }
        st.add_doc(s);
        st.run("select.rect", serde_json::json!({"x": 50, "y": 35, "w": 20, "h": 20}));
        st
    }

    fn gray(s: &Surface) -> usize {
        s.data.chunks_exact(4).filter(|c| c[3] > 0 && c[0].abs_diff(c[1]) < 12 && c[1].abs_diff(c[2]) < 12).count()
    }

    #[test]
    fn the_fill_removes_the_hole_in_one_undo_step() {
        let mut st = stripes();
        let steps = st.session().past.len();
        let before = st.session().doc.layers[0].pixels.data.clone();
        open(&mut st);
        assert!(st.override_view.is_some());
        assert_eq!(st.session().doc.layers[0].pixels.data, before);
        assert!(st.confirm_dialog());
        assert!(gray(&st.session().doc.layers[0].pixels) < 20);
        assert_eq!((st.session().past.len(), st.override_view.is_none()), (steps + 1, true));
        st.cmd("edit.undo");
        assert_eq!(st.session().doc.layers[0].pixels.data, before);
    }

    #[test]
    fn the_result_can_go_to_a_new_layer_or_a_copy() {
        for output in [1, 2] {
            let mut st = stripes();
            let before = st.session().doc.layers[0].pixels.data.clone();
            open(&mut st);
            with(&mut st, |d, _| d.output = output);
            assert!(st.confirm_dialog());
            let doc = &st.session().doc;
            assert_eq!((doc.layers.len(), &doc.layers[0].pixels.data), (2, &before));
            let alpha = doc.layers[1].pixels.data.chunks_exact(4).filter(|c| c[3] > 0).count();
            assert_eq!(alpha, if output == 1 { 400 } else { 120 * 90 });
        }
    }

    #[test]
    fn the_brush_changes_the_sampling_area_and_cancel_keeps_the_document() {
        let mut st = stripes();
        let before = st.session().doc.layers[0].pixels.data.clone();
        open(&mut st);
        with(&mut st, |d, st| {
            let all = d.source.data.iter().filter(|v| **v > 0).count();
            d.undo.push(d.source.clone_mask());
            (d.sampling, d.add, d.size) = (CUSTOM, false, 30.0);
            d.paint([10.0, 10.0], [110.0, 10.0]);
            assert!(d.source.data.iter().filter(|v| **v > 0).count() < all - 1500);
            d.step_back(st);
            assert_eq!(d.source.data.iter().filter(|v| **v > 0).count(), all);
            d.source.data.fill(0);
            assert!(d.fill(SIDE).is_err_and(|e| e.contains("sampling area")));
        });
        assert!(st.cancel_dialog());
        assert_eq!(st.session().doc.layers[0].pixels.data, before);
    }

    #[test]
    fn without_a_selection_or_a_layer_there_is_a_message() {
        let mut st = ws::picture();
        open(&mut st);
        assert!(st.dialog.is_none());
        assert_eq!(st.visible_toasts().count(), 1);
        st.session_mut().doc.layers.clear();
        st.cmd("select.all");
        open(&mut st);
        assert!(st.dialog.is_none());
    }
}
