//! Preset files of other editors, OpenRaster, other image formats, metadata and web export.

use std::sync::Arc;

use serde_json::{Value, json};

use super::params::{ParamSpec, Params};
use super::{Area, AreaState, Chunk, SaveRequest};
use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};

pub mod assets;
pub mod bytes;
pub mod colors;
pub mod dds;
pub mod fileinfo;
pub mod gif;
pub mod gradients;
pub mod groups;
pub mod icons;
pub mod kra;
pub mod library;
pub mod metadata;
pub mod ora;
pub mod patterns;
pub mod pictures;
pub mod png;
pub mod presets;
pub mod quantize;
#[cfg(test)]
mod samples;
pub mod scale;
pub mod styles;
pub mod swatches;
pub mod tones;
pub mod web;
pub mod writers;
pub mod xcf;
pub mod xml;

const LISTS: &[&[CommandSpec]] = &[presets::COMMANDS, styles::COMMANDS, web::COMMANDS, writers::COMMANDS, fileinfo::COMMANDS, assets::COMMANDS];

const fn count(lists: &[&[CommandSpec]]) -> usize {
    let (mut n, mut i) = (0, 0);
    while i < lists.len() {
        n += lists[i].len();
        i += 1;
    }
    n
}

/// The commands of all modules of this area in one list.
pub const COMMANDS: &[CommandSpec] = &{
    const N: usize = count(LISTS);
    let mut all = [const { CommandSpec { id: "", label: "", menu: "", shortcut: None, description: "" } }; N];
    let (mut n, mut i) = (0, 0);
    while i < LISTS.len() {
        let mut k = 0;
        while k < LISTS[i].len() {
            let c = &LISTS[i][k];
            all[n] = CommandSpec { id: c.id, label: c.label, menu: c.menu, shortcut: c.shortcut, description: c.description };
            n += 1;
            k += 1;
        }
        i += 1;
    }
    all
};

/// Messages about content that a file format cannot hold. Each message appears one time.
#[derive(Clone, Debug, Default)]
pub struct Notes(Vec<(String, usize)>);

impl Notes {
    pub fn add(&mut self, message: impl Into<String>) {
        let message = message.into();
        match self.0.iter_mut().find(|n| n.0 == message) {
            Some(n) => n.1 += 1,
            None => self.0.push((message, 1)),
        }
    }

    /// The messages. A message that occurred more than one time has its count at the end.
    pub fn list(&self) -> Vec<String> {
        self.0.iter().map(|(m, n)| if *n == 1 { m.clone() } else { format!("{m} ({n} times)") }).collect()
    }
}

