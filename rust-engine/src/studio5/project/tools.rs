//! Brush, retouch, fill and selection tools of the base session.
//!
//! The canvas calls these functions with document coordinates. A tool changes only a layer that
//! has pixels and that is not locked. The selection limits each tool, also when the layer does
//! not start at the origin of the document.

use std::borrow::Cow;

use crate::pro_tools::{
    apply_dynamic_brush_segment, art_history_stroke, color_replacement_stroke, healing_brush_stroke, magnetic_lasso_snap,
    mixer_brush_stroke, patch_selection, red_eye_remove, spot_healing_stroke,
};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Document, Layer};
use crate::rt_core::paint::{BrushParams, GradientKind, paint_bucket, render_gradient, stroke_segment};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio_pro3::quick_select_stroke;
use crate::tools_ext::{
    RetouchMode, clone_stamp_segment, fill_polygon_path, magic_eraser_flood, rasterize_polygon_mask, retouch_brush_segment, stroke_polygon_path,
};

/// The tools calculate with 32-bit numbers, so positions stay in this range.
const LIMIT: i32 = 1 << 20;
const MAX_RADIUS: u32 = 8192;

/// A document position in layer coordinates.
fn at(v: i32, offset: i32) -> i32 {
    v.saturating_sub(offset).clamp(-LIMIT, LIMIT)
}

/// The same for positions between pixels. A position that is not a number is outside the layer.
fn at_f(v: f32, offset: i32) -> f32 {
    (v - offset as f32).max(-LIMIT as f32).min(LIMIT as f32)
}

fn moved(points: &[(f32, f32)], [ox, oy]: [i32; 2]) -> Vec<(f32, f32)> {
    points.iter().map(|&(x, y)| (at_f(x, ox), at_f(y, oy))).collect()
}

fn is_editable(layer: &Layer) -> bool {
    layer.has_pixels && !layer.flags.locked_all && !layer.flags.locked_pixels
}

/// Runs a tool on the pixels of the active layer. The tool gets the pixels, the position of the
/// layer, and the selection in layer coordinates. Returns false when the layer has no pixels or
/// is locked. When the transparency of the layer is locked, the alpha values do not change.
fn edit_pixels(doc: &mut Document, tool: impl FnOnce(&mut Surface, [i32; 2], bool, &Mask8)) -> bool {
    let Some(last) = doc.layers.len().checked_sub(1) else { return false };
    let layer = &mut doc.layers[doc.active_layer.min(last)];
    if !is_editable(layer) {
        return false;
    }
    let offset = [layer.offset_x, layer.offset_y];
    let mut selection = Cow::Borrowed(&doc.selection);
    if doc.has_selection && offset != [0, 0] {
        let mut m = Mask8::new(layer.pixels.w, layer.pixels.h, 0);
        for y in 0..m.h {
            for x in 0..m.w {
                let (dx, dy) = (x as i64 + offset[0] as i64, y as i64 + offset[1] as i64);
                if let (Ok(dx), Ok(dy)) = (u32::try_from(dx), u32::try_from(dy)) {
                    m.set(x, y, doc.selection.get(dx, dy));
                }
            }
        }
        selection = Cow::Owned(m);
    }
    let alpha: Option<Vec<u8>> = layer.flags.alpha_lock.then(|| layer.pixels.data.iter().skip(3).step_by(4).copied().collect());
    tool(&mut layer.pixels, offset, doc.has_selection, &selection);
    for (px, a) in layer.pixels.data.chunks_exact_mut(4).zip(alpha.unwrap_or_default()) {
        px[3] = a;
    }
    true
}

impl StudioSession {
    /// True when a tool can change the pixels of the active layer.
    pub fn can_edit_pixels(&self) -> bool {
        self.doc.layers.get(self.active_layer_idx()).is_some_and(is_editable)
    }

    pub fn paint_stroke(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, mut bp: BrushParams) {
        bp.radius = bp.radius.min(MAX_RADIUS);
        if edit_pixels(&mut self.doc, |px, [ox, oy], masked, sel| {
            stroke_segment(px, at(x0, ox), at(y0, oy), at(x1, ox), at(y1, oy), bp, masked, sel);
        }) {
            self.touch();
        }
    }

    pub fn flood_fill(&mut self, x: u32, y: u32, color: Rgba8, tolerance: u8, contiguous: bool) {
        self.click_tool("Paint Bucket", x, y, |px, x, y, masked, sel| paint_bucket(px, x, y, color, tolerance, contiguous, masked, sel));
    }

    pub fn magic_erase(&mut self, x: u32, y: u32, tolerance: u8, contiguous: bool) {
        self.click_tool("Magic Eraser", x, y, |px, x, y, masked, sel| magic_eraser_flood(px, x, y, tolerance, contiguous, masked, sel));
    }

