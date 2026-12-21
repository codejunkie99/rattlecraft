//! Full-fledged Pro Photo Editor workspace view for RattleCraft in `anomalyco/rune`
//! (Rune by OpenCode). Every single toolbar button, menu item, layer control, FX slider,
//! adjustment editor, type editor, shape editor, fill editor, color picker, history jump,
//! action recorder, ruler, grid, and 4-direction pan operates live on the Rattle core.

use rattlecraft_engine::color::{BlendMode, Rgba8};
use rattlecraft_engine::doc::{AdjustmentParams, FillSpec, LayerKind, ShapeKind};
use rattlecraft_engine::paint::GradientKind;
use rattlecraft_engine::session::StudioSession;
use rattlecraft_engine::text_engine::{TextAlign, TypeFont};
use rune::{
    Color, Cursor, Cx, Drag, El, Icon, ImageFilter, LineCap, Phase, PointerEvent, ScrollSpec,
    Shape, SurfaceFit, WheelEvent, canvas, col, el, icon, row, text,
};
use rune_kit::{Kit, TextInput};
use serde_json::json;

use crate::overlays::{menu_overlay, modal_overlay, toast_stack};
use rattlecraft_engine::tools_ext::RetouchMode;
use crate::state::{ActiveMenu, ActiveModal, AppState, HistChannel, LayerFilter, RightTab, Tool};
use crate::theme::{
    IC_BLUR, IC_BRUSH, IC_BUCKET, IC_BURN, IC_CLOSE, IC_COPY, IC_CROP, IC_DODGE, IC_DOWN,
    IC_ELLIPSE_SEL, IC_ERASER, IC_EXPORT, IC_EYE, IC_EYE_OFF, IC_EYEDROP, IC_FOLDER, IC_GRADIENT,
    IC_HAND, IC_LASSO, IC_LAYERS, IC_MAGIC_ERASE, IC_MARQUEE, IC_MASK, IC_MERGE, IC_MOON, IC_MOVE,
    IC_PEN, IC_PENCIL, IC_PLUS, IC_QUICK_MASK, IC_REDO, IC_RULER, IC_SEARCH, IC_SHAPE, IC_SHARPEN,
    IC_SHIELD, IC_SMUDGE, IC_SPARKLES, IC_SPONGE, IC_STAMP, IC_SUN, IC_SWAP, IC_TRASH, IC_TYPE,
    IC_ART_HIST, IC_COL_REPLACE, IC_HEAL, IC_MAG_LASSO, IC_MIXER, IC_PATCH, IC_RED_EYE, IC_SPOT_HEAL, IC_TRANSFORM, IC_UNDO, IC_UP, IC_WAND, IC_ZOOM, PRO_SWATCHES, StudioTheme, TY_MICRO, TY_MONO, TY_TINY, TY_UI,
    TY_UI_SEMI, rgb, rgba,
};

fn to_rune_color(c: Rgba8) -> Color {
    rgba(c.r, c.g, c.b, c.a as f32 / 255.0)
}

fn mini_btn(key: &str, ic: &'static Icon, active: bool, t: &StudioTheme) -> El {
    row()
        .key(key.to_string())
        .size(26.0, 26.0)
        .radius(5.0)
        .center()
        .fill(if active { t.active_tint } else { Color::TRANSPARENT })
        .hover(t.hover)
        .hit()
        .child(icon(ic, 14.0).color(if active { t.accent } else { t.text_secondary }))
}

fn chip(key: &str, label: &str, active: bool, t: &StudioTheme) -> El {
    row()
        .key(key.to_string())
        .h(22.0)
        .px(7.0)
        .radius(4.0)
        .center()
        .fill(if active { t.active_tint } else { t.card_bg })
        .border(1.0, if active { t.accent } else { t.border })
        .hover(t.hover)
        .hit()
        .child(text(label.to_string()).font(TY_MICRO).color(if active { t.accent } else { t.text_secondary }))
}

fn prop_stepper(
    key: &str,
    label: &str,
    val: String,
    t: &StudioTheme,
    on_dec: impl Fn(&mut AppState) + 'static,
    on_inc: impl Fn(&mut AppState) + 'static,
) -> El {
    row()
        .w_full()
        .h(24.0)
        .items_center()
        .justify_between()
        .child(text(label.to_string()).font(TY_TINY).color(t.text_secondary))
        .child(
            row()
                .gap(4.0)
                .items_center()
                .child(chip(&format!("{key}-d"), "−", false, t).on_press(on_dec))
                .child(
                    el().w(52.0)
                        .h(22.0)
                        .center()
                        .radius(4.0)
                        .fill(t.input_bg)
                        .border(1.0, t.border)
                        .child(text(val).font(TY_MONO).color(t.text)),
                )
                .child(chip(&format!("{key}-i"), "+", false, t).on_press(on_inc)),
        )
}

fn top_menu_bar(s: &AppState, t: &StudioTheme) -> El {
    let menus = [
        (ActiveMenu::File, "File"),
        (ActiveMenu::Edit, "Edit"),
        (ActiveMenu::Image, "Image"),
        (ActiveMenu::Layer, "Layer"),
        (ActiveMenu::Type, "Type"),
        (ActiveMenu::Select, "Select"),
        (ActiveMenu::Filter, "Filter"),
        (ActiveMenu::View, "View"),
        (ActiveMenu::Help, "Help"),
    ];
    let mut left = row().items_center().gap(2.0);
    left = left.child(
        row()
            .size(22.0, 22.0)
            .mr(6.0)
            .radius(6.0)
            .center()
            .fill(t.accent)
            .child(text("R").font(TY_UI_SEMI).color(Color::WHITE)),
    );
    for (m, lbl) in menus {
        let open = s.active_menu == Some(m);
        left = left.child(
            row()
                .key(format!("menu-{lbl}"))
                .h(24.0)
                .px(8.0)
                .radius(5.0)
                .center()
                .fill(if open { t.active_tint } else { Color::TRANSPARENT })
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.active_menu = if st.active_menu == Some(m) { None } else { Some(m) };
                })
                .child(text(lbl).font(TY_UI).color(if open { t.accent } else { t.text_secondary })),
        );
    }

    let palette_pill = row()
        .key("btn-palette")
        .h(24.0)
        .w(214.0)
        .px(10.0)
        .gap(6.0)
        .radius(6.0)
        .items_center()
        .justify_between()
        .fill(t.input_bg)
        .border(1.0, t.border)
        .hover(t.hover)
        .hit()
        .on_press(|st: &mut AppState| st.dispatch("edit.search", json!({})))
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(icon(&IC_SEARCH, 12.0).color(t.text_muted))
                .child(text("Search commands…").font(TY_MICRO).color(t.text_muted)),
        )
        .child(text("⌘K").font(TY_TINY).color(t.text_muted));

    let right = row()
        .items_center()
        .gap(6.0)
        .child(mini_btn("btn-undo", &IC_UNDO, false, t).on_press(|st: &mut AppState| st.dispatch("edit.undo", json!({}))))
        .child(mini_btn("btn-redo", &IC_REDO, false, t).on_press(|st: &mut AppState| st.dispatch("edit.redo", json!({}))))
        .child(
            row()
                .key("btn-proofs")
                .h(24.0)
                .px(8.0)
                .gap(5.0)
                .radius(6.0)
                .center()
                .fill(t.success_tint)
                .border(1.0, rgba(52, 211, 153, 0.35))
                .hit()
                .on_press(|st: &mut AppState| st.modal = Some(ActiveModal::Proofs))
                .child(icon(&IC_SHIELD, 12.0).color(t.success))
                .child(text("100 Proofs").font(TY_TINY).color(t.success)),
        )
        .child(
            row()
                .key("btn-ws")
                .h(24.0)
                .px(7.0)
                .radius(4.0)
                .center()
                .fill(t.input_bg)
                .border(1.0, t.border_strong)
                .hover(t.hover)
                .hit()
                .help("Cycle Workspace Layout (Essentials / Photo / Paint / Vector)")
                .on_press(|st: &mut AppState| st.cycle_workspace_preset())
                .child(text(["Ess", "Pho", "Pnt", "Vec"][s.workspace_preset as usize % 4]).font(TY_TINY).color(t.text_secondary)),
        )
        .child(
            row()
                .key("btn-sym")
                .h(24.0)
                .px(7.0)
                .radius(4.0)
                .center()
                .fill(if s.session().symmetry_mode != rattlecraft_engine::studio_pro3::SymmetryMode::Off { t.active_tint } else { t.input_bg })
                .border(1.0, if s.session().symmetry_mode != rattlecraft_engine::studio_pro3::SymmetryMode::Off { t.accent } else { t.border_strong })
                .hover(t.hover)
                .hit()
                .help("Cycle Symmetry Painting (Off/V/H/Dual/R6/R8)")
                .on_press(|st: &mut AppState| st.dispatch("view.cycleSymmetry", json!({})))
                .child(text(s.session().symmetry_mode.label()).font(TY_TINY).color(if s.session().symmetry_mode != rattlecraft_engine::studio_pro3::SymmetryMode::Off { t.accent } else { t.text_secondary })),
        )
        .child(
            row()
                .key("btn-pen")
                .h(24.0)
                .px(7.0)
                .radius(4.0)
                .center()
                .fill(if s.session().pressure_curve != rattlecraft_engine::studio_pro4::PressureCurve::Off { t.active_tint } else { t.input_bg })
                .border(1.0, if s.session().pressure_curve != rattlecraft_engine::studio_pro4::PressureCurve::Off { t.accent } else { t.border_strong })
                .hover(t.hover)
                .hit()
                .help("Cycle Velocity-Sensitive Stylus Pressure Curve")
                .on_press(|st: &mut AppState| st.dispatch("view.cyclePressureCurve", json!({})))
                .child(text(s.session().pressure_curve.label()).font(TY_TINY).color(if s.session().pressure_curve != rattlecraft_engine::studio_pro4::PressureCurve::Off { t.accent } else { t.text_secondary })),
        )
        .child(
            row()
                .key("btn-theme")
                .h(24.0)
                .px(7.0)
                .gap(4.0)
                .radius(4.0)
                .center()
                .fill(t.input_bg)
                .border(1.0, t.border_strong)
                .hover(t.hover)
                .hit()
                .on_press(|st: &mut AppState| st.cycle_palette())
                .child(icon(if t.dark { &IC_SUN } else { &IC_MOON }, 11.0).color(t.text_secondary))
                .child(text(s.palette.short_label()).font(TY_TINY).color(t.text_secondary)),
        )
        .child(
            row()
                .key("btn-export")
                .h(24.0)
                .px(11.0)
                .gap(5.0)
                .radius(6.0)
                .center()
                .fill(t.accent)
                .hover(t.accent_hover)
                .hit()
                .on_press(|st: &mut AppState| st.dispatch("file.export.exportAs", json!({})))
                .child(icon(&IC_EXPORT, 12.0).color(Color::WHITE))
                .child(text("Export").font(TY_UI_SEMI).color(Color::WHITE)),
        );

    row()
        .w_full()
        .h(32.0)
        .px(10.0)
        .items_center()
        .justify_between()
        .fill(t.bar_bg)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
        .child(left)
        .child(palette_pill)
        .child(right)
}

