//! The core of the session: undo, transactions and live preview, project files, recovery,
//! the clipboard and the flat export.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use super::params::{ParamSpec, Params, Unit};
use super::{Area, AreaState, Chunk, SaveRequest};
use crate::session::{CommandSpec, StudioSession};

pub mod automation;
pub mod catalog;
pub mod clipboard;
pub mod container;
pub mod export;
pub mod fade;
pub mod file;
pub mod history;
mod layers;
pub mod project_file;
pub mod recovery;
pub mod resample;
mod showcase;
pub mod snapshot;
mod tiles;
mod tools;
pub mod transaction;
mod wire;

use clipboard::Placement;
use history::{DEFAULT_MAX_STEPS, DEFAULT_MEMORY_BUDGET, MAX_STEPS, StateRef};

const fn command(id: &'static str, label: &'static str, menu: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu, shortcut: None, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    command("history.goto", "Go to History State…", "Edit", "Go to a state of the history. Index 0 is the oldest state"),
    command("history.list", "List History States", "Edit", "Return all history states, the named snapshots, the limits and the memory use"),
    command("history.newSnapshot", "New Snapshot…", "Edit", "Keep the current state with a name"),
    command("history.restoreSnapshot", "Restore Snapshot…", "Edit", "Return to a named snapshot. This is an undo step"),
    command("history.deleteSnapshot", "Delete Snapshot…", "Edit", "Delete a named snapshot"),
    command("history.clear", "Clear History", "Edit", "Remove all undo steps. The document and the snapshots stay"),
    command(
        "history.newDocumentFromState",
        "New Document from State…",
        "Edit",
        "Replace the document with a copy of a history state, without a file",
    ),
    command("history.setLimits", "History Limits…", "Edit", "Set the largest number of undo steps and the memory limit"),
    command("edit.pasteInPlace", "Paste in Place", "Edit", "Paste at the original position"),
    command("edit.pasteInto", "Paste Into Selection", "Edit", "Paste with a layer mask that shows only the selected area"),
    command("edit.pasteOutside", "Paste Outside Selection", "Edit", "Paste with a layer mask that hides the selected area"),
    command("file.recovery.list", "List Recovery Files", "File", "Return the automatic copies of documents that were not saved"),
    command("file.recovery.restore", "Restore Recovery File…", "File", "Open an automatic copy with its old title and path"),
    command("file.recovery.discard", "Delete Recovery File…", "File", "Delete an automatic copy"),
];

const OVERRIDES: &[&str] = &[
    "file.new",
    "file.open",
    "file.save",
    "file.revert",
    "file.autosave",
    "file.restoreAutosave",
    "file.export.quickExportAsPng",
    "file.export.exportAs",
    "edit.undo",
    "edit.redo",
    "edit.toggleLastState",
    "edit.copy",
    "edit.copyMerged",
    "edit.paste",
    "edit.clear",
    "edit.cut",
    "edit.fade",
];

const IMAGE_FILES: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "tga", "tif", "tiff", "qoi", "ppm", "pdf", "psd", "rcraft"];
const RCRAFT: &[&str] = &["rcraft"];

const NEW: &[ParamSpec] = &[
    ParamSpec::int("width", "Width", Unit::Pixels, 1, 16384, 1280),
    ParamSpec::int("height", "Height", Unit::Pixels, 1, 16384, 720),
    ParamSpec::choice("bg", "Background", &["transparent", "white", "black", "backgroundColor"], 0),
    ParamSpec::int("ppi", "Resolution", Unit::None, 1, 9600, 72),
    ParamSpec::text("title", "Title", "Untitled.rcraft"),
];
const EXPORT: &[ParamSpec] = &[
    ParamSpec::choice("format", "Format", file::FORMATS, 0),
    ParamSpec::int("quality", "Quality", Unit::Percent, 1, 100, 92),
    ParamSpec::int("scale", "Scale", Unit::Percent, 1, 1600, 100),
    ParamSpec::color("matte", "Matte", [255, 255, 255]),
    ParamSpec::choice("resampling", "Resampling", resample::Filter::NAMES, 0),
    ParamSpec::bool("embedProfile", "Embed Color Profile", true),
    ParamSpec::choice("metadata", "Metadata", &["all", "copyright", "none"], 0),
    ParamSpec::bool("removeGps", "Remove the Location", false),
    ParamSpec::file("path", "File", IMAGE_FILES, true),
];
const FADE: &[ParamSpec] =
    &[ParamSpec::float("opacity", "Opacity", Unit::Percent, 0.0, 100.0, 50.0), ParamSpec::text("mode", "Blend Mode", "Normal")];
const LIMITS: &[ParamSpec] = &[
    ParamSpec::int("maxSteps", "Undo Steps", Unit::None, 1, MAX_STEPS as i32, DEFAULT_MAX_STEPS as i32),
    ParamSpec::int("memoryMb", "Memory Limit (MB)", Unit::None, 1, 1 << 20, (DEFAULT_MEMORY_BUDGET >> 20) as i32),
];

