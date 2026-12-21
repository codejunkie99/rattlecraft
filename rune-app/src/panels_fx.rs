//! Flagship interactive Photoshop / PhotoCraft studio modals & floating panels:
//! - Layer Style (fx)… (Drop Shadow, Outer Glow, Stroke, Color Overlay live preview)
//! - Filter → Liquify… (Forward Warp, Bloat, Pucker, Twirl CW, Reconstruct interactive brush canvas)
//! - Select → Color Range… (live fuzziness mask preview + target color picker swatches)
//! - Photoshop Color Picker (2D Saturation-Value square + Hue strip + Hex/RGB/HSL/CMYK/Lab readout)
//! - Keyboard Shortcuts reference card (⌘/)
//! - Floating Navigator minimap card (live thumbnail + viewport rectangle + zoom controls)

use rattlecraft_engine::color::{Rgba8, rgb_to_hsl};
use rattlecraft_engine::color_modes::{rgb_to_cmyk, rgb_to_lab};
use rattlecraft_engine::studio_fx::{LiquifyMode, hsv_to_rgba};
use rune::{Color, Drag, El, LineCap, Phase, Shape, SurfaceFit, col, el, icon, row, text};

use crate::state::AppState;
use crate::theme::{
    IC_CLOSE, StudioTheme, TY_MICRO, TY_MONO, TY_TINY, TY_TITLE, TY_UI, TY_UI_SEMI, rgba,
};

fn chip(key: &str, lbl: &str, active: bool, t: &StudioTheme) -> El {
    row()
        .key(key)
        .h(22.0)
        .px(8.0)
        .center()
        .radius(4.0)
        .fill(if active { t.active_tint } else { t.card_bg })
        .border(1.0, if active { t.accent } else { t.border })
        .hover(t.hover)
        .hit()
        .child(text(lbl).font(TY_TINY).color(if active { t.accent } else { t.text }))
}

fn btn_primary(key: &str, lbl: &str, t: &StudioTheme) -> El {
    row()
        .key(key)
        .h(28.0)
        .px(14.0)
        .center()
        .radius(5.0)
        .fill(t.accent)
        .hover(t.accent_hover)
        .hit()
        .child(text(lbl).font(TY_UI_SEMI).color(Color::WHITE))
}

