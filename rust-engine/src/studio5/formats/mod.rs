//! Preset files of other editors, OpenRaster, other image formats, metadata and web export.

use serde_json::{Value, json};

use super::params::{ParamSpec, Params};
use super::{Area, AreaState, SaveRequest};
use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};

pub mod bytes;
pub mod colors;
pub mod groups;
pub mod kra;
pub mod ora;
pub mod png;
#[cfg(test)]
mod samples;
pub mod scale;
pub mod swatches;
pub mod xml;

pub const COMMANDS: &[CommandSpec] = &[];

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

#[derive(Clone, Default)]
pub struct State {
    /// Messages about the file that is open: content that the reader converted or skipped.
    pub open_notes: Vec<String>,
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        self.open_notes.clear();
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
        &["file.export.exportOra"]
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        match id {
            "file.export.exportOra" => const { &[ParamSpec::file("path", "OpenRaster file", &["ora"], true)] },
            _ => &[],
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
            _ => Err(format!("Unknown command: {id}")),
        }
    }

    fn open(&self, session: &mut StudioSession, name: &str, bytes: &[u8]) -> Option<Result<(), String>> {
        if ora::is_ora(name, bytes) {
            return Some(ora::import(bytes).map(|f| install(session, name, f)));
        }
        None
    }

    fn save(&self, session: &StudioSession, request: &SaveRequest) -> Option<Result<Vec<u8>, String>> {
        match request.ext {
            "ora" if request.scale_pct != 100 => Some(Err("An OpenRaster file keeps the document size. Set `scale` to 100.".into())),
            "ora" => Some(ora::export(session).map(|e| e.bytes)),
            _ => None,
        }
    }
}

/// Makes the content of a file the document of the session.
fn install(session: &mut StudioSession, name: &str, file: ora::Imported) {
    let depth = file.doc.depth;
    session.replace_document(file.doc, name, None);
    session.bit_depth = depth;
    session.v5.deep.layers.extend(file.deep);
    if let Some(icc) = file.icc {
        session.v5.color.document_profile = Some(std::sync::Arc::new(icc));
    }
    session.v5.formats.open_notes = file.notes;
}
