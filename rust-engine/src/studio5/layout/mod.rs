//! Artboards, guides, grids, snapping, alignment, notes and measurements.
//!
//! The state has four parts:
//! - [`Content`] belongs to the document. Undo restores it, and the project file has it.
//! - [`View`] has the settings of the canvas for this document: rulers, grid and the scale for
//!   measurements. The project file has it, but undo does not change it.
//! - `log` has the recorded measurements. The project file has them, but undo does not remove them.
//! - [`Prefs`] has the settings of the application. They stay when another document opens.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::params::{ParamSpec, Params};
use super::{Area, AreaState, Chunk};
use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};

pub mod align;
pub mod args;
pub mod artboards;
pub mod canvas;
pub mod export;
pub mod frames;
pub mod geom;
pub mod guides;
pub mod measure;
pub mod moves;
pub mod notes;
pub mod resample;
pub mod rulers;
pub mod snap;
pub mod units;

use artboards::Artboard;
use guides::{Guide, LayoutPreset};
use rulers::{Grid, PixelGrid, Rulers};

/// The part of the state that undo restores.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Content {
    pub artboards: Vec<Artboard>,
    pub guides: Vec<Guide>,
    pub next_guide_id: u32,
    pub guides_locked: bool,
    pub frames: Vec<frames::Frame>,
    pub notes: Vec<notes::Note>,
    pub next_note_id: u32,
    pub counts: Vec<measure::CountGroup>,
    pub active_count: usize,
    pub ruler: Option<measure::RulerLine>,
    /// Layers whose mask does not move with the layer.
    pub unlinked_masks: BTreeSet<u32>,
    pub unlinked_vector_masks: BTreeSet<u32>,
}

/// Settings of the canvas for one document.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct View {
    pub rulers: Rulers,
    pub grid: Grid,
    pub pixel_grid: PixelGrid,
    pub measure_scale: measure::MeasureScale,
}

/// Settings of the application.
#[derive(Clone, Debug)]
pub struct Prefs {
    pub guide_color: [u8; 3],
    pub guide_presets: Vec<LayoutPreset>,
    /// A layer that moves onto an artboard becomes a part of that artboard.
    pub auto_nest: bool,
    pub align: align::AlignOptions,
    pub snap: snap::SnapPrefs,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { guide_color: guides::DEFAULT_COLOR, guide_presets: Vec::new(), auto_nest: true, align: align::AlignOptions::default(), snap: snap::SnapPrefs::default() }
    }
}

#[derive(Clone, Default)]
pub struct State {
    pub content: Content,
    pub view: View,
    pub log: Vec<measure::Record>,
    pub prefs: Prefs,
}

/// The data of the project file.
#[derive(Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Saved {
    version: u32,
    content: Content,
    view: View,
    log: Vec<measure::Record>,
    guide_presets: Vec<LayoutPreset>,
}

impl Default for Saved {
    fn default() -> Self {
        Self {
            version: VERSION,
            content: Content::default(),
            view: View::default(),
            log: Vec::new(),
            guide_presets: Vec::new(),
        }
    }
}

const VERSION: u32 = 1;

impl AreaState for State {
    fn on_document_replaced(&mut self, doc: &Document) {
        self.content = Content::default();
        self.content.guides = guides::current(&self.content, doc).into_owned();
        self.content.next_guide_id = self.content.guides.len() as u32 + 1;
        // The units and the grid are the choice of the user. The zero point belongs to the old document.
        self.view.rulers = Rulers { unit: self.view.rulers.unit, ..Rulers::default() };
        self.view.measure_scale = measure::MeasureScale::default();
        self.log.clear();
    }

    fn restore_from(&mut self, snapshot: &Self) {
        self.content = snapshot.content.clone();
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        let saved = Saved {
            version: VERSION,
            content: self.content.clone(),
            view: self.view.clone(),
            log: self.log.clone(),
            guide_presets: self.prefs.guide_presets.clone(),
        };
        match serde_json::to_vec(&saved) {
            Ok(data) => vec![Chunk::new("state", data)],
            Err(_) => Vec::new(),
        }
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        for c in chunks.iter().filter(|c| c.name == "state") {
            let saved: Saved = serde_json::from_slice(&c.data).map_err(|e| format!("The layout data is damaged: {e}"))?;
            self.content = saved.content;
            self.view = saved.view;
            self.log = saved.log;
        }
        Ok(())
    }
}

/// The commands of one submodule.
struct Part {
    commands: &'static [CommandSpec],
    params: fn(&str) -> &'static [ParamSpec],
    run: fn(&mut StudioSession, &str, Params) -> Option<Result<Value, String>>,
}

const PARTS: &[Part] = &[
    Part { commands: artboards::COMMANDS, params: artboards::params, run: artboards::run },
    Part { commands: moves::COMMANDS, params: moves::params, run: moves::run },
    Part { commands: align::COMMANDS, params: align::params, run: align::run },
    Part { commands: guides::COMMANDS, params: guides::params, run: guides::run },
    Part { commands: rulers::COMMANDS, params: rulers::params, run: rulers::run },
    Part { commands: snap::COMMANDS, params: snap::params, run: snap::run },
    Part { commands: measure::COMMANDS, params: measure::params, run: measure::run },
    Part { commands: notes::COMMANDS, params: notes::params, run: notes::run },
    Part { commands: export::COMMANDS, params: export::params, run: export::run },
    Part { commands: frames::COMMANDS, params: frames::params, run: frames::run },
];

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "layout"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        static ALL: LazyLock<Vec<CommandSpec>> = LazyLock::new(|| PARTS.iter().flat_map(|p| p.commands).cloned().collect());
        &ALL
    }

    fn overrides(&self) -> &'static [&'static str] {
        guides::OVERRIDES
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        PARTS.iter().map(|p| (p.params)(id)).find(|s| !s.is_empty()).unwrap_or(&[])
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        PARTS
            .iter()
            .find_map(|p| (p.run)(session, id, Params(params)))
            .unwrap_or_else(|| Err(format!("Unknown command: {id}")))
    }
}

#[cfg(test)]
pub mod testkit;
