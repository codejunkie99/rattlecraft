//! Studio Session, Command Registry (75+ PhotoCraft-compatible CommandIds),
//! rich procedural demo compositions, Actions recorder, clipboard, and Type Layer metadata.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::codecs_io::{ExportFormat, encode_surface_format, open_document_bytes};
use crate::io_policy::IoPolicy;
use crate::studio5::{SaveRequest, Studio5State};
use crate::rt_core::algo::{
    Histogram, add_noise, apply_adjustment_surface, compute_histogram, emboss_filter,
    find_edges_filter, gaussian_blur, high_pass, pixelate_mosaic, render_clouds, select_ellipse,
    select_magic_wand, select_rect, twirl_filter, unsharp_mask, vignette_filter,
};
use crate::color_modes::{
    DataSet, SmartFilterEntry, SmartObjectData, TemplateVar, bit_depth_label, color_mode_label,
    convert_surface_mode, surface_to_hdr,
};
use crate::formats_pro::{
    BrushPreset, GradientPreset, PatternPreset, PluginDef, PrintSettings,
    default_brushes, default_gradients, default_patterns, default_plugins, default_swatches,
    encode_abr, encode_aco, encode_grd_preset, encode_pat_preset, export_print_pdf,
    fill_pattern_surface, render_gradient_preset, run_plugin, decode_raw_bytes,
};
use crate::pro_tools::{
    BezierNode, BrushDynamics, TransformParams, VectorPath, apply_curves_luts,
    apply_dynamic_brush_segment, apply_free_transform, art_history_stroke, build_curves_lut,
    color_replacement_stroke, healing_brush_stroke, magnetic_lasso_snap, mixer_brush_stroke,
    patch_selection, red_eye_remove, spot_healing_stroke,
};
use crate::rt_core::color::{BitDepth, BlendMode, ColorMode, Rgba8, lerp_u8};
use crate::rt_core::compose::composite_document;
use crate::rt_core::doc::{
    AdjustmentParams, Document, FillSpec, Layer, LayerKind, ShapeKind, ShapeStyle,
};
use crate::rt_core::geom::{Anchor, Rect};
use crate::rt_core::paint::{BrushMode, BrushParams, GradientKind, paint_bucket, render_gradient, stroke_segment};
use crate::rt_core::raster::{Mask8, Surface};
use crate::text_engine::{TextAlign, TypeFont, TypeLayerSpec, rasterize_type_layer};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommandSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub menu: &'static str,
    pub shortcut: Option<&'static str>,
    pub description: &'static str,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordedAction {
    pub id: String,
    pub params: Value,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NamedAction {
    pub name: String,
    pub steps: Vec<RecordedAction>,
}

pub fn default_action_sets() -> Vec<NamedAction> {
    vec![
        NamedAction {
            name: "Warm Sunset Grade".into(),
            steps: vec![
                RecordedAction { id: "image.autoTone".into(), params: json!({}), enabled: true },
                RecordedAction { id: "image.adjustments.vibrance".into(), params: json!({"vibrance": 28, "saturation": 10, "direct": true}), enabled: true },
                RecordedAction { id: "filter.lens.vignette".into(), params: json!({"strength": 38}), enabled: true },
            ],
        },
        NamedAction {
            name: "Crisp Web Prep".into(),
            steps: vec![
                RecordedAction { id: "image.adjustments.autoContrast".into(), params: json!({}), enabled: true },
                RecordedAction { id: "filter.sharpen.sharpen".into(), params: json!({}), enabled: true },
            ],
        },
        NamedAction {
            name: "B&W Editorial".into(),
            steps: vec![
                RecordedAction { id: "image.adjustments.blackAndWhite".into(), params: json!({"direct": true}), enabled: true },
                RecordedAction { id: "image.adjustments.autoContrast".into(), params: json!({}), enabled: true },
                RecordedAction { id: "filter.plugin.filmGrain".into(), params: json!({}), enabled: true },
            ],
        },
        NamedAction {
            name: "Orton Dream".into(),
            steps: vec![
                RecordedAction { id: "filter.plugin.ortonGlow".into(), params: json!({}), enabled: true },
                RecordedAction { id: "filter.lens.vignette".into(), params: json!({"strength": 28}), enabled: true },
            ],
        },
    ]
}