fn tool_options_bar(s: &AppState, t: &StudioTheme) -> El {
    let mut bar = row()
        .key(format!("optbar-{:?}", s.tool))
        .w_full()
        .h(32.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .fill(t.panel_bg)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
        .child(text(format!("{} ({})", s.tool.label(), s.tool.shortcut())).font(TY_UI_SEMI).color(t.text));

    match s.tool {
        Tool::SpotHealing | Tool::HealingBrush | Tool::RedEye | Tool::Brush | Tool::Pencil | Tool::MixerBrush | Tool::ArtHistory | Tool::ColorReplace | Tool::CloneStamp | Tool::Eraser | Tool::BlurTool | Tool::SharpenTool | Tool::Smudge | Tool::Dodge | Tool::Burn | Tool::Sponge => {
            bar = bar
                .child(text("Size").font(TY_MICRO).color(t.text_muted))
                .child(chip("br-dec", "−", false, t).on_press(|st: &mut AppState| st.brush_radius = st.brush_radius.saturating_sub(2).max(1)))
                .child(text(format!("{}px", s.brush_radius)).font(TY_MONO).color(t.text))
                .child(chip("br-inc", "+", false, t).on_press(|st: &mut AppState| st.brush_radius = (st.brush_radius + 4).min(160)))
                .child(chip("br-4", "4", s.brush_radius == 4, t).on_press(|st: &mut AppState| st.brush_radius = 4))
                .child(chip("br-14", "14", s.brush_radius == 14, t).on_press(|st: &mut AppState| st.brush_radius = 14))
                .child(chip("br-30", "30", s.brush_radius == 30, t).on_press(|st: &mut AppState| st.brush_radius = 30))
                .child(chip("br-56", "56", s.brush_radius == 56, t).on_press(|st: &mut AppState| st.brush_radius = 56));
            if s.tool == Tool::Pencil {
                bar = bar.child(text("Hard edge 100%").font(TY_MICRO).color(t.text_muted));
            } else {
                bar = bar
                    .child(text(format!("Hardness {}%", s.brush_hardness)).font(TY_MICRO).color(t.text_muted))
                    .child(chip("bh-soft", "Soft", s.brush_hardness < 50, t).on_press(|st: &mut AppState| st.brush_hardness = 25))
                    .child(chip("bh-hard", "Hard", s.brush_hardness >= 50, t).on_press(|st: &mut AppState| st.brush_hardness = 95));
            }
            bar = bar
                .child(text("Opacity").font(TY_MICRO).color(t.text_muted))
                .child(chip("bo-dec", "−", false, t).on_press(|st: &mut AppState| st.brush_opacity = st.brush_opacity.saturating_sub(25).max(15)))
                .child(text(format!("{}%", (s.brush_opacity as u32 * 100) / 255)).font(TY_MONO).color(t.text))
                .child(chip("bo-inc", "+", false, t).on_press(|st: &mut AppState| st.brush_opacity = st.brush_opacity.saturating_add(25)));
            if s.tool == Tool::HealingBrush {
                bar = bar.child(chip("heal-pick", if s.heal_pick_mode { "Pick Src ●" } else { "Set Source" }, s.heal_pick_mode, t).on_press(|st: &mut AppState| st.heal_pick_mode = !st.heal_pick_mode));
            }
            if s.tool == Tool::CloneStamp {
                let src_txt = s.clone_src.map_or("unset".to_string(), |(x, y)| format!("({x},{y})"));
                bar = bar
                    .child(chip("cs-pick", "Set Source", s.clone_pick_mode, t).on_press(|st: &mut AppState| st.clone_pick_mode = !st.clone_pick_mode))
                    .child(text(format!("Src {src_txt}")).font(TY_MONO).color(t.text_secondary));
            }
            if s.tool == Tool::Sponge {
                bar = bar
                    .child(chip("sp-sat", "Sat", s.sponge_sat, t).on_press(|st: &mut AppState| st.sponge_sat = true))
                    .child(chip("sp-des", "Desat", !s.sponge_sat, t).on_press(|st: &mut AppState| st.sponge_sat = false));
            }
        }
        Tool::MagicEraser => {
            bar = bar
                .child(text(format!("Tol {}", s.wand_tolerance)).font(TY_MICRO).color(t.text_muted))
                .child(chip("wt-dec", "−", false, t).on_press(|st: &mut AppState| st.wand_tolerance = st.wand_tolerance.saturating_sub(8)))
                .child(chip("wt-inc", "+", false, t).on_press(|st: &mut AppState| st.wand_tolerance = st.wand_tolerance.saturating_add(8)))
                .child(chip("wand-contig", "Contiguous", s.wand_contiguous, t).on_press(|st: &mut AppState| st.wand_contiguous = !st.wand_contiguous))
                .child(text(s.tool.hint()).font(TY_MICRO).color(t.text_muted));
        }
        Tool::Lasso => {
            bar = bar
                .child(chip("sel-all", "Select All", false, t).on_press(|st: &mut AppState| st.dispatch("select.all", json!({}))))
                .child(chip("sel-inv", "Inverse", false, t).on_press(|st: &mut AppState| st.dispatch("select.inverse", json!({}))))
                .child(chip("sel-none", "Deselect", false, t).on_press(|st: &mut AppState| st.dispatch("select.deselect", json!({}))))
                .child(text(s.tool.hint()).font(TY_MICRO).color(t.text_muted));
        }
        Tool::Pen => {
            bar = bar
                .child(text(format!("Nodes: {}", s.pen_pts.len())).font(TY_MONO).color(t.text_secondary))
                .child(chip("pen-stroke", "Stroke", true, t).on_press(|st: &mut AppState| {
                    let pts = st.pen_pts.clone();
                    let r = st.brush_radius.max(2);
                    st.session_mut().stroke_pen_path(&pts, pts.len() >= 3, r);
                    st.recomposite();
                }))
                .child(chip("pen-fill", "Fill", false, t).on_press(|st: &mut AppState| {
                    let pts = st.pen_pts.clone();
                    st.session_mut().fill_pen_path(&pts);
                    st.recomposite();
                }))
                .child(chip("pen-sel", "→ Select", false, t).on_press(|st: &mut AppState| {
                    let pts = st.pen_pts.clone();
                    st.session_mut().apply_lasso_selection(&pts);
                    st.recomposite();
                }))
                .child(chip("pen-clr", "Clear", false, t).on_press(|st: &mut AppState| st.pen_pts.clear()));
        }
        Tool::Ruler => {
            if let Some(([ax, ay], [bx, by])) = s.ruler_line {
                let dx = bx - ax;
                let dy = by - ay;
                let dist = dx.hypot(dy);
                let ang = dy.atan2(dx).to_degrees();
                bar = bar
                    .child(text(format!("ΔX {dx:.1}  ΔY {dy:.1}  L {dist:.1} px  ∠ {ang:.1}°")).font(TY_MONO).color(t.text))
                    .child(chip("rul-clr", "Clear", false, t).on_press(|st: &mut AppState| st.ruler_line = None));
            } else {
                bar = bar.child(text(s.tool.hint()).font(TY_MICRO).color(t.text_muted));
            }
        }
        Tool::MagicWand | Tool::QuickSelect | Tool::MarqueeRect | Tool::MarqueeEllipse => {
            bar = bar
                .child(text(format!("Tol {}", s.wand_tolerance)).font(TY_MICRO).color(t.text_muted))
                .child(chip("wt-dec", "−", false, t).on_press(|st: &mut AppState| st.wand_tolerance = st.wand_tolerance.saturating_sub(8)))
                .child(chip("wt-inc", "+", false, t).on_press(|st: &mut AppState| st.wand_tolerance = st.wand_tolerance.saturating_add(8)));
            if s.tool == Tool::MagicWand {
                bar = bar.child(chip("wand-contig", "Contiguous", s.wand_contiguous, t).on_press(|st: &mut AppState| st.wand_contiguous = !st.wand_contiguous));
            }
            if s.tool == Tool::QuickSelect {
                bar = bar
                    .child(text(format!("Size {}", s.brush_radius)).font(TY_MICRO).color(t.text_muted))
                    .child(chip("qs-dec", "−", false, t).on_press(|st: &mut AppState| st.brush_radius = st.brush_radius.saturating_sub(6).max(4)))
                    .child(chip("qs-inc", "+", false, t).on_press(|st: &mut AppState| st.brush_radius = (st.brush_radius + 6).min(120)));
            }
            bar = bar
                .child(chip("sel-all", "Select All", false, t).on_press(|st: &mut AppState| st.dispatch("select.all", json!({}))))
                .child(chip("sel-inv", "Inverse", false, t).on_press(|st: &mut AppState| st.dispatch("select.inverse", json!({}))))
                .child(chip("sel-none", "Deselect", false, t).on_press(|st: &mut AppState| st.dispatch("select.deselect", json!({}))));
        }
        Tool::Bucket => {
            bar = bar
                .child(text(format!("Tolerance {}", s.wand_tolerance)).font(TY_MICRO).color(t.text_muted))
                .child(chip("wt-dec", "−", false, t).on_press(|st: &mut AppState| st.wand_tolerance = st.wand_tolerance.saturating_sub(8)))
                .child(chip("wt-inc", "+", false, t).on_press(|st: &mut AppState| st.wand_tolerance = st.wand_tolerance.saturating_add(8)))
                .child(chip("wand-contig", "Contiguous", s.wand_contiguous, t).on_press(|st: &mut AppState| st.wand_contiguous = !st.wand_contiguous))
                .child(text(s.tool.hint()).font(TY_MICRO).color(t.text_muted));
        }
        Tool::Gradient => {
            bar = bar
                .child(chip("gk-lin", "Linear", matches!(s.gradient_kind, GradientKind::Linear), t).on_press(|st: &mut AppState| st.gradient_kind = GradientKind::Linear))
                .child(chip("gk-rad", "Radial", matches!(s.gradient_kind, GradientKind::Radial), t).on_press(|st: &mut AppState| st.gradient_kind = GradientKind::Radial))
                .child(chip("gk-ref", "Reflected", matches!(s.gradient_kind, GradientKind::Reflected), t).on_press(|st: &mut AppState| st.gradient_kind = GradientKind::Reflected))
                .child(chip("gk-dia", "Diamond", matches!(s.gradient_kind, GradientKind::Diamond), t).on_press(|st: &mut AppState| st.gradient_kind = GradientKind::Diamond))
                .child(text(s.tool.hint()).font(TY_MICRO).color(t.text_muted));
        }
        Tool::Shape => {
            bar = bar
                .child(chip("sk-rect", "Rect", matches!(s.shape_kind, ShapeKind::Rect), t).on_press(|st: &mut AppState| st.shape_kind = ShapeKind::Rect))
                .child(chip("sk-rr", "Rounded", matches!(s.shape_kind, ShapeKind::RoundedRect), t).on_press(|st: &mut AppState| st.shape_kind = ShapeKind::RoundedRect))
                .child(chip("sk-ell", "Ellipse", matches!(s.shape_kind, ShapeKind::Ellipse), t).on_press(|st: &mut AppState| st.shape_kind = ShapeKind::Ellipse))
                .child(chip("sk-tri", "Triangle", matches!(s.shape_kind, ShapeKind::Triangle), t).on_press(|st: &mut AppState| st.shape_kind = ShapeKind::Triangle))
                .child(chip("sk-poly", "Polygon", matches!(s.shape_kind, ShapeKind::Polygon), t).on_press(|st: &mut AppState| st.shape_kind = ShapeKind::Polygon))
                .child(chip("sk-star", "Star", matches!(s.shape_kind, ShapeKind::Star), t).on_press(|st: &mut AppState| st.shape_kind = ShapeKind::Star))
                .child(text("Radius").font(TY_MICRO).color(t.text_muted))
                .child(chip("sr-dec", "−", false, t).on_press(|st: &mut AppState| st.shape_radius = st.shape_radius.saturating_sub(4)))
                .child(text(format!("{}px", s.shape_radius)).font(TY_MONO).color(t.text))
                .child(chip("sr-inc", "+", false, t).on_press(|st: &mut AppState| st.shape_radius = (st.shape_radius + 4).min(120)));
        }
        Tool::Type => {
            bar = bar
                .child(chip("type-quick-add", "+ Insert Type Layer", true, t).on_press(|st: &mut AppState| {
                    let txt = if st.type_text_edit.text.trim().is_empty() { "RattleCraft".into() } else { st.type_text_edit.text.clone() };
                    let x = (st.session().doc.w / 4) as i32;
                    let y = (st.session().doc.h / 3) as i32;
                    st.session_mut().add_type_layer(txt, x, y, 48.0);
                    st.right_tab = RightTab::Props;
                    st.recomposite();
                }))
                .child(text(s.tool.hint()).font(TY_MICRO).color(t.text_muted));
        }
        Tool::Crop => {
            if let Some([cx, cy, cw, ch]) = s.crop_rect {
                bar = bar.child(text(format!("Box: {cw}×{ch} @ ({cx},{cy})")).font(TY_MONO).color(t.text_secondary));
            }
            bar = bar
                .child(chip("crop-apply", "Apply Crop", true, t).on_press(|st: &mut AppState| st.apply_crop()))
                .child(chip("crop-cancel", "Cancel", false, t).on_press(|st: &mut AppState| st.crop_rect = None));
        }
        Tool::Move => {
            let idx = s.session().active_layer_idx();
            let (ox, oy) = s.session().doc.layers.get(idx).map(|l| (l.offset_x, l.offset_y)).unwrap_or((0, 0));
            bar = bar
                .child(text(format!("Offset: ({ox}, {oy}) px")).font(TY_MONO).color(t.text_secondary))
                .child(chip("mv-reset", "Reset Offset", false, t).on_press(|st: &mut AppState| {
                    let i = st.session().active_layer_idx();
                    if let Some(l) = st.session_mut().doc.layers.get_mut(i) {
                        l.offset_x = 0;
                        l.offset_y = 0;
                    }
                    st.recomposite();
                }))
                .child(text(s.tool.hint()).font(TY_MICRO).color(t.text_muted));
        }
        Tool::Hand => {
            bar = bar
                .child(text(format!("Pan: ({:.0}, {:.0})", s.pan[0], s.pan[1])).font(TY_MONO).color(t.text_secondary))
                .child(chip("hand-center", "Center View", false, t).on_press(|st: &mut AppState| st.pan = [0.0, 0.0]))
                .child(text(s.tool.hint()).font(TY_MICRO).color(t.text_muted));
        }
        Tool::Zoom => {
            bar = bar
                .child(chip("z-out", "−", false, t).on_press(|st: &mut AppState| st.dispatch("view.zoomOut", json!({}))))
                .child(text(format!("{}%", (s.zoom * 100.0).round() as u32)).font(TY_MONO).color(t.text))
                .child(chip("z-in", "+", false, t).on_press(|st: &mut AppState| st.dispatch("view.zoomIn", json!({}))))
                .child(chip("z-fit", "Fit", false, t).on_press(|st: &mut AppState| st.dispatch("view.fitOnScreen", json!({}))))
                .child(chip("z-100", "100%", false, t).on_press(|st: &mut AppState| st.dispatch("view.actualPixels", json!({}))));
        }
        Tool::MagneticLasso => {
            bar = bar
                .child(chip("ml-clr", "Clear Path", false, t).on_press(|st: &mut AppState| st.lasso_pts.clear()))
                .child(text("Drag near edges to snap via Sobel gradients").font(TY_MICRO).color(t.text_muted));
        }
        Tool::PatchTool => {
            bar = bar
                .child(text(s.tool.hint()).font(TY_MICRO).color(t.text_muted));
        }
        Tool::FreeTransform => {
            let tf = s.tf_active;
            bar = bar
                .child(text(format!("Scale {:.0}%", tf.scale_x * 100.0)).font(TY_MONO).color(t.text))
                .child(chip("tf-sm", "−10%", false, t).on_press(|st: &mut AppState| { st.tf_active.scale_x = (st.tf_active.scale_x - 0.1).max(0.2); st.tf_active.scale_y = st.tf_active.scale_x; st.preview_free_transform(); }))
                .child(chip("tf-lg", "+10%", false, t).on_press(|st: &mut AppState| { st.tf_active.scale_x = (st.tf_active.scale_x + 0.1).min(4.0); st.tf_active.scale_y = st.tf_active.scale_x; st.preview_free_transform(); }))
                .child(text(format!("Rot {:.0}°", tf.rotate_deg)).font(TY_MONO).color(t.text))
                .child(chip("tf-rl", "−15°", false, t).on_press(|st: &mut AppState| { st.tf_active.rotate_deg -= 15.0; st.preview_free_transform(); }))
                .child(chip("tf-rr", "+15°", false, t).on_press(|st: &mut AppState| { st.tf_active.rotate_deg += 15.0; st.preview_free_transform(); }))
                .child(chip("tf-sk", format!("Skew {:.0}°", tf.skew_x_deg).as_str(), tf.skew_x_deg.abs() > 0.1, t).on_press(|st: &mut AppState| { st.tf_active.skew_x_deg = if st.tf_active.skew_x_deg > 10.0 { 0.0 } else { st.tf_active.skew_x_deg + 10.0 }; st.preview_free_transform(); }))
                .child(chip("tf-fh", "Flip H", tf.flip_h, t).on_press(|st: &mut AppState| { st.tf_active.flip_h = !st.tf_active.flip_h; st.preview_free_transform(); }))
                .child(chip("tf-apply", "Apply", true, t).on_press(|st: &mut AppState| st.commit_free_transform()))
                .child(chip("tf-cancel", "Cancel", false, t).on_press(|st: &mut AppState| st.cancel_free_transform()));
        }
        Tool::Eyedropper => {
            let c = s.sampled_rgba;
            bar = bar
                .child(el().size(14.0, 14.0).radius(3.0).fill(to_rune_color(c)).border(1.0, t.border_strong))
                .child(text(format!("#{:02X}{:02X}{:02X} ({}, {}, {})", c.r, c.g, c.b, c.r, c.g, c.b)).font(TY_MONO).color(t.text))
                .child(text(s.tool.hint()).font(TY_MICRO).color(t.text_muted));
        }
    }
    bar
}

fn doc_tab_bar(s: &AppState, t: &StudioTheme) -> El {
    let mut tabs = row()
        .w_full()
        .h(26.0)
        .px(0.0)
        .gap(1.0)
        .items_end()
        .fill(t.tab_strip)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border);

    let can_close = s.tabs.len() > 1;
    for (i, sess) in s.tabs.iter().enumerate() {
        let active = i == s.active_tab;
        let dirty_dot = if sess.dirty { " •" } else { "" };
        let mut tab = row()
            .key(format!("tab-{i}"))
            .h(25.0)
            .px(12.0)
            .gap(6.0)
            .radius(0.0)
            .items_center()
            .fill(if active { t.panel_bg } else { t.tab_strip })
            .border_sides(if active { [1.0, 1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0, 0.0] }, t.border)
            .hover(t.hover)
            .hit()
            .on_press(move |st: &mut AppState| {
                st.active_tab = i;
                let nm = st.session().layer_name(st.session().active_layer_idx());
                st.rename_edit = rune::TextEdit::new(nm);
                st.recomposite();
            })
            .child(
                text(format!("{}{} @ {}% ({})", sess.title, dirty_dot, (s.zoom * 100.0).round() as u32, sess.mode_badge()))
                    .font(TY_MICRO)
                    .color(if active { t.text } else { t.text_muted }),
            );
        if can_close {
            tab = tab.child(
                row()
                    .key(format!("tab-close-{i}"))
                    .size(14.0, 14.0)
                    .radius(3.0)
                    .center()
                    .hover(t.hover)
                    .hit()
                    .on_press(move |st: &mut AppState| st.close_tab(i))
                    .child(icon(&IC_CLOSE, 9.0).color(t.text_muted)),
            );
        }
        tabs = tabs.child(tab);
    }
    tabs.child(
        mini_btn("tab-new", &IC_PLUS, false, t).on_press(|st: &mut AppState| st.modal = Some(ActiveModal::NewDoc)),
    )
}

fn left_toolbar(s: &AppState, t: &StudioTheme) -> El {
    let sections: &[&[(Tool, &'static Icon)]] = &[
        &[(Tool::Move, &IC_MOVE)],
        &[
            (Tool::MarqueeRect, &IC_MARQUEE),
            (Tool::MarqueeEllipse, &IC_ELLIPSE_SEL),
            (Tool::Lasso, &IC_LASSO),
            (Tool::MagneticLasso, &IC_MAG_LASSO),
            (Tool::MagicWand, &IC_WAND),
            (Tool::QuickSelect, &IC_SPARKLES),
            (Tool::Crop, &IC_CROP),
            (Tool::Eyedropper, &IC_EYEDROP),
            (Tool::Ruler, &IC_RULER),
        ],
        &[
            (Tool::SpotHealing, &IC_SPOT_HEAL),
            (Tool::HealingBrush, &IC_HEAL),
            (Tool::PatchTool, &IC_PATCH),
            (Tool::RedEye, &IC_RED_EYE),
            (Tool::Brush, &IC_BRUSH),
            (Tool::Pencil, &IC_PENCIL),
            (Tool::MixerBrush, &IC_MIXER),
            (Tool::ArtHistory, &IC_ART_HIST),
            (Tool::ColorReplace, &IC_COL_REPLACE),
            (Tool::CloneStamp, &IC_STAMP),
            (Tool::Eraser, &IC_ERASER),
            (Tool::MagicEraser, &IC_MAGIC_ERASE),
            (Tool::Bucket, &IC_BUCKET),
            (Tool::Gradient, &IC_GRADIENT),
            (Tool::BlurTool, &IC_BLUR),
            (Tool::SharpenTool, &IC_SHARPEN),
            (Tool::Smudge, &IC_SMUDGE),
            (Tool::Dodge, &IC_DODGE),
            (Tool::Burn, &IC_BURN),
            (Tool::Sponge, &IC_SPONGE),
        ],
        &[(Tool::Pen, &IC_PEN), (Tool::Shape, &IC_SHAPE), (Tool::Type, &IC_TYPE), (Tool::FreeTransform, &IC_TRANSFORM)],
        &[(Tool::Hand, &IC_HAND), (Tool::Zoom, &IC_ZOOM)],
    ];

    let mut grid = col().w_full().gap(2.5).items_center();
    for (si, section) in sections.iter().enumerate() {
        if si > 0 {
            grid = grid.child(el().w(42.0).h(1.0).my(1.5).fill(t.border));
        }
        for pair in section.chunks(2) {
            let mut r = row().gap(3.0).items_center();
            for &(tool, ic) in pair {
                let active = s.tool == tool;
                r = r.child(
                    row()
                        .key(format!("tool-{}", tool.label()))
                        .size(23.0, 20.0)
                        .radius(3.0)
                        .center()
                        .help(format!("{} ({})", tool.label(), tool.shortcut()))
                        .fill(if active { t.dock_bg } else { Color::TRANSPARENT })
                        .border(1.0, if active { t.border_strong } else { Color::TRANSPARENT })
                        .hover(t.hover)
                        .cursor(Cursor::Pointer)
                        .hit()
                        .on_press(move |st: &mut AppState| st.tool = tool)
                        .child(icon(ic, 14.0).color(if active { t.accent } else { t.text_secondary })),
                );
            }
            if pair.len() == 1 {
                r = r.child(el().size(23.0, 20.0));
            }
            grid = grid.child(r);
        }
    }

    let fg = to_rune_color(s.session().foreground);
    let bg = to_rune_color(s.session().background);
    let swatches = col()
        .mt(10.0)
        .items_center()
        .gap(5.0)
        .child(el().w(44.0).h(1.0).fill(t.border))
        .child(
            el().size(36.0, 36.0)
                .child(
                    el().key("btn-pick-bg")
                        .size(22.0, 22.0)
                        .radius(4.0)
                        .fill(bg)
                        .border(if s.edit_bg_color { 2.0 } else { 1.0 }, if s.edit_bg_color { t.accent } else { t.border_strong })
                        .absolute(13.0, 13.0)
                        .hit()
                        .on_press(|st: &mut AppState| {
                            st.edit_bg_color = true;
                            let c = st.session().background;
                            st.hex_edit = rune::TextEdit::new(format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b));
                            st.right_tab = RightTab::Color;
                        }),
                )
                .child(
                    el().key("btn-pick-fg")
                        .size(22.0, 22.0)
                        .radius(4.0)
                        .fill(fg)
                        .border(if !s.edit_bg_color { 2.0 } else { 1.0 }, if !s.edit_bg_color { Color::WHITE } else { t.border_strong })
                        .absolute(1.0, 1.0)
                        .hit()
                        .on_press(|st: &mut AppState| {
                            st.edit_bg_color = false;
                            let c = st.session().foreground;
                            st.hex_edit = rune::TextEdit::new(format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b));
                            st.right_tab = RightTab::Color;
                        }),
                ),
        )
        .child(
            row()
                .gap(4.0)
                .child(
                    row()
                        .key("btn-swap-colors")
                        .size(22.0, 20.0)
                        .radius(4.0)
                        .center()
                        .hover(t.hover)
                        .hit()
                        .on_press(|st: &mut AppState| st.swap_fg_bg())
                        .child(icon(&IC_SWAP, 11.0).color(t.text_muted)),
                )
                .child(
                    row()
                        .key("btn-reset-colors")
                        .size(22.0, 20.0)
                        .radius(4.0)
                        .center()
                        .hover(t.hover)
                        .hit()
                        .on_press(|st: &mut AppState| st.reset_fg_bg())
                        .child(text("D").font(TY_TINY).color(t.text_muted)),
                ),
        );

    col()
        .w(62.0)
        .h_full()
        .py(8.0)
        .items_center()
        .fill(t.panel_bg)
        .border_sides([0.0, 1.0, 0.0, 0.0], t.border)
        .child(grid)
        .child(swatches)
        .child(
            row()
                .key("btn-quick-mask")
                .mt(6.0)
                .size(28.0, 22.0)
                .radius(3.0)
                .center()
                .help("Quick Mask Mode (Q)")
                .fill(if s.quick_mask { rgba(235, 45, 65, 0.35) } else { Color::TRANSPARENT })
                .border(1.0, if s.quick_mask { rgb(235, 65, 85) } else { t.border })
                .hover(t.hover)
                .hit()
                .on_press(|st: &mut AppState| st.dispatch("view.toggleQuickMask", json!({})))
                .child(icon(&IC_QUICK_MASK, 13.0).color(if s.quick_mask { rgb(255, 110, 125) } else { t.text_secondary })),
        )
}