#[derive(Clone)]
pub struct State {
    /// Messages about the file that is open: content that the reader converted or skipped.
    pub open_notes: Vec<String>,
    /// The preset library. It is an application setting.
    pub library: Arc<library::Library>,
    /// The layer styles from ASL files. They are an application setting.
    pub styles: Arc<Vec<styles::Style>>,
    /// EXIF, XMP and IPTC data of the document.
    pub metadata: Arc<metadata::Metadata>,
    /// The slices of the document. `None` before the first slice command.
    pub slices: Option<Arc<Vec<web::Slice>>>,
    /// Up to four encoded variants for the comparison in the Save for Web dialog.
    pub previews: Vec<Option<web::Preview>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open_notes: Vec::new(),
            library: library::Library::built_in(),
            styles: Arc::default(),
            metadata: Arc::default(),
            slices: None,
            previews: Vec::new(),
        }
    }
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        self.open_notes.clear();
        self.metadata = Arc::default();
        self.slices = None;
        self.previews.clear();
    }

    fn restore_from(&mut self, snapshot: &Self) {
        self.open_notes = snapshot.open_notes.clone();
        self.metadata = snapshot.metadata.clone();
        self.slices = snapshot.slices.clone();
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        let mut out = Vec::new();
        if let Some(data) = self.slices.as_ref().and_then(|s| serde_json::to_vec(s.as_ref()).ok()) {
            out.push(Chunk::new("slices", data));
        }
        if !self.metadata.exif.is_empty() {
            out.push(Chunk::new("exif", self.metadata.exif.to_bytes()));
        }
        if let Some(data) = self.metadata.xmp_bytes() {
            out.push(Chunk::new("xmp", data));
        }
        if !self.metadata.iptc.is_empty() {
            out.push(Chunk::new("iptc", metadata::write_iptc(&self.metadata.iptc)));
        }
        out
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        if let Some(c) = chunks.iter().find(|c| c.name == "slices") {
            let list: Vec<web::Slice> = serde_json::from_slice(&c.data).map_err(|e| format!("The slices of the project are damaged: {e}"))?;
            self.slices = Some(Arc::new(list));
        }
        let mut m = metadata::Metadata::default();
        for c in chunks {
            match c.name.as_str() {
                "exif" => m.exif = metadata::Exif::parse(&c.data).ok_or("The EXIF data of the project is damaged")?,
                "xmp" => m.xmp = Some(xml::parse(&c.data)?),
                "iptc" => m.iptc = metadata::read_iptc(&c.data),
                _ => {}
            }
        }
        self.metadata = Arc::new(m);
        Ok(())
    }
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "formats"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        const {
            &[
                "file.export.exportOra",
                "file.export.webSlices",
                "presets.addSwatch",
                "presets.applyGradient",
                "presets.fillPattern",
                "presets.exportAco",
                "presets.exportPat",
                "presets.exportGrd",
            ]
        }
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        match id {
            "file.export.exportOra" => const { &[ParamSpec::file("path", "OpenRaster file", &["ora"], true)] },
            _ if id.starts_with("presets.") => styles::params(id).unwrap_or_else(|| presets::params(id)),
            "file.fileInfo" | "file.metadata.remove" => fileinfo::params(id),
            "file.export.assets" | "file.export.favicons" | "file.export.spriteSheet" => assets::params(id),
            _ => writers::params(id).unwrap_or_else(|| web::params(id)),
        }
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        match id {
            "file.export.exportOra" => {
                Params(params).str("path")?;
                let path = session.output_path(params, "rattlecraft_export.ora");
                session.io.resolve_write(&path)?;
                let out = ora::export(session)?;
                let written = session.io.write(&path, &out.bytes)?;
                Ok(json!({
                    "ok": true,
                    "path": written.display().to_string(),
                    "bytes": out.bytes.len(),
                    "layers": out.layers,
                    "groups": out.groups,
                    "notes": out.notes,
                }))
            }
            _ if id.starts_with("presets.") => match styles::dispatch(session, id, params) {
                Some(result) => result,
                None => presets::dispatch(session, id, params),
            },
            "file.fileInfo" | "file.metadata.remove" => fileinfo::dispatch(session, id, params),
            "file.export.assets" | "file.export.favicons" | "file.export.spriteSheet" => assets::dispatch(session, id, params),
            _ => match writers::dispatch(session, id, params) {
                Some(result) => result,
                None => web::dispatch(session, id, params).unwrap_or_else(|| Err(format!("Unknown command: {id}"))),
            },
        }
    }

    fn open(&self, session: &mut StudioSession, name: &str, bytes: &[u8]) -> Option<Result<(), String>> {
        if ora::is_ora(name, bytes) {
            return Some(ora::import(bytes).map(|f| install(session, name, f)));
        }
        if xcf::is_xcf(bytes) {
            return Some(xcf::import(bytes).map(|f| install(session, name, f)));
        }
        if kra::is_kra(name, bytes) {
            return Some(kra::import(bytes).map(|f| install(session, name, f)));
        }
        if let Some(result) = pictures::read(name, bytes) {
            return Some(result.map(|list| install(session, name, pictures::document(list))));
        }
        let format = decoder_missing(bytes)?;
        Some(Err(format!(
            "This is a {format} file. This program has no decoder for {format}. Save the image as PNG, TIFF or JPEG in another program first."
        )))
    }

    fn after_open(&self, session: &mut StudioSession, name: &str, bytes: &[u8]) {
        fileinfo::after_open(session, name, bytes);
    }

    fn after_encode(&self, session: &StudioSession, request: &SaveRequest, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
        fileinfo::after_encode(session, request, bytes)
    }

    fn save(&self, session: &StudioSession, request: &SaveRequest) -> Option<Result<Vec<u8>, String>> {
        match request.ext {
            "ora" if request.scale_pct != 100 => Some(Err("An OpenRaster file keeps the document size. Set `scale` to 100.".into())),
            "ora" => Some(ora::export(session).map(|e| e.bytes)),
            "pgm" => Some(writers::encode_pnm(session, request)),
            "ico" if request.scale_pct != 100 => Some(Err("An ICO file has fixed sizes. Set `scale` to 100.".into())),
            "ico" => Some(assets::encode_ico(session)),
            ext => encoder_missing(ext).map(|format| Err(format!("This program has no encoder for {format} files. Use PNG, TIFF, WebP or JPEG."))),
        }
    }
}

/// The name of a format that is known, but that no reader of this program can decode.
fn decoder_missing(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0x0A]) || bytes.starts_with(b"\0\0\0\x0CJXL \r\n\x87\n") {
        return Some("JPEG XL");
    }
    if bytes.starts_with(b"\0\0\0\x0CjP  \r\n\x87\n") || bytes.starts_with(&[0xFF, 0x4F, 0xFF, 0x51]) {
        return Some("JPEG 2000");
    }
    if bytes.get(4..8)? != b"ftyp" {
        return None;
    }
    // The general brands `mif1` and `msf1` stand before the real one in some AVIF files.
    let size = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    let brands = bytes.get(8..size.min(bytes.len()).min(256)).unwrap_or(&[]);
    match bytes.get(8..12)? {
        b"avif" | b"avis" => Some("AVIF"),
        b"mif1" | b"msf1" if brands.chunks_exact(4).any(|b| b == b"avif" || b == b"avis") => Some("AVIF"),
        b"heic" | b"heix" | b"hevc" | b"heim" | b"heis" | b"mif1" | b"msf1" => Some("HEIC"),
        _ => None,
    }
}

/// The name of a format that no writer of this program can encode, for a file extension.
fn encoder_missing(ext: &str) -> Option<&'static str> {
    match ext {
        "jxl" => Some("JPEG XL"),
        "avif" | "avifs" => Some("AVIF"),
        "heic" | "heif" | "hif" => Some("HEIC"),
        "jp2" | "j2k" | "j2c" | "jpc" | "jpf" | "jpx" => Some("JPEG 2000"),
        _ => None,
    }
}

/// Makes the content of a file the document of the session.
fn install(session: &mut StudioSession, name: &str, file: ora::Imported) {
    let depth = file.doc.depth;
    session.replace_document(file.doc, name, None);
    session.bit_depth = depth;
    session.v5.deep.layers.extend(file.deep);
    if let Some(icc) = file.icc {
        session.v5.color.document_profile = Some(Arc::new(icc));
    }
    session.v5.formats.open_notes = file.notes;
}
