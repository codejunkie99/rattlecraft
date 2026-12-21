//! Healing, clone, patch, dodge, burn, smudge, erasers, paint bucket and gradient tools.
//!
//! Each brush tool is one [`Stroke`]: the UI calls `begin`, `add` for each pointer sample, and
//! `finish` or `cancel`. The command with the same id runs the same stroke with all points.
//! The other commands work on the complete layer or on the selection.

use serde_json::Value;

use super::filters::registry::Values;
use super::params::{ParamKind, ParamSpec, Params};
use super::{Area, AreaState};
use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};

pub mod brush;
pub mod canvas;
pub mod clone;
pub mod mix;
pub mod noise;
pub mod patchmatch;
pub mod region;
pub mod solver;
pub mod stroke;

#[cfg(test)]
mod tests;

pub use brush::{Dab, DabEngine, RoundBrush, Sample};
pub use clone::{CloneSource, HistorySource, Overlay, SourceImage, clone_overlay};
pub use stroke::Stroke;

/// Joins parameter lists into one static list.
macro_rules! specs {
    ($($part:expr),+ $(,)?) => {{
        const PARTS: &[&[ParamSpec]] = &[$(&$part),+];
        const N: usize = $crate::studio5::retouch::spec_count(PARTS);
        const ALL: [ParamSpec; N] = $crate::studio5::retouch::spec_join(PARTS);
        &ALL
    }};
}
pub(crate) use specs;

pub(crate) const fn spec_count(parts: &[&[ParamSpec]]) -> usize {
    let (mut i, mut n) = (0, 0);
    while i < parts.len() {
        n += parts[i].len();
        i += 1;
    }
    n
}

pub(crate) const fn spec_join<const N: usize>(parts: &[&[ParamSpec]]) -> [ParamSpec; N] {
    let mut out = [ParamSpec::bool("", "", false); N];
    let (mut i, mut n) = (0, 0);
    while i < parts.len() {
        let mut j = 0;
        while j < parts[i].len() {
            out[n] = parts[i][j];
            n += 1;
            j += 1;
        }
        i += 1;
    }
    out
}

/// Reads the numbers, choices and switches of a command. Text and file parameters are at the
/// end of a list. This function only checks their type.
pub(crate) fn read(specs: &'static [ParamSpec], params: &Value) -> Result<Values, String> {
    if !(params.is_object() || params.is_null()) {
        return Err("The parameters must be a JSON object".into());
    }
    let is_text = |s: &ParamSpec| matches!(s.kind, ParamKind::Text { .. } | ParamKind::File { .. });
    let (values, texts) = specs.split_at(specs.iter().position(is_text).unwrap_or(specs.len()));
    for t in texts {
        Params(params).str(t.key)?;
    }
    Values::from_json(values, params)
}

type OpenFn = fn(&mut StudioSession, &Value) -> Result<stroke::Opened, String>;
type RunFn = fn(&mut StudioSession, &Value) -> Result<Value, String>;

enum Run {
    /// A tool with a stroke. The command needs `points`.
    Stroke(OpenFn),
    /// A command that runs at once.
    Command(RunFn),
}

struct Entry {
    id: &'static str,
    label: &'static str,
    menu: &'static str,
    description: &'static str,
    params: &'static [ParamSpec],
    run: Run,
}

const fn tool(id: &'static str, label: &'static str, description: &'static str, params: &'static [ParamSpec], open: OpenFn) -> Entry {
    Entry { id, label, menu: "Edit", description, params, run: Run::Stroke(open) }
}

const fn command(id: &'static str, label: &'static str, menu: &'static str, description: &'static str, params: &'static [ParamSpec], run: RunFn) -> Entry {
    Entry { id, label, menu, description, params, run: Run::Command(run) }
}

const ENTRIES: &[Entry] = &[
    tool(
        "retouch.cloneStamp",
        "Clone Stamp Stroke…",
        "Paints a copy of the pixels at `source` [x, y] along `points`. Also accepts the keys of retouch.setCloneSource.",
        clone::CLONE_SPECS,
        clone::open_clone,
    ),
    command(
        "retouch.setCloneSource",
        "Clone Source…",
        "Edit",
        "Changes one of five clone sources: `source` [x, y], `sourceLayer` id or `path` of an image, scale, rotation, flip and overlay.",
        clone::SOURCE_SPECS,
        clone::set_source,
    ),
    tool(
        "retouch.historyBrush",
        "History Brush Stroke…",
        "Paints the pixels of the history source back along `points`.",
        clone::HISTORY_SPECS,
        clone::open_history,
    ),
    command(
        "retouch.setHistorySource",
        "Set History Source…",
        "Edit",
        "Keeps the pixels of a layer (`layer` id, default: the active layer) or of all layers as the source of the history brushes.",
        clone::SET_HISTORY_SPECS,
        clone::set_history,
    ),
    tool(
        "retouch.patternStamp",
        "Pattern Stamp Stroke…",
        "Paints a pattern along `points`. `patternName` selects a pattern by its name.",
        clone::PATTERN_STAMP_SPECS,
        clone::open_pattern,
    ),
];

pub const COMMANDS: &[CommandSpec] = &COMMAND_ARRAY;

const COMMAND_ARRAY: [CommandSpec; ENTRIES.len()] = {
    let mut out = [const { CommandSpec { id: "", label: "", menu: "", shortcut: None, description: "" } }; ENTRIES.len()];
    let mut i = 0;
    while i < ENTRIES.len() {
        let e = &ENTRIES[i];
        out[i] = CommandSpec { id: e.id, label: e.label, menu: e.menu, shortcut: None, description: e.description };
        i += 1;
    }
    out
};

/// Tool settings and the data that the tools keep between two strokes.
#[derive(Clone, Default)]
pub struct State {
    /// The five clone sources.
    pub sources: [CloneSource; 5],
    /// The index of the active clone source, from 0 to 4.
    pub active_source: usize,
    /// The pixels for the history brushes. `None` means the pixels of the opened document.
    pub history: Option<HistorySource>,
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        // A source in another image stays useful. All other sources refer to the old document.
        for s in &mut self.sources {
            s.anchor = None;
            if !matches!(s.image, SourceImage::External { .. }) {
                s.image = SourceImage::Document;
                s.point = None;
            }
        }
        self.history = None;
    }

    fn restore_from(&mut self, _snapshot: &Self) {
        // The clone sources and the history source are tool settings. Undo does not change them.
    }
}

pub struct Module;

fn entry(id: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.id == id)
}

/// Opens the tool of a stroke command.
fn open_tool(session: &mut StudioSession, id: &str, params: &Value) -> Result<stroke::Opened, String> {
    match entry(id).map(|e| &e.run) {
        Some(Run::Stroke(open)) => open(session, params),
        _ => Err(format!("{id} is not a stroke tool")),
    }
}

impl Area for Module {
    fn name(&self) -> &'static str {
        "retouch"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        entry(id).map_or(&[], |e| e.params)
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        match entry(id).map(|e| &e.run) {
            Some(Run::Stroke(_)) => stroke::run(session, id, params),
            Some(Run::Command(run)) => run(session, params),
            None => Err(format!("Unknown command: {id}")),
        }
    }
}
