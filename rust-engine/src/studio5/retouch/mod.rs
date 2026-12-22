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

pub mod adjust;
pub mod brush;
pub mod canvas;
pub mod clone;
pub mod gradient;
pub mod heal;
pub mod matching;
pub mod mix;
pub mod mixer;
pub mod noise;
pub mod patchmatch;
pub mod region;
pub mod solver;
pub mod stroke;
pub mod tone;

#[cfg(test)]
mod tests;

pub use brush::{Dab, DabEngine, RoundBrush, Sample};
pub use clone::{CloneSource, HistorySource, Overlay, SourceImage, clone_overlay};
pub use gradient::LiveGradient;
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

const fn command(
    id: &'static str,
    label: &'static str,
    menu: &'static str,
    description: &'static str,
    params: &'static [ParamSpec],
    run: RunFn,
) -> Entry {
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
    tool(
        "retouch.healingBrush",
        "Healing Brush Stroke…",
        "Paints the texture at `source` [x, y] along `points`, with the color and light of the destination.",
        heal::HEALING_SPECS,
        heal::open_healing,
    ),
    tool(
        "retouch.spotHealing",
        "Spot Healing Stroke…",
        "Replaces the pixels along `points` with pixels that fit to their surroundings. It needs no source point.",
        heal::SPOT_SPECS,
        heal::open_spot,
    ),
    tool(
        "retouch.patch",
        "Patch Region…",
        "Heals `region` (a list of points) or the selection with the pixels at `offset` [dx, dy].",
        heal::PATCH_SPECS,
        heal::open_patch,
    ),
    command(
        "retouch.redEye",
        "Remove Red Eye…",
        "Edit",
        "Finds the red pupil near each of `points` and makes it dark and neutral.",
        heal::RED_EYE_SPECS,
        heal::red_eye,
    ),
    command(
        "retouch.paintBucket",
        "Paint Bucket…",
        "Edit",
        "Fills the region with a similar color around each of `points` with `color`, the foreground color or a pattern.",
        matching::BUCKET_SPECS,
        matching::bucket,
    ),
    command(
        "retouch.magicEraser",
        "Magic Eraser…",
        "Edit",
        "Makes the region with a similar color around each of `points` transparent.",
        matching::MAGIC_SPECS,
        matching::magic_eraser,
    ),
    tool(
        "retouch.backgroundEraser",
        "Background Eraser Stroke…",
        "Makes the pixels with the sampled color along `points` transparent and keeps the object beside them.",
        matching::BACKGROUND_SPECS,
        matching::open_background,
    ),
    tool(
        "retouch.colorReplacement",
        "Color Replacement Stroke…",
        "Gives the pixels with the sampled color along `points` the hue, saturation or luminosity of `color` or the foreground color.",
        matching::REPLACE_SPECS,
        matching::open_replace,
    ),
    tool("retouch.dodge", "Dodge Stroke…", "Makes the pixels along `points` lighter.", tone::TONE_SPECS, tone::open_dodge),
    tool("retouch.burn", "Burn Stroke…", "Makes the pixels along `points` darker.", tone::TONE_SPECS, tone::open_burn),
    tool("retouch.sponge", "Sponge Stroke…", "Changes the saturation along `points`.", tone::SPONGE_SPECS, tone::open_sponge),
    tool("retouch.blur", "Blur Tool Stroke…", "Makes the pixels along `points` softer.", tone::BLUR_SPECS, tone::open_blur),
    tool("retouch.sharpen", "Sharpen Tool Stroke…", "Increases the local contrast along `points`.", tone::SHARPEN_SPECS, tone::open_sharpen),
    tool("retouch.smudge", "Smudge Stroke…", "Moves wet paint along `points`.", tone::SMUDGE_SPECS, tone::open_smudge),
    tool(
        "retouch.mixerBrush",
        "Mixer Brush Stroke…",
        "Mixes the paint of `color` or the foreground color with the wet paint of the canvas along `points`.",
        mixer::MIXER_SPECS,
        mixer::open_mixer,
    ),
    tool(
        "retouch.artHistoryBrush",
        "Art History Brush Stroke…",
        "Paints lines with the colors of the history source around `points`.",
        mixer::ART_SPECS,
        mixer::open_art_history,
    ),
    tool(
        "retouch.gradient",
        "Gradient…",
        "Paints a gradient from the first to the last of `points`. `stops`, `opacityStops` or `preset` give the colors.",
        gradient::GRADIENT_SPECS,
        gradient::open_gradient,
    ),
    command(
        "retouch.gradientLayer",
        "New Gradient Layer…",
        "Layer",
        "Adds a fill layer with a gradient that stays editable. `layer` changes an existing gradient layer.",
        gradient::LAYER_SPECS,
        gradient::gradient_layer,
    ),
    command(
        "retouch.frequencySeparation",
        "Frequency Separation…",
        "Layer",
        "Divides the active layer into a layer with color and light and a layer with texture.",
        adjust::FREQUENCY_SPECS,
        adjust::frequency_separation,
    ),
    command(
        "retouch.dodgeBurnLayers",
        "Dodge and Burn Layers…",
        "Layer",
        "Adds a neutral gray layer or two curve layers with a black mask for dodge and burn.",
        adjust::LAYERS_SPECS,
        adjust::dodge_burn_layers,
    ),
    command(
        "retouch.skinSmoothing",
        "Skin Smoothing…",
        "Filter",
        "Removes blotches from skin and keeps the texture.",
        adjust::SKIN_SPECS,
        adjust::skin_smoothing,
    ),
    command(
        "retouch.removeDust",
        "Remove Dust…",
        "Filter",
        "Finds small dark or light spots and heals them with pixels from their surroundings.",
        adjust::DUST_SPECS,
        adjust::remove_dust,
    ),
    command(
        "retouch.removeLine",
        "Remove Wire or Line…",
        "Edit",
        "Heals a line with a `width` along `points`.",
        adjust::LINE_SPECS,
        adjust::remove_line,
    ),
    command(
        "retouch.whiten",
        "Whiten Teeth or Eyes…",
        "Edit",
        "Makes teeth or the white of the eyes in `region` or the selection less yellow or red.",
        adjust::WHITEN_SPECS,
        adjust::whiten,
    ),
    command(
        "retouch.contentAwareMove",
        "Content-Aware Move…",
        "Edit",
        "Moves `region` or the selection by `offset` [dx, dy] and fills the old place. The extend mode keeps the old place.",
        adjust::MOVE_SPECS,
        adjust::content_aware_move,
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
    /// The paint that stays in the Mixer Brush between two strokes.
    pub mixer: mixer::BrushPaint,
    /// The gradients of the live gradient layers, by layer id. This is a part of the document.
    pub live_gradients: std::collections::BTreeMap<u32, LiveGradient>,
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
        self.live_gradients.clear();
    }

    fn restore_from(&mut self, snapshot: &Self) {
        // The clone sources and the history source are tool settings. Undo does not change them.
        self.live_gradients = snapshot.live_gradients.clone();
    }

    fn save_chunks(&self) -> Vec<super::Chunk> {
        if self.live_gradients.is_empty() {
            return Vec::new();
        }
        let map: serde_json::Map<String, Value> = self.live_gradients.iter().map(|(id, g)| (id.to_string(), g.params.clone())).collect();
        vec![super::Chunk::new("gradients.json", Value::Object(map).to_string().into_bytes())]
    }

    fn load_chunks(&mut self, chunks: &[super::Chunk]) -> Result<(), String> {
        for c in chunks.iter().filter(|c| c.name == "gradients.json") {
            let map: serde_json::Map<String, Value> =
                serde_json::from_slice(&c.data).map_err(|e| format!("The gradient layers in the project file are damaged: {e}"))?;
            for (id, params) in map {
                let id = id.parse::<u32>().map_err(|_| format!("The gradient layers in the project file have a wrong layer id: {id}"))?;
                self.live_gradients.insert(id, LiveGradient::from_params(&params)?);
            }
        }
        Ok(())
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
