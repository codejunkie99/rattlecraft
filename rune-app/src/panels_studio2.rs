//! Flagship Studio v2 interactive modals & dialogs (pure safe Rust + `anomalyco/rune`):
//! - Content-Aware Fill (`edit.contentAwareFill`)
//! - Perspective Warp / Vanishing Point 4-corner DLT Homography (`edit.perspectiveWarp`)
//! - Puppet Warp multi-pin RBF mesh deformation (`edit.puppetWarp`)
//! - Camera Raw Filter 12-control optical/tonal studio + mini histogram + 5 Look Presets (`filter.cameraRaw`)
//! - Multi-stop Gradient Map ramp editor (`image.adjustments.gradientMapDialog`)
//! - Selective Color 9-range CMYK ink editor (`image.adjustments.selectiveColorDialog`)

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::studio_pro2::{
    CameraRawParams, ContentAwareMode, GradientMapStop, PerspectiveQuad, PuppetPin, PuppetRigidity,
    SELECTIVE_RANGES, gradient_map_palettes,
};
use rune::{Color, Drag, El, LineCap, Phase, Shape, SurfaceFit, col, el, icon, row, text};

use crate::state::AppState;
use crate::theme::{
    IC_CLOSE, StudioTheme, TY_MICRO, TY_MONO, TY_TINY, TY_TITLE, TY_UI, TY_UI_SEMI, rgba,
};

fn chip(key: &str, lbl: &str, active: bool, t: &StudioTheme) -> El {
    row()
        .key(key.to_string())
        .h(22.0)
        .px(8.0)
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

fn rgb_c(c: Rgba8) -> Color {
    rgba(c.r, c.g, c.b, c.a as f32 / 255.0)
}

// ============================================================================
// 1. Content-Aware Fill Modal
// ============================================================================

pub fn content_aware_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let p = s.caf_params;
    let modes = [
        (ContentAwareMode::DiffusionBlend, "caf-m-diff"),
        (ContentAwareMode::PatchExemplar, "caf-m-ex"),
        (ContentAwareMode::ColorAdapt, "caf-m-col"),
    ];
    let mut mode_row = row().gap(5.0);
    for (m, key) in modes {
        mode_row = mode_row.child(chip(key, m.label(), p.mode == m, t).on_press(move |st: &mut AppState| {
            st.caf_params.mode = m;
            st.refresh_caf_preview();
        }));
    }

    let preview = el()
        .w(420.0)
        .h(262.0)
        .radius(6.0)
        .clip_rounded(6.0)
        .fill(t.histogram_bg)
        .border(1.0, t.border_strong)
        .child(el().w_full().h_full().pixels_fit(&s.caf_preview_pixels, SurfaceFit::Fill));

    let has_sel = s.session().doc.has_selection;
    let scope_note = if has_sel {
        "Filling active selection mask via boundary ring sampling"
    } else {
        "No selection active — auto-previewing central 28% patch"
    };

    col()
        .w(710.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header("Content-Aware Fill", scope_note, t, |st| st.cancel_caf_modal()))
        .child(
            row()
                .w_full()
                .gap(16.0)
                .child(preview)
                .child(
                    col()
                        .w(236.0)
                        .gap(9.0)
                        .child(text("Fill Algorithm").font(TY_MICRO).color(t.text_muted))
                        .child(mode_row)
                        .child(mini_step(
                            "caf-margin",
                            "Sample Margin",
                            format!("{} px", p.sample_margin_px),
                            t,
                            |st| { st.caf_params.sample_margin_px = st.caf_params.sample_margin_px.saturating_sub(4).max(4); st.refresh_caf_preview(); },
                            |st| { st.caf_params.sample_margin_px = (st.caf_params.sample_margin_px + 4).min(80); st.refresh_caf_preview(); },
                        ))
                        .child(mini_step(
                            "caf-adapt",
                            "Color Adapt",
                            format!("{}%", p.color_adapt_pct),
                            t,
                            |st| { st.caf_params.color_adapt_pct = st.caf_params.color_adapt_pct.saturating_sub(10); st.refresh_caf_preview(); },
                            |st| { st.caf_params.color_adapt_pct = (st.caf_params.color_adapt_pct + 10).min(100); st.refresh_caf_preview(); },
                        ))
                        .child(mini_step(
                            "caf-grain",
                            "Grain Match",
                            format!("{}%", p.grain_pct),
                            t,
                            |st| { st.caf_params.grain_pct = st.caf_params.grain_pct.saturating_sub(10); st.refresh_caf_preview(); },
                            |st| { st.caf_params.grain_pct = (st.caf_params.grain_pct + 10).min(100); st.refresh_caf_preview(); },
                        ))
                        .child(
                            row()
                                .gap(6.0)
                                .child(chip("caf-out-cur", "Active Layer", !p.new_layer, t).on_press(|st: &mut AppState| st.caf_params.new_layer = false))
                                .child(chip("caf-out-new", "New Layer", p.new_layer, t).on_press(|st: &mut AppState| st.caf_params.new_layer = true)),
                        ),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("caf-cancel", "Cancel", t).on_press(|st: &mut AppState| st.cancel_caf_modal()))
                .child(btn_primary("caf-ok", "Apply Fill", t).on_press(|st: &mut AppState| st.apply_caf_modal())),
        )
}

