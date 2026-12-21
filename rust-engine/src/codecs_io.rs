//! Unified file format I/O dispatcher for RattleCraft:
//! - Native layered `.rcraft` (`RCRF` v1) — powered directly by Rattle `rt_core::format`
//! - Layered Adobe Photoshop `.psd` (`8BPS` v1, PackBits RLE) — clean-room `crate::psd`
//! - Flat raster formats via pure-Rust `image` crate:
//!   PNG, JPEG, WebP, BMP, TGA, GIF, TIFF, ICO, QOI, PNM/PPM, HDR

use std::fs;
use std::path::Path;

use image::{DynamicImage, ImageFormat, RgbaImage};

use crate::psd::{decode_psd, encode_psd};
use crate::rt_core::color::Rgba8;
use crate::rt_core::compose::composite_document;
use crate::rt_core::doc::Document;
use crate::rt_core::format::{decode_rcraft, encode_png_rgba, encode_rcraft};
use crate::rt_core::raster::Surface;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Rcraft,
    Psd,
    Png,
    Jpeg,
    Webp,
    Bmp,
    Tga,
    Tiff,
    Qoi,
    Ppm,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 10] = [
        ExportFormat::Rcraft,
        ExportFormat::Psd,
        ExportFormat::Png,
        ExportFormat::Jpeg,
        ExportFormat::Webp,
        ExportFormat::Bmp,
        ExportFormat::Tga,
        ExportFormat::Tiff,
        ExportFormat::Qoi,
        ExportFormat::Ppm,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Rcraft => "RattleCraft (.rcraft)",
            ExportFormat::Psd => "Photoshop (.psd)",
            ExportFormat::Png => "PNG (.png)",
            ExportFormat::Jpeg => "JPEG (.jpg)",
            ExportFormat::Webp => "WebP (.webp)",
            ExportFormat::Bmp => "BMP (.bmp)",
            ExportFormat::Tga => "TGA (.tga)",
            ExportFormat::Tiff => "TIFF (.tiff)",
            ExportFormat::Qoi => "QOI (.qoi)",
            ExportFormat::Ppm => "PPM (.ppm)",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            ExportFormat::Rcraft => "rcraft",
            ExportFormat::Psd => "psd",
            ExportFormat::Png => "png",
            ExportFormat::Jpeg => "jpg",
            ExportFormat::Webp => "webp",
            ExportFormat::Bmp => "bmp",
            ExportFormat::Tga => "tga",
            ExportFormat::Tiff => "tiff",
            ExportFormat::Qoi => "qoi",
            ExportFormat::Ppm => "ppm",
        }
    }

    pub fn from_path(path: &Path) -> ExportFormat {
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
        match ext.as_str() {
            "rcraft" | "rcrf" => ExportFormat::Rcraft,
            "psd" => ExportFormat::Psd,
            "jpg" | "jpeg" => ExportFormat::Jpeg,
            "webp" => ExportFormat::Webp,
            "bmp" => ExportFormat::Bmp,
            "tga" => ExportFormat::Tga,
            "tif" | "tiff" => ExportFormat::Tiff,
            "qoi" => ExportFormat::Qoi,
            "ppm" | "pnm" => ExportFormat::Ppm,
            _ => ExportFormat::Png,
        }
    }
}

pub fn open_document_bytes(bytes: &[u8], hint_name: &str) -> Result<Document, String> {
    let lower = hint_name.to_ascii_lowercase();
    if bytes.starts_with(b"RCRF") || lower.ends_with(".rcraft") {
        return decode_rcraft(bytes).ok_or_else(|| "Failed to decode .rcraft document".into());
    }
    if bytes.starts_with(b"8BPS") || lower.ends_with(".psd") {
        return decode_psd(bytes);
    }
    let dyn_img = if lower.ends_with(".tga") {
        image::load_from_memory_with_format(bytes, ImageFormat::Tga)
    } else if lower.ends_with(".ppm") || lower.ends_with(".pnm") {
        image::load_from_memory_with_format(bytes, ImageFormat::Pnm)
    } else if lower.ends_with(".hdr") {
        image::load_from_memory_with_format(bytes, ImageFormat::Hdr)
    } else {
        image::load_from_memory(bytes)
    }
    .map_err(|e| format!("Failed to decode image ({hint_name}): {e}"))?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut doc = Document::new(w.max(1), h.max(1), Rgba8::transparent());
    let mut surf = Surface::blank(w.max(1), h.max(1));
    surf.data.copy_from_slice(rgba.as_raw());
    doc.layers[0].pixels = surf;
    doc.layers[0].name = b"Background".to_vec();
    Ok(doc)
}

