//! Layer, mode, Smart Object, path and preset operations of the base session.

use crate::color_modes::{SmartFilterEntry, SmartObjectData, bit_depth_label, color_mode_label, convert_surface_mode, surface_to_hdr};
use crate::formats_pro::{fill_pattern_surface, render_gradient_preset, run_plugin};
use crate::pro_tools::{TransformParams, apply_curves_luts, apply_free_transform, build_curves_lut};
use crate::rt_core::algo::apply_adjustment_surface;
use crate::rt_core::color::{BitDepth, ColorMode, Rgba8};
use crate::rt_core::doc::{AdjustmentParams, Layer, LayerKind, ShapeKind, ShapeStyle};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::StudioSession;
use crate::studio5::edit::edit_active;
use crate::studio_pro2::{ContentAwareParams, content_aware_fill};
use crate::text_engine::{TextAlign, TypeFont, TypeLayerSpec, rasterize_type_layer};

impl StudioSession {
    /// Renames the active layer. An empty name does nothing.
    pub fn rename_active_layer(&mut self, new_name: &str) {
        let (idx, name) = (self.active_layer_idx(), new_name.trim());
        if name.is_empty() || self.doc.layers.get(idx).is_none_or(|l| l.name == name.as_bytes()) {
            return;
        }
        self.push_history_merged("Rename Layer", "renameLayer");
        self.doc.layers[idx].name = name.as_bytes().to_vec();
    }

    pub fn add_shape_layer(&mut self, kind: ShapeKind, x: i32, y: i32, w: u32, h: u32, corner_radius: u16) {
        self.push_history("New Shape Layer");
        let mut l = Layer::new_raster(0, format!("{kind:?}").as_bytes(), 1, 1, Rgba8::transparent());
        l.kind = LayerKind::Shape;
        l.has_pixels = false;
        let (w, h) = (w.max(8), h.max(8));
        l.shape = ShapeStyle { kind, fill: self.foreground, stroke: Rgba8::white(), stroke_width: 2, corner_radius, sides: 6, x, y, w, h };
        self.doc.add_layer(l);
    }

    pub fn add_type_layer(&mut self, text: String, x: i32, y: i32, size_px: f32) -> u32 {
        self.push_history("New Type Layer");
        let mut l = Layer::new_raster(0, text.as_bytes(), self.doc.w, self.doc.h, Rgba8::transparent());
        let (font, align, color) = (TypeFont::InterSemiBold, TextAlign::Left, self.foreground);
        let spec = TypeLayerSpec { text, font, size_px, color, x, y, line_height: 1.2, tracking: 0.0, align };
        l.kind = LayerKind::Text;
        rasterize_type_layer(&mut l.pixels, &spec);
        let idx = self.doc.add_layer(l);
        let id = self.doc.layers[idx].id;
        self.type_specs.insert(id, spec);
        id
    }

    /// Draws a type layer again after a change of its text or format.
    pub fn rerasterize_type_layer(&mut self, layer_id: u32) {
        let (Some(spec), Some(idx)) = (self.type_specs.get(&layer_id), self.doc.find_layer_index(layer_id)) else { return };
        let mut surf = Surface::blank(self.doc.w, self.doc.h);
        rasterize_type_layer(&mut surf, spec);
        let l = &mut self.doc.layers[idx];
        (l.pixels, l.has_pixels, l.kind) = (surf, true, LayerKind::Text);
        l.name = spec.text.chars().take(24).collect::<String>().into_bytes();
        self.touch();
    }

    pub fn convert_mode(&mut self, mode: ColorMode) {
        self.push_history(format!("Convert Mode: {}", color_mode_label(mode)));
        self.color_mode = mode;
        self.solo_channel = None;
        self.channel_vis = [true; 4];
        let mut palette = Vec::new();
        for l in self.doc.layers.iter_mut().filter(|l| l.has_pixels) {
            let p = convert_surface_mode(&mut l.pixels, mode);
            if palette.is_empty() {
                palette = p;
            }
        }
        self.indexed_palette = palette;
    }

    pub fn set_bit_depth(&mut self, depth: BitDepth) {
        self.push_history(format!("Bit Depth: {} bit", bit_depth_label(depth)));
        self.bit_depth = depth;
        if depth == BitDepth::U8 {
            self.hdr_buffers.clear();
        } else {
            for l in self.doc.layers.iter().filter(|l| l.has_pixels) {
                self.hdr_buffers.insert(l.id, surface_to_hdr(&l.pixels));
            }
        }
    }

