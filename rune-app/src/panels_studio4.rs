//! Studio Pro v4 interactive modals (pure safe Rust + `anomalyco/rune`):
//! - Video / GIF Animation Timeline (multi-frame strip, duration/offset/visibility, real GIF89a export)
//! - 3D Scene & Mesh Studio (interactive orbit-drag, Z-buffered Phong + UV texture, wireframe, Stamp to Layer)
//! - Local On-Device AI / Compute Studio (Generative Expand, Auto Subject, 2× Super-Res, Bilateral Denoise)
//! - Safe Sandboxed Pixel-Shader Plugin VM Lab (live editable expression script, zero `unsafe`/no `dlopen`)
//! - Local Print Queue / IPP-Ready PDF Spooler (copies, spool jobs, cancel, optional `lp` submit)

use rattlecraft_engine::studio_pro4::{MeshKind, PrintJobStatus, shader_plugin_presets};
use rune::{Color, Drag, El, Phase, SurfaceFit, col, el, icon, row, text};
use rune_kit::{Kit, TextInput};
use serde_json::json;

use crate::state::AppState;
use crate::theme::{IC_CLOSE, StudioTheme, TY_MICRO, TY_MONO, TY_TINY, TY_TITLE, TY_UI, TY_UI_SEMI};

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
                .child(row().w(50.0).center().child(text(val).font(TY_MONO).color(t.text)))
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

