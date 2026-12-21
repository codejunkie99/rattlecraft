//! Photoshop PSD and PSB files with groups, masks, effects and preserved unknown blocks.

pub mod adjust;
pub mod bytes;
pub mod codec;
pub mod color;
#[cfg(test)]
mod corpus;
#[cfg(test)]
mod document_tests;
pub mod effects;
pub mod export;
pub mod gradient;
pub mod import;
pub mod mask;
pub mod model;
pub mod path;
pub mod pattern;
pub mod placed;
pub mod shape;
#[cfg(test)]
mod tests;
pub mod type_layer;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};

use self::adjust::Adjustment;
use self::bytes::Blob;
use self::export::{Options, Output, export};
use self::model::{BlockData, File, Version};
use super::params::{ParamSpec, Params};
use super::{Area, AreaState, Chunk, SaveRequest};
use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};

const EXPORT: &str = "file.export.exportPsd";
const INFO: &str = "file.psdInfo";
const VERIFY: &str = "file.psdVerify";
const OPEN_MERGED: &str = "file.openPsdMerged";

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: INFO,
        label: "PSD File Structure…",
        menu: "File",
        shortcut: None,
        description: "Show the layers, blocks and resources of a PSD or PSB file",
    },
    CommandSpec {
        id: VERIFY,
        label: "Verify PSD File…",
        menu: "File",
        shortcut: None,
        description: "Read a PSD or PSB file, write it again and compare all bytes",
    },
    CommandSpec {
        id: OPEN_MERGED,
        label: "Open Merged Image of PSD…",
        menu: "File",
        shortcut: None,
        description: "Open only the merged image of a PSD or PSB file, for example when its layers are damaged",
    },
];

const IN: ParamSpec = ParamSpec::file("path", "PSD or PSB file", &["psd", "psb"], false);
const EXPORT_PARAMS: &[ParamSpec] = &[
    ParamSpec::file("path", "File", &["psd", "psb"], true),
    ParamSpec::choice("format", "Format", &["auto", "psd", "psb"], 0),
    ParamSpec::bool("maximizeCompatibility", "Maximize compatibility", true),
    ParamSpec::bool("thumbnail", "Save a thumbnail", true),
    ParamSpec::bool("layers", "Layers", true),
    ParamSpec::bool("preserveOriginal", "Keep the unchanged parts of the original file", true),
];

/// The original file of the document.
pub struct Source {
    /// The file name. Other areas use its extension.
    pub name: String,
    pub bytes: Blob,
    /// The parts of the file. They share the memory of `bytes`.
    pub file: File,
}

#[derive(Clone, Default)]
pub struct State {
    /// The file that the document comes from. The writer keeps its unchanged parts.
    pub source: Option<Arc<Source>>,
    /// All parameters of the adjustment layers in the file, by layer id. The base format has
    /// only a part of them.
    pub adjustments: Arc<HashMap<u32, Adjustment>>,
    /// The text of the type layers in the file, by layer id.
    pub text: Arc<HashMap<u32, String>>,
    /// Parts of the file that the document does not show correctly.
    pub warnings: Vec<String>,
}

impl State {
    fn set_source(&mut self, bytes: Vec<u8>) -> Result<(), String> {
        let bytes = Blob::new(bytes);
        let file = File::parse(&bytes)?;
        let name = format!("source.{}", file.header.version.name());
        self.source = Some(Arc::new(Source { name, bytes, file }));
        Ok(())
    }
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        *self = Self::default();
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        let Some(s) = &self.source else { return Vec::new() };
        let mut out = vec![Chunk::new("source.psd", s.bytes.to_vec())];
        // The lists are JSON objects with the layer ids as keys.
        for (name, data) in [("adjustments.json", serde_json::to_vec(&*self.adjustments)), ("text.json", serde_json::to_vec(&*self.text))] {
            out.extend(data.ok().map(|d| Chunk::new(name, d)));
        }
        out
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        *self = Self::default();
        for c in chunks {
            let result = match c.name.as_str() {
                "source.psd" => self.set_source(c.data.clone()),
                "adjustments.json" => serde_json::from_slice(&c.data).map(|v| self.adjustments = Arc::new(v)).map_err(|e| e.to_string()),
                "text.json" => serde_json::from_slice(&c.data).map(|v| self.text = Arc::new(v)).map_err(|e| e.to_string()),
                _ => Ok(()),
            };
            // The project has the complete document, so it opens without this data.
            if let Err(e) = result {
                self.warnings.push(format!("The project part {} is damaged and was ignored: {e}.", c.name));
            }
        }
        Ok(())
    }
}

