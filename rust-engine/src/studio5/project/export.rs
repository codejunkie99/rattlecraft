//! Flat image files: scaling, the matte color for formats without transparency, and encoding.

use std::io::{Cursor, Write};

use flate2::Compression;
use flate2::write::ZlibEncoder;
use image::{ImageFormat, RgbImage};
use rayon::prelude::*;
use serde_json::Value;

use super::resample::{Filter, resize};
use crate::codecs_io::{ExportFormat, encode_surface_format};
use crate::rt_core::color::{BitDepth, Rgba8};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::SaveRequest;
use crate::studio5::deep::{Mode, depth_of, mode_of};
use crate::studio5::params::Params;

/// The file extensions that this module encodes.
pub const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "tga", "tif", "tiff", "qoi", "ppm", "pnm", "pdf"];

/// False for formats that cannot store transparency. An export puts the image on the matte
/// color first.
pub fn stores_transparency(ext: &str) -> bool {
    !matches!(ext, "jpg" | "jpeg" | "jpe" | "jfif" | "bmp" | "ppm" | "pnm" | "pdf")
}

/// True if a flat file with this extension and these options keeps each pixel of the document, with its transparency, its
/// color mode and its bit depth. A JPEG file counts too, because the person chooses its small changes with the quality.
pub fn keeps_pixels(session: &StudioSession, ext: &str, params: &Value) -> bool {
    let (modes, bits): (&[Mode], u32) = match ext {
        "tif" | "tiff" => (&[Mode::Rgb, Mode::Gray, Mode::Cmyk, Mode::Lab, Mode::Indexed, Mode::Bitmap], 32),
        "png" => (&[Mode::Rgb, Mode::Gray, Mode::Indexed, Mode::Bitmap], 16),
        "ppm" | "pnm" => (&[Mode::Rgb], 16),
        "jpg" | "jpeg" | "jpe" | "jfif" | "webp" | "bmp" | "tga" | "qoi" | "ora" => (&[Mode::Rgb], 8),
        "gif" => (&[Mode::Indexed], 8),
        _ => return false,
    };
    let depth = match depth_of(session) {
        BitDepth::U8 => 8,
        BitDepth::U16 | BitDepth::F16 => 16,
        BitDepth::F32 => 32,
    };
    let p = Params(params);
    let opaque = || session.doc.layers.iter().all(|l| l.pixels.data.iter().skip(3).step_by(4).all(|a| *a == 255));
    modes.contains(&mode_of(session))
        && depth <= bits
        && p.u32("bits", bits, 0..=64).is_ok_and(|b| depth <= b)
        && p.u32("scale", 100, 1..=1600).is_ok_and(|s| s == 100)
        && (stores_transparency(ext) || opaque())
}

/// The output size of an export. The scale is in percent.
pub fn scaled_size(w: u32, h: u32, percent: u32) -> Result<(u32, u32), String> {
    let scale = |v: u32| ((v as u64 * percent as u64 + 50) / 100).max(1);
    let (sw, sh) = (scale(w), scale(h));
    if sw > MAX_DIM as u64 || sh > MAX_DIM as u64 {
        return Err(format!("The scaled image is {sw} x {sh} pixels. The largest size is {MAX_DIM} x {MAX_DIM}."));
    }
    Ok((sw as u32, sh as u32))
}

/// Puts an image on a color. The result has no transparency.
pub fn on_matte(s: &mut Surface, matte: Rgba8) {
    let matte = [matte.r as u32, matte.g as u32, matte.b as u32];
    s.data.par_chunks_mut(1 << 16).for_each(|part| {
        for px in part.chunks_exact_mut(4).filter(|px| px[3] < 255) {
            let a = px[3] as u32;
            for (c, m) in px.iter_mut().zip(matte) {
                *c = ((*c as u32 * a + m * (255 - a) + 127) / 255) as u8;
            }
            px[3] = 255;
        }
    });
}

