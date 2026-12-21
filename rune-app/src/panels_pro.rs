//! Dedicated inspector panels & modals for RattleCraft Pro features:
//! Channels, Paths (editable cubic Bézier), Brush Settings (.abr), Presets (.grd/.pat/Plugins),
//! Variables & Data Sets, Smart Objects / Smart Filters, Swatches (.aco),
//! Interactive Curves Spline dialog, Print / PDF 1.4 dialog, and RAW/DNG open dialog.

use rattlecraft_engine::color::{BitDepth, ColorMode};
use rattlecraft_engine::color_modes::{bit_depth_label, channel_names, color_mode_label};
use rattlecraft_engine::pro_tools::{BezierNode, build_curves_lut};
use rune::{Color, El, col, el, icon, row, text};
use rune_kit::{Kit, TextInput};
use serde_json::json;

use crate::state::{ActiveModal, AppState};
use crate::theme::{
    IC_EYE, IC_EYE_OFF, StudioTheme, TY_MICRO, TY_MONO, TY_TINY, TY_TITLE, TY_UI_SEMI, rgba,
};

fn chip(key: &str, lbl: &str, active: bool, t: &StudioTheme) -> El {
    row()
        .key(key.to_string())
        .h(21.0)
        .px(6.0)
        .radius(3.0)
        .center()
        .fill(if active { t.active_tint } else { t.input_bg })
        .border(1.0, if active { t.accent } else { t.border_strong })
        .hover(t.hover)
        .hit()
        .child(text(lbl.to_string()).font(TY_TINY).color(if active { t.accent } else { t.text_secondary }))
}

fn btn_primary(key: &str, lbl: &str, t: &StudioTheme) -> El {
    row()
        .key(key.to_string())
        .h(28.0)
        .px(12.0)
        .radius(5.0)
        .center()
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
        .radius(5.0)
        .center()
        .fill(t.input_bg)
        .border(1.0, t.border_strong)
        .hover(t.hover)
        .hit()
        .child(text(lbl.to_string()).font(TY_MICRO).color(t.text_secondary))
}

fn mini_step(
    key: &str,
    lbl: &str,
    val: String,
    t: &StudioTheme,
    on_dec: impl Fn(&mut AppState) + 'static,
    on_inc: impl Fn(&mut AppState) + 'static,
) -> El {
    row()
        .w_full()
        .justify_between()
        .items_center()
        .child(text(lbl.to_string()).font(TY_TINY).color(t.text_muted))
        .child(
            row()
                .gap(3.0)
                .items_center()
                .child(chip(&format!("{key}-d"), "−", false, t).on_press(on_dec))
                .child(row().w(44.0).h(20.0).radius(3.0).center().fill(t.input_bg).border(1.0, t.border_strong).child(text(val).font(TY_MONO).color(t.text)))
                .child(chip(&format!("{key}-i"), "+", false, t).on_press(on_inc)),
        )
}

fn rgb_c(c: rattlecraft_engine::color::Rgba8) -> Color {
    rgba(c.r, c.g, c.b, c.a as f32 / 255.0)
}

