//! Studio Pro v3 interactive modals (Phases 1–4, pure safe Rust + `anomalyco/rune`):
//! - Select & Mask Workspace (Smooth/Feather/Contrast/ShiftEdge/Decontaminate + 6 view modes)
//! - Warp Transform 4×4 Bicubic Cage (draggable 16 control handles + Arc/Flag/Fish/Inflate/Rise)
//! - Blur & Lens Gallery (Field, Iris Bokeh, Spin, Path, Lens Correction)
//! - Extended Layer Style & Blend-If (Inner Shadow/Glow, Satin, Grad/Pattern Overlay, Bevel, Split Luma)
//! - Color Lab (.cube 3D LUTs, ICC Soft-Proof & Gamut Warning, Replace Color, HDR/Focus/Pano)
//! - Save for Web / Slices (.ora OpenRaster, .svg Vector Paths, multi-slice PNG batch export)

use rattlecraft_engine::studio_pro3::{
    BlurGalleryMode, ColorProfile, SelectMaskView, WarpCage, WarpPreset,
};
use rune::{Color, Drag, El, LineCap, Phase, Shape, SurfaceFit, col, el, icon, row, text};
use rune_kit::{Kit, TextInput};
use serde_json::json;

use crate::state::AppState;
use crate::theme::{
    IC_CLOSE, StudioTheme, TY_MICRO, TY_MONO, TY_TINY, TY_TITLE, TY_UI, TY_UI_SEMI, rgba,
};

fn chip(key: &str, lbl: &str, active: bool, t: &StudioTheme) -> El {
    row()
        .key(key.to_string())
        .h(22.0)
        .px(7.0)
        .center()
        .radius(4.0)
        .fill(if active { t.active_tint } else { t.card_bg })
        .border(1.0, if active { t.accent } else { t.border })
        .hover(t.hover)
        .hit()
        .child(text(lbl.to_string()).font(TY_TINY).color(if active { t.accent } else { t.text }))
}

fn btn_primary(key: &str, lbl: &str, t: &StudioTheme) -> El {
    row()
        .key(key.to_string())
        .h(28.0)
        .px(14.0)
        .center()
        .radius(5.0)
        .fill(t.accent)
        .hover(t.accent_hover)
        .hit()
        .child(text(lbl.to_string()).font(TY_UI_SEMI).color(Color::WHITE))
}

fn btn_ghost(key: &str, lbl: &str, t: &StudioTheme) -> El {
    row()
        .key(key.to_string())
        .h(28.0)
        .px(12.0)
        .center()
        .radius(5.0)
        .fill(t.card_bg)
        .border(1.0, t.border_strong)
        .hover(t.hover)
        .hit()
        .child(text(lbl.to_string()).font(TY_UI).color(t.text))
}

fn mini_step(
    key: &str,
    label: &str,
    val: String,
    t: &StudioTheme,
    on_dec: impl Fn(&mut AppState) + 'static,
    on_inc: impl Fn(&mut AppState) + 'static,
) -> El {
    row()
        .key(key.to_string())
        .w_full()
        .h(22.0)
        .items_center()
        .justify_between()
        .child(text(label.to_string()).font(TY_TINY).color(t.text_muted))
        .child(
            row()
                .gap(3.0)
                .items_center()
                .child(row().key(format!("{key}-d")).size(20.0, 20.0).radius(4.0).fill(t.card_bg).border(1.0, t.border).hover(t.hover).center().hit().on_press(on_dec).child(text("−").font(TY_TINY).color(t.text)))
                .child(row().w(44.0).center().child(text(val).font(TY_MONO).color(t.text)))
                .child(row().key(format!("{key}-i")).size(20.0, 20.0).radius(4.0).fill(t.card_bg).border(1.0, t.border).hover(t.hover).center().hit().on_press(on_inc).child(text("+").font(TY_TINY).color(t.text))),
        )
}

fn modal_header(title: &str, subtitle: &str, t: &StudioTheme, on_close: impl Fn(&mut AppState) + 'static) -> El {
    row()
        .w_full()
        .justify_between()
        .items_center()
        .child(
            col()
                .gap(2.0)
                .child(text(title.to_string()).font(TY_TITLE).color(t.text))
                .child(text(subtitle.to_string()).font(TY_TINY).color(t.text_muted)),
        )
        .child(
            row()
                .size(26.0, 26.0)
                .radius(6.0)
                .center()
                .hover(t.hover)
                .hit()
                .on_press(on_close)
                .child(icon(&IC_CLOSE, 14.0).color(t.text_muted)),
        )
}

