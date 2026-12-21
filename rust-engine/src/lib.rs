//! RattleCraft Engine — single-source-of-truth Anthropic Rattle core (`rt_core`)
//! paired with clean-room layered PSD/ORA I/O, flat image codecs, TrueType type
//! layer rasterization, studio session, command registry, and MCP server.

#![forbid(unsafe_code)]

pub mod codecs_io;
pub mod mcp;
pub mod psd;
pub mod rt_core;
pub mod session;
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
}
