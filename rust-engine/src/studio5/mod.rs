//! Studio v5: one directory module for each feature area.
//!
//! Each area implements [`Area`] on a unit struct `Module` and keeps its session
//! state in a struct `State` that implements [`AreaState`]. The registry in this file
//! connects the areas to [`StudioSession`]: command dispatch, file open, file save,
//! undo snapshots and the project file.

use serde_json::Value;

use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};

pub mod adjust;
pub mod ai;
pub mod automate;
pub mod blend;
pub mod clock;
pub mod color;
pub mod compositor;
pub mod deep;
pub mod descriptor;
pub mod edit;
pub mod filters;
pub mod formats;
pub mod layout;
pub mod mask_link;
pub mod memory_files;
pub mod motion;
pub mod neural;
pub mod once;
pub mod outline;
pub mod params;
pub mod photo;
pub mod print;
pub mod project;
pub mod psd;
pub mod retouch;
pub mod scene3d;
pub mod select;
pub mod shader;
pub mod smart;
pub mod stylus;
pub mod transform;
pub mod typography;
pub mod vector;
pub mod warp;
pub mod zip;

use params::ParamSpec;

/// One named block of binary data in the project file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub name: String,
    pub data: Vec<u8>,
}

impl Chunk {
    pub fn new(name: impl Into<String>, data: Vec<u8>) -> Self {
        Self { name: name.into(), data }
    }
}

/// The parameters of one save or export operation.
#[derive(Clone, Debug)]
pub struct SaveRequest<'a> {
    /// File extension in lower case, without the dot.
    pub ext: &'a str,
    /// Lossy quality, 1 to 100.
    pub quality: u8,
    /// Output scale in percent. 100 keeps the document size.
    pub scale_pct: u32,
    /// The complete JSON parameters of the command, for options of one format.
    pub params: &'a Value,
}

/// The connection of one feature area to the session.
///
/// Only `name`, `commands` and `dispatch` are mandatory. The other methods let an area
/// take part in file open and save. The first area that returns `Some` handles the file.
pub trait Area: Sync {
    fn name(&self) -> &'static str;

    /// New commands of this area. Each id must be unique in the complete catalog.
    fn commands(&self) -> &'static [CommandSpec];

    /// Ids of commands in the base catalog that this area implements again.
    fn overrides(&self) -> &'static [&'static str] {
        &[]
    }

    /// The parameters of a command. The UI opens a dialog with a live preview for a command
    /// that has parameters. The MCP server and the CLI show them in the command list.
    fn params(&self, _id: &str) -> &'static [ParamSpec] {
        &[]
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String>;

    /// Opens a file from memory. Call [`StudioSession::replace_document`] on success.
    fn open(&self, _session: &mut StudioSession, _name: &str, _bytes: &[u8]) -> Option<Result<(), String>> {
        None
    }

    /// Encodes the document for `request.ext`.
    fn save(&self, _session: &StudioSession, _request: &SaveRequest) -> Option<Result<Vec<u8>, String>> {
        None
    }

    /// Runs after a file is open. Use it to read metadata, for example an ICC profile.
    fn after_open(&self, _session: &mut StudioSession, _name: &str, _bytes: &[u8]) {}

    /// Runs after the document is encoded. Use it to add metadata, for example an ICC profile.
    fn after_encode(&self, _session: &StudioSession, _request: &SaveRequest, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
        Ok(bytes)
    }
}

/// Session state of one area.
///
/// The undo history clones this state for each step. Keep large buffers in `Arc`.
pub trait AreaState: Clone + Default {
    /// Removes state that refers to the previous document. Application settings stay.
    fn on_document_replaced(&mut self, _doc: &Document) {}

    /// Restores the document state from an undo snapshot. Application settings stay.
    fn restore_from(&mut self, snapshot: &Self) {
        *self = snapshot.clone();
    }

    /// Writes the document state into named chunks for the project file.
    fn save_chunks(&self) -> Vec<Chunk> {
        Vec::new()
    }

    /// Reads the chunks that [`AreaState::save_chunks`] wrote. Ignore unknown names.
    fn load_chunks(&mut self, _chunks: &[Chunk]) -> Result<(), String> {
        Ok(())
    }
}

