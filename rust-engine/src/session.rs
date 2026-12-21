//! Studio Session, Command Registry (75+ PhotoCraft-compatible CommandIds),
//! rich procedural demo compositions, Actions recorder, clipboard, and Type Layer metadata.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::codecs_io::{ExportFormat, open_document_file, save_document_file};
use crate::rt_core::algo::{
    Histogram, add_noise, apply_adjustment_surface, compute_histogram, emboss_filter,
    find_edges_filter, gaussian_blur, high_pass, pixelate_mosaic, render_clouds, select_ellipse,
    select_magic_wand, select_rect, twirl_filter, unsharp_mask, vignette_filter,
};
use crate::rt_core::color::{BlendMode, Rgba8, lerp_u8};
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

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RecordedAction {
    pub id: String,
    pub params: Value,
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
}

impl StudioSession {
    pub fn new_blank(title: impl Into<String>, w: u32, h: u32, bg: Rgba8) -> Self {
        Self {
            doc: Document::new(w, h, bg),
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
            text: "Pure Rattle core · 63 AnTT proofs · Native Rune GPU".into(),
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

    pub fn composite_rgba(&self) -> Surface {
        composite_document(&self.doc)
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
        if self.recording && id != "edit.undo" && id != "edit.redo" {
            self.recorded_actions.push(RecordedAction {
                id: id.into(),
                params: params.clone(),
            });
        }
        let get_u32 = |k: &str, def: u32| params.get(k).and_then(|v| v.as_u64()).map_or(def, |v| v as u32);
        let get_i32 = |k: &str, def: i32| params.get(k).and_then(|v| v.as_i64()).map_or(def, |v| v as i32);
        let get_str = |k: &str| params.get(k).and_then(|v| v.as_str()).map(|s| s.to_string());
        let get_bool = |k: &str, def: bool| params.get(k).and_then(|v| v.as_bool()).unwrap_or(def);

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
                *self = Self::new_blank("Untitled.rcraft", w, h, bg);
                Ok(json!({"ok": true, "width": w, "height": h}))
            }
            "file.open" => {
                let p = PathBuf::from(get_str("path").ok_or("Missing `path`")?);
                let doc = open_document_file(&p)?;
                let title = p.file_name().and_then(|s| s.to_str()).unwrap_or("Opened").to_string();
                self.doc = doc;
                self.title = title;
                self.path = Some(p);
                self.dirty = false;
                self.past.clear();
                self.future.clear();
                self.type_specs.clear();
                self.history_labels = vec![format!("Open {}", self.title)];
                Ok(json!({"ok": true, "width": self.doc.w, "height": self.doc.h, "layers": self.doc.layers.len()}))
            }
            "file.save" | "file.export.exportAs" | "file.export.quickExportAsPng" | "file.export.exportPsd" => {
                let p_str = get_str("path").or_else(|| self.path.as_ref().map(|p| p.to_string_lossy().into_owned()))
                    .ok_or("Missing `path`")?;
                let q = get_u32("quality", 92).clamp(1, 100) as u8;
                let path = PathBuf::from(p_str);
                let bytes = save_document_file(&self.doc, &path, q)?;
                self.dirty = false;
                if id == "file.save" {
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
                let doc = open_document_file(&p)?;
                self.doc = doc;
                self.dirty = false;
                self.past.clear();
                self.future.clear();
                self.history_labels = vec![format!("Revert {}", self.title)];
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
            _ => Err(format!("Unknown command id: {id}")),
        }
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
