//! The studio session: the document, all data that belongs to it, and the base commands.
//!
//! The parts that do not depend on one command are in [`crate::studio5::project`]: undo and
//! history, transactions and the live preview, files, the clipboard, the tools, the command
//! catalog and the actions.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::{Value, json};

use crate::color_modes::{DataSet, SmartObjectData, TemplateVar};
use crate::formats_pro::{
    BrushPreset, GradientPreset, PatternPreset, PluginDef, PrintSettings, decode_raw_bytes, default_brushes, default_gradients, default_patterns,
    default_plugins, default_swatches, encode_abr, encode_aco, encode_grd_preset, encode_pat_preset,
};
use crate::io_policy::IoPolicy;
use crate::pro_tools::{BrushDynamics, TransformParams, VectorPath};
use crate::rt_core::algo::{
    Histogram, add_noise, compute_histogram, emboss_filter, find_edges_filter, gaussian_blur, high_pass, pixelate_mosaic, render_clouds,
    select_ellipse, select_magic_wand, select_rect, twirl_filter, unsharp_mask, vignette_filter,
};
use crate::rt_core::color::{BitDepth, BlendMode, ColorMode, Rgba8, lerp_u8};
use crate::rt_core::compose::composite_document;
use crate::rt_core::doc::{AdjustmentParams, Document, FillSpec, Layer, LayerKind};
use crate::rt_core::geom::{Anchor, Rect};
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::Studio5State;
use crate::studio5::project::clipboard::Clipboard;
use crate::studio5::project::history::{History, HistoryEntry};
use crate::text_engine::TypeLayerSpec;

pub use crate::studio5::project::automation::{NamedAction, RecordedAction, default_action_sets};
pub use crate::studio5::project::catalog::{COMMAND_CATALOG, CommandSpec, command_catalog};

pub struct StudioSession {
    pub doc: Document,
    pub path: Option<PathBuf>,
    /// The folder of the file that the session opens at this moment. A reader looks there for
    /// files that belong to the document, for example the textures of a 3D model, and reads them
    /// through `io`. It is `None` at all other times and for data without a file.
    pub open_folder: Option<PathBuf>,
    pub title: String,
    pub dirty: bool,
    /// The undo steps, oldest first.
    pub past: Vec<HistoryEntry>,
    /// The undone steps. The last one is the next step to redo.
    pub future: Vec<HistoryEntry>,
    /// The names of all history states. `past.len()` is the index of the current state.
    pub history_labels: Vec<String>,
    /// Limits, named snapshots, the live preview and the revision counter.
    pub history: History,
    pub type_specs: HashMap<u32, TypeLayerSpec>,
    pub clipboard: Option<Clipboard>,
    pub foreground: Rgba8,
    pub background: Rgba8,
    pub recording: bool,
    pub recorded_actions: Vec<RecordedAction>,
    pub action_sets: Vec<NamedAction>,
    pub active_action_idx: usize,
    pub action_step_cursor: usize,
    // Pro editing state: color mode, HDR depth, channels, Smart Objects, Bezier paths, presets, plugins, variables, print
    pub color_mode: ColorMode,
    pub bit_depth: BitDepth,
    pub hdr_ev_stops: f32,
    pub hdr_aces: bool,
    pub hdr_buffers: HashMap<u32, Vec<f32>>,
    pub indexed_palette: Vec<Rgba8>,
    pub channel_vis: [bool; 4],
    pub solo_channel: Option<usize>,
    pub smart_objects: HashMap<u32, SmartObjectData>,
    pub paths: Vec<VectorPath>,
    pub active_path_idx: usize,
    pub swatches: Vec<(String, Rgba8)>,
    pub gradients: Vec<GradientPreset>,
    pub patterns: Vec<PatternPreset>,
    pub brushes: Vec<BrushPreset>,
    pub plugins: Vec<PluginDef>,
    pub variables: Vec<TemplateVar>,
    pub data_sets: Vec<DataSet>,
    pub active_data_set: usize,
    pub curves_pts: [Vec<(u8, u8)>; 4],
    pub brush_dynamics: BrushDynamics,
    pub mixer_reservoir: Rgba8,
    pub art_history_snap: Surface,
    pub print_settings: PrintSettings,
    // Phases 1–4 sidecars (preserving pure Rattle .rcraft wire format compatibility)
    pub ext_styles: HashMap<u32, crate::studio_pro3::ExtendedLayerStyle>,
    pub copied_style: Option<(crate::rt_core::doc::LayerEffects, crate::studio_pro3::ExtendedLayerStyle)>,
    pub vector_masks: HashMap<u32, Mask8>,
    pub alpha_channels: Vec<crate::studio_pro3::AlphaChannel>,
    pub web_slices: Vec<crate::studio_pro3::WebSlice>,
    pub lut_preset: String,
    pub proof_profile: crate::studio_pro3::ColorProfile,
    pub gamut_warning: bool,
    pub symmetry_mode: crate::studio_pro3::SymmetryMode,
    pub autosave_path: String,
    // Studio v4 (Timeline/GIF, 3D, AI, Shader VM, Print Queue, Stylus Pressure)
    pub timeline: crate::studio_pro4::TimelineState,
    pub scene_3d: crate::studio_pro4::Scene3DState,
    pub shader_code: String,
    pub print_queue: crate::studio_pro4::PrintQueueState,
    pub pressure_curve: crate::studio_pro4::PressureCurve,
    /// Limits for all file commands. The MCP server sets a read root and a write root.
    pub io: IoPolicy,
    /// State of the Studio v5 areas.
    pub v5: Studio5State,
}

impl StudioSession {
    pub fn new_blank(title: impl Into<String>, w: u32, h: u32, bg: Rgba8) -> Self {
        let doc = Document::new(w, h, bg);
        let timeline = crate::studio_pro4::TimelineState::from_doc(&doc);
        Self {
            doc,
            path: None,
            open_folder: None,
            title: title.into(),
            dirty: false,
            past: Vec::new(),
            future: Vec::new(),
            history_labels: vec!["New Document".into()],
            history: History::default(),
            type_specs: HashMap::new(),
            clipboard: None,
            foreground: Rgba8::new(56, 189, 248, 255),
            background: Rgba8::new(15, 23, 42, 255),
            recording: false,
            recorded_actions: Vec::new(),
            action_sets: default_action_sets(),
            active_action_idx: 0,
            action_step_cursor: 0,
            color_mode: ColorMode::Rgb,
            bit_depth: BitDepth::U8,
            hdr_ev_stops: 0.0,
            hdr_aces: true,
            hdr_buffers: HashMap::new(),
            indexed_palette: Vec::new(),
            channel_vis: [true; 4],
            solo_channel: None,
            smart_objects: HashMap::new(),
            paths: Vec::new(),
            active_path_idx: 0,
            swatches: default_swatches(),
            gradients: default_gradients(),
            patterns: default_patterns(),
            brushes: default_brushes(),
            plugins: default_plugins(),
            variables: Vec::new(),
            data_sets: Vec::new(),
            active_data_set: 0,
            curves_pts: [vec![(0, 0), (255, 255)], vec![(0, 0), (255, 255)], vec![(0, 0), (255, 255)], vec![(0, 0), (255, 255)]],
            brush_dynamics: BrushDynamics::default(),
            mixer_reservoir: Rgba8::new(56, 189, 248, 255),
            art_history_snap: Surface::new(w.max(1), h.max(1), bg),
            print_settings: PrintSettings::default(),
            ext_styles: HashMap::new(),
            copied_style: None,
            vector_masks: HashMap::new(),
            alpha_channels: Vec::new(),
            web_slices: crate::studio_pro3::default_web_slices(w.max(1), h.max(1)),
            lut_preset: "Teal & Orange".into(),
            proof_profile: crate::studio_pro3::ColorProfile::Srgb,
            gamut_warning: false,
            symmetry_mode: crate::studio_pro3::SymmetryMode::Off,
            autosave_path: crate::studio5::clock::temp_dir().join("rattlecraft_autosave.rcraft").display().to_string(),
            timeline,
            scene_3d: crate::studio_pro4::Scene3DState::default(),
            shader_code: crate::studio_pro4::shader_plugin_presets()[0].code.into(),
            print_queue: crate::studio_pro4::PrintQueueState::new(),
            pressure_curve: crate::studio_pro4::PressureCurve::Linear,
            io: IoPolicy::unrestricted(),
            v5: Studio5State::default(),
        }
    }

    pub fn active_layer_idx(&self) -> usize {
        if self.doc.layers.is_empty() { 0 } else { self.doc.active_layer.min(self.doc.layers.len() - 1) }
    }

    /// Flattens the document for the canvas, with the view settings: soft proof, gamut
    /// warning, channel view and exposure.
    pub fn composite_rgba(&self) -> Surface {
        crate::studio5::compositor::composite_view(self)
    }

    /// Flattens the document for export and for commands that read merged pixels. The view
    /// settings do not change this result.
    pub fn composite_output(&self) -> Surface {
        crate::studio5::compositor::composite_output(self)
    }

