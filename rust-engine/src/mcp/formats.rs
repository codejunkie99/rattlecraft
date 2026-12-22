//! The file formats that the engine reads and writes.
//!
//! The base codecs have a fixed list. A Studio v5 area can add a format without a list entry,
//! so this module tries each known file extension with a document of one pixel.

use std::path::Path;
use std::sync::LazyLock;

use serde_json::{Value, json};

use crate::rt_core::color::Rgba8;
use crate::session::StudioSession;
use crate::studio5::{self, SaveRequest};

/// Extensions that the base codecs write. The areas in `studio5` write the others.
const BASE_WRITE: &[&str] = &["rcraft", "rcrf", "psd", "png", "jpg", "jpeg", "webp", "bmp", "tga", "tif", "tiff", "qoi", "ppm", "pnm"];

/// Extensions whose reader looks at the content of the file, so an empty file does not find it.
const READERS: &[&str] = &["gif", "ico", "cur", "icns", "hdr", "exr", "pfm", "pgm", "pbm", "pam", "dds", "pcx", "xpm", "xcf", "kra", "psb", "psd"];

/// Extension, other spelling, name.
const KNOWN: &[(&str, &str, &str)] = &[
    ("rcraft", "rcrf", "RattleCraft document"),
    ("psd", "", "Photoshop document"),
    ("psb", "", "Photoshop large document"),
    ("ora", "", "OpenRaster"),
    ("xcf", "", "GIMP image"),
    ("kra", "", "Krita document"),
    ("png", "", "PNG"),
    ("apng", "", "Animated PNG"),
    ("jpg", "jpeg", "JPEG"),
    ("webp", "", "WebP"),
    ("gif", "", "GIF"),
    ("tiff", "tif", "TIFF"),
    ("bmp", "dib", "Windows bitmap"),
    ("tga", "", "Truevision TGA"),
    ("ico", "", "Windows icon"),
    ("cur", "", "Windows cursor"),
    ("icns", "", "Apple icon"),
    ("qoi", "", "Quite OK Image"),
    ("ppm", "pnm", "Portable pixmap"),
    ("pgm", "", "Portable graymap"),
    ("pbm", "", "Portable bitmap"),
    ("pam", "", "Portable arbitrary map"),
    ("pfm", "", "Portable float map"),
    ("ff", "farbfeld", "Farbfeld"),
    ("hdr", "", "Radiance HDR"),
    ("exr", "", "OpenEXR"),
    ("dng", "", "Digital negative"),
    ("dds", "", "DirectDraw surface"),
    ("ktx", "", "Khronos texture"),
    ("pcx", "", "PC Paintbrush"),
    ("sgi", "", "SGI image"),
    ("ras", "", "Sun raster"),
    ("xbm", "", "X bitmap"),
    ("xpm", "", "X pixmap"),
    ("wbmp", "", "Wireless bitmap"),
    ("jp2", "", "JPEG 2000"),
    ("jxl", "", "JPEG XL"),
    ("avif", "", "AVIF"),
    ("heic", "", "HEIF"),
    ("svg", "", "SVG"),
    ("pdf", "", "PDF"),
    ("eps", "", "Encapsulated PostScript"),
    ("obj", "", "Wavefront 3D model"),
    ("stl", "", "STL 3D model"),
    ("ply", "", "PLY 3D model"),
    ("glb", "gltf", "glTF 3D model"),
    ("avi", "", "AVI video"),
    ("mov", "", "QuickTime video"),
    ("y4m", "", "Raw video"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub extension: &'static str,
    /// Another extension for the same format, or an empty string.
    pub alias: &'static str,
    pub name: &'static str,
    pub read: bool,
    pub write: bool,
}

impl Format {
    pub fn describe(&self) -> Value {
        let mut extensions = vec![self.extension];
        if !self.alias.is_empty() {
            extensions.push(self.alias);
        }
        json!({"extensions": extensions, "name": self.name, "read": self.read, "write": self.write})
    }
}

/// The formats that the engine reads or writes.
pub fn list() -> &'static [Format] {
    static LIST: LazyLock<Vec<Format>> = LazyLock::new(|| {
        let probe = |&(extension, alias, name): &(&'static str, &'static str, &'static str)| {
            let write = can_write(extension);
            let read = can_read(extension, write);
            let alias = if can_write(alias) || can_read(alias, write) { alias } else { "" };
            Format { extension, alias, name, read, write }
        };
        KNOWN.iter().map(probe).filter(|f| f.read || f.write).collect()
    });
    &LIST
}

