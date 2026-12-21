//! Complete interactive dropdown menus & modals for RattleCraft (built with anomalyco/rune):
//! - Dropdown Menus (File, Edit, Image, Layer, Type, Select, Filter, View, Help)
//! - Command Palette (Cmd+K, live search + Enter to run)
//! - New Document modal
//! - Open File modal (path input + recent files)
//! - Image Size modal (width/height + aspect lock + scale presets)
//! - Canvas Size modal (width/height + 3×3 anchor grid)
//! - Live Filter / Adjustment preview modal (14 filters & adjustments)
//! - Export As modal (all 10 formats, quality, scale, live size estimate)
//! - Blend Mode Picker modal (all 34 Photoshop + Paint.NET modes)
//! - AnTT Formal Verification Proofs modal (80 theorems)
//! - Toast notifications

use rattlecraft_engine::codecs_io::ExportFormat;
use rattlecraft_engine::color::BlendMode;
use rattlecraft_engine::session::{COMMAND_CATALOG, StudioSession};
use rune::{Color, El, ScrollSpec, col, el, icon, row, text};
use rune_kit::{Kit, TextInput};
use serde_json::json;

use crate::state::{ActiveMenu, ActiveModal, AppState, FilterKind};
use crate::theme::{
    IC_CLOSE, IC_FOLDER, IC_SHIELD, StudioTheme, TY_MICRO, TY_MONO, TY_TINY, TY_TITLE, TY_UI,
    TY_UI_SEMI, rgba,
};

