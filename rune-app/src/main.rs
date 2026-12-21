//! RattleCraft — Full-fledged native GPU photo editor built with `anomalyco/rune`
//! (Rune by OpenCode) over our formally verified Anthropic Rattle core.

#![forbid(unsafe_code)]

mod overlays;
mod panels_fx;
mod panels_pro;
mod panels_studio2;
mod panels_studio3;
mod panels_studio4;
mod state;
mod theme;
mod view;

use rattlecraft_engine::session::COMMAND_CATALOG;
use rune::{App, AppSpec, ColorScheme, Key, KeyEvent, Tx};
use serde_json::json;

use crate::state::{ActiveMenu, ActiveModal, AppState, FilterKind, RightTab, Tool};
use crate::theme::StudioPalette;

fn first_palette_match(query: &str) -> Option<&'static str> {
    let q = query.trim().to_ascii_lowercase();
    let toks: Vec<&str> = q.split_whitespace().collect();
    for spec in COMMAND_CATALOG {
        let hay = format!("{} {} {}", spec.menu, spec.label, spec.id).to_ascii_lowercase();
        if toks.iter().all(|tok| hay.contains(tok)) {
            return Some(spec.id);
        }
    }
    None
}

fn on_key(s: &mut AppState, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    match &ev.key {
        Key::Escape => {
            if s.modal == Some(ActiveModal::Filter) {
                s.cancel_filter_dialog();
            } else if s.modal == Some(ActiveModal::Curves) {
                s.cancel_curves_spline();
            } else if s.modal == Some(ActiveModal::LayerStyle) {
                s.cancel_layer_style();
            } else if s.modal == Some(ActiveModal::Liquify) {
                s.cancel_liquify();
            } else if s.modal == Some(ActiveModal::ContentAwareFill) {
                s.cancel_caf_modal();
            } else if s.modal == Some(ActiveModal::PerspectiveWarp) {
                s.cancel_perspective_warp_modal();
            } else if s.modal == Some(ActiveModal::PuppetWarp) {
                s.cancel_puppet_warp_modal();
            } else if s.modal == Some(ActiveModal::CameraRaw) {
                s.cancel_camera_raw_modal();
            } else if s.modal == Some(ActiveModal::GradientMapDialog) {
                s.cancel_gm_modal();
            } else if s.modal == Some(ActiveModal::SelectiveColorDialog) {
                s.cancel_sc_modal();
            } else if s.tool == Tool::FreeTransform {
                s.cancel_free_transform();
            } else if s.inline_type_active {
                s.inline_type_active = false;
                s.inline_type_id = None;
            } else {
                s.modal = None;
                s.active_menu = None;
            }
            true
        }
        Key::Backspace if s.inline_type_active && s.modal.is_none() => {
            if let Some(tid) = s.inline_type_id {
                if let Some(sp) = s.session_mut().type_specs.get_mut(&tid) {
                    sp.text.pop();
                    s.session_mut().rerasterize_type_layer(tid);
                    s.recomposite();
                }
            }
            true
        }
        Key::Text(ch) if s.inline_type_active && s.modal.is_none() && !ev.mods.cmd && !ev.mods.ctrl => {
            if let Some(tid) = s.inline_type_id {
                if let Some(sp) = s.session_mut().type_specs.get_mut(&tid) {
                    sp.text.push_str(ch);
                    s.session_mut().rerasterize_type_layer(tid);
                    s.recomposite();
                }
            }
            true
        }
        Key::Enter => match s.modal {
            Some(ActiveModal::CommandPalette) => {
                let q = s.palette_edit.text.clone();
                if let Some(cid) = first_palette_match(&q) {
                    s.modal = None;
                    s.dispatch(cid, json!({}));
                    return true;
                }
                false
            }
            Some(ActiveModal::OpenFile) => {
                let p = s.open_path_edit.text.clone();
                s.open_file_from_path(&p);
                true
            }
            Some(ActiveModal::ExportAs) => {
                s.execute_export();
                true
            }
            Some(ActiveModal::Filter) => {
                s.commit_filter_dialog();
                true
            }
            Some(ActiveModal::ImageSize) => {
                s.apply_image_size();
                true
            }
            Some(ActiveModal::CanvasSize) => {
                s.apply_canvas_size();
                true
            }
            Some(ActiveModal::NewDoc) => {
                s.create_new_tab();
                true
            }
            _ => false,
        },
        Key::Command('k') => {
            s.dispatch("edit.search", json!({}));
            true
        }
        Key::Command('t') => {
            s.dispatch("edit.freeTransform", json!({}));
            true
        }
        Key::Command('p') => {
            s.dispatch("file.print", json!({}));
            true
        }
        Key::Command('x') if ev.mods.shift => {
            s.dispatch("filter.liquify", json!({}));
            true
        }
        Key::Command(';') => {
            if ev.mods.shift {
                s.dispatch("view.toggleSnap", json!({}));
            } else {
                s.dispatch("view.toggleGuides", json!({}));
            }
            true
        }
        Key::Command('/') => {
            s.dispatch("help.shortcuts", json!({}));
            true
        }
        Key::Text(ch) if ch == "\\" && s.modal.is_none() && !s.inline_type_active && !ev.mods.cmd && !ev.mods.ctrl => {
            s.dispatch("view.toggleCompare", json!({}));
            true
        }
        Key::Command('z') => {
            if ev.mods.shift {
                s.dispatch("edit.redo", json!({}));
            } else {
                s.dispatch("edit.undo", json!({}));
            }
            true
        }
        Key::Command('n') => {
            s.dispatch("file.new", json!({}));
            true
        }
        Key::Command('o') => {
            s.dispatch("file.open", json!({}));
            true
        }
        Key::Command('s') => {
            s.dispatch("file.save", json!({}));
            true
        }
        Key::Command('w') => {
            s.dispatch("file.close", json!({}));
            true
        }
        Key::Command('j') => {
            s.dispatch("layer.duplicateLayer", json!({}));
            true
        }
        Key::Command('e') => {
            s.dispatch("layer.mergeDown", json!({}));
            true
        }
        Key::Command('i') => {
            s.dispatch("image.adjustments.invert", json!({}));
            true
        }
        Key::Command('d') => {
            s.dispatch("select.deselect", json!({}));
            true
        }
        Key::Backspace if ev.mods.shift && s.modal.is_none() && !s.inline_type_active => {
            s.dispatch("edit.contentAwareFill", json!({}));
            true
        }
        Key::Command('a') => {
            if ev.mods.shift {
                s.dispatch("filter.cameraRaw", json!({}));
            } else {
                s.dispatch("select.all", json!({}));
            }
            true
        }
        Key::Command('r') => {
            if ev.mods.alt {
                s.dispatch("select.selectAndMask", json!({}));
            } else {
                s.dispatch("view.toggleRulers", json!({}));
            }
            true
        }
        Key::Command('\'') => {
            s.dispatch("view.toggleGrid", json!({}));
            true
        }
        Key::Command('0') => {
            s.dispatch("view.fitOnScreen", json!({}));
            true
        }
        Key::Command('1') => {
            s.dispatch("view.actualPixels", json!({}));
            true
        }
        Key::Command('=') => {
            s.dispatch("view.zoomIn", json!({}));
            true
        }
        Key::Command('-') => {
            s.dispatch("view.zoomOut", json!({}));
            true
        }
        Key::Text(ch) if !ev.mods.cmd && !ev.mods.ctrl && s.modal.is_none() => match ch.as_str() {
            "v" | "V" => { s.tool = Tool::Move; true }
            "m" | "M" => { s.tool = if s.tool == Tool::MarqueeRect { Tool::MarqueeEllipse } else { Tool::MarqueeRect }; true }
            "l" | "L" => { s.tool = if s.tool == Tool::Lasso { Tool::MagneticLasso } else { Tool::Lasso }; true }
            "j" | "J" => { s.tool = match s.tool { Tool::SpotHealing => Tool::HealingBrush, Tool::HealingBrush => Tool::PatchTool, Tool::PatchTool => Tool::RedEye, _ => Tool::SpotHealing }; true }
            "y" | "Y" => { s.tool = Tool::ArtHistory; true }
            "w" | "W" => {
                s.tool = if s.tool == Tool::MagicWand { Tool::QuickSelect } else { Tool::MagicWand };
                true
            }
            "c" | "C" => { s.tool = Tool::Crop; true }
            "i" | "I" => { s.tool = if s.tool == Tool::Eyedropper { Tool::Ruler } else { Tool::Eyedropper }; true }
            "b" | "B" => { s.tool = match s.tool { Tool::Brush => Tool::MixerBrush, Tool::MixerBrush => Tool::ColorReplace, _ => Tool::Brush }; true }
            "n" | "N" => { s.tool = Tool::Pencil; true }
            "s" | "S" => { s.tool = Tool::CloneStamp; true }
            "e" | "E" => { s.tool = if s.tool == Tool::Eraser { Tool::MagicEraser } else { Tool::Eraser }; true }
            "r" | "R" => {
                s.tool = match s.tool {
                    Tool::BlurTool => Tool::SharpenTool,
                    Tool::SharpenTool => Tool::Smudge,
                    _ => Tool::BlurTool,
                };
                true
            }
            "o" | "O" => {
                s.tool = match s.tool {
                    Tool::Dodge => Tool::Burn,
                    Tool::Burn => Tool::Sponge,
                    _ => Tool::Dodge,
                };
                true
            }
            "g" | "G" => { s.tool = if s.tool == Tool::Gradient { Tool::Bucket } else { Tool::Gradient }; true }
            "p" | "P" => { s.tool = Tool::Pen; true }
            "u" | "U" => { s.tool = Tool::Shape; true }
            "t" | "T" => { s.tool = Tool::Type; true }
            "h" | "H" => { s.tool = Tool::Hand; true }
            "z" | "Z" => { s.tool = Tool::Zoom; true }
            "q" | "Q" => { s.dispatch("view.toggleQuickMask", json!({})); true }
            "x" | "X" => { s.swap_fg_bg(); true }
            "d" | "D" => { s.reset_fg_bg(); true }
            _ => false,
        },
        _ => false,
    }
}