/// The flat image of the document for one export: composited, scaled with `scale` and
/// `resampling`, and on the color `matte` when the file format has no transparency. Areas that
/// encode other flat formats can use this function too.
pub fn flat_pixels(session: &StudioSession, request: &SaveRequest) -> Result<Surface, String> {
    let p = Params(request.params);
    let name = p.str_or("resampling", Filter::NAMES[0])?;
    let filter = Filter::from_name(name).ok_or_else(|| format!("`resampling` must be one of {}", Filter::NAMES.join(", ")))?;
    let matte = p.color("matte", Rgba8::white())?;
    let (w, h) = scaled_size(session.doc.w, session.doc.h, request.scale_pct)?;
    let mut flat = session.composite_output();
    if (flat.w, flat.h) != (w, h) {
        flat = resize(&flat, w, h, filter);
    }
    if !stores_transparency(request.ext) {
        on_matte(&mut flat, matte);
    }
    Ok(flat)
}

/// Encodes the flat image. `None` when this module does not know the file extension.
pub fn encode_flat(session: &StudioSession, request: &SaveRequest) -> Option<Result<Vec<u8>, String>> {
    if !EXTENSIONS.contains(&request.ext) {
        return None;
    }
    Some(flat_pixels(session, request).and_then(|flat| match request.ext {
        "pdf" => encode_pdf(&flat, session.doc.ppi as f64 * request.scale_pct as f64 / 100.0),
        "bmp" => encode_bmp(&flat),
        ext => encode_surface_format(&flat, ExportFormat::from_path(format!("x.{ext}").as_ref()), request.quality),
    }))
}

fn rgb(s: &Surface) -> Vec<u8> {
    s.data.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect()
}

/// 24 bits for each pixel. Many programs ignore the alpha channel of a 32-bit file.
fn encode_bmp(s: &Surface) -> Result<Vec<u8>, String> {
    let img = RgbImage::from_raw(s.w, s.h, rgb(s)).ok_or("The image size is not valid")?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Bmp).map_err(|e| format!("Cannot encode the BMP file: {e}"))?;
    Ok(out.into_inner())
}