pub fn open_document_file(path: &Path) -> Result<Document, String> {
    let bytes = if crate::studio5::clock::IN_BROWSER { crate::studio5::memory_files::read(path) } else { fs::read(path).map_err(|e| format!("Cannot read {}: {e}", path.display())) }?;
    let hint = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    open_document_bytes(&bytes, hint)
}

pub fn encode_surface_format(surf: &Surface, fmt: ExportFormat, quality: u8) -> Result<Vec<u8>, String> {
    let w = surf.w;
    let h = surf.h;
    if fmt == ExportFormat::Png {
        let mut cursor = std::io::Cursor::new(Vec::new());
        let img = RgbaImage::from_raw(w, h, surf.data.clone())
            .ok_or("Invalid RGBA surface dimensions")?;
        DynamicImage::ImageRgba8(img)
            .write_to(&mut cursor, ImageFormat::Png)
            .or_else(|_| {
                let fallback = encode_png_rgba(surf);
                cursor.get_mut().clear();
                cursor.get_mut().extend_from_slice(&fallback);
                Ok::<(), image::ImageError>(())
            })
            .map_err(|e| format!("PNG encode failed: {e}"))?;
        return Ok(cursor.into_inner());
    }
    let img = RgbaImage::from_raw(w, h, surf.data.clone())
        .ok_or("Invalid RGBA surface dimensions")?;
    let mut out = std::io::Cursor::new(Vec::new());
    match fmt {
        ExportFormat::Jpeg => {
            let rgb = DynamicImage::ImageRgba8(img).to_rgb8();
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
            enc.encode_image(&rgb).map_err(|e| format!("JPEG encode failed: {e}"))?;
        }
        ExportFormat::Webp => {
            DynamicImage::ImageRgba8(img)
                .write_to(&mut out, ImageFormat::WebP)
                .map_err(|e| format!("WebP encode failed: {e}"))?;
        }
        ExportFormat::Bmp => {
            DynamicImage::ImageRgba8(img)
                .write_to(&mut out, ImageFormat::Bmp)
                .map_err(|e| format!("BMP encode failed: {e}"))?;
        }
        ExportFormat::Tga => {
            DynamicImage::ImageRgba8(img)
                .write_to(&mut out, ImageFormat::Tga)
                .map_err(|e| format!("TGA encode failed: {e}"))?;
        }
        ExportFormat::Tiff => {
            DynamicImage::ImageRgba8(img)
                .write_to(&mut out, ImageFormat::Tiff)
                .map_err(|e| format!("TIFF encode failed: {e}"))?;
        }
        ExportFormat::Qoi => {
            DynamicImage::ImageRgba8(img)
                .write_to(&mut out, ImageFormat::Qoi)
                .map_err(|e| format!("QOI encode failed: {e}"))?;
        }
        ExportFormat::Ppm => {
            DynamicImage::ImageRgba8(img)
                .to_rgb8()
                .write_to(&mut out, ImageFormat::Pnm)
                .map_err(|e| format!("PPM encode failed: {e}"))?;
        }
        _ => return Err("Expected flat image format".into()),
    }
    Ok(out.into_inner())
}

pub fn save_document_bytes(doc: &Document, fmt: ExportFormat, quality: u8, scale_pct: u32) -> Result<Vec<u8>, String> {
    match fmt {
        ExportFormat::Rcraft => Ok(encode_rcraft(doc)),
        ExportFormat::Psd => Ok(encode_psd(doc)),
        flat_fmt => {
            let mut flat = composite_document(doc);
            if scale_pct != 100 && scale_pct >= 10 && scale_pct <= 400 {
                let nw = ((flat.w as u64 * scale_pct as u64) / 100).max(1) as u32;
                let nh = ((flat.h as u64 * scale_pct as u64) / 100).max(1) as u32;
                flat = crate::studio5::transform::resample::resize_surface(&flat, nw, nh, &Default::default())?;
            }
            encode_surface_format(&flat, flat_fmt, quality)
        }
    }
}

pub fn save_document_file(doc: &Document, path: &Path, quality: u8) -> Result<usize, String> {
    let fmt = ExportFormat::from_path(path);
    let bytes = save_document_bytes(doc, fmt, quality, 100)?;
    if crate::studio5::clock::IN_BROWSER {
        crate::studio5::memory_files::write(path, &bytes)?;
        return Ok(bytes.len());
    }
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("Cannot create dir {}: {e}", parent.display()))?;
        }
    }
    fs::write(path, &bytes).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
    Ok(bytes.len())
}