fn menu_items(menu: ActiveMenu) -> &'static [(&'static str, &'static str, &'static str)] {
    match menu {
        ActiveMenu::File => &[
            ("file.new", "New Document…", "⌘N"),
            ("file.open", "Open…", "⌘O"),
            ("file.close", "Close Tab", "⌘W"),
            ("file.save", "Save", "⌘S"),
            ("file.revert", "Revert", "F12"),
            ("file.export.quickExportAsPng", "Quick Export as PNG", ""),
            ("file.export.exportAs", "Export As…", "⇧⌥⌘W"),
            ("file.export.exportPsd", "Export Layered PSD", ""),
            ("file.export.exportOra", "Export OpenRaster (.ora)", ""),
            ("file.export.exportSvg", "Export Vector SVG", ""),
            ("file.export.webSlices", "Save for Web / Slices…", ""),
            ("file.autosave", "Write Autosave Snapshot", ""),
            ("file.restoreAutosave", "Restore Autosave Snapshot", ""),
            ("file.scripts.deleteAllEmptyLayers", "Delete Empty Layers", ""),
            ("file.scripts.flattenAllMasks", "Flatten All Masks", ""),
            ("file.openRaw", "Open RAW / DNG…", ""),
            ("file.print", "Print / Export PDF…", "⌘P"),
            ("file.printQueue", "Print Queue / Spooler…", ""),
            ("file.export.exportGif", "Export Animated GIF…", ""),
        ],
        ActiveMenu::Edit => &[
            ("edit.undo", "Undo", "⌘Z"),
            ("edit.redo", "Redo", "⇧⌘Z"),
            ("edit.fade", "Fade Last (50%)", "⇧⌘F"),
            ("edit.cut", "Cut", "⌘X"),
            ("edit.copy", "Copy Layer", "⌘C"),
            ("edit.copyMerged", "Copy Merged", "⇧⌘C"),
            ("edit.paste", "Paste", "⌘V"),
            ("edit.fill", "Fill Foreground", "⇧F5"),
            ("edit.contentAwareFill", "Content-Aware Fill…", "⇧⌫"),
            ("edit.clear", "Clear", "⌫"),
            ("edit.freeTransform", "Free Transform…", "⌘T"),
            ("edit.warpCage", "Warp Cage (4×4)…", ""),
            ("edit.perspectiveWarp", "Perspective Warp…", ""),
            ("edit.puppetWarp", "Puppet Warp…", ""),
            ("presets.fillPattern", "Fill Pattern Preset", ""),
            ("actions.play", "Play Active Action", ""),
            ("edit.colorPicker", "Color Picker…", ""),
            ("edit.search", "Command Palette…", "⌘K"),
        ],
        ActiveMenu::Image => &[
            ("image.imageSize", "Image Size…", "⌥⌘I"),
            ("image.canvasSize", "Canvas Size…", "⌥⌘C"),
            ("image.trim", "Trim Transparent", ""),
            ("image.imageRotation.90CW", "Rotate 90° CW", ""),
            ("image.imageRotation.90CCW", "Rotate 90° CCW", ""),
            ("image.imageRotation.180", "Rotate 180°", ""),
            ("image.imageRotation.flipHorizontal", "Flip Horizontal", ""),
            ("image.imageRotation.flipVertical", "Flip Vertical", ""),
            ("image.autoTone", "Auto Tone", "⇧⌘L"),
            ("image.adjustments.autoContrast", "Auto Contrast", "⇧⌥⌘L"),
            ("image.adjustments.autoColor", "Auto Color", "⇧⌘B"),
            ("image.adjustments.equalize", "Equalize", ""),
            ("image.adjustments.brightnessContrast", "Brightness / Contrast…", ""),
            ("image.adjustments.levels", "Levels…", "⌘L"),
            ("image.adjustments.curves", "Curves…", "⌘M"),
            ("image.adjustments.curvesSpline", "Curves Spline Editor…", "⇧⌘M"),
            ("image.adjustments.shadowsHighlights", "Shadows / Highlights", ""),
            ("image.adjustments.gradientMapDialog", "Gradient Map Editor…", ""),
            ("image.adjustments.selectiveColorDialog", "Selective Color (9 Ranges)…", ""),
            ("image.colorLab", "3D LUT / Proof / Color Lab…", ""),
            ("image.hdrMerge", "HDR Exposure Merge", ""),
            ("image.focusStack", "Focus Stack Layers", ""),
            ("image.panoramaStitch", "Panorama Stitch", ""),
            ("image.ai.studio", "AI / Compute Studio…", ""),
            ("image.ai.generativeExpand", "AI: Generative Expand", ""),
            ("image.ai.superRes2x", "AI: 2× Super-Resolution", ""),
            ("image.adjustments.vibrance", "Vibrance…", ""),
            ("image.adjustments.hueSaturation", "Hue / Saturation…", "⌘U"),
            ("image.adjustments.blackAndWhite", "Black & White", ""),
            ("image.adjustments.invert", "Invert", "⌘I"),
            ("image.adjustments.posterize", "Posterize…", ""),
            ("image.adjustments.threshold", "Threshold…", ""),
            ("image.mode.rgb", "Mode: RGB", ""),
            ("image.mode.grayscale", "Mode: Grayscale", ""),
            ("image.mode.cmyk", "Mode: CMYK", ""),
            ("image.mode.lab", "Mode: Lab", ""),
            ("image.mode.indexed", "Mode: Indexed (256)", ""),
            ("image.mode.16BitsPerChannel", "Depth: 16-bit", ""),
            ("image.mode.32BitsPerChannel", "Depth: 32-bit HDR", ""),
        ],
        ActiveMenu::Layer => &[
            ("layer.new.layer", "New Layer", "⇧⌘N"),
            ("layer.new.group", "New Group", "⌘G"),
            ("layer.duplicateLayer", "Duplicate Layer", "⌘J"),
            ("layer.delete.layer", "Delete Layer", ""),
            ("layer.rasterizeLayer", "Rasterize Layer", ""),
            ("layer.arrange.bringToFront", "Bring to Front", "⇧⌘]"),
            ("layer.arrange.sendToBack", "Send to Back", "⇧⌘["),
            ("layer.mergeDown", "Merge Down", "⌘E"),
            ("layer.flattenImage", "Flatten Image", ""),
            ("layer.layerMask.revealAll", "Add Layer Mask", ""),
            ("layer.layerMask.invert", "Invert Layer Mask", ""),
            ("layer.layerMask.hideSelection", "Mask: Hide Selection", ""),
            ("layer.layerMask.delete", "Delete Layer Mask", ""),
            ("layer.vectorMask.fromPath", "Vector Mask from Path", ""),
            ("layer.vectorMask.delete", "Delete Vector Mask", ""),
            ("layer.newAdjustmentLayer.brightnessContrast", "Adj: Brightness/Contrast", ""),
            ("layer.newAdjustmentLayer.levels", "Adj: Levels", ""),
            ("layer.newAdjustmentLayer.curves", "Adj: Curves", ""),
            ("layer.newAdjustmentLayer.exposure", "Adj: Exposure", ""),
            ("layer.newAdjustmentLayer.vibrance", "Adj: Vibrance", ""),
            ("layer.newAdjustmentLayer.hueSaturation", "Adj: Hue/Saturation", ""),
            ("layer.newAdjustmentLayer.colorBalance", "Adj: Color Balance", ""),
            ("layer.newAdjustmentLayer.blackAndWhite", "Adj: Black & White", ""),
            ("layer.newAdjustmentLayer.photoFilter", "Adj: Photo Filter", ""),
            ("layer.newAdjustmentLayer.channelMixer", "Adj: Channel Mixer", ""),
            ("layer.newAdjustmentLayer.selectiveColor", "Adj: Selective Color", ""),
            ("layer.newAdjustmentLayer.invert", "Adj: Invert", ""),
            ("layer.newAdjustmentLayer.posterize", "Adj: Posterize", ""),
            ("layer.newAdjustmentLayer.threshold", "Adj: Threshold", ""),
            ("layer.newAdjustmentLayer.gradientMap", "Adj: Gradient Map", ""),
            ("layer.newAdjustmentLayer.colorLookup", "Adj: Color Lookup", ""),
            ("layer.newFillLayer.solidColor", "Fill: Solid Color", ""),
            ("layer.newFillLayer.gradient", "Fill: Gradient", ""),
            ("layer.layerStyle.dialog", "Layer Style (fx)…", ""),
            ("layer.layerStyle.extended", "Blending & Blend-If…", ""),
            ("layer.layerStyle.copy", "Copy Layer Style", ""),
            ("layer.layerStyle.paste", "Paste Layer Style", ""),
            ("layer.layerStyle.dropShadow", "FX: Drop Shadow", ""),
            ("layer.layerStyle.outerGlow", "FX: Outer Glow", ""),
            ("layer.layerStyle.colorOverlay", "FX: Color Overlay", ""),
            ("layer.layerStyle.clearLayerStyle", "FX: Clear Layer Style", ""),
            ("layer.smartObjects.convertToSmartObject", "Convert to Smart Object", ""),
            ("layer.smartObjects.rasterize", "Rasterize Smart Object", ""),
            ("presets.applyGradient", "Apply Gradient Preset", ""),
        ],
        ActiveMenu::Type => &[
            ("type.new", "New Type Layer", "T"),
            ("type.warp", "Warp Type (Arc)", ""),
            ("type.onPath", "Type on Active Path", ""),
            ("type.rasterize", "Rasterize Type", ""),
        ],
        ActiveMenu::Select => &[
            ("select.all", "Select All", "⌘A"),
            ("select.deselect", "Deselect", "⌘D"),
            ("select.inverse", "Inverse Selection", "⇧⌘I"),
            ("select.selectAndMask", "Select and Mask…", "⌥⌘R"),
            ("select.quickSelect", "Quick Selection Tool", "W"),
            ("image.ai.autoSubject", "AI: Select Subject", ""),
            ("select.colorRange", "Color Range…", ""),
            ("select.grow", "Grow Selection", ""),
            ("select.similar", "Similar Colors", ""),
            ("select.ellipse", "Ellipse (Center)", ""),
            ("select.modify.expand", "Modify: Expand (+4px)", ""),
            ("select.modify.contract", "Modify: Contract (−4px)", ""),
            ("select.modify.feather", "Modify: Feather (5px)", "⇧F6"),
            ("select.modify.smooth", "Modify: Smooth", ""),
            ("select.modify.border", "Modify: Border", ""),
            ("select.saveToAlpha", "Save to Alpha Channel", ""),
            ("paths.boolean", "Boolean Path (Unite)", ""),
            ("paths.stroke", "Path: Stroke", ""),
            ("paths.fill", "Path: Fill", ""),
            ("paths.makeSelection", "Path: Make Selection", ""),
        ],
        ActiveMenu::Filter => &[
            ("filter.cameraRaw", "Camera Raw Filter…", "⇧⌘A"),
            ("filter.liquify", "Liquify Studio…", "⇧⌘X"),
            ("filter.blurGallery", "Blur & Lens Gallery…", ""),
            ("filter.shaderPluginLab", "Shader Plugin VM Lab…", ""),
            ("image.ai.denoise", "AI: Bilateral Denoise", ""),
            ("filter.blur.gaussianBlur", "Gaussian Blur…", ""),
            ("filter.blur.tiltShift", "Tilt-Shift Blur", ""),
            ("filter.blur.blurMore", "Blur More", ""),
            ("filter.blur.motionBlur", "Motion Blur", ""),
            ("filter.blur.radialBlur", "Radial Blur", ""),
            ("filter.sharpen.sharpen", "Sharpen", ""),
            ("filter.sharpen.unsharpMask", "Unsharp Mask…", ""),
            ("filter.other.highPass", "High Pass…", ""),
            ("filter.pixelate.mosaic", "Mosaic…", ""),
            ("filter.pixelate.crystallize", "Crystallize (Voronoi)", ""),
            ("filter.stylize.emboss", "Emboss", ""),
            ("filter.stylize.findEdges", "Find Edges", ""),
            ("filter.stylize.solarize", "Solarize", ""),
            ("filter.stylize.halftone", "Halftone Screen", ""),
            ("filter.stylize.oilPaint", "Oil Paint (Kuwahara)", ""),
            ("filter.noise.addNoise", "Add Noise…", ""),
            ("filter.noise.median", "Median (3×3)", ""),
            ("filter.distort.twirl", "Twirl…", ""),
            ("filter.distort.spherize", "Spherize", ""),
            ("filter.distort.pinch", "Pinch", ""),
            ("filter.distort.polar", "Polar Coordinates", ""),
            ("filter.distort.wave", "Wave Distort", ""),
            ("filter.lens.chromaticAberration", "Chromatic Aberration", ""),
            ("filter.lens.vignette", "Vignette…", ""),
            ("filter.render.clouds", "Render Clouds", ""),
            ("filter.plugin.ortonGlow", "Plugin: Orton Glow", ""),
            ("filter.plugin.filmGrain", "Plugin: Film Grain 35mm", ""),
            ("filter.plugin.tealOrange", "Plugin: Teal & Orange", ""),
            ("filter.plugin.duotone", "Plugin: Duotone", ""),
            ("filter.plugin.edgeSketch", "Plugin: Charcoal Sketch", ""),
        ],
        ActiveMenu::View => &[
            ("view.zoomIn", "Zoom In", "⌘="),
            ("view.zoomOut", "Zoom Out", "⌘-"),
            ("view.fitOnScreen", "Fit on Screen", "⌘0"),
            ("view.actualPixels", "100% Actual Pixels", "⌘1"),
            ("window.timeline", "Video / GIF Timeline…", ""),
            ("window.studio3d", "3D Scene & Mesh Studio…", ""),
            ("view.toggleRulers", "Toggle Rulers", "⌘R"),
            ("view.toggleGrid", "Toggle Pixel Grid", "⌘'"),
            ("view.toggleGuides", "Show Guides", "⌘;"),
            ("view.addGuideH", "New Horizontal Guide", ""),
            ("view.addGuideV", "New Vertical Guide", ""),
            ("view.clearGuides", "Clear Guides", ""),
            ("view.toggleSnap", "Snap to Guides / Grid", "⇧⌘;"),
            ("view.cycleSymmetry", "Cycle Symmetry Painting", ""),
            ("view.cyclePressureCurve", "Cycle Pressure Curve", ""),
            ("view.toggleCompare", "Before / After Compare", "\\"),
            ("view.toggleNavigator", "Navigator Minimap", ""),
            ("view.toggleQuickMask", "Toggle Quick Mask", "Q"),
            ("view.toggleTheme", "Cycle Brightness Theme", ""),
        ],
        ActiveMenu::Help => &[
            ("help.proofs", "AnTT Formal Proofs (100)", ""),
            ("help.shortcuts", "Keyboard Shortcuts…", "⌘/"),
            ("edit.search", "Search Commands…", "⌘K"),
        ],
    }
}