fn init_app() -> AppState {
    AppState::new(rune::is_headless())
}

fn main() {
    rune::set_app_id("dev.rattlecraft.studio");

    let spec = AppSpec::<AppState> {
        min_size: Some((1080.0, 680.0)),
        on_key: Some(on_key),
        scenes: &[
            ("default", |_: &mut AppState| {}),
            ("histogram", |s: &mut AppState| {
                s.right_tab = RightTab::Histogram;
            }),
            ("color", |s: &mut AppState| {
                s.right_tab = RightTab::Color;
            }),
            ("props_adj", |s: &mut AppState| {
                s.select_layer(8);
                s.right_tab = RightTab::Props;
            }),
            ("props_type", |s: &mut AppState| {
                let lid = s.session_mut().add_type_layer("Alpine Glow".into(), 90, 90, 56.0);
                if let Some(idx) = s.session().doc.find_layer_index(lid) {
                    s.select_layer(idx);
                }
                s.right_tab = RightTab::Props;
                s.recomposite();
            }),
            ("props_shape", |s: &mut AppState| {
                s.select_layer(2);
                s.right_tab = RightTab::Props;
            }),
            ("filter", |s: &mut AppState| {
                s.right_tab = RightTab::Histogram;
                s.open_filter_dialog(FilterKind::Twirl, 160, 0, 0);
            }),
            ("palette", |s: &mut AppState| {
                s.modal = Some(ActiveModal::CommandPalette);
            }),
            ("export", |s: &mut AppState| {
                s.update_export_estimate();
                s.modal = Some(ActiveModal::ExportAs);
            }),
            ("open_file", |s: &mut AppState| {
                s.modal = Some(ActiveModal::OpenFile);
            }),
            ("image_size", |s: &mut AppState| {
                s.dispatch("image.imageSize", json!({}));
            }),
            ("canvas_size", |s: &mut AppState| {
                s.dispatch("image.canvasSize", json!({}));
            }),
            ("blend_picker", |s: &mut AppState| {
                s.modal = Some(ActiveModal::BlendPicker);
            }),
            ("proofs", |s: &mut AppState| {
                s.modal = Some(ActiveModal::Proofs);
            }),
            ("menu", |s: &mut AppState| {
                s.active_menu = Some(ActiveMenu::Layer);
            }),
            ("crop", |s: &mut AppState| {
                s.tool = Tool::Crop;
                s.crop_rect = Some([120, 80, 720, 440]);
            }),
            ("pen_ruler", |s: &mut AppState| {
                s.tool = Tool::Pen;
                s.pen_pts = vec![(180.0, 180.0), (420.0, 120.0), (540.0, 320.0), (260.0, 380.0)];
                s.ruler_line = Some(([140.0, 460.0], [760.0, 180.0]));
                s.right_tab = RightTab::Histogram;
            }),
            ("quick_mask", |s: &mut AppState| {
                let _ = s.session_mut().dispatch("select.ellipse", &json!({"x": 220, "y": 110, "w": 520, "h": 360}));
                s.quick_mask = true;
                s.recomposite();
            }),
            ("pro_dark", |s: &mut AppState| {
                s.palette = StudioPalette::ProDark;
                s.dark_mode = true;
                s.right_tab = RightTab::Histogram;
            }),
            ("light_gray", |s: &mut AppState| {
                s.palette = StudioPalette::ProLightGray;
                s.dark_mode = false;
            }),
            ("light", |s: &mut AppState| {
                s.palette = StudioPalette::ProLight;
                s.dark_mode = false;
                s.right_tab = RightTab::Histogram;
            }),
            ("curves", |s: &mut AppState| {
                s.dispatch("image.adjustments.curvesSpline", json!({}));
            }),
            ("transform", |s: &mut AppState| {
                s.select_layer(6);
                s.tf_active.rotate_deg = -10.0;
                s.tf_active.scale_x = 1.08;
                s.tf_active.scale_y = 1.08;
                s.tool = Tool::FreeTransform;
            }),
            ("bezier_pen", |s: &mut AppState| {
                s.tool = Tool::Pen;
                s.right_tab = RightTab::Paths;
            }),
            ("channels", |s: &mut AppState| {
                s.right_tab = RightTab::Channels;
            }),
            ("brushes", |s: &mut AppState| {
                s.right_tab = RightTab::Brushes;
            }),
            ("presets", |s: &mut AppState| {
                s.right_tab = RightTab::Presets;
            }),
            ("variables", |s: &mut AppState| {
                s.right_tab = RightTab::Vars;
            }),
            ("smart_obj", |s: &mut AppState| {
                s.select_layer(4);
                s.dispatch("layer.smartObjects.convertToSmartObject", json!({}));
                s.dispatch("layer.smartObjects.addFilter", json!({"filter": "gaussianBlur", "param": 3}));
                s.right_tab = RightTab::Props;
            }),
            ("print", |s: &mut AppState| {
                s.modal = Some(ActiveModal::Print);
            }),
            ("inline_type", |s: &mut AppState| {
                s.tool = Tool::Type;
                s.inline_type_active = true;
                s.inline_type_id = Some(7);
                s.select_layer(6);
                s.right_tab = RightTab::Props;
            }),
            ("layer_style", |s: &mut AppState| {
                s.select_layer(5);
                s.open_layer_style();
            }),
            ("liquify", |s: &mut AppState| {
                s.open_liquify();
                s.liquify_mode = rattlecraft_engine::studio_fx::LiquifyMode::TwirlCw;
                s.liquify_stroke_at(0.5, 0.35, 0.5, 0.35);
                s.liquify_stroke_at(0.52, 0.36, 0.54, 0.38);
            }),
            ("color_range", |s: &mut AppState| {
                s.cr_target = rattlecraft_engine::color::Rgba8::new(251, 146, 60, 255);
                s.cr_fuzziness = 120;
                s.open_color_range();
            }),
            ("color_picker", |s: &mut AppState| {
                s.open_color_picker(false);
            }),
            ("compare_nav", |s: &mut AppState| {
                s.select_layer(4);
                s.dispatch("image.adjustments.invert", json!({"direct": true}));
                s.show_compare = true;
                s.compare_split = 0.48;
                s.show_navigator = true;
                s.zoom = 1.4;
                s.recomposite();
            }),
            ("guides_ants", |s: &mut AppState| {
                s.dispatch("view.addGuideH", json!({"pos": 300}));
                s.dispatch("view.addGuideV", json!({"pos": 480}));
                s.dispatch("select.ellipse", json!({"x": 260, "y": 100, "w": 440, "h": 340}));
                s.show_guides = true;
                s.recomposite();
            }),
            ("content_aware", |s: &mut AppState| {
                s.dispatch("select.ellipse", json!({"x": 380, "y": 180, "w": 200, "h": 180}));
                s.caf_params.mode = rattlecraft_engine::studio_pro2::ContentAwareMode::DiffusionBlend;
                s.open_content_aware_fill();
            }),
            ("perspective", |s: &mut AppState| {
                s.open_perspective_warp();
                s.pw_quad.corners = [(0.22, 0.08), (0.92, 0.05), (0.95, 0.92), (0.06, 0.84)];
                s.refresh_pw_preview();
            }),
            ("puppet", |s: &mut AppState| {
                s.open_puppet_warp();
                s.pup_pins = vec![
                    rattlecraft_engine::studio_pro2::PuppetPin { rest_x: 0.18, rest_y: 0.74, cur_x: 0.18, cur_y: 0.74, locked: true },
                    rattlecraft_engine::studio_pro2::PuppetPin { rest_x: 0.82, rest_y: 0.74, cur_x: 0.82, cur_y: 0.74, locked: true },
                    rattlecraft_engine::studio_pro2::PuppetPin { rest_x: 0.50, rest_y: 0.36, cur_x: 0.58, cur_y: 0.18, locked: false },
                ];
                s.refresh_puppet_preview();
            }),
            ("camera_raw", |s: &mut AppState| {
                s.open_camera_raw();
                s.acr_params = rattlecraft_engine::studio_pro2::CameraRawParams::preset("Golden Hour");
                s.refresh_acr_preview();
            }),
            ("gradient_map", |s: &mut AppState| {
                s.open_gradient_map_dialog();
                s.gm_stops = rattlecraft_engine::studio_pro2::gradient_map_palettes()[1].stops.clone();
                s.refresh_gm_preview();
            }),
            ("selective_color", |s: &mut AppState| {
                s.open_selective_color_dialog();
                s.sc_range_idx = 4; // Blues
                s.sc_state.ranges[4] = [30, -25, -40, 20];
                s.refresh_sc_preview();
            }),
            ("actions", |s: &mut AppState| {
                s.right_tab = RightTab::Actions;
            }),
            ("select_mask", |s: &mut AppState| {
                s.dispatch("select.ellipse", json!({"x": 280, "y": 110, "w": 400, "h": 320}));
                s.sm_params.feather = 6;
                s.sm_params.view = rattlecraft_engine::studio_pro3::SelectMaskView::Overlay;
                s.open_select_mask();
            }),
            ("warp_cage", |s: &mut AppState| {
                s.open_warp_cage();
                s.wc_cage = rattlecraft_engine::studio_pro3::WarpCage::preset(rattlecraft_engine::studio_pro3::WarpPreset::Flag);
                s.refresh_wc_preview();
            }),
            ("blur_gallery", |s: &mut AppState| {
                s.bg_mode = rattlecraft_engine::studio_pro3::BlurGalleryMode::Iris;
                s.bg_amount = 14;
                s.bg_focus_pct = 48;
                s.open_blur_gallery();
            }),
            ("blend_if", |s: &mut AppState| {
                s.modal = Some(ActiveModal::BlendIf);
            }),
            ("color_lab", |s: &mut AppState| {
                s.session_mut().lut_preset = "Teal & Orange".into();
                s.open_color_lab();
            }),
            ("web_slices", |s: &mut AppState| {
                s.modal = Some(ActiveModal::WebSlices);
            }),
            ("timeline", |s: &mut AppState| {
                s.open_timeline();
            }),
            ("studio_3d", |s: &mut AppState| {
                s.session_mut().scene_3d.mesh = rattlecraft_engine::studio_pro4::MeshKind::Torus;
                s.session_mut().scene_3d.yaw_deg = 32.0;
                s.session_mut().scene_3d.pitch_deg = 24.0;
                s.open_studio_3d();
            }),
            ("ai_studio", |s: &mut AppState| {
                s.ai_preview_mode = "subject".into();
                s.open_ai_studio();
            }),
            ("shader_lab", |s: &mut AppState| {
                s.session_mut().shader_code = rattlecraft_engine::studio_pro4::shader_plugin_presets()[2].code.into();
                s.open_shader_lab();
            }),
            ("print_queue", |s: &mut AppState| {
                s.dispatch("file.submitPrintJob", json!({"copies": 2}));
                s.modal = Some(ActiveModal::PrintQueue);
            }),
            ("sym_paint", |s: &mut AppState| {
                s.session_mut().symmetry_mode = rattlecraft_engine::studio_pro3::SymmetryMode::Radial8;
                s.tool = Tool::Brush;
            }),
        ],
        ..AppSpec::new("RattleCraft", (1440.0, 900.0), init_app, view::view)
    };

    App::new(spec)
        .color_scheme(ColorScheme::Dark)
        .run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattlecraft_engine::color::Rgba8;
    use rattlecraft_engine::doc::{AdjustmentParams, FillSpec, LayerKind, ShapeKind};
    use rattlecraft_engine::text_engine::{TextAlign, TypeFont};
    use rune::{Env, Mods, Runtime, TextEdit};

    fn click(rt: &mut Runtime<AppState>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing UI element key={key:?}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }

    fn key_press(rt: &mut Runtime<AppState>, key: Key) {
        let ev = KeyEvent { key, mods: Mods::default() };
        rt.update(|s, tx| {
            assert!(on_key(s, &ev, tx));
        });
        rt.frame(1.0 / 60.0);
    }

    fn canvas_rect(rt: &Runtime<AppState>) -> (f32, f32, f32, f32) {
        let (cx, cy) = rt.find("canvas-artboard").expect("canvas-artboard visible");
        (cx - 120.0, cy - 80.0, cx + 120.0, cy + 80.0)
    }

    #[test]
    fn exhaustive_ui_end_to_end_workflows() {
        let env = Env { system_dark: true, scale: 1.0 };
        let mut rt = Runtime::new(AppState::new(true), view::view, (1440.0, 900.0), env);
        rt.frame(0.0);
        assert_eq!(rt.state.session().doc.layers.len(), 9);

        // 1. Layer management via real UI buttons: New, Rename, Dup, Up, Down, Mask, Group, Merge, Delete
        click(&mut rt, "ly-new");
        assert_eq!(rt.state.session().doc.layers.len(), 10);
        rt.state.rename_edit = TextEdit::new("Paint Layer");
        rt.frame(1.0 / 60.0);
        click(&mut rt, "btn-rename-layer");
        assert_eq!(rt.state.session().layer_name(9), "Paint Layer");

        click(&mut rt, "ly-dup");
        assert_eq!(rt.state.session().doc.layers.len(), 11);
        click(&mut rt, "ly-dn");
        click(&mut rt, "ly-up");
        click(&mut rt, "ly-msk");
        assert!(rt.state.session().doc.layers[rt.state.session().active_layer_idx()].has_mask);
        click(&mut rt, "flg-mask");
        assert!(!rt.state.session().doc.layers[rt.state.session().active_layer_idx()].flags.mask_enabled);
        click(&mut rt, "flg-clip");
        assert!(rt.state.session().doc.layers[rt.state.session().active_layer_idx()].flags.clipped);
        click(&mut rt, "flg-lock");
        assert!(rt.state.session().doc.layers[rt.state.session().active_layer_idx()].flags.locked_all);
        click(&mut rt, "flg-lock");

        // Layer style FX toggles + live parameters
        click(&mut rt, "fx-ds");
        assert!(rt.state.session().doc.layers[rt.state.session().active_layer_idx()].effects.drop_shadow_on, "fx-ds failed");
        click(&mut rt, "fx-og");
        assert!(rt.state.session().doc.layers[rt.state.session().active_layer_idx()].effects.outer_glow_on, "fx-og failed");
        click(&mut rt, "fx-co");
        assert!(rt.state.session().doc.layers[rt.state.session().active_layer_idx()].effects.color_overlay_on, "fx-co failed");
        click(&mut rt, "ds-blur-i");
        click(&mut rt, "og-rad-i");
        click(&mut rt, "co-i");
        let fx = rt.state.session().doc.layers[rt.state.session().active_layer_idx()].effects;
        assert!(fx.drop_shadow_on && fx.outer_glow_on && fx.color_overlay_on);

        // Blend Mode picker (all 34 modes live)
        click(&mut rt, "btn-blend-mode");
        assert_eq!(rt.state.modal, Some(ActiveModal::BlendPicker));
        click(&mut rt, "bm-4"); // Multiply
        assert_eq!(rt.state.modal, None);
        click(&mut rt, "op-dec");
        click(&mut rt, "op-inc");

        // 2. Painting tools on the live canvas: Brush, Pencil, Eraser, Dodge, Burn, Move, Hand (4 directions!)
        let (x0, y0, x1, y1) = canvas_rect(&rt);
        click(&mut rt, "tool-Brush");
        rt.pointer_down(x0, y0);
        rt.pointer_move(x1, y1);
        rt.pointer_up(x1, y1);
        rt.frame(1.0 / 60.0);

        key_press(&mut rt, Key::Text("n".into()));
        assert_eq!(rt.state.tool, Tool::Pencil);
        rt.pointer_down(x0 + 20.0, y0 + 20.0);
        rt.pointer_move(x1 - 20.0, y1 - 20.0);
        rt.pointer_up(x1 - 20.0, y1 - 20.0);
        rt.frame(1.0 / 60.0);

        click(&mut rt, "tool-Eraser");
        rt.pointer_down(x0 + 10.0, y0 + 10.0);
        rt.pointer_up(x0 + 10.0, y0 + 10.0);
        click(&mut rt, "tool-Dodge");
        rt.pointer_down(x0 + 40.0, y0 + 40.0);
        rt.pointer_up(x0 + 40.0, y0 + 40.0);
        click(&mut rt, "tool-Burn");
        rt.pointer_down(x0 + 50.0, y0 + 50.0);
        rt.pointer_up(x0 + 50.0, y0 + 50.0);
        rt.frame(1.0 / 60.0);

        // Move tool updates offset_x / offset_y
        click(&mut rt, "tool-Move");
        let (mx, my) = rt.find("canvas-artboard").unwrap();
        rt.pointer_down(mx, my);
        rt.pointer_move(mx + 30.0, my + 20.0);
        rt.pointer_up(mx + 30.0, my + 20.0);
        rt.frame(1.0 / 60.0);
        let mv_l = &rt.state.session().doc.layers[rt.state.session().active_layer_idx()];
        assert!(mv_l.offset_x > 0 && mv_l.offset_y > 0);
        click(&mut rt, "mv-reset");
        assert_eq!(rt.state.session().doc.layers[rt.state.session().active_layer_idx()].offset_x, 0);

        // Hand tool pans in ALL 4 directions (both positive AND negative!)
        click(&mut rt, "tool-Hand");
        let (hx, hy) = rt.find("canvas-artboard").unwrap();
        rt.pointer_down(hx, hy);
        rt.pointer_move(hx - 60.0, hy - 40.0);
        rt.pointer_up(hx - 60.0, hy - 40.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.pan[0] < -10.0 && rt.state.pan[1] < -10.0, "negative pan must work: {:?}", rt.state.pan);
        let (hx2, hy2) = rt.find("canvas-artboard").unwrap();
        rt.pointer_down(hx2, hy2);
        rt.pointer_move(hx2 + 120.0, hy2 + 80.0);
        rt.pointer_up(hx2 + 120.0, hy2 + 80.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.pan[0] > 10.0 && rt.state.pan[1] > 10.0, "positive pan must work: {:?}", rt.state.pan);
        click(&mut rt, "hand-center");
        assert_eq!(rt.state.pan, [0.0, 0.0]);

        // 3. Selection tools: Marquee Rect, Ellipse, Magic Wand (with Contiguous toggle)
        click(&mut rt, "tool-Rect Marquee");
        let (sx, sy) = rt.find("canvas-artboard").unwrap();
        rt.pointer_down(sx - 60.0, sy - 40.0);
        rt.pointer_move(sx + 60.0, sy + 40.0);
        rt.pointer_up(sx + 60.0, sy + 40.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.session().doc.has_selection);
        click(&mut rt, "sel-inv");
        click(&mut rt, "sel-none");
        assert!(!rt.state.session().doc.has_selection);

        click(&mut rt, "tool-Magic Wand");
        click(&mut rt, "wt-inc");
        click(&mut rt, "wand-contig");
        assert!(!rt.state.wand_contiguous);
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.session().doc.has_selection);
        click(&mut rt, "sel-none");

        // 4. Bucket, Gradient, Eyedropper, Zoom
        click(&mut rt, "tool-Paint Bucket");
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        click(&mut rt, "tool-Gradient");
        click(&mut rt, "gk-rad");
        rt.pointer_down(sx - 40.0, sy - 30.0);
        rt.pointer_move(sx + 40.0, sy + 30.0);
        rt.pointer_up(sx + 40.0, sy + 30.0);
        click(&mut rt, "tool-Eyedropper");
        rt.pointer_down(sx, sy);
        rt.pointer_up(sx, sy);
        click(&mut rt, "tool-Zoom");
        click(&mut rt, "z-in");
        assert!(rt.state.zoom > 1.0);
        click(&mut rt, "z-100");
        assert!((rt.state.zoom - 1.0).abs() < 0.01);

        // 5. Shape creation + live Props editing
        click(&mut rt, "tool-Shape");
        click(&mut rt, "sk-star");
        rt.pointer_down(sx - 50.0, sy - 50.0);
        rt.pointer_move(sx + 50.0, sy + 50.0);
        rt.pointer_up(sx + 50.0, sy + 50.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.session().doc.layers[rt.state.session().active_layer_idx()].kind, LayerKind::Shape);
        click(&mut rt, "ps-rr");
        click(&mut rt, "sh-r-i");
        assert!(matches!(rt.state.session().doc.layers[rt.state.session().active_layer_idx()].shape.kind, ShapeKind::RoundedRect));

        // 6. Type layer creation + live text/font/size/align edits
        click(&mut rt, "tool-Type");
        click(&mut rt, "type-quick-add");
        assert_eq!(rt.state.session().doc.layers[rt.state.session().active_layer_idx()].kind, LayerKind::Text);
        rt.state.type_text_edit = TextEdit::new("Hello Rattle");
        click(&mut rt, "btn-apply-type");
        click(&mut rt, "tf-mono");
        click(&mut rt, "tsize-i");
        click(&mut rt, "ta-c");
        let tid = rt.state.session().doc.layers[rt.state.session().active_layer_idx()].id;
        let tsp = rt.state.session().type_specs.get(&tid).unwrap();
        assert_eq!(tsp.text, "Hello Rattle");
        assert_eq!(tsp.font, TypeFont::JetBrainsMono);
        assert_eq!(tsp.align, TextAlign::Center);

        // 7. Non-destructive Adjustment layer + live parameter edits
        click(&mut rt, "ly-adj");
        assert_eq!(rt.state.session().doc.layers[rt.state.session().active_layer_idx()].kind, LayerKind::Adjustment);
        let before_vib = match rt.state.session().doc.layers[rt.state.session().active_layer_idx()].adjustment {
            AdjustmentParams::Vibrance { vibrance, .. } => vibrance,
            _ => panic!("expected vibrance"),
        };
        click(&mut rt, "adj-vib-i");
        let after_vib = match rt.state.session().doc.layers[rt.state.session().active_layer_idx()].adjustment {
            AdjustmentParams::Vibrance { vibrance, .. } => vibrance,
            _ => panic!("expected vibrance"),
        };
        assert_eq!(after_vib, before_vib + 10);

        // Fill layer via real Layer menu click + toggle to Radial
        click(&mut rt, "menu-Layer");
        click(&mut rt, "mi-layer.newFillLayer.gradient");
        let active_l = &rt.state.session().doc.layers[rt.state.session().active_layer_idx()];
        assert_eq!(active_l.kind, LayerKind::Fill, "fill layer not created");
        click(&mut rt, "fl-rad");
        assert!(matches!(rt.state.session().doc.layers[rt.state.session().active_layer_idx()].fill, FillSpec::RadialGradient { .. }));

        // Merge & delete & group
        click(&mut rt, "ly-grp");
        click(&mut rt, "ly-del");
        click(&mut rt, "ly-mrg");

        // 8. Color panel FG/BG toggle + Hex input
        click(&mut rt, "rtab-Color");
        click(&mut rt, "col-target-bg");
        rt.state.hex_edit = TextEdit::new("#FF6600");
        rt.frame(1.0 / 60.0);
        click(&mut rt, "btn-apply-hex");
        assert_eq!(rt.state.session().background, Rgba8::new(255, 102, 0, 255));
        click(&mut rt, "col-target-fg");
        click(&mut rt, "btn-swap-colors");
        assert_eq!(rt.state.session().foreground, Rgba8::new(255, 102, 0, 255));

        // 9. Histogram tab + History jump + Actions record/play
        click(&mut rt, "rtab-Hist");
        assert_eq!(rt.state.right_tab, RightTab::Histogram);

        click(&mut rt, "rtab-History");
        let hist_len = rt.state.session().past.len();
        assert!(hist_len >= 5);
        click(&mut rt, &format!("hist-{}", hist_len - 2));
        assert_eq!(rt.state.session().past.len(), hist_len - 2);
        click(&mut rt, &format!("hist-{hist_len}"));
        assert_eq!(rt.state.session().past.len(), hist_len);

        click(&mut rt, "rtab-Actions");
        click(&mut rt, "act-rec");
        click(&mut rt, "menu-Image");
        click(&mut rt, "mi-image.adjustments.invert");
        click(&mut rt, "act-rec");
        assert_eq!(rt.state.session().recorded_actions.len(), 1);
        click(&mut rt, "act-play");
        click(&mut rt, "act-clr");
        assert_eq!(rt.state.session().recorded_actions.len(), 0);

        // 10. Filter live preview via real Filter menu: Cancel restores, Apply commits
        let before_undo = rt.state.session().past.len();
        click(&mut rt, "menu-Filter");
        click(&mut rt, "mi-filter.blur.gaussianBlur");
        click(&mut rt, "flt-a-inc");
        click(&mut rt, "flt-cancel");
        assert_eq!(rt.state.modal, None);
        assert_eq!(rt.state.session().past.len(), before_undo);
        click(&mut rt, "menu-Filter");
        click(&mut rt, "mi-filter.pixelate.mosaic");
        click(&mut rt, "flt-ok");
        assert_eq!(rt.state.session().past.len(), before_undo + 1);

        // 11. Image Size, Canvas Size (anchor grid), Crop + Apply via real Image menu
        click(&mut rt, "menu-Image");
        click(&mut rt, "mi-image.imageSize");
        click(&mut rt, "is-50");
        click(&mut rt, "is-ok");
        assert_eq!(rt.state.session().doc.w, 480);

        click(&mut rt, "menu-Image");
        click(&mut rt, "mi-image.canvasSize");
        click(&mut rt, "anc-0-0");
        click(&mut rt, "csw-inc");
        click(&mut rt, "cs-ok");
        assert_eq!(rt.state.session().doc.w, 520);

        click(&mut rt, "tool-Crop");
        rt.state.crop_rect = Some([20, 20, 320, 200]);
        click(&mut rt, "tool-Crop");
        click(&mut rt, "crop-apply");
        assert_eq!(rt.state.session().doc.w, 320);

        // 12. Export As (PSD, RCRAFT, PNG, JPG) + Open File roundtrip into new tab + Close Tab
        let tmp_dir = "/tmp/rattlecraft_ui_test";
        let _ = std::fs::create_dir_all(tmp_dir);
        for ext in ["psd", "rcraft", "png", "jpg"] {
            click(&mut rt, "btn-export");
            click(&mut rt, &format!("exp-{ext}"));
            let out_p = format!("{tmp_dir}/rt_ui.{ext}");
            rt.state.export_path_edit = TextEdit::new(&out_p);
            rt.frame(1.0 / 60.0);
            click(&mut rt, "exp-save");
            assert!(std::path::Path::new(&out_p).exists(), "exported {out_p}");
        }
        let tabs_before = rt.state.tabs.len();
        click(&mut rt, "menu-File");
        click(&mut rt, "mi-file.open");
        rt.state.open_path_edit = TextEdit::new(format!("{tmp_dir}/rt_ui.psd"));
        rt.frame(1.0 / 60.0);
        click(&mut rt, "open-confirm");
        assert_eq!(rt.state.tabs.len(), tabs_before + 1);
        click(&mut rt, "tab-close-1");
        assert_eq!(rt.state.tabs.len(), tabs_before);

        // 13. Command Palette search + Enter execute + Menu + Proofs + Theme + Rulers + Grid
        key_press(&mut rt, Key::Command('k'));
        assert_eq!(rt.state.modal, Some(ActiveModal::CommandPalette));
        rt.state.palette_edit = TextEdit::new("flip horizontal");
        key_press(&mut rt, Key::Enter);
        assert_eq!(rt.state.modal, None);

        click(&mut rt, "menu-Layer");
        assert_eq!(rt.state.active_menu, Some(ActiveMenu::Layer));
        key_press(&mut rt, Key::Escape);
        assert_eq!(rt.state.active_menu, None);

        click(&mut rt, "btn-proofs");
        assert_eq!(rt.state.modal, Some(ActiveModal::Proofs));
        key_press(&mut rt, Key::Escape);

        key_press(&mut rt, Key::Command('r'));
        assert!(!rt.state.show_rulers);
        key_press(&mut rt, Key::Command('\''));
        assert!(rt.state.show_grid);

        // 14. Extended PhotoCraft tools: Lasso, Clone Stamp, Magic Eraser, Blur/Sharpen/Smudge/Sponge, Pen, Ruler, Quick Mask
        click(&mut rt, "tool-Lasso");
        let (lx, ly) = rt.find("canvas-artboard").unwrap();
        rt.pointer_down(lx - 40.0, ly - 30.0);
        rt.pointer_move(lx + 40.0, ly - 20.0);
        rt.pointer_move(lx + 10.0, ly + 40.0);
        rt.pointer_up(lx + 10.0, ly + 40.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.session().doc.has_selection);

        click(&mut rt, "btn-quick-mask");
        assert!(rt.state.quick_mask);
        click(&mut rt, "btn-quick-mask");
        assert!(!rt.state.quick_mask);

        click(&mut rt, "tool-Clone Stamp");
        rt.pointer_down(lx - 20.0, ly - 20.0);
        rt.pointer_up(lx - 20.0, ly - 20.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.clone_src.is_some());
        rt.pointer_down(lx + 20.0, ly + 20.0);
        rt.pointer_move(lx + 30.0, ly + 25.0);
        rt.pointer_up(lx + 30.0, ly + 25.0);
        rt.frame(1.0 / 60.0);

        click(&mut rt, "tool-Blur");
        rt.pointer_down(lx, ly);
        rt.pointer_up(lx, ly);
        click(&mut rt, "tool-Sharpen");
        rt.pointer_down(lx, ly);
        rt.pointer_up(lx, ly);
        click(&mut rt, "tool-Smudge");
        rt.pointer_down(lx, ly);
        rt.pointer_move(lx + 12.0, ly + 6.0);
        rt.pointer_up(lx + 12.0, ly + 6.0);
        click(&mut rt, "tool-Sponge");
        click(&mut rt, "sp-des");
        rt.pointer_down(lx, ly);
        rt.pointer_up(lx, ly);
        click(&mut rt, "tool-Magic Eraser");
        rt.pointer_down(lx, ly);
        rt.pointer_up(lx, ly);

        click(&mut rt, "tool-Pen");
        rt.pointer_down(lx - 30.0, ly - 30.0);
        rt.pointer_up(lx - 30.0, ly - 30.0);
        rt.pointer_down(lx + 30.0, ly - 30.0);
        rt.pointer_up(lx + 30.0, ly - 30.0);
        rt.pointer_down(lx, ly + 30.0);
        rt.pointer_up(lx, ly + 30.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.pen_pts.len(), 3);
        click(&mut rt, "pen-stroke");
        click(&mut rt, "pen-fill");
        click(&mut rt, "pen-sel");
        click(&mut rt, "pen-clr");
        assert_eq!(rt.state.pen_pts.len(), 0);

        click(&mut rt, "tool-Ruler");
        rt.pointer_down(lx - 20.0, ly - 10.0);
        rt.pointer_move(lx + 40.0, ly + 20.0);
        rt.pointer_up(lx + 40.0, ly + 20.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.ruler_line.is_some());
        click(&mut rt, "rul-clr");
        assert!(rt.state.ruler_line.is_none());

        // Histogram channel selector + Layers filter bar
        click(&mut rt, "rtab-Hist");
        click(&mut rt, "hc-r");
        click(&mut rt, "hc-lum");
        click(&mut rt, "hc-rgb");
        click(&mut rt, "lf-adj");
        click(&mut rt, "lf-all");

        // 4-palette PhotoCraft brightness cycle
        click(&mut rt, "btn-theme");
        assert_eq!(rt.state.palette, StudioPalette::ProDark);
        click(&mut rt, "btn-theme");
        assert_eq!(rt.state.palette, StudioPalette::ProLightGray);
        assert!(!rt.state.dark_mode);

        // 15. Pro Parity Workflows: 9 new tools, Curves spline, Free Transform, Bezier Paths,
        // Channels/Modes/BitDepths, Smart Objects + Filters, Brushes (.abr), Presets (.grd/.pat/Plugins),
        // Variables/Data Sets, Print PDF, Swatches (.aco), Inline Canvas Type, and Layer Drag-Reorder!
        let (px0, py0) = rt.find("canvas-artboard").unwrap();
        for tkey in ["tool-Spot Healing", "tool-Healing Brush", "tool-Patch Tool", "tool-Red Eye", "tool-Mixer Brush", "tool-Art History", "tool-Color Replace", "tool-Magnetic Lasso"] {
            click(&mut rt, tkey);
            rt.pointer_down(px0 - 15.0, py0 - 15.0);
            rt.pointer_move(px0 + 15.0, py0 + 15.0);
            rt.pointer_up(px0 + 15.0, py0 + 15.0);
            rt.frame(1.0 / 60.0);
        }

        // Interactive Curves Spline modal
        key_press(&mut rt, Key::Command('k'));
        rt.update(|s, _| { s.palette_edit = TextEdit::new("curves spline"); });
        rt.frame(1.0 / 60.0);
        key_press(&mut rt, Key::Enter);
        assert_eq!(rt.state.modal, Some(ActiveModal::Curves));
        click(&mut rt, "cv-scurve");
        click(&mut rt, "cv-ch-1");
        click(&mut rt, "cv-ok");
        assert_eq!(rt.state.modal, None);

        // Free Transform gizmo + Apply
        key_press(&mut rt, Key::Command('t'));
        assert_eq!(rt.state.tool, Tool::FreeTransform);
        click(&mut rt, "tf-rr");
        click(&mut rt, "tf-lg");
        click(&mut rt, "tf-apply");
        assert_eq!(rt.state.tool, Tool::Move);

        // Channels, Modes, Bit Depth, Smart Objects + Smart Filters
        click(&mut rt, "rtab-Chan");
        click(&mut rt, "cm-cmyk");
        click(&mut rt, "cm-rgb");
        click(&mut rt, "bd-32");
        click(&mut rt, "hdr-ev-i");
        click(&mut rt, "ch-solo-0");
        click(&mut rt, "ch-composite");

        click(&mut rt, "rtab-Paths");
        click(&mut rt, "path-new");
        click(&mut rt, "path-close");
        click(&mut rt, "path-stroke");
        click(&mut rt, "path-fill");
        click(&mut rt, "path-sel");

        click(&mut rt, "rtab-Brush");
        click(&mut rt, "abr-2");
        click(&mut rt, "bd-sj-i");
        click(&mut rt, "bd-sc-i");

        click(&mut rt, "rtab-Preset");
        click(&mut rt, "grd-0");
        click(&mut rt, "pat-0");
        click(&mut rt, "pl-orton");
        click(&mut rt, "pl-to");

        click(&mut rt, "rtab-Vars");
        click(&mut rt, "ds-row-1");
        click(&mut rt, "ds-add");

        click(&mut rt, "rtab-Color");
        click(&mut rt, "aco-add");
        click(&mut rt, "aco-0");

        click(&mut rt, "rtab-Props");
        click(&mut rt, "so-convert");
        click(&mut rt, "sf-add-blur");
        click(&mut rt, "sf-tog-0");
        click(&mut rt, "sf-del-0");
        click(&mut rt, "so-rast");

        // Print PDF 1.4 modal
        key_press(&mut rt, Key::Command('p'));
        assert_eq!(rt.state.modal, Some(ActiveModal::Print));
        let pdf_out = format!("{tmp_dir}/rt_print.pdf");
        rt.update(|s, _| { s.print_path_edit = TextEdit::new(&pdf_out); });
        rt.frame(1.0 / 60.0);
        click(&mut rt, "pr-orient");
        click(&mut rt, "pr-ok");
        assert!(std::path::Path::new(&pdf_out).exists());

        // Inline Canvas Type typing
        click(&mut rt, "tool-Type");
        let (tx0, ty0) = rt.find("canvas-artboard").unwrap();
        rt.pointer_down(tx0, ty0);
        rt.pointer_up(tx0, ty0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.inline_type_active);
        key_press(&mut rt, Key::Text("!".into()));
        key_press(&mut rt, Key::Escape);
        assert!(!rt.state.inline_type_active);

        // 16. Flagship Studio modals & overlays: Layer Style, Liquify, Color Range, Color Picker, Guides, Compare, Navigator, Shortcuts, Contextual Task Bar, Batch Data Sets
        click(&mut rt, "ly-fx-dlg");
        assert_eq!(rt.state.modal, Some(ActiveModal::LayerStyle));
        click(&mut rt, "fx-ds-on");
        click(&mut rt, "fx-ok");
        assert_eq!(rt.state.modal, None);

        rt.update(|s, tx| {
            let ev = KeyEvent { key: Key::Command('x'), mods: Mods { shift: true, ..Mods::default() } };
            assert!(on_key(s, &ev, tx));
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::Liquify));
        click(&mut rt, "liq-m-Bloat");
        let (lx, ly) = rt.find("liquify-canvas").unwrap();
        rt.pointer_down(lx, ly);
        rt.pointer_move(lx + 24.0, ly + 12.0);
        rt.pointer_up(lx + 24.0, ly + 12.0);
        rt.frame(1.0 / 60.0);
        click(&mut rt, "liq-ok");
        assert_eq!(rt.state.modal, None);

        rt.update(|s, _| s.open_color_range());
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::ColorRange));
        click(&mut rt, "cr-fuzz-i");
        assert_eq!(rt.state.modal, Some(ActiveModal::ColorRange), "cr-fuzz-i closed ColorRange modal! fuzz={}", rt.state.cr_fuzziness);
        click(&mut rt, "cr-ok");
        assert!(rt.state.session().doc.has_selection);
        assert_eq!(rt.state.modal, None);
        // Contextual Task Bar must appear for active selection
        click(&mut rt, "ctb-clr");
        assert!(!rt.state.session().doc.has_selection);

        click(&mut rt, "rtab-Color");
        click(&mut rt, "col-open-picker");
        assert_eq!(rt.state.modal, Some(ActiveModal::ColorPicker));
        click(&mut rt, "cp-ok");
        assert_eq!(rt.state.modal, None);

        // Guides + Snap + Before/After Compare + Navigator + Shortcuts
        rt.update(|s, _| {
            s.dispatch("view.addGuideH", json!({"pos": 200}));
            s.dispatch("view.addGuideV", json!({"pos": 400}));
            s.dispatch("view.toggleNavigator", json!({}));
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.session().doc.guides.len(), 2);
        assert!(rt.state.show_navigator);
        key_press(&mut rt, Key::Text("\\".into()));
        assert!(rt.state.show_compare);
        click(&mut rt, "cmp-r");
        click(&mut rt, "cmp-close");
        assert!(!rt.state.show_compare);
        key_press(&mut rt, Key::Command('/'));
        assert_eq!(rt.state.modal, Some(ActiveModal::Shortcuts));
        click(&mut rt, "sc-ok");
        assert_eq!(rt.state.modal, None);

        // Batch Data Sets export
        let ds_dir = format!("{tmp_dir}/datasets");
        rt.update(|s, _| {
            s.dispatch("image.variables.exportAll", json!({"dir": ds_dir}));
        });
        assert!(std::path::Path::new(&ds_dir).exists());

        // 17. Studio v2: Content-Aware Fill, Perspective Warp, Puppet Warp, Camera Raw, Gradient Map, Selective Color, Actions Editor
        rt.update(|s, _| { s.dispatch("select.ellipse", json!({"x": 280, "y": 180, "w": 160, "h": 140})); });
        rt.frame(1.0 / 60.0);
        click(&mut rt, "ctb-caf");
        assert_eq!(rt.state.modal, Some(ActiveModal::ContentAwareFill));
        click(&mut rt, "caf-m-col");
        click(&mut rt, "caf-ok");
        assert_eq!(rt.state.modal, None);
        rt.update(|s, _| { s.dispatch("select.deselect", json!({})); });
        rt.frame(1.0 / 60.0);

        rt.update(|s, _| s.open_perspective_warp());
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::PerspectiveWarp));
        click(&mut rt, "pw-p-key");
        click(&mut rt, "pw-ok");
        assert_eq!(rt.state.modal, None);

        rt.update(|s, _| s.open_puppet_warp());
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::PuppetWarp));
        click(&mut rt, "pup-wave");
        click(&mut rt, "pup-ok");
        assert_eq!(rt.state.modal, None);

        rt.update(|s, tx| {
            let ev = KeyEvent { key: Key::Command('a'), mods: Mods { shift: true, ..Mods::default() } };
            assert!(on_key(s, &ev, tx));
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::CameraRaw));
        click(&mut rt, "acr-p-Golden Hour");
        click(&mut rt, "acr-ok");
        assert_eq!(rt.state.modal, None);

        rt.update(|s, _| s.open_gradient_map_dialog());
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::GradientMapDialog));
        click(&mut rt, "gm-pal-1");
        click(&mut rt, "gm-ok");
        assert_eq!(rt.state.modal, None);

        rt.update(|s, _| s.open_selective_color_dialog());
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::SelectiveColorDialog));
        click(&mut rt, "sc-r-4");
        click(&mut rt, "sc-c-i");
        click(&mut rt, "sc-ok");
        assert_eq!(rt.state.modal, None);

        click(&mut rt, "rtab-Actions");
        let base_sets = rt.state.session().action_sets.len();
        click(&mut rt, "act-new");
        assert_eq!(rt.state.session().action_sets.len(), base_sets + 1);
        click(&mut rt, "act-add-image.autoTone");
        click(&mut rt, "act-add-filter.sharpen.sharpen");
        click(&mut rt, "act-chk-0");
        assert!(!rt.state.session().action_sets.last().unwrap().steps[0].enabled);
        click(&mut rt, "act-up-1");
        click(&mut rt, "act-step");
        let act_json = format!("{tmp_dir}/actions.json");
        rt.state.action_json_path_edit = TextEdit::new(&act_json);
        rt.frame(1.0 / 60.0);
        click(&mut rt, "act-exp");
        assert!(std::path::Path::new(&act_json).exists());
        click(&mut rt, "act-rm");
        assert_eq!(rt.state.session().action_sets.len(), base_sets);
        click(&mut rt, "act-imp");
        assert_eq!(rt.state.session().action_sets.len(), base_sets + 1);

        // 18. Studio v3 (Phases 1–4): Select & Mask, Warp Cage, Blur Gallery, Blend-If, Color Lab, Web Slices, Workspace, Symmetry
        click(&mut rt, "btn-ws");
        assert_eq!(rt.state.workspace_preset, 1);
        click(&mut rt, "btn-sym");
        assert_eq!(rt.state.session().symmetry_mode, rattlecraft_engine::studio_pro3::SymmetryMode::Vertical);

        rt.update(|s, tx| {
            let ev = KeyEvent { key: Key::Command('r'), mods: Mods { alt: true, ..Mods::default() } };
            assert!(on_key(s, &ev, tx));
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::SelectAndMask));
        click(&mut rt, "sm-alpha");
        assert!(!rt.state.session().alpha_channels.is_empty());
        click(&mut rt, "sm-ok");
        assert_eq!(rt.state.modal, None);

        rt.update(|s, _| s.open_warp_cage());
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::WarpCage));
        click(&mut rt, "wc-p-Arc");
        click(&mut rt, "wc-ok");
        assert_eq!(rt.state.modal, None);

        rt.update(|s, _| s.open_blur_gallery());
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::BlurGallery));
        click(&mut rt, "bg-m-Spin");
        click(&mut rt, "bg-ok");
        assert_eq!(rt.state.modal, None);

        rt.update(|s, _| s.modal = Some(ActiveModal::BlendIf));
        rt.frame(1.0 / 60.0);
        click(&mut rt, "ext-bv");
        click(&mut rt, "bi-ok");
        assert_eq!(rt.state.modal, None);

        rt.update(|s, _| s.open_color_lab());
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::ColorLab));
        click(&mut rt, "cl-lut-Kodak 2383");
        click(&mut rt, "cl-apply-lut");
        assert_eq!(rt.state.modal, None);

        let ws_dir = format!("{tmp_dir}/slices");
        rt.state.slices_dir_edit = TextEdit::new(&ws_dir);
        rt.update(|s, _| s.modal = Some(ActiveModal::WebSlices));
        rt.frame(1.0 / 60.0);
        click(&mut rt, "ws-ok");
        assert_eq!(rt.state.modal, None);
        assert!(std::path::Path::new(&ws_dir).exists());

        // 19. Studio v4: Pressure Curve, Symmetry Brush Mirror, Quick Select, Timed Autosave, Timeline/GIF, 3D Studio, AI Studio, Shader VM, Print Queue
        click(&mut rt, "btn-pen");
        assert_eq!(rt.state.session().pressure_curve, rattlecraft_engine::studio_pro4::PressureCurve::Firm);

        // Symmetry brush mirroring on a fresh blank layer
        rt.update(|s, _| {
            s.dispatch("select.deselect", json!({}));
            s.dispatch("layer.new.layer", json!({}));
            s.session_mut().symmetry_mode = rattlecraft_engine::studio_pro3::SymmetryMode::Vertical;
            s.session_mut().foreground = rattlecraft_engine::color::Rgba8::new(255, 64, 128, 255);
            s.tool = Tool::Brush;
            s.brush_radius = 12;
            s.brush_opacity = 255;
            s.session_mut().pressure_curve = rattlecraft_engine::studio_pro4::PressureCurve::Off;
            let (dw, dh) = (s.session().doc.w, s.session().doc.h);
            let x0 = (dw / 4) as f32;
            let y0 = (dh / 3) as f32;
            let x1 = x0 + 20.0;
            let y1 = y0 + 20.0;
            s.brush_hardness = 100;
            let p0s = rattlecraft_engine::studio_pro3::symmetry_points(s.session().symmetry_mode, x0, y0, dw, dh);
            let p1s = rattlecraft_engine::studio_pro3::symmetry_points(s.session().symmetry_mode, x1, y1, dw, dh);
            assert_eq!(p0s.len(), 2);
            let bp = s.current_brush_params();
            for ((ax, ay), (bx, by)) in p0s.into_iter().zip(p1s.into_iter()) {
                s.session_mut().paint_stroke(ax.round() as i32, ay.round() as i32, bx.round() as i32, by.round() as i32, bp);
            }
            let act = s.session().active_layer_idx();
            let mx = ((x0 + x1) * 0.5).round() as u32;
            let my = ((y0 + y1) * 0.5).round() as u32;
            let lp = s.session().doc.layers[act].pixels.get_pixel(mx, my);
            let rp = s.session().doc.layers[act].pixels.get_pixel(dw - 1 - mx, my);
            assert!(lp.a > 128 && rp.a > 128 && lp.a == rp.a, "symmetry brush must paint both sides: dw={dw} dh={dh} mx={mx} my={my} lp={lp:?} rp={rp:?} act={act} layers={}", s.session().doc.layers.len());
        });

        // Quick Select tool stroke
        rt.update(|s, _| {
            s.dispatch("select.deselect", json!({}));
            s.tool = Tool::QuickSelect;
            s.session_mut().quick_select_at(480, 120, 24, 48, true);
            assert!(s.session().doc.has_selection);
        });

        // Timed autosave (disable headless guard temporarily in unit check via direct interval test)
        let auto_path = format!("{tmp_dir}/auto.rcraft");
        rt.state.session_mut().autosave_path = auto_path.clone();
        rt.state.session_mut().dirty = true;
        rt.state.dispatch("file.autosave", json!({"path": auto_path}));
        assert!(std::path::Path::new(&auto_path).exists());
        rt.state.dispatch("file.restoreAutosave", json!({"path": auto_path}));

        // Timeline + animated GIF89a export
        let gif_path = format!("{tmp_dir}/anim.gif");
        rt.update(|s, _| s.open_timeline());
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::Timeline));
        let f0 = rt.state.session().timeline.frames.len();
        click(&mut rt, "tl-add");
        assert_eq!(rt.state.session().timeline.frames.len(), f0 + 1);
        rt.state.gif_path_edit = TextEdit::new(&gif_path);
        rt.frame(1.0 / 60.0);
        click(&mut rt, "tl-export");
        let gif_bytes = std::fs::read(&gif_path).expect("gif written");
        assert!(gif_bytes.starts_with(b"GIF89a") && gif_bytes.len() > 100);
        click(&mut rt, "tl-close");
        assert_eq!(rt.state.modal, None);

        // 3D Studio + Stamp
        let layers_before = rt.state.session().doc.layers.len();
        rt.update(|s, _| s.open_studio_3d());
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::Studio3d));
        click(&mut rt, "s3d-m-Cube");
        click(&mut rt, "s3d-stamp");
        assert_eq!(rt.state.modal, None);
        assert_eq!(rt.state.session().doc.layers.len(), layers_before + 1);

        // AI Studio + Select Subject
        rt.update(|s, _| s.open_ai_studio());
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::AiStudio));
        click(&mut rt, "ai-pv-subject");
        click(&mut rt, "ai-do-subject");
        assert_eq!(rt.state.modal, None);
        assert!(rt.state.session().doc.has_selection);

        // Shader Plugin VM Lab
        rt.update(|s, _| s.open_shader_lab());
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::ShaderLab));
        click(&mut rt, "sh-p-1");
        click(&mut rt, "sh-apply");
        assert_eq!(rt.state.modal, None);

        // Print Queue / Spooler
        rt.update(|s, _| s.modal = Some(ActiveModal::PrintQueue));
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.modal, Some(ActiveModal::PrintQueue));
        click(&mut rt, "pq-submit");
        assert!(!rt.state.session().print_queue.jobs.is_empty());
        let sp = rt.state.session().print_queue.jobs[0].spool_path.clone();
        assert!(std::path::Path::new(&sp).exists());
        let _ = std::fs::remove_file(&sp);
        click(&mut rt, "pq-close");
        assert_eq!(rt.state.modal, None);

        let _ = std::fs::remove_dir_all(tmp_dir);
    }
}