// 1. Select & Mask Workspace
pub fn select_mask_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let p = s.sm_params;
    let views = [
        SelectMaskView::OnionSkin, SelectMaskView::Overlay, SelectMaskView::OnBlack,
        SelectMaskView::OnWhite, SelectMaskView::BlackWhite, SelectMaskView::MarchingAnts,
    ];
    let mut vrow = row().flex_wrap().gap(3.0);
    for v in views {
        vrow = vrow.child(chip(&format!("sm-v-{v:?}"), v.label(), p.view == v, t).on_press(move |st: &mut AppState| {
            st.sm_params.view = v;
            st.refresh_sm_preview();
        }));
    }
    col()
        .w(710.0).padding(18.0).gap(12.0).radius(12.0).fill(t.panel_bg).border(1.0, t.border_strong).shadow(22.0, 48.0, t.shadow).hit().on_press(|_: &mut AppState| {})
        .child(modal_header("Select and Mask", "Refine edge workspace with live preview, decontamination & alpha channel export", t, |st| st.modal = None))
        .child(
            row().w_full().gap(14.0)
                .child(el().w(420.0).h(262.0).radius(6.0).clip_rounded(6.0).fill(t.histogram_bg).border(1.0, t.border_strong).child(el().w_full().h_full().pixels_fit(&s.sm_preview_pixels, SurfaceFit::Fill)))
                .child(
                    col().w(240.0).gap(7.0)
                        .child(text("View Mode").font(TY_MICRO).color(t.text_muted))
                        .child(vrow)
                        .child(mini_step("sm-sm", "Smooth", format!("{}", p.smooth), t, |st| { st.sm_params.smooth = st.sm_params.smooth.saturating_sub(2); st.refresh_sm_preview(); }, |st| { st.sm_params.smooth = (st.sm_params.smooth + 2).min(30); st.refresh_sm_preview(); }))
                        .child(mini_step("sm-ft", "Feather", format!("{} px", p.feather), t, |st| { st.sm_params.feather = st.sm_params.feather.saturating_sub(2); st.refresh_sm_preview(); }, |st| { st.sm_params.feather = (st.sm_params.feather + 2).min(30); st.refresh_sm_preview(); }))
                        .child(mini_step("sm-ct", "Contrast", format!("{}%", p.contrast), t, |st| { st.sm_params.contrast = st.sm_params.contrast.saturating_sub(10); st.refresh_sm_preview(); }, |st| { st.sm_params.contrast = (st.sm_params.contrast + 10).min(100); st.refresh_sm_preview(); }))
                        .child(mini_step("sm-sh", "Shift Edge", format!("{:+}", p.shift_edge), t, |st| { st.sm_params.shift_edge = (st.sm_params.shift_edge - 2).max(-16); st.refresh_sm_preview(); }, |st| { st.sm_params.shift_edge = (st.sm_params.shift_edge + 2).min(16); st.refresh_sm_preview(); }))
                        .child(mini_step("sm-dc", "Decontaminate", format!("{}%", p.decontaminate), t, |st| { st.sm_params.decontaminate = st.sm_params.decontaminate.saturating_sub(15); st.refresh_sm_preview(); }, |st| { st.sm_params.decontaminate = (st.sm_params.decontaminate + 15).min(100); st.refresh_sm_preview(); }))
                        .child(chip("sm-alpha", "Save as Alpha Channel", false, t).on_press(|st: &mut AppState| {
                            st.dispatch("select.saveToAlpha", json!({}));
                        })),
                ),
        )
        .child(
            row().w_full().justify_end().gap(8.0)
                .child(btn_ghost("sm-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("sm-ok", "Apply Mask", t).on_press(|st: &mut AppState| st.apply_sm_modal())),
        )
}

// 2. Warp Transform 4×4 Bicubic Cage
pub fn warp_cage_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let pw = 450.0f32;
    let ph = 280.0f32;
    let mut stage = el().key("wc-stage").size(pw, ph).radius(6.0).clip_rounded(6.0).fill(t.histogram_bg).border(1.0, t.border_strong).hit()
        .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
            let nx = (d.x / pw).clamp(-0.15, 1.15);
            let ny = (d.y / ph).clamp(-0.15, 1.15);
            match d.phase {
                Phase::Down => {
                    let mut best = (0usize, 0usize);
                    let mut bd = f32::MAX;
                    for r in 0..4 {
                        for c in 0..4 {
                            let (px, py) = st.wc_cage.pts[r][c];
                            let dist = (px - nx).hypot(py - ny);
                            if dist < bd { bd = dist; best = (r, c); }
                        }
                    }
                    st.wc_drag = Some(best);
                    st.wc_cage.pts[best.0][best.1] = (nx, ny);
                    st.refresh_wc_preview();
                }
                Phase::Move => {
                    if let Some((r, c)) = st.wc_drag {
                        st.wc_cage.pts[r][c] = (nx, ny);
                        st.refresh_wc_preview();
                    }
                }
                Phase::Up => { st.wc_drag = None; }
            }
        })
        .child(el().w_full().h_full().pixels_fit(&s.wc_preview_pixels, SurfaceFit::Fill));

    let mut mesh = Shape::new();
    for r in 0..4 {
        for c in 0..3 {
            let a = s.wc_cage.pts[r][c]; let b = s.wc_cage.pts[r][c + 1];
            mesh = mesh.line([a.0 * pw, a.1 * ph], [b.0 * pw, b.1 * ph], 1.2, LineCap::Round, rgba(56, 189, 248, 0.80));
        }
    }
    for c in 0..4 {
        for r in 0..3 {
            let a = s.wc_cage.pts[r][c]; let b = s.wc_cage.pts[r + 1][c];
            mesh = mesh.line([a.0 * pw, a.1 * ph], [b.0 * pw, b.1 * ph], 1.2, LineCap::Round, rgba(56, 189, 248, 0.80));
        }
    }
    stage = stage.child(el().size(pw, ph).absolute(0.0, 0.0).shape(mesh).inert());
    for r in 0..4 {
        for c in 0..4 {
            let p = s.wc_cage.pts[r][c];
            stage = stage.child(
                el().key(format!("wc-pt-{r}-{c}")).size(9.0, 9.0).radius(4.5).fill(t.accent).border(1.5, Color::WHITE)
                    .absolute(p.0 * pw - 4.5, p.1 * ph - 4.5).inert(),
            );
        }
    }

    let mut pr = row().flex_wrap().gap(4.0);
    for wp in [WarpPreset::Reset, WarpPreset::Arc, WarpPreset::Flag, WarpPreset::Fish, WarpPreset::Inflate, WarpPreset::Rise] {
        pr = pr.child(chip(&format!("wc-p-{wp:?}"), wp.label(), false, t).on_press(move |st: &mut AppState| {
            st.wc_cage = WarpCage::preset(wp);
            st.refresh_wc_preview();
        }));
    }

    col()
        .w(710.0).padding(18.0).gap(12.0).radius(12.0).fill(t.panel_bg).border(1.0, t.border_strong).shadow(22.0, 48.0, t.shadow).hit().on_press(|_: &mut AppState| {})
        .child(modal_header("Warp Transform (4×4 Bicubic Cage)", "Drag any of the 16 Bézier cage vertices or apply envelope presets", t, |st| st.modal = None))
        .child(row().w_full().gap(14.0).child(stage).child(col().w(210.0).gap(8.0).child(text("Warp Presets").font(TY_MICRO).color(t.text_muted)).child(pr)))
        .child(row().w_full().justify_end().gap(8.0).child(btn_ghost("wc-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None)).child(btn_primary("wc-ok", "Apply Warp", t).on_press(|st: &mut AppState| st.apply_wc_modal())))
}

// 3. Blur & Lens Gallery
pub fn blur_gallery_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let mut mr = row().flex_wrap().gap(4.0);
    for m in [BlurGalleryMode::Field, BlurGalleryMode::Iris, BlurGalleryMode::Spin, BlurGalleryMode::Path, BlurGalleryMode::LensCorrect] {
        mr = mr.child(chip(&format!("bg-m-{m:?}"), m.label(), s.bg_mode == m, t).on_press(move |st: &mut AppState| {
            st.bg_mode = m;
            st.refresh_bg_preview();
        }));
    }
    col()
        .w(710.0).padding(18.0).gap(12.0).radius(12.0).fill(t.panel_bg).border(1.0, t.border_strong).shadow(22.0, 48.0, t.shadow).hit().on_press(|_: &mut AppState| {})
        .child(modal_header("Blur & Lens Gallery", "Field Blur, Iris Bokeh, Spin, Path Blur & Radial Lens Distortion Fix", t, |st| st.modal = None))
        .child(
            row().w_full().gap(14.0)
                .child(el().w(420.0).h(262.0).radius(6.0).clip_rounded(6.0).fill(t.histogram_bg).border(1.0, t.border_strong).child(el().w_full().h_full().pixels_fit(&s.bg_preview_pixels, SurfaceFit::Fill)))
                .child(
                    col().w(240.0).gap(8.0)
                        .child(text("Gallery Mode").font(TY_MICRO).color(t.text_muted))
                        .child(mr)
                        .child(mini_step("bg-amt", "Strength / k1", format!("{}", s.bg_amount), t, |st| { st.bg_amount = (st.bg_amount - 3).max(-35); st.refresh_bg_preview(); }, |st| { st.bg_amount = (st.bg_amount + 3).min(35); st.refresh_bg_preview(); }))
                        .child(mini_step("bg-rad", "Focus Radius", format!("{}%", s.bg_focus_pct), t, |st| { st.bg_focus_pct = st.bg_focus_pct.saturating_sub(10).max(15); st.refresh_bg_preview(); }, |st| { st.bg_focus_pct = (st.bg_focus_pct + 10).min(95); st.refresh_bg_preview(); })),
                ),
        )
        .child(row().w_full().justify_end().gap(8.0).child(btn_ghost("bg-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None)).child(btn_primary("bg-ok", "Apply Effect", t).on_press(|st: &mut AppState| st.apply_bg_modal())))
}

// 4. Extended Layer Style & Blend-If Modal
pub fn blend_if_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let lid = s.session().doc.layers.get(s.session().active_layer_idx()).map(|l| l.id).unwrap_or(0);
    let es = s.session().ext_styles.get(&lid).copied().unwrap_or_default();
    let toggle_btn = |key: &str, lbl: &str, on: bool, f: fn(&mut rattlecraft_engine::studio_pro3::ExtendedLayerStyle)| {
        chip(key, lbl, on, t).on_press(move |st: &mut AppState| {
            let id = st.session().doc.layers.get(st.session().active_layer_idx()).map(|l| l.id).unwrap_or(0);
            let e = st.session_mut().ext_styles.entry(id).or_default();
            f(e);
            st.recomposite();
        })
    };
    col()
        .w(500.0).padding(18.0).gap(10.0).radius(12.0).fill(t.panel_bg).border(1.0, t.border_strong).shadow(22.0, 48.0, t.shadow).hit().on_press(|_: &mut AppState| {})
        .child(modal_header("Blending Options & Blend-If", "Extended FX (Inner Shadow/Glow, Satin, Grad, Pattern, Bevel) + Luminance Keys", t, |st| st.modal = None))
        .child(
            row().flex_wrap().gap(5.0)
                .child(toggle_btn("ext-is", "Inner Shadow", es.inner_shadow_on, |e| e.inner_shadow_on = !e.inner_shadow_on))
                .child(toggle_btn("ext-ig", "Inner Glow", es.inner_glow_on, |e| e.inner_glow_on = !e.inner_glow_on))
                .child(toggle_btn("ext-sat", "Satin", es.satin_on, |e| e.satin_on = !e.satin_on))
                .child(toggle_btn("ext-go", "Gradient Overlay", es.gradient_overlay_on, |e| e.gradient_overlay_on = !e.gradient_overlay_on))
                .child(toggle_btn("ext-po", "Pattern Overlay", es.pattern_overlay_on, |e| e.pattern_overlay_on = !e.pattern_overlay_on))
                .child(toggle_btn("ext-bv", "Bevel & Emboss", es.bevel_on, |e| e.bevel_on = !e.bevel_on)),
        )
        .child(text("Blend-If Luminance Ranges (0..255)").font(TY_MICRO).color(t.accent))
        .child(mini_step("bi-tl", "This Layer Black", format!("{}", es.blend_if_this_lo), t, move |st| { let e = st.session_mut().ext_styles.entry(lid).or_default(); e.blend_if_this_lo = e.blend_if_this_lo.saturating_sub(16); st.recomposite(); }, move |st| { let e = st.session_mut().ext_styles.entry(lid).or_default(); e.blend_if_this_lo = e.blend_if_this_lo.saturating_add(16); st.recomposite(); }))
        .child(mini_step("bi-th", "This Layer White", format!("{}", es.blend_if_this_hi), t, move |st| { let e = st.session_mut().ext_styles.entry(lid).or_default(); e.blend_if_this_hi = e.blend_if_this_hi.saturating_sub(16); st.recomposite(); }, move |st| { let e = st.session_mut().ext_styles.entry(lid).or_default(); e.blend_if_this_hi = e.blend_if_this_hi.saturating_add(16); st.recomposite(); }))
        .child(mini_step("bi-ul", "Underlying Black", format!("{}", es.blend_if_under_lo), t, move |st| { let e = st.session_mut().ext_styles.entry(lid).or_default(); e.blend_if_under_lo = e.blend_if_under_lo.saturating_sub(16); st.recomposite(); }, move |st| { let e = st.session_mut().ext_styles.entry(lid).or_default(); e.blend_if_under_lo = e.blend_if_under_lo.saturating_add(16); st.recomposite(); }))
        .child(mini_step("bi-uh", "Underlying White", format!("{}", es.blend_if_under_hi), t, move |st| { let e = st.session_mut().ext_styles.entry(lid).or_default(); e.blend_if_under_hi = e.blend_if_under_hi.saturating_sub(16); st.recomposite(); }, move |st| { let e = st.session_mut().ext_styles.entry(lid).or_default(); e.blend_if_under_hi = e.blend_if_under_hi.saturating_add(16); st.recomposite(); }))
        .child(
            row().w_full().justify_between()
                .child(row().gap(5.0).child(chip("bi-copy", "Copy Style", false, t).on_press(|st: &mut AppState| st.dispatch("layer.layerStyle.copy", json!({})))).child(chip("bi-paste", "Paste Style", false, t).on_press(|st: &mut AppState| st.dispatch("layer.layerStyle.paste", json!({})))))
                .child(btn_primary("bi-ok", "Done", t).on_press(|st: &mut AppState| st.modal = None)),
        )
}

// 5. Color Lab (3D .cube LUTs, Soft-Proof & Gamut Warning, Replace Color, HDR/Focus/Pano)
pub fn color_lab_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let luts = ["Teal & Orange", "Kodak 2383", "Fuji Classic", "Bleach Bypass"];
    let mut lut_row = row().flex_wrap().gap(4.0);
    for name in luts {
        let nm = name.to_string();
        let active = s.session().lut_preset == name;
        lut_row = lut_row.child(chip(&format!("cl-lut-{name}"), name, active, t).on_press(move |st: &mut AppState| {
            st.session_mut().lut_preset = nm.clone();
            st.refresh_cl_preview();
        }));
    }
    let mut prof_row = row().flex_wrap().gap(4.0);
    for prof in [ColorProfile::Srgb, ColorProfile::DisplayP3, ColorProfile::AdobeRgb, ColorProfile::ProPhotoRgb] {
        prof_row = prof_row.child(chip(&format!("cl-pf-{prof:?}"), prof.label(), s.session().proof_profile == prof, t).on_press(move |st: &mut AppState| {
            st.session_mut().proof_profile = prof;
            st.recomposite();
            st.refresh_cl_preview();
        }));
    }
    col()
        .w(730.0).padding(18.0).gap(12.0).radius(12.0).fill(t.panel_bg).border(1.0, t.border_strong).shadow(22.0, 48.0, t.shadow).hit().on_press(|_: &mut AppState| {})
        .child(modal_header("3D LUT / Soft-Proof / Color Lab", ".cube 3D LUT trilinear grading, ICC gamut warning, Replace Color & multi-photo tools", t, |st| st.modal = None))
        .child(
            row().w_full().gap(14.0)
                .child(el().w(400.0).h(250.0).radius(6.0).clip_rounded(6.0).fill(t.histogram_bg).border(1.0, t.border_strong).child(el().w_full().h_full().pixels_fit(&s.cl_preview_pixels, SurfaceFit::Fill)))
                .child(
                    col().w(278.0).gap(7.0)
                        .child(text("3D LUT (.cube) Presets").font(TY_MICRO).color(t.accent))
                        .child(lut_row)
                        .child(row().gap(4.0).child(chip("cl-apply-lut", "Bake LUT", true, t).on_press(|st: &mut AppState| st.apply_cl_lut())).child(chip("cl-exp-cube", "Export .cube", false, t).on_press(|st: &mut AppState| st.export_active_cube())))
                        .child(text("Soft-Proof Profile").font(TY_MICRO).color(t.accent))
                        .child(prof_row)
                        .child(chip("cl-gamut", if s.session().gamut_warning { "Gamut Warning: ON" } else { "Gamut Warning: OFF" }, s.session().gamut_warning, t).on_press(|st: &mut AppState| {
                            let gw = !st.session().gamut_warning;
                            st.session_mut().gamut_warning = gw;
                            st.recomposite();
                            st.refresh_cl_preview();
                        }))
                        .child(text("Replace Color (Hue Shift)").font(TY_MICRO).color(t.accent))
                        .child(mini_step("cl-hue", "Hue Shift", format!("{:+}°", s.cl_hue_shift), t, |st| { st.cl_hue_shift = (st.cl_hue_shift - 20).max(-180); st.refresh_cl_preview(); }, |st| { st.cl_hue_shift = (st.cl_hue_shift + 20).min(180); st.refresh_cl_preview(); }))
                        .child(row().flex_wrap().gap(4.0)
                            .child(chip("cl-hdr", "HDR Merge", false, t).on_press(|st: &mut AppState| { st.dispatch("image.hdrMerge", json!({})); st.modal = None; }))
                            .child(chip("cl-fcs", "Focus Stack", false, t).on_press(|st: &mut AppState| { st.dispatch("image.focusStack", json!({})); st.modal = None; }))
                            .child(chip("cl-pano", "Panorama", false, t).on_press(|st: &mut AppState| { st.dispatch("image.panoramaStitch", json!({})); st.modal = None; }))),
                ),
        )
        .child(row().w_full().justify_end().gap(8.0).child(btn_primary("cl-ok", "Done", t).on_press(|st: &mut AppState| st.modal = None)))
}

// 6. Save for Web / Slices & Multi-Format Export Modal
pub fn web_slices_modal_card(s: &AppState, t: &StudioTheme, kit: &Kit) -> El {
    let mut sl_list = col().w_full().gap(4.0);
    for (i, sl) in s.session().web_slices.iter().enumerate() {
        sl_list = sl_list.child(
            row().key(format!("sl-{i}")).w_full().h(26.0).px(8.0).radius(4.0).fill(t.card_bg).border(1.0, t.border).items_center().justify_between()
                .child(text(sl.name.clone()).font(TY_MICRO).color(t.text))
                .child(text(format!("{}×{} @ ({}, {})", sl.w, sl.h, sl.x, sl.y)).font(TY_MONO).color(t.text_muted)),
        );
    }
    col()
        .w(480.0).padding(18.0).gap(10.0).radius(12.0).fill(t.panel_bg).border(1.0, t.border_strong).shadow(22.0, 48.0, t.shadow).hit().on_press(|_: &mut AppState| {})
        .child(modal_header("Save for Web / Slices & Open Formats", "Export PNG slices, OpenRaster (.ora ZIP), Vector SVG, or Autosave snapshot", t, |st| st.modal = None))
        .child(sl_list)
        .child(TextInput::new(&s.slices_dir_edit).placeholder("/tmp/rattlecraft_slices").on_edit(|st: &mut AppState| &mut st.slices_dir_edit).build(kit).key("slices-dir-input"))
        .child(
            row().flex_wrap().gap(5.0)
                .child(chip("ws-ora", "Export .ora", false, t).on_press(|st: &mut AppState| { st.dispatch("file.export.exportOra", json!({})); }))
                .child(chip("ws-svg", "Export .svg", false, t).on_press(|st: &mut AppState| { st.dispatch("file.export.exportSvg", json!({})); }))
                .child(chip("ws-auto", "Write Autosave", false, t).on_press(|st: &mut AppState| { st.dispatch("file.autosave", json!({})); })),
        )
        .child(
            row().w_full().justify_end().gap(8.0)
                .child(btn_ghost("ws-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("ws-ok", "Export All Slices", t).on_press(|st: &mut AppState| {
                    let dir = st.slices_dir_edit.text.clone();
                    st.dispatch("file.export.webSlices", json!({"dir": dir}));
                    st.modal = None;
                })),
        )
}