// ============================================================================
// 2. Perspective Warp / Vanishing Point Modal
// ============================================================================

pub fn perspective_warp_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let pw = 460.0f32;
    let ph = 288.0f32;
    let c = s.pw_quad.corners;
    let gl = s.pw_quad.grid_lines.clamp(2, 8);

    let mut stage = el()
        .key("pw-stage")
        .size(pw, ph)
        .radius(6.0)
        .clip_rounded(6.0)
        .fill(t.histogram_bg)
        .border(1.0, t.border_strong)
        .hit()
        .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
            let nx = (d.x / pw).clamp(0.01, 0.99);
            let ny = (d.y / ph).clamp(0.01, 0.99);
            match d.phase {
                Phase::Down => {
                    let mut best = 0usize;
                    let mut bd = f32::MAX;
                    for (i, &(cx, cy)) in st.pw_quad.corners.iter().enumerate() {
                        let dist = (cx - nx).hypot(cy - ny);
                        if dist < bd {
                            bd = dist;
                            best = i;
                        }
                    }
                    st.pw_drag_corner = Some(best);
                    st.pw_quad.corners[best] = (nx, ny);
                    st.refresh_pw_preview();
                }
                Phase::Move => {
                    if let Some(idx) = st.pw_drag_corner {
                        st.pw_quad.corners[idx] = (nx, ny);
                        st.refresh_pw_preview();
                    }
                }
                Phase::Up => {
                    st.pw_drag_corner = None;
                }
            }
        })
        .child(el().w_full().h_full().pixels_fit(&s.pw_preview_pixels, SurfaceFit::Fill));

    // Draw perspective foreshortening wireframe using bilinear grid across the quad
    let pt = |u: f32, v: f32| -> (f32, f32) {
        let top_x = c[0].0 + (c[1].0 - c[0].0) * u;
        let top_y = c[0].1 + (c[1].1 - c[0].1) * u;
        let bot_x = c[3].0 + (c[2].0 - c[3].0) * u;
        let bot_y = c[3].1 + (c[2].1 - c[3].1) * u;
        ((top_x + (bot_x - top_x) * v) * pw, (top_y + (bot_y - top_y) * v) * ph)
    };
    let mut segs: Vec<((f32, f32), (f32, f32))> = Vec::new();
    for i in 0..=gl {
        let f = i as f32 / gl as f32;
        segs.push((pt(0.0, f), pt(1.0, f)));
        segs.push((pt(f, 0.0), pt(f, 1.0)));
    }
    let mut mesh = Shape::new();
    for (a, b) in segs {
        mesh = mesh.line([a.0, a.1], [b.0, b.1], 1.3, LineCap::Round, rgba(56, 189, 248, 0.78));
    }
    stage = stage.child(el().size(pw, ph).absolute(0.0, 0.0).shape(mesh).inert());

    let labels = ["TL", "TR", "BR", "BL"];
    for (i, &(cx, cy)) in c.iter().enumerate() {
        let px = cx * pw;
        let py = cy * ph;
        stage = stage.child(
            row()
                .key(format!("pw-c-{i}"))
                .size(18.0, 18.0)
                .radius(9.0)
                .center()
                .fill(t.accent)
                .border(2.0, Color::WHITE)
                .absolute(px - 9.0, py - 9.0)
                .inert()
                .child(text(labels[i]).font(TY_TINY).color(Color::WHITE)),
        );
    }

    let presets: &[(&str, &str, [(f32, f32); 4])] = &[
        ("pw-p-flat", "Reset", [(0.06, 0.06), (0.94, 0.06), (0.94, 0.94), (0.06, 0.94)]),
        ("pw-p-left", "Tilt Left", [(0.06, 0.04), (0.92, 0.16), (0.92, 0.84), (0.06, 0.96)]),
        ("pw-p-right", "Tilt Right", [(0.08, 0.16), (0.94, 0.04), (0.94, 0.96), (0.08, 0.84)]),
        ("pw-p-key", "Keystone", [(0.20, 0.06), (0.80, 0.06), (0.96, 0.94), (0.04, 0.94)]),
        ("pw-p-iso", "Vanish", [(0.28, 0.14), (0.94, 0.06), (0.94, 0.92), (0.08, 0.84)]),
    ];
    let mut pr = row().flex_wrap().gap(4.0);
    for &(k, lbl, corners) in presets {
        pr = pr.child(chip(k, lbl, false, t).on_press(move |st: &mut AppState| {
            st.pw_quad = PerspectiveQuad { corners, grid_lines: st.pw_quad.grid_lines };
            st.refresh_pw_preview();
        }));
    }

    col()
        .w(730.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header("Perspective Warp / Vanishing Point", "Drag corners TL/TR/BR/BL to solve exact 8×8 DLT homography", t, |st| st.cancel_perspective_warp_modal()))
        .child(
            row()
                .w_full()
                .gap(14.0)
                .child(stage)
                .child(
                    col()
                        .w(218.0)
                        .gap(9.0)
                        .child(text("Plane Presets").font(TY_MICRO).color(t.text_muted))
                        .child(pr)
                        .child(mini_step(
                            "pw-grid",
                            "Grid Lines",
                            format!("{gl}×{gl}"),
                            t,
                            |st| st.pw_quad.grid_lines = st.pw_quad.grid_lines.saturating_sub(1).max(2),
                            |st| st.pw_quad.grid_lines = (st.pw_quad.grid_lines + 1).min(8),
                        ))
                        .child(text(format!(
                            "TL ({:.2},{:.2})  TR ({:.2},{:.2})\nBL ({:.2},{:.2})  BR ({:.2},{:.2})",
                            c[0].0, c[0].1, c[1].0, c[1].1, c[3].0, c[3].1, c[2].0, c[2].1
                        )).font(TY_MONO).color(t.text_muted)),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("pw-cancel", "Cancel", t).on_press(|st: &mut AppState| st.cancel_perspective_warp_modal()))
                .child(btn_primary("pw-ok", "Apply Perspective", t).on_press(|st: &mut AppState| st.apply_perspective_warp_modal())),
        )
}