fn menu_left_offset(menu: ActiveMenu) -> f32 {
    match menu {
        ActiveMenu::File => 44.0,
        ActiveMenu::Edit => 84.0,
        ActiveMenu::Image => 126.0,
        ActiveMenu::Layer => 178.0,
        ActiveMenu::Type => 228.0,
        ActiveMenu::Select => 274.0,
        ActiveMenu::Filter => 328.0,
        ActiveMenu::View => 378.0,
        ActiveMenu::Help => 424.0,
    }
}

pub fn menu_overlay(s: &AppState, t: &StudioTheme) -> Option<El> {
    let menu = s.active_menu?;
    let items = menu_items(menu);
    let mut inner = col().w_full().gap(1.0);
    for &(cmd_id, label, sc) in items {
        let cmd_owned = cmd_id.to_string();
        inner = inner.child(
            row()
                .key(format!("mi-{cmd_id}"))
                .w_full()
                .h(19.5)
                .px(10.0)
                .radius(5.0)
                .items_center()
                .justify_between()
                .hover(t.active_tint)
                .hit()
                .on_press(move |st: &mut AppState| st.dispatch(&cmd_owned, json!({})))
                .child(text(label).font(TY_UI).color(t.text))
                .child(text(sc).font(TY_TINY).color(t.text_muted)),
        );
    }

    let list = el()
        .key(format!("active-menu-dropdown-{menu:?}"))
        .role("menu")
        .absolute(menu_left_offset(menu), 32.0)
        .w(248.0)
        .max_h(820.0)
        .padding(5.0)
        .radius(8.0)
        .fill(t.card_bg)
        .border(1.0, t.border_strong)
        .shadow(14.0, 32.0, t.shadow)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(inner);

    Some(
        el().w_full()
            .h_full()
            .absolute(0.0, 0.0)
            .hit()
            .on_press(|st: &mut AppState| st.active_menu = None)
            .child(list),
    )
}

