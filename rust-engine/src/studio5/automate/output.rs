//! Names, sizes and formats of output files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::expr::{Pattern, Scope, safe_name};
use super::player::without_change;
use super::resample::{MAX_SIDE, resize};
use super::text_param;
use crate::io_policy::IoPolicy;
use crate::rt_core::color::{BitDepth, Rgba8};
use crate::rt_core::doc::Document;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;
use crate::studio5::SaveRequest;
use crate::studio5::params::Params;

/// The formats in a list of the UI. Another extension works when an area can write it.
pub const FORMATS: &[&str] = &["jpg", "png", "webp", "tiff", "psd", "bmp", "tga", "qoi", "ppm", "rcraft", "ora"];
pub const CONFLICTS: &[&str] = &["rename", "overwrite", "skip"];
/// The largest side of an image that the engine can open.
pub const MAX_PIXEL_SIDE: u32 = MAX_SIDE;
pub const FIT_MODES: &[&str] = &["fit", "fill", "stretch"];

/// Reads a format name or an extension.
pub fn extension(name: &str) -> Result<String, String> {
    let ext = name.trim().trim_start_matches('.').to_ascii_lowercase();
    let ext = match ext.as_str() {
        "jpeg" | "jpe" => "jpg",
        "tif" => "tiff",
        e => e,
    };
    if ext.is_empty() || ext.len() > 8 || !ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(format!("`{name}` is not a file format. Use one of {}", FORMATS.join(", ")));
    }
    Ok(ext.to_string())
}

/// Formats that keep the layers.
pub fn is_layered(ext: &str) -> bool {
    matches!(ext, "psd" | "psb" | "rcraft" | "rcrf" | "ora")
}

fn has_no_alpha(ext: &str) -> bool {
    matches!(ext, "jpg" | "ppm" | "pnm" | "pdf")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitMode {
    /// The complete image is inside the box.
    Fit,
    /// The image covers the box. The parts outside go away.
    Fill,
    /// The image gets exactly the size of the box.
    Stretch,
}

impl FitMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "fit" => Ok(Self::Fit),
            "fill" => Ok(Self::Fill),
            "stretch" => Ok(Self::Stretch),
            _ => Err(format!("`mode` must be one of {}", FIT_MODES.join(", "))),
        }
    }
}

/// A box for the image. A side with `None` follows from the other side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub mode: FitMode,
    pub enlarge: bool,
}

/// The size of the scaled image and the part of it that stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scaled {
    pub w: u32,
    pub h: u32,
    pub crop: Option<(u32, u32, u32, u32)>,
}

impl Size {
    /// Reads the keys `width`, `height`, `mode` and `enlarge`, with a prefix such as `jpg`.
    /// The value 0 is the same as no value.
    pub fn read(p: &Params, width: &str, height: &str) -> Result<Self, String> {
        let side = |key: &str| Ok::<_, String>(Some(p.u32(key, 0, 0..=MAX_SIDE)?).filter(|v| *v > 0));
        Ok(Self { width: side(width)?, height: side(height)?, mode: FitMode::parse(p.str_or("mode", "fit")?)?, enlarge: p.bool("enlarge", false)? })
    }

    pub fn is_open(&self) -> bool {
        self.width.is_none() && self.height.is_none()
    }