#[derive(Clone, Default)]
pub struct State {
    /// Problems that the last open of a project file found. The document is still usable.
    pub open_warnings: Arc<Vec<String>>,
    /// Blocks of a newer program version. A save writes them back.
    pub(super) unknown: Arc<Vec<Chunk>>,
    /// The automatic copy of the open document.
    pub(super) recovery_file: Option<PathBuf>,
    /// While `recovery_file` has the contents of a smart object: the copy of the outer document,
    /// if there is one.
    pub(super) outer_recovery_file: Option<Option<PathBuf>>,
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &crate::rt_core::doc::Document) {
        *self = Self::default();
    }

    /// The recovery file and the warnings belong to the session and not to one history state.
    fn restore_from(&mut self, snapshot: &Self) {
        self.unknown = snapshot.unknown.clone();
    }
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "project"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        OVERRIDES
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        match id {
            "file.new" => NEW,
            "file.open" => const { &[ParamSpec::file("path", "File", &[], false)] },
            "file.save" => {
                const { &[ParamSpec::file("path", "File", RCRAFT, true), ParamSpec::int("quality", "Quality", Unit::Percent, 1, 100, 92)] }
            }
            "file.export.exportAs" => EXPORT,
            "file.export.quickExportAsPng" => const { &[ParamSpec::file("path", "File", &["png"], true)] },
            "file.autosave" => const { &[ParamSpec::file("path", "File", RCRAFT, true)] },
            "file.restoreAutosave" | "file.recovery.restore" | "file.recovery.discard" => const { &[ParamSpec::file("path", "File", RCRAFT, false)] },
            "edit.fade" => FADE,
            "history.goto" => const { &[ParamSpec::int("index", "State", Unit::None, 0, 1 << 20, 0)] },
            "history.newSnapshot" => const { &[ParamSpec::text("name", "Name", "")] },
            "history.restoreSnapshot" | "history.deleteSnapshot" => {
                const { &[ParamSpec::int("id", "Snapshot Number (0 = Newest)", Unit::None, 0, i32::MAX, 0)] }
            }
            "history.newDocumentFromState" => {
                const {
                    &[
                        ParamSpec::int("index", "State (-1 = Current)", Unit::None, -1, 1 << 20, -1),
                        ParamSpec::int("snapshot", "Snapshot Number (0 = Use the State)", Unit::None, 0, i32::MAX, 0),
                    ]
                }
            }
            "history.setLimits" => LIMITS,
            _ => &[],
        }
    }

    fn dispatch(&self, s: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        match id {
            "file.new" => file::new(s, params),
            "file.open" => file::open(s, params),
            "file.save" => file::save(s, params),
            "file.revert" => file::revert(s),
            "file.export.exportAs" => file::export_as(s, params),
            "file.export.quickExportAsPng" => file::quick_export(s, params),
            "file.autosave" => recovery::autosave(s, params),
            "file.restoreAutosave" => recovery::restore_autosave(s, params),
            "file.recovery.list" => Ok(recovery::list(s)),
            "file.recovery.restore" => {
                s.restore_recovery(Params(params).required_str("path")?.as_ref())?;
                Ok(
                    json!({"ok": true, "title": s.title, "width": s.doc.w, "height": s.doc.h, "layers": s.doc.layers.len(), "warnings": *s.v5.project.open_warnings}),
                )
            }
            "file.recovery.discard" => {
                let path = Params(params).required_str("path")?;
                s.discard_recovery(path.as_ref())?;
                Ok(json!({"ok": true, "path": path}))
            }
            "edit.copy" => {
                s.clipboard = Some(clipboard::copy(s)?);
                describe_clipboard(s)
            }
            "edit.copyMerged" => {
                s.clipboard = Some(clipboard::copy_merged(s)?);
                describe_clipboard(s)
            }
            "edit.cut" => {
                clipboard::cut(s)?;
                describe_clipboard(s)
            }
            "edit.clear" => {
                clipboard::clear(s)?;
                Ok(json!({"ok": true, "layerId": s.doc.layers.get(s.active_layer_idx()).map(|l| l.id)}))
            }
            "edit.paste" => paste(s, Placement::Auto),
            "edit.pasteInPlace" => paste(s, Placement::InPlace),
            "edit.pasteInto" => paste(s, Placement::IntoSelection),
            "edit.pasteOutside" => paste(s, Placement::OutsideSelection),
            "edit.fade" => fade::fade(s, params),
            "edit.undo" => moved(s, StudioSession::undo),
            "edit.redo" => moved(s, StudioSession::redo),
            "edit.toggleLastState" => moved(s, StudioSession::toggle_last_state),
            _ if id.starts_with("history.") => history_command(s, id, params),
            _ => Err(format!("Unknown command: {id}")),
        }
    }

    fn open(&self, session: &mut StudioSession, name: &str, bytes: &[u8]) -> Option<Result<(), String>> {
        let own = bytes.starts_with(b"RCRF") || name.to_ascii_lowercase().ends_with(".rcraft");
        own.then(|| project_file::open(session, name, bytes))
    }

    fn save(&self, session: &StudioSession, request: &SaveRequest) -> Option<Result<Vec<u8>, String>> {
        matches!(request.ext, "rcraft" | "rcrf").then(|| project_file::encode(session, Vec::new()))
    }
}