// ============================================================================
// 3. Puppet Warp Modal
// ============================================================================

pub fn puppet_warp_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let pw = 460.0f32;
    let ph = 288.0f32;

    let mut stage = el()
        .key("pup-stage")
        .size(pw, ph)
        .radius(6.0)
        .clip_rounded(6.0)
        .fill(t.histogram_bg)
        .border(1.0, t.border_strong)
        .hit()
        .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
            let nx = (d.x / pw).clamp(0.02, 0.98);
            let ny = (d.y / ph).clamp(0.02, 0.98);
            match d.phase {
                Phase::Down => {
                    if let Some((idx, _)) = st.pup_pins.iter().enumerate().find(|&(_, p)| (p.cur_x - nx).hypot(p.cur_y - ny) <= 0.06) {
                        st.pup_drag_idx = Some(idx);
                        st.pup_pins[idx].locked = false;
                    } else {
                        st.pup_pins.push(PuppetPin { rest_x: nx, rest_y: ny, cur_x: nx, cur_y: ny, locked: false });
                        st.pup_drag_idx = Some(st.pup_pins.len() - 1);
                    }
                }
                Phase::Move => {
                    if let Some(idx) = st.pup_drag_idx {
                        if let Some(pin) = st.pup_pins.get_mut(idx) {
                            pin.cur_x = nx;
                            pin.cur_y = ny;
                        }
                        st.refresh_puppet_preview();
                    }
                }
                Phase::Up => {
                    st.pup_drag_idx = None;
                    st.refresh_puppet_preview();
                }
            }
        })
        .child(el().w_full().h_full().pixels_fit(&s.pup_preview_pixels, SurfaceFit::Fill));

    if s.pup_show_mesh {
        let mut mesh = Shape::new();
        for i in 1..6 {
            let fx = (i as f32 / 6.0) * pw;
            let fy = (i as f32 / 6.0) * ph;
            mesh = mesh
                .line([fx, 0.0], [fx, ph], 0.9, LineCap::Butt, rgba(255, 255, 255, 0.20))
                .line([0.0, fy], [pw, fy], 0.9, LineCap::Butt, rgba(255, 255, 255, 0.20));
        }
        // Vectors from rest position to current dragged position
        let mut vecs = Shape::new();
        for p in &s.pup_pins {
            if (p.cur_x - p.rest_x).hypot(p.cur_y - p.rest_y) > 0.004 {
                vecs = vecs.line(
                    [p.rest_x * pw, p.rest_y * ph],
                    [p.cur_x * pw, p.cur_y * ph],
                    1.8,
                    LineCap::Round,
                    rgba(251, 146, 60, 0.90),
                );
            }
        }
        stage = stage
            .child(el().size(pw, ph).absolute(0.0, 0.0).shape(mesh).inert())
            .child(el().size(pw, ph).absolute(0.0, 0.0).shape(vecs).inert());
    }

    for (i, p) in s.pup_pins.iter().enumerate() {
        let dot_col = if p.locked { rgba(148, 163, 184, 1.0) } else { rgba(251, 146, 60, 1.0) };
        stage = stage.child(
            el().key(format!("pup-pin-{i}"))
                .size(14.0, 14.0)
                .radius(7.0)
                .fill(dot_col)
                .border(2.0, Color::WHITE)
                .absolute(p.cur_x * pw - 7.0, p.cur_y * ph - 7.0)
                .inert(),
        );
    }

    let mut rig_row = row().gap(4.0);
    for (r, k) in [(PuppetRigidity::Soft, "pup-r-soft"), (PuppetRigidity::Normal, "pup-r-norm"), (PuppetRigidity::Rigid, "pup-r-rig")] {
        rig_row = rig_row.child(chip(k, r.label(), s.pup_rigidity == r, t).on_press(move |st: &mut AppState| {
            st.pup_rigidity = r;
            st.refresh_puppet_preview();
        }));
    }

    col()
        .w(730.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header("Puppet Warp", "Click to place pins · Drag any pin to smoothly deform via RBF mesh", t, |st| st.cancel_puppet_warp_modal()))
        .child(
            row()
                .w_full()
                .gap(14.0)
                .child(stage)
                .child(
                    col()
                        .w(218.0)
                        .gap(9.0)
                        .child(text("Rigidity").font(TY_MICRO).color(t.text_muted))
                        .child(rig_row)
                        .child(chip("pup-mesh", if s.pup_show_mesh { "Show Mesh: ON" } else { "Show Mesh: OFF" }, s.pup_show_mesh, t).on_press(|st: &mut AppState| st.pup_show_mesh = !st.pup_show_mesh))
                        .child(text("Poses").font(TY_MICRO).color(t.text_muted))
                        .child(
                            row().flex_wrap().gap(4.0)
                                .child(chip("pup-wave", "Arch Up", false, t).on_press(|st: &mut AppState| {
                                    st.pup_pins = vec![
                                        PuppetPin { rest_x: 0.16, rest_y: 0.72, cur_x: 0.16, cur_y: 0.72, locked: true },
                                        PuppetPin { rest_x: 0.84, rest_y: 0.72, cur_x: 0.84, cur_y: 0.72, locked: true },
                                        PuppetPin { rest_x: 0.50, rest_y: 0.42, cur_x: 0.50, cur_y: 0.24, locked: false },
                                    ];
                                    st.refresh_puppet_preview();
                                }))
                                .child(chip("pup-lean", "Lean Right", false, t).on_press(|st: &mut AppState| {
                                    st.pup_pins = vec![
                                        PuppetPin { rest_x: 0.25, rest_y: 0.82, cur_x: 0.25, cur_y: 0.82, locked: true },
                                        PuppetPin { rest_x: 0.75, rest_y: 0.82, cur_x: 0.75, cur_y: 0.82, locked: true },
                                        PuppetPin { rest_x: 0.50, rest_y: 0.24, cur_x: 0.64, cur_y: 0.26, locked: false },
                                    ];
                                    st.refresh_puppet_preview();
                                }))
                                .child(chip("pup-reset", "Reset Pins", false, t).on_press(|st: &mut AppState| {
                                    for p in &mut st.pup_pins { p.cur_x = p.rest_x; p.cur_y = p.rest_y; }
                                    st.refresh_puppet_preview();
                                }))
                                .child(chip("pup-pop", "Del Last", false, t).on_press(|st: &mut AppState| {
                                    st.pup_pins.pop();
                                    st.refresh_puppet_preview();
                                })),
                        )
                        .child(text(format!("{} active pin(s)", s.pup_pins.len())).font(TY_TINY).color(t.text_muted)),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("pup-cancel", "Cancel", t).on_press(|st: &mut AppState| st.cancel_puppet_warp_modal()))
                .child(btn_primary("pup-ok", "Apply Puppet", t).on_press(|st: &mut AppState| st.apply_puppet_warp_modal())),
        )
}