    pub fn apply(&self, w: u32, h: u32) -> Scaled {
        let (w, h) = (w.max(1), h.max(1));
        let same = Scaled { w, h, crop: None };
        let (fw, fh) = (w as f64, h as f64);
        let side = |v: f64| (v.round() as u32).clamp(1, MAX_SIDE);
        let scaled = |k: f64| {
            let k = if self.enlarge { k } else { k.min(1.0) };
            (side(fw * k), side(fh * k))
        };
        match (self.width, self.height) {
            (None, None) => same,
            (Some(tw), None) => {
                let (w, h) = scaled(tw as f64 / fw);
                Scaled { w, h, crop: None }
            }
            (None, Some(th)) => {
                let (w, h) = scaled(th as f64 / fh);
                Scaled { w, h, crop: None }
            }
            (Some(tw), Some(th)) => match self.mode {
                FitMode::Stretch => Scaled { w: tw, h: th, crop: None },
                FitMode::Fit => {
                    let (w, h) = scaled((tw as f64 / fw).min(th as f64 / fh));
                    Scaled { w, h, crop: None }
                }
                FitMode::Fill => {
                    // The result always has the size of the box, so this can enlarge the image.
                    let k = (tw as f64 / fw).max(th as f64 / fh);
                    let (w, h) = (side(fw * k).max(tw), side(fh * k).max(th));
                    Scaled { w, h, crop: ((w, h) != (tw, th)).then(|| ((w - tw) / 2, (h - th) / 2, tw, th)) }
                }
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conflict {
    Rename,
    Overwrite,
    Skip,
}

impl Conflict {
    pub fn read(p: &Params) -> Result<Self, String> {
        match p.str_or("conflict", "rename")? {
            "rename" => Ok(Self::Rename),
            "overwrite" => Ok(Self::Overwrite),
            "skip" => Ok(Self::Skip),
            _ => Err(format!("`conflict` must be one of {}", CONFLICTS.join(", "))),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Named {
    Write(PathBuf),
    /// The file exists, and the policy is to keep it.
    Skip(PathBuf),
}

/// Gives each output of one run its own name. The names are the same for each thread count,
/// because the caller asks for them in the order of the input.
pub struct Folder {
    pub dir: PathBuf,
    conflict: Conflict,
    /// Names in lower case, because many file systems ignore the case.
    existing: HashSet<String>,
    used: HashSet<String>,
}

impl Folder {
    pub fn new(io: &IoPolicy, dir: &Path, conflict: Conflict) -> Result<Self, String> {
        io.resolve_write(dir)?;
        let existing = if conflict == Conflict::Overwrite {
            HashSet::new()
        } else {
            let list = listing(io, dir).map_err(|e| format!("{e}. The engine cannot find existing files there. Set `conflict` to `overwrite`."))?;
            list.unwrap_or_default().iter().filter_map(|p| Some(p.file_name()?.to_string_lossy().to_lowercase())).collect()
        };
        Ok(Self { dir: dir.to_path_buf(), conflict, existing, used: HashSet::new() })
    }

    /// `stem` can be any text. The result never leaves the folder.
    pub fn name(&mut self, stem: &str, ext: &str) -> Named {
        let stem = safe_name(stem);
        for i in 1u32.. {
            let name = if i == 1 { format!("{stem}.{ext}") } else { format!("{stem}_{i}.{ext}") };
            let key = name.to_lowercase();
            if self.used.contains(&key) {
                continue;
            }
            if self.existing.contains(&key) {
                if self.conflict == Conflict::Skip {
                    return Named::Skip(self.dir.join(name));
                }
                continue;
            }
            self.used.insert(key);
            return Named::Write(self.dir.join(name));
        }
        Named::Skip(self.dir.join(stem))
    }
}

/// The entries of a folder. `None` means that the folder does not exist.
pub fn listing(io: &IoPolicy, dir: &Path) -> Result<Option<Vec<PathBuf>>, String> {
    io.resolve_read(dir)?;
    let error = match io.read_dir(dir) {
        Ok(list) => return Ok(Some(list)),
        Err(e) => e,
    };
    let mut at = dir.to_path_buf();
    while let Some(name) = at.file_name().map(|n| n.to_os_string()) {
        let parent = match at.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        if let Ok(list) = io.read_dir(&parent) {
            let exists = list.iter().any(|p| p.file_name() == Some(name.as_os_str()));
            return if exists { Err(error) } else { Ok(None) };
        }
        if parent == Path::new(".") {
            break;
        }
        at = parent;
    }
    Err(error)
}

/// The format, the quality and the size of one output.
#[derive(Clone, Debug)]
pub struct Target {
    pub ext: String,
    pub quality: u8,
    pub size: Size,
    /// The color below transparent pixels in a format without transparency.
    pub matte: Rgba8,
    /// All parameters of the command, for options of one format.
    pub params: Value,
}

impl Target {
    pub fn read(p: &Params, default_format: &str) -> Result<Self, String> {
        Ok(Self {
            ext: extension(text_param(p, "format")?.unwrap_or(default_format))?,
            quality: p.u32("quality", 90, 1..=100)? as u8,
            size: Size::read(p, "width", "height")?,
            matte: p.color("matte", Rgba8::white())?,
            params: json!({}),
        })
    }
}

/// An encoded file.
pub struct Encoded {
    pub bytes: Vec<u8>,
    pub w: u32,
    pub h: u32,
}

/// Puts a color below the pixels.
pub fn flatten_on(px: &mut Surface, matte: Rgba8) {
    for p in px.data.chunks_exact_mut(4).filter(|p| p[3] < 255) {
        let a = p[3] as u32;
        for (c, m) in p.iter_mut().zip([matte.r, matte.g, matte.b]) {
            *c = ((*c as u32 * a + m as u32 * (255 - a) + 127) / 255) as u8;
        }
        p[3] = 255;
    }
}

pub fn crop(px: &Surface, x: u32, y: u32, w: u32, h: u32) -> Surface {
    let (w, h) = (w.min(px.w.saturating_sub(x)).max(1), h.min(px.h.saturating_sub(y)).max(1));
    let mut out = Surface::new(w, h, Rgba8::transparent());
    for row in 0..h.min(px.h.saturating_sub(y)) {
        let from = ((y + row) as usize * px.w as usize + x as usize) * 4;
        let to = row as usize * w as usize * 4;
        let n = w.min(px.w.saturating_sub(x)) as usize * 4;
        out.data[to..to + n].copy_from_slice(&px.data[from..from + n]);
    }
    out
}

/// Scales and cuts flat pixels.
pub fn scale(px: Surface, size: &Size) -> Surface {
    let s = size.apply(px.w, px.h);
    let px = if (s.w, s.h) == (px.w, px.h) { px } else { resize(&px, s.w, s.h) };
    match s.crop {
        Some((x, y, w, h)) => crop(&px, x, y, w, h),
        None => px,
    }
}

/// A document with one pixel layer.
pub fn flat_document(px: Surface, ppi: u32, name: &str) -> Document {
    let mut doc = Document::new(px.w, px.h, Rgba8::transparent());
    doc.ppi = ppi;
    if let Some(l) = doc.layers.first_mut() {
        l.pixels = px;
        l.has_pixels = true;
        l.name = name.as_bytes().to_vec();
    }
    doc
}

/// A session for flat pixels. It has the profile and the other data of `s`.
pub fn flat_session(s: &StudioSession, px: Surface) -> StudioSession {
    let mut f = StudioSession::new_blank(s.title.clone(), 1, 1, Rgba8::transparent());
    let mut doc = flat_document(px, s.doc.ppi, "Background");
    // Other areas keep data for each layer id. This id has none.
    if let Some(l) = doc.layers.first_mut() {
        l.id = s.doc.next_layer_id.max(1);
    }
    doc.next_layer_id = s.doc.next_layer_id.max(1).saturating_add(1);
    f.doc = doc;
    f.color_mode = s.color_mode;
    f.path = s.path.clone();
    f.io = s.io.clone();
    f.v5 = s.v5.clone();
    f
}

fn encode_session(s: &StudioSession, t: &Target) -> Result<Vec<u8>, String> {
    let bytes = s.encode_document(&SaveRequest { ext: &t.ext, quality: t.quality, scale_pct: 100, params: &t.params })?;
    // The base writes a PNG file for an extension that it does not know.
    if bytes.starts_with(b"\x89PNG") && !matches!(t.ext.as_str(), "png" | "apng") {
        return Err(format!("This version cannot write .{} files", t.ext));
    }
    Ok(bytes)
}

/// Encodes the document with the size of the target. The document does not change.
pub fn encode(s: &mut StudioSession, t: &Target) -> Result<Encoded, String> {
    let scaled = t.size.apply(s.doc.w, s.doc.h);
    let resized = (scaled.w, scaled.h) != (s.doc.w, s.doc.h) || scaled.crop.is_some();
    let deep = super::scope::depth_of(s) != BitDepth::U8 && !has_no_alpha(&t.ext);
    if resized && (is_layered(&t.ext) || deep) {
        return without_change(s, |s| {
            resize_document(s, &scaled)?;
            Ok(Encoded { bytes: encode_session(s, t)?, w: s.doc.w, h: s.doc.h })
        });
    }
    if !resized && (is_layered(&t.ext) || !has_no_alpha(&t.ext)) {
        return Ok(Encoded { bytes: encode_session(s, t)?, w: s.doc.w, h: s.doc.h });
    }
    let mut px = scale(s.composite_output(), &t.size);
    if has_no_alpha(&t.ext) {
        flatten_on(&mut px, t.matte);
    }
    let (w, h) = (px.w, px.h);
    Ok(Encoded { bytes: encode_session(&flat_session(s, px), t)?, w, h })
}

/// Changes the size of all layers with the size command of the catalog, then cuts the canvas.
pub fn resize_document(s: &mut StudioSession, to: &Scaled) -> Result<(), String> {
    if (to.w, to.h) != (s.doc.w, s.doc.h) {
        s.dispatch("image.imageSize", &json!({"width": to.w, "height": to.h}))?;
        if (s.doc.w, s.doc.h) != (to.w, to.h) {
            return Err(format!("The size command gave {} x {} pixels and not {} x {}", s.doc.w, s.doc.h, to.w, to.h));
        }
    }
    if let Some((x, y, w, h)) = to.crop {
        s.dispatch("image.crop", &json!({"x": x, "y": y, "w": w, "h": h, "width": w, "height": h}))?;
    }
    Ok(())
}

/// The folder for outputs without a `dir`: the folder of the document, or the default folder.
pub fn document_folder(s: &StudioSession) -> PathBuf {
    match s.path.as_deref().and_then(Path::parent) {
        Some(p) if !s.io.is_confined() && !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => parent_of(&s.io.default_output("x")),
    }
}

pub fn parent_of(p: &Path) -> PathBuf {
    p.parent().map(Path::to_path_buf).unwrap_or_default()
}

/// Reads the output folder from `key`.
pub fn folder_param(s: &StudioSession, p: &Params, key: &str, default: &str) -> Result<PathBuf, String> {
    Ok(match text_param(p, key)? {
        Some(d) => PathBuf::from(d),
        None => s.io.default_output(default),
    })
}

/// Makes a name from a pattern.
pub fn stem_of(pattern: &Pattern, scope: &dyn Scope) -> Result<String, String> {
    pattern.file_name(scope)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_keep_the_proportions() {
        let s = |w, h, mode, enlarge| Size { width: w, height: h, mode, enlarge };
        let plain = |w, h| Scaled { w, h, crop: None };
        assert_eq!(s(None, None, FitMode::Fit, true).apply(30, 20), plain(30, 20));
        assert_eq!(s(Some(100), Some(100), FitMode::Fit, false).apply(400, 200), plain(100, 50));
        assert_eq!(s(Some(100), Some(100), FitMode::Fit, false).apply(40, 20), plain(40, 20), "no enlargement");
        assert_eq!(s(Some(100), Some(100), FitMode::Fit, true).apply(40, 20), plain(100, 50));
        assert_eq!(s(Some(100), None, FitMode::Fit, false).apply(400, 200), plain(100, 50));
        assert_eq!(s(None, Some(100), FitMode::Fit, false).apply(400, 200), plain(200, 100));
        assert_eq!(s(Some(100), Some(100), FitMode::Fill, false).apply(400, 200), Scaled { w: 200, h: 100, crop: Some((50, 0, 100, 100)) });
        assert_eq!(s(Some(10), Some(90), FitMode::Stretch, false).apply(400, 200), plain(10, 90));
        assert_eq!(s(Some(1), Some(1), FitMode::Fit, false).apply(16384, 1), plain(1, 1));
    }

    #[test]
    fn names_are_unique_and_stay_in_the_folder() {
        let mut f = Folder { dir: "/out".into(), conflict: Conflict::Rename, existing: ["old.png".to_string()].into(), used: HashSet::new() };
        let mut name = |stem: &str| match f.name(stem, "png") {
            Named::Write(p) => p.display().to_string(),
            Named::Skip(p) => format!("skip {}", p.display()),
        };
        assert_eq!(name("a"), "/out/a.png");
        assert_eq!(name("A"), "/out/A_2.png");
        assert_eq!(name("Old"), "/out/Old_2.png");
        for bad in ["../../etc/x", "a/b", "c:\\d", "..", "", "\u{0}"] {
            let n = name(bad);
            assert_eq!(Path::new(&n).parent(), Some(Path::new("/out")), "{bad:?} gives {n}");
        }
        f.conflict = Conflict::Skip;
        assert_eq!(f.name("old", "png"), Named::Skip("/out/old.png".into()));
        assert!(extension("../x").is_err() && extension("").is_err());
        assert_eq!(extension(".JPEG").unwrap(), "jpg");
    }
}