/// Channels panel: Document Color Mode, Bit Depth (8/16/32F HDR), EV Exposure, ACES, Channel visibility & Solo.
pub fn channels_panel(s: &AppState, t: &StudioTheme) -> El {
    let sess = s.session();
    let modes = [
        (ColorMode::Rgb, "RGB", "image.mode.rgb", "cm-rgb"),
        (ColorMode::Gray, "Gray", "image.mode.grayscale", "cm-gray"),
        (ColorMode::Cmyk, "CMYK", "image.mode.cmyk", "cm-cmyk"),
        (ColorMode::Lab, "Lab", "image.mode.lab", "cm-lab"),
        (ColorMode::Indexed, "Idx", "image.mode.indexed", "cm-idx"),
        (ColorMode::Bitmap, "Bmp", "image.mode.bitmap", "cm-bmp"),
    ];
    let mut mode_row = row().w_full().flex_wrap().gap(3.0);
    for (m, lbl, cmd, key) in modes {
        mode_row = mode_row.child(
            chip(key, lbl, sess.color_mode == m, t).on_press(move |st: &mut AppState| st.dispatch(cmd, json!({}))),
        );
    }
    let depths = [
        (BitDepth::U8, "8-bit", "image.mode.8BitsPerChannel", "bd-8"),
        (BitDepth::U16, "16-bit", "image.mode.16BitsPerChannel", "bd-16"),
        (BitDepth::F32, "32F HDR", "image.mode.32BitsPerChannel", "bd-32"),
    ];
    let mut depth_row = row().w_full().gap(3.0);
    for (d, lbl, cmd, key) in depths {
        depth_row = depth_row.child(
            chip(key, lbl, sess.bit_depth == d, t).on_press(move |st: &mut AppState| st.dispatch(cmd, json!({}))),
        );
    }

    let mut ch_list = col().w_full().gap(3.0);
    let comp_active = sess.solo_channel.is_none();
    ch_list = ch_list.child(
        row()
            .key("ch-composite")
            .w_full()
            .h(26.0)
            .px(8.0)
            .radius(3.0)
            .items_center()
            .justify_between()
            .fill(if comp_active { t.row_selected } else { t.input_bg })
            .border(1.0, if comp_active { t.accent } else { t.border })
            .hit()
            .on_press(|st: &mut AppState| {
                st.session_mut().solo_channel = None;
                st.session_mut().channel_vis = [true; 4];
                st.recomposite();
            })
            .child(text(format!("Composite ({})", color_mode_label(sess.color_mode))).font(TY_MICRO).color(t.text)),
    );
    for (i, name) in channel_names(sess.color_mode).iter().enumerate() {
        let vis = sess.channel_vis.get(i).copied().unwrap_or(true);
        let is_solo = sess.solo_channel == Some(i);
        ch_list = ch_list.child(
            row()
                .key(format!("ch-row-{i}"))
                .w_full()
                .h(25.0)
                .px(6.0)
                .gap(6.0)
                .radius(3.0)
                .items_center()
                .fill(if is_solo { t.active_tint } else { t.input_bg })
                .border(1.0, if is_solo { t.accent } else { t.border })
                .child(
                    row()
                        .key(format!("ch-eye-{i}"))
                        .size(20.0, 20.0)
                        .center()
                        .hit()
                        .on_press(move |st: &mut AppState| {
                            st.session_mut().solo_channel = None;
                            if i < 4 { st.session_mut().channel_vis[i] = !st.session_mut().channel_vis[i]; }
                            st.recomposite();
                        })
                        .child(icon(if vis { &IC_EYE } else { &IC_EYE_OFF }, 12.0).color(if vis { t.text } else { t.text_muted })),
                )
                .child(
                    row()
                        .key(format!("ch-solo-{i}"))
                        .grow(1.0)
                        .h_full()
                        .items_center()
                        .hit()
                        .on_press(move |st: &mut AppState| {
                            st.session_mut().solo_channel = if st.session().solo_channel == Some(i) { None } else { Some(i) };
                            st.recomposite();
                        })
                        .child(text(name.to_string()).font(TY_MICRO).color(if is_solo { t.accent } else { t.text_secondary })),
                ),
        );
    }

    let mut box_col = col()
        .w_full()
        .gap(6.0)
        .child(text(format!("Mode · {}/{}", color_mode_label(sess.color_mode), bit_depth_label(sess.bit_depth))).font(TY_TINY).color(t.accent))
        .child(mode_row)
        .child(depth_row);
    if sess.bit_depth == BitDepth::F32 {
        box_col = box_col
            .child(mini_step(
                "hdr-ev",
                "HDR Exposure (EV)",
                format!("{:+.1}", sess.hdr_ev_stops),
                t,
                |st| { st.session_mut().hdr_ev_stops = (st.session().hdr_ev_stops - 0.5).max(-4.0); st.recomposite(); },
                |st| { st.session_mut().hdr_ev_stops = (st.session().hdr_ev_stops + 0.5).min(4.0); st.recomposite(); },
            ))
            .child(chip("hdr-aces", if sess.hdr_aces { "Tonemap: ACES Filmic" } else { "Tonemap: Reinhard" }, sess.hdr_aces, t).on_press(|st: &mut AppState| {
                st.session_mut().hdr_aces = !st.session().hdr_aces;
                st.recomposite();
            }));
    }
    if sess.color_mode == ColorMode::Indexed && !sess.indexed_palette.is_empty() {
        box_col = box_col.child(text(format!("Palette: {} colors quantized", sess.indexed_palette.len())).font(TY_TINY).color(t.text_muted));
    }
    box_col.child(el().w_full().h(1.0).fill(t.border)).child(ch_list)
}