// ============================================================================
// 4. Camera Raw Filter Modal
// ============================================================================

pub fn camera_raw_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let p = s.acr_params;

    // Mini luminance histogram bars
    let max_b = s.acr_hist.luma.iter().copied().max().unwrap_or(1).max(1) as f32;
    let mut hist = row().w(244.0).h(44.0).items_end().gap(1.0).padding(3.0).radius(4.0).fill(t.histogram_bg).border(1.0, t.border);
    for i in (0..256).step_by(6) {
        let mut sum = 0u32;
        for k in i..(i + 6).min(256) {
            sum += s.acr_hist.luma[k];
        }
        let h_px = ((sum as f32 / 6.0) / max_b * 36.0).clamp(1.0, 36.0);
        hist = hist.child(el().w(4.0).h(h_px).fill(rgba(148, 163, 184, 0.78)));
    }

    let presets = ["Neutral", "Golden Hour", "Moody Film", "Crisp Landscape", "B&W Silver"];
    let mut pr = row().flex_wrap().gap(4.0);
    for name in presets {
        pr = pr.child(chip(&format!("acr-p-{name}"), name, false, t).on_press(move |st: &mut AppState| {
            st.acr_params = CameraRawParams::preset(name);
            st.acr_compare = false;
            st.refresh_acr_preview();
        }));
    }

    let controls = col()
        .w(244.0)
        .gap(3.0)
        .child(hist)
        .child(text("Light").font(TY_MICRO).color(t.accent))
        .child(mini_step("acr-exp", "Exposure", format!("{:+.1}", p.exposure_ev), t, |st| { st.acr_params.exposure_ev = (st.acr_params.exposure_ev - 0.2).max(-3.0); st.refresh_acr_preview(); }, |st| { st.acr_params.exposure_ev = (st.acr_params.exposure_ev + 0.2).min(3.0); st.refresh_acr_preview(); }))
        .child(mini_step("acr-con", "Contrast", format!("{}", p.contrast), t, |st| { st.acr_params.contrast = (st.acr_params.contrast - 10).max(-100); st.refresh_acr_preview(); }, |st| { st.acr_params.contrast = (st.acr_params.contrast + 10).min(100); st.refresh_acr_preview(); }))
        .child(mini_step("acr-hi", "Highlights", format!("{}", p.highlights), t, |st| { st.acr_params.highlights = (st.acr_params.highlights - 10).max(-100); st.refresh_acr_preview(); }, |st| { st.acr_params.highlights = (st.acr_params.highlights + 10).min(100); st.refresh_acr_preview(); }))
        .child(mini_step("acr-sh", "Shadows", format!("{}", p.shadows), t, |st| { st.acr_params.shadows = (st.acr_params.shadows - 10).max(-100); st.refresh_acr_preview(); }, |st| { st.acr_params.shadows = (st.acr_params.shadows + 10).min(100); st.refresh_acr_preview(); }))
        .child(mini_step("acr-wh", "Whites", format!("{}", p.whites), t, |st| { st.acr_params.whites = (st.acr_params.whites - 10).max(-100); st.refresh_acr_preview(); }, |st| { st.acr_params.whites = (st.acr_params.whites + 10).min(100); st.refresh_acr_preview(); }))
        .child(mini_step("acr-bl", "Blacks", format!("{}", p.blacks), t, |st| { st.acr_params.blacks = (st.acr_params.blacks - 10).max(-100); st.refresh_acr_preview(); }, |st| { st.acr_params.blacks = (st.acr_params.blacks + 10).min(100); st.refresh_acr_preview(); }))
        .child(text("Color & Presence").font(TY_MICRO).color(t.accent))
        .child(mini_step("acr-tmp", "Temp", format!("{}", p.temperature), t, |st| { st.acr_params.temperature = (st.acr_params.temperature - 10).max(-100); st.refresh_acr_preview(); }, |st| { st.acr_params.temperature = (st.acr_params.temperature + 10).min(100); st.refresh_acr_preview(); }))
        .child(mini_step("acr-tnt", "Tint", format!("{}", p.tint), t, |st| { st.acr_params.tint = (st.acr_params.tint - 10).max(-100); st.refresh_acr_preview(); }, |st| { st.acr_params.tint = (st.acr_params.tint + 10).min(100); st.refresh_acr_preview(); }))
        .child(mini_step("acr-vib", "Vibrance", format!("{}", p.vibrance), t, |st| { st.acr_params.vibrance = (st.acr_params.vibrance - 10).max(-100); st.refresh_acr_preview(); }, |st| { st.acr_params.vibrance = (st.acr_params.vibrance + 10).min(100); st.refresh_acr_preview(); }))
        .child(mini_step("acr-sat", "Saturation", format!("{}", p.saturation), t, |st| { st.acr_params.saturation = (st.acr_params.saturation - 10).max(-100); st.refresh_acr_preview(); }, |st| { st.acr_params.saturation = (st.acr_params.saturation + 10).min(100); st.refresh_acr_preview(); }))
        .child(mini_step("acr-clr", "Clarity", format!("{}", p.clarity), t, |st| { st.acr_params.clarity = (st.acr_params.clarity - 10).max(-100); st.refresh_acr_preview(); }, |st| { st.acr_params.clarity = (st.acr_params.clarity + 10).min(100); st.refresh_acr_preview(); }))
        .child(mini_step("acr-dhz", "Dehaze", format!("{}", p.dehaze), t, |st| { st.acr_params.dehaze = (st.acr_params.dehaze - 10).max(-100); st.refresh_acr_preview(); }, |st| { st.acr_params.dehaze = (st.acr_params.dehaze + 10).min(100); st.refresh_acr_preview(); }));

    let preview = col()
        .w(470.0)
        .gap(8.0)
        .child(
            el().w(470.0)
                .h(294.0)
                .radius(6.0)
                .clip_rounded(6.0)
                .fill(t.histogram_bg)
                .border(1.0, t.border_strong)
                .child(el().w_full().h_full().pixels_fit(&s.acr_preview_pixels, SurfaceFit::Fill)),
        )
        .child(pr)
        .child(
            row()
                .gap(6.0)
                .child(chip("acr-before", if s.acr_compare { "Showing: Original" } else { "Hold/Toggle Original" }, s.acr_compare, t).on_press(|st: &mut AppState| {
                    st.acr_compare = !st.acr_compare;
                    st.refresh_acr_preview();
                }))
                .child(chip("acr-reset", "Reset Sliders", false, t).on_press(|st: &mut AppState| {
                    st.acr_params = CameraRawParams::default();
                    st.acr_compare = false;
                    st.refresh_acr_preview();
                })),
        );

    col()
        .w(768.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header("Camera Raw Filter", "12-control optical/tonal develop studio with live luminance scope (⇧⌘A)", t, |st| st.cancel_camera_raw_modal()))
        .child(row().w_full().gap(16.0).child(preview).child(controls))
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("acr-cancel", "Cancel", t).on_press(|st: &mut AppState| st.cancel_camera_raw_modal()))
                .child(btn_primary("acr-ok", "Apply Grade", t).on_press(|st: &mut AppState| st.apply_camera_raw_modal())),
        )
}