fn doc_overlay_shape(s: &AppState, disp_w: f32, disp_h: f32) -> Shape {
    let mut sh = Shape::new();
    let dw = s.session().doc.w.max(1) as f32;
    let dh = s.session().doc.h.max(1) as f32;
    let sx = disp_w / dw;
    let sy = disp_h / dh;

    if s.show_grid {
        let step = (32.0 * sx).max(8.0);
        let mut x = step;
        while x < disp_w {
            sh = sh.line([x, 0.0], [x, disp_h], 1.0, LineCap::Butt, rgba(255, 255, 255, 0.14));
            x += step;
        }
        let mut y = step;
        while y < disp_h {
            sh = sh.line([0.0, y], [disp_w, y], 1.0, LineCap::Butt, rgba(255, 255, 255, 0.14));
            y += step;
        }
    }

    if let Some([cx, cy, cw, ch]) = s.crop_rect {
        let x0 = cx as f32 * sx;
        let y0 = cy as f32 * sy;
        let x1 = (cx + cw) as f32 * sx;
        let y1 = (cy + ch) as f32 * sy;
        let w = x1 - x0;
        let h = y1 - y0;
        sh = sh.line([x0, y0], [x1, y0], 1.5, LineCap::Butt, Color::WHITE);
        sh = sh.line([x1, y0], [x1, y1], 1.5, LineCap::Butt, Color::WHITE);
        sh = sh.line([x1, y1], [x0, y1], 1.5, LineCap::Butt, Color::WHITE);
        sh = sh.line([x0, y1], [x0, y0], 1.5, LineCap::Butt, Color::WHITE);
        for f in [1.0 / 3.0, 2.0 / 3.0] {
            sh = sh.line([x0 + w * f, y0], [x0 + w * f, y1], 1.0, LineCap::Butt, rgba(255, 255, 255, 0.55));
            sh = sh.line([x0, y0 + h * f], [x1, y0 + h * f], 1.0, LineCap::Butt, rgba(255, 255, 255, 0.55));
        }
        let handles = [
            [x0, y0], [(x0 + x1) * 0.5, y0], [x1, y0],
            [x0, (y0 + y1) * 0.5], [x1, (y0 + y1) * 0.5],
            [x0, y1], [(x0 + x1) * 0.5, y1], [x1, y1],
        ];
        for [hx, hy] in handles {
            sh = sh.rect([hx - 4.0, hy - 4.0, 8.0, 8.0], Color::WHITE);
        }
    }

    if let (Some(a), Some(b)) = (s.drag_origin, s.drag_current) {
        let ax = a[0] * sx;
        let ay = a[1] * sy;
        let bx = b[0] * sx;
        let by = b[1] * sy;
        match s.tool {
            Tool::Gradient => {
                sh = sh.line([ax, ay], [bx, by], 2.0, LineCap::Round, rgb(56, 189, 248));
                sh = sh.rect([ax - 3.0, ay - 3.0, 6.0, 6.0], Color::WHITE);
                sh = sh.rect([bx - 3.0, by - 3.0, 6.0, 6.0], rgb(56, 189, 248));
            }
            Tool::MarqueeRect | Tool::MarqueeEllipse | Tool::Shape => {
                let x0 = ax.min(bx);
                let y0 = ay.min(by);
                let x1 = ax.max(bx);
                let y1 = ay.max(by);
                sh = sh.line([x0, y0], [x1, y0], 1.5, LineCap::Butt, rgb(59, 130, 246));
                sh = sh.line([x1, y0], [x1, y1], 1.5, LineCap::Butt, rgb(59, 130, 246));
                sh = sh.line([x1, y1], [x0, y1], 1.5, LineCap::Butt, rgb(59, 130, 246));
                sh = sh.line([x0, y1], [x0, y0], 1.5, LineCap::Butt, rgb(59, 130, 246));
            }
            _ => {}
        }
    }

    if s.show_guides {
        let guide_col = rgba(56, 224, 255, 0.82);
        for g in &s.session().doc.guides {
            if g.horizontal {
                let gy = g.pos_px as f32 * sy;
                if gy >= 0.0 && gy <= disp_h {
                    sh = sh.line([0.0, gy], [disp_w, gy], 1.0, LineCap::Butt, guide_col);
                }
            } else {
                let gx = g.pos_px as f32 * sx;
                if gx >= 0.0 && gx <= disp_w {
                    sh = sh.line([gx, 0.0], [gx, disp_h], 1.0, LineCap::Butt, guide_col);
                }
            }
        }
    }

    let sym = s.session().symmetry_mode;
    if sym != rattlecraft_engine::studio_pro3::SymmetryMode::Off {
        let sym_col = rgba(167, 139, 250, 0.78);
        let cx = disp_w * 0.5;
        let cy = disp_h * 0.5;
        match sym {
            rattlecraft_engine::studio_pro3::SymmetryMode::Vertical => {
                sh = sh.line([cx, 0.0], [cx, disp_h], 1.5, LineCap::Butt, sym_col);
            }
            rattlecraft_engine::studio_pro3::SymmetryMode::Horizontal => {
                sh = sh.line([0.0, cy], [disp_w, cy], 1.5, LineCap::Butt, sym_col);
            }
            rattlecraft_engine::studio_pro3::SymmetryMode::Dual => {
                sh = sh.line([cx, 0.0], [cx, disp_h], 1.5, LineCap::Butt, sym_col);
                sh = sh.line([0.0, cy], [disp_w, cy], 1.5, LineCap::Butt, sym_col);
            }
            rattlecraft_engine::studio_pro3::SymmetryMode::Radial6 | rattlecraft_engine::studio_pro3::SymmetryMode::Radial8 => {
                let n = if sym == rattlecraft_engine::studio_pro3::SymmetryMode::Radial6 { 6 } else { 8 };
                let r = disp_w.hypot(disp_h) * 0.55;
                for k in 0..n {
                    let ang = (k as f32) * std::f32::consts::TAU / (n as f32);
                    sh = sh.line([cx, cy], [cx + ang.cos() * r, cy + ang.sin() * r], 1.2, LineCap::Butt, sym_col);
                }
            }
            rattlecraft_engine::studio_pro3::SymmetryMode::Off => {}
        }
    }

    if s.session().doc.has_selection {
        let stride = (s.session().doc.w.max(s.session().doc.h) / 140).max(2);
        let segs = rattlecraft_engine::studio_fx::extract_selection_contour_segments(&s.session().doc.selection, stride);
        for (i, (x0, y0, x1, y1)) in segs.into_iter().enumerate() {
            let col = if i % 2 == 0 { Color::WHITE } else { rgba(15, 23, 42, 0.92) };
            sh = sh.line([x0 as f32 * sx, y0 as f32 * sy], [x1 as f32 * sx, y1 as f32 * sy], 1.5, LineCap::Butt, col);
        }
    }

    if s.show_compare {
        let cx = (disp_w * s.compare_split.clamp(0.05, 0.95)).round();
        sh = sh.line([cx, 0.0], [cx, disp_h], 2.0, LineCap::Butt, Color::WHITE);
        sh = sh.rect([cx - 6.0, disp_h * 0.5 - 14.0, 12.0, 28.0], rgba(56, 189, 248, 0.95));
    }

    // Freehand Lasso preview
    if s.lasso_pts.len() >= 2 {
        let pts: Vec<[f32; 2]> = s.lasso_pts.iter().map(|&(x, y)| [x * sx, y * sy]).collect();
        sh = sh.stroke_with(pts, false, 1.5, LineCap::Round, rgb(56, 189, 248));
    }

    // Editable cubic Bézier VectorPath overlay (tangent stems + in/out handle circles + anchor squares)
    if let Some(vp) = s.session().paths.get(s.session().active_path_idx) {
        if !vp.nodes.is_empty() && (s.tool == Tool::Pen || s.right_tab == RightTab::Paths) {
            let flat = vp.flatten(16);
            if flat.len() >= 2 {
                let fpts: Vec<[f32; 2]> = flat.iter().map(|&(x, y)| [x * sx, y * sy]).collect();
                sh = sh.stroke_with(fpts, vp.closed, 1.8, LineCap::Round, rgb(56, 189, 248));
            }
            for nd in &vp.nodes {
                let ax = nd.x * sx;
                let ay = nd.y * sy;
                let ix = (nd.x + nd.in_dx) * sx;
                let iy = (nd.y + nd.in_dy) * sy;
                let ox = (nd.x + nd.out_dx) * sx;
                let oy = (nd.y + nd.out_dy) * sy;
                sh = sh.line([ix, iy], [ax, ay], 1.0, LineCap::Butt, rgba(251, 191, 36, 0.85));
                sh = sh.line([ax, ay], [ox, oy], 1.0, LineCap::Butt, rgba(251, 191, 36, 0.85));
                sh = sh.rect([ix - 3.0, iy - 3.0, 6.0, 6.0], rgb(251, 191, 36));
                sh = sh.rect([ox - 3.0, oy - 3.0, 6.0, 6.0], rgb(251, 191, 36));
                sh = sh.rect([ax - 4.0, ay - 4.0, 8.0, 8.0], Color::WHITE);
            }
        }
    }

    // Free Transform Bounding Box + 4 corner scale handles + top rotation knob
    if s.tool == Tool::FreeTransform {
        let tf = s.tf_active;
        let cx = disp_w * 0.5 + tf.tx * sx;
        let cy = disp_h * 0.5 + tf.ty * sy;
        let hw = disp_w * 0.38 * tf.scale_x;
        let hh = disp_h * 0.38 * tf.scale_y;
        let (sr, cr) = tf.rotate_deg.to_radians().sin_cos();
        let rot = |lx: f32, ly: f32| -> [f32; 2] { [cx + lx * cr - ly * sr, cy + lx * sr + ly * cr] };
        let c0 = rot(-hw, -hh);
        let c1 = rot(hw, -hh);
        let c2 = rot(hw, hh);
        let c3 = rot(-hw, hh);
        let tm = rot(0.0, -hh);
        let knob = rot(0.0, -hh - 24.0);
        sh = sh.stroke_with(vec![c0, c1, c2, c3], true, 1.5, LineCap::Butt, rgb(55, 142, 240));
        sh = sh.line(tm, knob, 1.2, LineCap::Butt, rgb(55, 142, 240));
        for pt in [c0, c1, c2, c3] {
            sh = sh.rect([pt[0] - 4.5, pt[1] - 4.5, 9.0, 9.0], Color::WHITE);
        }
        sh = sh.rect([knob[0] - 4.5, knob[1] - 4.5, 9.0, 9.0], rgb(55, 142, 240));
        sh = sh.line([cx - 6.0, cy], [cx + 6.0, cy], 1.2, LineCap::Butt, rgb(55, 142, 240));
        sh = sh.line([cx, cy - 6.0], [cx, cy + 6.0], 1.2, LineCap::Butt, rgb(55, 142, 240));
    }

    // Inline Canvas Type Editing highlight box + caret
    if s.inline_type_active {
        if let Some(tid) = s.inline_type_id {
            if let Some(spec) = s.session().type_specs.get(&tid) {
                let tx = spec.x as f32 * sx;
                let ty = spec.y as f32 * sy;
                let tw = ((spec.text.chars().count() as f32) * (spec.size_px * 0.68 + spec.tracking) * sx).max(36.0);
                let th = (spec.size_px * 1.25 * sy).max(18.0);
                sh = sh.stroke_with(
                    vec![[tx - 4.0, ty - 4.0], [tx + tw + 6.0, ty - 4.0], [tx + tw + 6.0, ty + th], [tx - 4.0, ty + th]],
                    true,
                    1.2,
                    LineCap::Butt,
                    rgb(56, 189, 248),
                );
                sh = sh.line([tx + tw + 2.0, ty], [tx + tw + 2.0, ty + th - 4.0], 2.0, LineCap::Butt, Color::WHITE);
            }
        }
    }

    // Pen vector path preview + anchor points
    if !s.pen_pts.is_empty() {
        let pts: Vec<[f32; 2]> = s.pen_pts.iter().map(|&(x, y)| [x * sx, y * sy]).collect();
        if pts.len() >= 2 {
            sh = sh.stroke_with(pts.clone(), pts.len() >= 3, 1.5, LineCap::Round, rgb(251, 191, 36));
        }
        for [px, py] in pts {
            sh = sh.rect([px - 3.5, py - 3.5, 7.0, 7.0], Color::WHITE);
        }
    }

    // Ruler measurement line + end crosshairs
    if let Some(([ax, ay], [bx, by])) = s.ruler_line {
        let p0 = [ax * sx, ay * sy];
        let p1 = [bx * sx, by * sy];
        sh = sh.line(p0, p1, 1.5, LineCap::Round, rgb(52, 211, 153));
        sh = sh.line([p0[0] - 6.0, p0[1]], [p0[0] + 6.0, p0[1]], 1.2, LineCap::Butt, Color::WHITE);
        sh = sh.line([p0[0], p0[1] - 6.0], [p0[0], p0[1] + 6.0], 1.2, LineCap::Butt, Color::WHITE);
        sh = sh.line([p1[0] - 6.0, p1[1]], [p1[0] + 6.0, p1[1]], 1.2, LineCap::Butt, Color::WHITE);
        sh = sh.line([p1[0], p1[1] - 6.0], [p1[0], p1[1] + 6.0], 1.2, LineCap::Butt, Color::WHITE);
    }

    // Clone Stamp source crosshair
    if s.tool == Tool::CloneStamp {
        if let Some((cx, cy)) = s.clone_src {
            let p = [cx as f32 * sx, cy as f32 * sy];
            sh = sh.line([p[0] - 8.0, p[1]], [p[0] + 8.0, p[1]], 1.5, LineCap::Butt, rgb(251, 191, 36));
            sh = sh.line([p[0], p[1] - 8.0], [p[0], p[1] + 8.0], 1.5, LineCap::Butt, rgb(251, 191, 36));
        }
    }

    // Live brush circle cursor ring
    if s.tool.is_brush_like() {
        if let Some((hx, hy)) = s.hover_doc {
            let cx = hx as f32 * sx;
            let cy = hy as f32 * sy;
            let r = (s.brush_radius as f32 * sx).max(2.5);
            let segs = 28usize;
            let mut pts = Vec::with_capacity(segs);
            for i in 0..segs {
                let ang = (i as f32 / segs as f32) * std::f32::consts::TAU;
                pts.push([cx + ang.cos() * r, cy + ang.sin() * r]);
            }
            sh = sh.stroke_with(pts.clone(), true, 2.0, LineCap::Round, rgba(0, 0, 0, 0.5));
            sh = sh.stroke_with(pts, true, 1.0, LineCap::Round, rgba(255, 255, 255, 0.92));
        }
    }

    sh
}