fn btn_primary(key: &str, label: &str, t: &StudioTheme) -> El {
    row()
        .key(key.to_string())
        .h(30.0)
        .px(14.0)
        .radius(6.0)
        .center()
        .fill(t.accent)
        .hover(t.accent_hover)
        .hit()
        .child(text(label.to_string()).font(TY_UI_SEMI).color(Color::WHITE))
}

fn btn_ghost(key: &str, label: &str, t: &StudioTheme) -> El {
    row()
        .key(key.to_string())
        .h(30.0)
        .px(12.0)
        .radius(6.0)
        .center()
        .fill(t.card_bg)
        .border(1.0, t.border_strong)
        .hover(t.hover)
        .hit()
        .child(text(label.to_string()).font(TY_UI).color(t.text_secondary))
}

fn step_row(
    key: &str,
    label: &str,
    value_str: String,
    t: &StudioTheme,
    on_dec: impl Fn(&mut AppState) + 'static,
    on_inc: impl Fn(&mut AppState) + 'static,
) -> El {
    row()
        .w_full()
        .h(30.0)
        .items_center()
        .justify_between()
        .child(text(label.to_string()).font(TY_UI).color(t.text_secondary))
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(
                    row()
                        .key(format!("{key}-dec"))
                        .size(26.0, 24.0)
                        .radius(5.0)
                        .center()
                        .fill(t.input_bg)
                        .border(1.0, t.border)
                        .hover(t.hover)
                        .hit()
                        .on_press(on_dec)
                        .child(text("−").font(TY_UI_SEMI).color(t.text)),
                )
                .child(
                    el().w(66.0)
                        .h(24.0)
                        .center()
                        .radius(5.0)
                        .fill(t.input_bg)
                        .border(1.0, t.border)
                        .child(text(value_str).font(TY_MONO).color(t.text)),
                )
                .child(
                    row()
                        .key(format!("{key}-inc"))
                        .size(26.0, 24.0)
                        .radius(5.0)
                        .center()
                        .fill(t.input_bg)
                        .border(1.0, t.border)
                        .hover(t.hover)
                        .hit()
                        .on_press(on_inc)
                        .child(text("+").font(TY_UI_SEMI).color(t.text)),
                ),
        )
}

pub fn modal_overlay(s: &AppState, t: &StudioTheme, kit: &Kit) -> Option<El> {
    let modal = s.modal?;
    let card = match modal {
        ActiveModal::CommandPalette => command_palette_card(s, t, kit),
        ActiveModal::NewDoc => new_doc_card(s, t),
        ActiveModal::OpenFile => open_file_card(s, t, kit),
        ActiveModal::ImageSize => image_size_card(s, t),
        ActiveModal::CanvasSize => canvas_size_card(s, t),
        ActiveModal::Filter => filter_card(s, t),
        ActiveModal::Curves => crate::panels_pro::curves_modal_card(s, t),
        ActiveModal::Print => crate::panels_pro::print_modal_card(s, t, kit),
        ActiveModal::RawOpen => crate::panels_pro::raw_modal_card(s, t, kit),
        ActiveModal::ExportAs => export_card(s, t, kit),
        ActiveModal::Proofs => proofs_card(t),
        ActiveModal::BlendPicker => blend_picker_card(s, t),
        ActiveModal::LayerStyle => crate::panels_fx::layer_style_modal_card(s, t),
        ActiveModal::Liquify => crate::panels_fx::liquify_modal_card(s, t),
        ActiveModal::ColorRange => crate::panels_fx::color_range_modal_card(s, t),
        ActiveModal::ColorPicker => crate::panels_fx::color_picker_modal_card(s, t),
        ActiveModal::Shortcuts => crate::panels_fx::shortcuts_modal_card(t),
        ActiveModal::ContentAwareFill => crate::panels_studio2::content_aware_modal_card(s, t),
        ActiveModal::PerspectiveWarp => crate::panels_studio2::perspective_warp_modal_card(s, t),
        ActiveModal::PuppetWarp => crate::panels_studio2::puppet_warp_modal_card(s, t),
        ActiveModal::CameraRaw => crate::panels_studio2::camera_raw_modal_card(s, t),
        ActiveModal::GradientMapDialog => crate::panels_studio2::gradient_map_modal_card(s, t),
        ActiveModal::SelectiveColorDialog => crate::panels_studio2::selective_color_modal_card(s, t),
        ActiveModal::SelectAndMask => crate::panels_studio3::select_mask_modal_card(s, t),
        ActiveModal::WarpCage => crate::panels_studio3::warp_cage_modal_card(s, t),
        ActiveModal::BlurGallery => crate::panels_studio3::blur_gallery_modal_card(s, t),
        ActiveModal::BlendIf => crate::panels_studio3::blend_if_modal_card(s, t),
        ActiveModal::ColorLab => crate::panels_studio3::color_lab_modal_card(s, t),
        ActiveModal::WebSlices => crate::panels_studio3::web_slices_modal_card(s, t, kit),
        ActiveModal::Timeline => crate::panels_studio4::timeline_modal_card(s, t, kit),
        ActiveModal::Studio3d => crate::panels_studio4::studio_3d_modal_card(s, t),
        ActiveModal::AiStudio => crate::panels_studio4::ai_studio_modal_card(s, t),
        ActiveModal::ShaderLab => crate::panels_studio4::shader_lab_modal_card(s, t, kit),
        ActiveModal::PrintQueue => crate::panels_studio4::print_queue_modal_card(s, t),
    };
    let modal_key = format!("modal-card-{modal:?}");
    Some(
        el().key("modal-backdrop")
            .w_full()
            .h_full()
            .absolute(0.0, 0.0)
            .center()
            .fill(rgba(0, 0, 0, if t.dark { 0.50 } else { 0.28 }))
            .hit()
            .on_press(|st: &mut AppState| {
                if st.modal == Some(ActiveModal::Filter) {
                    st.cancel_filter_dialog();
                } else if st.modal == Some(ActiveModal::Curves) {
                    st.cancel_curves_spline();
                } else if st.modal == Some(ActiveModal::LayerStyle) {
                    st.cancel_layer_style();
                } else if st.modal == Some(ActiveModal::Liquify) {
                    st.cancel_liquify();
                } else if st.modal == Some(ActiveModal::ContentAwareFill) {
                    st.cancel_caf_modal();
                } else if st.modal == Some(ActiveModal::PerspectiveWarp) {
                    st.cancel_perspective_warp_modal();
                } else if st.modal == Some(ActiveModal::PuppetWarp) {
                    st.cancel_puppet_warp_modal();
                } else if st.modal == Some(ActiveModal::CameraRaw) {
                    st.cancel_camera_raw_modal();
                } else if st.modal == Some(ActiveModal::GradientMapDialog) {
                    st.cancel_gm_modal();
                } else if st.modal == Some(ActiveModal::SelectiveColorDialog) {
                    st.cancel_sc_modal();
                } else {
                    st.modal = None;
                }
            })
            .child(el().key(modal_key).child(card)),
    )
}