    /// A tool that starts from one pixel. A click outside the layer does nothing.
    fn click_tool(&mut self, label: &str, x: u32, y: u32, tool: impl FnOnce(&mut Surface, u32, u32, bool, &Mask8)) {
        let Some(layer) = self.doc.layers.get(self.active_layer_idx()).filter(|l| is_editable(l)) else { return };
        let local = |v: u32, offset: i32, size: u32| u32::try_from(v as i64 - offset as i64).ok().filter(|v| *v < size);
        let (Some(x), Some(y)) = (local(x, layer.offset_x, layer.pixels.w), local(y, layer.offset_y, layer.pixels.h)) else { return };
        self.push_history(label);
        edit_pixels(&mut self.doc, |px, _, masked, sel| tool(px, x, y, masked, sel));
    }

    /// Draws a gradient from the foreground color to the background color.
    pub fn apply_gradient(&mut self, kind: GradientKind, x0: i32, y0: i32, x1: i32, y1: i32) {
        if !self.can_edit_pixels() {
            return;
        }
        self.push_history("Gradient Fill");
        let (fg, bg) = (self.foreground, self.background);
        edit_pixels(&mut self.doc, |px, [ox, oy], masked, sel| {
            render_gradient(px, kind, at(x0, ox), at(y0, oy), at(x1, ox), at(y1, oy), fg, bg, masked, sel);
        });
    }

    /// The color at a position, with all styles, masks and fills that the canvas shows.
    pub fn sample_color(&self, x: u32, y: u32) -> Rgba8 {
        self.composite_output().get_pixel(x, y)
    }

    pub fn quick_select_at(&mut self, x: i32, y: i32, radius: u32, tol: u8, add: bool) {
        let flat = self.composite_rgba();
        if !self.doc.has_selection || self.doc.selection.w != self.doc.w || self.doc.selection.h != self.doc.h {
            self.doc.selection = Mask8::new(self.doc.w, self.doc.h, 0);
        }
        quick_select_stroke(&flat, &mut self.doc.selection, at(x, 0), at(y, 0), radius.min(MAX_RADIUS), tol, add);
        self.doc.has_selection = true;
        self.touch();
    }

    pub fn apply_lasso_selection(&mut self, pts: &[(f32, f32)]) {
        if pts.len() >= 3 {
            self.push_history("Lasso Select");
            self.doc.selection = rasterize_polygon_mask(self.doc.w, self.doc.h, &moved(pts, [0, 0]));
            self.doc.has_selection = true;
        }
    }