// 1. Video / GIF Animation Timeline
pub fn timeline_modal_card(s: &AppState, t: &StudioTheme, kit: &Kit) -> El {
    let tl = &s.session().timeline;
    let active_idx = tl.active_frame.min(tl.frames.len().saturating_sub(1));
    let active_dur = tl.frames.get(active_idx).map_or(160, |f| f.duration_ms);
    let active_oy = tl.frames.get(active_idx).map_or(0, |f| f.offset_y);
    let active_op = tl.frames.get(active_idx).map_or(100, |f| f.opacity_pct);
    let top_vis = tl.frames.get(active_idx).and_then(|f| f.layer_vis.last().copied()).unwrap_or(true);

    let mut strip = row().w_full().gap(6.0).flex_wrap();
    for (i, fr) in tl.frames.iter().enumerate() {
        let is_act = i == active_idx;
        strip = strip.child(
            col()
                .key(format!("tl-f-{i}"))
                .w(146.0)
                .padding(8.0)
                .gap(3.0)
                .radius(6.0)
                .fill(if is_act { t.active_tint } else { t.card_bg })
                .border(1.5, if is_act { t.accent } else { t.border })
                .hover(t.hover)
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.session_mut().timeline.active_frame = i;
                    st.refresh_tl_preview();
                })
                .child(
                    row().w_full().justify_between()
                        .child(text(fr.name.clone()).font(TY_MICRO).color(if is_act { t.accent } else { t.text }))
                        .child(text(format!("#{}", i + 1)).font(TY_MONO).color(t.text_muted)),
                )
                .child(text(format!("{}ms · y{:+} · {}%", fr.duration_ms, fr.offset_y, fr.opacity_pct)).font(TY_MONO).color(t.text_muted)),
        );
    }

    col()
        .w(760.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header("Video / GIF Animation Timeline", "Multi-frame keyframes, per-frame layer visibility & real animated GIF89a export", t, |st| st.modal = None))
        .child(
            row().w_full().gap(14.0)
                .child(
                    el().w(410.0).h(256.0).radius(6.0).clip_rounded(6.0).fill(t.histogram_bg).border(1.0, t.border_strong)
                        .child(el().w_full().h_full().pixels_fit(&s.tl_preview_pixels, SurfaceFit::Fill)),
                )
                .child(
                    col().w(300.0).gap(7.0)
                        .child(text(format!("Active Frame: {} / {}", active_idx + 1, tl.frames.len())).font(TY_MICRO).color(t.accent))
                        .child(mini_step("tl-dur", "Duration", format!("{active_dur}ms"), t, |st| {
                            let i = st.session().timeline.active_frame;
                            if let Some(f) = st.session_mut().timeline.frames.get_mut(i) { f.duration_ms = f.duration_ms.saturating_sub(40).max(40); }
                        }, |st| {
                            let i = st.session().timeline.active_frame;
                            if let Some(f) = st.session_mut().timeline.frames.get_mut(i) { f.duration_ms = (f.duration_ms + 40).min(2000); }
                        }))
                        .child(mini_step("tl-oy", "Text/Top Y", format!("{active_oy:+}px"), t, |st| {
                            let i = st.session().timeline.active_frame;
                            if let Some(f) = st.session_mut().timeline.frames.get_mut(i) { f.offset_y = (f.offset_y - 4).max(-120); }
                            st.refresh_tl_preview();
                        }, |st| {
                            let i = st.session().timeline.active_frame;
                            if let Some(f) = st.session_mut().timeline.frames.get_mut(i) { f.offset_y = (f.offset_y + 4).min(120); }
                            st.refresh_tl_preview();
                        }))
                        .child(mini_step("tl-op", "Opacity", format!("{active_op}%"), t, |st| {
                            let i = st.session().timeline.active_frame;
                            if let Some(f) = st.session_mut().timeline.frames.get_mut(i) { f.opacity_pct = f.opacity_pct.saturating_sub(10).max(10); }
                            st.refresh_tl_preview();
                        }, |st| {
                            let i = st.session().timeline.active_frame;
                            if let Some(f) = st.session_mut().timeline.frames.get_mut(i) { f.opacity_pct = (f.opacity_pct + 10).min(100); }
                            st.refresh_tl_preview();
                        }))
                        .child(
                            row().flex_wrap().gap(4.0)
                                .child(chip("tl-topvis", if top_vis { "Top Layer: ON" } else { "Top Layer: OFF" }, top_vis, t).on_press(|st: &mut AppState| {
                                    let i = st.session().timeline.active_frame;
                                    if let Some(f) = st.session_mut().timeline.frames.get_mut(i) {
                                        if let Some(last) = f.layer_vis.last_mut() { *last = !*last; }
                                    }
                                    st.refresh_tl_preview();
                                }))
                                .child(chip("tl-loop", if tl.loop_forever { "Loop: Infinite" } else { "Loop: Once" }, tl.loop_forever, t).on_press(|st: &mut AppState| {
                                    st.session_mut().timeline.loop_forever = !st.session().timeline.loop_forever;
                                })),
                        )
                        .child(
                            row().flex_wrap().gap(4.0)
                                .child(chip("tl-add", "+ Frame", false, t).on_press(|st: &mut AppState| {
                                    st.dispatch("timeline.addFrame", json!({}));
                                    st.refresh_tl_preview();
                                }))
                                .child(chip("tl-dup", "Duplicate", false, t).on_press(|st: &mut AppState| {
                                    st.dispatch("timeline.dupFrame", json!({}));
                                    st.refresh_tl_preview();
                                }))
                                .child(chip("tl-del", "Delete", false, t).on_press(|st: &mut AppState| {
                                    st.session_mut().timeline.delete_frame();
                                    st.refresh_tl_preview();
                                }))
                                .child(chip("tl-step", "Step Next ▸", true, t).on_press(|st: &mut AppState| {
                                    st.session_mut().timeline.step_next();
                                    st.refresh_tl_preview();
                                })),
                        )
                        .child(text("Animated GIF89a Output Path").font(TY_MICRO).color(t.accent))
                        .child(TextInput::new(&s.gif_path_edit).placeholder("/tmp/rattlecraft_anim.gif").on_edit(|st: &mut AppState| &mut st.gif_path_edit).build(kit).key("tl-gif-path")),
                ),
        )
        .child(strip)
        .child(
            row().w_full().justify_end().gap(8.0)
                .child(btn_ghost("tl-close", "Close", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("tl-export", "Export Animated GIF", t).on_press(|st: &mut AppState| {
                    let p = st.gif_path_edit.text.clone();
                    st.dispatch("file.export.exportGif", json!({"path": p, "max_w": 480}));
                })),
        )
}