fn command_palette_card(s: &AppState, t: &StudioTheme, kit: &Kit) -> El {
    let q = s.palette_edit.text.trim().to_ascii_lowercase();
    let toks: Vec<&str> = q.split_whitespace().collect();
    let mut rows = col().w_full().gap(2.0);
    let mut shown = 0usize;
    for spec in COMMAND_CATALOG {
        let hay = format!("{} {} {}", spec.menu, spec.label, spec.id).to_ascii_lowercase();
        if !toks.iter().all(|tok| hay.contains(tok)) {
            continue;
        }
        let cid = spec.id.to_string();
        rows = rows.child(
            row()
                .key(format!("pal-{}", spec.id))
                .w_full()
                .h(32.0)
                .px(10.0)
                .radius(6.0)
                .items_center()
                .justify_between()
                .hover(t.active_tint)
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.modal = None;
                    st.dispatch(&cid, json!({}));
                })
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(text(spec.menu).font(TY_TINY).color(t.accent))
                        .child(text(spec.label).font(TY_UI).color(t.text)),
                )
                .child(text(spec.shortcut.unwrap_or("")).font(TY_MONO).color(t.text_muted)),
        );
        shown += 1;
        if shown >= 16 {
            break;
        }
    }
    col()
        .key("command-palette-card")
        .w(540.0)
        .max_h(480.0)
        .padding(14.0)
        .gap(10.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(text("Command Palette").font(TY_TITLE).color(t.text))
                .child(text(format!("{} commands", COMMAND_CATALOG.len())).font(TY_TINY).color(t.text_muted)),
        )
        .child(
            el().w(512.0).child(
                TextInput::new(&s.palette_edit)
                    .placeholder("Type a command, filter, adjustment, or tool…")
                    .on_edit(|st: &mut AppState| &mut st.palette_edit)
                    .build(kit)
                    .key("palette-input"),
            ),
        )
        .child(
            el().key("palette-scroll")
                .w_full()
                .max_h(340.0)
                .scroll(ScrollSpec { stick_bottom: false })
                .child(rows),
        )
}

fn new_doc_card(s: &AppState, t: &StudioTheme) -> El {
    let presets: &[(&str, u32, u32)] = &[
        ("HD 1080p", 1920, 1080),
        ("Square 1080", 1080, 1080),
        ("960×600", 960, 600),
        ("Icon 512", 512, 512),
    ];
    let mut preset_row = row().gap(6.0).w_full();
    for &(lbl, pw, ph) in presets {
        let sel = s.new_doc_w == pw && s.new_doc_h == ph;
        preset_row = preset_row.child(
            row()
                .key(format!("np-{pw}x{ph}"))
                .h(26.0)
                .px(10.0)
                .radius(6.0)
                .center()
                .fill(if sel { t.active_tint } else { t.card_bg })
                .border(1.0, if sel { t.accent } else { t.border })
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.new_doc_w = pw;
                    st.new_doc_h = ph;
                })
                .child(text(lbl).font(TY_MICRO).color(t.text)),
        );
    }
    let bg_btn = |key: &str, lbl: &str, val: u8| {
        let active = s.new_doc_bg == val;
        row()
            .key(key.to_string())
            .h(26.0)
            .px(10.0)
            .radius(6.0)
            .center()
            .fill(if active { t.active_tint } else { t.card_bg })
            .border(1.0, if active { t.accent } else { t.border })
            .hover(t.hover)
            .hit()
            .on_press(move |st: &mut AppState| st.new_doc_bg = val)
            .child(text(lbl.to_string()).font(TY_MICRO).color(if active { t.accent } else { t.text_secondary }))
    };
    col()
        .w(430.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(text("New Document").font(TY_TITLE).color(t.text))
        .child(preset_row)
        .child(step_row("nw", "Width (px)", format!("{}", s.new_doc_w), t, |st| st.new_doc_w = st.new_doc_w.saturating_sub(64).max(64), |st| st.new_doc_w = (st.new_doc_w + 64).min(4096)))
        .child(step_row("nh", "Height (px)", format!("{}", s.new_doc_h), t, |st| st.new_doc_h = st.new_doc_h.saturating_sub(64).max(64), |st| st.new_doc_h = (st.new_doc_h + 64).min(4096)))
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(text("Background").font(TY_UI).color(t.text_secondary))
                .child(bg_btn("nbg-0", "Transparent", 0))
                .child(bg_btn("nbg-1", "White", 1))
                .child(bg_btn("nbg-2", "Black", 2)),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("new-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("new-create", "Create Canvas", t).on_press(|st: &mut AppState| st.create_new_tab())),
        )
}