/// Paths panel: Editable cubic Bézier vector paths CRUD + Stroke / Fill / →Selection.
pub fn paths_panel(s: &AppState, t: &StudioTheme) -> El {
    let sess = s.session();
    let mut list = col().w_full().gap(3.0);
    for (i, vp) in sess.paths.iter().enumerate() {
        let active = i == sess.active_path_idx;
        list = list.child(
            row()
                .key(format!("path-row-{i}"))
                .w_full()
                .h(26.0)
                .px(8.0)
                .radius(3.0)
                .items_center()
                .justify_between()
                .fill(if active { t.row_selected } else { t.input_bg })
                .border(1.0, if active { t.accent } else { t.border })
                .hit()
                .on_press(move |st: &mut AppState| st.session_mut().active_path_idx = i)
                .child(text(vp.name.clone()).font(TY_MICRO).color(t.text))
                .child(text(format!("{} pts{}", vp.nodes.len(), if vp.closed { " · C" } else { "" })).font(TY_TINY).color(t.text_muted)),
        );
    }
    col()
        .w_full()
        .gap(6.0)
        .child(text("Editable Cubic Bézier Paths").font(TY_TINY).color(t.accent))
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(3.0)
                .child(chip("path-new", "+ New", false, t).on_press(|st: &mut AppState| {
                    st.dispatch("paths.new", json!({}));
                    let idx = st.session().active_path_idx;
                    if let Some(vp) = st.session_mut().paths.get_mut(idx) {
                        vp.nodes.push(BezierNode::smooth(180.0, 220.0, 40.0, -50.0));
                        vp.nodes.push(BezierNode::smooth(420.0, 220.0, 40.0, 50.0));
                    }
                }))
                .child(chip("path-close", "Close/Open", false, t).on_press(|st: &mut AppState| st.dispatch("paths.toggleClosed", json!({}))))
                .child(chip("path-del", "Delete", false, t).on_press(|st: &mut AppState| st.dispatch("paths.delete", json!({})))),
        )
        .child(list)
        .child(el().w_full().h(1.0).fill(t.border))
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(3.0)
                .child(chip("path-stroke", "Stroke", false, t).on_press(|st: &mut AppState| st.dispatch("paths.stroke", json!({"radius": st.brush_radius.min(12).max(2)}))))
                .child(chip("path-fill", "Fill", false, t).on_press(|st: &mut AppState| st.dispatch("paths.fill", json!({}))))
                .child(chip("path-sel", "→ Select", false, t).on_press(|st: &mut AppState| st.dispatch("paths.makeSelection", json!({})))),
        )
        .child(text("Pen (P): drag anchors & cubic handles live.").font(TY_TINY).color(t.text_muted))
}

/// Brush Settings panel: full dynamics + .abr preset library + export.
pub fn brushes_panel(s: &AppState, t: &StudioTheme) -> El {
    let d = s.session().brush_dynamics;
    let mut presets = row().w_full().flex_wrap().gap(3.0);
    for (i, bp) in s.session().brushes.iter().enumerate() {
        let b = bp.clone();
        presets = presets.child(
            chip(&format!("abr-{i}"), &bp.name, s.brush_radius == bp.radius && s.brush_hardness == bp.hardness, t).on_press(move |st: &mut AppState| {
                st.brush_radius = b.radius;
                st.brush_hardness = b.hardness;
                let bd = &mut st.session_mut().brush_dynamics;
                bd.spacing_pct = b.spacing_pct;
                bd.roundness_pct = b.roundness_pct;
                bd.scatter_px = b.scatter_px;
                bd.size_jitter_pct = b.size_jitter_pct;
                bd.angle_jitter_deg = b.angle_jitter_deg;
                bd.flow_pct = b.flow_pct;
                st.toast(format!("Loaded brush: {}", b.name), false);
            }),
        );
    }
    col()
        .w_full()
        .gap(5.0)
        .child(row().w_full().justify_between().items_center().child(text("Brush Presets (.abr)").font(TY_TINY).color(t.accent)).child(chip("abr-exp", "Export .abr", false, t).on_press(|st: &mut AppState| st.dispatch("presets.exportAbr", json!({"path": "/tmp/rattlecraft.abr"})))))
        .child(presets)
        .child(el().w_full().h(1.0).fill(t.border))
        .child(mini_step("bd-sp", "Spacing %", format!("{}%", d.spacing_pct), t, |st| st.session_mut().brush_dynamics.spacing_pct = st.session().brush_dynamics.spacing_pct.saturating_sub(5).max(5), |st| st.session_mut().brush_dynamics.spacing_pct = (st.session().brush_dynamics.spacing_pct + 5).min(150)))
        .child(mini_step("bd-fl", "Flow %", format!("{}%", d.flow_pct), t, |st| st.session_mut().brush_dynamics.flow_pct = st.session().brush_dynamics.flow_pct.saturating_sub(10).max(5), |st| st.session_mut().brush_dynamics.flow_pct = (st.session().brush_dynamics.flow_pct + 10).min(100)))
        .child(mini_step("bd-rd", "Roundness %", format!("{}%", d.roundness_pct), t, |st| st.session_mut().brush_dynamics.roundness_pct = st.session().brush_dynamics.roundness_pct.saturating_sub(10).max(15), |st| st.session_mut().brush_dynamics.roundness_pct = (st.session().brush_dynamics.roundness_pct + 10).min(100)))
        .child(mini_step("bd-sj", "Size Jitter %", format!("{}%", d.size_jitter_pct), t, |st| st.session_mut().brush_dynamics.size_jitter_pct = st.session().brush_dynamics.size_jitter_pct.saturating_sub(10), |st| st.session_mut().brush_dynamics.size_jitter_pct = (st.session().brush_dynamics.size_jitter_pct + 10).min(95)))
        .child(mini_step("bd-aj", "Angle Jitter °", format!("{}°", d.angle_jitter_deg), t, |st| st.session_mut().brush_dynamics.angle_jitter_deg = st.session().brush_dynamics.angle_jitter_deg.saturating_sub(15), |st| st.session_mut().brush_dynamics.angle_jitter_deg = (st.session().brush_dynamics.angle_jitter_deg + 15).min(180)))
        .child(mini_step("bd-sc", "Scatter (px)", format!("{}", d.scatter_px), t, |st| st.session_mut().brush_dynamics.scatter_px = st.session().brush_dynamics.scatter_px.saturating_sub(4), |st| st.session_mut().brush_dynamics.scatter_px = (st.session().brush_dynamics.scatter_px + 4).min(60)))
        .child(mini_step("bd-wt", "Mixer Wet %", format!("{}%", d.wet_pct), t, |st| st.session_mut().brush_dynamics.wet_pct = st.session().brush_dynamics.wet_pct.saturating_sub(10).max(5), |st| st.session_mut().brush_dynamics.wet_pct = (st.session().brush_dynamics.wet_pct + 10).min(98)))
}