// 2. 3D Scene & Mesh Studio (Z-Buffer + Phong + UV texture from active doc)
pub fn studio_3d_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let sc = s.session().scene_3d;
    let mut meshes = row().flex_wrap().gap(4.0);
    for m in [MeshKind::Sphere, MeshKind::Cube, MeshKind::Torus, MeshKind::Cylinder, MeshKind::Plane] {
        meshes = meshes.child(chip(&format!("s3d-m-{m:?}"), m.label(), sc.mesh == m, t).on_press(move |st: &mut AppState| {
            st.session_mut().scene_3d.mesh = m;
            st.refresh_s3d_preview();
        }));
    }

    col()
        .w(740.0)
        .padding(18.0)
        .gap(12.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header("3D Scene & Mesh Studio", "Drag viewport to orbit · Pure safe-Rust Z-buffer, Phong lighting & live document UV map", t, |st| st.modal = None))
        .child(
            row().w_full().gap(14.0)
                .child(
                    el().key("s3d-viewport").w(416.0).h(280.0).radius(6.0).clip_rounded(6.0).fill(t.histogram_bg).border(1.0, t.border_strong).hit()
                        .on_drag(|st: &mut AppState, d: &mut Drag, _| {
                            if matches!(d.phase, Phase::Move) {
                                st.session_mut().scene_3d.yaw_deg = (st.session().scene_3d.yaw_deg + d.dx * 0.7).rem_euclid(360.0);
                                st.session_mut().scene_3d.pitch_deg = (st.session().scene_3d.pitch_deg + d.dy * 0.5).clamp(-85.0, 85.0);
                                st.refresh_s3d_preview();
                            }
                        })
                        .child(el().w_full().h_full().pixels_fit(&s.s3d_preview_pixels, SurfaceFit::Fill)),
                )
                .child(
                    col().w(274.0).gap(7.0)
                        .child(text("3D Primitive Mesh").font(TY_MICRO).color(t.accent))
                        .child(meshes)
                        .child(text("Camera & Lighting").font(TY_MICRO).color(t.accent))
                        .child(mini_step("s3d-yaw", "Yaw", format!("{:.0}°", sc.yaw_deg), t, |st| { st.session_mut().scene_3d.yaw_deg = (st.session().scene_3d.yaw_deg - 15.0).rem_euclid(360.0); st.refresh_s3d_preview(); }, |st| { st.session_mut().scene_3d.yaw_deg = (st.session().scene_3d.yaw_deg + 15.0).rem_euclid(360.0); st.refresh_s3d_preview(); }))
                        .child(mini_step("s3d-pitch", "Pitch", format!("{:.0}°", sc.pitch_deg), t, |st| { st.session_mut().scene_3d.pitch_deg = (st.session().scene_3d.pitch_deg - 10.0).clamp(-85.0, 85.0); st.refresh_s3d_preview(); }, |st| { st.session_mut().scene_3d.pitch_deg = (st.session().scene_3d.pitch_deg + 10.0).clamp(-85.0, 85.0); st.refresh_s3d_preview(); }))
                        .child(mini_step("s3d-light", "Light Az", format!("{:.0}°", sc.light_az_deg), t, |st| { st.session_mut().scene_3d.light_az_deg = (st.session().scene_3d.light_az_deg - 20.0).rem_euclid(360.0); st.refresh_s3d_preview(); }, |st| { st.session_mut().scene_3d.light_az_deg = (st.session().scene_3d.light_az_deg + 20.0).rem_euclid(360.0); st.refresh_s3d_preview(); }))
                        .child(mini_step("s3d-spec", "Specular", format!("{:.0}%", sc.specular * 100.0), t, |st| { st.session_mut().scene_3d.specular = (st.session().scene_3d.specular - 0.15).max(0.0); st.refresh_s3d_preview(); }, |st| { st.session_mut().scene_3d.specular = (st.session().scene_3d.specular + 0.15).min(1.5); st.refresh_s3d_preview(); }))
                        .child(mini_step("s3d-zoom", "Zoom", format!("{:.2}×", sc.zoom), t, |st| { st.session_mut().scene_3d.zoom = (st.session().scene_3d.zoom - 0.15).max(0.5); st.refresh_s3d_preview(); }, |st| { st.session_mut().scene_3d.zoom = (st.session().scene_3d.zoom + 0.15).min(2.2); st.refresh_s3d_preview(); }))
                        .child(
                            row().gap(5.0)
                                .child(chip("s3d-wire", if sc.wireframe { "Wireframe: ON" } else { "Wireframe: OFF" }, sc.wireframe, t).on_press(|st: &mut AppState| { st.session_mut().scene_3d.wireframe = !st.session().scene_3d.wireframe; st.refresh_s3d_preview(); }))
                                .child(chip("s3d-reset", "Reset Cam", false, t).on_press(|st: &mut AppState| { let m = st.session().scene_3d.mesh; st.session_mut().scene_3d = rattlecraft_engine::studio_pro4::Scene3DState { mesh: m, ..Default::default() }; st.refresh_s3d_preview(); })),
                        ),
                ),
        )
        .child(
            row().w_full().justify_end().gap(8.0)
                .child(btn_ghost("s3d-cancel", "Close", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("s3d-stamp", "Stamp 3D to Layer", t).on_press(|st: &mut AppState| st.apply_s3d_stamp())),
        )
}