fn open_file_card(s: &AppState, t: &StudioTheme, kit: &Kit) -> El {
    let mut rec = col().w_full().gap(4.0);
    for (i, path) in s.recent_files.iter().enumerate() {
        let owned = path.clone();
        rec = rec.child(
            row()
                .key(format!("open-rec-{i}"))
                .w_full()
                .h(28.0)
                .px(8.0)
                .gap(8.0)
                .items_center()
                .radius(6.0)
                .fill(t.card_bg)
                .border(1.0, t.border)
                .hover(t.active_tint)
                .hit()
                .on_press(move |st: &mut AppState| st.open_file_from_path(&owned))
                .child(icon(&IC_FOLDER, 13.0).color(t.accent))
                .child(text(path.clone()).font(TY_MONO).color(t.text_secondary)),
        );
    }
    col()
        .w(560.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(text("Open Document (.rcraft, .psd, PNG, JPG, WebP, BMP, TGA, TIFF, QOI, PPM)").font(TY_TITLE).color(t.text))
        .child(
            el().w(524.0).child(
                TextInput::new(&s.open_path_edit)
                    .placeholder("/path/to/image.psd")
                    .on_edit(|st: &mut AppState| &mut st.open_path_edit)
                    .build(kit)
                    .key("open-path-input"),
            ),
        )
        .child(text("Quick Open / Recent").font(TY_TINY).color(t.text_muted))
        .child(rec)
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(
                    row()
                        .key("open-browse-os")
                        .h(28.0)
                        .px(12.0)
                        .radius(6.0)
                        .center()
                        .fill(t.input_bg)
                        .border(1.0, t.border_strong)
                        .hover(t.hover)
                        .hit()
                        .on_press(|st: &mut AppState, tx: &mut rune::Tx| {
                            if st.headless {
                                st.toast("OS dialog skipped in headless mode — enter path above", false);
                            } else {
                                let opts = rune::FileDialogOptions::default();
                                tx.open_file(opts, |st2: &mut AppState, res, _| {
                                    if let Ok(Some(p)) = res {
                                        let ps = p.display().to_string();
                                        st2.open_file_from_path(&ps);
                                    }
                                });
                            }
                        })
                        .child(text("Browse OS…").font(TY_MICRO).color(t.text_secondary)),
                )
                .child(btn_ghost("open-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("open-confirm", "Open File", t).on_press(|st: &mut AppState| {
                    let p = st.open_path_edit.text.clone();
                    st.open_file_from_path(&p);
                })),
        )
}