fn btn_ghost(key: &str, lbl: &str, t: &StudioTheme) -> El {
    row()
        .key(key)
        .h(28.0)
        .px(12.0)
        .center()
        .radius(5.0)
        .fill(t.card_bg)
        .border(1.0, t.border_strong)
        .hover(t.hover)
        .hit()
        .child(text(lbl).font(TY_UI).color(t.text))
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
        .key(key)
        .w_full()
        .h(24.0)
        .items_center()
        .justify_between()
        .child(text(label).font(TY_TINY).color(t.text_muted))
        .child(
            row()
                .gap(4.0)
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
                .child(text(title).font(TY_TITLE).color(t.text))
                .child(text(subtitle).font(TY_TINY).color(t.text_muted)),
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

fn rgb_c(c: Rgba8) -> Color {
    rgba(c.r, c.g, c.b, c.a as f32 / 255.0)
}

fn swatch_strip(prefix: &str, t: &StudioTheme, on_pick: impl Fn(&mut AppState, Rgba8) + Clone + 'static) -> El {
    let presets: &[Rgba8] = &[
        Rgba8::new(0, 0, 0, 255),
        Rgba8::new(255, 255, 255, 255),
        Rgba8::new(56, 189, 248, 255),
        Rgba8::new(251, 146, 60, 255),
        Rgba8::new(239, 68, 68, 255),
        Rgba8::new(168, 85, 247, 255),
    ];
    let mut r = row().gap(4.0).items_center();
    for (i, &c) in presets.iter().enumerate() {
        let cb = on_pick.clone();
        r = r.child(
            el().key(format!("{prefix}-sw-{i}"))
                .size(18.0, 18.0)
                .radius(3.0)
                .fill(rgb_c(c))
                .border(1.0, t.border_strong)
                .hit()
                .on_press(move |st: &mut AppState| cb(st, c)),
        );
    }
    r
}

// ---------------------------------------------------------------------------
// 1. Layer Style (fx)… Modal (Live Preview on Canvas)
// ---------------------------------------------------------------------------

pub fn layer_style_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let idx = s.session().active_layer_idx();
    let fx = s.session().doc.layers[idx].effects;
    let lname = s.session().layer_name(idx);

    col()
        .w(490.0)
        .padding(18.0)
        .gap(10.0)
        .radius(10.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header(
            "Layer Style (fx)",
            &format!("Live non-destructive effects · {lname}"),
            t,
            |st: &mut AppState| st.cancel_layer_style(),
        ))
        // Drop Shadow
        .child(
            col()
                .w_full()
                .padding(8.0)
                .gap(4.0)
                .radius(6.0)
                .fill(t.card_bg)
                .border(1.0, if fx.drop_shadow_on { t.accent } else { t.border })
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .items_center()
                        .child(chip("fx-ds-on", if fx.drop_shadow_on { "Drop Shadow ✓" } else { "Drop Shadow" }, fx.drop_shadow_on, t).on_press(|st: &mut AppState| {
                            let i = st.session().active_layer_idx();
                            st.session_mut().doc.layers[i].effects.drop_shadow_on = !st.session().doc.layers[i].effects.drop_shadow_on;
                            st.recomposite();
                        }))
                        .child(swatch_strip("fx-ds", t, |st, c| {
                            let i = st.session().active_layer_idx();
                            st.session_mut().doc.layers[i].effects.drop_shadow_color = c;
                            st.session_mut().doc.layers[i].effects.drop_shadow_on = true;
                            st.recomposite();
                        })),
                )
                .child(mini_step("fx-ds-op", "Opacity", format!("{}%", (fx.drop_shadow_opacity as u32 * 100) / 255), t,
                    |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = st.session().doc.layers[i].effects.drop_shadow_opacity.saturating_sub(20); st.session_mut().doc.layers[i].effects.drop_shadow_opacity = v; st.recomposite(); },
                    |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = st.session().doc.layers[i].effects.drop_shadow_opacity.saturating_add(20); st.session_mut().doc.layers[i].effects.drop_shadow_opacity = v; st.recomposite(); }))
                .child(mini_step("fx-ds-dx", "Offset X", format!("{} px", fx.drop_shadow_dx), t,
                    |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = (st.session().doc.layers[i].effects.drop_shadow_dx - 2).clamp(-32, 32); st.session_mut().doc.layers[i].effects.drop_shadow_dx = v; st.recomposite(); },
                    |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = (st.session().doc.layers[i].effects.drop_shadow_dx + 2).clamp(-32, 32); st.session_mut().doc.layers[i].effects.drop_shadow_dx = v; st.recomposite(); }))
                .child(mini_step("fx-ds-dy", "Offset Y", format!("{} px", fx.drop_shadow_dy), t,
                    |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = (st.session().doc.layers[i].effects.drop_shadow_dy - 2).clamp(-32, 32); st.session_mut().doc.layers[i].effects.drop_shadow_dy = v; st.recomposite(); },
                    |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = (st.session().doc.layers[i].effects.drop_shadow_dy + 2).clamp(-32, 32); st.session_mut().doc.layers[i].effects.drop_shadow_dy = v; st.recomposite(); }))
                .child(mini_step("fx-ds-bl", "Blur", format!("{} px", fx.drop_shadow_blur), t,
                    |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = st.session().doc.layers[i].effects.drop_shadow_blur.saturating_sub(2); st.session_mut().doc.layers[i].effects.drop_shadow_blur = v; st.recomposite(); },
                    |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = st.session().doc.layers[i].effects.drop_shadow_blur.saturating_add(2).min(28); st.session_mut().doc.layers[i].effects.drop_shadow_blur = v; st.recomposite(); })),
        )
        // Outer Glow
        .child(
            col()
                .w_full()
                .padding(8.0)
                .gap(4.0)
                .radius(6.0)
                .fill(t.card_bg)
                .border(1.0, if fx.outer_glow_on { t.accent } else { t.border })
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .items_center()
                        .child(chip("fx-og-on", if fx.outer_glow_on { "Outer Glow ✓" } else { "Outer Glow" }, fx.outer_glow_on, t).on_press(|st: &mut AppState| {
                            let i = st.session().active_layer_idx();
                            st.session_mut().doc.layers[i].effects.outer_glow_on = !st.session().doc.layers[i].effects.outer_glow_on;
                            st.recomposite();
                        }))
                        .child(swatch_strip("fx-og", t, |st, c| {
                            let i = st.session().active_layer_idx();
                            st.session_mut().doc.layers[i].effects.outer_glow_color = c;
                            st.session_mut().doc.layers[i].effects.outer_glow_on = true;
                            st.recomposite();
                        })),
                )
                .child(mini_step("fx-og-r", "Radius", format!("{} px", fx.outer_glow_radius), t,
                    |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = st.session().doc.layers[i].effects.outer_glow_radius.saturating_sub(2).max(1); st.session_mut().doc.layers[i].effects.outer_glow_radius = v; st.recomposite(); },
                    |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = st.session().doc.layers[i].effects.outer_glow_radius.saturating_add(2).min(30); st.session_mut().doc.layers[i].effects.outer_glow_radius = v; st.recomposite(); }))
                .child(mini_step("fx-og-op", "Opacity", format!("{}%", (fx.outer_glow_opacity as u32 * 100) / 255), t,
                    |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = st.session().doc.layers[i].effects.outer_glow_opacity.saturating_sub(20); st.session_mut().doc.layers[i].effects.outer_glow_opacity = v; st.recomposite(); },
                    |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = st.session().doc.layers[i].effects.outer_glow_opacity.saturating_add(20); st.session_mut().doc.layers[i].effects.outer_glow_opacity = v; st.recomposite(); })),
        )
        // Stroke + Color Overlay compact row
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(
                    col()
                        .w(222.0)
                        .padding(8.0)
                        .gap(4.0)
                        .radius(6.0)
                        .fill(t.card_bg)
                        .border(1.0, if fx.stroke_on { t.accent } else { t.border })
                        .child(chip("fx-st-on", if fx.stroke_on { "Stroke ✓" } else { "Stroke" }, fx.stroke_on, t).on_press(|st: &mut AppState| {
                            let i = st.session().active_layer_idx();
                            st.session_mut().doc.layers[i].effects.stroke_on = !st.session().doc.layers[i].effects.stroke_on;
                            st.recomposite();
                        }))
                        .child(swatch_strip("fx-st", t, |st, c| {
                            let i = st.session().active_layer_idx();
                            st.session_mut().doc.layers[i].effects.stroke_color = c;
                            st.session_mut().doc.layers[i].effects.stroke_on = true;
                            st.recomposite();
                        }))
                        .child(mini_step("fx-st-w", "Width", format!("{} px", fx.stroke_width), t,
                            |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = st.session().doc.layers[i].effects.stroke_width.saturating_sub(1).max(1); st.session_mut().doc.layers[i].effects.stroke_width = v; st.recomposite(); },
                            |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = st.session().doc.layers[i].effects.stroke_width.saturating_add(1).min(20); st.session_mut().doc.layers[i].effects.stroke_width = v; st.recomposite(); })),
                )
                .child(
                    col()
                        .w(222.0)
                        .padding(8.0)
                        .gap(4.0)
                        .radius(6.0)
                        .fill(t.card_bg)
                        .border(1.0, if fx.color_overlay_on { t.accent } else { t.border })
                        .child(chip("fx-co-on", if fx.color_overlay_on { "Color Overlay ✓" } else { "Color Overlay" }, fx.color_overlay_on, t).on_press(|st: &mut AppState| {
                            let i = st.session().active_layer_idx();
                            st.session_mut().doc.layers[i].effects.color_overlay_on = !st.session().doc.layers[i].effects.color_overlay_on;
                            st.recomposite();
                        }))
                        .child(swatch_strip("fx-co", t, |st, c| {
                            let i = st.session().active_layer_idx();
                            st.session_mut().doc.layers[i].effects.color_overlay_color = c;
                            st.session_mut().doc.layers[i].effects.color_overlay_on = true;
                            st.recomposite();
                        }))
                        .child(mini_step("fx-co-op", "Opacity", format!("{}%", (fx.color_overlay_opacity as u32 * 100) / 255), t,
                            |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = st.session().doc.layers[i].effects.color_overlay_opacity.saturating_sub(20); st.session_mut().doc.layers[i].effects.color_overlay_opacity = v; st.recomposite(); },
                            |st: &mut AppState| { let i = st.session().active_layer_idx(); let v = st.session().doc.layers[i].effects.color_overlay_opacity.saturating_add(20); st.session_mut().doc.layers[i].effects.color_overlay_opacity = v; st.recomposite(); })),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .child(btn_ghost("fx-clear", "Clear All FX", t).on_press(|st: &mut AppState| {
                    let i = st.session().active_layer_idx();
                    st.session_mut().doc.layers[i].effects = rattlecraft_engine::doc::LayerEffects::none();
                    st.recomposite();
                }))
                .child(
                    row()
                        .gap(8.0)
                        .child(btn_ghost("fx-cancel", "Cancel", t).on_press(|st: &mut AppState| st.cancel_layer_style()))
                        .child(btn_primary("fx-ok", "OK", t).on_press(|st: &mut AppState| st.commit_layer_style())),
                ),
        )
}