fn center_canvas_stage(s: &AppState, t: &StudioTheme, win_w: f32, win_h: f32) -> El {
    let dw = s.session().doc.w.max(1) as f32;
    let dh = s.session().doc.h.max(1) as f32;
    let ruler = if s.show_rulers { 20.0 } else { 0.0 };
    let stage_w = (win_w - 62.0 - 304.0).max(240.0);
    let stage_h = (win_h - 32.0 - 32.0 - 26.0 - 22.0).max(220.0);

    let fit_scale = ((stage_w - ruler - 56.0) / dw)
        .min((stage_h - ruler - 56.0) / dh)
        .min(1.0)
        .max(0.05);
    let disp_w = (dw * fit_scale * s.zoom).max(40.0);
    let disp_h = (dh * fit_scale * s.zoom).max(40.0);
    let scale_x = dw / disp_w;
    let scale_y = dh / disp_h;

    let art_x = ruler + (stage_w - ruler - disp_w) * 0.5 + s.pan[0];
    let art_y = ruler + (stage_h - ruler - disp_h) * 0.5 + s.pan[1];

    let filter = if s.zoom >= 3.5 {
        ImageFilter::Nearest
    } else {
        ImageFilter::Linear
    };

    let cursor = match s.tool {
        Tool::Hand => Cursor::Grab,
        Tool::Eyedropper | Tool::Brush | Tool::Pencil | Tool::Eraser | Tool::Dodge | Tool::Burn | Tool::MarqueeRect | Tool::MarqueeEllipse | Tool::Crop | Tool::Shape => Cursor::Crosshair,
        Tool::Type => Cursor::Text,
        Tool::Zoom => Cursor::ZoomIn,
        _ => Cursor::Default,
    };

    let artboard = el()
        .key("canvas-artboard")
        .absolute(art_x, art_y)
        .size(disp_w, disp_h)
        .fill(Color::TRANSPARENT)
        .shadow(18.0, 46.0, t.shadow)
        .border(1.0, t.border_strong)
        .cursor(cursor)
        .hit()
        .on_pointer_move_local(move |st: &mut AppState, ev: PointerEvent, _| {
            let x = (ev.x * scale_x).clamp(0.0, (st.session().doc.w.saturating_sub(1)) as f32) as u32;
            let y = (ev.y * scale_y).clamp(0.0, (st.session().doc.h.saturating_sub(1)) as f32) as u32;
            st.hover_doc = Some((x, y));
            if st.tool == Tool::Eyedropper {
                st.sampled_rgba = st.session().sample_color(x, y);
            }
        })
        .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
            let lx = (d.x * scale_x).clamp(0.0, st.session().doc.w as f32);
            let ly = (d.y * scale_y).clamp(0.0, st.session().doc.h as f32);
            let dx = lx as i32;
            let dy = ly as i32;
            match d.phase {
                Phase::Down => {
                    st.drag_origin = Some([lx, ly]);
                    st.drag_current = Some([lx, ly]);
                    st.drag_last_doc = Some((dx, dy));
                    match st.tool {
                        Tool::Brush | Tool::Pencil | Tool::Eraser | Tool::Dodge | Tool::Burn => {
                            if st.quick_mask && matches!(st.tool, Tool::Brush | Tool::Eraser) {
                                let r = st.brush_radius;
                                let add = st.tool == Tool::Brush;
                                st.session_mut().paint_quick_mask(dx, dy, r, add);
                            } else {
                                let lbl = st.tool.label();
                                st.session_mut().push_history(lbl);
                                let bp = st.current_brush_params();
                                st.session_mut().paint_stroke(dx, dy, dx, dy, bp);
                            }
                            st.recomposite();
                        }
                        Tool::CloneStamp => {
                            if st.clone_pick_mode || st.clone_src.is_none() {
                                st.clone_src = Some((dx, dy));
                                st.clone_snap = Some(st.session().composite_rgba());
                                st.clone_pick_mode = false;
                                st.toast(format!("Clone source set ({dx}, {dy})"), false);
                            } else if let Some((sx0, sy0)) = st.clone_src {
                                let (sdx, sdy) = (sx0 - dx, sy0 - dy);
                                st.clone_offset = Some((sdx, sdy));
                                let snap = st.clone_snap.clone().unwrap_or_else(|| st.session().composite_rgba());
                                st.session_mut().push_history("Clone Stamp");
                                let (r, op) = (st.brush_radius, st.brush_opacity);
                                st.session_mut().clone_stamp(&snap, dx, dy, dx, dy, sdx, sdy, r, op);
                                st.recomposite();
                            }
                        }
                        Tool::MagicEraser => {
                            let (tol, contig) = (st.wand_tolerance, st.wand_contiguous);
                            st.session_mut().magic_erase(dx as u32, dy as u32, tol, contig);
                            st.recomposite();
                        }
                        Tool::BlurTool | Tool::SharpenTool | Tool::Smudge | Tool::Sponge => {
                            let lbl = st.tool.label();
                            st.session_mut().push_history(lbl);
                            let mode = match st.tool {
                                Tool::BlurTool => RetouchMode::Blur,
                                Tool::SharpenTool => RetouchMode::Sharpen,
                                Tool::Smudge => RetouchMode::Smudge,
                                _ if st.sponge_sat => RetouchMode::SpongeSat,
                                _ => RetouchMode::SpongeDesat,
                            };
                            let (r, op) = (st.brush_radius, st.brush_opacity);
                            st.session_mut().retouch_stroke(dx, dy, dx, dy, mode, r, op);
                            st.recomposite();
                        }
                        Tool::Lasso => {
                            st.lasso_pts.clear();
                            st.lasso_pts.push((lx, ly));
                        }
                        Tool::MagneticLasso => {
                            st.lasso_pts.clear();
                            let sn = st.session().magnetic_snap(lx, ly);
                            st.lasso_pts.push(sn);
                        }
                        Tool::SpotHealing => {
                            st.session_mut().push_history("Spot Healing");
                            let r = st.brush_radius;
                            st.session_mut().spot_heal(dx, dy, r);
                            st.recomposite();
                        }
                        Tool::HealingBrush => {
                            if st.heal_pick_mode || st.clone_src.is_none() {
                                st.clone_src = Some((dx, dy));
                                st.heal_pick_mode = false;
                                st.toast(format!("Heal source set ({dx}, {dy})"), false);
                            } else if let Some((sx0, sy0)) = st.clone_src {
                                let (sdx, sdy) = (sx0 - dx, sy0 - dy);
                                st.heal_offset = Some((sdx, sdy));
                                st.session_mut().push_history("Healing Brush");
                                let r = st.brush_radius;
                                st.session_mut().healing_brush(dx, dy, sdx, sdy, r);
                                st.recomposite();
                            }
                        }
                        Tool::PatchTool => {
                            st.patch_drag_start = Some((dx, dy));
                        }
                        Tool::RedEye => {
                            let r = st.brush_radius.max(10);
                            st.session_mut().red_eye(dx, dy, r);
                            st.recomposite();
                        }
                        Tool::MixerBrush => {
                            st.session_mut().push_history("Mixer Brush");
                            let r = st.brush_radius;
                            st.session_mut().mixer_stroke(lx, ly, lx, ly, r);
                            st.recomposite();
                        }
                        Tool::ArtHistory => {
                            st.session_mut().push_history("Art History");
                            let r = st.brush_radius;
                            st.stroke_seed = st.stroke_seed.wrapping_add(1);
                            let seed = st.stroke_seed;
                            st.session_mut().art_history_stroke_seg(lx, ly, lx, ly, r, seed);
                            st.recomposite();
                        }
                        Tool::ColorReplace => {
                            st.session_mut().push_history("Color Replace");
                            let (r, tol) = (st.brush_radius, st.wand_tolerance);
                            st.session_mut().color_replace_stroke(dx, dy, r, tol);
                            st.recomposite();
                        }
                        Tool::FreeTransform => {
                            if st.tf_backup.is_none() {
                                st.tf_backup = Some(st.session().doc.clone_doc());
                            }
                            let (dw, dh) = (st.session().doc.w as f32, st.session().doc.h as f32);
                            let cx = dw * 0.5 + st.tf_active.tx;
                            let cy = dh * 0.5 + st.tf_active.ty;
                            let hh = dh * 0.38 * st.tf_active.scale_y;
                            let hw = dw * 0.38 * st.tf_active.scale_x;
                            if (lx - cx).hypot(ly - (cy - hh - 24.0)) < 26.0 {
                                st.tf_drag_mode = Some(5); // rotate knob
                            } else if (lx - cx).abs() > hw * 0.65 && (ly - cy).abs() > hh * 0.65 {
                                st.tf_drag_mode = Some(1); // corner scale
                            } else {
                                st.tf_drag_mode = Some(0); // translate
                            }
                        }
                        Tool::Pen => {
                            st.pen_pts.push((lx, ly));
                            let api = st.session().active_path_idx;
                            let mut hit_drag = None;
                            if let Some(vp) = st.session().paths.get(api) {
                                for (ni, nd) in vp.nodes.iter().enumerate() {
                                    if (lx - (nd.x + nd.out_dx)).hypot(ly - (nd.y + nd.out_dy)) < 16.0 {
                                        hit_drag = Some((ni, 2)); break;
                                    }
                                    if (lx - (nd.x + nd.in_dx)).hypot(ly - (nd.y + nd.in_dy)) < 16.0 {
                                        hit_drag = Some((ni, 1)); break;
                                    }
                                    if (lx - nd.x).hypot(ly - nd.y) < 16.0 {
                                        hit_drag = Some((ni, 0)); break;
                                    }
                                }
                            }
                            if let Some(hd) = hit_drag {
                                st.bezier_drag = Some(hd);
                            } else {
                                if st.session().paths.is_empty() {
                                    st.session_mut().paths.push(rattlecraft_engine::pro_tools::VectorPath { name: "Path 1".into(), closed: false, nodes: Vec::new() });
                                    st.session_mut().active_path_idx = 0;
                                }
                                let pi = st.session().active_path_idx;
                                if let Some(vp) = st.session_mut().paths.get_mut(pi) {
                                    vp.nodes.push(rattlecraft_engine::pro_tools::BezierNode::smooth(lx, ly, 28.0, 0.0));
                                }
                            }
                        }
                        Tool::Ruler => {
                            st.ruler_line = Some(([lx, ly], [lx, ly]));
                        }
                        Tool::Eyedropper => {
                            let sx = (dx as u32).min(st.session().doc.w.saturating_sub(1));
                            let sy = (dy as u32).min(st.session().doc.h.saturating_sub(1));
                            let c = st.session().sample_color(sx, sy);
                            st.set_active_color(c);
                            st.sampled_rgba = c;
                        }
                        Tool::MagicWand => {
                            let tol = st.wand_tolerance;
                            let contig = st.wand_contiguous;
                            let _ = st.session_mut().dispatch(
                                "select.magicWand",
                                &json!({"x": dx, "y": dy, "tolerance": tol, "contiguous": contig}),
                            );
                            st.recomposite();
                        }
                        Tool::QuickSelect => {
                            let (r, tol) = (st.brush_radius.max(8), st.wand_tolerance.max(24));
                            st.session_mut().quick_select_at(dx, dy, r, tol, true);
                            st.recomposite();
                        }
                        Tool::Bucket => {
                            let fg = st.session().foreground;
                            let tol = st.wand_tolerance;
                            let contig = st.wand_contiguous;
                            st.session_mut().flood_fill(dx as u32, dy as u32, fg, tol, contig);
                            st.recomposite();
                        }
                        Tool::Type => {
                            let txt = st.type_text_edit.text.clone();
                            let txt = if txt.trim().is_empty() { "RattleCraft".into() } else { txt };
                            let lid = st.session_mut().add_type_layer(txt, dx, dy, 42.0);
                            st.inline_type_active = true;
                            st.inline_type_id = Some(lid);
                            st.right_tab = RightTab::Props;
                            st.recomposite();
                            st.toast("Inline typing active — type text directly, Esc to finish", false);
                        }
                        Tool::Zoom => st.dispatch("view.zoomIn", json!({})),
                        _ => {}
                    }
                }
                Phase::Move => {
                    st.drag_current = Some([lx, ly]);
                    st.hover_doc = Some((
                        lx.clamp(0.0, st.session().doc.w.saturating_sub(1) as f32) as u32,
                        ly.clamp(0.0, st.session().doc.h.saturating_sub(1) as f32) as u32,
                    ));
                    match st.tool {
                        Tool::QuickSelect => {
                            let (r, tol) = (st.brush_radius.max(8), st.wand_tolerance.max(24));
                            st.session_mut().quick_select_at(dx, dy, r, tol, true);
                            st.recomposite();
                        }
                        Tool::Brush | Tool::Pencil | Tool::Eraser | Tool::Dodge | Tool::Burn => {
                            if st.quick_mask && matches!(st.tool, Tool::Brush | Tool::Eraser) {
                                let r = st.brush_radius;
                                let add = st.tool == Tool::Brush;
                                st.session_mut().paint_quick_mask(dx, dy, r, add);
                                st.recomposite();
                            } else if let Some((px, py)) = st.drag_last_doc {
                                let dist = ((dx - px) as f32).hypot((dy - py) as f32);
                                let pfac = st.session().pressure_curve.factor_from_velocity(dist);
                                let mut bp = st.current_brush_params();
                                bp.radius = ((bp.radius as f32 * pfac).round() as u32).max(1);
                                bp.opacity = ((bp.opacity as f32 * (0.45 + 0.55 * pfac)).round() as u8).max(8);
                                let (sym, dw, dh) = (st.session().symmetry_mode, st.session().doc.w, st.session().doc.h);
                                let p0s = rattlecraft_engine::studio_pro3::symmetry_points(sym, px as f32, py as f32, dw, dh);
                                let p1s = rattlecraft_engine::studio_pro3::symmetry_points(sym, dx as f32, dy as f32, dw, dh);
                                for ((ax, ay), (bx, by)) in p0s.into_iter().zip(p1s.into_iter()) {
                                    st.session_mut().paint_stroke(ax.round() as i32, ay.round() as i32, bx.round() as i32, by.round() as i32, bp);
                                }
                                st.recomposite();
                            }
                        }
                        Tool::CloneStamp => {
                            if let (Some((px, py)), Some((sdx, sdy)), Some(snap)) = (st.drag_last_doc, st.clone_offset, st.clone_snap.clone()) {
                                let (r, op) = (st.brush_radius, st.brush_opacity);
                                st.session_mut().clone_stamp(&snap, px, py, dx, dy, sdx, sdy, r, op);
                                st.recomposite();
                            }
                        }
                        Tool::BlurTool | Tool::SharpenTool | Tool::Smudge | Tool::Sponge => {
                            if let Some((px, py)) = st.drag_last_doc {
                                let mode = match st.tool {
                                    Tool::BlurTool => RetouchMode::Blur,
                                    Tool::SharpenTool => RetouchMode::Sharpen,
                                    Tool::Smudge => RetouchMode::Smudge,
                                    _ if st.sponge_sat => RetouchMode::SpongeSat,
                                    _ => RetouchMode::SpongeDesat,
                                };
                                let (r, op) = (st.brush_radius, st.brush_opacity);
                                st.session_mut().retouch_stroke(px, py, dx, dy, mode, r, op);
                                st.recomposite();
                            }
                        }
                        Tool::Lasso => {
                            st.lasso_pts.push((lx, ly));
                        }
                        Tool::MagneticLasso => {
                            let sn = st.session().magnetic_snap(lx, ly);
                            st.lasso_pts.push(sn);
                        }
                        Tool::SpotHealing => {
                            let r = st.brush_radius;
                            st.session_mut().spot_heal(dx, dy, r);
                            st.recomposite();
                        }
                        Tool::HealingBrush => {
                            if let Some((sdx, sdy)) = st.heal_offset {
                                let r = st.brush_radius;
                                st.session_mut().healing_brush(dx, dy, sdx, sdy, r);
                                st.recomposite();
                            }
                        }
                        Tool::MixerBrush => {
                            if let Some((px, py)) = st.drag_last_doc {
                                let r = st.brush_radius;
                                st.session_mut().mixer_stroke(px as f32, py as f32, lx, ly, r);
                                st.recomposite();
                            }
                        }
                        Tool::ArtHistory => {
                            if let Some((px, py)) = st.drag_last_doc {
                                let r = st.brush_radius;
                                st.stroke_seed = st.stroke_seed.wrapping_add(1);
                                let seed = st.stroke_seed;
                                st.session_mut().art_history_stroke_seg(px as f32, py as f32, lx, ly, r, seed);
                                st.recomposite();
                            }
                        }
                        Tool::ColorReplace => {
                            let (r, tol) = (st.brush_radius, st.wand_tolerance);
                            st.session_mut().color_replace_stroke(dx, dy, r, tol);
                            st.recomposite();
                        }
                        Tool::Pen => {
                            if let Some((ni, part)) = st.bezier_drag {
                                let pi = st.session().active_path_idx;
                                if let Some(vp) = st.session_mut().paths.get_mut(pi) {
                                    if let Some(nd) = vp.nodes.get_mut(ni) {
                                        match part {
                                            0 => { nd.x = lx; nd.y = ly; }
                                            1 => { nd.in_dx = lx - nd.x; nd.in_dy = ly - nd.y; }
                                            _ => { nd.out_dx = lx - nd.x; nd.out_dy = ly - nd.y; }
                                        }
                                    }
                                }
                            }
                        }
                        Tool::FreeTransform => {
                            if let Some(mode) = st.tf_drag_mode {
                                let (dw, dh) = (st.session().doc.w as f32, st.session().doc.h as f32);
                                let cx = dw * 0.5 + st.tf_active.tx;
                                let cy = dh * 0.5 + st.tf_active.ty;
                                match mode {
                                    5 => {
                                        st.tf_active.rotate_deg = (ly - cy).atan2(lx - cx).to_degrees() + 90.0;
                                    }
                                    1 => {
                                        let sc = ((lx - cx).abs() / (dw * 0.38).max(1.0)).max((ly - cy).abs() / (dh * 0.38).max(1.0)).clamp(0.2, 4.0);
                                        st.tf_active.scale_x = sc;
                                        st.tf_active.scale_y = sc;
                                    }
                                    _ => {
                                        if let Some((px, py)) = st.drag_last_doc {
                                            st.tf_active.tx += (dx - px) as f32;
                                            st.tf_active.ty += (dy - py) as f32;
                                        }
                                    }
                                }
                                st.preview_free_transform();
                            }
                        }
                        Tool::Ruler => {
                            if let Some(a) = st.drag_origin {
                                st.ruler_line = Some((a, [lx, ly]));
                            }
                        }
                        Tool::Move => {
                            if let Some((px, py)) = st.drag_last_doc {
                                let idx = st.session().active_layer_idx();
                                if let Some(l) = st.session_mut().doc.layers.get_mut(idx) {
                                    if !l.flags.locked_all && !l.flags.locked_position {
                                        l.offset_x += dx - px;
                                        l.offset_y += dy - py;
                                    }
                                }
                                st.recomposite();
                            }
                        }
                        Tool::Hand => {
                            st.pan[0] += d.dx;
                            st.pan[1] += d.dy;
                        }
                        _ => {}
                    }
                    st.drag_last_doc = Some((dx, dy));
                }
                Phase::Up if !d.cancelled() => {
                    if let (Some(a), Some(b)) = (st.drag_origin.take(), st.drag_current.take()) {
                        let x0 = a[0].min(b[0]) as u32;
                        let y0 = a[1].min(b[1]) as u32;
                        let w = (a[0] - b[0]).abs().max(4.0) as u32;
                        let h = (a[1] - b[1]).abs().max(4.0) as u32;
                        match st.tool {
                            Tool::MarqueeRect => {
                                let _ = st.session_mut().dispatch("select.rect", &json!({"x": x0, "y": y0, "w": w, "h": h}));
                                st.recomposite();
                            }
                            Tool::MarqueeEllipse => {
                                let _ = st.session_mut().dispatch("select.ellipse", &json!({"x": x0, "y": y0, "w": w, "h": h}));
                                st.recomposite();
                            }
                            Tool::Lasso | Tool::MagneticLasso => {
                                let pts = std::mem::take(&mut st.lasso_pts);
                                st.session_mut().apply_lasso_selection(&pts);
                                st.recomposite();
                            }
                            Tool::PatchTool => {
                                if let Some((sx0, sy0)) = st.patch_drag_start.take() {
                                    st.session_mut().patch_active_selection(b[0] as i32 - sx0, b[1] as i32 - sy0);
                                    st.recomposite();
                                }
                            }
                            Tool::HealingBrush => { st.heal_offset = None; }
                            Tool::Pen => { st.bezier_drag = None; }
                            Tool::FreeTransform => { st.tf_drag_mode = None; }
                            Tool::CloneStamp => {
                                st.clone_offset = None;
                            }
                            Tool::Crop => {
                                st.crop_rect = Some([x0, y0, w, h]);
                            }
                            Tool::Gradient => {
                                let gk = st.gradient_kind; st.session_mut().apply_gradient(gk, a[0] as i32, a[1] as i32, b[0] as i32, b[1] as i32);
                                st.recomposite();
                            }
                            Tool::Shape => {
                                let (sk, sr) = (st.shape_kind, st.shape_radius); st.session_mut().add_shape_layer(sk, x0 as i32, y0 as i32, w, h, sr);
                                st.right_tab = RightTab::Props;
                                st.recomposite();
                            }
                            _ => {}
                        }
                    }
                    st.drag_last_doc = None;
                }
                Phase::Up => {
                    st.drag_origin = None;
                    st.drag_current = None;
                    st.drag_last_doc = None;
                    st.maybe_autosave();
                }
            }
        })
        .child(
            el().w_full()
                .h_full()
                .pixels_fit(&s.canvas_pixels, SurfaceFit::Fill)
                .image_filter(filter),
        )
        .child(
            el().w_full()
                .h_full()
                .absolute(0.0, 0.0)
                .clip_rounded(0.0)
                .inert()
                .child(canvas(doc_overlay_shape(s, disp_w, disp_h))),
        );

    let mut stage = el()
        .key("canvas-stage")
        .grow(1.0)
        .h_full()
        .fill(t.stage_bg)
        .clip_rounded(0.0)
        .hit()
        .on_drag(|st: &mut AppState, d: &mut Drag, _| {
            if st.tool == Tool::Hand && matches!(d.phase, Phase::Move) {
                st.pan[0] += d.dx;
                st.pan[1] += d.dy;
            }
        })
        .on_wheel(|st: &mut AppState, ev: WheelEvent, _| {
            if ev.dy < 0.0 {
                st.zoom = (st.zoom * 1.1).clamp(0.1, 16.0);
            } else if ev.dy > 0.0 {
                st.zoom = (st.zoom / 1.1).clamp(0.1, 16.0);
            }
            true
        })
        .child(artboard);

    if s.show_rulers {
        let px_per_doc = disp_w / dw;
        let step_doc = if px_per_doc < 0.45 { 200.0 } else if px_per_doc < 1.2 { 100.0 } else { 50.0 };
        let mut h_ticks = Shape::new();
        let mut d = -400.0f32;
        while d <= dw + 400.0 {
            let x = art_x + d * px_per_doc;
            if x >= 20.0 && x <= stage_w {
                let major = (d.rem_euclid(step_doc)).abs() < 0.5;
                h_ticks = h_ticks.line([x, if major { 6.0 } else { 13.0 }], [x, 20.0], 1.0, LineCap::Butt, if major { t.text_secondary } else { t.text_muted });
            }
            d += step_doc * 0.5;
        }

        let py_per_doc = disp_h / dh;
        let mut v_ticks = Shape::new();
        let mut dy = -400.0f32;
        while dy <= dh + 400.0 {
            let y = art_y + dy * py_per_doc;
            if y >= 20.0 && y <= stage_h {
                let major = (dy.rem_euclid(step_doc)).abs() < 0.5;
                v_ticks = v_ticks.line([if major { 6.0 } else { 13.0 }, y], [20.0, y], 1.0, LineCap::Butt, if major { t.text_secondary } else { t.text_muted });
            }
            dy += step_doc * 0.5;
        }

        stage = stage
            .child(
                el().w_full()
                    .h(20.0)
                    .absolute(0.0, 0.0)
                    .fill(t.bar_bg)
                    .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
                    .inert()
                    .child(canvas(h_ticks)),
            )
            .child(
                el().w(20.0)
                    .h_full()
                    .absolute(0.0, 0.0)
                    .fill(t.bar_bg)
                    .border_sides([0.0, 1.0, 0.0, 0.0], t.border)
                    .inert()
                    .child(canvas(v_ticks)),
            )
            .child(
                el().size(20.0, 20.0)
                    .absolute(0.0, 0.0)
                    .center()
                    .fill(t.bar_bg)
                    .border_sides([0.0, 1.0, 1.0, 0.0], t.border)
                    .inert()
                    .child(text("px").font(TY_TINY).color(t.text_muted)),
            );
    }

    if s.show_compare {
        stage = stage.child(
            row()
                .key("compare-bar")
                .absolute((art_x + 12.0).max(28.0), (art_y + 12.0).max(28.0))
                .gap(6.0)
                .px(8.0)
                .h(26.0)
                .radius(13.0)
                .items_center()
                .fill(rgba(20, 24, 32, 0.90))
                .border(1.0, t.border_strong)
                .child(text("BEFORE / AFTER").font(TY_TINY).color(t.accent))
                .child(chip("cmp-l", "◀", false, t).on_press(|st: &mut AppState| { st.compare_split = (st.compare_split - 0.1).clamp(0.05, 0.95); st.recomposite(); }))
                .child(text(format!("{:.0}%", s.compare_split * 100.0)).font(TY_MONO).color(Color::WHITE))
                .child(chip("cmp-r", "▶", false, t).on_press(|st: &mut AppState| { st.compare_split = (st.compare_split + 0.1).clamp(0.05, 0.95); st.recomposite(); }))
                .child(chip("cmp-close", "✕", false, t).on_press(|st: &mut AppState| { st.show_compare = false; st.recomposite(); })),
        );
    }

    if s.session().doc.has_selection && s.modal.is_none() {
        stage = stage.child(
            row()
                .key("contextual-task-bar")
                .absolute((stage_w * 0.5 - 235.0).max(28.0), (stage_h - 46.0).max(28.0))
                .h(34.0)
                .px(10.0)
                .gap(5.0)
                .radius(8.0)
                .items_center()
                .fill(rgba(30, 30, 34, 0.94))
                .border(1.0, t.border_strong)
                .shadow(10.0, 24.0, t.shadow)
                .child(chip("ctb-inv", "Invert", false, t).on_press(|st: &mut AppState| st.dispatch("select.inverse", json!({}))))
                .child(chip("ctb-fth", "Feather", false, t).on_press(|st: &mut AppState| st.dispatch("select.modify.feather", json!({"radius": 5}))))
                .child(chip("ctb-cr", "Color Range", false, t).on_press(|st: &mut AppState| st.open_color_range()))
                .child(chip("ctb-caf", "CA Fill", false, t).on_press(|st: &mut AppState| st.open_content_aware_fill()))
                .child(chip("ctb-fill", "Fill FG", false, t).on_press(|st: &mut AppState| st.dispatch("edit.fill", json!({}))))
                .child(chip("ctb-msk", "Mask", false, t).on_press(|st: &mut AppState| st.dispatch("layer.layerMask.revealAll", json!({}))))
                .child(chip("ctb-tf", "Transform", false, t).on_press(|st: &mut AppState| st.dispatch("edit.freeTransform", json!({}))))
                .child(chip("ctb-clr", "Deselect", false, t).on_press(|st: &mut AppState| st.dispatch("select.deselect", json!({})))),
        );
    }

    if s.show_navigator {
        stage = stage.child(
            el().absolute((stage_w - 200.0).max(24.0), 28.0)
                .child(crate::panels_fx::navigator_card(s, t)),
        );
    }

    stage
}

