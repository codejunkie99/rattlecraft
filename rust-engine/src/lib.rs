//! RattleCraft Engine — single-source-of-truth Anthropic Rattle core (`rt_core`)
//! paired with clean-room layered PSD/ORA I/O, flat image codecs, TrueType type
//! layer rasterization, studio session, command registry, and MCP server.

#![forbid(unsafe_code)]

pub mod codecs_io;
pub mod color_modes;
pub mod formats_pro;
pub mod mcp;
pub mod pro_tools;
pub mod psd;
pub mod rt_core;
pub mod session;
pub mod studio_fx;
pub mod studio_pro2;
pub mod text_engine;
pub mod tools_ext;

pub use rt_core::*;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rt_core_and_rcraft_roundtrip() {
        let doc = rt_core::doc::Document::new(64, 48, rt_core::color::Rgba8::new(20, 30, 50, 255));
        let mut hist = rt_core::engine::HistoryStack::new(doc, 16);
        assert!(hist.dispatch(rt_core::engine::CommandOp::NewLayer));
        assert_eq!(hist.doc.layers.len(), 2);
        assert!(hist.dispatch(rt_core::engine::CommandOp::GaussianBlur { radius: 2 }));
        assert!(hist.dispatch(rt_core::engine::CommandOp::InvertColors));
        assert!(hist.dispatch(rt_core::engine::CommandOp::Undo));
        let flat = rt_core::compose::composite_document(&hist.doc);
        let h = rt_core::algo::compute_histogram(&flat);
        assert_eq!(h.total_pixels, 64 * 48);
        let bin = rt_core::format::encode_rcraft(&hist.doc);
        let rt = rt_core::format::decode_rcraft(&bin).expect("rcraft decode");
        assert_eq!(rt.layers.len(), 2);
        let png = rt_core::format::encode_png_rgba(&flat);
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    }

    #[test]
    fn psd_layered_roundtrip() {
        let mut s = session::StudioSession::new_blank("test.psd", 96, 64, rt_core::color::Rgba8::new(15, 25, 45, 255));
        s.dispatch("layer.new.layer", &json!({"name": "Overlay"})).unwrap();
        s.dispatch("edit.fill", &json!({})).unwrap();
        s.dispatch("layer.setOpacity", &json!({"opacity": 180})).unwrap();
        s.dispatch("layer.setBlendMode", &json!({"mode": 4})).unwrap(); // Multiply
        let bytes = psd::encode_psd(&s.doc);
        assert_eq!(&bytes[0..4], b"8BPS");
        let decoded = psd::decode_psd(&bytes).expect("PSD decode");
        assert_eq!(decoded.w, 96);
        assert_eq!(decoded.h, 64);
        assert_eq!(decoded.layers.len(), 2);
        assert_eq!(decoded.layers[1].opacity, 180);
    }

    #[test]
    fn all_flat_formats_encode_and_decode() {
        let s = session::StudioSession::new_blank("fmt", 32, 24, rt_core::color::Rgba8::new(80, 140, 220, 255));
        for fmt in [
            codecs_io::ExportFormat::Rcraft,
            codecs_io::ExportFormat::Psd,
            codecs_io::ExportFormat::Png,
            codecs_io::ExportFormat::Jpeg,
            codecs_io::ExportFormat::Webp,
            codecs_io::ExportFormat::Bmp,
            codecs_io::ExportFormat::Tga,
            codecs_io::ExportFormat::Tiff,
            codecs_io::ExportFormat::Qoi,
            codecs_io::ExportFormat::Ppm,
        ] {
            let bytes = codecs_io::save_document_bytes(&s.doc, fmt, 90, 100).expect(fmt.label());
            assert!(bytes.len() > 20, "{} should produce bytes", fmt.label());
            let loaded = codecs_io::open_document_bytes(&bytes, &format!("x.{}", fmt.ext())).expect(fmt.label());
            assert_eq!(loaded.w, 32, "{} width mismatch", fmt.label());
            assert_eq!(loaded.h, 24, "{} height mismatch", fmt.label());
        }
    }

    #[test]
    fn showcase_and_command_pipeline() {
        let mut s = session::StudioSession::new_showcase_doc();
        assert!(s.doc.layers.len() >= 8);
        s.dispatch("select.ellipse", &json!({"x": 100, "y": 100, "w": 300, "h": 200})).unwrap();
        assert!(s.doc.has_selection);
        s.dispatch("filter.blur.gaussianBlur", &json!({"radius": 2})).unwrap();
        s.dispatch("image.adjustments.invert", &json!({})).unwrap();
        s.dispatch("edit.undo", &json!({})).unwrap();
        assert!(s.can_redo());
        s.dispatch("edit.redo", &json!({})).unwrap();
        let flat = s.composite_rgba();
        assert_eq!(flat.w, 960);
        assert_eq!(flat.h, 600);
    }

    #[test]
    fn pro_tools_bezier_curves_and_transform() {
        let mut s = session::StudioSession::new_blank("pro", 64, 64, rt_core::color::Rgba8::new(40, 60, 120, 255));
        s.spot_heal(32, 32, 6);
        s.healing_brush(20, 20, 10, 10, 6);
        s.red_eye(32, 32, 8);
        s.mixer_stroke(8.0, 8.0, 48.0, 48.0, 6);
        s.art_history_stroke_seg(10.0, 32.0, 50.0, 32.0, 5, 99);
        s.color_replace_stroke(32, 32, 8, 40);
        let _ = s.magnetic_snap(30.0, 30.0);
        s.dynamic_brush_stroke(4.0, 4.0, 60.0, 60.0, 4, 50, 200, 77);
        s.dispatch("select.rect", &json!({"x": 10, "y": 10, "w": 20, "h": 20})).unwrap();
        s.patch_active_selection(15, 10);

        let lut = pro_tools::build_curves_lut(&[(0, 0), (64, 48), (192, 210), (255, 255)]);
        assert_eq!(lut[0], 0);
        assert_eq!(lut[255], 255);
        assert!(lut[192] >= 205);
        s.dispatch("image.adjustments.curvesSpline", &json!({})).unwrap();

        let vp = pro_tools::VectorPath {
            name: "Curve".into(),
            closed: true,
            nodes: vec![
                pro_tools::BezierNode::smooth(10.0, 10.0, 8.0, 0.0),
                pro_tools::BezierNode::smooth(50.0, 10.0, 0.0, 8.0),
                pro_tools::BezierNode::smooth(30.0, 50.0, -8.0, 0.0),
            ],
        };
        assert!(vp.flatten(12).len() >= 36);
        s.paths.push(vp);
        s.active_path_idx = 0;
        s.dispatch("paths.stroke", &json!({"radius": 2})).unwrap();
        s.dispatch("paths.fill", &json!({})).unwrap();
        s.dispatch("paths.makeSelection", &json!({})).unwrap();
        assert!(s.doc.has_selection);

        s.dispatch("edit.freeTransform", &json!({"rotateDeg": 15.0, "scaleX": 1.1, "scaleY": 0.9})).unwrap();
    }

    #[test]
    fn color_modes_smart_objects_and_variables() {
        let mut s = session::StudioSession::new_showcase_doc();
        // Roundtrip CIE Lab & CMYK math
        let px = rt_core::color::Rgba8::new(120, 180, 240, 255);
        let cmyk = color_modes::rgb_to_cmyk(px);
        let back_c = color_modes::cmyk_to_rgb(cmyk[0], cmyk[1], cmyk[2], cmyk[3], 255);
        assert!((back_c.r as i32 - px.r as i32).abs() <= 2);
        let lab = color_modes::rgb_to_lab(px);
        let back_l = color_modes::lab_to_rgb(lab[0], lab[1], lab[2], 255);
        assert!((back_l.g as i32 - px.g as i32).abs() <= 2);

        // Mode & depth switching
        s.dispatch("image.mode.cmyk", &json!({})).unwrap();
        s.dispatch("image.mode.lab", &json!({})).unwrap();
        s.dispatch("image.mode.indexed", &json!({})).unwrap();
        assert!(!s.indexed_palette.is_empty());
        s.dispatch("image.mode.grayscale", &json!({})).unwrap();
        s.dispatch("image.mode.bitmap", &json!({})).unwrap();
        s.dispatch("image.mode.rgb", &json!({})).unwrap();
        s.dispatch("image.mode.16BitsPerChannel", &json!({})).unwrap();
        s.dispatch("image.mode.32BitsPerChannel", &json!({})).unwrap();
        assert!(!s.hdr_buffers.is_empty());

        // Smart Object + non-destructive Smart Filters
        s.dispatch("layer.smartObjects.convertToSmartObject", &json!({})).unwrap();
        assert_eq!(s.doc.layers[s.active_layer_idx()].kind, rt_core::doc::LayerKind::SmartObject);
        s.dispatch("layer.smartObjects.addFilter", &json!({"filter": "gaussianBlur", "param": 3})).unwrap();
        s.dispatch("layer.smartObjects.toggleFilter", &json!({"index": 0})).unwrap();
        s.dispatch("layer.smartObjects.removeFilter", &json!({"index": 0})).unwrap();
        s.dispatch("layer.smartObjects.rasterize", &json!({})).unwrap();

        // Data Sets
        s.dispatch("image.variables.applyDataSet", &json!({"index": 1})).unwrap();
        assert_eq!(s.type_specs.get(&7).unwrap().text, "RATTLE 1.0");
    }

    #[test]
    fn presets_raw_pdf_plugins_and_all_commands() {
        // .aco / .grd / .pat / .abr roundtrips
        let sw = formats_pro::default_swatches();
        let aco = formats_pro::encode_aco(&sw);
        let sw2 = formats_pro::decode_aco(&aco).expect("aco decode");
        assert_eq!(sw2.len(), sw.len());
        assert_eq!(sw2[0].0, sw[0].0);

        let grd = formats_pro::default_gradients()[0].clone();
        let gb = formats_pro::encode_grd_preset(&grd);
        assert_eq!(formats_pro::decode_grd_preset(&gb).unwrap().name, grd.name);

        let pat = formats_pro::default_patterns()[0].clone();
        let pb = formats_pro::encode_pat_preset(&pat);
        assert_eq!(formats_pro::decode_pat_preset(&pb).unwrap().w, pat.w);

        let br = formats_pro::default_brushes();
        let ab = formats_pro::encode_abr(&br);
        assert_eq!(formats_pro::decode_abr(&ab).unwrap().len(), br.len());

        // RCRAW RGGB Bayer demosaic
        let mut raw = b"RCRAW".to_vec();
        raw.extend_from_slice(&8u32.to_le_bytes());
        raw.extend_from_slice(&8u32.to_le_bytes());
        for y in 0..8u16 {
            for x in 0..8u16 {
                raw.extend_from_slice(&(16000u16 + (x + y) * 2000).to_le_bytes());
            }
        }
        let decoded = formats_pro::decode_raw_bytes(&raw, 0.2, 0.1).expect("raw decode");
        assert_eq!((decoded.w, decoded.h), (8, 8));

        // PDF 1.4 Print export
        let s = session::StudioSession::new_blank("print", 32, 24, rt_core::color::Rgba8::new(30, 80, 160, 255));
        let pdf = formats_pro::export_print_pdf(&s.composite_rgba(), &formats_pro::PrintSettings::default()).expect("pdf");
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(pdf.windows(5).any(|w| w == b"%%EOF"));

        // Plugins
        let mut s2 = session::StudioSession::new_blank("plug", 32, 24, rt_core::color::Rgba8::new(90, 120, 180, 255));
        for cid in ["filter.plugin.ortonGlow", "filter.plugin.filmGrain", "filter.plugin.tealOrange", "filter.plugin.duotone", "filter.plugin.edgeSketch"] {
            s2.dispatch(cid, &json!({})).unwrap();
        }
        assert!(session::COMMAND_CATALOG.len() >= 178);
    }

    #[test]
    fn studio_v2_engines_and_actions_roundtrip() {
        let mut s = session::StudioSession::new_blank("v2", 64, 48, rt_core::color::Rgba8::new(40, 120, 200, 255));
        // Paint a high-contrast spot in the center and remove it with Content-Aware Fill
        s.doc.layers[0].pixels.set_pixel(32, 24, rt_core::color::Rgba8::new(255, 20, 20, 255));
        s.dispatch("select.rect", &json!({"x": 28, "y": 20, "w": 8, "h": 8})).unwrap();
        s.dispatch("edit.contentAwareFill", &json!({"apply": true, "mode": "diffusion", "grain": 0})).unwrap();
        let healed = s.doc.layers[0].pixels.get_pixel(32, 24);
        assert!(healed.r < 120 && healed.b > 140, "expected blue surround fill, got {:?}", healed);

        // Perspective Warp homography & Puppet Warp
        s.dispatch("edit.perspectiveWarp", &json!({"corners": [[0.15, 0.05], [0.85, 0.05], [0.95, 0.95], [0.05, 0.95]]})).unwrap();
        let pins = vec![
            studio_pro2::PuppetPin { rest_x: 0.2, rest_y: 0.8, cur_x: 0.2, cur_y: 0.8, locked: true },
            studio_pro2::PuppetPin { rest_x: 0.8, rest_y: 0.8, cur_x: 0.8, cur_y: 0.8, locked: true },
            studio_pro2::PuppetPin { rest_x: 0.5, rest_y: 0.3, cur_x: 0.6, cur_y: 0.2, locked: false },
        ];
        let warped = studio_pro2::apply_puppet_warp(&s.doc.layers[0].pixels, &pins, studio_pro2::PuppetRigidity::Normal);
        assert_eq!((warped.w, warped.h), (64, 48));

        // Camera Raw, Gradient Map, Selective Color 9-range, Shadows/Highlights, Tilt-Shift, CA, Halftone
        s.dispatch("filter.cameraRaw", &json!({"preset": "Golden Hour"})).unwrap();
        let gm = studio_pro2::apply_gradient_map_stops(&s.doc.layers[0].pixels, &studio_pro2::gradient_map_palettes()[0].stops);
        assert_eq!((gm.w, gm.h), (64, 48));
        let mut sc = studio_pro2::SelectiveColorState::default();
        sc.ranges[4] = [30, -20, -10, 10];
        let sc_out = studio_pro2::apply_selective_color_9(&s.doc.layers[0].pixels, &sc);
        assert_eq!((sc_out.w, sc_out.h), (64, 48));
        s.dispatch("image.adjustments.shadowsHighlights", &json!({"shadows": 30, "highlights": 20})).unwrap();
        s.dispatch("filter.blur.tiltShift", &json!({"focus": 50, "band": 20, "radius": 3})).unwrap();
        s.dispatch("filter.lens.chromaticAberration", &json!({"strength": 3.0})).unwrap();
        s.dispatch("filter.stylize.halftone", &json!({"cell": 6})).unwrap();

        // Actions CRUD & JSON save/load
        let path = "/tmp/rc_test_actions.json";
        s.dispatch("actions.new", &json!({"name": "Test Macro"})).unwrap();
        s.dispatch("actions.addStep", &json!({"command": "image.autoTone"})).unwrap();
        s.dispatch("actions.play", &json!({})).unwrap();
        s.dispatch("actions.exportJson", &json!({"path": path})).unwrap();
        let n_before = s.action_sets.len();
        s.dispatch("actions.delete", &json!({})).unwrap();
        assert_eq!(s.action_sets.len(), n_before - 1);
        s.dispatch("actions.importJson", &json!({"path": path})).unwrap();
        assert_eq!(s.action_sets.len(), n_before);
        let _ = std::fs::remove_file(path);
    }
}