// ---------------------------------------------------------------------------
// 2. Filter → Liquify… Interactive Live Warp Brush Modal
// ---------------------------------------------------------------------------

pub fn liquify_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let modes = [
        LiquifyMode::ForwardWarp,
        LiquifyMode::Bloat,
        LiquifyMode::Pucker,
        LiquifyMode::TwirlCw,
        LiquifyMode::Reconstruct,
    ];
    let mut mode_row = row().gap(5.0).wrap();
    for m in modes {
        let active = s.liquify_mode == m;
        mode_row = mode_row.child(
            chip(&format!("liq-m-{}", m.label()), m.label(), active, t)
                .on_press(move |st: &mut AppState| st.liquify_mode = m),
        );
    }
    let stage_w = 540.0f32;
    let stage_h = 338.0f32;

    col()
        .w(584.0)
        .padding(18.0)
        .gap(10.0)
        .radius(10.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header(
            "Liquify Studio",
            "Drag directly across the image to sculpt, bloat, pucker, twirl, or reconstruct",
            t,
            |st: &mut AppState| st.cancel_liquify(),
        ))
        .child(mode_row)
        .child(
            el().key("liquify-canvas")
                .size(stage_w, stage_h)
                .radius(6.0)
                .fill(rgba(20, 20, 22, 1.0))
                .border(1.0, t.border_strong)
                .clip_rounded(4.0)
                .hit()
                .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
                    let lx = (d.x / stage_w).clamp(0.0, 1.0);
                    let ly = (d.y / stage_h).clamp(0.0, 1.0);
                    match d.phase {
                        Phase::Down => {
                            st.liquify_drag_last = Some((lx, ly));
                            st.liquify_stroke_at(lx, ly, lx, ly);
                        }
                        Phase::Move => {
                            if let Some((ax, ay)) = st.liquify_drag_last {
                                st.liquify_stroke_at(ax, ay, lx, ly);
                            }
                            st.liquify_drag_last = Some((lx, ly));
                        }
                        Phase::Up => {
                            st.liquify_drag_last = None;
                        }
                    }
                })
                .child(el().w_full().h_full().pixels_fit(&s.liquify_pixels, SurfaceFit::Fill)),
        )
        .child(
            row()
                .w_full()
                .gap(16.0)
                .child(el().w(240.0).child(mini_step("liq-sz", "Brush Size", format!("{} px", s.liquify_radius), t,
                    |st: &mut AppState| st.liquify_radius = st.liquify_radius.saturating_sub(8).max(12),
                    |st: &mut AppState| st.liquify_radius = (st.liquify_radius + 8).min(120))))
                .child(el().w(240.0).child(mini_step("liq-st", "Strength", format!("{}%", s.liquify_strength), t,
                    |st: &mut AppState| st.liquify_strength = st.liquify_strength.saturating_sub(10).max(10),
                    |st: &mut AppState| st.liquify_strength = (st.liquify_strength + 10).min(100)))),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .child(btn_ghost("liq-reset", "Reset Mesh", t).on_press(|st: &mut AppState| st.reset_liquify()))
                .child(
                    row()
                        .gap(8.0)
                        .child(btn_ghost("liq-cancel", "Cancel", t).on_press(|st: &mut AppState| st.cancel_liquify()))
                        .child(btn_primary("liq-ok", "Apply Liquify", t).on_press(|st: &mut AppState| st.commit_liquify())),
                ),
        )
}