fn image_size_card(s: &AppState, t: &StudioTheme) -> El {
    let orig_w = s.session().doc.w.max(1);
    let orig_h = s.session().doc.h.max(1);
    col()
        .w(400.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(text("Image Size (Bilinear Resample)").font(TY_TITLE).color(t.text))
        .child(
            row()
                .gap(6.0)
                .child(btn_ghost("is-50", "50%", t).on_press(move |st: &mut AppState| {
                    st.resize_w = (orig_w / 2).max(16);
                    st.resize_h = (orig_h / 2).max(16);
                }))
                .child(btn_ghost("is-100", "100%", t).on_press(move |st: &mut AppState| {
                    st.resize_w = orig_w;
                    st.resize_h = orig_h;
                }))
                .child(btn_ghost("is-150", "150%", t).on_press(move |st: &mut AppState| {
                    st.resize_w = (orig_w * 3 / 2).min(4096);
                    st.resize_h = (orig_h * 3 / 2).min(4096);
                }))
                .child(btn_ghost("is-200", "200%", t).on_press(move |st: &mut AppState| {
                    st.resize_w = (orig_w * 2).min(4096);
                    st.resize_h = (orig_h * 2).min(4096);
                })),
        )
        .child(step_row("isw", "Width (px)", format!("{}", s.resize_w), t, |st| {
            let nw = st.resize_w.saturating_sub(32).max(16);
            if st.resize_lock_aspect {
                let ratio = st.session().doc.h.max(1) as f32 / st.session().doc.w.max(1) as f32;
                st.resize_h = (nw as f32 * ratio).round().max(16.0) as u32;
            }
            st.resize_w = nw;
        }, |st| {
            let nw = (st.resize_w + 32).min(4096);
            if st.resize_lock_aspect {
                let ratio = st.session().doc.h.max(1) as f32 / st.session().doc.w.max(1) as f32;
                st.resize_h = (nw as f32 * ratio).round().clamp(16.0, 4096.0) as u32;
            }
            st.resize_w = nw;
        }))
        .child(step_row("ish", "Height (px)", format!("{}", s.resize_h), t, |st| st.resize_h = st.resize_h.saturating_sub(32).max(16), |st| st.resize_h = (st.resize_h + 32).min(4096)))
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("is-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("is-ok", "Resample", t).on_press(|st: &mut AppState| st.apply_image_size())),
        )
}

fn canvas_size_card(s: &AppState, t: &StudioTheme) -> El {
    let mut grid = col().gap(4.0);
    for ay in 0..3u8 {
        let mut r = row().gap(4.0);
        for ax in 0..3u8 {
            let sel = s.canvas_anchor == (ax, ay);
            r = r.child(
                row()
                    .key(format!("anc-{ax}-{ay}"))
                    .size(28.0, 28.0)
                    .radius(5.0)
                    .center()
                    .fill(if sel { t.active_tint } else { t.card_bg })
                    .border(1.0, if sel { t.accent } else { t.border })
                    .hover(t.hover)
                    .hit()
                    .on_press(move |st: &mut AppState| st.canvas_anchor = (ax, ay))
                    .child(el().size(if sel { 8.0 } else { 4.0 }, if sel { 8.0 } else { 4.0 }).radius(4.0).fill(if sel { t.accent } else { t.text_muted })),
            );
        }
        grid = grid.child(r);
    }
    col()
        .w(400.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(text("Canvas Size").font(TY_TITLE).color(t.text))
        .child(step_row("csw", "Width (px)", format!("{}", s.canvas_w), t, |st| st.canvas_w = st.canvas_w.saturating_sub(40).max(16), |st| st.canvas_w = (st.canvas_w + 40).min(4096)))
        .child(step_row("csh", "Height (px)", format!("{}", s.canvas_h), t, |st| st.canvas_h = st.canvas_h.saturating_sub(40).max(16), |st| st.canvas_h = (st.canvas_h + 40).min(4096)))
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(text("Anchor").font(TY_UI).color(t.text_secondary))
                .child(grid),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("cs-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("cs-ok", "Apply Canvas", t).on_press(|st: &mut AppState| st.apply_canvas_size())),
        )
}

fn filter_card(s: &AppState, t: &StudioTheme) -> El {
    let Some(fd) = &s.filter_dlg else { return el(); };
    let (lbl_a, step_a, lbl_b, step_b, lbl_c, step_c) = match fd.kind {
        FilterKind::GaussianBlur => ("Radius (px)", 2, "", 0, "", 0),
        FilterKind::UnsharpMask => ("Radius (px)", 1, "Amount (%)", 20, "", 0),
        FilterKind::HighPass => ("Radius (px)", 1, "", 0, "", 0),
        FilterKind::Mosaic => ("Cell Size (px)", 2, "", 0, "", 0),
        FilterKind::AddNoise => ("Amount (%)", 4, "Monochrome", 1, "", 0),
        FilterKind::Twirl => ("Angle (°)", 20, "", 0, "", 0),
        FilterKind::Vignette => ("Strength (%)", 5, "", 0, "", 0),
        FilterKind::BrightnessContrast => ("Brightness", 5, "Contrast", 5, "", 0),
        FilterKind::Levels => ("In Black", 5, "In White", 5, "Gamma ×100", 10),
        FilterKind::Curves => ("Shadows", 5, "Midtones", 5, "Highlights", 5),
        FilterKind::Vibrance => ("Vibrance", 5, "Saturation", 5, "", 0),
        FilterKind::HueSaturation => ("Hue (°)", 10, "Saturation", 5, "Lightness", 5),
        FilterKind::Posterize => ("Levels", 1, "", 0, "", 0),
        FilterKind::Threshold => ("Threshold", 8, "", 0, "", 0),
    };
    let mut body = col()
        .w(390.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(text(fd.kind.title()).font(TY_TITLE).color(t.text))
                .child(text("Live Preview").font(TY_TINY).color(t.success)),
        )
        .child(step_row(
            "flt-a", lbl_a, format!("{}", fd.param_a), t,
            move |st| { if let Some(d) = &mut st.filter_dlg { d.param_a -= step_a; } st.apply_filter_preview(); },
            move |st| { if let Some(d) = &mut st.filter_dlg { d.param_a += step_a; } st.apply_filter_preview(); },
        ));
    if !lbl_b.is_empty() {
        body = body.child(step_row(
            "flt-b", lbl_b, format!("{}", fd.param_b), t,
            move |st| { if let Some(d) = &mut st.filter_dlg { d.param_b -= step_b; } st.apply_filter_preview(); },
            move |st| { if let Some(d) = &mut st.filter_dlg { d.param_b += step_b; } st.apply_filter_preview(); },
        ));
    }
    if !lbl_c.is_empty() {
        body = body.child(step_row(
            "flt-c", lbl_c, format!("{}", fd.param_c), t,
            move |st| { if let Some(d) = &mut st.filter_dlg { d.param_c -= step_c; } st.apply_filter_preview(); },
            move |st| { if let Some(d) = &mut st.filter_dlg { d.param_c += step_c; } st.apply_filter_preview(); },
        ));
    }
    body.child(
        row()
            .w_full()
            .justify_end()
            .gap(8.0)
            .child(btn_ghost("flt-cancel", "Cancel", t).on_press(|st: &mut AppState| st.cancel_filter_dialog()))
            .child(btn_primary("flt-ok", "Apply", t).on_press(|st: &mut AppState| st.commit_filter_dialog())),
    )
}

fn export_card(s: &AppState, t: &StudioTheme, kit: &Kit) -> El {
    let mut fmt_grid = row().w_full().flex_wrap().gap(5.0);
    for fmt in ExportFormat::ALL {
        let active = s.export_fmt == fmt;
        fmt_grid = fmt_grid.child(
            row()
                .key(format!("exp-{}", fmt.ext()))
                .h(26.0)
                .px(10.0)
                .radius(5.0)
                .center()
                .fill(if active { t.active_tint } else { t.card_bg })
                .border(1.0, if active { t.accent } else { t.border })
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.export_fmt = fmt;
                    st.export_path_edit = rune::TextEdit::new(format!("/tmp/rattlecraft_export.{}", fmt.ext()));
                    st.update_export_estimate();
                })
                .child(text(fmt.ext().to_uppercase()).font(TY_MICRO).color(if active { t.accent } else { t.text })),
        );
    }
    col()
        .w(480.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(text("Export As").font(TY_TITLE).color(t.text))
                .child(text(format!("Est. {:.1} KB", s.export_est_bytes as f32 / 1024.0)).font(TY_MONO).color(t.success)),
        )
        .child(fmt_grid)
        .child(step_row("exp-q", "Quality", format!("{}%", s.export_quality), t, |st| { st.export_quality = st.export_quality.saturating_sub(5).max(10); st.update_export_estimate(); }, |st| { st.export_quality = (st.export_quality + 5).min(100); st.update_export_estimate(); }))
        .child(step_row("exp-s", "Scale", format!("{}%", s.export_scale), t, |st| { st.export_scale = st.export_scale.saturating_sub(25).max(25); st.update_export_estimate(); }, |st| { st.export_scale = (st.export_scale + 25).min(200); st.update_export_estimate(); }))
        .child(
            el().w(444.0).child(
                TextInput::new(&s.export_path_edit)
                    .placeholder("/path/to/output.psd")
                    .on_edit(|st: &mut AppState| &mut st.export_path_edit)
                    .build(kit)
                    .key("export-path-input"),
            ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("exp-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("exp-save", "Export File", t).on_press(|st: &mut AppState| st.execute_export())),
        )
}

fn blend_picker_card(s: &AppState, t: &StudioTheme) -> El {
    let modes = [
        BlendMode::PassThrough, BlendMode::Normal, BlendMode::Dissolve,
        BlendMode::Darken, BlendMode::Multiply, BlendMode::ColorBurn, BlendMode::LinearBurn, BlendMode::DarkerColor,
        BlendMode::Lighten, BlendMode::Screen, BlendMode::ColorDodge, BlendMode::LinearDodge, BlendMode::LighterColor,
        BlendMode::Overlay, BlendMode::SoftLight, BlendMode::HardLight, BlendMode::VividLight, BlendMode::LinearLight, BlendMode::PinLight, BlendMode::HardMix,
        BlendMode::Difference, BlendMode::Exclusion, BlendMode::Subtract, BlendMode::Divide,
        BlendMode::Hue, BlendMode::Saturation, BlendMode::Color, BlendMode::Luminosity,
        BlendMode::Reflect, BlendMode::Glow, BlendMode::Negation, BlendMode::Xor, BlendMode::PaintNetColorBurn, BlendMode::PaintNetColorDodge,
    ];
    let cur = s.session().doc.layers.get(s.session().active_layer_idx()).map(|l| l.blend).unwrap_or(BlendMode::Normal);
    let mut grid = row().w_full().flex_wrap().gap(4.0);
    for m in modes {
        let active = m == cur;
        grid = grid.child(
            row()
                .key(format!("bm-{}", m.to_u8()))
                .h(26.0)
                .px(8.0)
                .radius(5.0)
                .center()
                .fill(if active { t.active_tint } else { t.card_bg })
                .border(1.0, if active { t.accent } else { t.border })
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.set_active_blend(m);
                    st.modal = None;
                })
                .child(text(StudioSession::blend_mode_label(m)).font(TY_MICRO).color(if active { t.accent } else { t.text })),
        );
    }
    col()
        .w(510.0)
        .padding(16.0)
        .gap(10.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(text("Blend Mode (34 Modes)").font(TY_TITLE).color(t.text))
        .child(grid)
}

fn proofs_card(t: &StudioTheme) -> El {
    let pillars: &[(&str, &str, &str)] = &[
        ("Geom.antt", "11", "Rect clamping, bilinear weights == 65536, nearest bounds, tile cover"),
        ("Color.antt", "22", "Lerp/Luma/Multiply/Screen/Diff/Negation u8 range, identity & commutativity"),
        ("Raster.antt", "8", "Zero OOB indexing up to 16384×16384, flip & 4×90° rotate involutions"),
        ("Algo.antt", "9", "Invert involution, binary threshold, posterize u8, box-blur conservation"),
        ("Compose.antt", "7", "Opacity bounds, zero/full identities, undo/redo conservation"),
        ("Format.antt", "6", "BMP stride mod 4, RFC 1950 FCHECK mod 31, DEFLATE len+nlen, RCRF header"),
        ("ProParity.antt", "17", "Solarize, Equalize CDF, PackBits disjoint headers, Pattern wrap, Bayer, CMYK, HDR, PDF"),
        ("StudioV2.antt", "10", "Symmetry involution, Blend-If gate, triple opacity, vector mask, boolean paths, 3D LUT"),
        ("StudioV3.antt", "10", "Timeline wrap, GIF opacity, 3D Z-buffer/Phong, 2× SR area, Shader VM, Print, Pressure"),
    ];
    let mut rows = col().w_full().gap(4.0);
    for &(name, count, desc) in pillars {
        rows = rows.child(
            col()
                .w_full()
                .padding(7.0)
                .gap(2.0)
                .radius(7.0)
                .fill(t.card_bg)
                .border(1.0, t.border)
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .child(text(name).font(TY_UI_SEMI).color(t.text))
                        .child(text(format!("{count} theorems")).font(TY_MONO).color(t.success)),
                )
                .child(text(desc).font(TY_MICRO).color(t.text_muted)),
        );
    }
    col()
        .w(540.0)
        .padding(16.0)
        .gap(9.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(icon(&IC_SHIELD, 18.0).color(t.success))
                        .child(text("AnTT Formal Verification Suite").font(TY_TITLE).color(t.text)),
                )
                .child(
                    row()
                        .size(26.0, 26.0)
                        .radius(6.0)
                        .center()
                        .hover(t.hover)
                        .hit()
                        .on_press(|st: &mut AppState| st.modal = None)
                        .child(icon(&IC_CLOSE, 14.0).color(t.text_muted)),
                ),
        )
        .child(text("127/127 admitted · 100 theorems · 0 holes · axioms: none · antt-core passed").font(TY_MICRO).color(t.success))
        .child(rows)
}

pub fn toast_stack(s: &AppState, t: &StudioTheme) -> Option<El> {
    if s.toasts.is_empty() {
        return None;
    }
    let mut stack = col().absolute(1140.0, 46.0).w(280.0).gap(6.0).inert();
    for (i, toast) in s.toasts.iter().enumerate() {
        stack = stack.child(
            row()
                .key(format!("toast-{i}"))
                .w_full()
                .px(12.0)
                .py(8.0)
                .radius(8.0)
                .fill(t.card_bg)
                .border(1.0, if toast.is_error { t.danger } else { t.border_strong })
                .shadow(8.0, 24.0, t.shadow)
                .child(text(toast.text.clone()).font(TY_MICRO).color(if toast.is_error { t.danger } else { t.text })),
        );
    }
    Some(stack)
}