pub const COMMAND_CATALOG: &[CommandSpec] = &[
    // File
    CommandSpec { id: "file.new", label: "New Document…", menu: "File", shortcut: Some("Cmd+N"), description: "Create a new layered canvas" },
    CommandSpec { id: "file.open", label: "Open…", menu: "File", shortcut: Some("Cmd+O"), description: "Open .rcraft, .psd, PNG, JPG, WebP, BMP, TGA, TIFF, QOI" },
    CommandSpec { id: "file.save", label: "Save", menu: "File", shortcut: Some("Cmd+S"), description: "Save document to disk" },
    CommandSpec { id: "file.export.quickExportAsPng", label: "Quick Export as PNG", menu: "File", shortcut: None, description: "Export flattened PNG instantly" },
    CommandSpec { id: "file.export.exportAs", label: "Export As…", menu: "File", shortcut: Some("Cmd+Alt+Shift+W"), description: "Export with format, quality, and scale" },
    CommandSpec { id: "file.export.exportPsd", label: "Export as PSD (.psd)", menu: "File", shortcut: None, description: "Save layered Adobe Photoshop PSD" },
    // Edit
    CommandSpec { id: "edit.undo", label: "Undo", menu: "Edit", shortcut: Some("Cmd+Z"), description: "Step backward in History" },
    CommandSpec { id: "edit.redo", label: "Redo", menu: "Edit", shortcut: Some("Cmd+Shift+Z"), description: "Step forward in History" },
    CommandSpec { id: "edit.toggleLastState", label: "Toggle Last State", menu: "Edit", shortcut: Some("Cmd+Alt+Z"), description: "Alternate between last two history states" },
    CommandSpec { id: "edit.copy", label: "Copy", menu: "Edit", shortcut: Some("Cmd+C"), description: "Copy active layer pixels" },
    CommandSpec { id: "edit.copyMerged", label: "Copy Merged", menu: "Edit", shortcut: Some("Cmd+Shift+C"), description: "Copy composited image" },
    CommandSpec { id: "edit.paste", label: "Paste", menu: "Edit", shortcut: Some("Cmd+V"), description: "Paste clipboard as new layer" },
    CommandSpec { id: "edit.clear", label: "Clear", menu: "Edit", shortcut: Some("Delete"), description: "Clear active layer or selection" },
    CommandSpec { id: "edit.fill", label: "Fill Foreground", menu: "Edit", shortcut: Some("Shift+F5"), description: "Fill layer or selection with foreground color" },
    CommandSpec { id: "edit.search", label: "Command Palette…", menu: "Edit", shortcut: Some("Cmd+K"), description: "Search and run any command" },
    // Image
    CommandSpec { id: "image.imageSize", label: "Image Size…", menu: "Image", shortcut: Some("Cmd+Alt+I"), description: "Resample document dimensions" },
    CommandSpec { id: "image.canvasSize", label: "Canvas Size…", menu: "Image", shortcut: Some("Cmd+Alt+C"), description: "Resize canvas with anchor grid" },
    CommandSpec { id: "image.crop", label: "Crop to Selection", menu: "Image", shortcut: None, description: "Crop document to active selection or rect" },
    CommandSpec { id: "image.trim", label: "Trim Transparent", menu: "Image", shortcut: None, description: "Trim transparent outer margins" },
    CommandSpec { id: "image.imageRotation.90CW", label: "Rotate 90° Clockwise", menu: "Image", shortcut: None, description: "Rotate all layers 90° CW" },
    CommandSpec { id: "image.imageRotation.90CCW", label: "Rotate 90° Counter-CW", menu: "Image", shortcut: None, description: "Rotate all layers 90° CCW" },
    CommandSpec { id: "image.imageRotation.180", label: "Rotate 180°", menu: "Image", shortcut: None, description: "Rotate all layers 180°" },
    CommandSpec { id: "image.imageRotation.flipHorizontal", label: "Flip Canvas Horizontal", menu: "Image", shortcut: None, description: "Mirror horizontally" },
    CommandSpec { id: "image.imageRotation.flipVertical", label: "Flip Canvas Vertical", menu: "Image", shortcut: None, description: "Mirror vertically" },
    // Image Adjustments
    CommandSpec { id: "image.adjustments.brightnessContrast", label: "Brightness/Contrast…", menu: "Image", shortcut: None, description: "Adjust brightness and contrast" },
    CommandSpec { id: "image.adjustments.levels", label: "Levels…", menu: "Image", shortcut: Some("Cmd+L"), description: "Remap shadow, midtone gamma, and highlight levels" },
    CommandSpec { id: "image.adjustments.curves", label: "Curves…", menu: "Image", shortcut: Some("Cmd+M"), description: "Sculpt tonal curve across shadows/mids/highlights" },
    CommandSpec { id: "image.adjustments.exposure", label: "Exposure…", menu: "Image", shortcut: None, description: "Adjust exposure, offset, and gamma" },
    CommandSpec { id: "image.adjustments.vibrance", label: "Vibrance…", menu: "Image", shortcut: None, description: "Smart saturation boost protecting saturated colors" },
    CommandSpec { id: "image.adjustments.hueSaturation", label: "Hue/Saturation…", menu: "Image", shortcut: Some("Cmd+U"), description: "Shift hue, saturation, and lightness" },
    CommandSpec { id: "image.adjustments.colorBalance", label: "Color Balance…", menu: "Image", shortcut: Some("Cmd+B"), description: "Balance shadows, midtones, and highlights" },
    CommandSpec { id: "image.adjustments.blackAndWhite", label: "Black & White", menu: "Image", shortcut: Some("Cmd+Alt+Shift+B"), description: "Weighted monochrome mix" },
    CommandSpec { id: "image.adjustments.photoFilter", label: "Photo Filter", menu: "Image", shortcut: None, description: "Warming/cooling optical tint" },
    CommandSpec { id: "image.adjustments.invert", label: "Invert", menu: "Image", shortcut: Some("Cmd+I"), description: "Invert RGB channels (exact involution)" },
    CommandSpec { id: "image.adjustments.posterize", label: "Posterize…", menu: "Image", shortcut: None, description: "Quantize tonal levels" },
    CommandSpec { id: "image.adjustments.threshold", label: "Threshold…", menu: "Image", shortcut: None, description: "Binary black/white threshold" },
    CommandSpec { id: "image.adjustments.desaturate", label: "Desaturate", menu: "Image", shortcut: Some("Cmd+Shift+U"), description: "Remove saturation from active layer" },
    CommandSpec { id: "image.autoTone", label: "Auto Tone", menu: "Image", shortcut: Some("Cmd+Shift+L"), description: "Stretch histogram min/max across full 0..255" },
    // Layer
    CommandSpec { id: "layer.new.layer", label: "New Layer", menu: "Layer", shortcut: Some("Cmd+Shift+N"), description: "Add empty raster layer" },
    CommandSpec { id: "layer.new.group", label: "New Group", menu: "Layer", shortcut: Some("Cmd+G"), description: "Add layer group folder" },
    CommandSpec { id: "layer.duplicateLayer", label: "Duplicate Layer", menu: "Layer", shortcut: Some("Cmd+J"), description: "Duplicate active layer" },
    CommandSpec { id: "layer.delete.layer", label: "Delete Layer", menu: "Layer", shortcut: None, description: "Delete active layer" },
    CommandSpec { id: "layer.mergeDown", label: "Merge Down", menu: "Layer", shortcut: Some("Cmd+E"), description: "Merge active layer into layer below" },
    CommandSpec { id: "layer.flattenImage", label: "Flatten Image", menu: "Layer", shortcut: None, description: "Flatten all visible layers into Background" },
    CommandSpec { id: "layer.arrange.bringForward", label: "Bring Forward", menu: "Layer", shortcut: Some("Cmd+]"), description: "Move active layer up in stack" },
    CommandSpec { id: "layer.arrange.sendBackward", label: "Send Backward", menu: "Layer", shortcut: Some("Cmd+["), description: "Move active layer down in stack" },
    CommandSpec { id: "layer.layerMask.revealAll", label: "Add Layer Mask (Reveal All)", menu: "Layer", shortcut: None, description: "Attach white or selection-based mask" },
    CommandSpec { id: "layer.layerMask.delete", label: "Delete Layer Mask", menu: "Layer", shortcut: None, description: "Remove layer mask" },
    CommandSpec { id: "layer.setBlendMode", label: "Set Blend Mode", menu: "Layer", shortcut: None, description: "Set active layer blend mode (34 modes)" },
    CommandSpec { id: "layer.setOpacity", label: "Set Opacity", menu: "Layer", shortcut: None, description: "Set active layer opacity (0..255)" },
    CommandSpec { id: "layer.toggleVisible", label: "Toggle Visibility", menu: "Layer", shortcut: None, description: "Show or hide active layer" },
    CommandSpec { id: "layer.newAdjustmentLayer.brightnessContrast", label: "New Brightness/Contrast Layer", menu: "Layer", shortcut: None, description: "Non-destructive Brightness/Contrast" },
    CommandSpec { id: "layer.newAdjustmentLayer.levels", label: "New Levels Layer", menu: "Layer", shortcut: None, description: "Non-destructive Levels" },
    CommandSpec { id: "layer.newAdjustmentLayer.curves", label: "New Curves Layer", menu: "Layer", shortcut: None, description: "Non-destructive Curves" },
    CommandSpec { id: "layer.newAdjustmentLayer.vibrance", label: "New Vibrance Layer", menu: "Layer", shortcut: None, description: "Non-destructive Vibrance" },
    CommandSpec { id: "layer.newAdjustmentLayer.hueSaturation", label: "New Hue/Saturation Layer", menu: "Layer", shortcut: None, description: "Non-destructive Hue/Saturation" },
    CommandSpec { id: "layer.newAdjustmentLayer.colorBalance", label: "New Color Balance Layer", menu: "Layer", shortcut: None, description: "Non-destructive Color Balance" },
    CommandSpec { id: "layer.newAdjustmentLayer.blackAndWhite", label: "New Black & White Layer", menu: "Layer", shortcut: None, description: "Non-destructive monochrome" },
    CommandSpec { id: "layer.newAdjustmentLayer.photoFilter", label: "New Photo Filter Layer", menu: "Layer", shortcut: None, description: "Non-destructive warming/cooling tint" },
    CommandSpec { id: "layer.newAdjustmentLayer.invert", label: "New Invert Layer", menu: "Layer", shortcut: None, description: "Non-destructive Invert" },
    CommandSpec { id: "layer.newAdjustmentLayer.posterize", label: "New Posterize Layer", menu: "Layer", shortcut: None, description: "Non-destructive Posterize" },
    CommandSpec { id: "layer.newAdjustmentLayer.threshold", label: "New Threshold Layer", menu: "Layer", shortcut: None, description: "Non-destructive Threshold" },
    CommandSpec { id: "layer.newAdjustmentLayer.gradientMap", label: "New Gradient Map Layer", menu: "Layer", shortcut: None, description: "Non-destructive duotone gradient map" },
    CommandSpec { id: "layer.newAdjustmentLayer.colorLookup", label: "New Color Lookup Layer", menu: "Layer", shortcut: None, description: "Non-destructive cinematic LUT grade" },
    CommandSpec { id: "layer.newFillLayer.solidColor", label: "New Solid Color Layer", menu: "Layer", shortcut: None, description: "Add solid fill layer" },
    CommandSpec { id: "layer.newFillLayer.gradient", label: "New Gradient Fill Layer", menu: "Layer", shortcut: None, description: "Add gradient fill layer" },
    CommandSpec { id: "layer.layerStyle.dropShadow", label: "Toggle Drop Shadow FX", menu: "Layer", shortcut: None, description: "Enable/configure drop shadow" },
    CommandSpec { id: "layer.layerStyle.outerGlow", label: "Toggle Outer Glow FX", menu: "Layer", shortcut: None, description: "Enable/configure outer glow" },
    CommandSpec { id: "layer.layerStyle.colorOverlay", label: "Toggle Color Overlay FX", menu: "Layer", shortcut: None, description: "Enable/configure color overlay" },
    // Type
    CommandSpec { id: "type.new", label: "New Type Layer", menu: "Type", shortcut: Some("T"), description: "Create live TrueType text layer" },
    CommandSpec { id: "type.rasterize", label: "Rasterize Type Layer", menu: "Type", shortcut: None, description: "Bake live text into raster pixels" },
    // Select
    CommandSpec { id: "select.all", label: "All", menu: "Select", shortcut: Some("Cmd+A"), description: "Select entire canvas" },
    CommandSpec { id: "select.deselect", label: "Deselect", menu: "Select", shortcut: Some("Cmd+D"), description: "Clear selection" },
    CommandSpec { id: "select.inverse", label: "Inverse", menu: "Select", shortcut: Some("Cmd+Shift+I"), description: "Invert selection mask" },
    CommandSpec { id: "select.rect", label: "Rectangular Selection", menu: "Select", shortcut: None, description: "Select rectangle (x,y,w,h)" },
    CommandSpec { id: "select.ellipse", label: "Elliptical Selection", menu: "Select", shortcut: None, description: "Select inscribed ellipse (x,y,w,h)" },
    CommandSpec { id: "select.magicWand", label: "Magic Wand Selection", menu: "Select", shortcut: None, description: "Color flood selection at (x,y,tolerance)" },
    // Filter
    CommandSpec { id: "filter.blur.gaussianBlur", label: "Gaussian Blur…", menu: "Filter", shortcut: None, description: "3-pass separable O(W·H) Gaussian blur" },
    CommandSpec { id: "filter.sharpen.unsharpMask", label: "Unsharp Mask…", menu: "Filter", shortcut: None, description: "Enhance edge contrast" },
    CommandSpec { id: "filter.other.highPass", label: "High Pass…", menu: "Filter", shortcut: None, description: "Extract high-frequency detail" },
    CommandSpec { id: "filter.pixelate.mosaic", label: "Mosaic…", menu: "Filter", shortcut: None, description: "Cell-averaged mosaic pixelation" },
    CommandSpec { id: "filter.stylize.emboss", label: "Emboss", menu: "Filter", shortcut: None, description: "Directional relief emboss" },
    CommandSpec { id: "filter.stylize.findEdges", label: "Find Edges", menu: "Filter", shortcut: None, description: "Sobel gradient edge detection" },
    CommandSpec { id: "filter.noise.addNoise", label: "Add Noise…", menu: "Filter", shortcut: None, description: "Deterministic coordinate-hashed noise" },
    CommandSpec { id: "filter.distort.twirl", label: "Twirl…", menu: "Filter", shortcut: None, description: "Radial swirl distortion" },
    CommandSpec { id: "filter.lens.vignette", label: "Vignette…", menu: "Filter", shortcut: None, description: "Smooth radial edge darkening" },
    CommandSpec { id: "filter.render.clouds", label: "Render Clouds", menu: "Filter", shortcut: None, description: "Multi-octave procedural cloud texture" },
    // View
    CommandSpec { id: "view.zoomIn", label: "Zoom In", menu: "View", shortcut: Some("Cmd+="), description: "Increase canvas zoom" },
    CommandSpec { id: "view.zoomOut", label: "Zoom Out", menu: "View", shortcut: Some("Cmd+-"), description: "Decrease canvas zoom" },
    CommandSpec { id: "view.fitOnScreen", label: "Fit on Screen", menu: "View", shortcut: Some("Cmd+0"), description: "Fit canvas to viewport" },
    CommandSpec { id: "view.actualPixels", label: "100% Actual Pixels", menu: "View", shortcut: Some("Cmd+1"), description: "Reset zoom to 100%" },
    CommandSpec { id: "view.toggleQuickMask", label: "Quick Mask Mode", menu: "View", shortcut: Some("Q"), description: "Toggle translucent Quick Mask selection overlay" },
    // Extended PhotoCraft parity commands
    CommandSpec { id: "file.revert", label: "Revert", menu: "File", shortcut: Some("F12"), description: "Reload document from disk path" },
    CommandSpec { id: "file.scripts.deleteAllEmptyLayers", label: "Delete All Empty Layers", menu: "File", shortcut: None, description: "Remove transparent raster layers with zero opaque pixels" },
    CommandSpec { id: "file.scripts.flattenAllMasks", label: "Flatten All Masks", menu: "File", shortcut: None, description: "Bake layer masks into raster alpha channels" },
    CommandSpec { id: "edit.cut", label: "Cut", menu: "Edit", shortcut: Some("Cmd+X"), description: "Copy active layer pixels and clear selection" },
    CommandSpec { id: "edit.fade", label: "Fade Last Operation (50%)", menu: "Edit", shortcut: Some("Cmd+Shift+F"), description: "Blend current state 50% back toward prior history state" },
    CommandSpec { id: "image.adjustments.autoContrast", label: "Auto Contrast", menu: "Image", shortcut: Some("Cmd+Alt+Shift+L"), description: "Stretch luminance across full 0..255" },
    CommandSpec { id: "image.adjustments.autoColor", label: "Auto Color", menu: "Image", shortcut: Some("Cmd+Shift+B"), description: "Normalize R, G, B channels independently" },
    CommandSpec { id: "image.adjustments.equalize", label: "Equalize", menu: "Image", shortcut: None, description: "Histogram equalize tonal distribution" },
    CommandSpec { id: "layer.rasterizeLayer", label: "Rasterize Layer", menu: "Layer", shortcut: None, description: "Rasterize vector/type/fill layer into RGBA pixels" },
    CommandSpec { id: "layer.arrange.bringToFront", label: "Bring to Front", menu: "Layer", shortcut: Some("Cmd+Shift+]"), description: "Move active layer to top of stack" },
    CommandSpec { id: "layer.arrange.sendToBack", label: "Send to Back", menu: "Layer", shortcut: Some("Cmd+Shift+["), description: "Move active layer above Background" },
    CommandSpec { id: "layer.layerStyle.clearLayerStyle", label: "Clear Layer Style", menu: "Layer", shortcut: None, description: "Disable all layer FX on active layer" },
    CommandSpec { id: "layer.newAdjustmentLayer.exposure", label: "New Exposure Layer", menu: "Layer", shortcut: None, description: "Non-destructive Exposure" },
    CommandSpec { id: "layer.newAdjustmentLayer.channelMixer", label: "New Channel Mixer Layer", menu: "Layer", shortcut: None, description: "Non-destructive Channel Mixer" },
    CommandSpec { id: "layer.newAdjustmentLayer.selectiveColor", label: "New Selective Color Layer", menu: "Layer", shortcut: None, description: "Non-destructive Selective Color" },
    CommandSpec { id: "select.modify.expand", label: "Expand Selection…", menu: "Select", shortcut: None, description: "Grow selection mask by radius px" },
    CommandSpec { id: "select.modify.contract", label: "Contract Selection…", menu: "Select", shortcut: None, description: "Shrink selection mask by radius px" },
    CommandSpec { id: "select.modify.feather", label: "Feather Selection…", menu: "Select", shortcut: Some("Shift+F6"), description: "Soften selection edges by radius px" },
    CommandSpec { id: "filter.blur.motionBlur", label: "Motion Blur…", menu: "Filter", shortcut: None, description: "Directional motion blur" },
    CommandSpec { id: "filter.blur.radialBlur", label: "Radial Blur…", menu: "Filter", shortcut: None, description: "Rotational radial zoom blur" },
    CommandSpec { id: "filter.noise.median", label: "Median (3×3)", menu: "Filter", shortcut: None, description: "Edge-preserving 3×3 median despeckle" },
    CommandSpec { id: "filter.distort.spherize", label: "Spherize…", menu: "Filter", shortcut: None, description: "Spherical bulge distortion" },
    CommandSpec { id: "filter.distort.pinch", label: "Pinch…", menu: "Filter", shortcut: None, description: "Inward pinch distortion" },
    CommandSpec { id: "filter.stylize.solarize", label: "Solarize", menu: "Filter", shortcut: None, description: "Invert highlights above threshold" },
    CommandSpec { id: "filter.sharpen.sharpen", label: "Sharpen", menu: "Filter", shortcut: None, description: "Quick crisp edge sharpen" },
    CommandSpec { id: "filter.blur.blurMore", label: "Blur More", menu: "Filter", shortcut: None, description: "Quick soft blur pass" },
    // Image Mode & Bit Depth
    CommandSpec { id: "image.mode.rgb", label: "Mode: RGB Color", menu: "Image", shortcut: None, description: "Convert document to RGB mode" },
    CommandSpec { id: "image.mode.grayscale", label: "Mode: Grayscale", menu: "Image", shortcut: None, description: "Convert document to Grayscale" },
    CommandSpec { id: "image.mode.cmyk", label: "Mode: CMYK Color", menu: "Image", shortcut: None, description: "Convert document to CMYK gamut" },
    CommandSpec { id: "image.mode.lab", label: "Mode: Lab Color", menu: "Image", shortcut: None, description: "Convert document to CIE D65 Lab" },
    CommandSpec { id: "image.mode.indexed", label: "Mode: Indexed Color (256)", menu: "Image", shortcut: None, description: "Quantize to adaptive 256-color palette" },
    CommandSpec { id: "image.mode.bitmap", label: "Mode: Bitmap (Floyd-Steinberg)", menu: "Image", shortcut: None, description: "Dither to 1-bit monochrome bitmap" },
    CommandSpec { id: "image.mode.8BitsPerChannel", label: "Depth: 8 Bits/Channel", menu: "Image", shortcut: None, description: "Standard 8-bit integer channels" },
    CommandSpec { id: "image.mode.16BitsPerChannel", label: "Depth: 16 Bits/Channel", menu: "Image", shortcut: None, description: "Promote layers to 16-bit precision buffer" },
    CommandSpec { id: "image.mode.32BitsPerChannel", label: "Depth: 32 Bits/Channel (HDR)", menu: "Image", shortcut: None, description: "Promote layers to linear f32 HDR buffer" },
    CommandSpec { id: "image.adjustments.curvesSpline", label: "Curves Spline Editor…", menu: "Image", shortcut: None, description: "Interactive monotone cubic Hermite Curves" },
    // Free Transform & Reorder
    CommandSpec { id: "edit.freeTransform", label: "Free Transform…", menu: "Edit", shortcut: Some("Cmd+T"), description: "Scale, rotate, skew, and translate active layer" },
    CommandSpec { id: "layer.reorder", label: "Reorder Layer", menu: "Layer", shortcut: None, description: "Move layer index in stack" },
    // Smart Objects & Smart Filters
    CommandSpec { id: "layer.smartObjects.convertToSmartObject", label: "Convert to Smart Object", menu: "Layer", shortcut: None, description: "Wrap active layer losslessly with Smart Filters" },
    CommandSpec { id: "layer.smartObjects.rasterize", label: "Rasterize Smart Object", menu: "Layer", shortcut: None, description: "Bake Smart Object filters into pixels" },
    CommandSpec { id: "layer.smartObjects.addFilter", label: "Add Smart Filter", menu: "Layer", shortcut: None, description: "Attach non-destructive Smart Filter" },
    CommandSpec { id: "layer.smartObjects.toggleFilter", label: "Toggle Smart Filter", menu: "Layer", shortcut: None, description: "Enable/disable Smart Filter entry" },
    CommandSpec { id: "layer.smartObjects.removeFilter", label: "Remove Smart Filter", menu: "Layer", shortcut: None, description: "Delete Smart Filter entry" },
    CommandSpec { id: "layer.smartObjects.resetTransform", label: "Reset Smart Transform", menu: "Layer", shortcut: None, description: "Reset non-destructive Smart Object transform" },
    // Paths (editable cubic Bezier)
    CommandSpec { id: "paths.new", label: "New Vector Path", menu: "Select", shortcut: None, description: "Create editable cubic Bezier path" },
    CommandSpec { id: "paths.delete", label: "Delete Active Path", menu: "Select", shortcut: None, description: "Remove active Bezier path" },
    CommandSpec { id: "paths.toggleClosed", label: "Close/Open Active Path", menu: "Select", shortcut: None, description: "Toggle closed contour" },
    CommandSpec { id: "paths.stroke", label: "Stroke Active Path", menu: "Select", shortcut: None, description: "Stroke cubic Bezier path with foreground color" },
    CommandSpec { id: "paths.fill", label: "Fill Active Path", menu: "Select", shortcut: None, description: "Fill cubic Bezier path with foreground color" },
    CommandSpec { id: "paths.makeSelection", label: "Path to Selection", menu: "Select", shortcut: None, description: "Rasterize active Bezier path into selection mask" },
    // Channels
    CommandSpec { id: "channels.toggleVisibility", label: "Toggle Channel Visibility", menu: "View", shortcut: None, description: "Show/hide color channel" },
    CommandSpec { id: "channels.solo", label: "Solo Channel", menu: "View", shortcut: None, description: "Inspect single color channel in grayscale" },
    // Presets (.aco / .grd / .pat / .abr)
    CommandSpec { id: "presets.addSwatch", label: "Add FG to Swatches", menu: "Edit", shortcut: None, description: "Append current foreground color to swatches" },
    CommandSpec { id: "presets.applyGradient", label: "Apply Gradient Preset", menu: "Layer", shortcut: None, description: "Render selected .grd preset onto active layer" },
    CommandSpec { id: "presets.fillPattern", label: "Fill Pattern Preset", menu: "Edit", shortcut: None, description: "Tile selected .pat pattern onto active layer" },
    CommandSpec { id: "presets.exportAco", label: "Export Swatches (.aco)", menu: "File", shortcut: None, description: "Save swatches in Adobe .aco v1+v2 format" },
    CommandSpec { id: "presets.exportAbr", label: "Export Brushes (.abr)", menu: "File", shortcut: None, description: "Save brush library in .abr format" },
    CommandSpec { id: "presets.exportPat", label: "Export Pattern (.pat)", menu: "File", shortcut: None, description: "Save active pattern in 8BPT .pat format" },
    CommandSpec { id: "presets.exportGrd", label: "Export Gradient (.grd)", menu: "File", shortcut: None, description: "Save active gradient in 8BGR .grd format" },
    // Plugins (safe deterministic Plugin ABI)
    CommandSpec { id: "filter.plugin.ortonGlow", label: "Plugin: Orton Glow", menu: "Filter", shortcut: None, description: "Dreamy highlight bloom plugin" },
    CommandSpec { id: "filter.plugin.filmGrain", label: "Plugin: Film Grain 35mm", menu: "Filter", shortcut: None, description: "Classic 35mm monochrome grain plugin" },
    CommandSpec { id: "filter.plugin.tealOrange", label: "Plugin: Teal & Orange Grade", menu: "Filter", shortcut: None, description: "Cinema split-tone plugin" },
    CommandSpec { id: "filter.plugin.duotone", label: "Plugin: Cyan/Amber Duotone", menu: "Filter", shortcut: None, description: "High-contrast duotone plugin" },
    CommandSpec { id: "filter.plugin.edgeSketch", label: "Plugin: Charcoal Sketch", menu: "Filter", shortcut: None, description: "Sobel line-art sketch plugin" },
    // Variables & Data Sets
    CommandSpec { id: "image.variables.define", label: "Bind Variable to Layer", menu: "Image", shortcut: None, description: "Bind active layer text/visibility to variable" },
    CommandSpec { id: "image.variables.addDataSet", label: "Add Data Set", menu: "Image", shortcut: None, description: "Create a new variable Data Set" },
    CommandSpec { id: "image.variables.applyDataSet", label: "Apply Data Set", menu: "Image", shortcut: None, description: "Apply variable values to document layers" },
    // Print PDF & RAW
    CommandSpec { id: "file.print", label: "Print / Export PDF…", menu: "File", shortcut: Some("Cmd+P"), description: "Export print-ready PDF 1.4 with crop marks" },
    CommandSpec { id: "file.openRaw", label: "Open RAW / DNG…", menu: "File", shortcut: None, description: "Load TIFF/DNG or RCRAW RGGB Bayer image" },
    // Flagship Studio v2: Content-Aware Fill, Perspective Warp, Puppet Warp, Camera Raw, Gradient Map, Selective Color, Creative FX, Actions
    CommandSpec { id: "edit.contentAwareFill", label: "Content-Aware Fill…", menu: "Edit", shortcut: Some("Shift+Backspace"), description: "Fill active selection via exemplar + harmonic diffusion" },
    CommandSpec { id: "edit.perspectiveWarp", label: "Perspective Warp / Vanishing Pt…", menu: "Edit", shortcut: None, description: "4-corner DLT homography warp with foreshortening grid" },
    CommandSpec { id: "edit.puppetWarp", label: "Puppet Warp…", menu: "Edit", shortcut: None, description: "Multi-pin smooth RBF mesh deformation" },
    CommandSpec { id: "filter.cameraRaw", label: "Camera Raw Filter…", menu: "Filter", shortcut: Some("Shift+Cmd+A"), description: "12-slider optical/tonal studio grade with presets" },
    CommandSpec { id: "image.adjustments.gradientMapDialog", label: "Gradient Map Editor…", menu: "Image", shortcut: None, description: "Multi-stop luminance-to-color ramp editor" },
    CommandSpec { id: "image.adjustments.selectiveColorDialog", label: "Selective Color (9 Ranges)…", menu: "Image", shortcut: None, description: "Per-range CMYK ink editor across 9 hue/tonal zones" },
    CommandSpec { id: "image.adjustments.shadowsHighlights", label: "Shadows / Highlights", menu: "Image", shortcut: None, description: "Recover shadow detail and tame bright highlights" },
    CommandSpec { id: "filter.blur.tiltShift", label: "Tilt-Shift Blur", menu: "Filter", shortcut: None, description: "Miniature shallow depth-of-field horizontal band blur" },
    CommandSpec { id: "filter.lens.chromaticAberration", label: "Chromatic Aberration", menu: "Filter", shortcut: None, description: "Radial lateral red/blue optical color fringe" },
    CommandSpec { id: "filter.stylize.halftone", label: "Halftone Screen", menu: "Filter", shortcut: None, description: "Classic 45° angled dot-screen halftone pattern" },
    CommandSpec { id: "actions.play", label: "Play Active Action", menu: "Edit", shortcut: None, description: "Run enabled steps of active Named Action" },
    CommandSpec { id: "actions.new", label: "New Action", menu: "Edit", shortcut: None, description: "Create a new named macro Action" },
    CommandSpec { id: "actions.delete", label: "Delete Active Action", menu: "Edit", shortcut: None, description: "Remove currently selected Action" },
    CommandSpec { id: "actions.duplicate", label: "Duplicate Active Action", menu: "Edit", shortcut: None, description: "Clone currently selected Action and its steps" },
    CommandSpec { id: "actions.addStep", label: "Add Step to Action", menu: "Edit", shortcut: None, description: "Append command step to active Action" },
    CommandSpec { id: "actions.exportJson", label: "Export Actions JSON", menu: "File", shortcut: None, description: "Save named Action sets to JSON file" },
    CommandSpec { id: "actions.importJson", label: "Import Actions JSON", menu: "File", shortcut: None, description: "Load named Action sets from JSON file" },
    // Phase 0: sync 13 already-wired commands into catalog
    CommandSpec { id: "filter.liquify", label: "Liquify Studio…", menu: "Filter", shortcut: Some("Shift+Cmd+X"), description: "Interactive warp/bloat/pucker/twirl/reconstruct studio" },
    CommandSpec { id: "select.colorRange", label: "Color Range…", menu: "Select", shortcut: None, description: "Select color range with live fuzziness mask" },
    CommandSpec { id: "layer.layerStyle.dialog", label: "Layer Style (fx)…", menu: "Layer", shortcut: None, description: "Interactive Drop Shadow, Glow, Stroke & Overlay dialog" },
    CommandSpec { id: "edit.colorPicker", label: "Color Picker…", menu: "Edit", shortcut: None, description: "2D HSV color picker with RGB/HSL/CMYK/Lab readouts" },
    CommandSpec { id: "view.toggleGuides", label: "Show Guides", menu: "View", shortcut: Some("Cmd+;"), description: "Show or hide cyan alignment guides" },
    CommandSpec { id: "view.addGuideH", label: "New Horizontal Guide", menu: "View", shortcut: None, description: "Add horizontal alignment guide" },
    CommandSpec { id: "view.addGuideV", label: "New Vertical Guide", menu: "View", shortcut: None, description: "Add vertical alignment guide" },
    CommandSpec { id: "view.clearGuides", label: "Clear Guides", menu: "View", shortcut: None, description: "Remove all alignment guides" },
    CommandSpec { id: "view.toggleSnap", label: "Snap to Guides / Grid", menu: "View", shortcut: Some("Shift+Cmd+;"), description: "Toggle magnetic snapping to guides and grid" },
    CommandSpec { id: "view.toggleCompare", label: "Before / After Compare", menu: "View", shortcut: Some("\\"), description: "Toggle draggable split compare wipe" },
    CommandSpec { id: "view.toggleNavigator", label: "Navigator Minimap", menu: "View", shortcut: None, description: "Show floating Navigator thumbnail minimap" },
    CommandSpec { id: "help.shortcuts", label: "Keyboard Shortcuts…", menu: "Help", shortcut: Some("Cmd+/"), description: "Open keyboard shortcuts reference card" },
    CommandSpec { id: "image.variables.exportAll", label: "Export All Data Sets", menu: "Image", shortcut: None, description: "Batch export PNG for every defined Data Set" },
    // Phase 1: Select & Mask, Selection ops, Alpha Channels, Vector Masks
    CommandSpec { id: "select.selectAndMask", label: "Select and Mask…", menu: "Select", shortcut: Some("Alt+Cmd+R"), description: "Refine edge workspace with Smooth/Feather/Contrast/Shift" },
    CommandSpec { id: "select.grow", label: "Grow Selection", menu: "Select", shortcut: None, description: "Expand selection into adjacent matching pixels" },
    CommandSpec { id: "select.similar", label: "Similar Colors", menu: "Select", shortcut: None, description: "Select all pixels matching current selection color" },
    CommandSpec { id: "select.modify.smooth", label: "Modify: Smooth Selection", menu: "Select", shortcut: None, description: "Smooth jagged selection edges" },
    CommandSpec { id: "select.modify.border", label: "Modify: Border Selection", menu: "Select", shortcut: None, description: "Select edge border band around selection" },
    CommandSpec { id: "select.saveToAlpha", label: "Save Selection to Channel", menu: "Select", shortcut: None, description: "Store active selection as named Alpha Channel" },
    CommandSpec { id: "select.loadFromAlpha", label: "Load Alpha Channel", menu: "Select", shortcut: None, description: "Load saved Alpha Channel into active selection" },
    CommandSpec { id: "layer.vectorMask.fromPath", label: "Vector Mask from Path", menu: "Layer", shortcut: None, description: "Clip active layer using active cubic Bézier path" },
    CommandSpec { id: "layer.vectorMask.delete", label: "Delete Vector Mask", menu: "Layer", shortcut: None, description: "Remove vector mask from active layer" },
    CommandSpec { id: "layer.layerMask.invert", label: "Invert Layer Mask", menu: "Layer", shortcut: None, description: "Invert active layer raster mask" },
    CommandSpec { id: "layer.layerMask.hideSelection", label: "Mask: Hide Selection", menu: "Layer", shortcut: None, description: "Hide selected region in layer mask" },
    // Phase 2: Extended Layer Style / Blend-If, Text Warp / Path, SVG & Boolean Paths
    CommandSpec { id: "layer.layerStyle.extended", label: "Blending Options & Blend-If…", menu: "Layer", shortcut: None, description: "Inner Shadow/Glow, Satin, Bevel, Grad/Pattern & Blend-If" },
    CommandSpec { id: "layer.layerStyle.copy", label: "Copy Layer Style", menu: "Layer", shortcut: None, description: "Copy active layer FX & Blend-If settings" },
    CommandSpec { id: "layer.layerStyle.paste", label: "Paste Layer Style", menu: "Layer", shortcut: None, description: "Paste copied FX & Blend-If onto active layer" },
    CommandSpec { id: "type.warp", label: "Warp Type Layer", menu: "Type", shortcut: None, description: "Warp text layer (Arc/Wave/Flag/Bulge)" },
    CommandSpec { id: "type.onPath", label: "Type on Active Path", menu: "Type", shortcut: None, description: "Render text along active cubic Bézier curve" },
    CommandSpec { id: "paths.boolean", label: "Boolean Path Operation", menu: "Select", shortcut: None, description: "Unite/Subtract/Intersect/Exclude two paths to selection" },
    CommandSpec { id: "file.export.exportSvg", label: "Export Vector SVG", menu: "File", shortcut: None, description: "Export cubic Bézier paths to clean SVG file" },
    // Phase 3: Warp Cage, Blur/Lens Gallery, Filters, 3D LUT, Color Mgmt, HDR/Focus/Pano
    CommandSpec { id: "edit.warpCage", label: "Warp Transform (4×4 Cage)…", menu: "Edit", shortcut: None, description: "Bicubic 4×4 Warp cage with Arc/Flag/Fish/Inflate" },
    CommandSpec { id: "filter.blurGallery", label: "Blur & Lens Gallery…", menu: "Filter", shortcut: None, description: "Field, Iris Bokeh, Spin, Path Blur & Lens Correction" },
    CommandSpec { id: "filter.distort.polar", label: "Polar Coordinates", menu: "Filter", shortcut: None, description: "Wrap rectangular pixels to polar coordinates" },
    CommandSpec { id: "filter.distort.wave", label: "Wave Distort", menu: "Filter", shortcut: None, description: "Dual-axis sinusoidal ripple distortion" },
    CommandSpec { id: "filter.stylize.oilPaint", label: "Oil Paint (Kuwahara)", menu: "Filter", shortcut: None, description: "Edge-preserving 4-quadrant painterly filter" },
    CommandSpec { id: "filter.pixelate.crystallize", label: "Crystallize (Voronoi)", menu: "Filter", shortcut: None, description: "Voronoi polygonal crystal mosaic" },
    CommandSpec { id: "image.colorLab", label: "3D LUT / Proof / Color Lab…", menu: "Image", shortcut: None, description: "3D .cube LUTs, ICC soft-proof, Replace & Match Color" },
    CommandSpec { id: "image.hdrMerge", label: "Merge to HDR (Exposure Fusion)", menu: "Image", shortcut: None, description: "Mertens-style exposure fusion of visible raster layers" },
    CommandSpec { id: "image.focusStack", label: "Focus Stack Layers", menu: "Image", shortcut: None, description: "Keep sharpest local pixels across visible raster layers" },
    CommandSpec { id: "image.panoramaStitch", label: "Photomerge Panorama Stitch", menu: "Image", shortcut: None, description: "Stitch visible raster layers horizontally with feather seam" },
    // Phase 4: OpenRaster .ora, Web Slices, Symmetry Painting, Autosave
    CommandSpec { id: "file.export.exportOra", label: "Export OpenRaster (.ora)", menu: "File", shortcut: None, description: "Save layered OpenRaster ZIP archive" },
    CommandSpec { id: "file.export.webSlices", label: "Save for Web / Slices…", menu: "File", shortcut: None, description: "Export multi-slice web assets, .ora, or .svg" },
    CommandSpec { id: "view.cycleSymmetry", label: "Cycle Symmetry Painting", menu: "View", shortcut: None, description: "Toggle Off/V/H/Dual/Radial6/Radial8 brush symmetry" },
    CommandSpec { id: "file.autosave", label: "Write Crash-Recovery Autosave", menu: "File", shortcut: None, description: "Save recovery snapshot to disk" },
    // Studio v4: Restore Autosave, Video/GIF Timeline, 3D Studio, Local AI Studio, Shader Plugin VM, Print Queue, Pressure
    CommandSpec { id: "file.restoreAutosave", label: "Restore Crash-Recovery Autosave", menu: "File", shortcut: None, description: "Reload latest autosave recovery snapshot" },
    CommandSpec { id: "window.timeline", label: "Video / GIF Timeline…", menu: "View", shortcut: None, description: "Open multi-frame keyframe animation timeline" },
    CommandSpec { id: "file.export.exportGif", label: "Export Animated GIF…", menu: "File", shortcut: None, description: "Encode looping animated GIF89a from Timeline frames" },
    CommandSpec { id: "timeline.addFrame", label: "Timeline: New Frame", menu: "View", shortcut: None, description: "Append keyframe to animation timeline" },
    CommandSpec { id: "timeline.dupFrame", label: "Timeline: Duplicate Frame", menu: "View", shortcut: None, description: "Duplicate active animation frame" },
    CommandSpec { id: "window.studio3d", label: "3D Scene & Mesh Studio…", menu: "View", shortcut: None, description: "Z-buffered Phong 3D viewer textured from document" },
    CommandSpec { id: "image.ai.studio", label: "AI / Compute Studio…", menu: "Image", shortcut: None, description: "Local Generative Expand, Subject Mask, 2× Super-Res, Denoise" },
    CommandSpec { id: "image.ai.generativeExpand", label: "AI: Generative Expand (+20%)", menu: "Image", shortcut: None, description: "Local texture-synthesis outpainting on all 4 borders" },
    CommandSpec { id: "image.ai.autoSubject", label: "AI: Select Subject", menu: "Select", shortcut: None, description: "Saliency + border-background subject cutout mask" },
    CommandSpec { id: "image.ai.superRes2x", label: "AI: 2× Super-Resolution", menu: "Image", shortcut: None, description: "Edge-directed 2× upscale with Laplacian refinement" },
    CommandSpec { id: "image.ai.denoise", label: "AI: Bilateral Denoise", menu: "Filter", shortcut: None, description: "Edge-preserving noise reduction" },
    CommandSpec { id: "filter.shaderPluginLab", label: "Shader Plugin VM Lab…", menu: "Filter", shortcut: None, description: "Sandboxed programmable pixel-shader plugin editor" },
    CommandSpec { id: "filter.shaderPluginRun", label: "Run Active Shader Plugin", menu: "Filter", shortcut: None, description: "Execute sandboxed shader expression across active layer" },
    CommandSpec { id: "file.printQueue", label: "Print Queue / Spooler…", menu: "File", shortcut: None, description: "Local PDF/IPP-ready print job queue manager" },
    CommandSpec { id: "file.submitPrintJob", label: "Queue PDF Print Job", menu: "File", shortcut: None, description: "Render PDF 1.4 job into local print spooler" },
    CommandSpec { id: "view.cyclePressureCurve", label: "Cycle Stylus Pressure Curve", menu: "View", shortcut: None, description: "Cycle velocity-sensitive brush pressure (Off/Soft/Lin/Firm)" },
    CommandSpec { id: "select.quickSelect", label: "Quick Selection Tool", menu: "Select", shortcut: None, description: "Edge-aware region-growing selection brush" },
];