// ---------------------------------------------------------------------------
// 3. Select → Color Range… Modal (Live Soft Mask Preview)
// ---------------------------------------------------------------------------

pub fn color_range_modal_card(s: &AppState, t: &StudioTheme) -> El {
    col()
        .w(460.0)
        .padding(18.0)
        .gap(10.0)
        .radius(10.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header(
            "Color Range",
            "White = selected · Black = unselected · Smooth distance falloff",
            t,
            |st: &mut AppState| st.modal = None,
        ))
        .child(
            el().key("cr-preview")
                .size(424.0, 220.0)
                .radius(6.0)
                .border(1.0, t.border_strong)
                .clip_rounded(4.0)
                .child(el().w_full().h_full().pixels_fit(&s.cr_preview_pixels, SurfaceFit::Fill)),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(
                    row()
                        .gap(6.0)
                        .items_center()
                        .child(el().size(20.0, 20.0).radius(4.0).fill(rgb_c(s.cr_target)).border(1.0, t.border_strong))
                        .child(text(format!("#{:02X}{:02X}{:02X}", s.cr_target.r, s.cr_target.g, s.cr_target.b)).font(TY_MONO).color(t.text)),
                )
                .child(swatch_strip("cr", t, |st, c| {
                    st.cr_target = c;
                    st.refresh_color_range_preview();
                })),
        )
        .child(mini_step("cr-fuzz", "Fuzziness", format!("{}", s.cr_fuzziness), t,
            |st: &mut AppState| { st.cr_fuzziness = st.cr_fuzziness.saturating_sub(10).max(5); st.refresh_color_range_preview(); },
            |st: &mut AppState| { st.cr_fuzziness = (st.cr_fuzziness + 10).min(200); st.refresh_color_range_preview(); }))
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(chip("cr-inv", if s.cr_invert { "Invert ✓" } else { "Invert" }, s.cr_invert, t).on_press(|st: &mut AppState| {
                    st.cr_invert = !st.cr_invert;
                    st.refresh_color_range_preview();
                }))
                .child(chip("cr-fg", "Sample FG", false, t).on_press(|st: &mut AppState| {
                    st.cr_target = st.session().foreground;
                    st.refresh_color_range_preview();
                })),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("cr-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("cr-ok", "Select Range", t).on_press(|st: &mut AppState| st.apply_color_range())),
        )
}