    pub fn paint_quick_mask(&mut self, x: i32, y: i32, radius: u32, add: bool) {
        if !self.doc.has_selection {
            self.doc.selection = Mask8::new(self.doc.w, self.doc.h, 0);
            self.doc.has_selection = true;
        }
        let r = radius.clamp(1, MAX_RADIUS) as i32;
        let (x, y) = (at(x, 0), at(y, 0));
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy <= r * r
                    && let (Ok(px), Ok(py)) = (u32::try_from(x + dx), u32::try_from(y + dy))
                {
                    self.doc.selection.set(px, py, if add { 255 } else { 0 });
                }
            }
        }
        self.touch();
    }

    /// Copies pixels from `src_snap`, a copy of the layer before the stroke.
    pub fn clone_stamp(&mut self, src_snap: &Surface, x0: i32, y0: i32, x1: i32, y1: i32, sdx: i32, sdy: i32, radius: u32, opacity: u8) {
        if edit_pixels(&mut self.doc, |px, [ox, oy], masked, sel| {
            let radius = radius.min(MAX_RADIUS);
            clone_stamp_segment(px, src_snap, at(x0, ox), at(y0, oy), at(x1, ox), at(y1, oy), at(sdx, 0), at(sdy, 0), radius, opacity, masked, sel);
        }) {
            self.touch();
        }
    }

    pub fn retouch_stroke(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, mode: RetouchMode, radius: u32, strength: u8) {
        if edit_pixels(&mut self.doc, |px, [ox, oy], masked, sel| {
            retouch_brush_segment(px, at(x0, ox), at(y0, oy), at(x1, ox), at(y1, oy), mode, radius.min(MAX_RADIUS), strength, masked, sel);
        }) {
            self.touch();
        }
    }

    pub fn stroke_pen_path(&mut self, pts: &[(f32, f32)], closed: bool, radius: u32) {
        if pts.len() < 2 || !self.can_edit_pixels() {
            return;
        }
        self.push_history("Stroke Path");
        let fg = self.foreground;
        edit_pixels(&mut self.doc, |px, offset, masked, sel| {
            stroke_polygon_path(px, &moved(pts, offset), closed, fg, radius.min(MAX_RADIUS), masked, sel);
        });
    }

    pub fn fill_pen_path(&mut self, pts: &[(f32, f32)]) {
        if pts.len() < 3 || !self.can_edit_pixels() {
            return;
        }
        self.push_history("Fill Path");
        let fg = self.foreground;
        edit_pixels(&mut self.doc, |px, offset, masked, sel| fill_polygon_path(px, &moved(pts, offset), fg, masked, sel));
    }

    pub fn spot_heal(&mut self, x: i32, y: i32, radius: u32) {
        if edit_pixels(&mut self.doc, |px, [ox, oy], masked, sel| {
            spot_healing_stroke(px, at(x, ox), at(y, oy), radius.min(MAX_RADIUS), masked, sel);
        }) {
            self.touch();
        }
    }

    pub fn healing_brush(&mut self, x: i32, y: i32, sdx: i32, sdy: i32, radius: u32) {
        if edit_pixels(&mut self.doc, |px, [ox, oy], masked, sel| {
            healing_brush_stroke(px, at(x, ox), at(y, oy), at(sdx, 0), at(sdy, 0), radius.min(MAX_RADIUS), masked, sel);
        }) {
            self.touch();
        }
    }

    pub fn patch_active_selection(&mut self, sdx: i32, sdy: i32) {
        if !self.can_edit_pixels() {
            return;
        }
        self.push_history("Patch Tool");
        edit_pixels(&mut self.doc, |px, _, masked, sel| patch_selection(px, masked, sel, at(sdx, 0), at(sdy, 0)));
    }

    pub fn red_eye(&mut self, x: i32, y: i32, radius: u32) {
        if !self.can_edit_pixels() {
            return;
        }
        self.push_history("Red Eye Removal");
        edit_pixels(&mut self.doc, |px, [ox, oy], _, _| red_eye_remove(px, at(x, ox), at(y, oy), radius.min(MAX_RADIUS), 65));
    }

    pub fn mixer_stroke(&mut self, ax: f32, ay: f32, bx: f32, by: f32, radius: u32) {
        let (fg, cfg) = (self.foreground, self.brush_dynamics);
        let reservoir = &mut self.mixer_reservoir;
        if edit_pixels(&mut self.doc, |px, [ox, oy], masked, sel| {
            let radius = radius.min(MAX_RADIUS);
            mixer_brush_stroke(px, at_f(ax, ox), at_f(ay, oy), at_f(bx, ox), at_f(by, oy), radius, reservoir, fg, cfg, masked, sel);
        }) {
            self.touch();
        }
    }

    pub fn art_history_stroke_seg(&mut self, ax: f32, ay: f32, bx: f32, by: f32, radius: u32, seed: u64) {
        let origin = &self.art_history_snap;
        if edit_pixels(&mut self.doc, |px, [ox, oy], masked, sel| {
            // The source image has the size of the canvas.
            let mut source = Cow::Borrowed(origin);
            if [ox, oy] != [0, 0] {
                let mut s = Surface::blank(px.w, px.h);
                super::clipboard::copy_rect(origin, 0, 0, &mut s, ox, oy);
                source = Cow::Owned(s);
            }
            let radius = radius.min(MAX_RADIUS);
            art_history_stroke(px, &source, at_f(ax, ox), at_f(ay, oy), at_f(bx, ox), at_f(by, oy), radius, seed, masked, sel);
        }) {
            self.touch();
        }
    }

    pub fn color_replace_stroke(&mut self, x: i32, y: i32, radius: u32, tol: u8) {
        let fg = self.foreground;
        if edit_pixels(&mut self.doc, |px, [ox, oy], masked, sel| {
            color_replacement_stroke(px, at(x, ox), at(y, oy), radius.min(MAX_RADIUS), fg, tol, masked, sel);
        }) {
            self.touch();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn dynamic_brush_stroke(&mut self, ax: f32, ay: f32, bx: f32, by: f32, radius: u32, hardness: u8, opacity: u8, seed: u64) {
        let (fg, cfg) = (self.foreground, self.brush_dynamics);
        if edit_pixels(&mut self.doc, |px, [ox, oy], masked, sel| {
            let (a, b) = ((at_f(ax, ox), at_f(ay, oy)), (at_f(bx, ox), at_f(by, oy)));
            apply_dynamic_brush_segment(px, a.0, a.1, b.0, b.1, radius.min(MAX_RADIUS), hardness, opacity, fg, cfg, seed, masked, sel);
        }) {
            self.touch();
        }
    }

    pub fn magnetic_snap(&self, x: f32, y: f32) -> (f32, f32) {
        magnetic_lasso_snap(&self.composite_rgba(), at_f(x, 0), at_f(y, 0), 12)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::geom::Rect;

    /// A document with one white 8x8 layer at (4, 4) and a selection of the left half of it.
    fn moved_layer() -> StudioSession {
        let mut s = StudioSession::new_blank("t", 16, 16, Rgba8::transparent());
        s.doc.layers[0].pixels = Surface::new(8, 8, Rgba8::white());
        (s.doc.layers[0].offset_x, s.doc.layers[0].offset_y) = (4, 4);
        s.doc.selection = crate::rt_core::algo::select_rect(16, 16, Rect::new(0, 0, 8, 16));
        s.doc.has_selection = true;
        s
    }

    #[test]
    fn tools_use_the_selection_in_document_coordinates() {
        let red = Rgba8::new(255, 0, 0, 255);
        let mut s = moved_layer();
        s.flood_fill(5, 5, red, 0, true);
        for (x, color) in [(0, red), (3, red), (4, Rgba8::white()), (7, Rgba8::white())] {
            assert_eq!(s.doc.layers[0].pixels.get_pixel(x, 6), color, "column {x}");
        }
        assert_eq!(s.past.len(), 1);
        s.flood_fill(1, 1, red, 0, true);
        assert_eq!(s.past.len(), 1, "a click outside the layer makes no step");
    }

    #[test]
    fn a_locked_layer_does_not_change() {
        for lock in 0..2 {
            let mut s = moved_layer();
            s.doc.layers[0].flags.locked_all = lock == 0;
            s.doc.layers[0].flags.locked_pixels = lock == 1;
            let revision = s.revision();
            let copy = s.doc.layers[0].pixels.clone();
            s.paint_stroke(4, 4, 12, 12, BrushParams::default_round(3, Rgba8::black()));
            s.flood_fill(5, 5, Rgba8::black(), 0, true);
            s.magic_erase(5, 5, 10, true);
            s.apply_gradient(GradientKind::Linear, 0, 0, 16, 16);
            s.retouch_stroke(4, 4, 8, 8, RetouchMode::Blur, 4, 100);
            s.fill_pen_path(&[(4.0, 4.0), (12.0, 4.0), (12.0, 12.0)]);
            s.spot_heal(6, 6, 3);
            s.mixer_stroke(4.0, 4.0, 9.0, 9.0, 3);
            s.red_eye(6, 6, 3);
            assert_eq!(s.doc.layers[0].pixels.data, copy.data);
            assert!(s.past.is_empty() && !s.dirty && !s.changed_since(revision));
        }
    }

    #[test]
    fn locked_transparency_keeps_the_alpha_values() {
        let mut s = StudioSession::new_blank("t", 8, 1, Rgba8::transparent());
        s.doc.layers[0].pixels.set_pixel(2, 0, Rgba8::new(9, 9, 9, 128));
        s.doc.layers[0].flags.alpha_lock = true;
        let revision = s.revision();
        s.paint_stroke(0, 0, 7, 0, BrushParams::default_round(4, Rgba8::new(200, 0, 0, 255)));
        let alpha: Vec<u8> = (0..8).map(|x| s.doc.layers[0].pixels.get_pixel(x, 0).a).collect();
        assert_eq!(alpha, [0, 0, 128, 0, 0, 0, 0, 0]);
        assert_eq!(s.doc.layers[0].pixels.get_pixel(2, 0).r, 200);
        assert!(s.changed_since(revision));
    }

    #[test]
    fn extreme_positions_do_not_stop_the_program() {
        let mut s = moved_layer();
        let bp = BrushParams::default_round(u32::MAX, Rgba8::black());
        for v in [i32::MIN, i32::MAX] {
            s.paint_stroke(v, v, v, v, BrushParams { radius: 5, ..bp });
            s.paint_quick_mask(v, v, 3, true);
            s.spot_heal(v, v, 3);
            s.healing_brush(v, v, v, v, 3);
            s.red_eye(v, v, 3);
            s.color_replace_stroke(v, v, 3, 10);
            s.apply_gradient(GradientKind::Radial, v, v, 0, 0);
            s.patch_active_selection(v, v);
        }
        for v in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            s.mixer_stroke(v, v, v, v, 3);
            s.art_history_stroke_seg(v, v, v, v, 3, 1);
            s.dynamic_brush_stroke(v, v, v, v, 3, 50, 255, 1);
            s.stroke_pen_path(&[(v, v), (v, 1.0)], true, 2);
            s.fill_pen_path(&[(v, v), (v, 1.0), (3.0, v)]);
            s.magnetic_snap(v, v);
        }
    }
}