pub struct StudioSession {
    pub doc: Document,
    pub path: Option<PathBuf>,
    pub title: String,
    pub dirty: bool,
    pub past: Vec<(String, Document, HashMap<u32, TypeLayerSpec>)>,
    pub future: Vec<(String, Document, HashMap<u32, TypeLayerSpec>)>,
    pub history_labels: Vec<String>,
    pub type_specs: HashMap<u32, TypeLayerSpec>,
    pub clipboard: Option<Surface>,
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

/// The complete command catalog: the base commands and the commands of all Studio v5 areas.
pub fn command_catalog() -> &'static [CommandSpec] {
    static ALL: std::sync::LazyLock<Vec<CommandSpec>> = std::sync::LazyLock::new(|| {
        let mut v = COMMAND_CATALOG.to_vec();
        for area in crate::studio5::AREAS {
            v.extend_from_slice(area.commands());
        }
        v
    });
    &ALL
}

impl StudioSession {
    pub fn new_blank(title: impl Into<String>, w: u32, h: u32, bg: Rgba8) -> Self {
        let doc = Document::new(w, h, bg);
        let timeline = crate::studio_pro4::TimelineState::from_doc(&doc);
        Self {
            doc,
            path: None,
            title: title.into(),
            dirty: false,
            past: Vec::new(),
            future: Vec::new(),
            history_labels: vec!["New Document".into()],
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
            autosave_path: std::env::temp_dir().join("rattlecraft_autosave.rcraft").display().to_string(),
            timeline,
            scene_3d: crate::studio_pro4::Scene3DState::default(),
            shader_code: crate::studio_pro4::shader_plugin_presets()[0].code.into(),
            print_queue: crate::studio_pro4::PrintQueueState::new(),
            pressure_curve: crate::studio_pro4::PressureCurve::Linear,
            io: IoPolicy::unrestricted(),
            v5: Studio5State::default(),
        }
    }