/// Presets & Plugins panel: .grd Gradients, .pat Patterns, and safe deterministic Plugins.
pub fn presets_panel(s: &AppState, t: &StudioTheme) -> El {
    let mut grd_row = row().w_full().flex_wrap().gap(3.0);
    for (i, g) in s.session().gradients.iter().enumerate() {
        grd_row = grd_row.child(chip(&format!("grd-{i}"), &g.name, false, t).on_press(move |st: &mut AppState| st.dispatch("presets.applyGradient", json!({"index": i}))));
    }
    let mut pat_row = row().w_full().flex_wrap().gap(3.0);
    for (i, p) in s.session().patterns.iter().enumerate() {
        pat_row = pat_row.child(chip(&format!("pat-{i}"), &p.name, false, t).on_press(move |st: &mut AppState| st.dispatch("presets.fillPattern", json!({"index": i}))));
    }
    let pcmds = [
        ("pl-orton", "Orton Glow", "filter.plugin.ortonGlow"),
        ("pl-grain", "Film Grain", "filter.plugin.filmGrain"),
        ("pl-to", "Teal/Orange", "filter.plugin.tealOrange"),
        ("pl-duo", "Duotone", "filter.plugin.duotone"),
        ("pl-sk", "Sketch", "filter.plugin.edgeSketch"),
    ];
    let mut pl_row = row().w_full().flex_wrap().gap(3.0);
    for (k, lbl, cmd) in pcmds {
        pl_row = pl_row.child(chip(k, lbl, false, t).on_press(move |st: &mut AppState| st.dispatch(cmd, json!({}))));
    }
    col()
        .w_full()
        .gap(6.0)
        .child(row().w_full().justify_between().items_center().child(text("Gradients (.grd)").font(TY_TINY).color(t.accent)).child(chip("grd-exp", "Export", false, t).on_press(|st: &mut AppState| st.dispatch("presets.exportGrd", json!({"path": "/tmp/rattlecraft.grd"})))))
        .child(grd_row)
        .child(el().w_full().h(1.0).fill(t.border))
        .child(row().w_full().justify_between().items_center().child(text("Patterns (.pat)").font(TY_TINY).color(t.accent)).child(chip("pat-exp", "Export", false, t).on_press(|st: &mut AppState| st.dispatch("presets.exportPat", json!({"path": "/tmp/rattlecraft.pat"})))))
        .child(pat_row)
        .child(el().w_full().h(1.0).fill(t.border))
        .child(text("Filter Plugins (Safe ABI)").font(TY_TINY).color(t.accent))
        .child(pl_row)
}