/// `ok` is false when there is no step in this direction.
fn moved(s: &mut StudioSession, f: fn(&mut StudioSession) -> bool) -> Result<Value, String> {
    let ok = f(s);
    Ok(json!({"ok": ok, "index": s.past.len(), "label": s.history_labels.get(s.past.len())}))
}

fn describe_clipboard(s: &StudioSession) -> Result<Value, String> {
    let c = s.clipboard.as_ref().ok_or("The clipboard is empty")?;
    Ok(json!({"ok": true, "x": c.x, "y": c.y, "width": c.pixels.w, "height": c.pixels.h}))
}

fn paste(s: &mut StudioSession, placement: Placement) -> Result<Value, String> {
    let id = clipboard::paste(s, placement)?;
    let l = s.layer_by_id(id).ok_or("The pasted layer does not exist")?;
    // The layer covers the canvas, so the result contains the position of the pasted pixels.
    let area = l.pixels.opaque_bounds();
    Ok(json!({"ok": true, "layerId": id, "x": l.offset_x + area.x as i32, "y": l.offset_y + area.y as i32, "width": area.w, "height": area.h}))
}

/// The snapshot of a command: the parameter `id`, or the newest snapshot.
fn snapshot_id(s: &StudioSession, params: &Value) -> Result<u64, String> {
    match Params(params).u32("id", 0, 0..=i32::MAX as u32)? {
        0 => s.history.snapshots().last().map(|n| n.id).ok_or_else(|| "There is no snapshot".into()),
        id => Ok(id as u64),
    }
}

fn history_command(s: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    match id {
        "history.goto" => {
            let index = p.u32("index", 0, 0..=1 << 20)? as usize;
            if !s.jump_to_history(index) {
                return Err(format!("There is no history state {index}. The last state is {}.", s.history_labels.len().saturating_sub(1)));
            }
            Ok(json!({"ok": true, "index": index, "label": s.history_labels.get(index)}))
        }
        "history.list" => {
            let snapshots: Vec<Value> = s.history.snapshots().iter().map(|n| json!({"id": n.id, "name": n.name})).collect();
            Ok(json!({
                "ok": true,
                "index": s.past.len(),
                "states": s.history_labels,
                "snapshots": snapshots,
                "maxSteps": s.history.max_steps(),
                "memoryMb": s.history.memory_budget() >> 20,
                "memoryUsedBytes": s.history.memory_used(),
            }))
        }
        "history.newSnapshot" => {
            let id = s.new_snapshot(p.str_or("name", "")?);
            let name = s.history.snapshots().iter().find(|n| n.id == id).map(|n| n.name.clone());
            Ok(json!({"ok": true, "id": id, "name": name}))
        }
        "history.restoreSnapshot" => {
            let id = snapshot_id(s, params)?;
            s.restore_snapshot(id)?;
            Ok(json!({"ok": true, "id": id}))
        }
        "history.deleteSnapshot" => {
            let id = snapshot_id(s, params)?;
            s.delete_snapshot(id)?;
            Ok(json!({"ok": true, "id": id, "count": s.history.snapshots().len()}))
        }
        "history.clear" => {
            let removed = s.past.len() + s.future.len();
            s.clear_history();
            Ok(json!({"ok": true, "removed": removed}))
        }
        "history.newDocumentFromState" => {
            let state = match (p.u32("snapshot", 0, 0..=i32::MAX as u32)?, p.i32("index", -1, -1..=1 << 20)?) {
                (0, index) => StateRef::Step(usize::try_from(index).unwrap_or(s.past.len())),
                (id, _) => StateRef::Snapshot(id as u64),
            };
            s.replace_with_state(state)?;
            Ok(json!({"ok": true, "title": s.title, "width": s.doc.w, "height": s.doc.h, "layers": s.doc.layers.len()}))
        }
        "history.setLimits" => {
            let steps = p.u32("maxSteps", s.history.max_steps() as u32, 1..=MAX_STEPS as u32)? as usize;
            let memory = p.u32("memoryMb", (s.history.memory_budget() >> 20).clamp(1, 1 << 20) as u32, 1..=1 << 20)? as usize;
            s.set_history_limits(steps, memory << 20);
            Ok(json!({"ok": true, "maxSteps": steps, "memoryMb": memory}))
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}

#[cfg(test)]
mod bench;
#[cfg(test)]
mod sweep;
#[cfg(test)]
mod tests;