macro_rules! areas {
    ($($field:ident),+ $(,)?) => {
        /// The state of all Studio v5 areas.
        #[derive(Clone, Default)]
        pub struct Studio5State {
            $(pub $field: $field::State,)+
        }

        impl Studio5State {
            pub fn on_document_replaced(&mut self, doc: &Document) {
                $(AreaState::on_document_replaced(&mut self.$field, doc);)+
            }

            pub fn restore_from(&mut self, snapshot: &Self) {
                $(AreaState::restore_from(&mut self.$field, &snapshot.$field);)+
            }

            /// Collects the chunks of all areas. The name of each chunk starts with `area/`.
            pub fn save_chunks(&self) -> Vec<Chunk> {
                let mut out = Vec::new();
                $(for c in AreaState::save_chunks(&self.$field) {
                    out.push(Chunk::new(format!("{}/{}", stringify!($field), c.name), c.data));
                })+
                out
            }

            /// Gives each area the chunks that belong to it.
            pub fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
                $({
                    let prefix = concat!(stringify!($field), "/");
                    let own: Vec<Chunk> = chunks
                        .iter()
                        .filter_map(|c| c.name.strip_prefix(prefix).map(|n| Chunk::new(n, c.data.clone())))
                        .collect();
                    if !own.is_empty() {
                        AreaState::load_chunks(&mut self.$field, &own)?;
                    }
                })+
                Ok(())
            }
        }

        /// All areas, in the order in which they get files to open and save.
        pub static AREAS: &[&dyn Area] = &[$(&$field::Module),+];
    };
}

areas!(
    project, psd, deep, formats, color, print, compositor, adjust, filters, smart, select, transform, warp, layout, stylus, retouch, typography,
    vector, motion, scene3d, shader, ai, neural, photo, automate,
);

/// The area that implements `id`. `None` means that the base session implements the command.
pub fn area_of(id: &str) -> Option<&'static dyn Area> {
    AREAS.iter().copied().find(|a| a.commands().iter().any(|c| c.id == id) || a.overrides().contains(&id))
}

/// Runs `id` if a Studio v5 area owns this command.
pub fn dispatch(session: &mut StudioSession, id: &str, params: &Value) -> Option<Result<Value, String>> {
    Some(area_of(id)?.dispatch(session, id, params))
}

/// The parameter descriptions of a command.
pub fn params(id: &str) -> &'static [ParamSpec] {
    area_of(id).map_or(&[], |a| a.params(id))
}

pub fn open(session: &mut StudioSession, name: &str, bytes: &[u8]) -> Option<Result<(), String>> {
    AREAS.iter().find_map(|a| a.open(session, name, bytes))
}

pub fn after_open(session: &mut StudioSession, name: &str, bytes: &[u8]) {
    for area in AREAS {
        area.after_open(session, name, bytes);
    }
}

pub fn save(session: &StudioSession, request: &SaveRequest) -> Option<Result<Vec<u8>, String>> {
    AREAS.iter().find_map(|a| a.save(session, request))
}

pub fn after_encode(session: &StudioSession, request: &SaveRequest, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    AREAS.iter().try_fold(bytes, |b, a| a.after_encode(session, request, b))
}

#[cfg(test)]
mod tests {
    use super::params::ParamKind;
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn command_ids_are_unique_and_overrides_exist_in_the_base_catalog() {
        let base: HashSet<&str> = crate::session::COMMAND_CATALOG.iter().map(|c| c.id).collect();
        let mut seen = base.clone();
        let mut overridden = HashSet::new();
        for area in AREAS {
            for c in area.commands() {
                assert!(seen.insert(c.id), "{} defines the id {} again", area.name(), c.id);
            }
            for id in area.overrides() {
                assert!(base.contains(id), "{} overrides the unknown id {id}", area.name());
                assert!(overridden.insert(*id), "two areas override {id}");
            }
        }
    }

    #[test]
    fn parameter_descriptions_are_valid() {
        for area in AREAS {
            for id in area.commands().iter().map(|c| c.id).chain(area.overrides().iter().copied()) {
                let mut keys = HashSet::new();
                for p in area.params(id) {
                    assert!(keys.insert(p.key), "{id} has the parameter {} two times", p.key);
                    assert!(!p.label.is_empty() && !p.key.is_empty(), "{id}");
                    match p.kind {
                        ParamKind::Int { min, max, default } => assert!(min <= default && default <= max, "{id} {}", p.key),
                        ParamKind::Float { min, max, default } => assert!(min <= default && default <= max, "{id} {}", p.key),
                        ParamKind::Choice { options, default } => assert!(default < options.len(), "{id} {}", p.key),
                        _ => {}
                    }
                }
            }
        }
    }
}