// ---------------------------------------------------------------------------
// 4. Photoshop Color Picker Modal (2D HSV Square + Hue Bar + Live Readouts)
// ---------------------------------------------------------------------------

pub fn color_picker_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let picked = hsv_to_rgba(s.cp_hue, s.cp_sat, s.cp_val);
    let orig = if s.cp_for_bg { s.session().background } else { s.session().foreground };
    let hsl = rgb_to_hsl(picked.r, picked.g, picked.b);
    let cmyk = rgb_to_cmyk(picked);
    let lab = rgb_to_lab(picked);
    let sv_sz = 240.0f32;
    let hue_h = 240.0f32;
    let cx = s.cp_sat * sv_sz;
    let cy = (1.0 - s.cp_val) * sv_sz;
    let hy = (s.cp_hue / 359.0).clamp(0.0, 1.0) * hue_h;

    col()
        .w(510.0)
        .padding(18.0)
        .gap(12.0)
        .radius(10.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header(
            if s.cp_for_bg { "Color Picker (Background)" } else { "Color Picker (Foreground)" },
            "Interactive 2D Saturation-Value square · Hue strip · RGB/HSL/CMYK/Lab readout",
            t,
            |st: &mut AppState| st.modal = None,
        ))
        .child(
            row()
                .w_full()
                .gap(12.0)
                .child(
                    el().key("cp-sv")
                        .size(sv_sz, sv_sz)
                        .radius(4.0)
                        .border(1.0, t.border_strong)
                        .clip_rounded(4.0)
                        .hit()
                        .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
                            st.cp_sat = (d.x / sv_sz).clamp(0.0, 1.0);
                            st.cp_val = (1.0_f32 - d.y / sv_sz).clamp(0.0_f32, 1.0_f32);
                        })
                        .child(el().w_full().h_full().pixels_fit(&s.cp_sv_pixels, SurfaceFit::Fill))
                        .child(el().absolute(0.0, 0.0).w_full().h_full().inert().shape(
                            Shape::new()
                                .line([cx - 6.0, cy - 6.0], [cx + 6.0, cy - 6.0], 1.5, LineCap::Butt, Color::WHITE)
                                .line([cx + 6.0, cy - 6.0], [cx + 6.0, cy + 6.0], 1.5, LineCap::Butt, Color::WHITE)
                                .line([cx + 6.0, cy + 6.0], [cx - 6.0, cy + 6.0], 1.5, LineCap::Butt, Color::WHITE)
                                .line([cx - 6.0, cy + 6.0], [cx - 6.0, cy - 6.0], 1.5, LineCap::Butt, Color::WHITE),
                        )),
                )
                .child(
                    el().key("cp-hue")
                        .size(26.0, hue_h)
                        .radius(4.0)
                        .border(1.0, t.border_strong)
                        .clip_rounded(4.0)
                        .hit()
                        .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
                            st.cp_hue = ((d.y / hue_h).clamp(0.0, 1.0)) * 359.0;
                            st.refresh_color_picker_sv();
                        })
                        .child(el().w_full().h_full().pixels_fit(&s.cp_hue_pixels, SurfaceFit::Fill))
                        .child(el().absolute(0.0, 0.0).w_full().h_full().inert().shape(
                            Shape::new().line([0.0, hy], [26.0, hy], 2.5, LineCap::Butt, Color::WHITE),
                        )),
                )
                .child(
                    col()
                        .w(180.0)
                        .gap(6.0)
                        .child(
                            col()
                                .w_full()
                                .h(54.0)
                                .radius(5.0)
                                .border(1.0, t.border_strong)
                                .clip_rounded(4.0)
                                .child(el().w_full().h(27.0).fill(rgb_c(picked)))
                                .child(el().w_full().h(27.0).fill(rgb_c(orig))),
                        )
                        .child(text(format!("Hex  #{:02X}{:02X}{:02X}", picked.r, picked.g, picked.b)).font(TY_MONO).color(t.text))
                        .child(text(format!("RGB  {}, {}, {}", picked.r, picked.g, picked.b)).font(TY_MONO).color(t.text_muted))
                        .child(text(format!("HSL  {}°, {}%, {}%", hsl.h, hsl.s / 10, hsl.l / 10)).font(TY_MONO).color(t.text_muted))
                        .child(text(format!("CMYK {:.0}/{:.0}/{:.0}/{:.0}%", cmyk[0] * 100.0, cmyk[1] * 100.0, cmyk[2] * 100.0, cmyk[3] * 100.0)).font(TY_MONO).color(t.text_muted))
                        .child(text(format!("Lab  {:.0}, {:.0}, {:.0}", lab[0], lab[1], lab[2])).font(TY_MONO).color(t.text_muted))
                        .child(row().h(4.0))
                        .child(chip("cp-add-sw", "+ Add to Swatches", false, t).on_press(move |st: &mut AppState| {
                            st.session_mut().swatches.push((format!("#{:02X}{:02X}{:02X}", picked.r, picked.g, picked.b), picked));
                            st.toast("Added picked color to Swatches", false);
                        })),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("cp-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("cp-ok", "OK", t).on_press(|st: &mut AppState| st.apply_color_picker())),
        )
}