/// Variables & Data Sets panel for template-driven text/visibility switching.
pub fn variables_panel(s: &AppState, t: &StudioTheme, kit: &Kit) -> El {
    let sess = s.session();
    let mut sets = col().w_full().gap(3.0);
    for (i, ds) in sess.data_sets.iter().enumerate() {
        let active = i == sess.active_data_set;
        sets = sets.child(
            row()
                .key(format!("ds-row-{i}"))
                .w_full()
                .h(25.0)
                .px(8.0)
                .radius(3.0)
                .items_center()
                .justify_between()
                .fill(if active { t.row_selected } else { t.input_bg })
                .border(1.0, if active { t.accent } else { t.border })
                .hit()
                .on_press(move |st: &mut AppState| st.dispatch("image.variables.applyDataSet", json!({"index": i})))
                .child(text(ds.name.clone()).font(TY_MICRO).color(t.text))
                .child(text("Apply").font(TY_TINY).color(t.accent)),
        );
    }
    col()
        .w_full()
        .gap(6.0)
        .child(text(format!("Variables ({} bound)", sess.variables.len())).font(TY_TINY).color(t.accent))
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(TextInput::new(&s.var_name_edit).placeholder("var_name").on_edit(|st: &mut AppState| &mut st.var_name_edit).build(kit).key("var-name-input"))
                .child(row().w_full().justify_end().child(chip("var-bind", "Bind to Active Layer", false, t).on_press(|st: &mut AppState| {
                    let vn = st.var_name_edit.text.clone();
                    st.dispatch("image.variables.define", json!({"name": vn, "visibility": false}));
                }))),
        )
        .child(el().w_full().h(1.0).fill(t.border))
        .child(text("Data Sets").font(TY_TINY).color(t.accent))
        .child(sets)
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(TextInput::new(&s.dataset_name_edit).placeholder("Set name").on_edit(|st: &mut AppState| &mut st.dataset_name_edit).build(kit).key("ds-name-input"))
                .child(
                    row()
                        .w_full()
                        .justify_between()
                        .child(chip("ds-export-all", "Export All PNGs", false, t).on_press(|st: &mut AppState| {
                            st.dispatch("image.variables.exportAll", json!({"dir": "/tmp/rattlecraft_datasets"}));
                        }))
                        .child(chip("ds-add", "+ Add Data Set", false, t).on_press(|st: &mut AppState| {
                            let nm = st.dataset_name_edit.text.clone();
                            st.dispatch("image.variables.addDataSet", json!({"name": nm}));
                        })),
                ),
        )
}

/// Embedded Smart Object & Smart Filters section inside Props panel.
pub fn smart_object_section(s: &AppState, t: &StudioTheme) -> El {
    let idx = s.session().active_layer_idx();
    let lid = s.session().doc.layers.get(idx).map(|l| l.id).unwrap_or(0);
    let so = s.session().smart_objects.get(&lid);
    if let Some(data) = so {
        let mut flist = col().w_full().gap(2.0);
        for (fi, f) in data.filters.iter().enumerate() {
            flist = flist.child(
                row()
                    .key(format!("sf-row-{fi}"))
                    .w_full()
                    .h(22.0)
                    .px(6.0)
                    .radius(3.0)
                    .items_center()
                    .justify_between()
                    .fill(t.input_bg)
                    .border(1.0, t.border)
                    .child(text(format!("{} ({})", f.label, f.param)).font(TY_TINY).color(if f.enabled { t.text } else { t.text_muted }))
                    .child(
                        row()
                            .gap(3.0)
                            .child(chip(&format!("sf-tog-{fi}"), if f.enabled { "On" } else { "Off" }, f.enabled, t).on_press(move |st: &mut AppState| st.dispatch("layer.smartObjects.toggleFilter", json!({"index": fi}))))
                            .child(chip(&format!("sf-del-{fi}"), "×", false, t).on_press(move |st: &mut AppState| st.dispatch("layer.smartObjects.removeFilter", json!({"index": fi})))),
                    ),
            );
        }
        col()
            .w_full()
            .gap(4.0)
            .child(el().w_full().h(1.0).fill(t.border))
            .child(row().w_full().justify_between().child(text("Smart Object").font(TY_TINY).color(t.accent)).child(chip("so-rast", "Rasterize", false, t).on_press(|st: &mut AppState| st.dispatch("layer.smartObjects.rasterize", json!({})))))
            .child(
                row()
                    .w_full()
                    .flex_wrap()
                    .gap(3.0)
                    .child(chip("sf-add-blur", "+ Blur", false, t).on_press(|st: &mut AppState| st.dispatch("layer.smartObjects.addFilter", json!({"filter": "gaussianBlur", "param": 3}))))
                    .child(chip("sf-add-tw", "+ Twirl", false, t).on_press(|st: &mut AppState| st.dispatch("layer.smartObjects.addFilter", json!({"filter": "twirl", "param": 90}))))
                    .child(chip("sf-add-vig", "+ Vig", false, t).on_press(|st: &mut AppState| st.dispatch("layer.smartObjects.addFilter", json!({"filter": "vignette", "param": 45}))))
                    .child(chip("sf-add-inv", "+ Inv", false, t).on_press(|st: &mut AppState| st.dispatch("layer.smartObjects.addFilter", json!({"filter": "invert", "param": 0})))),
            )
            .child(flist)
    } else {
        row()
            .w_full()
            .justify_between()
            .items_center()
            .pt(4.0)
            .child(text("Smart Object").font(TY_TINY).color(t.text_muted))
            .child(chip("so-convert", "Convert to Smart", false, t).on_press(|st: &mut AppState| st.dispatch("layer.smartObjects.convertToSmartObject", json!({}))))
    }
}