// 3. Local On-Device AI / Computational Studio
pub fn ai_studio_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let modes: &[(&str, &str)] = &[
        ("expand", "Expand Preview"),
        ("subject", "Subject Mask"),
        ("superres", "2× Super-Res"),
        ("denoise", "Denoise"),
    ];
    let mut mrow = row().flex_wrap().gap(4.0);
    for &(id, lbl) in modes {
        let id_s = id.to_string();
        mrow = mrow.child(chip(&format!("ai-pv-{id}"), lbl, s.ai_preview_mode == id, t).on_press(move |st: &mut AppState| {
            st.ai_preview_mode = id_s.clone();
            st.refresh_ai_preview();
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
        .child(modal_header("AI / Compute Studio (Local On-Device)", "Deterministic local synthesis — no cloud API keys or multi-GB model downloads", t, |st| st.modal = None))
        .child(
            row().w_full().gap(14.0)
                .child(
                    el().w(400.0).h(256.0).radius(6.0).clip_rounded(6.0).fill(t.histogram_bg).border(1.0, t.border_strong)
                        .child(el().w_full().h_full().pixels_fit(&s.ai_preview_pixels, SurfaceFit::Fill)),
                )
                .child(
                    col().w(278.0).gap(7.0)
                        .child(text("Live Preview Mode").font(TY_MICRO).color(t.accent))
                        .child(mrow)
                        .child(text("Parameters").font(TY_MICRO).color(t.accent))
                        .child(mini_step("ai-pad", "Expand Pad", format!("{}%", s.ai_expand_pct), t, |st| { st.ai_expand_pct = st.ai_expand_pct.saturating_sub(5).max(5); st.refresh_ai_preview(); }, |st| { st.ai_expand_pct = (st.ai_expand_pct + 5).min(45); st.refresh_ai_preview(); }))
                        .child(mini_step("ai-str", "Denoise Str", format!("{}", s.ai_denoise_str), t, |st| { st.ai_denoise_str = st.ai_denoise_str.saturating_sub(8).max(8); st.refresh_ai_preview(); }, |st| { st.ai_denoise_str = (st.ai_denoise_str + 8).min(96); st.refresh_ai_preview(); }))
                        .child(text("Apply to Document").font(TY_MICRO).color(t.accent))
                        .child(
                            col().w_full().gap(5.0)
                                .child(chip("ai-do-expand", "Generative Expand (+Pad)", false, t).on_press(|st: &mut AppState| { let p = st.ai_expand_pct; st.dispatch("image.ai.generativeExpand", json!({"pad_pct": p})); st.modal = None; }))
                                .child(chip("ai-do-subject", "Auto Select Subject Mask", false, t).on_press(|st: &mut AppState| { st.dispatch("image.ai.autoSubject", json!({})); st.modal = None; }))
                                .child(chip("ai-do-sr", "2× Edge-Directed Super-Res", false, t).on_press(|st: &mut AppState| { st.dispatch("image.ai.superRes2x", json!({})); st.modal = None; }))
                                .child(chip("ai-do-denoise", "Edge-Preserving Bilateral Denoise", false, t).on_press(|st: &mut AppState| { let sv = st.ai_denoise_str; st.dispatch("image.ai.denoise", json!({"strength": sv})); st.modal = None; })),
                        ),
                ),
        )
        .child(row().w_full().justify_end().gap(8.0).child(btn_primary("ai-done", "Done", t).on_press(|st: &mut AppState| st.modal = None)))
}

// 4. Safe Sandboxed Pixel-Shader Plugin VM Lab
pub fn shader_lab_modal_card(s: &AppState, t: &StudioTheme, kit: &Kit) -> El {
    let mut presets = row().flex_wrap().gap(4.0);
    for (i, pr) in shader_plugin_presets().iter().enumerate() {
        let code = pr.code.to_string();
        let active = s.shader_edit.text.trim() == pr.code;
        presets = presets.child(chip(&format!("sh-p-{i}"), pr.name, active, t).on_press(move |st: &mut AppState| {
            st.shader_edit = rune::TextEdit::new(&code);
            st.refresh_sh_preview();
        }));
    }

    col()
        .w(760.0)
        .padding(18.0)
        .gap(11.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header("Sandboxed Shader Plugin VM", "Programmable per-pixel expression AST — zero unsafe / zero native dlopen", t, |st| st.modal = None))
        .child(
            row().w_full().gap(14.0)
                .child(
                    el().w(396.0).h(248.0).radius(6.0).clip_rounded(6.0).fill(t.histogram_bg).border(1.0, t.border_strong)
                        .child(el().w_full().h_full().pixels_fit(&s.sh_preview_pixels, SurfaceFit::Fill)),
                )
                .child(
                    col().w(314.0).gap(8.0)
                        .child(text("Built-in Shader Presets").font(TY_MICRO).color(t.accent))
                        .child(presets)
                        .child(text("Expression Script").font(TY_MICRO).color(t.accent))
                        .child(TextInput::new(&s.shader_edit).placeholder("r = clamp(r * 1.2, 0, 1); g = g; b = b").on_edit(|st: &mut AppState| &mut st.shader_edit).build(kit).key("sh-code-input"))
                        .child(text("Vars: r g b a x y luma").font(TY_MICRO).color(t.text_muted))
                        .child(text("Fns: sin cos abs sqrt min max clamp pow").font(TY_MICRO).color(t.text_muted))
                        .child(
                            if let Some(err) = &s.shader_err {
                                text(err.clone()).font(TY_MICRO).color(t.danger)
                            } else {
                                text("VM Status: Safe & Ready".to_string()).font(TY_MICRO).color(t.success)
                            },
                        )
                        .child(chip("sh-run-pv", "Compile & Preview", true, t).on_press(|st: &mut AppState| st.refresh_sh_preview())),
                ),
        )
        .child(
            row().w_full().justify_end().gap(8.0)
                .child(btn_ghost("sh-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("sh-apply", "Apply Shader to Layer", t).on_press(|st: &mut AppState| {
                    let code = st.shader_edit.text.clone();
                    st.dispatch("filter.shaderPluginRun", json!({"code": code}));
                    st.modal = None;
                })),
        )
}

// 5. Local Print Queue / PDF Spooler
pub fn print_queue_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let pq = &s.session().print_queue;
    let mut jobs = col().w_full().gap(5.0);
    if pq.jobs.is_empty() {
        jobs = jobs.child(
            row().w_full().h(38.0).center().radius(5.0).fill(t.card_bg).border(1.0, t.border)
                .child(text("Queue is empty — click Queue PDF Print Job to spool").font(TY_TINY).color(t.text_muted)),
        );
    } else {
        for j in pq.jobs.iter().rev().take(6) {
            let jid = j.id;
            let status_txt = match j.status {
                PrintJobStatus::Queued => "Queued",
                PrintJobStatus::Spooled => "Spooled",
                PrintJobStatus::Cancelled => "Cancelled",
            };
            let st_col = if j.status == PrintJobStatus::Cancelled { t.danger } else { t.success };
            jobs = jobs.child(
                row().key(format!("pq-j-{jid}")).w_full().h(30.0).px(8.0).radius(5.0).fill(t.card_bg).border(1.0, t.border).items_center().justify_between()
                    .child(
                        row().gap(8.0).items_center()
                            .child(text(format!("#{jid}")).font(TY_MONO).color(t.accent))
                            .child(text(format!("{} · {}× {}", j.doc_title, j.copies, j.paper)).font(TY_MICRO).color(t.text)),
                    )
                    .child(
                        row().gap(6.0).items_center()
                            .child(text(format!("{} B", j.bytes)).font(TY_MONO).color(t.text_muted))
                            .child(text(status_txt).font(TY_MICRO).color(st_col))
                            .child(chip(&format!("pq-c-{jid}"), "Cancel", false, t).on_press(move |st: &mut AppState| {
                                st.session_mut().print_queue.cancel_job(jid);
                            })),
                    ),
            );
        }
    }

    col()
        .w(580.0)
        .padding(18.0)
        .gap(11.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(modal_header("Print Queue / PDF Spooler", "Local PDF 1.4 job queue at /tmp/rattlecraft_spool (IPP-ready via system lp)", t, |st| st.modal = None))
        .child(mini_step("pq-copies", "Copies per Job", format!("{}", pq.copies.max(1)), t, |st| {
            let c = st.session().print_queue.copies.max(1);
            st.session_mut().print_queue.copies = c.saturating_sub(1).max(1);
        }, |st| {
            let c = st.session().print_queue.copies.max(1);
            st.session_mut().print_queue.copies = (c + 1).min(99);
        }))
        .child(text(format!("Active Paper: {} · {} total jobs in spool", s.session().print_settings.paper_name, pq.jobs.len())).font(TY_MICRO).color(t.text_muted))
        .child(jobs)
        .child(
            row().w_full().justify_between().items_center()
                .child(chip("pq-clear", "Clear Cancelled", false, t).on_press(|st: &mut AppState| {
                    st.session_mut().print_queue.jobs.retain(|j| j.status != PrintJobStatus::Cancelled);
                }))
                .child(
                    row().gap(8.0)
                        .child(btn_ghost("pq-close", "Close", t).on_press(|st: &mut AppState| st.modal = None))
                        .child(btn_primary("pq-submit", "Queue PDF Print Job", t).on_press(|st: &mut AppState| {
                            let copies = st.session().print_queue.copies.max(1);
                            st.dispatch("file.submitPrintJob", json!({"copies": copies}));
                        })),
                ),
        )
}
