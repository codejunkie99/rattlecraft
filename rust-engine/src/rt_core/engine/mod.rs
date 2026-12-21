// AUTO-GENERATED from crates/engine (.rt) by tools/rattle_to_rust.py
#![allow(dead_code, unused_imports, unused_variables, unused_mut, unused_assignments, unreachable_patterns, clippy::all)]


/// Pure Rattle L5 command engine & history stack for RattleCraft.
/// Drives document edits, undo/redo, layers, transforms, adjustments, filters,
/// selections, painting, and flattening deterministically with zero UI dependencies.

use crate::rt_core::algo::{
    add_noise, apply_adjustment_surface, emboss_filter, find_edges_filter, gaussian_blur,
    high_pass, pixelate_mosaic, render_clouds, select_ellipse, select_rect, twirl_filter,
    unsharp_mask, vignette_filter,
};
use std::vec::Vec;
use crate::rt_core::color::{BlendMode, ColorMode, Rgba8};
use crate::rt_core::colormode::convert_surface_mode;
use crate::rt_core::compose::composite_document;
use crate::rt_core::doc::{AdjustmentParams, Document, FillSpec, Layer};
use crate::rt_core::geom::{Anchor, Rect};
use crate::rt_core::presets::{fill_pattern_surface, make_procedural_pattern, run_plugin_kernel};
use crate::rt_core::protools::{red_eye_remove, spot_healing_stroke};
use crate::rt_core::raster::Mask8;
use crate::rt_core::retouch::{
    auto_color_surface, auto_contrast_surface, equalize_surface, median_filter_3x3,
    motion_blur_filter, radial_blur_filter, solarize_filter, spherize_or_pinch_filter,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandOp {
    NewLayer,
    DuplicateLayer,
    DeleteLayer,
    FlattenImage,
    MergeDown,
    MoveLayerUp,
    MoveLayerDown,
    SetOpacity { opacity: u8 },
    SetBlend { blend: BlendMode },
    ToggleVisible,
    AddMask,
    DeleteMask,
    FlipH,
    FlipV,
    Rotate90Cw,
    Rotate90Ccw,
    Rotate180,
    Crop { rect: Rect },
    ResizeImage { w: u32, h: u32 },
    ResizeCanvas { w: u32, h: u32, anchor: Anchor, bg: Rgba8 },
    SelectAll,
    SelectNone,
    SelectInverse,
    SelectRect { rect: Rect },
    SelectEllipse { rect: Rect },
    InvertColors,
    Desaturate,
    BrightnessContrast { brightness: i32, contrast: i32 },
    Levels { in_black: u8, in_white: u8, gamma_x100: u16 },
    Posterize { levels: u8 },
    Threshold { level: u8 },
    GaussianBlur { radius: u32 },
    UnsharpMask { radius: u32, amount: u32 },
    HighPass { radius: u32 },
    Pixelate { cell: u32 },
    Emboss,
    FindEdges,
    AddNoise { amount: u8, mono: bool },
    Twirl { angle_deg: i32 },
    Vignette { strength: u8 },
    RenderClouds { fg: Rgba8, bg: Rgba8 },
    AddAdjustmentLayer { adj: AdjustmentParams },
    AddFillLayer { fill: FillSpec },
    FillSelection { color: Rgba8 },
    SpotHeal { x: i32, y: i32, radius: u32 },
    RedEye { x: i32, y: i32, radius: u32, darken_pct: u8 },
    MotionBlur { distance: u32, angle_deg: i32 },
    RadialBlur { strength: u32 },
    Spherize { strength_pct: i32 },
    Solarize { threshold: u8 },
    Median3x3,
    AutoContrast,
    AutoColor,
    Equalize,
    ConvertMode { mode: ColorMode },
    RunPlugin { kind_id: u8, param_x100: i32 },
    ReorderLayer { from: usize, to: usize },
    FillPattern { pattern_idx: u8, opacity: u8 },
    Undo,
    Redo,
}

#[derive(Clone, Debug)]
pub struct HistoryStack {
    pub doc: Document,
    pub past: Vec<Document>,
    pub future: Vec<Document>,
    pub max_states: usize,
}

impl HistoryStack {
    pub fn new(doc: Document, max_states: usize) -> HistoryStack {
        HistoryStack {
            doc,
            past: Vec::new(),
            future: Vec::new(),
            max_states: if max_states < 4 { 4 } else { max_states },
        }
    }

    pub fn push_snapshot(&mut self) {
        if self.past.len() >= self.max_states {
            // Drop oldest entry safely via manual shift
            let mut next = Vec::new();
            let mut i: usize = 1;
            while i < self.past.len() {
                next.push(self.past[i].clone_doc());
                i += 1;
            }
            self.past = next;
        }
        self.past.push(self.doc.clone_doc());
        self.future = Vec::new();
    }

    pub fn undo(&mut self) -> bool {
        match self.past.pop() {
            Some(prev) => {
                self.future.push(self.doc.clone_doc());
                self.doc = prev;
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self) -> bool {
        match self.future.pop() {
            Some(next) => {
                self.past.push(self.doc.clone_doc());
                self.doc = next;
                true
            }
            None => false,
        }
    }

    pub fn dispatch(&mut self, op: CommandOp) -> bool {
        match op {
            CommandOp::Undo => return self.undo(),
            CommandOp::Redo => return self.redo(),
            _ => {}
        }
        self.push_snapshot();
        apply_command(&mut self.doc, op)
    }
}

pub fn apply_command(doc: &mut Document, op: CommandOp) -> bool {
    let idx = if doc.layers.len() == 0 {
        return false;
    } else if doc.active_layer >= doc.layers.len() {
        doc.layers.len() - 1
    } else {
        doc.active_layer
    };

    match op {
        CommandOp::NewLayer => {
            let l = Layer::new_raster(doc.next_layer_id, b"Layer", doc.w, doc.h, Rgba8::transparent());
            doc.add_layer(l);
            true
        }
        CommandOp::DuplicateLayer => {
            let copy = doc.layers[idx].clone_layer(doc.next_layer_id);
            doc.add_layer(copy);
            true
        }
        CommandOp::DeleteLayer => {
            if doc.layers.len() <= 1 {
                return false;
            }
            let mut next = Vec::new();
            let mut i: usize = 0;
            while i < doc.layers.len() {
                if i != idx {
                    next.push(doc.layers[i].clone_layer(doc.layers[i].id));
                }
                i += 1;
            }
            doc.layers = next;
            if doc.active_layer >= doc.layers.len() {
                doc.active_layer = doc.layers.len() - 1;
            }
            true
        }
        CommandOp::FlattenImage => {
            let flat = composite_document(doc);
            let mut l = Layer::new_raster(1, b"Background", doc.w, doc.h, Rgba8::transparent());
            l.pixels = flat;
            doc.layers = Vec::new();
            doc.layers.push(l);
            doc.active_layer = 0;
            doc.next_layer_id = 2;
            true
        }
        CommandOp::MergeDown => {
            if idx == 0 {
                return false;
            }
            let mut pair = Document::new(doc.w, doc.h, Rgba8::transparent());
            pair.layers = Vec::new();
            pair.layers.push(doc.layers[idx - 1].clone_layer(1));
            pair.layers.push(doc.layers[idx].clone_layer(2));
            let merged = composite_document(&pair);
            doc.layers[idx - 1].pixels = merged;
            doc.layers[idx - 1].has_pixels = true;
            doc.layers[idx - 1].kind = crate::rt_core::doc::LayerKind::Raster;
            let mut next = Vec::new();
            let mut i: usize = 0;
            while i < doc.layers.len() {
                if i != idx {
                    next.push(doc.layers[i].clone_layer(doc.layers[i].id));
                }
                i += 1;
            }
            doc.layers = next;
            doc.active_layer = idx - 1;
            true
        }
        CommandOp::MoveLayerUp => {
            if idx + 1 >= doc.layers.len() {
                return false;
            }
            let a = doc.layers[idx].clone_layer(doc.layers[idx].id);
            let b = doc.layers[idx + 1].clone_layer(doc.layers[idx + 1].id);
            doc.layers[idx] = b;
            doc.layers[idx + 1] = a;
            doc.active_layer = idx + 1;
            true
        }
        CommandOp::MoveLayerDown => {
            if idx == 0 {
                return false;
            }
            let a = doc.layers[idx - 1].clone_layer(doc.layers[idx - 1].id);
            let b = doc.layers[idx].clone_layer(doc.layers[idx].id);
            doc.layers[idx - 1] = b;
            doc.layers[idx] = a;
            doc.active_layer = idx - 1;
            true
        }
        CommandOp::SetOpacity { opacity } => {
            doc.layers[idx].opacity = opacity;
            true
        }
        CommandOp::SetBlend { blend } => {
            doc.layers[idx].blend = blend;
            true
        }
        CommandOp::ToggleVisible => {
            doc.layers[idx].flags.visible = !doc.layers[idx].flags.visible;
            true
        }
        CommandOp::AddMask => {
            doc.layers[idx].has_mask = true;
            doc.layers[idx].mask = if doc.has_selection {
                doc.selection.clone_mask()
            } else {
                Mask8::new(doc.w, doc.h, 255)
            };
            true
        }
        CommandOp::DeleteMask => {
            doc.layers[idx].has_mask = false;
            doc.layers[idx].mask = Mask8::new(1, 1, 255);
            true
        }
        CommandOp::FlipH => {
            let mut i: usize = 0;
            while i < doc.layers.len() {
                if doc.layers[i].has_pixels {
                    doc.layers[i].pixels.flip_h();
                }
                i += 1;
            }
            true
        }
        CommandOp::FlipV => {
            let mut i: usize = 0;
            while i < doc.layers.len() {
                if doc.layers[i].has_pixels {
                    doc.layers[i].pixels.flip_v();
                }
                i += 1;
            }
            true
        }
        CommandOp::Rotate90Cw => {
            let old_w = doc.w;
            let old_h = doc.h;
            doc.w = old_h;
            doc.h = old_w;
            let mut i: usize = 0;
            while i < doc.layers.len() {
                if doc.layers[i].has_pixels {
                    doc.layers[i].pixels = doc.layers[i].pixels.rotate_90_cw();
                }
                i += 1;
            }
            true
        }
        CommandOp::Rotate90Ccw => {
            let old_w = doc.w;
            let old_h = doc.h;
            doc.w = old_h;
            doc.h = old_w;
            let mut i: usize = 0;
            while i < doc.layers.len() {
                if doc.layers[i].has_pixels {
                    doc.layers[i].pixels = doc.layers[i].pixels.rotate_90_ccw();
                }
                i += 1;
            }
            true
        }
        CommandOp::Rotate180 => {
            let mut i: usize = 0;
            while i < doc.layers.len() {
                if doc.layers[i].has_pixels {
                    doc.layers[i].pixels.rotate_180();
                }
                i += 1;
            }
            true
        }
        CommandOp::Crop { rect } => {
            let cr = crate::rt_core::geom::clamp_rect(doc.w, doc.h, rect);
            if cr.is_empty() {
                return false;
            }
            doc.w = cr.w;
            doc.h = cr.h;
            let mut i: usize = 0;
            while i < doc.layers.len() {
                if doc.layers[i].has_pixels {
                    doc.layers[i].pixels = doc.layers[i].pixels.crop(cr);
                }
                i += 1;
            }
            true
        }
        CommandOp::ResizeImage { w, h } => {
            let nw = crate::rt_core::geom::clamp_u32(w, 1, crate::rt_core::geom::MAX_DIM);
            let nh = crate::rt_core::geom::clamp_u32(h, 1, crate::rt_core::geom::MAX_DIM);
            doc.w = nw;
            doc.h = nh;
            let mut i: usize = 0;
            while i < doc.layers.len() {
                if doc.layers[i].has_pixels {
                    doc.layers[i].pixels = doc.layers[i].pixels.resample_bilinear(nw, nh);
                }
                i += 1;
            }
            true
        }
        CommandOp::ResizeCanvas { w, h, anchor, bg } => {
            let nw = crate::rt_core::geom::clamp_u32(w, 1, crate::rt_core::geom::MAX_DIM);
            let nh = crate::rt_core::geom::clamp_u32(h, 1, crate::rt_core::geom::MAX_DIM);
            doc.w = nw;
            doc.h = nh;
            let mut i: usize = 0;
            while i < doc.layers.len() {
                if doc.layers[i].has_pixels {
                    doc.layers[i].pixels = doc.layers[i].pixels.resize_canvas(nw, nh, anchor, bg);
                }
                i += 1;
            }
            true
        }
        CommandOp::SelectAll => {
            doc.has_selection = true;
            doc.selection = Mask8::new(doc.w, doc.h, 255);
            true
        }
        CommandOp::SelectNone => {
            doc.has_selection = false;
            doc.selection = Mask8::new(1, 1, 0);
            true
        }
        CommandOp::SelectInverse => {
            if !doc.has_selection {
                doc.has_selection = true;
                doc.selection = Mask8::new(doc.w, doc.h, 255);
            } else {
                doc.selection.invert();
            }
            true
        }
        CommandOp::SelectRect { rect } => {
            doc.has_selection = true;
            doc.selection = select_rect(doc.w, doc.h, rect);
            true
        }
        CommandOp::SelectEllipse { rect } => {
            doc.has_selection = true;
            doc.selection = select_ellipse(doc.w, doc.h, rect);
            true
        }
        CommandOp::InvertColors => {
            if doc.layers[idx].has_pixels {
                apply_adjustment_surface(&mut doc.layers[idx].pixels, AdjustmentParams::Invert, doc.has_selection, &doc.selection);
            }
            true
        }
        CommandOp::Desaturate => {
            if doc.layers[idx].has_pixels {
                let adj = AdjustmentParams::Vibrance { vibrance: 0, saturation: -100 };
                apply_adjustment_surface(&mut doc.layers[idx].pixels, adj, doc.has_selection, &doc.selection);
            }
            true
        }
        CommandOp::BrightnessContrast { brightness, contrast } => {
            if doc.layers[idx].has_pixels {
                let adj = AdjustmentParams::BrightnessContrast { brightness, contrast };
                apply_adjustment_surface(&mut doc.layers[idx].pixels, adj, doc.has_selection, &doc.selection);
            }
            true
        }
        CommandOp::Levels { in_black, in_white, gamma_x100 } => {
            if doc.layers[idx].has_pixels {
                let adj = AdjustmentParams::Levels { in_black, in_white, gamma_x100, out_black: 0, out_white: 255 };
                apply_adjustment_surface(&mut doc.layers[idx].pixels, adj, doc.has_selection, &doc.selection);
            }
            true
        }
        CommandOp::Posterize { levels } => {
            if doc.layers[idx].has_pixels {
                apply_adjustment_surface(&mut doc.layers[idx].pixels, AdjustmentParams::Posterize { levels }, doc.has_selection, &doc.selection);
            }
            true
        }
        CommandOp::Threshold { level } => {
            if doc.layers[idx].has_pixels {
                apply_adjustment_surface(&mut doc.layers[idx].pixels, AdjustmentParams::Threshold { level }, doc.has_selection, &doc.selection);
            }
            true
        }
        CommandOp::GaussianBlur { radius } => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = gaussian_blur(&doc.layers[idx].pixels, radius);
            }
            true
        }
        CommandOp::UnsharpMask { radius, amount } => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = unsharp_mask(&doc.layers[idx].pixels, radius, amount, 0);
            }
            true
        }
        CommandOp::HighPass { radius } => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = high_pass(&doc.layers[idx].pixels, radius);
            }
            true
        }
        CommandOp::Pixelate { cell } => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = pixelate_mosaic(&doc.layers[idx].pixels, cell);
            }
            true
        }
        CommandOp::Emboss => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = emboss_filter(&doc.layers[idx].pixels);
            }
            true
        }
        CommandOp::FindEdges => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = find_edges_filter(&doc.layers[idx].pixels);
            }
            true
        }
        CommandOp::AddNoise { amount, mono } => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = add_noise(&doc.layers[idx].pixels, amount, mono, 1337);
            }
            true
        }
        CommandOp::Twirl { angle_deg } => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = twirl_filter(&doc.layers[idx].pixels, angle_deg);
            }
            true
        }
        CommandOp::Vignette { strength } => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = vignette_filter(&doc.layers[idx].pixels, strength);
            }
            true
        }
        CommandOp::RenderClouds { fg, bg } => {
            doc.layers[idx].pixels = render_clouds(doc.w, doc.h, fg, bg, 42);
            doc.layers[idx].has_pixels = true;
            true
        }
        CommandOp::AddAdjustmentLayer { adj } => {
            let l = Layer::new_adjustment(doc.next_layer_id, b"Adjustment", adj);
            doc.add_layer(l);
            true
        }
        CommandOp::AddFillLayer { fill } => {
            let l = Layer::new_fill(doc.next_layer_id, b"Color Fill", fill);
            doc.add_layer(l);
            true
        }
        CommandOp::FillSelection { color } => {
            if doc.layers[idx].has_pixels {
                let mut y: u32 = 0;
                while y < doc.h {
                    let mut x: u32 = 0;
                    while x < doc.w {
                        let w = if doc.has_selection { doc.selection.get(x, y) } else { 255 };
                        if w > 0 {
                            doc.layers[idx].pixels.blend_pixel_over(x, y, color, w);
                        }
                        x += 1;
                    }
                    y += 1;
                }
            }
            true
        }
        CommandOp::SpotHeal { x, y, radius } => {
            if doc.layers[idx].has_pixels {
                spot_healing_stroke(&mut doc.layers[idx].pixels, x, y, radius, doc.has_selection, &doc.selection);
            }
            true
        }
        CommandOp::RedEye { x, y, radius, darken_pct } => {
            if doc.layers[idx].has_pixels {
                red_eye_remove(&mut doc.layers[idx].pixels, x, y, radius, darken_pct);
            }
            true
        }
        CommandOp::MotionBlur { distance, angle_deg } => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = motion_blur_filter(&doc.layers[idx].pixels, distance, angle_deg);
            }
            true
        }
        CommandOp::RadialBlur { strength } => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = radial_blur_filter(&doc.layers[idx].pixels, strength);
            }
            true
        }
        CommandOp::Spherize { strength_pct } => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = spherize_or_pinch_filter(&doc.layers[idx].pixels, strength_pct);
            }
            true
        }
        CommandOp::Solarize { threshold } => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = solarize_filter(&doc.layers[idx].pixels, threshold);
            }
            true
        }
        CommandOp::Median3x3 => {
            if doc.layers[idx].has_pixels {
                doc.layers[idx].pixels = median_filter_3x3(&doc.layers[idx].pixels);
            }
            true
        }
        CommandOp::AutoContrast => {
            if doc.layers[idx].has_pixels {
                auto_contrast_surface(&mut doc.layers[idx].pixels);
            }
            true
        }
        CommandOp::AutoColor => {
            if doc.layers[idx].has_pixels {
                auto_color_surface(&mut doc.layers[idx].pixels);
            }
            true
        }
        CommandOp::Equalize => {
            if doc.layers[idx].has_pixels {
                equalize_surface(&mut doc.layers[idx].pixels);
            }
            true
        }
        CommandOp::ConvertMode { mode } => {
            doc.mode = mode;
            let mut li: usize = 0;
            while li < doc.layers.len() {
                if doc.layers[li].has_pixels {
                    let _ = convert_surface_mode(&mut doc.layers[li].pixels, mode);
                }
                li += 1;
            }
            true
        }
        CommandOp::RunPlugin { kind_id, param_x100 } => {
            if doc.layers[idx].has_pixels {
                run_plugin_kernel(&mut doc.layers[idx].pixels, kind_id, param_x100);
            }
            true
        }
        CommandOp::ReorderLayer { from, to } => {
            let n = doc.layers.len();
            if from >= n || to >= n || from == to {
                return false;
            }
            let mut next: Vec<Layer> = Vec::with_capacity(n);
            let moved = doc.layers[from].clone_layer(doc.layers[from].id);
            let mut i: usize = 0;
            while i < n {
                if i != from {
                    next.push(doc.layers[i].clone_layer(doc.layers[i].id));
                }
                i += 1;
            }
            let mut final_layers: Vec<Layer> = Vec::with_capacity(n);
            let mut inserted = false;
            let mut j: usize = 0;
            while j < next.len() {
                if !inserted && j == to {
                    final_layers.push(moved.clone_layer(moved.id));
                    inserted = true;
                }
                final_layers.push(next[j].clone_layer(next[j].id));
                j += 1;
            }
            if !inserted {
                final_layers.push(moved);
            }
            doc.layers = final_layers;
            doc.active_layer = to;
            true
        }
        CommandOp::FillPattern { pattern_idx, opacity } => {
            if doc.layers[idx].has_pixels {
                let pat = make_procedural_pattern(pattern_idx);
                fill_pattern_surface(&mut doc.layers[idx].pixels, pat.w, pat.h, pat.data.as_slice(), opacity);
            }
            true
        }
        _ => false,
    }
}