    /// Creates the rich flagship showcase document ("Sierra Dusk.rcraft") demonstrating
    /// gradient fills, procedural clouds, atmospheric mountain silhouettes, glowing sun
    /// with Outer Glow FX, floating vector badge with Drop Shadow, live TrueType Type
    /// layers (Inter SemiBold + JetBrains Mono), and a non-destructive Vibrance adjustment layer.
    pub fn new_showcase_doc() -> Self {
        let w = 960u32;
        let h = 600u32;
        let mut doc = Document::new(w, h, Rgba8::new(11, 18, 36, 255));
        doc.layers[0].name = b"Twilight Sky".to_vec();
        let no_sel = Mask8::new(1, 1, 0);

        // Rich twilight sky gradient
        for y in 0..h {
            let t = ((y as u32) * 255) / h.max(1);
            let r = if t < 150 { lerp_u8(13, 88, ((t * 255) / 150).min(255) as u8) } else { lerp_u8(88, 234, (((t - 150) * 255) / 105).min(255) as u8) };
            let g = if t < 150 { lerp_u8(20, 44, ((t * 255) / 150).min(255) as u8) } else { lerp_u8(44, 118, (((t - 150) * 255) / 105).min(255) as u8) };
            let b = if t < 150 { lerp_u8(52, 110, ((t * 255) / 150).min(255) as u8) } else { lerp_u8(110, 96, (((t - 150) * 255) / 105).min(255) as u8) };
            for x in 0..w {
                doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(r, g, b, 255));
            }
        }

        // Layer 2: Soft Clouds (Screen, 28% opacity)
        let mut clouds = Layer::new_raster(2, b"Atmospheric Clouds", w, h, Rgba8::transparent());
        clouds.pixels = render_clouds(w, h, Rgba8::new(255, 224, 196, 255), Rgba8::new(25, 20, 56, 255), 77);
        clouds.blend = BlendMode::Screen;
        clouds.opacity = 72;
        doc.add_layer(clouds);

        // Layer 3: Glowing Sun (Shape layer with Outer Glow FX)
        let mut sun = Layer::new_raster(3, b"Solstice Sun", 1, 1, Rgba8::transparent());
        sun.kind = LayerKind::Shape;
        sun.has_pixels = false;
        sun.shape = ShapeStyle {
            kind: ShapeKind::Ellipse,
            fill: Rgba8::new(253, 224, 128, 255),
            stroke: Rgba8::white(),
            stroke_width: 0,
            corner_radius: 0,
            sides: 6,
            x: 380,
            y: 120,
            w: 200,
            h: 200,
        };
        sun.effects.outer_glow_on = true;
        sun.effects.outer_glow_color = Rgba8::new(251, 146, 60, 255);
        sun.effects.outer_glow_opacity = 210;
        sun.effects.outer_glow_radius = 18;
        doc.add_layer(sun);

        // Layer 4: Far Mountain Ridge
        let mut ridge1 = Layer::new_raster(4, b"Distant Ridge", w, h, Rgba8::transparent());
        for x in 0..w {
            let xf = x as f32;
            let peak = 335.0
                + (xf * 0.0085).sin() * 48.0
                + (xf * 0.023 + 1.2).cos() * 24.0
                - (xf - 480.0).abs().max(0.0) * -0.02;
            let py = peak.clamp(180.0, h as f32) as u32;
            for y in py..h {
                let d = ((((y - py) as u32) * 255) / (h - py).max(1)).min(255) as u8;
                let col = Rgba8::new(lerp_u8(67, 28, d), lerp_u8(48, 25, d), lerp_u8(94, 58, d), 255);
                ridge1.pixels.set_pixel(x, y, col);
            }
        }
        doc.add_layer(ridge1);

        // Layer 5: Foreground Peak + Lake Reflection
        let mut ridge2 = Layer::new_raster(5, b"Alpine Foreground", w, h, Rgba8::transparent());
        for x in 0..w {
            let xf = x as f32;
            let peak = 420.0
                + (xf * 0.011 + 2.5).sin() * 54.0
                + (xf * 0.031).sin() * 19.0
                - ((xf - 210.0).abs() * 0.01);
            let py = peak.clamp(260.0, h as f32) as u32;
            for y in py..h {
                let d = ((((y - py) as u32) * 255) / (h - py).max(1)).min(255) as u8;
                let col = Rgba8::new(lerp_u8(20, 8, d), lerp_u8(24, 12, d), lerp_u8(48, 26, d), 255);
                ridge2.pixels.set_pixel(x, y, col);
            }
        }
        // Soft warm atmospheric valley mist stroke
        let bp = BrushParams {
            mode: BrushMode::Brush,
            radius: 38,
            hardness: 5,
            opacity: 42,
            flow: 255,
            color: Rgba8::new(253, 186, 116, 110),
            spacing_pct: 35,
        };
        stroke_segment(&mut ridge2.pixels, 240, 360, 720, 360, bp, false, &no_sel);
        doc.add_layer(ridge2);

        // Layer 6: Floating Glass Accent Card (Shape with Drop Shadow & Stroke)
        let mut badge = Layer::new_raster(6, b"Caption Card", 1, 1, Rgba8::transparent());
        badge.kind = LayerKind::Shape;
        badge.has_pixels = false;
        badge.opacity = 225;
        badge.shape = ShapeStyle {
            kind: ShapeKind::RoundedRect,
            fill: Rgba8::new(15, 23, 42, 215),
            stroke: Rgba8::new(148, 163, 184, 125),
            stroke_width: 2,
            corner_radius: 18,
            sides: 4,
            x: 56,
            y: 446,
            w: 510,
            h: 108,
        };
        badge.effects.drop_shadow_on = true;
        badge.effects.drop_shadow_dx = 0;
        badge.effects.drop_shadow_dy = 10;
        badge.effects.drop_shadow_blur = 14;
        badge.effects.drop_shadow_opacity = 165;
        doc.add_layer(badge);

        // Layer 7: Live Type Title Layer
        let mut type_specs = HashMap::new();
        let title_spec = TypeLayerSpec {
            text: "RATTLE CRAFT".into(),
            font: TypeFont::InterSemiBold,
            size_px: 38.0,
            color: Rgba8::new(248, 250, 252, 255),
            x: 84,
            y: 468,
            line_height: 1.15,
            tracking: 1.5,
            align: TextAlign::Left,
        };
        let mut title_layer = Layer::new_raster(7, "Title · Inter SemiBold".as_bytes(), w, h, Rgba8::transparent());
        title_layer.kind = LayerKind::Text;
        rasterize_type_layer(&mut title_layer.pixels, &title_spec);
        title_layer.effects.drop_shadow_on = true;
        title_layer.effects.drop_shadow_dy = 2;
        title_layer.effects.drop_shadow_blur = 4;
        title_layer.effects.drop_shadow_opacity = 120;
        let title_id = title_layer.id;
        doc.add_layer(title_layer);
        type_specs.insert(title_id, title_spec);

        // Layer 8: Subtitle Type Layer
        let sub_spec = TypeLayerSpec {
            text: "Pure Rattle core · 100 AnTT proofs · Native Rune GPU".into(),
            font: TypeFont::JetBrainsMono,
            size_px: 13.5,
            color: Rgba8::new(125, 211, 252, 235),
            x: 86,
            y: 518,
            line_height: 1.25,
            tracking: 0.2,
            align: TextAlign::Left,
        };
        let mut sub_layer = Layer::new_raster(8, "Subtitle · JetBrains Mono".as_bytes(), w, h, Rgba8::transparent());
        sub_layer.kind = LayerKind::Text;
        rasterize_type_layer(&mut sub_layer.pixels, &sub_spec);
        let sub_id = sub_layer.id;
        doc.add_layer(sub_layer);
        type_specs.insert(sub_id, sub_spec);

        // Layer 9: Non-destructive Vibrance Adjustment Layer
        let adj = Layer::new_adjustment(
            9,
            b"Vibrance +22",
            AdjustmentParams::Vibrance { vibrance: 22, saturation: 8 },
        );
        doc.add_layer(adj);