    /// Parallelized checkerboard compositing for ultra-fast GPU viewport frame updates.
    pub fn composite_checker_parallel(&self, flat: &Surface, cell: u32) -> Vec<u8> {
        use rayon::prelude::*;
        let w = flat.w as usize;
        let h = flat.h as usize;
        let csz = cell.max(2) as usize;
        let mut out = vec![0u8; w * h * 4];
        out.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
            let src_row = &flat.data[y * w * 4..(y + 1) * w * 4];
            for x in 0..w {
                let light = ((x / csz) + (y / csz)) % 2 == 0;
                let bg = if light { 204u8 } else { 153u8 };
                let o = x * 4;
                let sa = src_row[o + 3];
                if sa == 255 {
                    row[o] = src_row[o];
                    row[o + 1] = src_row[o + 1];
                    row[o + 2] = src_row[o + 2];
                    row[o + 3] = 255;
                } else if sa == 0 {
                    row[o] = bg;
                    row[o + 1] = bg;
                    row[o + 2] = bg;
                    row[o + 3] = 255;
                } else {
                    row[o] = lerp_u8(bg, src_row[o], sa);
                    row[o + 1] = lerp_u8(bg, src_row[o + 1], sa);
                    row[o + 2] = lerp_u8(bg, src_row[o + 2], sa);
                    row[o + 3] = 255;
                }
            }
        });
        out
    }

    pub fn histogram(&self) -> Histogram {
        let flat = self.composite_rgba();
        compute_histogram(&flat)
    }

    pub fn layer_name(&self, idx: usize) -> String {
        self.doc.layers.get(idx).map(|l| String::from_utf8_lossy(&l.name).into_owned()).unwrap_or_default()
    }

    /// The commands that no Studio v5 area implements. Use [`Self::dispatch`] to run a command.
    pub(crate) fn dispatch_base(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        let get_u32 = |k: &str, def: u32| params.get(k).and_then(|v| v.as_u64()).map_or(def, |v| v as u32);
        let get_i32 = |k: &str, def: i32| params.get(k).and_then(|v| v.as_i64()).map_or(def, |v| v as i32);
        let get_str = |k: &str| params.get(k).and_then(|v| v.as_str()).map(|s| s.to_string());
        let get_bool = |k: &str, def: bool| params.get(k).and_then(|v| v.as_bool()).unwrap_or(def);

        let idx = self.active_layer_idx();

        match id {
            "file.export.exportPsd" => {
                let name = crate::studio5::project::file::file_name(&self.title, "psd");
                let p = self.output_path(params, &name).with_extension("psd");
                let (path, bytes) = self.save_path(p, params)?;
                Ok(json!({"ok": true, "path": path.display().to_string(), "bytes": bytes, "format": "psd"}))
            }
            "edit.fill" => {
                self.push_history("Fill");
                let c = self.foreground;
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        for y in 0..l.pixels.h {
                            for x in 0..l.pixels.w {
                                let w = if self.doc.has_selection { self.doc.selection.get(x, y) } else { 255 };
                                if w > 0 {
                                    l.pixels.blend_pixel_over(x, y, c, w);
                                }
                            }
                        }
                    }
                }
                Ok(json!({"ok": true}))
            }
            "image.imageSize" => {
                let w = get_u32("width", self.doc.w).clamp(1, 16384);
                let h = get_u32("height", self.doc.h).clamp(1, 16384);
                self.push_history("Image Size");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::ResizeImage { w, h });
                Ok(json!({"ok": true, "width": w, "height": h}))
            }
            "image.canvasSize" => {
                let w = get_u32("width", self.doc.w).clamp(1, 16384);
                let h = get_u32("height", self.doc.h).clamp(1, 16384);
                let ax = get_u32("ax", 1).min(2) as u8;
                let ay = get_u32("ay", 1).min(2) as u8;
                self.push_history("Canvas Size");
                crate::rt_core::engine::apply_command(
                    &mut self.doc,
                    crate::rt_core::engine::CommandOp::ResizeCanvas { w, h, anchor: Anchor { ax, ay }, bg: Rgba8::transparent() },
                );
                Ok(json!({"ok": true, "width": w, "height": h}))
            }
            "image.crop" => {
                let x = get_u32("x", 0);
                let y = get_u32("y", 0);
                let w = get_u32("w", self.doc.w);
                let h = get_u32("h", self.doc.h);
                self.push_history("Crop");
                let ok =
                    crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::Crop { rect: Rect::new(x, y, w, h) });
                Ok(json!({"ok": ok, "width": self.doc.w, "height": self.doc.h}))
            }
            "image.trim" => {
                let bounds = self.composite_rgba().opaque_bounds();
                if bounds.is_empty() {
                    return Ok(json!({"ok": false}));
                }
                self.push_history("Trim");
                let ok = crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::Crop { rect: bounds });
                Ok(json!({"ok": ok, "width": self.doc.w, "height": self.doc.h}))
            }
            "image.imageRotation.90CW" => {
                self.push_history("Rotate 90° CW");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::Rotate90Cw);
                Ok(json!({"ok": true, "width": self.doc.w, "height": self.doc.h}))
            }
            "image.imageRotation.90CCW" => {
                self.push_history("Rotate 90° CCW");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::Rotate90Ccw);
                Ok(json!({"ok": true, "width": self.doc.w, "height": self.doc.h}))
            }
            "image.imageRotation.180" => {
                self.push_history("Rotate 180°");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::Rotate180);
                Ok(json!({"ok": true}))
            }
            "image.imageRotation.flipHorizontal" => {
                self.push_history("Flip Horizontal");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::FlipH);
                Ok(json!({"ok": true}))
            }
            "image.imageRotation.flipVertical" => {
                self.push_history("Flip Vertical");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::FlipV);
                Ok(json!({"ok": true}))
            }
            "image.adjustments.brightnessContrast" => {
                let adj = AdjustmentParams::BrightnessContrast { brightness: get_i32("brightness", 15), contrast: get_i32("contrast", 15) };
                self.apply_direct_adj("Brightness/Contrast", adj);
                Ok(json!({"ok": true}))
            }
            "image.adjustments.levels" => {
                let adj = AdjustmentParams::Levels {
                    in_black: get_u32("in_black", 10).min(254) as u8,
                    in_white: get_u32("in_white", 245).clamp(1, 255) as u8,
                    gamma_x100: get_u32("gamma_x100", 110).clamp(10, 999) as u16,
                    out_black: get_u32("out_black", 0).min(255) as u8,
                    out_white: get_u32("out_white", 255).min(255) as u8,
                };
                self.apply_direct_adj("Levels", adj);
                Ok(json!({"ok": true}))
            }
            "image.adjustments.curves" => {
                let adj = AdjustmentParams::Curves {
                    shadows: get_i32("shadows", -10) as i16,
                    midtones: get_i32("midtones", 15) as i16,
                    highlights: get_i32("highlights", 10) as i16,
                    black_pt: get_u32("black_pt", 0).min(254) as u8,
                    white_pt: get_u32("white_pt", 255).clamp(1, 255) as u8,
                };
                self.apply_direct_adj("Curves", adj);
                Ok(json!({"ok": true}))
            }
            "image.adjustments.exposure" => {
                let adj = AdjustmentParams::Exposure {
                    exposure_x100: get_i32("exposure", 20),
                    offset_x1000: get_i32("offset", 0),
                    gamma_x100: get_u32("gamma_x100", 100).clamp(10, 999) as u16,
                };
                self.apply_direct_adj("Exposure", adj);
                Ok(json!({"ok": true}))
            }
            "image.adjustments.vibrance" => {
                let adj = AdjustmentParams::Vibrance { vibrance: get_i32("vibrance", 35), saturation: get_i32("saturation", 10) };
                self.apply_direct_adj("Vibrance", adj);
                Ok(json!({"ok": true}))
            }
            "image.adjustments.hueSaturation" => {
                let adj = AdjustmentParams::HueSaturation {
                    hue: get_i32("hue", 20),
                    saturation: get_i32("saturation", 15),
                    lightness: get_i32("lightness", 0),
                    colorize: get_bool("colorize", false),
                };
                self.apply_direct_adj("Hue/Saturation", adj);
                Ok(json!({"ok": true}))
            }
            "image.adjustments.colorBalance" => {
                let adj = AdjustmentParams::ColorBalance {
                    shadows_r: get_i32("shadows_r", 0) as i16,
                    shadows_g: get_i32("shadows_g", 0) as i16,
                    shadows_b: get_i32("shadows_b", 12) as i16,
                    mid_r: get_i32("mid_r", 10) as i16,
                    mid_g: get_i32("mid_g", 0) as i16,
                    mid_b: get_i32("mid_b", -5) as i16,
                    hi_r: get_i32("hi_r", 15) as i16,
                    hi_g: get_i32("hi_g", 5) as i16,
                    hi_b: get_i32("hi_b", -8) as i16,
                };
                self.apply_direct_adj("Color Balance", adj);
                Ok(json!({"ok": true}))
            }
            "image.adjustments.blackAndWhite" => {
                let adj = AdjustmentParams::BlackWhite { reds: 40, yellows: 60, greens: 40, cyans: 60, blues: 20, magentas: 80 };
                self.apply_direct_adj("Black & White", adj);
                Ok(json!({"ok": true}))
            }
            "image.adjustments.photoFilter" => {
                let adj = AdjustmentParams::PhotoFilter { color: Rgba8::new(236, 138, 0, 255), density: get_u32("density", 65).min(255) as u8 };
                self.apply_direct_adj("Photo Filter", adj);
                Ok(json!({"ok": true}))
            }
            "image.adjustments.invert" => {
                self.apply_direct_adj("Invert", AdjustmentParams::Invert);
                Ok(json!({"ok": true}))
            }
            "image.adjustments.posterize" => {
                self.apply_direct_adj("Posterize", AdjustmentParams::Posterize { levels: get_u32("levels", 4).clamp(2, 255) as u8 });
                Ok(json!({"ok": true}))
            }
            "image.adjustments.threshold" => {
                self.apply_direct_adj("Threshold", AdjustmentParams::Threshold { level: get_u32("level", 128).min(255) as u8 });
                Ok(json!({"ok": true}))
            }
            "image.adjustments.desaturate" => {
                self.apply_direct_adj("Desaturate", AdjustmentParams::Vibrance { vibrance: 0, saturation: -100 });
                Ok(json!({"ok": true}))
            }
            "image.autoTone" => {
                let h = self.histogram();
                let adj = AdjustmentParams::Levels {
                    in_black: h.min_luma,
                    in_white: h.max_luma.max(h.min_luma.saturating_add(1)),
                    gamma_x100: 100,
                    out_black: 0,
                    out_white: 255,
                };
                self.apply_direct_adj("Auto Tone", adj);
                Ok(json!({"ok": true, "min": h.min_luma, "max": h.max_luma}))
            }
            "layer.new.layer" => {
                let name = get_str("name").unwrap_or_else(|| format!("Layer {}", self.doc.next_layer_id));
                self.push_history("New Layer");
                let l = Layer::new_raster(self.doc.next_layer_id, name.as_bytes(), self.doc.w, self.doc.h, Rgba8::transparent());
                self.doc.add_layer(l);
                Ok(json!({"ok": true, "active_layer": self.doc.active_layer}))
            }
            "layer.new.group" => {
                self.push_history("New Group");
                let mut l = Layer::new_raster(self.doc.next_layer_id, b"Group", 1, 1, Rgba8::transparent());
                l.kind = LayerKind::Group;
                l.has_pixels = false;
                l.blend = BlendMode::PassThrough;
                self.doc.add_layer(l);
                Ok(json!({"ok": true}))
            }
            "layer.duplicateLayer" => {
                self.push_history("Duplicate Layer");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::DuplicateLayer);
                Ok(json!({"ok": true}))
            }
            "layer.delete.layer" => {
                self.push_history("Delete Layer");
                let ok = crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::DeleteLayer);
                Ok(json!({"ok": ok}))
            }
            "layer.mergeDown" => {
                self.push_history("Merge Down");
                let ok = crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::MergeDown);
                Ok(json!({"ok": ok}))
            }
            "layer.flattenImage" => {
                self.push_history("Flatten Image");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::FlattenImage);
                self.type_specs.clear();
                Ok(json!({"ok": true}))
            }
            "layer.arrange.bringForward" => {
                self.push_history("Bring Forward");
                let ok = crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::MoveLayerUp);
                Ok(json!({"ok": ok}))
            }
            "layer.arrange.sendBackward" => {
                self.push_history("Send Backward");
                let ok = crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::MoveLayerDown);
                Ok(json!({"ok": ok}))
            }
            "layer.layerMask.revealAll" => {
                self.push_history("Add Layer Mask");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::AddMask);
                Ok(json!({"ok": true}))
            }
            "layer.layerMask.delete" => {
                self.push_history("Delete Layer Mask");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::DeleteMask);
                Ok(json!({"ok": true}))
            }
            "layer.setBlendMode" => {
                let m = get_u32("mode", 1).min(33) as u8;
                self.push_history("Change Blend Mode");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::SetBlend { blend: BlendMode::from_u8(m) });
                Ok(json!({"ok": true}))
            }
            "layer.setOpacity" => {
                let op = get_u32("opacity", 255).min(255) as u8;
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    l.opacity = op;
                    self.dirty = true;
                }
                Ok(json!({"ok": true, "opacity": op}))
            }
            "layer.toggleVisible" => {
                self.push_history("Toggle Visibility");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::ToggleVisible);
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.brightnessContrast" => {
                self.add_adj_layer("Brightness/Contrast", AdjustmentParams::BrightnessContrast { brightness: 12, contrast: 18 });
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.levels" => {
                self.add_adj_layer("Levels", AdjustmentParams::Levels { in_black: 10, in_white: 245, gamma_x100: 108, out_black: 0, out_white: 255 });
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.curves" => {
                self.add_adj_layer("Curves", AdjustmentParams::Curves { shadows: -12, midtones: 18, highlights: 12, black_pt: 0, white_pt: 255 });
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.vibrance" => {
                self.add_adj_layer("Vibrance", AdjustmentParams::Vibrance { vibrance: 32, saturation: 8 });
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.hueSaturation" => {
                self.add_adj_layer("Hue/Saturation", AdjustmentParams::HueSaturation { hue: 15, saturation: 20, lightness: 0, colorize: false });
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.colorBalance" => {
                self.add_adj_layer(
                    "Color Balance",
                    AdjustmentParams::ColorBalance {
                        shadows_r: 0,
                        shadows_g: 2,
                        shadows_b: 12,
                        mid_r: 10,
                        mid_g: 0,
                        mid_b: -6,
                        hi_r: 14,
                        hi_g: 6,
                        hi_b: -8,
                    },
                );
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.blackAndWhite" => {
                self.add_adj_layer(
                    "Black & White",
                    AdjustmentParams::BlackWhite { reds: 40, yellows: 60, greens: 40, cyans: 60, blues: 20, magentas: 80 },
                );
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.photoFilter" => {
                self.add_adj_layer("Photo Filter", AdjustmentParams::PhotoFilter { color: Rgba8::new(236, 138, 0, 255), density: 60 });
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.invert" => {
                self.add_adj_layer("Invert", AdjustmentParams::Invert);
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.posterize" => {
                self.add_adj_layer("Posterize", AdjustmentParams::Posterize { levels: 5 });
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.threshold" => {
                self.add_adj_layer("Threshold", AdjustmentParams::Threshold { level: 128 });
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.gradientMap" => {
                self.add_adj_layer(
                    "Gradient Map",
                    AdjustmentParams::GradientMap { dark: Rgba8::new(15, 23, 62, 255), light: Rgba8::new(253, 224, 128, 255) },
                );
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.colorLookup" => {
                self.add_adj_layer("Color Lookup", AdjustmentParams::ColorLookup { warmth: 18, contrast: 16, fade: 28 });
                Ok(json!({"ok": true}))
            }
            "layer.newFillLayer.solidColor" => {
                self.push_history("New Solid Color Layer");
                let l = Layer::new_fill(self.doc.next_layer_id, b"Color Fill", FillSpec::Solid { color: self.foreground });
                self.doc.add_layer(l);
                Ok(json!({"ok": true}))
            }
            "layer.newFillLayer.gradient" => {
                self.push_history("New Gradient Fill Layer");
                let l = Layer::new_fill(
                    self.doc.next_layer_id,
                    b"Gradient Fill",
                    FillSpec::LinearGradient { start: self.foreground, end: self.background, angle_deg: 45 },
                );
                self.doc.add_layer(l);
                Ok(json!({"ok": true}))
            }
            "layer.layerStyle.dropShadow" => {
                self.push_history("Drop Shadow FX");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    l.effects.drop_shadow_on = !l.effects.drop_shadow_on;
                }
                Ok(json!({"ok": true}))
            }
            "layer.layerStyle.outerGlow" => {
                self.push_history("Outer Glow FX");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    l.effects.outer_glow_on = !l.effects.outer_glow_on;
                }
                Ok(json!({"ok": true}))
            }
            "layer.layerStyle.colorOverlay" => {
                self.push_history("Color Overlay FX");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    l.effects.color_overlay_on = !l.effects.color_overlay_on;
                }
                Ok(json!({"ok": true}))
            }
            "type.new" => {
                let text = get_str("text").unwrap_or_else(|| "RattleCraft".into());
                let x = get_i32("x", (self.doc.w / 6) as i32);
                let y = get_i32("y", (self.doc.h / 3) as i32);
                let size = get_u32("size", 42) as f32;
                let lid = self.add_type_layer(text, x, y, size);
                Ok(json!({"ok": true, "layer_id": lid}))
            }
            "type.rasterize" => {
                self.push_history("Rasterize Type");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    self.type_specs.remove(&l.id);
                    l.kind = LayerKind::Raster;
                }
                Ok(json!({"ok": true}))
            }
            "select.all" => {
                self.push_history("Select All");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::SelectAll);
                Ok(json!({"ok": true}))
            }
            "select.deselect" => {
                self.push_history("Deselect");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::SelectNone);
                Ok(json!({"ok": true}))
            }
            "select.inverse" => {
                self.push_history("Inverse Selection");
                crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::SelectInverse);
                Ok(json!({"ok": true}))
            }
            "select.rect" => {
                let r = Rect::new(get_u32("x", 0), get_u32("y", 0), get_u32("w", self.doc.w / 2), get_u32("h", self.doc.h / 2));
                self.doc.has_selection = true;
                self.doc.selection = select_rect(self.doc.w, self.doc.h, r);
                Ok(json!({"ok": true}))
            }
            "select.ellipse" => {
                let r = Rect::new(get_u32("x", 0), get_u32("y", 0), get_u32("w", self.doc.w / 2), get_u32("h", self.doc.h / 2));
                self.doc.has_selection = true;
                self.doc.selection = select_ellipse(self.doc.w, self.doc.h, r);
                Ok(json!({"ok": true}))
            }
            "select.magicWand" => {
                let x = get_u32("x", 0);
                let y = get_u32("y", 0);
                let tol = get_u32("tolerance", 28).min(255) as u8;
                let contig = get_bool("contiguous", true);
                let flat = self.composite_rgba();
                self.doc.has_selection = true;
                self.doc.selection = select_magic_wand(&flat, x, y, tol, contig);
                Ok(json!({"ok": true, "selected": self.doc.selection.count_selected()}))
            }
            "filter.blur.gaussianBlur" => {
                let radius = get_u32("radius", 6);
                self.push_history("Gaussian Blur");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = gaussian_blur(&l.pixels, radius);
                    }
                }
                Ok(json!({"ok": true, "radius": radius}))
            }
            "filter.sharpen.unsharpMask" => {
                let radius = get_u32("radius", 2);
                let amount = get_u32("amount", 100);
                self.push_history("Unsharp Mask");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = unsharp_mask(&l.pixels, radius, amount, 0);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.other.highPass" => {
                let radius = get_u32("radius", 4);
                self.push_history("High Pass");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = high_pass(&l.pixels, radius);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.pixelate.mosaic" => {
                let cell = get_u32("cell", 12);
                self.push_history("Mosaic");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = pixelate_mosaic(&l.pixels, cell);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.stylize.emboss" => {
                self.push_history("Emboss");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = emboss_filter(&l.pixels);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.stylize.findEdges" => {
                self.push_history("Find Edges");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = find_edges_filter(&l.pixels);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.noise.addNoise" => {
                let amount = get_u32("amount", 22).min(100) as u8;
                let mono = get_bool("mono", true);
                self.push_history("Add Noise");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = add_noise(&l.pixels, amount, mono, 1337);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.distort.twirl" => {
                let angle = get_i32("angle", 120);
                self.push_history("Twirl");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = twirl_filter(&l.pixels, angle);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.lens.vignette" => {
                let strength = get_u32("strength", 55).min(100) as u8;
                self.push_history("Vignette");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = vignette_filter(&l.pixels, strength);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.render.clouds" => {
                self.push_history("Render Clouds");
                let fg = self.foreground;
                let bg = self.background;
                let dw = self.doc.w;
                let dh = self.doc.h;
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    l.pixels = render_clouds(dw, dh, fg, bg, 99);
                    l.has_pixels = true;
                }
                Ok(json!({"ok": true}))
            }
            "file.scripts.deleteAllEmptyLayers" => {
                self.push_history("Delete Empty Layers");
                let mut removed = 0usize;
                let mut i = self.doc.layers.len();
                while i > 1 {
                    i -= 1;
                    let empty = self.doc.layers[i].kind == LayerKind::Raster
                        && self.doc.layers[i].has_pixels
                        && self.doc.layers[i].pixels.opaque_bounds().is_empty();
                    if empty {
                        self.doc.layers.remove(i);
                        removed += 1;
                    }
                }
                self.doc.active_layer = self.active_layer_idx();
                Ok(json!({"ok": true, "removed": removed}))
            }
            "file.scripts.flattenAllMasks" => {
                self.push_history("Flatten All Masks");
                for l in &mut self.doc.layers {
                    if l.has_mask && l.has_pixels {
                        for y in 0..l.pixels.h {
                            for x in 0..l.pixels.w {
                                let m = l.mask.get(x.min(l.mask.w - 1), y.min(l.mask.h - 1)) as u32;
                                let mut c = l.pixels.get_pixel(x, y);
                                c.a = ((c.a as u32 * m) / 255) as u8;
                                l.pixels.set_pixel(x, y, c);
                            }
                        }
                        l.has_mask = false;
                    }
                }
                Ok(json!({"ok": true}))
            }
            "image.adjustments.autoContrast" => {
                self.push_history("Auto Contrast");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        crate::tools_ext::auto_contrast_surface(&mut l.pixels);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "image.adjustments.autoColor" => {
                self.push_history("Auto Color");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        crate::tools_ext::auto_color_surface(&mut l.pixels);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "image.adjustments.equalize" => {
                self.push_history("Equalize");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        crate::tools_ext::equalize_surface(&mut l.pixels);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "layer.rasterizeLayer" => {
                self.push_history("Rasterize Layer");
                let w = self.doc.w;
                let h = self.doc.h;
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if !l.has_pixels {
                        let mut single = Document::new(w, h, Rgba8::transparent());
                        single.layers = vec![l.clone_layer(l.id)];
                        l.pixels = composite_document(&single);
                        l.has_pixels = true;
                    }
                    self.type_specs.remove(&l.id);
                    l.kind = LayerKind::Raster;
                }
                Ok(json!({"ok": true}))
            }
            "layer.arrange.bringToFront" => {
                if idx + 1 < self.doc.layers.len() {
                    self.push_history("Bring to Front");
                    let l = self.doc.layers.remove(idx);
                    self.doc.layers.push(l);
                    self.doc.active_layer = self.doc.layers.len() - 1;
                }
                Ok(json!({"ok": true}))
            }
            "layer.arrange.sendToBack" => {
                if idx > 1 {
                    self.push_history("Send to Back");
                    let l = self.doc.layers.remove(idx);
                    self.doc.layers.insert(1, l);
                    self.doc.active_layer = 1;
                }
                Ok(json!({"ok": true}))
            }
            "layer.layerStyle.clearLayerStyle" => {
                self.push_history("Clear Layer Style");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    l.effects = crate::rt_core::doc::LayerEffects::none();
                }
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.exposure" => {
                self.add_adj_layer("Exposure", AdjustmentParams::Exposure { exposure_x100: 25, offset_x1000: 0, gamma_x100: 100 });
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.channelMixer" => {
                self.add_adj_layer("Channel Mixer", AdjustmentParams::ChannelMixer { r_pct: 100, g_pct: 100, b_pct: 100, mono: false });
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.selectiveColor" => {
                self.add_adj_layer("Selective Color", AdjustmentParams::SelectiveColor { cyan: 0, magenta: 0, yellow: 0, black: 0 });
                Ok(json!({"ok": true}))
            }
            "select.modify.expand" => {
                if self.doc.has_selection {
                    self.push_history("Expand Selection");
                    self.doc.selection = crate::tools_ext::modify_selection_expand(&self.doc.selection, get_u32("radius", 4));
                }
                Ok(json!({"ok": true}))
            }
            "select.modify.contract" => {
                if self.doc.has_selection {
                    self.push_history("Contract Selection");
                    self.doc.selection = crate::tools_ext::modify_selection_contract(&self.doc.selection, get_u32("radius", 4));
                }
                Ok(json!({"ok": true}))
            }
            "select.modify.feather" => {
                if self.doc.has_selection {
                    self.push_history("Feather Selection");
                    self.doc.selection = crate::tools_ext::modify_selection_feather(&self.doc.selection, get_u32("radius", 5));
                }
                Ok(json!({"ok": true}))
            }
            "filter.blur.motionBlur" => {
                let dist = get_u32("distance", 16);
                let ang = get_i32("angle", 0);
                self.push_history("Motion Blur");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = crate::tools_ext::motion_blur_filter(&l.pixels, dist, ang);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.blur.radialBlur" => {
                let strength = get_u32("strength", 8);
                self.push_history("Radial Blur");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = crate::tools_ext::radial_blur_filter(&l.pixels, strength);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.noise.median" => {
                self.push_history("Median (3x3)");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = crate::tools_ext::median_filter_3x3(&l.pixels);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.distort.spherize" => {
                let amt = get_i32("amount", 60);
                self.push_history("Spherize");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = crate::tools_ext::spherize_or_pinch_filter(&l.pixels, amt);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.distort.pinch" => {
                let amt = get_i32("amount", 60);
                self.push_history("Pinch");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = crate::tools_ext::spherize_or_pinch_filter(&l.pixels, -amt.abs());
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.stylize.solarize" => {
                let thr = get_u32("threshold", 128).min(255) as u8;
                self.push_history("Solarize");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = crate::tools_ext::solarize_filter(&l.pixels, thr);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.sharpen.sharpen" => {
                self.push_history("Sharpen");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = unsharp_mask(&l.pixels, 1, 80, 0);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "filter.blur.blurMore" => {
                self.push_history("Blur More");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = gaussian_blur(&l.pixels, 3);
                    }
                }
                Ok(json!({"ok": true}))
            }
            "image.adjustments.curvesSpline" => {
                self.apply_curves_lut_active()?;
                Ok(json!({"ok": true}))
            }
            "edit.freeTransform" => {
                let tf = TransformParams {
                    tx: params.get("tx").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                    ty: params.get("ty").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                    scale_x: params.get("scaleX").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                    scale_y: params.get("scaleY").and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                    rotate_deg: params.get("rotateDeg").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                    skew_x_deg: params.get("skewXDeg").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                    flip_h: params.get("flipH").and_then(|v| v.as_bool()).unwrap_or(false),
                    flip_v: params.get("flipV").and_then(|v| v.as_bool()).unwrap_or(false),
                };
                self.apply_transform_to_active(tf);
                Ok(json!({"ok": true}))
            }
            "layer.reorder" => {
                let from = params.get("from").and_then(|v| v.as_u64()).unwrap_or(idx as u64) as usize;
                let to = params.get("to").and_then(|v| v.as_u64()).unwrap_or(idx as u64) as usize;
                self.reorder_layer(from, to);
                Ok(json!({"ok": true}))
            }
            "layer.smartObjects.convertToSmartObject" => {
                self.convert_active_to_smart_object();
                Ok(json!({"ok": true}))
            }
            "layer.smartObjects.rasterize" => {
                self.rasterize_active_smart_object();
                Ok(json!({"ok": true}))
            }
            "layer.smartObjects.addFilter" => {
                let fid = params.get("filter").and_then(|v| v.as_str()).unwrap_or("gaussianBlur").to_string();
                let pval = params.get("param").and_then(|v| v.as_i64()).unwrap_or(4) as i32;
                self.add_smart_filter(&fid, pval);
                Ok(json!({"ok": true}))
            }
            "layer.smartObjects.toggleFilter" => {
                let fi = params.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                self.toggle_smart_filter(fi);
                Ok(json!({"ok": true}))
            }
            "layer.smartObjects.removeFilter" => {
                let fi = params.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                self.remove_smart_filter(fi);
                Ok(json!({"ok": true}))
            }
            "layer.smartObjects.resetTransform" => {
                self.reset_smart_transform();
                Ok(json!({"ok": true}))
            }
            "paths.new" => {
                let name = params.get("name").and_then(|v| v.as_str()).map(String::from).unwrap_or_else(|| format!("Path {}", self.paths.len() + 1));
                self.paths.push(VectorPath { name, closed: false, nodes: Vec::new() });
                self.active_path_idx = self.paths.len() - 1;
                Ok(json!({"ok": true, "index": self.active_path_idx}))
            }
            "paths.delete" => {
                if !self.paths.is_empty() {
                    let pi = self.active_path_idx.min(self.paths.len() - 1);
                    self.paths.remove(pi);
                    self.active_path_idx = self.active_path_idx.min(self.paths.len().saturating_sub(1));
                }
                Ok(json!({"ok": true}))
            }
            "paths.toggleClosed" => {
                if let Some(vp) = self.paths.get_mut(self.active_path_idx) {
                    vp.closed = !vp.closed;
                }
                Ok(json!({"ok": true}))
            }
            "paths.stroke" => {
                let r = params.get("radius").and_then(|v| v.as_u64()).unwrap_or(3) as u32;
                self.stroke_active_path(r);
                Ok(json!({"ok": true}))
            }
            "paths.fill" => {
                self.fill_active_path();
                Ok(json!({"ok": true}))
            }
            "paths.makeSelection" => {
                self.active_path_to_selection();
                Ok(json!({"ok": true}))
            }
            "channels.toggleVisibility" => {
                let ci = params.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                if ci < 4 {
                    self.channel_vis[ci] = !self.channel_vis[ci];
                    self.solo_channel = None;
                }
                Ok(json!({"ok": true}))
            }
            "channels.solo" => {
                let ci = params.get("index").and_then(|v| v.as_i64()).unwrap_or(-1);
                self.solo_channel = if ci < 0 || ci >= 4 { None } else { Some(ci as usize) };
                Ok(json!({"ok": true}))
            }
            "presets.addSwatch" => {
                let name = params
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(String::from)
                    .unwrap_or_else(|| format!("#{:02X}{:02X}{:02X}", self.foreground.r, self.foreground.g, self.foreground.b));
                self.swatches.push((name, self.foreground));
                Ok(json!({"ok": true, "count": self.swatches.len()}))
            }
            "presets.applyGradient" => {
                let gi = params.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                self.apply_gradient_preset(gi)?;
                Ok(json!({"ok": true}))
            }
            "presets.fillPattern" => {
                let pi = params.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                self.apply_pattern_preset(pi)?;
                Ok(json!({"ok": true}))
            }
            "presets.exportAco" => {
                let p = self.output_path(params, "rattlecraft.aco");
                let bytes = encode_aco(&self.swatches);
                let p = self.io.write(&p, &bytes)?;
                Ok(json!({"ok": true, "path": p.display().to_string(), "bytes": bytes.len()}))
            }
            "presets.exportAbr" => {
                let p = self.output_path(params, "rattlecraft.abr");
                let bytes = encode_abr(&self.brushes);
                let p = self.io.write(&p, &bytes)?;
                Ok(json!({"ok": true, "path": p.display().to_string(), "bytes": bytes.len()}))
            }
            "presets.exportPat" => {
                let p = self.output_path(params, "rattlecraft.pat");
                let pat = self.patterns.first().ok_or("No pattern")?;
                let bytes = encode_pat_preset(pat);
                let p = self.io.write(&p, &bytes)?;
                Ok(json!({"ok": true, "path": p.display().to_string(), "bytes": bytes.len()}))
            }
            "presets.exportGrd" => {
                let p = self.output_path(params, "rattlecraft.grd");
                let grd = self.gradients.first().ok_or("No gradient")?;
                let bytes = encode_grd_preset(grd);
                let p = self.io.write(&p, &bytes)?;
                Ok(json!({"ok": true, "path": p.display().to_string(), "bytes": bytes.len()}))
            }
            "filter.plugin.ortonGlow" => {
                self.apply_plugin_id("orton_glow")?;
                Ok(json!({"ok": true}))
            }
            "filter.plugin.filmGrain" => {
                self.apply_plugin_id("film_grain")?;
                Ok(json!({"ok": true}))
            }
            "filter.plugin.tealOrange" => {
                self.apply_plugin_id("teal_orange")?;
                Ok(json!({"ok": true}))
            }
            "filter.plugin.duotone" => {
                self.apply_plugin_id("duotone_split")?;
                Ok(json!({"ok": true}))
            }
            "filter.plugin.edgeSketch" => {
                self.apply_plugin_id("edge_sketch")?;
                Ok(json!({"ok": true}))
            }
            "image.variables.define" => {
                let vn = params.get("name").and_then(|v| v.as_str()).unwrap_or("var1").to_string();
                let is_vis = params.get("visibility").and_then(|v| v.as_bool()).unwrap_or(false);
                if let Some(l) = self.doc.layers.get(idx) {
                    self.variables.push(TemplateVar { layer_id: l.id, var_name: vn, is_visibility: is_vis });
                }
                Ok(json!({"ok": true, "count": self.variables.len()}))
            }
            "image.variables.addDataSet" => {
                let name =
                    params.get("name").and_then(|v| v.as_str()).map(String::from).unwrap_or_else(|| format!("Set {}", self.data_sets.len() + 1));
                let mut values = std::collections::BTreeMap::new();
                for v in &self.variables {
                    values.insert(v.var_name.clone(), format!("{name}"));
                }
                self.data_sets.push(DataSet { name, values });
                Ok(json!({"ok": true, "count": self.data_sets.len()}))
            }
            "image.variables.applyDataSet" => {
                let di = params.get("index").and_then(|v| v.as_u64()).unwrap_or(self.active_data_set as u64) as usize;
                self.apply_data_set_idx(di);
                Ok(json!({"ok": true}))
            }
            "file.print" => {
                let out_path = self.configured_path(params, &self.print_settings.out_path).display().to_string();
                let bytes = self.export_pdf_print(&out_path)?;
                Ok(json!({"ok": true, "path": out_path, "bytes": bytes}))
            }
            "file.openRaw" => {
                let p = params.get("path").and_then(|v| v.as_str()).ok_or("missing path")?;
                let ev = params.get("ev").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                let warmth = params.get("warmth").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                let raw = self.io.read(p)?;
                let surf = decode_raw_bytes(&raw, ev, warmth)?;
                let mut d = Document::new(surf.w, surf.h, Rgba8::black());
                d.layers[0].pixels = surf;
                d.layers[0].has_pixels = true;
                self.doc = d;
                self.dirty = true;
                Ok(json!({"ok": true, "w": self.doc.w, "h": self.doc.h}))
            }
            "filter.liquify" => Ok(json!({"ui_action": "liquify"})),
            "layer.layerStyle.dialog" => Ok(json!({"ui_action": "layerStyle"})),
            "edit.colorPicker" => Ok(json!({"ui_action": "colorPicker"})),
            "view.toggleGuides" => Ok(json!({"ui_action": "toggleGuides"})),
            "view.toggleSnap" => Ok(json!({"ui_action": "toggleSnap"})),
            "view.toggleCompare" => Ok(json!({"ui_action": "toggleCompare"})),
            "view.toggleNavigator" => Ok(json!({"ui_action": "toggleNavigator"})),
            "help.shortcuts" => Ok(json!({"ui_action": "shortcuts"})),
            "select.colorRange" => {
                let fuzz = params.get("fuzziness").and_then(|v| v.as_u64()).unwrap_or(45) as u8;
                let inv = params.get("invert").and_then(|v| v.as_bool()).unwrap_or(false);
                if params.get("fuzziness").is_some() || params.get("r").is_some() {
                    let r = params.get("r").and_then(|v| v.as_u64()).unwrap_or(self.foreground.r as u64) as u8;
                    let g = params.get("g").and_then(|v| v.as_u64()).unwrap_or(self.foreground.g as u64) as u8;
                    let b = params.get("b").and_then(|v| v.as_u64()).unwrap_or(self.foreground.b as u64) as u8;
                    self.push_history("Color Range");
                    let flat = self.composite_rgba();
                    self.doc.selection = crate::studio_fx::color_range_mask(&flat, Rgba8::new(r, g, b, 255), fuzz, inv);
                    self.doc.has_selection = true;
                    Ok(json!({"ok": true, "fuzziness": fuzz, "invert": inv}))
                } else {
                    Ok(json!({"ui_action": "colorRange"}))
                }
            }
            "view.addGuideH" => {
                let pos = params.get("pos").and_then(|v| v.as_i64()).unwrap_or((self.doc.h / 2) as i64) as i32;
                self.doc.guides.push(crate::rt_core::doc::Guide { horizontal: true, pos_px: pos });
                Ok(json!({"ok": true, "guides": self.doc.guides.len()}))
            }
            "view.addGuideV" => {
                let pos = params.get("pos").and_then(|v| v.as_i64()).unwrap_or((self.doc.w / 2) as i64) as i32;
                self.doc.guides.push(crate::rt_core::doc::Guide { horizontal: false, pos_px: pos });
                Ok(json!({"ok": true, "guides": self.doc.guides.len()}))
            }
            "view.clearGuides" => {
                self.doc.guides.clear();
                Ok(json!({"ok": true, "guides": 0}))
            }
            "image.variables.exportAll" => {
                let out_dir = get_str("dir").map(PathBuf::from).unwrap_or_else(|| self.io.default_output("rattlecraft_datasets"));
                let files = self.export_all_data_sets(&out_dir)?;
                Ok(json!({"ok": true, "count": files.len(), "files": files}))
            }
            "edit.contentAwareFill" => {
                if params.get("apply").and_then(|v| v.as_bool()).unwrap_or(false) || params.get("mode").is_some() {
                    let mode_s = get_str("mode").unwrap_or_else(|| "diffusion".into());
                    let mode = match mode_s.as_str() {
                        "exemplar" => crate::studio_pro2::ContentAwareMode::PatchExemplar,
                        "colorAdapt" => crate::studio_pro2::ContentAwareMode::ColorAdapt,
                        _ => crate::studio_pro2::ContentAwareMode::DiffusionBlend,
                    };
                    let p = crate::studio_pro2::ContentAwareParams {
                        mode,
                        sample_margin_px: get_u32("margin", 20),
                        color_adapt_pct: get_u32("colorAdapt", 65).min(100) as u8,
                        grain_pct: get_u32("grain", 25).min(100) as u8,
                        new_layer: get_bool("newLayer", false),
                    };
                    self.apply_content_aware_fill(p);
                    Ok(json!({"ok": true, "mode": mode.label()}))
                } else {
                    Ok(json!({"ui_action": "contentAwareFill"}))
                }
            }
            "edit.perspectiveWarp" => {
                if params.get("corners").is_some() {
                    let mut quad = crate::studio_pro2::PerspectiveQuad::default();
                    if let Some(arr) = params.get("corners").and_then(|v| v.as_array()) {
                        for (i, item) in arr.iter().take(4).enumerate() {
                            if let Some(xy) = item.as_array() {
                                if xy.len() >= 2 {
                                    quad.corners[i] = (xy[0].as_f64().unwrap_or(0.0) as f32, xy[1].as_f64().unwrap_or(0.0) as f32);
                                }
                            }
                        }
                    }
                    self.push_history("Perspective Warp");
                    let src = self.composite_rgba();
                    let warped = crate::studio_pro2::apply_perspective_warp(&src, &quad);
                    self.replace_or_add_raster_pixels("Perspective Warped", warped);
                    Ok(json!({"ok": true}))
                } else {
                    Ok(json!({"ui_action": "perspectiveWarp"}))
                }
            }
            "edit.puppetWarp" => Ok(json!({"ui_action": "puppetWarp"})),
            "filter.cameraRaw" => {
                if params.get("apply").and_then(|v| v.as_bool()).unwrap_or(false)
                    || params.get("preset").is_some()
                    || params.get("exposure").is_some()
                {
                    let mut p = if let Some(preset) = get_str("preset") {
                        crate::studio_pro2::CameraRawParams::preset(&preset)
                    } else {
                        crate::studio_pro2::CameraRawParams::default()
                    };
                    if let Some(v) = params.get("exposure").and_then(|v| v.as_f64()) {
                        p.exposure_ev = v as f32;
                    }
                    if params.get("contrast").is_some() {
                        p.contrast = get_i32("contrast", p.contrast);
                    }
                    if params.get("highlights").is_some() {
                        p.highlights = get_i32("highlights", p.highlights);
                    }
                    if params.get("shadows").is_some() {
                        p.shadows = get_i32("shadows", p.shadows);
                    }
                    if params.get("temperature").is_some() {
                        p.temperature = get_i32("temperature", p.temperature);
                    }
                    if params.get("vibrance").is_some() {
                        p.vibrance = get_i32("vibrance", p.vibrance);
                    }
                    if params.get("saturation").is_some() {
                        p.saturation = get_i32("saturation", p.saturation);
                    }
                    if params.get("clarity").is_some() {
                        p.clarity = get_i32("clarity", p.clarity);
                    }
                    if params.get("dehaze").is_some() {
                        p.dehaze = get_i32("dehaze", p.dehaze);
                    }
                    self.push_history("Camera Raw Filter");
                    let cur = self.active_or_composite_surface();
                    let graded = crate::studio_pro2::apply_camera_raw(&cur, &p);
                    self.replace_or_add_raster_pixels("Camera Raw", graded);
                    Ok(json!({"ok": true}))
                } else {
                    Ok(json!({"ui_action": "cameraRaw"}))
                }
            }
            "image.adjustments.gradientMapDialog" => Ok(json!({"ui_action": "gradientMapDialog"})),
            "image.adjustments.selectiveColorDialog" => Ok(json!({"ui_action": "selectiveColorDialog"})),
            "image.adjustments.shadowsHighlights" => {
                let sh = get_i32("shadows", 35);
                let hi = get_i32("highlights", 25);
                self.push_history("Shadows / Highlights");
                let cur = self.active_or_composite_surface();
                let out = crate::studio_pro2::shadows_highlights(&cur, sh, hi);
                self.replace_or_add_raster_pixels("Shadows/Highlights", out);
                Ok(json!({"ok": true, "shadows": sh, "highlights": hi}))
            }
            "filter.blur.tiltShift" => {
                let focus = get_u32("focus", 55).min(100) as u8;
                let band = get_u32("band", 24).min(80) as u8;
                let radius = get_u32("radius", 6).clamp(1, 20);
                self.push_history("Tilt-Shift Blur");
                let cur = self.active_or_composite_surface();
                let out = crate::studio_pro2::tilt_shift_blur(&cur, focus, band, radius);
                self.replace_or_add_raster_pixels("Tilt-Shift", out);
                Ok(json!({"ok": true, "focus": focus, "radius": radius}))
            }
            "filter.lens.chromaticAberration" => {
                let strength = params.get("strength").and_then(|v| v.as_f64()).unwrap_or(5.0) as f32;
                self.push_history("Chromatic Aberration");
                let cur = self.active_or_composite_surface();
                let out = crate::studio_pro2::chromatic_aberration(&cur, strength);
                self.replace_or_add_raster_pixels("Chromatic Aberration", out);
                Ok(json!({"ok": true, "strength": strength}))
            }
            "filter.stylize.halftone" => {
                let cell = get_u32("cell", 8).clamp(4, 32);
                self.push_history("Halftone Screen");
                let cur = self.active_or_composite_surface();
                let out = crate::studio_pro2::halftone_screen(&cur, cell);
                self.replace_or_add_raster_pixels("Halftone", out);
                Ok(json!({"ok": true, "cell": cell}))
            }
            "actions.play" => {
                let i = params.get("index").and_then(|v| v.as_u64()).map(|v| v as usize).unwrap_or(self.active_action_idx);
                let ran = self.play_action_set(i)?;
                Ok(json!({"ok": true, "stepsRan": ran}))
            }
            "actions.new" => {
                let name = get_str("name").unwrap_or_else(|| format!("Action {}", self.action_sets.len() + 1));
                self.new_action_set(name.clone());
                Ok(json!({"ok": true, "name": name, "count": self.action_sets.len()}))
            }
            "actions.delete" => {
                let i = params.get("index").and_then(|v| v.as_u64()).map(|v| v as usize).unwrap_or(self.active_action_idx);
                self.delete_action_set(i);
                Ok(json!({"ok": true, "count": self.action_sets.len()}))
            }
            "actions.duplicate" => {
                self.duplicate_active_action();
                Ok(json!({"ok": true, "count": self.action_sets.len()}))
            }
            "actions.addStep" => {
                let cmd_id = get_str("command").unwrap_or_else(|| "image.autoTone".into());
                let step_params = params.get("params").cloned().unwrap_or_else(|| json!({}));
                self.add_step_to_active_action(cmd_id.clone(), step_params);
                Ok(json!({"ok": true, "command": cmd_id}))
            }
            "actions.exportJson" => {
                let path = self.output_path(params, "rattlecraft_actions.json").display().to_string();
                let bytes = self.export_actions_json(&path)?;
                Ok(json!({"ok": true, "path": path, "bytes": bytes}))
            }
            "actions.importJson" => {
                let path = self.output_path(params, "rattlecraft_actions.json").display().to_string();
                let count = self.import_actions_json(&path)?;
                Ok(json!({"ok": true, "path": path, "actions": count}))
            }
            // Phase 1: Selection, Select & Mask, Alpha Channels, Vector Masks
            "select.selectAndMask" => Ok(json!({"ui_action": "selectAndMask"})),
            "select.grow" => {
                let tol = get_u32("tolerance", 32).min(255) as u8;
                self.push_history("Grow Selection");
                let flat = self.composite_rgba();
                self.doc.selection = crate::studio_pro3::selection_grow(&flat, &self.doc.selection, tol);
                self.doc.has_selection = true;
                Ok(json!({"ok": true}))
            }
            "select.similar" => {
                let tol = get_u32("tolerance", 32).min(255) as u8;
                self.push_history("Similar Selection");
                let flat = self.composite_rgba();
                self.doc.selection = crate::studio_pro3::selection_similar(&flat, &self.doc.selection, tol);
                self.doc.has_selection = true;
                Ok(json!({"ok": true}))
            }
            "select.modify.smooth" => {
                let rad = get_u32("radius", 3).clamp(1, 16);
                self.push_history("Smooth Selection");
                self.doc.selection = crate::studio_pro3::selection_smooth(&self.doc.selection, rad);
                Ok(json!({"ok": true}))
            }
            "select.modify.border" => {
                let w = get_u32("width", 6).clamp(1, 24);
                self.push_history("Border Selection");
                self.doc.selection = crate::studio_pro3::selection_border(&self.doc.selection, w);
                Ok(json!({"ok": true}))
            }
            "select.saveToAlpha" => {
                let nm = get_str("name").unwrap_or_else(|| format!("Alpha {}", self.alpha_channels.len() + 1));
                let m = if self.doc.has_selection { self.doc.selection.clone_mask() } else { Mask8::new(self.doc.w, self.doc.h, 255) };
                self.alpha_channels.push(crate::studio_pro3::AlphaChannel {
                    name: nm.clone(),
                    mask: m,
                    visible: false,
                    tint: Rgba8::new(235, 45, 75, 160),
                });
                Ok(json!({"ok": true, "name": nm, "count": self.alpha_channels.len()}))
            }
            "select.loadFromAlpha" => {
                let i = params.get("index").and_then(|v| v.as_u64()).map(|v| v as usize).unwrap_or(0);
                if let Some(ch) = self.alpha_channels.get(i) {
                    self.doc.selection = ch.mask.clone_mask();
                    self.doc.has_selection = true;
                    Ok(json!({"ok": true, "name": ch.name}))
                } else {
                    Err("No alpha channel at index".into())
                }
            }
            "layer.vectorMask.fromPath" => {
                if let Some(vp) = self.paths.get(self.active_path_idx) {
                    let lid = self.doc.layers.get(idx).map(|l| l.id).ok_or("No active layer")?;
                    let vm = crate::studio_pro3::rasterize_vector_path_mask(self.doc.w, self.doc.h, vp);
                    self.vector_masks.insert(lid, vm);
                    self.dirty = true;
                    Ok(json!({"ok": true, "layerId": lid}))
                } else {
                    Err("No active vector path".into())
                }
            }
            "layer.vectorMask.delete" => {
                if let Some(lid) = self.doc.layers.get(idx).map(|l| l.id) {
                    self.vector_masks.remove(&lid);
                    self.dirty = true;
                }
                Ok(json!({"ok": true}))
            }
            "layer.layerMask.invert" => {
                self.push_history("Invert Mask");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_mask {
                        l.mask.invert();
                        self.dirty = true;
                    }
                }
                Ok(json!({"ok": true}))
            }
            "layer.layerMask.hideSelection" => {
                self.push_history("Mask Hide Selection");
                let has_sel = self.doc.has_selection;
                let sel = self.doc.selection.clone_mask();
                let (dw, dh) = (self.doc.w, self.doc.h);
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if !l.has_mask {
                        l.mask = Mask8::new(dw, dh, 255);
                        l.has_mask = true;
                    }
                    if has_sel {
                        for y in 0..dh.min(sel.h).min(l.mask.h) {
                            for x in 0..dw.min(sel.w).min(l.mask.w) {
                                let v = l.mask.get(x, y).saturating_sub(sel.get(x, y));
                                l.mask.set(x, y, v);
                            }
                        }
                    }
                    self.dirty = true;
                }
                Ok(json!({"ok": true}))
            }
            // Phase 2: Extended Layer Style / Blend-If, Text Warp / Path, Boolean Paths, SVG
            "layer.layerStyle.extended" => Ok(json!({"ui_action": "blendIf"})),
            "layer.layerStyle.copy" => {
                if let Some(l) = self.doc.layers.get(idx) {
                    let es = self.ext_styles.get(&l.id).copied().unwrap_or_default();
                    self.copied_style = Some((l.effects, es));
                }
                Ok(json!({"ok": true}))
            }
            "layer.layerStyle.paste" => {
                if let Some((fx, es)) = self.copied_style {
                    self.push_history("Paste Layer Style");
                    if let Some(l) = self.doc.layers.get_mut(idx) {
                        l.effects = fx;
                        let lid = l.id;
                        self.ext_styles.insert(lid, es);
                        self.dirty = true;
                    }
                }
                Ok(json!({"ok": true}))
            }
            "type.warp" => {
                let kind_s = get_str("kind").unwrap_or_else(|| "arc".into());
                let bend = get_i32("bend", 45);
                let kind = match kind_s.as_str() {
                    "wave" => crate::studio_pro3::TextWarp::Wave,
                    "flag" => crate::studio_pro3::TextWarp::Flag,
                    "bulge" => crate::studio_pro3::TextWarp::Bulge,
                    _ => crate::studio_pro3::TextWarp::Arc,
                };
                self.push_history("Warp Type");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        l.pixels = crate::studio_pro3::apply_text_warp(&l.pixels, kind, bend);
                        self.dirty = true;
                    }
                }
                Ok(json!({"ok": true, "kind": kind.label()}))
            }
            "type.onPath" => {
                let txt = get_str("text").unwrap_or_else(|| "RATTLE CRAFT".into());
                let size = params.get("size").and_then(|v| v.as_f64()).unwrap_or(28.0) as f32;
                let path = self.paths.get(self.active_path_idx).cloned().ok_or("No active vector path")?;
                self.push_history("Type on Path");
                let mut surf = Surface::blank(self.doc.w, self.doc.h);
                crate::studio_pro3::render_text_on_path(&mut surf, &txt, &path, self.foreground, size);
                let nid = self.doc.next_layer_id;
                let mut l = Layer::new_raster(nid, b"Text on Path", 1, 1, Rgba8::transparent());
                l.pixels = surf;
                l.has_pixels = true;
                self.doc.add_layer(l);
                Ok(json!({"ok": true}))
            }
            "paths.boolean" => {
                if self.paths.len() < 2 {
                    return Err("Need at least 2 paths for boolean op".into());
                }
                let op_s = get_str("op").unwrap_or_else(|| "unite".into());
                let op = match op_s.as_str() {
                    "subtract" => crate::studio_pro3::PathBoolOp::Subtract,
                    "intersect" => crate::studio_pro3::PathBoolOp::Intersect,
                    "exclude" => crate::studio_pro3::PathBoolOp::Exclude,
                    _ => crate::studio_pro3::PathBoolOp::Unite,
                };
                self.push_history("Boolean Path");
                self.doc.selection = crate::studio_pro3::combine_paths_mask(self.doc.w, self.doc.h, &self.paths[0], &self.paths[1], op);
                self.doc.has_selection = true;
                Ok(json!({"ok": true, "op": op.label()}))
            }
            "file.export.exportSvg" => {
                let p = self.output_path(params, "rattlecraft_paths.svg");
                let svg = crate::studio_pro3::export_svg_paths(self.doc.w, self.doc.h, &self.paths);
                let p = self.io.write(&p, svg.as_bytes())?;
                Ok(json!({"ok": true, "path": p.display().to_string(), "bytes": svg.len()}))
            }
            // Phase 3: Warp Cage, Blur/Lens Gallery, Filters, Color Lab, HDR/Focus/Pano
            "edit.warpCage" => Ok(json!({"ui_action": "warpCage"})),
            "filter.blurGallery" => Ok(json!({"ui_action": "blurGallery"})),
            "filter.distort.polar" => {
                self.push_history("Polar Coordinates");
                let cur = self.active_or_composite_surface();
                let out = crate::studio_pro3::polar_coordinates(&cur);
                self.replace_or_add_raster_pixels("Polar", out);
                Ok(json!({"ok": true}))
            }
            "filter.distort.wave" => {
                self.push_history("Wave Distort");
                let cur = self.active_or_composite_surface();
                let out = crate::studio_pro3::wave_distort(&cur, 12.0, 64.0);
                self.replace_or_add_raster_pixels("Wave", out);
                Ok(json!({"ok": true}))
            }
            "filter.stylize.oilPaint" => {
                let rad = get_u32("radius", 2).clamp(1, 4);
                self.push_history("Oil Paint");
                let cur = self.active_or_composite_surface();
                let out = crate::studio_pro3::oil_paint_kuwahara(&cur, rad);
                self.replace_or_add_raster_pixels("Oil Paint", out);
                Ok(json!({"ok": true}))
            }
            "filter.pixelate.crystallize" => {
                let cell = get_u32("cell", 14).clamp(6, 48);
                self.push_history("Crystallize");
                let cur = self.active_or_composite_surface();
                let out = crate::studio_pro3::crystallize_voronoi(&cur, cell);
                self.replace_or_add_raster_pixels("Crystallize", out);
                Ok(json!({"ok": true}))
            }
            "image.colorLab" => Ok(json!({"ui_action": "colorLab"})),
            "image.hdrMerge" => {
                let rasters: Vec<Surface> = self
                    .doc
                    .layers
                    .iter()
                    .filter(|l| l.flags.visible && l.has_pixels && l.kind == LayerKind::Raster)
                    .map(|l| l.pixels.clone_surface())
                    .collect();
                let refs: Vec<&Surface> = rasters.iter().collect();
                let merged = crate::studio_pro3::hdr_exposure_merge(&refs, self.doc.w, self.doc.h);
                self.push_history("HDR Exposure Merge");
                self.replace_or_add_raster_pixels("HDR Merged", merged);
                Ok(json!({"ok": true, "layers": rasters.len()}))
            }
            "image.focusStack" => {
                let rasters: Vec<Surface> = self
                    .doc
                    .layers
                    .iter()
                    .filter(|l| l.flags.visible && l.has_pixels && l.kind == LayerKind::Raster)
                    .map(|l| l.pixels.clone_surface())
                    .collect();
                let refs: Vec<&Surface> = rasters.iter().collect();
                let stacked = crate::studio_pro3::focus_stack_merge(&refs, self.doc.w, self.doc.h);
                self.push_history("Focus Stack");
                self.replace_or_add_raster_pixels("Focus Stacked", stacked);
                Ok(json!({"ok": true, "layers": rasters.len()}))
            }
            "image.panoramaStitch" => {
                let rasters: Vec<Surface> = self
                    .doc
                    .layers
                    .iter()
                    .filter(|l| l.flags.visible && l.has_pixels && l.kind == LayerKind::Raster)
                    .map(|l| l.pixels.clone_surface())
                    .collect();
                let refs: Vec<&Surface> = rasters.iter().take(4).collect();
                let pano = crate::studio_pro3::panorama_stitch_horizontal(&refs, 25);
                self.push_history("Panorama Stitch");
                let mut d = Document::new(pano.w, pano.h, Rgba8::transparent());
                d.layers[0].pixels = pano;
                d.layers[0].has_pixels = true;
                d.layers[0].name = b"Panorama".to_vec();
                self.doc = d;
                self.dirty = true;
                Ok(json!({"ok": true, "w": self.doc.w, "h": self.doc.h}))
            }
            // Phase 4: OpenRaster .ora, Web Slices, Symmetry, Autosave
            "file.export.exportOra" => {
                let p = self.output_path(params, "rattlecraft_export.ora");
                let bytes = crate::studio_pro3::export_ora_bytes(&self.doc);
                let p = self.io.write(&p, &bytes)?;
                Ok(json!({"ok": true, "path": p.display().to_string(), "bytes": bytes.len()}))
            }
            "file.export.webSlices" => {
                if let Some(dir) = get_str("dir") {
                    let flat = self.composite_rgba();
                    let files = crate::studio_pro3::export_web_slices(&flat, &self.web_slices, &dir, &self.io)?;
                    Ok(json!({"ok": true, "count": files.len(), "files": files}))
                } else {
                    Ok(json!({"ui_action": "webSlices"}))
                }
            }
            "view.cycleSymmetry" => {
                self.symmetry_mode = self.symmetry_mode.next();
                Ok(json!({"ok": true, "mode": self.symmetry_mode.label()}))
            }
            // Studio v4: Restore Autosave, Timeline/GIF, 3D Studio, Local AI Studio, Shader VM, Print Queue, Pressure, Quick Select
            "window.timeline" => Ok(json!({"ui_action": "timeline"})),
            "file.export.exportGif" => {
                let p = self.configured_path(params, &self.timeline.out_path);
                let max_w = get_i32("max_w", 640).clamp(64, 1920) as u32;
                let bytes = crate::studio_pro4::export_animated_gif(&self.doc, &self.timeline, max_w)?;
                let p = self.io.write(&p, &bytes)?.display().to_string();
                self.timeline.out_path = p.clone();
                Ok(json!({"ok": true, "path": p, "bytes": bytes.len(), "frames": self.timeline.frames.len()}))
            }
            "timeline.addFrame" => {
                self.timeline.add_frame(&self.doc);
                Ok(json!({"ok": true, "frames": self.timeline.frames.len(), "active": self.timeline.active_frame}))
            }
            "timeline.dupFrame" => {
                self.timeline.dup_frame();
                Ok(json!({"ok": true, "frames": self.timeline.frames.len(), "active": self.timeline.active_frame}))
            }
            "window.studio3d" => Ok(json!({"ui_action": "studio3d"})),
            "image.ai.studio" => Ok(json!({"ui_action": "aiStudio"})),
            "image.ai.generativeExpand" => {
                let pad_pct = get_i32("pad_pct", 20).clamp(5, 50) as u8;
                let flat = self.composite_rgba();
                let expanded = crate::studio_pro4::ai_generative_expand(&flat, pad_pct);
                self.push_history("AI Generative Expand");
                let mut d = Document::new(expanded.w, expanded.h, Rgba8::transparent());
                d.layers[0].pixels = expanded;
                d.layers[0].has_pixels = true;
                d.layers[0].name = b"Expanded Canvas".to_vec();
                self.doc = d;
                self.dirty = true;
                Ok(json!({"ok": true, "w": self.doc.w, "h": self.doc.h}))
            }
            "image.ai.autoSubject" => {
                let flat = self.composite_rgba();
                let mask = crate::studio_pro4::ai_auto_subject_mask(&flat);
                self.push_history("AI Select Subject");
                self.doc.selection = mask;
                self.doc.has_selection = true;
                self.dirty = true;
                Ok(json!({"ok": true, "has_selection": true}))
            }
            "image.ai.superRes2x" => {
                let flat = self.composite_rgba();
                let up = crate::studio_pro4::ai_super_res_2x(&flat);
                self.push_history("AI 2x Super-Res");
                let mut d = Document::new(up.w, up.h, Rgba8::transparent());
                d.layers[0].pixels = up;
                d.layers[0].has_pixels = true;
                d.layers[0].name = b"Super-Res 2x".to_vec();
                self.doc = d;
                self.dirty = true;
                Ok(json!({"ok": true, "w": self.doc.w, "h": self.doc.h}))
            }
            "image.ai.denoise" => {
                let strength = get_i32("strength", 36).clamp(5, 100) as u8;
                let src = self.active_or_composite_surface();
                let clean = crate::studio_pro4::ai_denoise_bilateral(&src, strength);
                self.push_history("AI Bilateral Denoise");
                self.replace_or_add_raster_pixels("Denoised", clean);
                Ok(json!({"ok": true, "strength": strength}))
            }
            "filter.shaderPluginLab" => Ok(json!({"ui_action": "shaderLab"})),
            "filter.shaderPluginRun" => {
                let code = get_str("code").unwrap_or_else(|| self.shader_code.clone());
                let src = self.active_or_composite_surface();
                let out = crate::studio_pro4::run_shader_vm(&src, &code)?;
                self.shader_code = code;
                self.push_history("Shader Plugin VM");
                self.replace_or_add_raster_pixels("Shader Output", out);
                Ok(json!({"ok": true}))
            }
            "file.printQueue" => Ok(json!({"ui_action": "printQueue"})),
            "file.submitPrintJob" => {
                if let Some(c) = params.get("copies").and_then(|v| v.as_i64()) {
                    self.print_queue.copies = c.clamp(1, 99) as u8;
                }
                let flat = self.composite_rgba();
                let job = self.print_queue.submit_pdf_job(&flat, &self.title, &self.print_settings, &self.io)?;
                Ok(json!({"ok": true, "id": job.id, "path": job.spool_path, "bytes": job.bytes, "copies": job.copies}))
            }
            "view.cyclePressureCurve" => {
                self.pressure_curve = self.pressure_curve.next();
                Ok(json!({"ok": true, "mode": self.pressure_curve.label()}))
            }
            "select.quickSelect" => Ok(json!({"ui_action": "quickSelect"})),
            _ => Err(format!("Unknown command id: {id}")),
        }
    }

    /// The color mode and the bit depth for the status line, for example `CMYK/16`.
    pub fn mode_badge(&self) -> String {
        crate::studio5::deep::badge(self)
    }

    pub fn export_pdf_print(&self, out_path: &str) -> Result<usize, String> {
        use crate::studio5::print::{commands, output, pdf::DateTime};
        let (request, _) = commands::request(self, "file.print", &json!({}))?;
        let pdf = output::pdf(self, &request, Some(DateTime::now()))?;
        self.io.write(out_path, &pdf.bytes)?;
        Ok(pdf.bytes.len())
    }

    pub fn blend_mode_label(mode: BlendMode) -> &'static str {
        match mode {
            BlendMode::PassThrough => "Pass Through",
            BlendMode::Normal => "Normal",
            BlendMode::Dissolve => "Dissolve",
            BlendMode::Darken => "Darken",
            BlendMode::Multiply => "Multiply",
            BlendMode::ColorBurn => "Color Burn",
            BlendMode::LinearBurn => "Linear Burn",
            BlendMode::DarkerColor => "Darker Color",
            BlendMode::Lighten => "Lighten",
            BlendMode::Screen => "Screen",
            BlendMode::ColorDodge => "Color Dodge",
            BlendMode::LinearDodge => "Linear Dodge (Add)",
            BlendMode::LighterColor => "Lighter Color",
            BlendMode::Overlay => "Overlay",
            BlendMode::SoftLight => "Soft Light",
            BlendMode::HardLight => "Hard Light",
            BlendMode::VividLight => "Vivid Light",
            BlendMode::LinearLight => "Linear Light",
            BlendMode::PinLight => "Pin Light",
            BlendMode::HardMix => "Hard Mix",
            BlendMode::Difference => "Difference",
            BlendMode::Exclusion => "Exclusion",
            BlendMode::Subtract => "Subtract",
            BlendMode::Divide => "Divide",
            BlendMode::Hue => "Hue",
            BlendMode::Saturation => "Saturation",
            BlendMode::Color => "Color",
            BlendMode::Luminosity => "Luminosity",
            BlendMode::Reflect => "Reflect",
            BlendMode::Glow => "Glow",
            BlendMode::Negation => "Negation",
            BlendMode::Xor => "Xor",
            BlendMode::PaintNetColorBurn => "Color Burn (PDN)",
            BlendMode::PaintNetColorDodge => "Color Dodge (PDN)",
        }
    }
}