/// One page with the size of the image at `ppi` pixels per inch, without margins.
fn encode_pdf(s: &Surface, ppi: f64) -> Result<Vec<u8>, String> {
    // A page must be 3 to 14400 points long. Outside this range many viewers show nothing.
    let points = |px: u32, ppi: f64| px as f64 * 72.0 / ppi;
    let longest = s.w.max(s.h);
    let mut ppi = if ppi >= 1.0 { ppi } else { 72.0 };
    if points(longest, ppi) > 14400.0 {
        ppi = longest as f64 * 72.0 / 14400.0;
    }
    let (w, h) = (points(s.w, ppi).max(3.0), points(s.h, ppi).max(3.0));
    let fail = |e: std::io::Error| format!("Cannot encode the PDF file: {e}");
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(&rgb(s)).map_err(fail)?;
    let image = z.finish().map_err(fail)?;
    let content = format!("q {w:.3} 0 0 {h:.3} 0 0 cm /Im0 Do Q");
    let image_dict = format!(
        "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>",
        s.w,
        s.h,
        image.len()
    );
    let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w:.3} {h:.3}] /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>");
    let objects: [(String, Option<&[u8]>); 5] = [
        ("<< /Type /Catalog /Pages 2 0 R >>".into(), None),
        ("<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(), None),
        (page, None),
        (image_dict, Some(&image)),
        (format!("<< /Length {} >>", content.len()), Some(content.as_bytes())),
    ];
    let mut out = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = Vec::new();
    for (i, (dict, stream)) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{dict}\n", i + 1).as_bytes());
        if let Some(data) = stream {
            out.extend_from_slice(b"stream\n");
            out.extend_from_slice(data);
            out.extend_from_slice(b"\nendstream\n");
        }
        out.extend_from_slice(b"endobj\n");
    }
    let start = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for at in &offsets {
        out.extend_from_slice(format!("{at:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n", offsets.len() + 1).as_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codecs_io::open_document_bytes;
    use serde_json::{Value, json};

    /// 40x20 pixels: the left half is transparent red, the right half is opaque blue.
    fn session() -> StudioSession {
        let mut s = StudioSession::new_blank("t", 40, 20, Rgba8::new(255, 0, 0, 0));
        for y in 0..20 {
            for x in 20..40 {
                s.doc.layers[0].pixels.set_pixel(x, y, Rgba8::new(0, 0, 255, 255));
            }
        }
        s
    }

    fn encode(s: &StudioSession, ext: &str, scale_pct: u32, params: Value) -> Result<Vec<u8>, String> {
        encode_flat(s, &SaveRequest { ext, quality: 100, scale_pct, params: &params }).unwrap()
    }

    #[test]
    fn formats_without_transparency_get_the_matte_color() {
        let s = session();
        for ext in ["jpg", "bmp", "ppm"] {
            for (params, want) in [(json!({}), [255, 255, 255]), (json!({"matte": "#204060"}), [32, 64, 96])] {
                let doc = open_document_bytes(&encode(&s, ext, 100, params).unwrap(), &format!("x.{ext}")).unwrap();
                let p = doc.layers[0].pixels.get_pixel(5, 10);
                assert!([p.r, p.g, p.b].iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2) && p.a == 255, "{ext} {p:?}");
                let p = doc.layers[0].pixels.get_pixel(35, 10);
                assert!(p.r < 5 && p.g < 5 && p.b > 250, "{ext} {p:?}");
            }
        }
        for ext in ["png", "tga", "tiff", "webp", "qoi"] {
            let doc = open_document_bytes(&encode(&s, ext, 100, json!({"matte": "#204060"})).unwrap(), &format!("x.{ext}")).unwrap();
            assert_eq!(doc.layers[0].pixels.get_pixel(5, 10).a, 0, "{ext} keeps the transparency");
        }
    }

    #[test]
    fn partial_transparency_mixes_with_the_matte_color() {
        let mut s = Surface::new(1, 1, Rgba8::new(200, 100, 0, 128));
        on_matte(&mut s, Rgba8::white());
        assert_eq!(s.data, [227, 177, 127, 255]);
        let bmp = encode_bmp(&s).unwrap();
        assert_eq!(u16::from_le_bytes([bmp[28], bmp[29]]), 24, "bits for each pixel");
    }

    #[test]
    fn the_scale_gives_a_rounded_size_and_has_a_limit() {
        assert_eq!(scaled_size(1001, 3, 50), Ok((501, 2)));
        assert_eq!(scaled_size(10, 1, 1), Ok((1, 1)));
        assert_eq!(scaled_size(1024, 512, 1600), Ok((16384, 8192)));
        assert!(scaled_size(1025, 512, 1600).unwrap_err().contains("16400 x 8192"));
        let doc = open_document_bytes(&encode(&session(), "png", 250, json!({"resampling": "nearest"})).unwrap(), "x.png").unwrap();
        assert_eq!((doc.w, doc.h), (100, 50));
        assert!(encode(&session(), "png", 100, json!({"resampling": "magic"})).unwrap_err().contains("bicubic"));
        assert!(encode(&session(), "png", 100, json!({"matte": 5})).is_err());
    }

    #[test]
    fn the_pdf_page_has_the_size_of_the_image() {
        let mut s = session();
        s.doc.ppi = 144;
        let pdf = encode(&s, "pdf", 100, json!({})).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("/MediaBox [0 0 20.000 10.000]"), "{text}");
        assert!(text.contains("/Width 40 /Height 20"));
        // Each entry of the cross-reference table points to its object.
        let table = text.rfind("xref\n0 6\n").is_some();
        assert!(table);
        for i in 1..=5 {
            let marker = format!("\n{i} 0 obj\n");
            let at = pdf.windows(marker.len()).position(|w| w == marker.as_bytes()).unwrap() + 1;
            assert!(pdf.windows(18).any(|w| w == format!("{at:010} 00000 n").as_bytes()), "object {i}");
        }
        s.doc.ppi = 0;
        assert!(encode(&s, "pdf", 100, json!({})).is_ok());
    }
}