// ============================================================================
// 5. Multi-Stop Gradient Map Editor Modal
// ============================================================================

pub fn gradient_map_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let palettes = gradient_map_palettes();
    let mut pr = row().flex_wrap().gap(4.0);
    for (i, pal) in palettes.iter().enumerate() {
        let stops = pal.stops.clone();
        pr = pr.child(chip(&format!("gm-pal-{i}"), pal.name, false, t).on_press(move |st: &mut AppState| {
            st.gm_stops = stops.clone();
            st.gm_selected = 0;
            st.refresh_gm_preview();
        }));
    }

    let sel_i = s.gm_selected.min(s.gm_stops.len().saturating_sub(1));
    let cur_stop = s.gm_stops.get(sel_i).copied().unwrap_or(GradientMapStop { pos: 0, color: Rgba8::black() });

    let mut stop_bar = el().key("gm-stop-bar").w(320.0).h(26.0).radius(4.0).clip_rounded(4.0).border(1.0, t.border_strong)
        .child(el().w_full().h_full().pixels_fit(&s.gm_bar_pixels, SurfaceFit::Fill));
    for (i, stp) in s.gm_stops.iter().enumerate() {
        let x = (stp.pos as f32 / 255.0) * 308.0;
        let is_sel = i == sel_i;
        stop_bar = stop_bar.child(
            el().key(format!("gm-s-{i}"))
                .size(12.0, 24.0)
                .radius(2.0)
                .fill(rgb_c(stp.color))
                .border(if is_sel { 2.0 } else { 1.0 }, if is_sel { Color::WHITE } else { rgba(0, 0, 0, 0.65) })
                .absolute(x, 1.0)
                .hit()
                .on_press(move |st: &mut AppState| st.gm_selected = i),
        );
    }

    let swatches = [
        Rgba8::new(14, 14, 38, 255), Rgba8::new(220, 48, 92, 255), Rgba8::new(249, 134, 52, 255),
        Rgba8::new(56, 189, 248, 255), Rgba8::new(52, 211, 153, 255), Rgba8::new(255, 244, 214, 255),
    ];
    let mut sw_row = row().gap(4.0);
    for (i, c) in swatches.into_iter().enumerate() {
        sw_row = sw_row.child(
            el().key(format!("gm-sw-{i}")).size(22.0, 22.0).radius(4.0).fill(rgb_c(c)).border(1.0, t.border_strong).hit().on_press(move |st: &mut AppState| {
                let idx = st.gm_selected.min(st.gm_stops.len().saturating_sub(1));
                if let Some(stp) = st.gm_stops.get_mut(idx) { stp.color = c; }
                st.refresh_gm_preview();
            }),
        );
    }

    col()
        .w(690.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header("Gradient Map Editor", "Multi-stop luminance-to-color LUT with live preview & cinema palettes", t, |st| st.cancel_gm_modal()))
        .child(
            row()
                .w_full()
                .gap(16.0)
                .child(el().w(316.0).h(208.0).radius(6.0).clip_rounded(6.0).fill(t.histogram_bg).border(1.0, t.border_strong).child(el().w_full().h_full().pixels_fit(&s.gm_preview_pixels, SurfaceFit::Fill)))
                .child(
                    col()
                        .w(320.0)
                        .gap(8.0)
                        .child(stop_bar)
                        .child(mini_step(
                            "gm-pos",
                            &format!("Stop {} Position", sel_i + 1),
                            format!("{}", cur_stop.pos),
                            t,
                            |st| {
                                let idx = st.gm_selected.min(st.gm_stops.len().saturating_sub(1));
                                if let Some(p) = st.gm_stops.get_mut(idx) { p.pos = p.pos.saturating_sub(12); }
                                st.refresh_gm_preview();
                            },
                            |st| {
                                let idx = st.gm_selected.min(st.gm_stops.len().saturating_sub(1));
                                if let Some(p) = st.gm_stops.get_mut(idx) { p.pos = p.pos.saturating_add(12); }
                                st.refresh_gm_preview();
                            },
                        ))
                        .child(sw_row)
                        .child(
                            row().gap(4.0)
                                .child(chip("gm-add", "+ Stop", false, t).on_press(|st: &mut AppState| {
                                    if st.gm_stops.len() < 6 {
                                        let c = st.session().foreground;
                                        st.gm_stops.push(GradientMapStop { pos: 128, color: c });
                                        st.gm_selected = st.gm_stops.len() - 1;
                                        st.refresh_gm_preview();
                                    }
                                }))
                                .child(chip("gm-del", "− Stop", false, t).on_press(|st: &mut AppState| {
                                    if st.gm_stops.len() > 2 {
                                        let idx = st.gm_selected.min(st.gm_stops.len() - 1);
                                        st.gm_stops.remove(idx);
                                        st.gm_selected = st.gm_selected.min(st.gm_stops.len() - 1);
                                        st.refresh_gm_preview();
                                    }
                                }))
                                .child(chip("gm-rev", "Reverse", false, t).on_press(|st: &mut AppState| {
                                    for p in &mut st.gm_stops { p.pos = 255 - p.pos; }
                                    st.gm_stops.sort_by_key(|p| p.pos);
                                    st.refresh_gm_preview();
                                }))
                                .child(chip("gm-fg", "Stop → FG", false, t).on_press(|st: &mut AppState| {
                                    let c = st.session().foreground;
                                    let idx = st.gm_selected.min(st.gm_stops.len().saturating_sub(1));
                                    if let Some(p) = st.gm_stops.get_mut(idx) { p.color = c; }
                                    st.refresh_gm_preview();
                                })),
                        )
                        .child(pr),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("gm-cancel", "Cancel", t).on_press(|st: &mut AppState| st.cancel_gm_modal()))
                .child(btn_ghost("gm-layer", "As Adj Layer", t).on_press(|st: &mut AppState| st.apply_gm_modal(true)))
                .child(btn_primary("gm-ok", "Bake Multi-Stop", t).on_press(|st: &mut AppState| st.apply_gm_modal(false))),
        )
}