        let art_history_snap = composite_document(&doc);
        let timeline = crate::studio_pro4::TimelineState::from_doc(&doc);
        Self {
            doc,
            path: None,
            title: "Sierra Dusk.rcraft".into(),
            dirty: false,
            past: Vec::new(),
            future: Vec::new(),
            history_labels: vec!["Open Sierra Dusk.rcraft".into()],
            type_specs,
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
            paths: vec![VectorPath {
                name: "Sun Arc".into(),
                closed: false,
                nodes: vec![
                    BezierNode { x: 240.0, y: 260.0, in_dx: -30.0, in_dy: 20.0, out_dx: 80.0, out_dy: -140.0 },
                    BezierNode { x: 480.0, y: 95.0, in_dx: -75.0, in_dy: 0.0, out_dx: 75.0, out_dy: 0.0 },
                    BezierNode { x: 720.0, y: 260.0, in_dx: -80.0, in_dy: -140.0, out_dx: 30.0, out_dy: 20.0 },
                ],
            }],
            active_path_idx: 0,
            swatches: default_swatches(),
            gradients: default_gradients(),
            patterns: default_patterns(),
            brushes: default_brushes(),
            plugins: default_plugins(),
            variables: vec![TemplateVar { layer_id: 7, var_name: "headline".into(), is_visibility: false }],
            data_sets: vec![
                DataSet { name: "Default".into(), values: [("headline".into(), "RATTLE CRAFT".into())].into_iter().collect() },
                DataSet { name: "Release v1.0".into(), values: [("headline".into(), "RATTLE 1.0".into())].into_iter().collect() },
                DataSet { name: "Night Edition".into(), values: [("headline".into(), "MIDNIGHT PRO".into())].into_iter().collect() },
            ],
            active_data_set: 0,
            curves_pts: [vec![(0, 0), (64, 54), (192, 206), (255, 255)], vec![(0, 0), (255, 255)], vec![(0, 0), (255, 255)], vec![(0, 0), (255, 255)]],
            brush_dynamics: BrushDynamics::default(),
            mixer_reservoir: Rgba8::new(56, 189, 248, 255),
            art_history_snap,
            print_settings: PrintSettings::default(),
            ext_styles: HashMap::new(),
            copied_style: None,
            vector_masks: HashMap::new(),
            alpha_channels: Vec::new(),
            web_slices: crate::studio_pro3::default_web_slices(w, h),
            lut_preset: "Teal & Orange".into(),
            proof_profile: crate::studio_pro3::ColorProfile::Srgb,
            gamut_warning: false,
            symmetry_mode: crate::studio_pro3::SymmetryMode::Off,
            autosave_path: std::env::temp_dir().join("rattlecraft_autosave.rcraft").display().to_string(),
            timeline,
            scene_3d: crate::studio_pro4::Scene3DState::default(),
            shader_code: crate::studio_pro4::shader_plugin_presets()[0].code.into(),
            print_queue: crate::studio_pro4::PrintQueueState::new(),
            pressure_curve: crate::studio_pro4::PressureCurve::Linear,
            io: IoPolicy::unrestricted(),
            v5: Studio5State::default(),
        }
    }

    pub fn push_history(&mut self, label: impl Into<String>) {
        let lbl = label.into();
        // Truncate any redo labels past current snapshot index
        let keep = self.past.len() + 1;
        if self.history_labels.len() > keep {
            self.history_labels.truncate(keep);
        }
        if self.past.len() >= 32 {
            self.past.remove(0);
            if self.history_labels.len() > 1 {
                self.history_labels.remove(1);
            }
        }
        self.past.push((lbl.clone(), self.doc.clone_doc(), self.type_specs.clone()));
        self.history_labels.push(lbl);
        self.future.clear();
        self.dirty = true;
    }

    pub fn undo(&mut self) -> bool {
        if let Some((lbl, prev_doc, prev_types)) = self.past.pop() {
            let cur = (lbl, self.doc.clone_doc(), self.type_specs.clone());
            self.future.push(cur);
            self.doc = prev_doc;
            self.type_specs = prev_types;
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some((lbl, next_doc, next_types)) = self.future.pop() {
            let cur = (lbl, self.doc.clone_doc(), self.type_specs.clone());
            self.past.push(cur);
            self.doc = next_doc;
            self.type_specs = next_types;
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// Jumps directly to a snapshot index inside `history_labels` (`0` = oldest base snapshot).
    pub fn jump_to_history(&mut self, target_idx: usize) -> bool {
        let cur_pos = self.past.len();
        if target_idx == cur_pos {
            return true;
        }
        if target_idx < cur_pos {
            let steps = cur_pos - target_idx;
            for _ in 0..steps {
                if !self.undo() {
                    return false;
                }
            }
            true
        } else {
            let steps = target_idx - cur_pos;
            for _ in 0..steps {
                if !self.redo() {
                    return false;
                }
            }
            true
        }
    }

    pub fn rename_active_layer(&mut self, new_name: &str) {
        let idx = self.active_layer_idx();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if !new_name.trim().is_empty() {
                l.name = new_name.trim().as_bytes().to_vec();
                self.dirty = true;
            }
        }
    }

    pub fn active_layer_idx(&self) -> usize {
        if self.doc.layers.is_empty() {
            0
        } else {
            self.doc.active_layer.min(self.doc.layers.len() - 1)
        }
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

    /// Replaces the document and removes all state that refers to the previous document.
    /// Application state stays: colors, presets, actions, file limits and tool settings.
    pub fn replace_document(&mut self, doc: Document, title: impl Into<String>, path: Option<PathBuf>) {
        let mut next = Self::new_blank(title, 1, 1, Rgba8::transparent());
        next.timeline = crate::studio_pro4::TimelineState::from_doc(&doc);
        next.web_slices = crate::studio_pro3::default_web_slices(doc.w.max(1), doc.h.max(1));
        next.art_history_snap = Surface::blank(doc.w.max(1), doc.h.max(1));
        next.doc = doc;
        next.path = path;
        next.clipboard = self.clipboard.take();
        next.foreground = self.foreground;
        next.background = self.background;
        next.recording = self.recording;
        next.recorded_actions = std::mem::take(&mut self.recorded_actions);
        next.action_sets = std::mem::take(&mut self.action_sets);
        next.active_action_idx = self.active_action_idx;
        next.action_step_cursor = self.action_step_cursor;
        next.swatches = std::mem::take(&mut self.swatches);
        next.gradients = std::mem::take(&mut self.gradients);
        next.patterns = std::mem::take(&mut self.patterns);
        next.brushes = std::mem::take(&mut self.brushes);
        next.plugins = std::mem::take(&mut self.plugins);
        next.brush_dynamics = self.brush_dynamics.clone();
        next.mixer_reservoir = self.mixer_reservoir;
        next.print_settings = self.print_settings.clone();
        next.copied_style = self.copied_style.take();
        next.lut_preset = std::mem::take(&mut self.lut_preset);
        next.symmetry_mode = self.symmetry_mode;
        next.autosave_path = std::mem::take(&mut self.autosave_path);
        next.shader_code = std::mem::take(&mut self.shader_code);
        next.print_queue = std::mem::replace(&mut self.print_queue, crate::studio_pro4::PrintQueueState::new());
        next.pressure_curve = self.pressure_curve;
        next.io = std::mem::take(&mut self.io);
        next.v5 = std::mem::take(&mut self.v5);
        next.v5.on_document_replaced(&next.doc);
        next.art_history_snap = next.composite_output();
        *self = next;
    }

    /// Opens a file from memory. `name` gives the title and the format hint.
    pub fn open_bytes(&mut self, name: &str, bytes: &[u8], path: Option<PathBuf>) -> Result<(), String> {
        match crate::studio5::open(self, name, bytes) {
            Some(result) => result?,
            None => {
                let doc = open_document_bytes(bytes, name)?;
                self.replace_document(doc, name, None);
            }
        }
        self.title = name.to_string();
        self.path = path;
        self.dirty = false;
        self.history_labels = vec![format!("Open {name}")];
        crate::studio5::after_open(self, name, bytes);
        Ok(())
    }

    /// Opens a file through the file policy of the session.
    pub fn open_path(&mut self, path: impl AsRef<std::path::Path>) -> Result<(), String> {
        let p = self.io.resolve_read(path)?;
        let bytes = self.io.read(&p)?;
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("Opened").to_string();
        self.open_bytes(&name, &bytes, Some(p))
    }

    /// Encodes the document for a file extension. All save and export commands use this
    /// function, so an export has the same pixels as the canvas.
    pub fn encode_document(&self, request: &SaveRequest) -> Result<Vec<u8>, String> {
        let bytes = match crate::studio5::save(self, request) {
            Some(result) => result?,
            None => match ExportFormat::from_path(std::path::Path::new(&format!("x.{}", request.ext))) {
                ExportFormat::Rcraft => crate::rt_core::format::encode_rcraft(&self.doc),
                ExportFormat::Psd => crate::psd::encode_psd(&self.doc),
                flat_format => {
                    let mut flat = self.composite_output();
                    if request.scale_pct != 100 {
                        let pct = request.scale_pct.clamp(1, 1600) as u64;
                        let nw = (flat.w as u64 * pct / 100).clamp(1, 32768) as u32;
                        let nh = (flat.h as u64 * pct / 100).clamp(1, 32768) as u32;
                        flat = flat.resample_bilinear(nw, nh);
                    }
                    encode_surface_format(&flat, flat_format, request.quality)?
                }
            },
        };
        crate::studio5::after_encode(self, request, bytes)
    }

    /// The output path of a command: the `path` parameter, or `default_name` in the default
    /// output directory of the file policy.
    pub fn output_path(&self, params: &Value, default_name: &str) -> PathBuf {
        match params.get("path").and_then(|v| v.as_str()) {
            Some(p) => PathBuf::from(p),
            None => self.io.default_output(default_name),
        }
    }

    /// The output path of a command with a saved setting: the `path` parameter, or the setting.
    /// A confined session uses the file name of the setting inside the write root.
    pub fn configured_path(&self, params: &Value, setting: &str) -> PathBuf {
        if let Some(p) = params.get("path").and_then(|v| v.as_str()) {
            return PathBuf::from(p);
        }
        let configured = PathBuf::from(setting);
        match configured.file_name().and_then(|n| n.to_str()) {
            Some(name) if self.io.is_confined() => self.io.default_output(name),
            _ => configured,
        }
    }

    /// Encodes the document and writes it through the file policy. Returns the path and the
    /// number of bytes.
    pub fn save_path(&self, path: impl AsRef<std::path::Path>, params: &Value) -> Result<(PathBuf, usize), String> {
        let p = path.as_ref();
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("png").to_ascii_lowercase();
        let request = SaveRequest {
            ext: &ext,
            quality: params.get("quality").and_then(|v| v.as_u64()).map_or(92, |v| v.clamp(1, 100) as u8),
            scale_pct: params.get("scale").and_then(|v| v.as_u64()).map_or(100, |v| v.clamp(1, 1600) as u32),
            params,
        };
        self.io.resolve_write(p)?;
        let bytes = self.encode_document(&request)?;
        let written = self.io.write(p, &bytes)?;
        Ok((written, bytes.len()))
    }

    /// Parallelized checkerboard compositing for ultra-fast GPU viewport frame updates.
    pub fn composite_checker_parallel(&self, flat: &Surface, cell: u32) -> Vec<u8> {
        use rayon::prelude::*;
        let w = flat.w as usize;
        let h = flat.h as usize;
        let csz = cell.max(2) as usize;
        let mut out = vec![0u8; w * h * 4];
        out.par_chunks_mut(w * 4)
            .enumerate()
            .for_each(|(y, row)| {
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
        self.doc
            .layers
            .get(idx)
            .map(|l| String::from_utf8_lossy(&l.name).into_owned())
            .unwrap_or_default()
    }

    pub fn rerasterize_type_layer(&mut self, layer_id: u32) {
        if let Some(spec) = self.type_specs.get(&layer_id).cloned() {
            if let Some(idx) = self.doc.find_layer_index(layer_id) {
                let mut surf = Surface::blank(self.doc.w, self.doc.h);
                rasterize_type_layer(&mut surf, &spec);
                self.doc.layers[idx].pixels = surf;
                self.doc.layers[idx].has_pixels = true;
                self.doc.layers[idx].kind = LayerKind::Text;
                let preview: String = spec.text.chars().take(24).collect();
                self.doc.layers[idx].name = preview.into_bytes();
                self.dirty = true;
            }
        }
    }

    pub fn paint_stroke(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, bp: BrushParams) {
        let idx = self.active_layer_idx();
        if let Some(layer) = self.doc.layers.get_mut(idx) {
            if layer.has_pixels && !layer.flags.locked_pixels && !layer.flags.locked_all {
                stroke_segment(
                    &mut layer.pixels,
                    x0 - layer.offset_x,
                    y0 - layer.offset_y,
                    x1 - layer.offset_x,
                    y1 - layer.offset_y,
                    bp,
                    self.doc.has_selection,
                    &self.doc.selection,
                );
                self.dirty = true;
            }
        }
    }

    pub fn flood_fill(&mut self, x: u32, y: u32, color: Rgba8, tolerance: u8, contiguous: bool) {
        self.push_history("Paint Bucket");
        let idx = self.active_layer_idx();
        if let Some(layer) = self.doc.layers.get_mut(idx) {
            if layer.has_pixels {
                paint_bucket(
                    &mut layer.pixels,
                    x,
                    y,
                    color,
                    tolerance,
                    contiguous,
                    self.doc.has_selection,
                    &self.doc.selection,
                );
            }
        }
    }

    pub fn apply_gradient(&mut self, kind: GradientKind, x0: i32, y0: i32, x1: i32, y1: i32) {
        self.push_history("Gradient Fill");
        let fg = self.foreground;
        let bg = self.background;
        let idx = self.active_layer_idx();
        if let Some(layer) = self.doc.layers.get_mut(idx) {
            if layer.has_pixels {
                render_gradient(
                    &mut layer.pixels,
                    kind,
                    x0,
                    y0,
                    x1,
                    y1,
                    fg,
                    bg,
                    self.doc.has_selection,
                    &self.doc.selection,
                );
            }
        }
    }

    pub fn add_shape_layer(&mut self, kind: ShapeKind, x: i32, y: i32, w: u32, h: u32, corner_radius: u16) {
        self.push_history("New Shape Layer");
        let id = self.doc.next_layer_id;
        let mut l = Layer::new_raster(id, b"Shape Layer", 1, 1, Rgba8::transparent());
        l.kind = LayerKind::Shape;
        l.has_pixels = false;
        l.shape = ShapeStyle {
            kind,
            fill: self.foreground,
            stroke: Rgba8::white(),
            stroke_width: 2,
            corner_radius,
            sides: 6,
            x,
            y,
            w: w.max(8),
            h: h.max(8),
        };
        l.name = format!("{kind:?}").into_bytes();
        self.doc.add_layer(l);
    }

    pub fn add_type_layer(&mut self, text: String, x: i32, y: i32, size_px: f32) -> u32 {
        self.push_history("New Type Layer");
        let id = self.doc.next_layer_id;
        let spec = TypeLayerSpec {
            text: text.clone(),
            font: TypeFont::InterSemiBold,
            size_px,
            color: self.foreground,
            x,
            y,
            line_height: 1.2,
            tracking: 0.0,
            align: TextAlign::Left,
        };
        let mut l = Layer::new_raster(id, text.as_bytes(), self.doc.w, self.doc.h, Rgba8::transparent());
        l.kind = LayerKind::Text;
        rasterize_type_layer(&mut l.pixels, &spec);
        let idx = self.doc.add_layer(l);
        let real_id = self.doc.layers[idx].id;
        self.type_specs.insert(real_id, spec);
        real_id
    }

    pub fn sample_color(&self, x: u32, y: u32) -> Rgba8 {
        self.composite_rgba().get_pixel(x, y)
    }

    /// Dispatches any command in `COMMAND_CATALOG` using JSON parameters.
    pub fn dispatch(&mut self, id: &str, params: &Value) -> Result<Value, String> {
        if self.recording && id != "edit.undo" && id != "edit.redo" && !id.starts_with("actions.") {
            let rec = RecordedAction {
                id: id.into(),
                params: params.clone(),
                enabled: true,
            };
            self.recorded_actions.push(rec.clone());
            if let Some(act) = self.action_sets.get_mut(self.active_action_idx) {
                act.steps.push(rec);
            }
        }
        let get_u32 = |k: &str, def: u32| params.get(k).and_then(|v| v.as_u64()).map_or(def, |v| v as u32);
        let get_i32 = |k: &str, def: i32| params.get(k).and_then(|v| v.as_i64()).map_or(def, |v| v as i32);
        let get_str = |k: &str| params.get(k).and_then(|v| v.as_str()).map(|s| s.to_string());
        let get_bool = |k: &str, def: bool| params.get(k).and_then(|v| v.as_bool()).unwrap_or(def);

        if let Some(result) = crate::studio5::dispatch(self, id, params) {
            return result;
        }

        let idx = self.active_layer_idx();

        match id {
            "file.new" => {
                let w = get_u32("width", 1280).clamp(1, 16384);
                let h = get_u32("height", 720).clamp(1, 16384);
                let bg_hex = get_str("bg").unwrap_or_else(|| "transparent".into());
                let bg = if bg_hex == "white" {
                    Rgba8::white()
                } else if bg_hex == "black" {
                    Rgba8::black()
                } else {
                    Rgba8::transparent()
                };
                self.replace_document(Document::new(w, h, bg), "Untitled.rcraft", None);
                Ok(json!({"ok": true, "width": w, "height": h}))
            }
            "file.open" => {
                self.open_path(get_str("path").ok_or("Missing `path`")?)?;
                Ok(json!({"ok": true, "width": self.doc.w, "height": self.doc.h, "layers": self.doc.layers.len()}))
            }
            "file.save" | "file.export.exportAs" | "file.export.quickExportAsPng" | "file.export.exportPsd" => {
                let p_str = get_str("path").or_else(|| self.path.as_ref().map(|p| p.to_string_lossy().into_owned()))
                    .ok_or("Missing `path`")?;
                let (path, bytes) = self.save_path(p_str, params)?;
                if id == "file.save" {
                    self.dirty = false;
                    self.path = Some(path.clone());
                }
                Ok(json!({"ok": true, "path": path.display().to_string(), "bytes": bytes, "format": ExportFormat::from_path(&path).ext()}))
            }
            "edit.undo" => Ok(json!({"ok": self.undo()})),
            "edit.redo" => Ok(json!({"ok": self.redo()})),
            "edit.toggleLastState" => {
                let ok = if self.can_undo() { self.undo() } else { self.redo() };
                Ok(json!({"ok": ok}))
            }
            "edit.copy" => {
                if let Some(l) = self.doc.layers.get(idx) {
                    if l.has_pixels {
                        self.clipboard = Some(l.pixels.clone_surface());
                    }
                }
                Ok(json!({"ok": true}))
            }
            "edit.copyMerged" => {
                self.clipboard = Some(self.composite_rgba());
                Ok(json!({"ok": true}))
            }
            "edit.paste" => {
                if let Some(cb) = self.clipboard.clone() {
                    self.push_history("Paste");
                    let mut l = Layer::new_raster(self.doc.next_layer_id, b"Pasted Layer", 1, 1, Rgba8::transparent());
                    l.pixels = cb;
                    l.has_pixels = true;
                    self.doc.add_layer(l);
                    Ok(json!({"ok": true}))
                } else {
                    Err("Clipboard is empty".into())
                }
            }
            "edit.clear" => {
                self.push_history("Clear");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        if self.doc.has_selection {
                            for y in 0..l.pixels.h {
                                for x in 0..l.pixels.w {
                                    if self.doc.selection.get(x, y) > 127 {
                                        l.pixels.set_pixel(x, y, Rgba8::transparent());
                                    }
                                }
                            }
                        } else {
                            l.pixels.fill_all(Rgba8::transparent());
                        }
                    }
                }
                Ok(json!({"ok": true}))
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
                let ok = crate::rt_core::engine::apply_command(&mut self.doc, crate::rt_core::engine::CommandOp::Crop { rect: Rect::new(x, y, w, h) });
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
                let adj = AdjustmentParams::Levels { in_black: h.min_luma, in_white: h.max_luma.max(h.min_luma.saturating_add(1)), gamma_x100: 100, out_black: 0, out_white: 255 };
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
                self.add_adj_layer("Color Balance", AdjustmentParams::ColorBalance { shadows_r: 0, shadows_g: 2, shadows_b: 12, mid_r: 10, mid_g: 0, mid_b: -6, hi_r: 14, hi_g: 6, hi_b: -8 });
                Ok(json!({"ok": true}))
            }
            "layer.newAdjustmentLayer.blackAndWhite" => {
                self.add_adj_layer("Black & White", AdjustmentParams::BlackWhite { reds: 40, yellows: 60, greens: 40, cyans: 60, blues: 20, magentas: 80 });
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
                self.add_adj_layer("Gradient Map", AdjustmentParams::GradientMap { dark: Rgba8::new(15, 23, 62, 255), light: Rgba8::new(253, 224, 128, 255) });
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
                let l = Layer::new_fill(self.doc.next_layer_id, b"Gradient Fill", FillSpec::LinearGradient { start: self.foreground, end: self.background, angle_deg: 45 });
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
            "file.revert" => {
                let Some(p) = self.path.clone() else { return Err("Document has no saved path".into()); };
                self.open_path(&p)?;
                self.history_labels = vec![format!("Revert {}", self.title)];
                Ok(json!({"ok": true, "path": p.display().to_string()}))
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
            "edit.cut" => {
                self.push_history("Cut");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels {
                        self.clipboard = Some(l.pixels.clone_surface());
                        if self.doc.has_selection {
                            for y in 0..l.pixels.h {
                                for x in 0..l.pixels.w {
                                    if self.doc.selection.get(x, y) > 127 {
                                        l.pixels.set_pixel(x, y, Rgba8::transparent());
                                    }
                                }
                            }
                        } else {
                            l.pixels.fill_all(Rgba8::transparent());
                        }
                    }
                }
                Ok(json!({"ok": true}))
            }
            "edit.fade" => {
                let pct = get_u32("opacity", 50).min(100) as u8;
                let alpha = ((pct as u32 * 255) / 100) as u8;
                let Some((_, prev_doc, _)) = self.past.last().cloned() else {
                    return Err("Nothing to fade".into());
                };
                self.push_history("Fade");
                if let (Some(cur_l), Some(prev_l)) = (self.doc.layers.get_mut(idx), prev_doc.layers.get(idx)) {
                    if cur_l.has_pixels && prev_l.has_pixels && cur_l.pixels.w == prev_l.pixels.w && cur_l.pixels.h == prev_l.pixels.h {
                        for i in 0..cur_l.pixels.data.len() {
                            cur_l.pixels.data[i] = lerp_u8(prev_l.pixels.data[i], cur_l.pixels.data[i], alpha);
                        }
                    }
                }
                Ok(json!({"ok": true}))
            }
            "image.adjustments.autoContrast" => {
                self.push_history("Auto Contrast");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels { crate::tools_ext::auto_contrast_surface(&mut l.pixels); }
                }
                Ok(json!({"ok": true}))
            }
            "image.adjustments.autoColor" => {
                self.push_history("Auto Color");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels { crate::tools_ext::auto_color_surface(&mut l.pixels); }
                }
                Ok(json!({"ok": true}))
            }
            "image.adjustments.equalize" => {
                self.push_history("Equalize");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels { crate::tools_ext::equalize_surface(&mut l.pixels); }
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
                    if l.has_pixels { l.pixels = crate::tools_ext::motion_blur_filter(&l.pixels, dist, ang); }
                }
                Ok(json!({"ok": true}))
            }
            "filter.blur.radialBlur" => {
                let strength = get_u32("strength", 8);
                self.push_history("Radial Blur");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels { l.pixels = crate::tools_ext::radial_blur_filter(&l.pixels, strength); }
                }
                Ok(json!({"ok": true}))
            }
            "filter.noise.median" => {
                self.push_history("Median (3x3)");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels { l.pixels = crate::tools_ext::median_filter_3x3(&l.pixels); }
                }
                Ok(json!({"ok": true}))
            }
            "filter.distort.spherize" => {
                let amt = get_i32("amount", 60);
                self.push_history("Spherize");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels { l.pixels = crate::tools_ext::spherize_or_pinch_filter(&l.pixels, amt); }
                }
                Ok(json!({"ok": true}))
            }
            "filter.distort.pinch" => {
                let amt = get_i32("amount", 60);
                self.push_history("Pinch");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels { l.pixels = crate::tools_ext::spherize_or_pinch_filter(&l.pixels, -amt.abs()); }
                }
                Ok(json!({"ok": true}))
            }
            "filter.stylize.solarize" => {
                let thr = get_u32("threshold", 128).min(255) as u8;
                self.push_history("Solarize");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels { l.pixels = crate::tools_ext::solarize_filter(&l.pixels, thr); }
                }
                Ok(json!({"ok": true}))
            }
            "filter.sharpen.sharpen" => {
                self.push_history("Sharpen");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels { l.pixels = unsharp_mask(&l.pixels, 1, 80, 0); }
                }
                Ok(json!({"ok": true}))
            }
            "filter.blur.blurMore" => {
                self.push_history("Blur More");
                if let Some(l) = self.doc.layers.get_mut(idx) {
                    if l.has_pixels { l.pixels = gaussian_blur(&l.pixels, 3); }
                }
                Ok(json!({"ok": true}))
            }
            // Image Mode & Bit Depth
            "image.mode.rgb" => { self.convert_mode(ColorMode::Rgb); Ok(json!({"mode": "RGB"})) }
            "image.mode.grayscale" => { self.convert_mode(ColorMode::Gray); Ok(json!({"mode": "Gray"})) }
            "image.mode.cmyk" => { self.convert_mode(ColorMode::Cmyk); Ok(json!({"mode": "CMYK"})) }
            "image.mode.lab" => { self.convert_mode(ColorMode::Lab); Ok(json!({"mode": "Lab"})) }
            "image.mode.indexed" => { self.convert_mode(ColorMode::Indexed); Ok(json!({"mode": "Indexed", "palette": self.indexed_palette.len()})) }
            "image.mode.bitmap" => { self.convert_mode(ColorMode::Bitmap); Ok(json!({"mode": "Bitmap"})) }
            "image.mode.8BitsPerChannel" => { self.set_bit_depth(BitDepth::U8); Ok(json!({"depth": "8"})) }
            "image.mode.16BitsPerChannel" => { self.set_bit_depth(BitDepth::U16); Ok(json!({"depth": "16"})) }
            "image.mode.32BitsPerChannel" => { self.set_bit_depth(BitDepth::F32); Ok(json!({"depth": "32F"})) }
            "image.adjustments.curvesSpline" => {
                self.apply_curves_lut_active();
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
            "layer.smartObjects.convertToSmartObject" => { self.convert_active_to_smart_object(); Ok(json!({"ok": true})) }
            "layer.smartObjects.rasterize" => { self.rasterize_active_smart_object(); Ok(json!({"ok": true})) }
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
                if let Some(vp) = self.paths.get_mut(self.active_path_idx) { vp.closed = !vp.closed; }
                Ok(json!({"ok": true}))
            }
            "paths.stroke" => {
                let r = params.get("radius").and_then(|v| v.as_u64()).unwrap_or(3) as u32;
                self.stroke_active_path(r);
                Ok(json!({"ok": true}))
            }
            "paths.fill" => { self.fill_active_path(); Ok(json!({"ok": true})) }
            "paths.makeSelection" => { self.active_path_to_selection(); Ok(json!({"ok": true})) }
            "channels.toggleVisibility" => {
                let ci = params.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                if ci < 4 { self.channel_vis[ci] = !self.channel_vis[ci]; self.solo_channel = None; }
                Ok(json!({"ok": true}))
            }
            "channels.solo" => {
                let ci = params.get("index").and_then(|v| v.as_i64()).unwrap_or(-1);
                self.solo_channel = if ci < 0 || ci >= 4 { None } else { Some(ci as usize) };
                Ok(json!({"ok": true}))
            }
            "presets.addSwatch" => {
                let name = params.get("name").and_then(|v| v.as_str()).map(String::from).unwrap_or_else(|| format!("#{:02X}{:02X}{:02X}", self.foreground.r, self.foreground.g, self.foreground.b));
                self.swatches.push((name, self.foreground));
                Ok(json!({"ok": true, "count": self.swatches.len()}))
            }
            "presets.applyGradient" => {
                let gi = params.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                self.apply_gradient_preset(gi);
                Ok(json!({"ok": true}))
            }
            "presets.fillPattern" => {
                let pi = params.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                self.apply_pattern_preset(pi);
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
            "filter.plugin.ortonGlow" => { self.apply_plugin_id("orton_glow"); Ok(json!({"ok": true})) }
            "filter.plugin.filmGrain" => { self.apply_plugin_id("film_grain"); Ok(json!({"ok": true})) }
            "filter.plugin.tealOrange" => { self.apply_plugin_id("teal_orange"); Ok(json!({"ok": true})) }
            "filter.plugin.duotone" => { self.apply_plugin_id("duotone_split"); Ok(json!({"ok": true})) }
            "filter.plugin.edgeSketch" => { self.apply_plugin_id("edge_sketch"); Ok(json!({"ok": true})) }
            "image.variables.define" => {
                let vn = params.get("name").and_then(|v| v.as_str()).unwrap_or("var1").to_string();
                let is_vis = params.get("visibility").and_then(|v| v.as_bool()).unwrap_or(false);
                if let Some(l) = self.doc.layers.get(idx) {
                    self.variables.push(TemplateVar { layer_id: l.id, var_name: vn, is_visibility: is_vis });
                }
                Ok(json!({"ok": true, "count": self.variables.len()}))
            }
            "image.variables.addDataSet" => {
                let name = params.get("name").and_then(|v| v.as_str()).map(String::from).unwrap_or_else(|| format!("Set {}", self.data_sets.len() + 1));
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
                if params.get("apply").and_then(|v| v.as_bool()).unwrap_or(false)
                    || params.get("mode").is_some()
                {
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
                                    quad.corners[i] = (
                                        xy[0].as_f64().unwrap_or(0.0) as f32,
                                        xy[1].as_f64().unwrap_or(0.0) as f32,
                                    );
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
                    if let Some(v) = params.get("exposure").and_then(|v| v.as_f64()) { p.exposure_ev = v as f32; }
                    if params.get("contrast").is_some() { p.contrast = get_i32("contrast", p.contrast); }
                    if params.get("highlights").is_some() { p.highlights = get_i32("highlights", p.highlights); }
                    if params.get("shadows").is_some() { p.shadows = get_i32("shadows", p.shadows); }
                    if params.get("temperature").is_some() { p.temperature = get_i32("temperature", p.temperature); }
                    if params.get("vibrance").is_some() { p.vibrance = get_i32("vibrance", p.vibrance); }
                    if params.get("saturation").is_some() { p.saturation = get_i32("saturation", p.saturation); }
                    if params.get("clarity").is_some() { p.clarity = get_i32("clarity", p.clarity); }
                    if params.get("dehaze").is_some() { p.dehaze = get_i32("dehaze", p.dehaze); }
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
                self.alpha_channels.push(crate::studio_pro3::AlphaChannel { name: nm.clone(), mask: m, visible: false, tint: Rgba8::new(235, 45, 75, 160) });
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
                    if l.has_mask { l.mask.invert(); self.dirty = true; }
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
                let rasters: Vec<Surface> = self.doc.layers.iter().filter(|l| l.flags.visible && l.has_pixels && l.kind == LayerKind::Raster).map(|l| l.pixels.clone_surface()).collect();
                let refs: Vec<&Surface> = rasters.iter().collect();
                let merged = crate::studio_pro3::hdr_exposure_merge(&refs, self.doc.w, self.doc.h);
                self.push_history("HDR Exposure Merge");
                self.replace_or_add_raster_pixels("HDR Merged", merged);
                Ok(json!({"ok": true, "layers": rasters.len()}))
            }
            "image.focusStack" => {
                let rasters: Vec<Surface> = self.doc.layers.iter().filter(|l| l.flags.visible && l.has_pixels && l.kind == LayerKind::Raster).map(|l| l.pixels.clone_surface()).collect();
                let refs: Vec<&Surface> = rasters.iter().collect();
                let stacked = crate::studio_pro3::focus_stack_merge(&refs, self.doc.w, self.doc.h);
                self.push_history("Focus Stack");
                self.replace_or_add_raster_pixels("Focus Stacked", stacked);
                Ok(json!({"ok": true, "layers": rasters.len()}))
            }
            "image.panoramaStitch" => {
                let rasters: Vec<Surface> = self.doc.layers.iter().filter(|l| l.flags.visible && l.has_pixels && l.kind == LayerKind::Raster).map(|l| l.pixels.clone_surface()).collect();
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
            "file.autosave" => {
                let p = self.configured_path(params, &self.autosave_path);
                let bin = crate::rt_core::format::encode_rcraft(&self.doc);
                let b = bin.len();
                let p = self.io.write(&p, &bin)?;
                Ok(json!({"ok": true, "path": p.display().to_string(), "bytes": b}))
            }
            // Studio v4: Restore Autosave, Timeline/GIF, 3D Studio, Local AI Studio, Shader VM, Print Queue, Pressure, Quick Select
            "file.restoreAutosave" => {
                let p = self.configured_path(params, &self.autosave_path);
                let restored = crate::rt_core::format::decode_rcraft(&self.io.read(&p)?).ok_or("Corrupt autosave")?;
                self.push_history("Restore Autosave");
                self.doc = restored;
                self.timeline = crate::studio_pro4::TimelineState::from_doc(&self.doc);
                self.dirty = true;
                Ok(json!({"ok": true, "path": p.display().to_string(), "w": self.doc.w, "h": self.doc.h}))
            }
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

    pub fn quick_select_at(&mut self, x: i32, y: i32, radius: u32, tol: u8, add: bool) {
        let flat = self.composite_rgba();
        if !self.doc.has_selection || self.doc.selection.w != self.doc.w || self.doc.selection.h != self.doc.h {
            self.doc.selection = Mask8::new(self.doc.w, self.doc.h, 0);
        }
        crate::studio_pro3::quick_select_stroke(&flat, &mut self.doc.selection, x, y, radius, tol, add);
        self.doc.has_selection = true;
        self.dirty = true;
    }

    pub fn active_or_composite_surface(&self) -> Surface {
        let idx = self.active_layer_idx();
        if let Some(l) = self.doc.layers.get(idx) {
            if l.has_pixels && l.kind == LayerKind::Raster {
                return l.pixels.clone_surface();
            }
        }
        self.composite_rgba()
    }

    pub fn replace_or_add_raster_pixels(&mut self, fallback_name: &str, surf: Surface) {
        let idx = self.active_layer_idx();
        if self.doc.layers.get(idx).map_or(false, |l| l.has_pixels && l.kind == LayerKind::Raster) {
            self.doc.layers[idx].pixels = surf;
            self.doc.layers[idx].offset_x = 0;
            self.doc.layers[idx].offset_y = 0;
        } else {
            let nid = self.doc.next_layer_id;
            let mut l = Layer::new_raster(nid, fallback_name.as_bytes(), 1, 1, Rgba8::transparent());
            l.pixels = surf;
            l.has_pixels = true;
            self.doc.add_layer(l);
        }
        self.dirty = true;
    }

    pub fn apply_content_aware_fill(&mut self, p: crate::studio_pro2::ContentAwareParams) {
        self.push_history("Content-Aware Fill");
        let w = self.doc.w;
        let h = self.doc.h;
        let mask = if self.doc.has_selection && self.doc.selection.w == w && self.doc.selection.h == h {
            self.doc.selection.clone_mask()
        } else {
            // Auto-select central 28% region when invoked directly without an active marquee
            let mut m = Mask8::new(w, h, 0);
            let x0 = (w as f32 * 0.36) as u32;
            let x1 = (w as f32 * 0.64) as u32;
            let y0 = (h as f32 * 0.36) as u32;
            let y1 = (h as f32 * 0.64) as u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    m.set(x, y, 255);
                }
            }
            m
        };
        let src = self.active_or_composite_surface();
        let filled = crate::studio_pro2::content_aware_fill(&src, &mask, p);
        if p.new_layer {
            let nid = self.doc.next_layer_id;
            let mut l = Layer::new_raster(nid, b"Content-Aware Fill", 1, 1, Rgba8::transparent());
            l.pixels = filled;
            l.has_pixels = true;
            self.doc.add_layer(l);
        } else {
            self.replace_or_add_raster_pixels("Content-Aware Fill", filled);
        }
        self.dirty = true;
    }

    pub fn new_action_set(&mut self, name: String) {
        self.action_sets.push(NamedAction { name, steps: Vec::new() });
        self.active_action_idx = self.action_sets.len().saturating_sub(1);
        self.action_step_cursor = 0;
    }

    pub fn delete_action_set(&mut self, idx: usize) {
        if idx < self.action_sets.len() {
            self.action_sets.remove(idx);
            if self.active_action_idx >= self.action_sets.len() {
                self.active_action_idx = self.action_sets.len().saturating_sub(1);
            }
            self.action_step_cursor = 0;
        }
    }

    pub fn duplicate_active_action(&mut self) {
        if let Some(a) = self.action_sets.get(self.active_action_idx).cloned() {
            self.action_sets.push(NamedAction {
                name: format!("{} Copy", a.name),
                steps: a.steps,
            });
            self.active_action_idx = self.action_sets.len().saturating_sub(1);
            self.action_step_cursor = 0;
        }
    }

    pub fn add_step_to_active_action(&mut self, cmd_id: String, params: Value) {
        if self.action_sets.is_empty() {
            self.new_action_set("Action 1".into());
        }
        if let Some(a) = self.action_sets.get_mut(self.active_action_idx) {
            a.steps.push(RecordedAction { id: cmd_id, params, enabled: true });
        }
    }

    pub fn toggle_action_step(&mut self, step_idx: usize) {
        if let Some(step) = self.action_sets.get_mut(self.active_action_idx).and_then(|a| a.steps.get_mut(step_idx)) {
            step.enabled = !step.enabled;
        }
    }

    pub fn move_action_step(&mut self, step_idx: usize, up: bool) {
        if let Some(a) = self.action_sets.get_mut(self.active_action_idx) {
            if up && step_idx > 0 && step_idx < a.steps.len() {
                a.steps.swap(step_idx, step_idx - 1);
            } else if !up && step_idx + 1 < a.steps.len() {
                a.steps.swap(step_idx, step_idx + 1);
            }
        }
    }

    pub fn delete_action_step(&mut self, step_idx: usize) {
        if let Some(a) = self.action_sets.get_mut(self.active_action_idx) {
            if step_idx < a.steps.len() {
                a.steps.remove(step_idx);
                if self.action_step_cursor >= a.steps.len() {
                    self.action_step_cursor = 0;
                }
            }
        }
    }

    pub fn play_action_set(&mut self, idx: usize) -> Result<usize, String> {
        let Some(act) = self.action_sets.get(idx).cloned() else {
            return Err("Action index out of range".into());
        };
        let was_rec = self.recording;
        self.recording = false;
        let mut ran = 0usize;
        for step in act.steps {
            if step.enabled && !step.id.starts_with("actions.") {
                self.dispatch(&step.id, &step.params)?;
                ran += 1;
            }
        }
        self.recording = was_rec;
        self.action_step_cursor = 0;
        Ok(ran)
    }

    pub fn step_active_action(&mut self) -> Result<Option<String>, String> {
        let Some(act) = self.action_sets.get(self.active_action_idx).cloned() else {
            return Ok(None);
        };
        if act.steps.is_empty() {
            return Ok(None);
        }
        let mut i = self.action_step_cursor % act.steps.len();
        for _ in 0..act.steps.len() {
            let st = &act.steps[i];
            i = (i + 1) % act.steps.len();
            if st.enabled && !st.id.starts_with("actions.") {
                let was_rec = self.recording;
                self.recording = false;
                self.dispatch(&st.id, &st.params)?;
                self.recording = was_rec;
                self.action_step_cursor = i;
                return Ok(Some(st.id.clone()));
            }
        }
        Ok(None)
    }

    pub fn export_actions_json(&self, path: &str) -> Result<usize, String> {
        let bytes = serde_json::to_vec_pretty(&self.action_sets).map_err(|e| e.to_string())?;
        self.io.write(path, &bytes)?;
        Ok(bytes.len())
    }

    pub fn import_actions_json(&mut self, path: &str) -> Result<usize, String> {
        let bytes = self.io.read(path)?;
        let parsed: Vec<NamedAction> = serde_json::from_slice(&bytes).map_err(|e| format!("Invalid actions JSON: {e}"))?;
        let n = parsed.len();
        if n > 0 {
            self.action_sets = parsed;
            self.active_action_idx = 0;
            self.action_step_cursor = 0;
        }
        Ok(n)
    }

    pub fn export_all_data_sets(&mut self, out_dir: impl AsRef<std::path::Path>) -> Result<Vec<String>, String> {
        let dir = self.io.create_dir_all(out_dir)?;
        let count = self.data_sets.len();
        if count == 0 {
            return Err("No Data Sets defined".into());
        }
        let saved_idx = self.active_data_set;
        let mut written = Vec::with_capacity(count);
        for i in 0..count {
            self.apply_data_set_idx(i);
            let raw_name = self.data_sets[i].name.clone();
            let slug: String = raw_name
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
                .collect();
            let path = dir.join(format!("{slug}.png"));
            let (path, _) = self.save_path(&path, &json!({}))?;
            written.push(path.to_string_lossy().into_owned());
        }
        self.apply_data_set_idx(saved_idx);
        Ok(written)
    }

    pub fn apply_lasso_selection(&mut self, pts: &[(f32, f32)]) {
        if pts.len() >= 3 {
            self.push_history("Lasso Select");
            self.doc.selection = crate::tools_ext::rasterize_polygon_mask(self.doc.w, self.doc.h, pts);
            self.doc.has_selection = true;
        }
    }

    pub fn magic_erase(&mut self, x: u32, y: u32, tolerance: u8, contiguous: bool) {
        self.push_history("Magic Eraser");
        let idx = self.active_layer_idx();
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels {
                crate::tools_ext::magic_eraser_flood(&mut l.pixels, x, y, tolerance, contiguous, has_sel, &sel);
                self.dirty = true;
            }
        }
    }

    pub fn clone_stamp(&mut self, src_snap: &Surface, x0: i32, y0: i32, x1: i32, y1: i32, sdx: i32, sdy: i32, radius: u32, opacity: u8) {
        let idx = self.active_layer_idx();
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels {
                crate::tools_ext::clone_stamp_segment(&mut l.pixels, src_snap, x0 - l.offset_x, y0 - l.offset_y, x1 - l.offset_x, y1 - l.offset_y, sdx, sdy, radius, opacity, has_sel, &sel);
                self.dirty = true;
            }
        }
    }

    pub fn retouch_stroke(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, mode: crate::tools_ext::RetouchMode, radius: u32, strength: u8) {
        let idx = self.active_layer_idx();
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels {
                crate::tools_ext::retouch_brush_segment(&mut l.pixels, x0 - l.offset_x, y0 - l.offset_y, x1 - l.offset_x, y1 - l.offset_y, mode, radius, strength, has_sel, &sel);
                self.dirty = true;
            }
        }
    }

    pub fn stroke_pen_path(&mut self, pts: &[(f32, f32)], closed: bool, radius: u32) {
        if pts.len() < 2 { return; }
        self.push_history("Stroke Path");
        let fg = self.foreground;
        let idx = self.active_layer_idx();
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels {
                crate::tools_ext::stroke_polygon_path(&mut l.pixels, pts, closed, fg, radius, has_sel, &sel);
                self.dirty = true;
            }
        }
    }

    pub fn fill_pen_path(&mut self, pts: &[(f32, f32)]) {
        if pts.len() < 3 { return; }
        self.push_history("Fill Path");
        let fg = self.foreground;
        let idx = self.active_layer_idx();
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels {
                crate::tools_ext::fill_polygon_path(&mut l.pixels, pts, fg, has_sel, &sel);
                self.dirty = true;
            }
        }
    }

    pub fn paint_quick_mask(&mut self, x: i32, y: i32, radius: u32, add: bool) {
        if !self.doc.has_selection {
            self.doc.selection = Mask8::new(self.doc.w, self.doc.h, 0);
            self.doc.has_selection = true;
        }
        let r = radius.max(1) as i32;
        let r2 = r * r;
        let val = if add { 255u8 } else { 0u8 };
        for dy in -r..=r {
            let py = y + dy;
            if py < 0 || py >= self.doc.selection.h as i32 { continue; }
            for dx in -r..=r {
                if dx * dx + dy * dy > r2 { continue; }
                let px = x + dx;
                if px < 0 || px >= self.doc.selection.w as i32 { continue; }
                self.doc.selection.set(px as u32, py as u32, val);
            }
        }
    }

    pub fn mode_badge(&self) -> String {
        format!("{}/{}", color_mode_label(self.color_mode), bit_depth_label(self.bit_depth))
    }

    pub fn convert_mode(&mut self, mode: ColorMode) {
        self.push_history(format!("Convert Mode: {}", color_mode_label(mode)));
        self.color_mode = mode;
        self.solo_channel = None;
        self.channel_vis = [true; 4];
        let mut pal = Vec::new();
        for l in &mut self.doc.layers {
            if l.has_pixels {
                let p = convert_surface_mode(&mut l.pixels, mode);
                if !p.is_empty() && pal.is_empty() {
                    pal = p;
                }
            }
        }
        self.indexed_palette = pal;
        self.dirty = true;
    }

    pub fn set_bit_depth(&mut self, depth: BitDepth) {
        self.push_history(format!("Bit Depth: {} bit", bit_depth_label(depth)));
        self.bit_depth = depth;
        if depth == BitDepth::U8 {
            self.hdr_buffers.clear();
        } else {
            for l in &self.doc.layers {
                if l.has_pixels {
                    self.hdr_buffers.insert(l.id, surface_to_hdr(&l.pixels));
                }
            }
        }
        self.dirty = true;
    }

    pub fn convert_active_to_smart_object(&mut self) {
        let idx = self.active_layer_idx();
        self.push_history("Convert to Smart Object");
        let flat_fallback = if self.doc.layers.get(idx).map(|l| l.has_pixels).unwrap_or(false) {
            self.doc.layers[idx].pixels.clone_surface()
        } else {
            self.composite_rgba()
        };
        if let Some(l) = self.doc.layers.get_mut(idx) {
            let so = SmartObjectData::from_surface(flat_fallback.clone_surface());
            l.kind = LayerKind::SmartObject;
            l.pixels = flat_fallback;
            l.has_pixels = true;
            self.smart_objects.insert(l.id, so);
            self.dirty = true;
        }
    }

    pub fn rasterize_active_smart_object(&mut self) {
        let idx = self.active_layer_idx();
        self.push_history("Rasterize Smart Object");
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if let Some(so) = self.smart_objects.remove(&l.id) {
                l.pixels = so.render();
                l.has_pixels = true;
            }
            l.kind = LayerKind::Raster;
            self.dirty = true;
        }
    }

    pub fn add_smart_filter(&mut self, fid: &str, param: i32) {
        let idx = self.active_layer_idx();
        if let Some(l) = self.doc.layers.get(idx) {
            if !self.smart_objects.contains_key(&l.id) {
                self.convert_active_to_smart_object();
            }
        }
        self.push_history(format!("Smart Filter: {fid}"));
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if let Some(so) = self.smart_objects.get_mut(&l.id) {
                so.filters.push(SmartFilterEntry { id: fid.to_string(), label: fid.to_string(), param, enabled: true });
                l.pixels = so.render();
                l.has_pixels = true;
                self.dirty = true;
            }
        }
    }

    pub fn toggle_smart_filter(&mut self, fidx: usize) {
        let idx = self.active_layer_idx();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if let Some(so) = self.smart_objects.get_mut(&l.id) {
                if let Some(f) = so.filters.get_mut(fidx) {
                    f.enabled = !f.enabled;
                    l.pixels = so.render();
                    self.dirty = true;
                }
            }
        }
    }

    pub fn remove_smart_filter(&mut self, fidx: usize) {
        let idx = self.active_layer_idx();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if let Some(so) = self.smart_objects.get_mut(&l.id) {
                if fidx < so.filters.len() {
                    so.filters.remove(fidx);
                    l.pixels = so.render();
                    self.dirty = true;
                }
            }
        }
    }

    pub fn reset_smart_transform(&mut self) {
        let idx = self.active_layer_idx();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if let Some(so) = self.smart_objects.get_mut(&l.id) {
                so.transform = TransformParams::default();
                l.pixels = so.render();
                self.dirty = true;
            }
        }
    }

    pub fn apply_transform_to_active(&mut self, tf: TransformParams) {
        self.push_history("Free Transform");
        let idx = self.active_layer_idx();
        let (dw, dh) = (self.doc.w, self.doc.h);
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if let Some(so) = self.smart_objects.get_mut(&l.id) {
                so.transform = tf;
                l.pixels = so.render();
            } else if l.has_pixels {
                l.pixels = apply_free_transform(&l.pixels, dw, dh, tf);
                l.offset_x = 0;
                l.offset_y = 0;
            }
            self.dirty = true;
        }
    }

    pub fn reorder_layer(&mut self, from: usize, to: usize) {
        let n = self.doc.layers.len();
        if from >= n || to >= n || from == to {
            return;
        }
        self.push_history("Reorder Layer");
        let layer = self.doc.layers.remove(from);
        let dst = to.min(self.doc.layers.len());
        self.doc.layers.insert(dst, layer);
        self.doc.active_layer = dst;
        self.dirty = true;
    }

    pub fn stroke_active_path(&mut self, radius: u32) {
        if let Some(vp) = self.paths.get(self.active_path_idx).cloned() {
            if vp.nodes.len() < 2 { return; }
            self.push_history("Stroke Bezier Path");
            let fg = self.foreground;
            let idx = self.active_layer_idx();
            let has_sel = self.doc.has_selection;
            let sel = self.doc.selection.clone_mask();
            if let Some(l) = self.doc.layers.get_mut(idx) {
                if l.has_pixels {
                    vp.stroke(&mut l.pixels, fg, radius, has_sel, &sel);
                    self.dirty = true;
                }
            }
        }
    }

    pub fn fill_active_path(&mut self) {
        if let Some(vp) = self.paths.get(self.active_path_idx).cloned() {
            if vp.nodes.len() < 3 { return; }
            self.push_history("Fill Bezier Path");
            let fg = self.foreground;
            let idx = self.active_layer_idx();
            let has_sel = self.doc.has_selection;
            let sel = self.doc.selection.clone_mask();
            if let Some(l) = self.doc.layers.get_mut(idx) {
                if l.has_pixels {
                    vp.fill(&mut l.pixels, fg, has_sel, &sel);
                    self.dirty = true;
                }
            }
        }
    }

    pub fn active_path_to_selection(&mut self) {
        if let Some(vp) = self.paths.get(self.active_path_idx).cloned() {
            if vp.nodes.len() < 3 { return; }
            self.push_history("Path to Selection");
            self.doc.selection = vp.to_mask(self.doc.w, self.doc.h);
            self.doc.has_selection = true;
        }
    }

    pub fn apply_gradient_preset(&mut self, gi: usize) {
        if let Some(g) = self.gradients.get(gi).cloned() {
            self.push_history(format!("Gradient: {}", g.name));
            let idx = self.active_layer_idx();
            if let Some(l) = self.doc.layers.get_mut(idx) {
                if l.has_pixels {
                    render_gradient_preset(&mut l.pixels, &g, true);
                    self.dirty = true;
                }
            }
        }
    }

    pub fn apply_pattern_preset(&mut self, pi: usize) {
        if let Some(pat) = self.patterns.get(pi).cloned() {
            self.push_history(format!("Pattern: {}", pat.name));
            let idx = self.active_layer_idx();
            if let Some(l) = self.doc.layers.get_mut(idx) {
                if l.has_pixels {
                    fill_pattern_surface(&mut l.pixels, &pat, 220);
                    self.dirty = true;
                }
            }
        }
    }

    pub fn apply_plugin_id(&mut self, plugin_id: &str) {
        if let Some(pl) = self.plugins.iter().find(|x| x.id == plugin_id).cloned() {
            self.push_history(format!("Plugin: {}", pl.name));
            let idx = self.active_layer_idx();
            if let Some(l) = self.doc.layers.get_mut(idx) {
                if l.has_pixels {
                    run_plugin(&mut l.pixels, &pl);
                    self.dirty = true;
                }
            }
        }
    }

    pub fn apply_curves_lut_active(&mut self) {
        let luts = [
            build_curves_lut(&self.curves_pts[0]),
            build_curves_lut(&self.curves_pts[1]),
            build_curves_lut(&self.curves_pts[2]),
            build_curves_lut(&self.curves_pts[3]),
        ];
        self.push_history("Curves Spline");
        let idx = self.active_layer_idx();
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels {
                apply_curves_luts(&mut l.pixels, &luts, has_sel, &sel);
                self.dirty = true;
            }
        }
    }

    pub fn apply_data_set_idx(&mut self, di: usize) {
        let Some(ds) = self.data_sets.get(di).cloned() else { return; };
        self.push_history(format!("Data Set: {}", ds.name));
        self.active_data_set = di;
        for tv in &self.variables {
            let Some(val) = ds.values.get(&tv.var_name) else { continue; };
            if let Some(li) = self.doc.find_layer_index(tv.layer_id) {
                if tv.is_visibility {
                    let vis = matches!(val.to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "show");
                    self.doc.layers[li].flags.visible = vis;
                } else if let Some(spec) = self.type_specs.get_mut(&tv.layer_id) {
                    spec.text = val.clone();
                    let sp = spec.clone();
                    let l = &mut self.doc.layers[li];
                    l.pixels = Surface::new(self.doc.w, self.doc.h, Rgba8::transparent());
                    rasterize_type_layer(&mut l.pixels, &sp);
                }
            }
        }
        self.dirty = true;
    }

    pub fn export_pdf_print(&self, out_path: &str) -> Result<usize, String> {
        let flat = self.composite_rgba();
        let mut cfg = self.print_settings.clone();
        cfg.out_path = out_path.to_string();
        let bytes = export_print_pdf(&flat, &cfg)?;
        self.io.write(out_path, &bytes)?;
        Ok(bytes.len())
    }

    pub fn spot_heal(&mut self, x: i32, y: i32, radius: u32) {
        let idx = self.active_layer_idx();
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels { spot_healing_stroke(&mut l.pixels, x - l.offset_x, y - l.offset_y, radius, has_sel, &sel); self.dirty = true; }
        }
    }

    pub fn healing_brush(&mut self, x: i32, y: i32, sdx: i32, sdy: i32, radius: u32) {
        let idx = self.active_layer_idx();
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels { healing_brush_stroke(&mut l.pixels, x - l.offset_x, y - l.offset_y, sdx, sdy, radius, has_sel, &sel); self.dirty = true; }
        }
    }

    pub fn patch_active_selection(&mut self, sdx: i32, sdy: i32) {
        self.push_history("Patch Tool");
        let idx = self.active_layer_idx();
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels { patch_selection(&mut l.pixels, has_sel, &sel, sdx, sdy); self.dirty = true; }
        }
    }

    pub fn red_eye(&mut self, x: i32, y: i32, radius: u32) {
        self.push_history("Red Eye Removal");
        let idx = self.active_layer_idx();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels { red_eye_remove(&mut l.pixels, x - l.offset_x, y - l.offset_y, radius, 65); self.dirty = true; }
        }
    }

    pub fn mixer_stroke(&mut self, ax: f32, ay: f32, bx: f32, by: f32, radius: u32) {
        let idx = self.active_layer_idx();
        let fg = self.foreground;
        let cfg = self.brush_dynamics;
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels {
                mixer_brush_stroke(&mut l.pixels, ax - l.offset_x as f32, ay - l.offset_y as f32, bx - l.offset_x as f32, by - l.offset_y as f32, radius, &mut self.mixer_reservoir, fg, cfg, has_sel, &sel);
                self.dirty = true;
            }
        }
    }

    pub fn art_history_stroke_seg(&mut self, ax: f32, ay: f32, bx: f32, by: f32, radius: u32, seed: u64) {
        let idx = self.active_layer_idx();
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        let snap = &self.art_history_snap;
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels {
                art_history_stroke(&mut l.pixels, snap, ax - l.offset_x as f32, ay - l.offset_y as f32, bx - l.offset_x as f32, by - l.offset_y as f32, radius, seed, has_sel, &sel);
                self.dirty = true;
            }
        }
    }

    pub fn color_replace_stroke(&mut self, x: i32, y: i32, radius: u32, tol: u8) {
        let idx = self.active_layer_idx();
        let fg = self.foreground;
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels {
                color_replacement_stroke(&mut l.pixels, x - l.offset_x, y - l.offset_y, radius, fg, tol, has_sel, &sel);
                self.dirty = true;
            }
        }
    }

    pub fn dynamic_brush_stroke(&mut self, ax: f32, ay: f32, bx: f32, by: f32, radius: u32, hardness: u8, opacity: u8, seed: u64) {
        let idx = self.active_layer_idx();
        let fg = self.foreground;
        let cfg = self.brush_dynamics;
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels {
                apply_dynamic_brush_segment(&mut l.pixels, ax - l.offset_x as f32, ay - l.offset_y as f32, bx - l.offset_x as f32, by - l.offset_y as f32, radius, hardness, opacity, fg, cfg, seed, has_sel, &sel);
                self.dirty = true;
            }
        }
    }

    pub fn magnetic_snap(&self, x: f32, y: f32) -> (f32, f32) {
        let flat = self.composite_rgba();
        magnetic_lasso_snap(&flat, x, y, 12)
    }

    fn apply_direct_adj(&mut self, label: &str, adj: AdjustmentParams) {
        self.push_history(label);
        let idx = self.active_layer_idx();
        let has_sel = self.doc.has_selection;
        let sel = self.doc.selection.clone_mask();
        if let Some(l) = self.doc.layers.get_mut(idx) {
            if l.has_pixels {
                apply_adjustment_surface(&mut l.pixels, adj, has_sel, &sel);
            }
        }
    }

    fn add_adj_layer(&mut self, label: &str, adj: AdjustmentParams) {
        self.push_history(format!("New {label} Layer"));
        let l = Layer::new_adjustment(self.doc.next_layer_id, label.as_bytes(), adj);
        self.doc.add_layer(l);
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