// ---------------------------------------------------------------------------
// 5. Keyboard Shortcuts Reference Modal (⌘/)
// ---------------------------------------------------------------------------

pub fn shortcuts_modal_card(t: &StudioTheme) -> El {
    let left: &[(&str, &str)] = &[
        ("V", "Move Layer (snaps to Guides)"),
        ("M", "Rect / Ellipse Marquee"),
        ("L", "Lasso / Magnetic Lasso"),
        ("W", "Magic Wand Select"),
        ("C", "Crop Tool"),
        ("I", "Eyedropper / Ruler"),
        ("J", "Healing / Patch / Red Eye"),
        ("B / N", "Brush / Mixer / Pencil"),
        ("Y / S", "Art History / Clone Stamp"),
        ("E / G", "Eraser / Paint Bucket / Gradient"),
        ("R / O", "Blur / Sharpen / Dodge / Burn"),
        ("P / U / T", "Pen / Shape / Inline Type"),
    ];
    let right: &[(&str, &str)] = &[
        ("⌘K", "Command Palette (240 cmds)"),
        ("⌘T", "Free Transform Gizmo"),
        ("⌘⇧A", "Camera Raw Filter Studio"),
        ("⌘⇧X", "Liquify Warp Studio"),
        ("⌥⌘R", "Select & Mask Workspace"),
        ("⇧⌫", "Content-Aware Fill"),
        ("⌘⇧M", "Curves Spline Editor"),
        ("⌘P", "Print / PDF 1.4 Export"),
        ("⌘;", "Toggle Cyan Guides"),
        ("⌘⇧;", "Toggle Snap to Guides/Grid"),
        ("\\", "Before / After Split Compare"),
        ("⌘/", "Keyboard Shortcuts Card"),
    ];
    let build_col = |items: &[(&str, &str)]| {
        let mut c = col().w(248.0).gap(4.0);
        for &(k, desc) in items {
            c = c.child(
                row()
                    .w_full()
                    .h(22.0)
                    .px(6.0)
                    .radius(4.0)
                    .fill(t.card_bg)
                    .items_center()
                    .justify_between()
                    .child(text(desc).font(TY_TINY).color(t.text))
                    .child(text(k).font(TY_MONO).color(t.accent)),
            );
        }
        c
    };

    col()
        .w(548.0)
        .padding(18.0)
        .gap(12.0)
        .radius(10.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header("Keyboard Shortcuts", "Complete RattleCraft studio hotkeys", t, |st: &mut AppState| st.modal = None))
        .child(row().w_full().gap(12.0).child(build_col(left)).child(build_col(right)))
        .child(row().w_full().justify_end().child(btn_primary("sc-ok", "Done", t).on_press(|st: &mut AppState| st.modal = None)))
}