    pub fn convert_active_to_smart_object(&mut self) {
        let idx = self.active_layer_idx();
        let Some(layer) = self.doc.layers.get(idx) else { return };
        let source = if layer.has_pixels { layer.pixels.clone_surface() } else { self.composite_rgba() };
        self.push_history("Convert to Smart Object");
        let l = &mut self.doc.layers[idx];
        self.smart_objects.insert(l.id, SmartObjectData::from_surface(source.clone_surface()));
        (l.kind, l.pixels, l.has_pixels) = (LayerKind::SmartObject, source, true);
    }

    pub fn rasterize_active_smart_object(&mut self) {
        let idx = self.active_layer_idx();
        self.push_history("Rasterize Smart Object");
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if let Some(so) = self.smart_objects.remove(&l.id) {
                (l.pixels, l.has_pixels) = (so.render(), true);
            }
            l.kind = LayerKind::Raster;
        }
    }

    pub fn add_smart_filter(&mut self, fid: &str, param: i32) {
        let Some(id) = self.doc.layers.get(self.active_layer_idx()).map(|l| l.id) else { return };
        if !self.smart_objects.contains_key(&id) {
            self.convert_active_to_smart_object();
        }
        self.edit_smart_object(&format!("Smart Filter: {fid}"), |so| {
            so.filters.push(SmartFilterEntry { id: fid.to_string(), label: fid.to_string(), param, enabled: true });
            true
        });
    }

    pub fn toggle_smart_filter(&mut self, fidx: usize) {
        self.edit_smart_object("Toggle Smart Filter", |so| so.filters.get_mut(fidx).map(|f| f.enabled = !f.enabled).is_some());
    }

    pub fn remove_smart_filter(&mut self, fidx: usize) {
        self.edit_smart_object("Delete Smart Filter", |so| {
            let exists = fidx < so.filters.len();
            if exists {
                so.filters.remove(fidx);
            }
            exists
        });
    }

    pub fn reset_smart_transform(&mut self) {
        self.edit_smart_object("Reset Transform", |so| {
            so.transform = TransformParams::default();
            true
        });
    }

    /// Changes the Smart Object of the active layer and draws it again. `f` returns false when
    /// there is nothing to change.
    fn edit_smart_object(&mut self, label: &str, f: impl FnOnce(&mut SmartObjectData) -> bool) {
        let idx = self.active_layer_idx();
        let Some(id) = self.doc.layers.get(idx).map(|l| l.id) else { return };
        let Some(so) = self.smart_objects.get(&id) else { return };
        let mut changed = SmartObjectData { original: Surface::blank(1, 1), transform: so.transform, filters: so.filters.clone() };
        if !f(&mut changed) {
            return;
        }
        self.push_history(label);
        if let Some(so) = self.smart_objects.get_mut(&id) {
            (so.transform, so.filters) = (changed.transform, changed.filters);
            let l = &mut self.doc.layers[idx];
            (l.pixels, l.has_pixels) = (so.render(), true);
        }
    }

    pub fn apply_transform_to_active(&mut self, tf: TransformParams) {
        self.push_history("Free Transform");
        let idx = self.active_layer_idx();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if let Some(so) = self.smart_objects.get_mut(&l.id) {
                so.transform = tf;
                l.pixels = so.render();
            } else if l.has_pixels {
                l.pixels = apply_free_transform(&l.pixels, self.doc.w, self.doc.h, tf);
                (l.offset_x, l.offset_y) = (0, 0);
            }
        }
    }

    pub fn reorder_layer(&mut self, from: usize, to: usize) {
        let n = self.doc.layers.len();
        if from >= n || to >= n || from == to {
            return;
        }
        self.push_history("Reorder Layer");
        let layer = self.doc.layers.remove(from);
        self.doc.layers.insert(to, layer);
        self.doc.active_layer = to;
    }

    pub fn stroke_active_path(&mut self, radius: u32) {
        let Some(vp) = self.paths.get(self.active_path_idx).filter(|p| p.nodes.len() >= 2).cloned() else { return };
        self.push_history("Stroke Bezier Path");
        let (fg, idx) = (self.foreground, self.active_layer_idx());
        if let Some(l) = self.doc.layers.get_mut(idx).filter(|l| l.has_pixels) {
            vp.stroke(&mut l.pixels, fg, radius, self.doc.has_selection, &self.doc.selection);
        }
    }

    pub fn fill_active_path(&mut self) {
        let Some(vp) = self.paths.get(self.active_path_idx).filter(|p| p.nodes.len() >= 3).cloned() else { return };
        self.push_history("Fill Bezier Path");
        let (fg, idx) = (self.foreground, self.active_layer_idx());
        if let Some(l) = self.doc.layers.get_mut(idx).filter(|l| l.has_pixels) {
            vp.fill(&mut l.pixels, fg, self.doc.has_selection, &self.doc.selection);
        }
    }

    pub fn active_path_to_selection(&mut self) {
        let Some(vp) = self.paths.get(self.active_path_idx).filter(|p| p.nodes.len() >= 3).cloned() else { return };
        self.push_history("Path to Selection");
        self.doc.selection = vp.to_mask(self.doc.w, self.doc.h);
        self.doc.has_selection = true;
    }

    pub fn apply_gradient_preset(&mut self, index: usize) -> Result<(), String> {
        let g = self.gradients.get(index).cloned().ok_or_else(|| format!("There is no gradient {index}"))?;
        edit_active(self, &format!("Gradient: {}", g.name), |old| {
            let mut new = old.clone_surface();
            render_gradient_preset(&mut new, &g, true);
            Ok(new)
        })
    }

    pub fn apply_pattern_preset(&mut self, index: usize) -> Result<(), String> {
        let pat = self.patterns.get(index).cloned().ok_or_else(|| format!("There is no pattern {index}"))?;
        edit_active(self, &format!("Pattern: {}", pat.name), |old| {
            let mut new = old.clone_surface();
            fill_pattern_surface(&mut new, &pat, 220);
            Ok(new)
        })
    }

    pub fn apply_plugin_id(&mut self, id: &str) -> Result<(), String> {
        let plugin = self.plugins.iter().find(|x| x.id == id).cloned().ok_or_else(|| format!("There is no plugin {id}"))?;
        edit_active(self, &format!("Plugin: {}", plugin.name), |old| {
            let mut new = old.clone_surface();
            run_plugin(&mut new, &plugin);
            Ok(new)
        })
    }

    pub fn apply_curves_lut_active(&mut self) -> Result<(), String> {
        let luts = std::array::from_fn(|i| build_curves_lut(&self.curves_pts[i]));
        edit_active(self, "Curves Spline", |old| {
            let mut new = old.clone_surface();
            apply_curves_luts(&mut new, &luts, false, &Mask8::new(1, 1, 0));
            Ok(new)
        })
    }

    /// The pixels of the active layer, or the flat image when the active layer has no pixels.
    pub fn active_or_composite_surface(&self) -> Surface {
        match self.doc.layers.get(self.active_layer_idx()) {
            Some(l) if l.has_pixels && l.kind == LayerKind::Raster => l.pixels.clone_surface(),
            _ => self.composite_rgba(),
        }
    }

    /// Writes a result of [`Self::active_or_composite_surface`]: into the active layer, or into
    /// a new layer when the active layer has no pixels.
    pub fn replace_or_add_raster_pixels(&mut self, fallback_name: &str, surf: Surface) {
        let idx = self.active_layer_idx();
        match self.doc.layers.get_mut(idx) {
            Some(l) if l.has_pixels && l.kind == LayerKind::Raster => {
                (l.pixels, l.offset_x, l.offset_y) = (surf, 0, 0);
            }
            _ => {
                let mut l = Layer::new_raster(0, fallback_name.as_bytes(), 1, 1, Rgba8::transparent());
                l.pixels = surf;
                self.doc.add_layer(l);
            }
        }
        self.touch();
    }

    pub fn apply_content_aware_fill(&mut self, p: ContentAwareParams) {
        self.push_history("Content-Aware Fill");
        let (w, h) = (self.doc.w, self.doc.h);
        let mask = if self.doc.has_selection && (self.doc.selection.w, self.doc.selection.h) == (w, h) {
            self.doc.selection.clone_mask()
        } else {
            // Without a selection, the command fills the center of the image.
            let mut m = Mask8::new(w, h, 0);
            let part = |size: u32, f: f32| (size as f32 * f) as u32;
            for y in part(h, 0.36)..part(h, 0.64) {
                for x in part(w, 0.36)..part(w, 0.64) {
                    m.set(x, y, 255);
                }
            }
            m
        };
        let filled = content_aware_fill(&self.active_or_composite_surface(), &mask, p);
        if p.new_layer {
            let mut l = Layer::new_raster(0, b"Content-Aware Fill", 1, 1, Rgba8::transparent());
            l.pixels = filled;
            self.doc.add_layer(l);
        } else {
            self.replace_or_add_raster_pixels("Content-Aware Fill", filled);
        }
    }

    pub(crate) fn apply_direct_adj(&mut self, label: &str, adj: AdjustmentParams) {
        self.push_history(label);
        let idx = self.active_layer_idx();
        if let Some(l) = self.doc.layers.get_mut(idx).filter(|l| l.has_pixels) {
            apply_adjustment_surface(&mut l.pixels, adj, self.doc.has_selection, &self.doc.selection);
        }
    }

    pub(crate) fn add_adj_layer(&mut self, label: &str, adj: AdjustmentParams) {
        self.push_history(format!("New {label} Layer"));
        self.doc.add_layer(Layer::new_adjustment(0, label.as_bytes(), adj));
    }
}