/// Embedded .aco Swatches library inside Color panel.
pub fn swatches_section(s: &AppState, t: &StudioTheme) -> El {
    let mut grid = row().w_full().flex_wrap().gap(3.0);
    for (i, (nm, col_val)) in s.session().swatches.iter().enumerate() {
        let c = *col_val;
        grid = grid.child(
            el().key(format!("aco-{i}"))
                .size(18.0, 18.0)
                .radius(3.0)
                .fill(rgb_c(c))
                .border(1.0, t.border_strong)
                .help(nm.clone())
                .hit()
                .on_press(move |st: &mut AppState| {
                    st.set_active_color(c);
                    st.hex_edit = rune::TextEdit::new(format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b));
                }),
        );
    }
    col()
        .w_full()
        .gap(4.0)
        .child(el().w_full().h(1.0).fill(t.border))
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(text(format!("Swatches (.aco · {})", s.session().swatches.len())).font(TY_TINY).color(t.accent))
                .child(
                    row()
                        .gap(3.0)
                        .child(chip("aco-add", "+ FG", false, t).on_press(|st: &mut AppState| st.dispatch("presets.addSwatch", json!({}))))
                        .child(chip("aco-exp", "Save", false, t).on_press(|st: &mut AppState| st.dispatch("presets.exportAco", json!({"path": "/tmp/rattlecraft.aco"})))),
                ),
        )
        .child(grid)
}