// ---------------------------------------------------------------------------
// 6. Floating Navigator Minimap Card (Top-Right of Canvas Stage)
// ---------------------------------------------------------------------------

pub fn navigator_card(s: &AppState, t: &StudioTheme) -> El {
    let nw = 172.0f32;
    let nh = 108.0f32;
    let box_w = (nw / s.zoom.max(1.0)).clamp(20.0, nw);
    let box_h = (nh / s.zoom.max(1.0)).clamp(14.0, nh);
    let bx = ((nw - box_w) * 0.5 - s.pan[0] * 0.08).clamp(0.0, nw - box_w);
    let by = ((nh - box_h) * 0.5 - s.pan[1] * 0.08).clamp(0.0, nh - box_h);

    col()
        .key("navigator-card")
        .w(188.0)
        .padding(8.0)
        .gap(5.0)
        .radius(7.0)
        .fill(rgba(30, 30, 32, 0.94))
        .border(1.0, t.border_strong)
        .shadow(8.0, 20.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(text("Navigator").font(TY_TINY).color(t.text))
                .child(text(format!("{:.0}%", s.zoom * 100.0)).font(TY_MONO).color(t.accent)),
        )
        .child(
            el().key("nav-thumb")
                .size(nw, nh)
                .radius(3.0)
                .border(1.0, t.border)
                .clip_rounded(4.0)
                .child(el().w_full().h_full().pixels_fit(&s.nav_pixels, SurfaceFit::Fill))
                .child(el().absolute(0.0, 0.0).w_full().h_full().inert().shape(
                    Shape::new()
                        .line([bx, by], [bx + box_w, by], 1.5, LineCap::Butt, rgba(255, 72, 72, 1.0))
                        .line([bx + box_w, by], [bx + box_w, by + box_h], 1.5, LineCap::Butt, rgba(255, 72, 72, 1.0))
                        .line([bx + box_w, by + box_h], [bx, by + box_h], 1.5, LineCap::Butt, rgba(255, 72, 72, 1.0))
                        .line([bx, by + box_h], [bx, by], 1.5, LineCap::Butt, rgba(255, 72, 72, 1.0)),
                )),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .child(chip("nav-zo", "−", false, t).on_press(|st: &mut AppState| st.zoom = (st.zoom * 0.8).max(0.25)))
                .child(chip("nav-fit", "Fit", false, t).on_press(|st: &mut AppState| { st.zoom = 1.0; st.pan = [0.0, 0.0]; }))
                .child(chip("nav-zi", "+", false, t).on_press(|st: &mut AppState| st.zoom = (st.zoom * 1.25).min(6.0))),
        )
        .child(text("Drag canvas with H to pan").font(TY_MICRO).color(t.text_muted))
}