// ============================================================================
// 6. Selective Color (9 Ranges) Modal
// ============================================================================

pub fn selective_color_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let ri = s.sc_range_idx.min(8);
    let vals = s.sc_state.ranges[ri];
    let mut range_row = row().flex_wrap().gap(4.0);
    for (i, name) in SELECTIVE_RANGES.iter().enumerate() {
        range_row = range_row.child(chip(&format!("sc-r-{i}"), name, i == ri, t).on_press(move |st: &mut AppState| {
            st.sc_range_idx = i;
        }));
    }

    col()
        .w(690.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header("Selective Color (9 Ranges)", "Photoshop CMYK ink sliders across 6 hues + Whites / Neutrals / Blacks", t, |st| st.cancel_sc_modal()))
        .child(
            row()
                .w_full()
                .gap(16.0)
                .child(el().w(350.0).h(224.0).radius(6.0).clip_rounded(6.0).fill(t.histogram_bg).border(1.0, t.border_strong).child(el().w_full().h_full().pixels_fit(&s.sc_preview_pixels, SurfaceFit::Fill)))
                .child(
                    col()
                        .w(286.0)
                        .gap(7.0)
                        .child(range_row)
                        .child(mini_step("sc-c", "Cyan", format!("{:+}%", vals[0]), t, move |st| { st.sc_state.ranges[ri][0] = (st.sc_state.ranges[ri][0] - 10).max(-100); st.refresh_sc_preview(); }, move |st| { st.sc_state.ranges[ri][0] = (st.sc_state.ranges[ri][0] + 10).min(100); st.refresh_sc_preview(); }))
                        .child(mini_step("sc-m", "Magenta", format!("{:+}%", vals[1]), t, move |st| { st.sc_state.ranges[ri][1] = (st.sc_state.ranges[ri][1] - 10).max(-100); st.refresh_sc_preview(); }, move |st| { st.sc_state.ranges[ri][1] = (st.sc_state.ranges[ri][1] + 10).min(100); st.refresh_sc_preview(); }))
                        .child(mini_step("sc-y", "Yellow", format!("{:+}%", vals[2]), t, move |st| { st.sc_state.ranges[ri][2] = (st.sc_state.ranges[ri][2] - 10).max(-100); st.refresh_sc_preview(); }, move |st| { st.sc_state.ranges[ri][2] = (st.sc_state.ranges[ri][2] + 10).min(100); st.refresh_sc_preview(); }))
                        .child(mini_step("sc-k", "Black", format!("{:+}%", vals[3]), t, move |st| { st.sc_state.ranges[ri][3] = (st.sc_state.ranges[ri][3] - 10).max(-100); st.refresh_sc_preview(); }, move |st| { st.sc_state.ranges[ri][3] = (st.sc_state.ranges[ri][3] + 10).min(100); st.refresh_sc_preview(); }))
                        .child(
                            row().gap(6.0)
                                .child(chip("sc-rel", "Relative", !s.sc_state.absolute, t).on_press(|st: &mut AppState| { st.sc_state.absolute = false; st.refresh_sc_preview(); }))
                                .child(chip("sc-abs", "Absolute", s.sc_state.absolute, t).on_press(|st: &mut AppState| { st.sc_state.absolute = true; st.refresh_sc_preview(); }))
                                .child(chip("sc-rst-r", "Reset", false, t).on_press(move |st: &mut AppState| { st.sc_state.ranges[ri] = [0; 4]; st.refresh_sc_preview(); })),
                        ),
                ),
        )
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("sc-cancel", "Cancel", t).on_press(|st: &mut AppState| st.cancel_sc_modal()))
                .child(btn_primary("sc-ok", "Apply Selective Color", t).on_press(|st: &mut AppState| st.apply_sc_modal())),
        )
}