/// Interactive Curves Spline Graph Modal (256x256 spline curve + channel switcher + draggable/click points + presets).
pub fn curves_modal_card(s: &AppState, t: &StudioTheme) -> El {
    let ch = s.curves_ch.min(3);
    let pts = &s.session().curves_pts[ch];
    let lut = build_curves_lut(pts);
    let size = 256.0f32;
    let curve_color = match ch {
        1 => rgba(248, 113, 113, 1.0),
        2 => rgba(74, 222, 128, 1.0),
        3 => rgba(96, 165, 250, 1.0),
        _ => Color::WHITE,
    };

    let mut graph = el()
        .key("curves-graph")
        .size(size, size)
        .radius(4.0)
        .fill(t.histogram_bg)
        .border(1.0, t.border_strong)
        .hit()
        .on_drag(move |st: &mut AppState, d: &mut rune::Drag, _| {
            let x = d.x.round().clamp(0.0, 255.0) as u8;
            let y = (255.0 - d.y).round().clamp(0.0, 255.0) as u8;
            let c = st.curves_ch.min(3);
            match d.phase {
                rune::Phase::Down => {
                    let pts = &mut st.session_mut().curves_pts[c];
                    if let Some((idx, _)) = pts.iter().enumerate().find(|&(_, &(px, py))| (px as i32 - x as i32).abs() <= 10 && (py as i32 - y as i32).abs() <= 10) {
                        st.curves_drag_idx = Some(idx);
                    } else {
                        pts.push((x, y));
                        pts.sort_by_key(|k| k.0);
                        st.curves_drag_idx = pts.iter().position(|&k| k == (x, y));
                        st.preview_curves_spline();
                    }
                }
                rune::Phase::Move => {
                    if let Some(idx) = st.curves_drag_idx {
                        let len = st.session().curves_pts[c].len();
                        if idx < len {
                            let nx = if idx == 0 { 0 } else if idx + 1 == len { 255 } else { x };
                            st.session_mut().curves_pts[c][idx] = (nx, y);
                            st.preview_curves_spline();
                        }
                    }
                }
                rune::Phase::Up => {
                    st.curves_drag_idx = None;
                }
            }
        });

    // Subtle 4×4 grid lines + diagonal reference
    for i in 1..4 {
        let off = i as f32 * 64.0;
        graph = graph
            .child(el().w(size).h(1.0).fill(rgba(255, 255, 255, 0.08)).absolute(0.0, off).inert())
            .child(el().w(1.0).h(size).fill(rgba(255, 255, 255, 0.08)).absolute(off, 0.0).inert());
    }
    for i in (0..256).step_by(8) {
        let xf = i as f32;
        graph = graph.child(el().size(2.0, 2.0).fill(rgba(255, 255, 255, 0.16)).absolute(xf, 254.0 - xf).inert());
    }
    // Live spline curve plotted at 4px spacing
    for x in (0..256).step_by(3) {
        let y = lut[x] as f32;
        graph = graph.child(el().size(3.0, 3.0).radius(1.5).fill(curve_color).absolute(x as f32 - 1.0, 254.0 - y).inert());
    }
    // Draggable control point handles
    for (i, &(px, py)) in pts.iter().enumerate() {
        graph = graph.child(
            el().key(format!("cv-pt-{i}"))
                .size(9.0, 9.0)
                .radius(4.5)
                .fill(t.accent)
                .border(1.5, Color::WHITE)
                .absolute(px as f32 - 4.5, (255.0 - py as f32) - 4.5)
                .inert(),
        );
    }

    let ch_row = row()
        .gap(4.0)
        .child(chip("cv-ch-0", "RGB", ch == 0, t).on_press(|st: &mut AppState| st.curves_ch = 0))
        .child(chip("cv-ch-1", "R", ch == 1, t).on_press(|st: &mut AppState| st.curves_ch = 1))
        .child(chip("cv-ch-2", "G", ch == 2, t).on_press(|st: &mut AppState| st.curves_ch = 2))
        .child(chip("cv-ch-3", "B", ch == 3, t).on_press(|st: &mut AppState| st.curves_ch = 3));
    let presets = row()
        .gap(4.0)
        .child(chip("cv-lin", "Linear", false, t).on_press(|st: &mut AppState| { let c = st.curves_ch.min(3); st.session_mut().curves_pts[c] = vec![(0, 0), (255, 255)]; st.preview_curves_spline(); }))
        .child(chip("cv-scurve", "S-Curve", false, t).on_press(|st: &mut AppState| { let c = st.curves_ch.min(3); st.session_mut().curves_pts[c] = vec![(0, 0), (64, 46), (192, 212), (255, 255)]; st.preview_curves_spline(); }))
        .child(chip("cv-fade", "Matte Fade", false, t).on_press(|st: &mut AppState| { let c = st.curves_ch.min(3); st.session_mut().curves_pts[c] = vec![(0, 28), (128, 134), (255, 232)]; st.preview_curves_spline(); }));

    col()
        .w(320.0)
        .padding(18.0)
        .gap(10.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(row().w_full().justify_between().items_center().child(text("Curves Spline Editor").font(TY_TITLE).color(t.text)).child(text("Live Preview").font(TY_TINY).color(t.success)))
        .child(ch_row)
        .child(row().w_full().center().child(graph))
        .child(presets)
        .child(text("Click graph to add control point · Drag to sculpt tone").font(TY_TINY).color(t.text_muted))
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("cv-cancel", "Cancel", t).on_press(|st: &mut AppState| st.cancel_curves_spline()))
                .child(btn_primary("cv-ok", "Apply Curves", t).on_press(|st: &mut AppState| st.commit_curves_spline())),
        )
}