fn histogram_chart(s: &AppState, t: &StudioTheme) -> El {
    let w = 266.0f32;
    let h = 112.0f32;
    let max_bin = s
        .histogram
        .luma
        .iter()
        .copied()
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    let mut sh = Shape::new();
    for f in [0.25, 0.5, 0.75] {
        sh = sh.line([0.0, h * f], [w, h * f], 1.0, LineCap::Butt, rgba(148, 163, 184, 0.14));
    }
    let buckets = 64usize;
    let bw = w / buckets as f32;
    for b in 0..buckets {
        let mut lr = 0u64;
        let mut lg = 0u64;
        let mut lb = 0u64;
        let mut ll = 0u64;
        for k in 0..4 {
            let idx = b * 4 + k;
            lr += s.histogram.r[idx] as u64;
            lg += s.histogram.g[idx] as u64;
            lb += s.histogram.b[idx] as u64;
            ll += s.histogram.luma[idx] as u64;
        }
        let x = b as f32 * bw + bw * 0.5;
        let hl = ((ll as f32 / 4.0) / max_bin).min(1.0) * (h - 6.0);
        let hr = ((lr as f32 / 4.0) / max_bin).min(1.0) * (h - 6.0);
        let hg = ((lg as f32 / 4.0) / max_bin).min(1.0) * (h - 6.0);
        let hb = ((lb as f32 / 4.0) / max_bin).min(1.0) * (h - 6.0);
        match s.hist_channel {
            HistChannel::Colors => {
                sh = sh.line([x, h], [x, h - hl], bw - 0.5, LineCap::Butt, rgba(226, 232, 240, 0.25));
                sh = sh.line([x, h], [x, h - hr], 1.5, LineCap::Butt, rgba(248, 113, 113, 0.75));
                sh = sh.line([x, h], [x, h - hg], 1.5, LineCap::Butt, rgba(52, 211, 153, 0.75));
                sh = sh.line([x, h], [x, h - hb], 1.5, LineCap::Butt, rgba(96, 165, 250, 0.80));
            }
            HistChannel::Luma => sh = sh.line([x, h], [x, h - hl], bw - 0.5, LineCap::Butt, rgba(235, 235, 235, 0.82)),
            HistChannel::Red => sh = sh.line([x, h], [x, h - hr], bw - 0.5, LineCap::Butt, rgba(248, 113, 113, 0.85)),
            HistChannel::Green => sh = sh.line([x, h], [x, h - hg], bw - 0.5, LineCap::Butt, rgba(52, 211, 153, 0.85)),
            HistChannel::Blue => sh = sh.line([x, h], [x, h - hb], bw - 0.5, LineCap::Butt, rgba(96, 165, 250, 0.85)),
        }
    }

    let ch_row = row()
        .w_full()
        .gap(3.0)
        .child(chip("hc-rgb", "RGB", s.hist_channel == HistChannel::Colors, t).on_press(|st: &mut AppState| st.hist_channel = HistChannel::Colors))
        .child(chip("hc-lum", "Lum", s.hist_channel == HistChannel::Luma, t).on_press(|st: &mut AppState| st.hist_channel = HistChannel::Luma))
        .child(chip("hc-r", "R", s.hist_channel == HistChannel::Red, t).on_press(|st: &mut AppState| st.hist_channel = HistChannel::Red))
        .child(chip("hc-g", "G", s.hist_channel == HistChannel::Green, t).on_press(|st: &mut AppState| st.hist_channel = HistChannel::Green))
        .child(chip("hc-b", "B", s.hist_channel == HistChannel::Blue, t).on_press(|st: &mut AppState| st.hist_channel = HistChannel::Blue));

    col()
        .w_full()
        .gap(6.0)
        .child(ch_row)
        .child(
            el().w(w)
                .h(h)
                .radius(3.0)
                .fill(t.histogram_bg)
                .border(1.0, t.border)
                .clip_rounded(6.0)
                .child(canvas(sh)),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .child(text(format!("Mean {}", s.histogram.mean_luma)).font(TY_MONO).color(t.text_secondary))
                .child(text(format!("Med {}", s.histogram.median_luma)).font(TY_MONO).color(t.text_secondary))
                .child(text(format!("{}–{}", s.histogram.min_luma, s.histogram.max_luma)).font(TY_MONO).color(t.text_secondary)),
        )
        .child(text(format!("{} pixels analyzed", s.histogram.total_pixels)).font(TY_TINY).color(t.text_muted))
}

fn color_panel(s: &AppState, t: &StudioTheme, kit: &Kit) -> El {
    let cur = s.active_color();
    let mut grid = row().w_full().flex_wrap().gap(5.0);
    for &(r, g, b) in PRO_SWATCHES {
        grid = grid.child(
            el().key(format!("sw-{r}-{g}-{b}"))
                .size(22.0, 22.0)
                .radius(4.0)
                .fill(rgb(r, g, b))
                .border(1.0, t.border_strong)
                .hover(rgba(255, 255, 255, 0.25))
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.set_active_color(Rgba8::new(r, g, b, st.active_color().a));
                }),
        );
    }
    col()
        .w_full()
        .gap(7.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(
                    row()
                        .gap(4.0)
                        .child(chip("col-target-fg", "FG", !s.edit_bg_color, t).on_press(|st: &mut AppState| {
                            st.edit_bg_color = false;
                            let c = st.session().foreground;
                            st.hex_edit = rune::TextEdit::new(format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b));
                        }))
                        .child(chip("col-target-bg", "BG", s.edit_bg_color, t).on_press(|st: &mut AppState| {
                            st.edit_bg_color = true;
                            let c = st.session().background;
                            st.hex_edit = rune::TextEdit::new(format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b));
                        })),
                )
                .child(
                    row()
                        .gap(4.0)
                        .child(chip("col-swap", "Swap", false, t).on_press(|st: &mut AppState| st.swap_fg_bg()))
                        .child(chip("col-reset", "Reset", false, t).on_press(|st: &mut AppState| st.reset_fg_bg())),
                ),
        )
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.0)
                .child(
                    el().key("col-open-picker")
                        .size(32.0, 32.0)
                        .radius(6.0)
                        .fill(to_rune_color(cur))
                        .border(1.5, Color::WHITE)
                        .hit()
                        .help("Open 2D Color Picker")
                        .on_press(|st: &mut AppState| st.open_color_picker(st.edit_bg_color)),
                )
                .child(
                    row()
                        .w(244.0)
                        .gap(4.0)
                        .items_center()
                        .child(
                            el().w(182.0).child(
                                TextInput::new(&s.hex_edit)
                                    .placeholder("#38BDF8")
                                    .on_edit(|st: &mut AppState| &mut st.hex_edit)
                                    .build(kit)
                                    .key("hex-color-input"),
                            ),
                        )
                        .child(chip("btn-apply-hex", "Set", true, t).on_press(|st: &mut AppState| st.apply_hex_edit())),
                ),
        )
        .child(prop_stepper("cr", "Red", format!("{}", cur.r), t, |st| { let mut c = st.active_color(); c.r = c.r.saturating_sub(16); st.set_active_color(c); }, |st| { let mut c = st.active_color(); c.r = c.r.saturating_add(16); st.set_active_color(c); }))
        .child(prop_stepper("cg", "Green", format!("{}", cur.g), t, |st| { let mut c = st.active_color(); c.g = c.g.saturating_sub(16); st.set_active_color(c); }, |st| { let mut c = st.active_color(); c.g = c.g.saturating_add(16); st.set_active_color(c); }))
        .child(prop_stepper("cb", "Blue", format!("{}", cur.b), t, |st| { let mut c = st.active_color(); c.b = c.b.saturating_sub(16); st.set_active_color(c); }, |st| { let mut c = st.active_color(); c.b = c.b.saturating_add(16); st.set_active_color(c); }))
        .child(prop_stepper("ca", "Alpha", format!("{}", cur.a), t, |st| { let mut c = st.active_color(); c.a = c.a.saturating_sub(16); st.set_active_color(c); }, |st| { let mut c = st.active_color(); c.a = c.a.saturating_add(16); st.set_active_color(c); }))
        .child(grid)
        .child(crate::panels_pro::swatches_section(s, t))
}