fn probe_session() -> StudioSession {
    StudioSession::new_blank("probe", 1, 1, Rgba8::white())
}

fn encode(ext: &str) -> Option<Result<Vec<u8>, String>> {
    let params = json!({});
    let request = SaveRequest { ext, quality: 92, scale_pct: 100, params: &params };
    let session = probe_session();
    if BASE_WRITE.contains(&ext) {
        return Some(session.encode_document(&request));
    }
    studio5::save(&session, &request)
}

/// True if the engine has an encoder for this extension. The extension is in lower case.
pub fn can_write(ext: &str) -> bool {
    !ext.is_empty() && (BASE_WRITE.contains(&ext) || matches!(encode(ext), Some(Ok(_))))
}

fn can_read(ext: &str, write: bool) -> bool {
    if ext.is_empty() {
        return false;
    }
    let name = format!("probe.{ext}");
    let own_file = || match encode(ext) {
        Some(Ok(bytes)) => probe_session().open_bytes(&name, &bytes, None).is_ok(),
        _ => false,
    };
    // An area that selects a file by its extension answers with an error for an empty file.
    READERS.contains(&ext) || (write && own_file()) || studio5::open(&mut probe_session(), &name, &[]).is_some()
}

/// Checks the extension of an output path before a command writes the file.
pub fn check_output(path: &Path) -> Result<(), String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
    if can_write(&ext) {
        return Ok(());
    }
    // An area can know the format and explain why it does not write it.
    if let Some(Err(e)) = encode(&ext) {
        return Err(e);
    }
    let known: Vec<&str> = list().iter().filter(|f| f.write).map(|f| f.extension).collect();
    let problem = if ext.is_empty() {
        format!("The output path {} has no file extension", path.display())
    } else {
        format!("The output format `{ext}` is not supported")
    };
    Err(format!("{problem}. Supported: {}", known.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_has_the_base_formats() {
        let get = |ext: &str| *list().iter().find(|f| f.extension == ext).unwrap();
        for ext in ["rcraft", "psd", "png", "jpg", "webp", "bmp", "tga", "tiff", "qoi", "ppm"] {
            let f = get(ext);
            assert!(f.read && f.write, "{f:?}");
        }
        assert_eq!((get("jpg").alias, get("tiff").alias), ("jpeg", "tif"));
        for ext in READERS.iter().chain(&["ora", "svg", "obj", "glb", "wbmp", "xbm"]) {
            assert!(get(ext).read, "{ext}");
        }
        for ext in ["ora", "psb", "gif", "apng", "ico", "exr", "hdr", "svg", "avi"] {
            assert!(get(ext).write, "{ext}");
        }
        for ext in ["heic", "avif", "jxl", "jp2", "xcf", "obj"] {
            assert!(!list().iter().any(|f| f.extension == ext && f.write), "{ext}");
        }
        assert_eq!(get("png").describe(), json!({"extensions": ["png"], "name": "PNG", "read": true, "write": true}));
    }

    #[test]
    fn an_unknown_output_format_gives_an_error() {
        assert_eq!(check_output(Path::new("a/b.JPEG")), Ok(()));
        assert_eq!(check_output(Path::new("Größe.png")), Ok(()));
        let error = check_output(Path::new("a.xyz")).unwrap_err();
        assert!(error.contains("`xyz`") && error.contains("rcraft, psd"), "{error}");
        assert!(check_output(Path::new("a.heic")).unwrap_err().contains("HEIC"));
        assert!(check_output(Path::new("dir.png/name")).unwrap_err().contains("no file extension"));
        assert!(check_output(Path::new("")).is_err());
    }
}