/// Print / PDF 1.4 export modal with paper presets, orientation, scale, DPI, crop marks, and live page preview.
pub fn print_modal_card(s: &AppState, t: &StudioTheme, kit: &Kit) -> El {
    let cfg = &s.session().print_settings;
    let papers = [
        ("Letter", 612.0, 792.0),
        ("A4", 595.0, 842.0),
        ("A3", 842.0, 1191.0),
    ];
    let mut pr = row().gap(4.0);
    for (nm, pw, ph) in papers {
        pr = pr.child(chip(&format!("pr-{nm}"), nm, cfg.paper_name == nm, t).on_press(move |st: &mut AppState| {
            let ps = &mut st.session_mut().print_settings;
            ps.paper_name = nm.into(); ps.page_w_pt = pw; ps.page_h_pt = ph;
        }));
    }
    let (pw, ph) = if cfg.landscape { (140.0, 100.0) } else { (100.0, 140.0) };
    let sc = (cfg.scale_pct.clamp(10, 100) as f32) / 100.0;
    let preview = row().w_full().h(156.0).radius(6.0).center().fill(t.histogram_bg).border(1.0, t.border).child(
        el().size(pw, ph).fill(Color::WHITE).border(1.0, t.border_strong).child(
            el().size((pw - 18.0) * sc, (ph - 18.0) * sc)
                .fill(t.accent)
                .absolute((pw - (pw - 18.0) * sc) * 0.5, (ph - (ph - 18.0) * sc) * 0.5),
        ),
    );
    col()
        .w(420.0)
        .padding(18.0)
        .gap(10.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(text("Print / Export PDF 1.4").font(TY_TITLE).color(t.text))
        .child(preview)
        .child(pr)
        .child(
            row()
                .gap(4.0)
                .child(chip("pr-orient", if cfg.landscape { "Landscape" } else { "Portrait" }, cfg.landscape, t).on_press(|st: &mut AppState| st.session_mut().print_settings.landscape = !st.session().print_settings.landscape))
                .child(chip("pr-marks", if cfg.crop_marks { "Crop Marks: ON" } else { "Crop Marks: OFF" }, cfg.crop_marks, t).on_press(|st: &mut AppState| st.session_mut().print_settings.crop_marks = !st.session().print_settings.crop_marks)),
        )
        .child(mini_step("pr-sc", "Scale %", format!("{}%", cfg.scale_pct), t, |st| st.session_mut().print_settings.scale_pct = st.session().print_settings.scale_pct.saturating_sub(10).max(20), |st| st.session_mut().print_settings.scale_pct = (st.session().print_settings.scale_pct + 10).min(100)))
        .child(mini_step("pr-dpi", "DPI", format!("{}", cfg.dpi), t, |st| st.session_mut().print_settings.dpi = st.session().print_settings.dpi.saturating_sub(75).max(72), |st| st.session_mut().print_settings.dpi = (st.session().print_settings.dpi + 75).min(600)))
        .child(TextInput::new(&s.print_path_edit).placeholder("/tmp/print.pdf").on_edit(|st: &mut AppState| &mut st.print_path_edit).build(kit).key("print-path-input"))
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("pr-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("pr-ok", "Export Print PDF", t).on_press(|st: &mut AppState| st.execute_print_pdf())),
        )
}

/// RAW / DNG / RCRAW RGGB Bayer develop modal.
pub fn raw_modal_card(s: &AppState, t: &StudioTheme, kit: &Kit) -> El {
    col()
        .w(420.0)
        .padding(18.0)
        .gap(10.0)
        .radius(12.0)
        .fill(t.panel_bg)
        .border(1.0, t.border_strong)
        .shadow(22.0, 48.0, t.shadow)
        .hit()
        .on_press(|_: &mut AppState| {})
        .child(text("Open RAW / DNG (RGGB Bayer Demosaic)").font(TY_TITLE).color(t.text))
        .child(TextInput::new(&s.raw_path_edit).placeholder("/path/to/photo.dng or .raw").on_edit(|st: &mut AppState| &mut st.raw_path_edit).build(kit).key("raw-path-input"))
        .child(mini_step("raw-ev", "Exposure (EV)", format!("{:+.1}", s.raw_ev_tenths as f32 / 10.0), t, |st| st.raw_ev_tenths = (st.raw_ev_tenths - 2).max(-40), |st| st.raw_ev_tenths = (st.raw_ev_tenths + 2).min(40)))
        .child(mini_step("raw-wb", "White Balance", format!("{:+.1}", s.raw_warmth_tenths as f32 / 10.0), t, |st| st.raw_warmth_tenths = (st.raw_warmth_tenths - 2).max(-20), |st| st.raw_warmth_tenths = (st.raw_warmth_tenths + 2).min(20)))
        .child(
            row()
                .w_full()
                .justify_end()
                .gap(8.0)
                .child(btn_ghost("raw-cancel", "Cancel", t).on_press(|st: &mut AppState| st.modal = None))
                .child(btn_primary("raw-ok", "Develop RAW", t).on_press(|st: &mut AppState| st.execute_open_raw())),
        )
}

#[allow(dead_code)]
pub fn modal_is_pro(m: Option<ActiveModal>) -> bool {
    matches!(m, Some(ActiveModal::Curves | ActiveModal::Print | ActiveModal::RawOpen))
}