fn adjustment_editor(adj: AdjustmentParams, t: &StudioTheme) -> El {
    let mut c = col().w_full().gap(4.0);
    match adj {
        AdjustmentParams::BrightnessContrast { brightness, contrast } => {
            c = c
                .child(prop_stepper("adj-bri", "Brightness", format!("{brightness}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::BrightnessContrast { brightness, .. } = a { *brightness = (*brightness - 10).clamp(-150, 150); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::BrightnessContrast { brightness, .. } = a { *brightness = (*brightness + 10).clamp(-150, 150); })))
                .child(prop_stepper("adj-con", "Contrast", format!("{contrast}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::BrightnessContrast { contrast, .. } = a { *contrast = (*contrast - 10).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::BrightnessContrast { contrast, .. } = a { *contrast = (*contrast + 10).clamp(-100, 100); })));
        }
        AdjustmentParams::Levels { in_black, in_white, gamma_x100, .. } => {
            c = c
                .child(prop_stepper("adj-lblk", "In Black", format!("{in_black}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Levels { in_black, .. } = a { *in_black = in_black.saturating_sub(8); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Levels { in_black, .. } = a { *in_black = in_black.saturating_add(8).min(240); })))
                .child(prop_stepper("adj-lwht", "In White", format!("{in_white}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Levels { in_white, .. } = a { *in_white = in_white.saturating_sub(8).max(16); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Levels { in_white, .. } = a { *in_white = in_white.saturating_add(8); })))
                .child(prop_stepper("adj-lgam", "Gamma ×100", format!("{gamma_x100}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Levels { gamma_x100, .. } = a { *gamma_x100 = gamma_x100.saturating_sub(10).max(20); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Levels { gamma_x100, .. } = a { *gamma_x100 = (*gamma_x100 + 10).min(400); })));
        }
        AdjustmentParams::Curves { shadows, midtones, highlights, .. } => {
            c = c
                .child(prop_stepper("adj-csh", "Shadows", format!("{shadows}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Curves { shadows, .. } = a { *shadows = (*shadows - 6).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Curves { shadows, .. } = a { *shadows = (*shadows + 6).clamp(-100, 100); })))
                .child(prop_stepper("adj-cmd", "Midtones", format!("{midtones}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Curves { midtones, .. } = a { *midtones = (*midtones - 6).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Curves { midtones, .. } = a { *midtones = (*midtones + 6).clamp(-100, 100); })))
                .child(prop_stepper("adj-chi", "Highlights", format!("{highlights}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Curves { highlights, .. } = a { *highlights = (*highlights - 6).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Curves { highlights, .. } = a { *highlights = (*highlights + 6).clamp(-100, 100); })));
        }
        AdjustmentParams::Exposure { exposure_x100, offset_x1000, gamma_x100 } => {
            c = c
                .child(prop_stepper("adj-exp", "Exp ×100", format!("{exposure_x100}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Exposure { exposure_x100, .. } = a { *exposure_x100 = (*exposure_x100 - 15).clamp(-300, 300); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Exposure { exposure_x100, .. } = a { *exposure_x100 = (*exposure_x100 + 15).clamp(-300, 300); })))
                .child(prop_stepper("adj-off", "Offset", format!("{offset_x1000}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Exposure { offset_x1000, .. } = a { *offset_x1000 = (*offset_x1000 - 20).clamp(-200, 200); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Exposure { offset_x1000, .. } = a { *offset_x1000 = (*offset_x1000 + 20).clamp(-200, 200); })))
                .child(prop_stepper("adj-eg", "Gamma ×100", format!("{gamma_x100}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Exposure { gamma_x100, .. } = a { *gamma_x100 = gamma_x100.saturating_sub(10).max(20); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Exposure { gamma_x100, .. } = a { *gamma_x100 = (*gamma_x100 + 10).min(400); })));
        }
        AdjustmentParams::Vibrance { vibrance, saturation } => {
            c = c
                .child(prop_stepper("adj-vib", "Vibrance", format!("{vibrance}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Vibrance { vibrance, .. } = a { *vibrance = (*vibrance - 10).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Vibrance { vibrance, .. } = a { *vibrance = (*vibrance + 10).clamp(-100, 100); })))
                .child(prop_stepper("adj-sat", "Saturation", format!("{saturation}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Vibrance { saturation, .. } = a { *saturation = (*saturation - 10).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Vibrance { saturation, .. } = a { *saturation = (*saturation + 10).clamp(-100, 100); })));
        }
        AdjustmentParams::HueSaturation { hue, saturation, lightness, colorize } => {
            c = c
                .child(prop_stepper("adj-hue", "Hue (°)", format!("{hue}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::HueSaturation { hue, .. } = a { *hue = (*hue - 15).clamp(-180, 180); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::HueSaturation { hue, .. } = a { *hue = (*hue + 15).clamp(-180, 180); })))
                .child(prop_stepper("adj-hs", "Saturation", format!("{saturation}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::HueSaturation { saturation, .. } = a { *saturation = (*saturation - 10).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::HueSaturation { saturation, .. } = a { *saturation = (*saturation + 10).clamp(-100, 100); })))
                .child(prop_stepper("adj-hl", "Lightness", format!("{lightness}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::HueSaturation { lightness, .. } = a { *lightness = (*lightness - 8).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::HueSaturation { lightness, .. } = a { *lightness = (*lightness + 8).clamp(-100, 100); })))
                .child(chip("adj-colorize", "Colorize", colorize, t).on_press(|st: &mut AppState| st.mutate_active_adjustment(|a| if let AdjustmentParams::HueSaturation { colorize, .. } = a { *colorize = !*colorize; })));
        }
        AdjustmentParams::ColorBalance { mid_r, mid_g, mid_b, .. } => {
            c = c
                .child(prop_stepper("adj-cbr", "Mid Red", format!("{mid_r}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ColorBalance { mid_r, .. } = a { *mid_r = (*mid_r - 8).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ColorBalance { mid_r, .. } = a { *mid_r = (*mid_r + 8).clamp(-100, 100); })))
                .child(prop_stepper("adj-cbg", "Mid Green", format!("{mid_g}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ColorBalance { mid_g, .. } = a { *mid_g = (*mid_g - 8).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ColorBalance { mid_g, .. } = a { *mid_g = (*mid_g + 8).clamp(-100, 100); })))
                .child(prop_stepper("adj-cbb", "Mid Blue", format!("{mid_b}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ColorBalance { mid_b, .. } = a { *mid_b = (*mid_b - 8).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ColorBalance { mid_b, .. } = a { *mid_b = (*mid_b + 8).clamp(-100, 100); })));
        }
        AdjustmentParams::BlackWhite { reds, greens, blues, .. } => {
            c = c
                .child(prop_stepper("adj-bwr", "Reds", format!("{reds}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::BlackWhite { reds, .. } = a { *reds = (*reds - 15).clamp(-100, 300); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::BlackWhite { reds, .. } = a { *reds = (*reds + 15).clamp(-100, 300); })))
                .child(prop_stepper("adj-bwg", "Greens", format!("{greens}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::BlackWhite { greens, .. } = a { *greens = (*greens - 15).clamp(-100, 300); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::BlackWhite { greens, .. } = a { *greens = (*greens + 15).clamp(-100, 300); })))
                .child(prop_stepper("adj-bwb", "Blues", format!("{blues}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::BlackWhite { blues, .. } = a { *blues = (*blues - 15).clamp(-100, 300); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::BlackWhite { blues, .. } = a { *blues = (*blues + 15).clamp(-100, 300); })));
        }
        AdjustmentParams::PhotoFilter { density, .. } => {
            c = c
                .child(prop_stepper("adj-pfd", "Density", format!("{density}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::PhotoFilter { density, .. } = a { *density = density.saturating_sub(12); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::PhotoFilter { density, .. } = a { *density = density.saturating_add(12); })))
                .child(chip("adj-pfc", "Tint → Foreground", false, t).on_press(|st: &mut AppState| { let fg = st.session().foreground; st.mutate_active_adjustment(|a| if let AdjustmentParams::PhotoFilter { color, .. } = a { *color = fg; }); }));
        }
        AdjustmentParams::ChannelMixer { r_pct, g_pct, b_pct, mono } => {
            c = c
                .child(prop_stepper("adj-cmr", "Red %", format!("{r_pct}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ChannelMixer { r_pct, .. } = a { *r_pct = (*r_pct - 10).clamp(-200, 200); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ChannelMixer { r_pct, .. } = a { *r_pct = (*r_pct + 10).clamp(-200, 200); })))
                .child(prop_stepper("adj-cmg", "Green %", format!("{g_pct}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ChannelMixer { g_pct, .. } = a { *g_pct = (*g_pct - 10).clamp(-200, 200); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ChannelMixer { g_pct, .. } = a { *g_pct = (*g_pct + 10).clamp(-200, 200); })))
                .child(prop_stepper("adj-cmb", "Blue %", format!("{b_pct}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ChannelMixer { b_pct, .. } = a { *b_pct = (*b_pct - 10).clamp(-200, 200); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ChannelMixer { b_pct, .. } = a { *b_pct = (*b_pct + 10).clamp(-200, 200); })))
                .child(chip("adj-cmm", "Monochrome", mono, t).on_press(|st: &mut AppState| st.mutate_active_adjustment(|a| if let AdjustmentParams::ChannelMixer { mono, .. } = a { *mono = !*mono; })));
        }
        AdjustmentParams::Invert => {
            c = c.child(text("Exact RGB involution (no parameters).").font(TY_TINY).color(t.text_muted));
        }
        AdjustmentParams::Posterize { levels } => {
            c = c.child(prop_stepper("adj-pos", "Levels", format!("{levels}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Posterize { levels } = a { *levels = levels.saturating_sub(1).max(2); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Posterize { levels } = a { *levels = (*levels + 1).min(32); })));
        }
        AdjustmentParams::Threshold { level } => {
            c = c.child(prop_stepper("adj-thr", "Level", format!("{level}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Threshold { level } = a { *level = level.saturating_sub(8); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::Threshold { level } = a { *level = level.saturating_add(8); })));
        }
        AdjustmentParams::GradientMap { .. } => {
            c = c.child(
                row()
                    .flex_wrap()
                    .gap(5.0)
                    .child(chip("adj-gmd", "Dark → BG", false, t).on_press(|st: &mut AppState| { let bg = st.session().background; st.mutate_active_adjustment(|a| if let AdjustmentParams::GradientMap { dark, .. } = a { *dark = bg; }); }))
                    .child(chip("adj-gml", "Light → FG", false, t).on_press(|st: &mut AppState| { let fg = st.session().foreground; st.mutate_active_adjustment(|a| if let AdjustmentParams::GradientMap { light, .. } = a { *light = fg; }); }))
                    .child(chip("adj-gm-dlg", "Edit Multi-Stop…", true, t).on_press(|st: &mut AppState| st.open_gradient_map_dialog())),
            );
        }
        AdjustmentParams::SelectiveColor { cyan, magenta, yellow, black } => {
            c = c
                .child(prop_stepper("adj-scc", "Cyan", format!("{cyan}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::SelectiveColor { cyan, .. } = a { *cyan = (*cyan - 10).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::SelectiveColor { cyan, .. } = a { *cyan = (*cyan + 10).clamp(-100, 100); })))
                .child(prop_stepper("adj-scm", "Magenta", format!("{magenta}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::SelectiveColor { magenta, .. } = a { *magenta = (*magenta - 10).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::SelectiveColor { magenta, .. } = a { *magenta = (*magenta + 10).clamp(-100, 100); })))
                .child(prop_stepper("adj-scy", "Yellow", format!("{yellow}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::SelectiveColor { yellow, .. } = a { *yellow = (*yellow - 10).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::SelectiveColor { yellow, .. } = a { *yellow = (*yellow + 10).clamp(-100, 100); })))
                .child(prop_stepper("adj-scb", "Black", format!("{black}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::SelectiveColor { black, .. } = a { *black = (*black - 10).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::SelectiveColor { black, .. } = a { *black = (*black + 10).clamp(-100, 100); })))
                .child(chip("adj-sc-dlg", "Edit All 9 Ranges…", true, t).on_press(|st: &mut AppState| st.open_selective_color_dialog()));
        }
        AdjustmentParams::ColorLookup { warmth, contrast, fade } => {
            c = c
                .child(prop_stepper("adj-lw", "Warmth", format!("{warmth}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ColorLookup { warmth, .. } = a { *warmth = (*warmth - 8).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ColorLookup { warmth, .. } = a { *warmth = (*warmth + 8).clamp(-100, 100); })))
                .child(prop_stepper("adj-lc", "Contrast", format!("{contrast}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ColorLookup { contrast, .. } = a { *contrast = (*contrast - 8).clamp(-100, 100); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ColorLookup { contrast, .. } = a { *contrast = (*contrast + 8).clamp(-100, 100); })))
                .child(prop_stepper("adj-lf", "Fade", format!("{fade}"), t, |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ColorLookup { fade, .. } = a { *fade = fade.saturating_sub(8); }), |st| st.mutate_active_adjustment(|a| if let AdjustmentParams::ColorLookup { fade, .. } = a { *fade = fade.saturating_add(8); })));
        }
    }
    c
}

fn props_panel(s: &AppState, t: &StudioTheme, kit: &Kit) -> El {
    let idx = s.session().active_layer_idx();
    let Some(layer) = s.session().doc.layers.get(idx) else { return el(); };
    let lid = layer.id;
    let kind = layer.kind;
    let fx = layer.effects;
    let flags = layer.flags;
    let fill_pct = (layer.fill_opacity as u32 * 100) / 255;
    let has_mask = layer.has_mask;
    let adj = layer.adjustment;
    let fill_spec = layer.fill;
    let shape = layer.shape;
    let type_spec = s.session().type_specs.get(&lid).cloned();

    let mut body = col()
        .key(format!("props-body-{lid}-{kind:?}"))
        .w_full()
        .gap(5.0)
        // Rename row
        .child(
            row()
                .w_full()
                .gap(4.0)
                .items_center()
                .child(
                    el().w(202.0).child(
                        TextInput::new(&s.rename_edit)
                            .placeholder("Layer name")
                            .on_edit(|st: &mut AppState| &mut st.rename_edit)
                            .build(kit)
                            .key("layer-rename-input"),
                    ),
                )
                .child(chip("btn-rename-layer", "Rename", false, t).on_press(|st: &mut AppState| {
                    let nm = st.rename_edit.text.clone();
                    st.session_mut().rename_active_layer(&nm);
                })),
        )
        // Flags + Fill opacity
        .child(
            row()
                .w_full()
                .gap(4.0)
                .flex_wrap()
                .items_center()
                .child(chip("flg-clip", "Clip", flags.clipped, t).on_press(|st: &mut AppState| {
                    let i = st.session().active_layer_idx();
                    if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.flags.clipped = !l.flags.clipped; }
                    st.recomposite();
                }))
                .child(chip("flg-lock", "Lock", flags.locked_all, t).on_press(|st: &mut AppState| {
                    let i = st.session().active_layer_idx();
                    if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.flags.locked_all = !l.flags.locked_all; }
                }))
                .child(if has_mask {
                    chip("flg-mask", "Mask On", flags.mask_enabled, t).on_press(|st: &mut AppState| {
                        let i = st.session().active_layer_idx();
                        if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.flags.mask_enabled = !l.flags.mask_enabled; }
                        st.recomposite();
                    })
                } else {
                    el()
                })
                .child(text(format!("Fill {fill_pct}%")).font(TY_TINY).color(t.text_muted))
                .child(chip("fo-dec", "−", false, t).on_press(|st: &mut AppState| {
                    let i = st.session().active_layer_idx();
                    if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.fill_opacity = l.fill_opacity.saturating_sub(25); }
                    st.recomposite();
                }))
                .child(chip("fo-inc", "+", false, t).on_press(|st: &mut AppState| {
                    let i = st.session().active_layer_idx();
                    if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.fill_opacity = l.fill_opacity.saturating_add(25); }
                    st.recomposite();
                })),
        );

    // Kind-specific live inspector
    match kind {
        LayerKind::Adjustment => {
            body = body
                .child(el().w_full().h(1.0).fill(t.border))
                .child(text("Adjustment Parameters").font(TY_TINY).color(t.accent))
                .child(adjustment_editor(adj, t));
        }
        LayerKind::Text => {
            body = body
                .child(el().w_full().h(1.0).fill(t.border))
                .child(text("Live TrueType Typography").font(TY_TINY).color(t.accent))
                .child(
                    row()
                        .w_full()
                        .gap(4.0)
                        .items_center()
                        .child(
                            el().w(212.0).child(
                                TextInput::new(&s.type_text_edit)
                                    .placeholder("Type text")
                                    .on_edit(|st: &mut AppState| &mut st.type_text_edit)
                                    .build(kit)
                                    .key("type-text-input"),
                            ),
                        )
                        .child(chip("btn-apply-type", "Apply", true, t).on_press(|st: &mut AppState| st.apply_type_text_edit())),
                );
            if let Some(sp) = type_spec {
                body = body
                    .child(
                        row()
                            .w_full()
                            .gap(3.0)
                            .child(chip("tf-reg", "Reg", sp.font == TypeFont::InterRegular, t).on_press(|st: &mut AppState| st.set_type_font(TypeFont::InterRegular)))
                            .child(chip("tf-med", "Med", sp.font == TypeFont::InterMedium, t).on_press(|st: &mut AppState| st.set_type_font(TypeFont::InterMedium)))
                            .child(chip("tf-semi", "Semi", sp.font == TypeFont::InterSemiBold, t).on_press(|st: &mut AppState| st.set_type_font(TypeFont::InterSemiBold)))
                            .child(chip("tf-mono", "Mono", sp.font == TypeFont::JetBrainsMono, t).on_press(|st: &mut AppState| st.set_type_font(TypeFont::JetBrainsMono))),
                    )
                    .child(prop_stepper("tsize", "Size (px)", format!("{:.0}", sp.size_px), t, |st| st.mutate_active_type(|p| p.size_px = (p.size_px - 4.0).max(8.0)), |st| st.mutate_active_type(|p| p.size_px = (p.size_px + 4.0).min(240.0))))
                    .child(prop_stepper("ttrk", "Tracking", format!("{:.1}", sp.tracking), t, |st| st.mutate_active_type(|p| p.tracking = (p.tracking - 0.5).max(-6.0)), |st| st.mutate_active_type(|p| p.tracking = (p.tracking + 0.5).min(24.0))))
                    .child(
                        row()
                            .w_full()
                            .gap(4.0)
                            .child(chip("ta-l", "L", sp.align == TextAlign::Left, t).on_press(|st: &mut AppState| st.set_type_align(TextAlign::Left)))
                            .child(chip("ta-c", "C", sp.align == TextAlign::Center, t).on_press(|st: &mut AppState| st.set_type_align(TextAlign::Center)))
                            .child(chip("ta-r", "R", sp.align == TextAlign::Right, t).on_press(|st: &mut AppState| st.set_type_align(TextAlign::Right)))
                            .child(chip("ta-col", "Color → FG", false, t).on_press(|st: &mut AppState| { let fg = st.session().foreground; st.mutate_active_type(|p| p.color = fg); })),
                    );
            }
        }
        LayerKind::Shape => {
            body = body
                .child(el().w_full().h(1.0).fill(t.border))
                .child(text("Vector Shape Style").font(TY_TINY).color(t.accent))
                .child(
                    row()
                        .w_full()
                        .flex_wrap()
                        .gap(3.0)
                        .child(chip("ps-rect", "Rect", matches!(shape.kind, ShapeKind::Rect), t).on_press(|st: &mut AppState| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.kind = ShapeKind::Rect; } st.recomposite(); }))
                        .child(chip("ps-rr", "Rnd", matches!(shape.kind, ShapeKind::RoundedRect), t).on_press(|st: &mut AppState| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.kind = ShapeKind::RoundedRect; } st.recomposite(); }))
                        .child(chip("ps-ell", "Ell", matches!(shape.kind, ShapeKind::Ellipse), t).on_press(|st: &mut AppState| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.kind = ShapeKind::Ellipse; } st.recomposite(); }))
                        .child(chip("ps-tri", "Tri", matches!(shape.kind, ShapeKind::Triangle), t).on_press(|st: &mut AppState| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.kind = ShapeKind::Triangle; } st.recomposite(); }))
                        .child(chip("ps-poly", "Poly", matches!(shape.kind, ShapeKind::Polygon), t).on_press(|st: &mut AppState| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.kind = ShapeKind::Polygon; } st.recomposite(); }))
                        .child(chip("ps-star", "Star", matches!(shape.kind, ShapeKind::Star), t).on_press(|st: &mut AppState| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.kind = ShapeKind::Star; } st.recomposite(); })),
                )
                .child(prop_stepper("sh-r", "Radius", format!("{}", shape.corner_radius), t, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.corner_radius = l.shape.corner_radius.saturating_sub(4); } st.recomposite(); }, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.corner_radius = l.shape.corner_radius.saturating_add(4); } st.recomposite(); }))
                .child(prop_stepper("sh-sw", "Stroke W", format!("{}", shape.stroke_width), t, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.stroke_width = l.shape.stroke_width.saturating_sub(1); } st.recomposite(); }, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.stroke_width = l.shape.stroke_width.saturating_add(1); } st.recomposite(); }))
                .child(prop_stepper("sh-w", "Width", format!("{}", shape.w), t, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.w = l.shape.w.saturating_sub(16).max(8); } st.recomposite(); }, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.w = l.shape.w.saturating_add(16); } st.recomposite(); }))
                .child(prop_stepper("sh-h", "Height", format!("{}", shape.h), t, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.h = l.shape.h.saturating_sub(16).max(8); } st.recomposite(); }, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.h = l.shape.h.saturating_add(16); } st.recomposite(); }))
                .child(chip("sh-fill-fg", "Fill Color → FG", false, t).on_press(|st: &mut AppState| { let fg = st.session().foreground; let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.shape.fill = fg; } st.recomposite(); }));
        }
        LayerKind::Fill => {
            body = body
                .child(el().w_full().h(1.0).fill(t.border))
                .child(text("Fill Layer").font(TY_TINY).color(t.accent))
                .child(
                    row()
                        .gap(4.0)
                        .child(chip("fl-solid", "Solid", matches!(fill_spec, FillSpec::Solid { .. }), t).on_press(|st: &mut AppState| { let fg = st.session().foreground; st.mutate_active_fill(|f| *f = FillSpec::Solid { color: fg }); }))
                        .child(chip("fl-lin", "Linear", matches!(fill_spec, FillSpec::LinearGradient { .. }), t).on_press(|st: &mut AppState| { let fg = st.session().foreground; let bg = st.session().background; st.mutate_active_fill(|f| *f = FillSpec::LinearGradient { start: fg, end: bg, angle_deg: 45 }); }))
                        .child(chip("fl-rad", "Radial", matches!(fill_spec, FillSpec::RadialGradient { .. }), t).on_press(|st: &mut AppState| { let fg = st.session().foreground; let bg = st.session().background; st.mutate_active_fill(|f| *f = FillSpec::RadialGradient { inner: fg, outer: bg }); })),
                );
            if let FillSpec::LinearGradient { angle_deg, .. } = fill_spec {
                body = body.child(el().key("fl-ang-wrap").w_full().child(prop_stepper("fl-ang", "Angle (°)", format!("{angle_deg}"), t, |st| st.mutate_active_fill(|f| if let FillSpec::LinearGradient { angle_deg, .. } = f { *angle_deg -= 15; }), |st| st.mutate_active_fill(|f| if let FillSpec::LinearGradient { angle_deg, .. } = f { *angle_deg += 15; }))));
            }
        }
        _ => {
            body = body
                .child(el().w_full().h(1.0).fill(t.border))
                .child(text("Quick Adjustments").font(TY_TINY).color(t.text_muted))
                .child(
                    row()
                        .w_full()
                        .flex_wrap()
                        .gap(4.0)
                        .child(chip("qa-vib", "+ Vibrance", false, t).on_press(|st: &mut AppState| st.dispatch("layer.newAdjustmentLayer.vibrance", json!({}))))
                        .child(chip("qa-crv", "+ Curves", false, t).on_press(|st: &mut AppState| st.dispatch("layer.newAdjustmentLayer.curves", json!({}))))
                        .child(chip("qa-lvl", "+ Levels", false, t).on_press(|st: &mut AppState| st.dispatch("layer.newAdjustmentLayer.levels", json!({}))))
                        .child(chip("qa-bw", "+ B&W", false, t).on_press(|st: &mut AppState| st.dispatch("layer.newAdjustmentLayer.blackAndWhite", json!({}))))
                        .child(chip("qa-lut", "+ LUT", false, t).on_press(|st: &mut AppState| st.dispatch("layer.newAdjustmentLayer.colorLookup", json!({}))))
                        .child(chip("qa-inv", "Invert", false, t).on_press(|st: &mut AppState| st.dispatch("image.adjustments.invert", json!({})))),
                );
        }
    }

    // Layer Style FX (available on every layer!)
    body = body
        .child(el().w_full().h(1.0).fill(t.border))
        .child(text("Layer Style FX").font(TY_TINY).color(t.text_muted))
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(4.0)
                .child(chip("fx-ds", "Drop Shadow", fx.drop_shadow_on, t).on_press(|st: &mut AppState| st.dispatch("layer.layerStyle.dropShadow", json!({}))))
                .child(chip("fx-og", "Outer Glow", fx.outer_glow_on, t).on_press(|st: &mut AppState| st.dispatch("layer.layerStyle.outerGlow", json!({}))))
                .child(chip("fx-co", "Overlay", fx.color_overlay_on, t).on_press(|st: &mut AppState| st.dispatch("layer.layerStyle.colorOverlay", json!({})))),
        );
    if fx.drop_shadow_on {
        body = body
            .child(prop_stepper("ds-blur", "DS Blur", format!("{}", fx.drop_shadow_blur), t, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.effects.drop_shadow_blur = l.effects.drop_shadow_blur.saturating_sub(2); } st.recomposite(); }, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.effects.drop_shadow_blur = l.effects.drop_shadow_blur.saturating_add(2); } st.recomposite(); }))
            .child(prop_stepper("ds-op", "DS Opacity", format!("{}", fx.drop_shadow_opacity), t, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.effects.drop_shadow_opacity = l.effects.drop_shadow_opacity.saturating_sub(20); } st.recomposite(); }, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.effects.drop_shadow_opacity = l.effects.drop_shadow_opacity.saturating_add(20); } st.recomposite(); }));
    }
    if fx.outer_glow_on {
        body = body
            .child(prop_stepper("og-rad", "Glow Rad", format!("{}", fx.outer_glow_radius), t, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.effects.outer_glow_radius = l.effects.outer_glow_radius.saturating_sub(2); } st.recomposite(); }, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.effects.outer_glow_radius = l.effects.outer_glow_radius.saturating_add(2); } st.recomposite(); }))
            .child(prop_stepper("og-op", "Glow Op", format!("{}", fx.outer_glow_opacity), t, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.effects.outer_glow_opacity = l.effects.outer_glow_opacity.saturating_sub(20); } st.recomposite(); }, |st| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.effects.outer_glow_opacity = l.effects.outer_glow_opacity.saturating_add(20); } st.recomposite(); }));
    }
    if fx.color_overlay_on {
        body = body.child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(chip("co-fg", "Overlay → FG", false, t).on_press(|st: &mut AppState| { let fg = st.session().foreground; let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.effects.color_overlay_color = fg; } st.recomposite(); }))
                .child(
                    row()
                        .gap(4.0)
                        .child(chip("co-d", "−", false, t).on_press(|st: &mut AppState| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.effects.color_overlay_opacity = l.effects.color_overlay_opacity.saturating_sub(20); } st.recomposite(); }))
                        .child(text(format!("{}", fx.color_overlay_opacity)).font(TY_MONO).color(t.text))
                        .child(chip("co-i", "+", false, t).on_press(|st: &mut AppState| { let i = st.session().active_layer_idx(); if let Some(l) = st.session_mut().doc.layers.get_mut(i) { l.effects.color_overlay_opacity = l.effects.color_overlay_opacity.saturating_add(20); } st.recomposite(); })),
                ),
        );
    }

    body.child(crate::panels_pro::smart_object_section(s, t))
}

fn history_panel(s: &AppState, t: &StudioTheme) -> El {
    let cur_pos = s.session().past.len();
    let mut list = col().w_full().gap(2.0);
    for (i, lbl) in s.session().history_labels.iter().enumerate().rev() {
        let is_cur = i == cur_pos;
        let is_future = i > cur_pos;
        list = list.child(
            row()
                .key(format!("hist-{i}"))
                .w_full()
                .h(24.0)
                .px(8.0)
                .radius(5.0)
                .items_center()
                .justify_between()
                .fill(if is_cur { t.active_tint } else { Color::TRANSPARENT })
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.session_mut().jump_to_history(i);
                    st.recomposite();
                })
                .child(
                    text(lbl.clone())
                        .font(TY_MICRO)
                        .color(if is_cur { t.accent } else if is_future { t.text_muted } else { t.text_secondary }),
                )
                .child(text(if is_cur { "●" } else { "" }).font(TY_TINY).color(t.accent)),
        );
    }
    col()
        .w_full()
        .gap(6.0)
        .child(
            text(format!("{} undo · {} redo (click any state)", s.session().past.len(), s.session().future.len()))
                .font(TY_TINY)
                .color(t.text_muted),
        )
        .child(list)
}

fn actions_panel(s: &AppState, t: &StudioTheme, kit: &Kit) -> El {
    let sess = s.session();
    let rec = sess.recording;
    let active_i = sess.active_action_idx.min(sess.action_sets.len().saturating_sub(1));
    let cursor = sess.action_step_cursor;

    let mut set_chips = row().w_full().flex_wrap().gap(3.0);
    for (i, a) in sess.action_sets.iter().enumerate() {
        set_chips = set_chips.child(
            chip(&format!("act-set-{i}"), &a.name, i == active_i, t).on_press(move |st: &mut AppState| {
                st.session_mut().active_action_idx = i;
                st.session_mut().action_step_cursor = 0;
            }),
        );
    }

    let mut list = col().w_full().gap(2.0);
    if let Some(act) = sess.action_sets.get(active_i) {
        for (i, step) in act.steps.iter().enumerate() {
            let is_cur = i == cursor && !act.steps.is_empty();
            list = list.child(
                row()
                    .key(format!("act-step-{i}"))
                    .w_full()
                    .h(24.0)
                    .px(4.0)
                    .gap(3.0)
                    .radius(4.0)
                    .items_center()
                    .fill(if is_cur { t.active_tint } else { t.card_bg })
                    .border(1.0, if is_cur { t.accent } else { t.border })
                    .child(
                        row()
                            .key(format!("act-chk-{i}"))
                            .size(18.0, 18.0)
                            .radius(4.0)
                            .center()
                            .fill(if step.enabled { t.accent } else { t.input_bg })
                            .border(1.0, if step.enabled { t.accent } else { t.border_strong })
                            .hit()
                            .on_press(move |st: &mut AppState| st.session_mut().toggle_action_step(i))
                            .child(text(if step.enabled { "✓" } else { "" }).font(TY_TINY).color(Color::WHITE)),
                    )
                    .child(
                        row()
                            .grow(1.0)
                            .clip_rounded(2.0)
                            .child(text(format!("{}. {}", i + 1, step.id)).font(TY_MICRO).color(if step.enabled { t.text } else { t.text_muted })),
                    )
                    .child(chip(&format!("act-up-{i}"), "↑", false, t).on_press(move |st: &mut AppState| st.session_mut().move_action_step(i, true)))
                    .child(chip(&format!("act-dn-{i}"), "↓", false, t).on_press(move |st: &mut AppState| st.session_mut().move_action_step(i, false)))
                    .child(chip(&format!("act-del-{i}"), "×", false, t).on_press(move |st: &mut AppState| st.session_mut().delete_action_step(i))),
            );
        }
    }

    let quick_cmds: &[(&str, &str)] = &[
        ("Auto Tone", "image.autoTone"),
        ("Sharpen", "filter.sharpen.sharpen"),
        ("Vignette", "filter.lens.vignette"),
        ("Tilt-Shift", "filter.blur.tiltShift"),
        ("Film Grain", "filter.plugin.filmGrain"),
        ("Halftone", "filter.stylize.halftone"),
    ];
    let mut quick_row = row().w_full().flex_wrap().gap(3.0);
    for &(lbl, cid) in quick_cmds {
        let cmd_s = cid.to_string();
        quick_row = quick_row.child(chip(&format!("act-add-{cid}"), &format!("+{lbl}"), false, t).on_press(move |st: &mut AppState| {
            st.session_mut().add_step_to_active_action(cmd_s.clone(), json!({}));
            st.toast(format!("Added {lbl} step"), false);
        }));
    }

    col()
        .w_full()
        .gap(3.5)
        .child(set_chips)
        .child(
            row()
                .w_full()
                .gap(4.0)
                .items_center()
                .child(el().w(148.0).child(TextInput::new(&s.action_name_edit).placeholder("Action name").on_edit(|st: &mut AppState| &mut st.action_name_edit).build(kit).key("act-name-input")))
                .child(chip("act-new", "New", false, t).on_press(|st: &mut AppState| {
                    let nm = st.action_name_edit.text.trim().to_string();
                    let name = if nm.is_empty() { format!("Action {}", st.session().action_sets.len() + 1) } else { nm };
                    st.session_mut().new_action_set(name.clone());
                    st.toast(format!("Created action '{name}'"), false);
                }))
                .child(chip("act-dup", "Dup", false, t).on_press(|st: &mut AppState| st.session_mut().duplicate_active_action()))
                .child(chip("act-rm", "Del", false, t).on_press(|st: &mut AppState| {
                    let i = st.session().active_action_idx;
                    st.session_mut().delete_action_set(i);
                })),
        )
        .child(
            row()
                .w_full()
                .gap(4.0)
                .child(chip("act-rec", if rec { "■ Stop" } else { "● Rec" }, rec, t).on_press(|st: &mut AppState| {
                    let s = st.session_mut();
                    s.recording = !s.recording;
                }))
                .child(chip("act-play", "▶ Play", true, t).on_press(|st: &mut AppState| {
                    let i = st.session().active_action_idx;
                    match st.session_mut().play_action_set(i) {
                        Ok(n) => {
                            st.recomposite();
                            st.toast(format!("Played {n} step(s)"), false);
                        }
                        Err(e) => st.toast(e, true),
                    }
                }))
                .child(chip("act-step", "Step", false, t).on_press(|st: &mut AppState| {
                    match st.session_mut().step_active_action() {
                        Ok(Some(cid)) => {
                            st.recomposite();
                            st.toast(format!("Ran {cid}"), false);
                        }
                        Ok(None) => st.toast("No enabled steps", false),
                        Err(e) => st.toast(e, true),
                    }
                }))
                .child(chip("act-clr", "Clear Rec", false, t).on_press(|st: &mut AppState| {
                    st.session_mut().recorded_actions.clear();
                })),
        )
        .child(text(format!("Steps ({} · {} recorded)", sess.action_sets.get(active_i).map_or(0, |a| a.steps.len()), sess.recorded_actions.len())).font(TY_TINY).color(t.text_muted))
        .child(list)
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(text("Quick-Add Step").font(TY_TINY).color(t.text_muted))
                .child(
                    row()
                        .gap(3.0)
                        .child(chip("act-exp", "Save JSON", false, t).on_press(|st: &mut AppState| {
                            let p = st.action_json_path_edit.text.clone();
                            match st.session().export_actions_json(&p) {
                                Ok(b) => st.toast(format!("Saved actions ({b}B)"), false),
                                Err(e) => st.toast(e, true),
                            }
                        }))
                        .child(chip("act-imp", "Load JSON", false, t).on_press(|st: &mut AppState| {
                            let p = st.action_json_path_edit.text.clone();
                            match st.session_mut().import_actions_json(&p) {
                                Ok(n) => st.toast(format!("Loaded {n} action(s)"), false),
                                Err(e) => st.toast(e, true),
                            }
                        })),
                ),
        )
        .child(quick_row)
        .child(el().w_full().child(TextInput::new(&s.action_json_path_edit).placeholder("/tmp/actions.json").on_edit(|st: &mut AppState| &mut st.action_json_path_edit).build(kit).key("act-json-input")))
}

fn layers_panel(s: &AppState, t: &StudioTheme) -> El {
    let sess = s.session();
    let active_idx = sess.active_layer_idx();
    let active_blend = sess.doc.layers.get(active_idx).map(|l| l.blend).unwrap_or(BlendMode::Normal);
    let active_op = sess.doc.layers.get(active_idx).map(|l| l.opacity).unwrap_or(255);
    let active_pct = (active_op as u32 * 100) / 255;

    let mut rows = col().w_full().gap(3.0);
    for (idx, layer) in sess.doc.layers.iter().enumerate().rev() {
        let keep = match s.layer_filter {
            LayerFilter::All => true,
            LayerFilter::Raster => layer.kind == LayerKind::Raster,
            LayerFilter::Adj => layer.kind == LayerKind::Adjustment,
            LayerFilter::Text => layer.kind == LayerKind::Text,
            LayerFilter::Shape => layer.kind == LayerKind::Shape,
            LayerFilter::Fill => layer.kind == LayerKind::Fill,
        };
        if !keep { continue; }
        let is_active = idx == active_idx;
        let vis = layer.flags.visible;
        let (badge, bcol) = match layer.kind {
            LayerKind::Raster => ("IMG", rgb(56, 189, 248)),
            LayerKind::Group => ("GRP", rgb(251, 191, 36)),
            LayerKind::Adjustment => ("ADJ", rgb(168, 85, 247)),
            LayerKind::Fill => ("FIL", rgb(236, 72, 153)),
            LayerKind::Text => ("TXT", rgb(52, 211, 153)),
            LayerKind::Shape => ("SHP", rgb(249, 115, 22)),
            LayerKind::SmartObject => ("SMT", rgb(99, 102, 241)),
        };
        let nm = String::from_utf8_lossy(&layer.name).into_owned();
        let fx_tag = if layer.effects.has_any() { " · fx" } else { "" };
        let mask_tag = if layer.has_mask { " · M" } else { "" };
        let op_pct = (layer.opacity as u32 * 100) / 255;

        rows = rows.child(
            row()
                .key(format!("layer-row-{}", layer.id))
                .w_full()
                .h(40.0)
                .px(6.0)
                .gap(7.0)
                .items_center()
                .radius(3.0)
                .fill(if is_active { t.row_selected } else { t.dock_bg })
                .border_sides(if is_active { [1.0, 1.0, 1.0, 2.0] } else { [0.0, 0.0, 1.0, 0.0] }, if is_active { t.accent } else { t.border })
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| st.select_layer(idx))
                .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
                    match d.phase {
                        Phase::Down => {
                            st.layer_drag_from = Some(idx);
                            st.layer_drag_over = Some(idx);
                        }
                        Phase::Move => {
                            let step = (d.dy / 40.0).round() as isize;
                            let max_i = st.session().doc.layers.len().saturating_sub(1) as isize;
                            // Layer list is reversed (top layer = index len-1)
                            let target = (idx as isize - step).clamp(0, max_i) as usize;
                            st.layer_drag_over = Some(target);
                        }
                        Phase::Up => {
                            if let (Some(from), Some(to)) = (st.layer_drag_from.take(), st.layer_drag_over.take()) {
                                if from != to {
                                    st.session_mut().reorder_layer(from, to);
                                    st.recomposite();
                                }
                            }
                        }
                    }
                })
                .child(
                    row()
                        .key(format!("layer-eye-{}", layer.id))
                        .size(22.0, 22.0)
                        .radius(4.0)
                        .center()
                        .hover(t.hover)
                        .hit()
                        .on_press(move |st: &mut AppState| {
                            if let Some(l) = st.session_mut().doc.layers.get_mut(idx) {
                                l.flags.visible = !l.flags.visible;
                            }
                            st.recomposite();
                        })
                        .child(icon(if vis { &IC_EYE } else { &IC_EYE_OFF }, 13.0).color(if vis { t.text_secondary } else { t.text_muted })),
                )
                .child(
                    row()
                        .size(30.0, 22.0)
                        .radius(4.0)
                        .center()
                        .fill(rgba((bcol.r * 255.0) as u8, (bcol.g * 255.0) as u8, (bcol.b * 255.0) as u8, 0.2))
                        .border(1.0, bcol)
                        .child(text(badge).font(TY_TINY).color(bcol)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .gap(1.0)
                        .child(text(nm).font(TY_UI).color(if vis { t.text } else { t.text_muted }))
                        .child(
                            text(format!("{} · {}%{}{}", StudioSession::blend_mode_label(layer.blend), op_pct, fx_tag, mask_tag))
                                .font(TY_TINY)
                                .color(t.text_muted),
                        ),
                ),
        );
    }

    let footer = row()
        .w_full()
        .h(34.0)
        .px(6.0)
        .gap(2.0)
        .items_center()
        .justify_between()
        .fill(t.bar_bg)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.border)
        .child(mini_btn("ly-new", &IC_PLUS, false, t).help("New Layer").on_press(|st: &mut AppState| st.dispatch("layer.new.layer", json!({}))))
        .child(mini_btn("ly-grp", &IC_FOLDER, false, t).help("New Group").on_press(|st: &mut AppState| st.dispatch("layer.new.group", json!({}))))
        .child(mini_btn("ly-adj", &IC_SPARKLES, false, t).help("New Adjustment").on_press(|st: &mut AppState| st.dispatch("layer.newAdjustmentLayer.vibrance", json!({}))))
        .child(mini_btn("ly-msk", &IC_MASK, false, t).help("Add Layer Mask").on_press(|st: &mut AppState| st.dispatch("layer.layerMask.revealAll", json!({}))))
        .child(mini_btn("ly-dup", &IC_COPY, false, t).help("Duplicate").on_press(|st: &mut AppState| st.dispatch("layer.duplicateLayer", json!({}))))
        .child(mini_btn("ly-up", &IC_UP, false, t).help("Bring Forward").on_press(|st: &mut AppState| st.dispatch("layer.arrange.bringForward", json!({}))))
        .child(mini_btn("ly-dn", &IC_DOWN, false, t).help("Send Backward").on_press(|st: &mut AppState| st.dispatch("layer.arrange.sendBackward", json!({}))))
        .child(mini_btn("ly-mrg", &IC_MERGE, false, t).help("Merge Down").on_press(|st: &mut AppState| st.dispatch("layer.mergeDown", json!({}))))
        .child(mini_btn("ly-del", &IC_TRASH, false, t).help("Delete Layer").on_press(|st: &mut AppState| st.dispatch("layer.delete.layer", json!({}))));

    col()
        .w_full()
        .grow(1.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.border)
        .child(
            row()
                .w_full()
                .h(28.0)
                .px(10.0)
                .items_center()
                .justify_between()
                .fill(t.bar_bg)
                .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
                .child(
                    row()
                        .gap(6.0)
                        .items_center()
                        .child(icon(&IC_LAYERS, 13.0).color(t.accent))
                        .child(text("Layers").font(TY_UI_SEMI).color(t.text)),
                )
                .child(
                    row()
                        .gap(4.0)
                        .items_center()
                        .child(chip("ly-fx-dlg", "fx", false, t).on_press(|st: &mut AppState| st.open_layer_style()))
                        .child(chip("ly-flat", "Flatten", false, t).on_press(|st: &mut AppState| st.dispatch("layer.flattenImage", json!({}))))
                        .child(text(format!("{}", sess.doc.layers.len())).font(TY_MONO).color(t.text_muted)),
                ),
        )
        .child(
            row()
                .w_full()
                .h(32.0)
                .px(8.0)
                .gap(5.0)
                .items_center()
                .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
                .child(
                    row()
                        .key("btn-blend-mode")
                        .grow(1.0)
                        .h(22.0)
                        .px(8.0)
                        .radius(4.0)
                        .items_center()
                        .justify_between()
                        .fill(t.input_bg)
                        .border(1.0, t.border)
                        .hover(t.hover)
                        .hit()
                        .on_press(|st: &mut AppState| st.modal = Some(ActiveModal::BlendPicker))
                        .child(text(StudioSession::blend_mode_label(active_blend)).font(TY_MICRO).color(t.text)),
                )
                .child(chip("op-dec", "−", false, t).on_press(|st: &mut AppState| {
                    let i = st.session().active_layer_idx();
                    if let Some(l) = st.session_mut().doc.layers.get_mut(i) {
                        l.opacity = l.opacity.saturating_sub(25);
                    }
                    st.recomposite();
                }))
                .child(text(format!("{active_pct}%")).font(TY_MONO).color(t.text))
                .child(chip("op-inc", "+", false, t).on_press(|st: &mut AppState| {
                    let i = st.session().active_layer_idx();
                    if let Some(l) = st.session_mut().doc.layers.get_mut(i) {
                        l.opacity = l.opacity.saturating_add(25);
                    }
                    st.recomposite();
                })),
        )
        .child(
            row()
                .w_full()
                .h(26.0)
                .px(6.0)
                .gap(3.0)
                .items_center()
                .fill(t.dock_bg)
                .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
                .child(chip("lf-all", "All", s.layer_filter == LayerFilter::All, t).on_press(|st: &mut AppState| st.layer_filter = LayerFilter::All))
                .child(chip("lf-img", "IMG", s.layer_filter == LayerFilter::Raster, t).on_press(|st: &mut AppState| st.layer_filter = LayerFilter::Raster))
                .child(chip("lf-adj", "ADJ", s.layer_filter == LayerFilter::Adj, t).on_press(|st: &mut AppState| st.layer_filter = LayerFilter::Adj))
                .child(chip("lf-txt", "TXT", s.layer_filter == LayerFilter::Text, t).on_press(|st: &mut AppState| st.layer_filter = LayerFilter::Text))
                .child(chip("lf-shp", "SHP", s.layer_filter == LayerFilter::Shape, t).on_press(|st: &mut AppState| st.layer_filter = LayerFilter::Shape))
                .child(chip("lf-fil", "FIL", s.layer_filter == LayerFilter::Fill, t).on_press(|st: &mut AppState| st.layer_filter = LayerFilter::Fill)),
        )
        .child(el().key("layers-scroll").w_full().grow(1.0).padding(5.0).scroll(ScrollSpec { stick_bottom: false }).child(rows))
        .child(footer)
}

fn right_dock(s: &AppState, t: &StudioTheme, kit: &Kit) -> El {
    let tab_btn = |rt: RightTab, lbl: &str| {
        let active = s.right_tab == rt;
        row()
            .key(format!("rtab-{lbl}"))
            .h(22.0)
            .px(7.0)
            .radius(0.0)
            .center()
            .fill(if active { t.panel_bg } else { Color::TRANSPARENT })
            .hover(t.hover)
            .hit()
            .on_press(move |st: &mut AppState| st.right_tab = rt)
            .child(text(lbl.to_string()).font(TY_TINY).color(if active { t.text } else { t.text_muted }))
    };
    let tab_row = col()
        .w_full()
        .fill(t.tab_strip)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.border)
        .child(
            row()
                .w_full()
                .h(22.0)
                .px(3.0)
                .gap(1.0)
                .items_center()
                .child(tab_btn(RightTab::Props, "Props"))
                .child(tab_btn(RightTab::Color, "Color"))
                .child(tab_btn(RightTab::Histogram, "Hist"))
                .child(tab_btn(RightTab::Channels, "Chan"))
                .child(tab_btn(RightTab::Paths, "Paths")),
        )
        .child(
            row()
                .w_full()
                .h(22.0)
                .px(3.0)
                .gap(1.0)
                .items_center()
                .border_sides([1.0, 0.0, 0.0, 0.0], t.border)
                .child(tab_btn(RightTab::Brushes, "Brush"))
                .child(tab_btn(RightTab::Presets, "Preset"))
                .child(tab_btn(RightTab::Vars, "Vars"))
                .child(tab_btn(RightTab::History, "History"))
                .child(tab_btn(RightTab::Actions, "Actions")),
        );

    let body = match s.right_tab {
        RightTab::Color => color_panel(s, t, kit),
        RightTab::Props => props_panel(s, t, kit),
        RightTab::Histogram => histogram_chart(s, t),
        RightTab::Channels => crate::panels_pro::channels_panel(s, t),
        RightTab::Paths => crate::panels_pro::paths_panel(s, t),
        RightTab::Brushes => crate::panels_pro::brushes_panel(s, t),
        RightTab::Presets => crate::panels_pro::presets_panel(s, t),
        RightTab::Vars => crate::panels_pro::variables_panel(s, t, kit),
        RightTab::History => history_panel(s, t),
        RightTab::Actions => actions_panel(s, t, kit),
    };

    col()
        .w(304.0)
        .h_full()
        .gap(4.0)
        .padding(4.0)
        .fill(t.dock_bg)
        .border_sides([0.0, 0.0, 0.0, 1.0], t.border)
        .child(
            col()
                .w_full()
                .radius(3.0)
                .fill(t.panel_bg)
                .border(1.0, t.border)
                .child(tab_row)
                .child(
                    el().key(format!("right-panel-scroll-{:?}", s.right_tab))
                        .w_full()
                        .h(332.0)
                        .padding(8.0)
                        .scroll(ScrollSpec { stick_bottom: false })
                        .child(body),
                ),
        )
        .child(
            el().w_full()
                .grow(1.0)
                .radius(3.0)
                .fill(t.panel_bg)
                .border(1.0, t.border)
                .child(layers_panel(s, t)),
        )
}

fn status_bar(s: &AppState, t: &StudioTheme) -> El {
    let sess = s.session();
    let xy = s.hover_doc.map_or("—".to_string(), |(x, y)| format!("{x}, {y} px"));
    let c = s.sampled_rgba;
    row()
        .w_full()
        .h(22.0)
        .px(10.0)
        .gap(14.0)
        .items_center()
        .justify_between()
        .fill(t.bar_bg)
        .border_sides([1.0, 0.0, 0.0, 0.0], t.border)
        .child(
            row()
                .gap(12.0)
                .items_center()
                .child(text(format!("{}%", (s.zoom * 100.0).round() as u32)).font(TY_MONO).color(t.text))
                .child(text(format!("Doc: {} × {} px @ {} ppi · RGB/8", sess.doc.w, sess.doc.h, sess.doc.ppi)).font(TY_MONO).color(t.text_muted))
                .child(text(format!("Cursor: {xy}")).font(TY_MONO).color(t.text_muted))
                .child(
                    row()
                        .gap(4.0)
                        .items_center()
                        .child(el().size(10.0, 10.0).radius(2.0).fill(to_rune_color(c)).border(1.0, t.border_strong))
                        .child(text(format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)).font(TY_MONO).color(t.text_muted)),
                ),
        )
        .child(
            row()
                .gap(12.0)
                .items_center()
                .child(text(format!("Render: {:.1} ms", s.last_render_ms)).font(TY_MONO).color(t.text_muted))
                .child(text(format!("Layers: {}", sess.doc.layers.len())).font(TY_MONO).color(t.text_muted))
                .child(text("Rattle Core · AnTT Verified").font(TY_TINY).color(t.success)),
        )
}

pub fn view(s: &AppState, cx: &mut Cx<AppState>) -> El {
    let t = s.theme();
    let (win_w, win_h) = cx.window_size();
    let kit_val = Kit::neutral(t.dark);
    let kit = &kit_val;
    let mut root = col()
        .w_full()
        .h_full()
        .fill(t.stage_bg)
        .child(top_menu_bar(s, t))
        .child(tool_options_bar(s, t))
        .child(doc_tab_bar(s, t))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .child(left_toolbar(s, t))
                .child(center_canvas_stage(s, t, win_w, win_h))
                .child(right_dock(s, t, kit)),
        )
        .child(status_bar(s, t));

    if let Some(m) = menu_overlay(s, t) {
        root = root.child(el().key("slot-menu").w_full().h_full().absolute(0.0, 0.0).child(m));
    }
    if let Some(d) = modal_overlay(s, t, kit) {
        root = root.child(el().key("slot-modal").w_full().h_full().absolute(0.0, 0.0).child(d));
    }
    if let Some(ts) = toast_stack(s, t) {
        root = root.child(el().key("slot-toast").w_full().h_full().absolute(0.0, 0.0).inert().child(ts));
    }
    root
}