fn open_file(session: &mut StudioSession, name: &str, bytes: &[u8], merged_only: bool) -> Result<(), String> {
    let data = Blob::from(bytes);
    let file = File::parse(&data)?;
    let mut out = import::import_with(&file, merged_only, Some(&*session))?;
    out.apply(session, name);
    if !merged_only {
        session.v5.psd.source = Some(Arc::new(Source { name: name.to_string(), bytes: data, file }));
    }
    Ok(())
}

fn options(p: &Params) -> Result<Options, String> {
    Ok(Options {
        version: None,
        maximize_compatibility: p.bool("maximizeCompatibility", true)?,
        thumbnail: p.bool("thumbnail", true)?,
        layers: p.bool("layers", true)?,
        preserve: p.bool("preserveOriginal", true)?,
    })
}

fn ext_of(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// A description of the structure of a file.
pub fn describe(file: &File) -> Value {
    let h = &file.header;
    let blocks = |list: &[model::Block]| -> Vec<Value> {
        let one = |b: &model::Block| {
            let size = match &b.data {
                BlockData::Raw(d) => json!(d.len()),
                BlockData::Layers(l) => json!({"layers": l.layers.len()}),
            };
            json!({"key": String::from_utf8_lossy(&b.key), "size": size})
        };
        list.iter().map(one).collect()
    };
    let layer = |r: &model::LayerRecord| {
        let section = import::section(r);
        json!({
            "name": import::name(r),
            "type": match section { 1 | 2 => "group", 3 => "groupEnd", _ => "layer" },
            "rect": [r.rect.left, r.rect.top, r.rect.width(), r.rect.height()],
            "blend": String::from_utf8_lossy(&r.blend),
            "opacity": r.opacity,
            "visible": r.flags & 2 == 0,
            "clipped": r.clipping != 0,
            "channels": r.channels.iter().map(|c| c.id).collect::<Vec<_>>(),
            "adjustment": match adjust::Adjustment::read(&r.blocks) { Some(Ok(a)) => json!(a.name()), _ => Value::Null },
            "blocks": blocks(&r.blocks),
        })
    };
    json!({
        "format": h.version.name(), "width": h.width, "height": h.height, "channels": h.channels, "depth": h.depth,
        "mode": h.mode.name(),
        "damage": file.layers.damage,
        "layers": file.records().iter().map(layer).collect::<Vec<_>>(),
        "blocks": blocks(&file.layers.blocks),
        "resources": file.resources.items.iter()
            .map(|r| json!({"id": r.id, "name": r.name(), "size": r.data.len()})).collect::<Vec<_>>(),
    })
}

/// The file of the parameter `path`, or the original file of the document, or a new file.
fn input(session: &StudioSession, p: &Params) -> Result<(String, Blob), String> {
    if let Some(path) = p.str("path")? {
        return Ok((path.to_string(), Blob::new(session.io.read(path)?)));
    }
    match &session.v5.psd.source {
        Some(s) => Ok(("the original file of the document".into(), s.bytes.clone())),
        None => Ok(("a new file of the document".into(), Blob::new(export(session, &Options::default())?.bytes))),
    }
}

fn result_json(path: &Path, o: &Output) -> Value {
    json!({
        "ok": true, "path": path.display().to_string(), "bytes": o.bytes.len(), "format": o.version.name().to_ascii_lowercase(),
        "mode": o.mode.name(), "depth": o.depth, "layers": o.layers, "groups": o.groups,
        "unchangedLayers": o.unchanged, "identical": o.identical, "warnings": o.warnings,
    })
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "psd"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        &[EXPORT]
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        match id {
            EXPORT => EXPORT_PARAMS,
            INFO | VERIFY | OPEN_MERGED => &[IN],
            _ => &[],
        }
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        let p = Params(params);
        match id {
            EXPORT => {
                let mut opt = options(&p)?;
                opt.version = match p.str_or("format", "auto")? {
                    "auto" => None,
                    "psd" => Some(Version::Psd),
                    "psb" => Some(Version::Psb),
                    other => return Err(format!("`format` must be auto, psd or psb, not {other}.")),
                };
                let mut path: std::path::PathBuf = match p.str("path")? {
                    Some(v) => v.into(),
                    None => {
                        let stem = Path::new(&session.title).file_stem().and_then(|s| s.to_str()).unwrap_or("document");
                        session.io.default_output(&format!("{stem}.psd"))
                    }
                };
                if opt.version.is_none() && ext_of(&path) == "psb" {
                    opt.version = Some(Version::Psb);
                }
                session.io.resolve_write(&path)?;
                let out = export(session, &opt)?;
                // A PSD program does not open a PSB file with the name of a PSD file.
                let ext = out.version.name().to_ascii_lowercase();
                if ext_of(&path) != ext {
                    path.set_extension(&ext);
                }
                let written = session.io.write(&path, &out.bytes)?;
                Ok(result_json(&written, &out))
            }
            INFO => {
                let (from, data) = input(session, &p)?;
                let mut v = describe(&File::parse(&data)?);
                v["source"] = json!(from);
                v["bytes"] = json!(data.len());
                Ok(v)
            }
            VERIFY => {
                let (from, data) = input(session, &p)?;
                let file = File::parse(&data)?;
                let new = file.write()?;
                let first = new.iter().zip(data.iter()).position(|(a, b)| a != b);
                let first = first.or((new.len() != data.len()).then(|| new.len().min(data.len())));
                let import = import::import(&file, false);
                Ok(json!({
                    "source": from, "bytes": data.len(), "identical": first.is_none(), "firstDifference": first,
                    "layers": file.records().len(), "damage": file.layers.damage, "opens": import.is_ok(),
                    "error": import.as_ref().err(), "warnings": import.map(|i| i.warnings).unwrap_or_default(),
                }))
            }
            OPEN_MERGED => {
                let path = p.required_str("path")?;
                let bytes = session.io.read(path)?;
                let name = Path::new(path).file_name().and_then(|n| n.to_str()).unwrap_or("Opened").to_string();
                open_file(session, &name, &bytes, true)?;
                session.dirty = false;
                session.history_labels = vec![format!("Open {name}")];
                Ok(json!({"width": session.doc.w, "height": session.doc.h, "layers": 1}))
            }
            _ => Err(format!("Unknown command: {id}")),
        }
    }

    fn open(&self, session: &mut StudioSession, name: &str, bytes: &[u8]) -> Option<Result<(), String>> {
        bytes.starts_with(b"8BPS").then(|| open_file(session, name, bytes, false))
    }

    fn save(&self, session: &StudioSession, request: &SaveRequest) -> Option<Result<Vec<u8>, String>> {
        let version = match request.ext {
            "psd" => Version::Psd,
            "psb" => Version::Psb,
            _ => return None,
        };
        let run = || {
            let opt = Options { version: Some(version), ..options(&Params(request.params))? };
            if request.scale_pct != 100 {
                return Err("A PSD file with layers has the size of the document. Use a scale of 100 percent.".into());
            }
            Ok(export(session, &opt)?.bytes)
        };
        Some(run())
    }
}
