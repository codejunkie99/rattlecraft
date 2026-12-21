//! Documents with 16 and 32 bits per channel, and the color modes CMYK, Lab, grayscale,
//! duotone, indexed, bitmap and multichannel.
//!
//! [`resolve`] gives the float pixels of a layer and [`store`] replaces them. [`sync`] runs
//! after a command that changed only the 8-bit pixels. See `docs/studio5/deep.md`.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::params::{ParamSpec, Params};
use super::{Area, AreaState, Chunk, SaveRequest};
use crate::rt_core::color::{BitDepth, ColorMode, Rgba8};
use crate::rt_core::doc::Document;
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};

pub mod bitmap;
mod chunks;
pub mod codec;
pub mod edits;
pub mod filter;
mod flat;
pub mod geometry;
pub mod info;
mod mode;
pub mod native;
pub mod palette;
pub mod pixels;
pub mod resample;
mod sync;
#[cfg(test)]
mod tests;
pub mod tone;

pub use edits::{adjust_active, edit_active};
pub use flat::{conform, flat_native, flat_pixels};
pub use mode::{badge, channel_names};
pub use native::{Ink, NativeBuffer, Samples, Space};
pub use pixels::is_linear;
pub use sync::{resolve, resolve_native, store, store_native, sync};

const PARTS: [&[CommandSpec]; 3] = [mode::COMMANDS, edits::COMMANDS, info::COMMANDS];

const fn count_commands() -> usize {
    let (mut i, mut n) = (0, 0);
    while i < PARTS.len() {
        n += PARTS[i].len();
        i += 1;
    }
    n
}

const fn join_commands() -> [CommandSpec; count_commands()] {
    const NONE: CommandSpec = CommandSpec { id: "", label: "", menu: "", shortcut: None, description: "" };
    let mut out = [NONE; count_commands()];
    let (mut i, mut n) = (0, 0);
    while i < PARTS.len() {
        let mut k = 0;
        while k < PARTS[i].len() {
            let c = &PARTS[i][k];
            out[n] = CommandSpec { id: c.id, label: c.label, menu: c.menu, shortcut: c.shortcut, description: c.description };
            n += 1;
            k += 1;
        }
        i += 1;
    }
    out
}

/// The commands of all parts of this area.
pub const COMMANDS: &[CommandSpec] = &join_commands();

/// Pixels with 32-bit floating point channels: straight-alpha RGBA, row-major.
///
/// The range 0..1 covers the range of an 8-bit or 16-bit channel. Values above 1 are valid in
/// 32-bit documents. The values use the transfer curve of the document: 8-bit and 16-bit
/// documents store encoded values, and 32-bit documents store linear light.
#[derive(Clone, Debug)]
pub struct DeepBuffer {
    pub w: u32,
    pub h: u32,
    pub rgba: Arc<Vec<f32>>,
}

impl DeepBuffer {
    pub fn from_surface(s: &Surface) -> Self {
        Self { w: s.w, h: s.h, rgba: Arc::new(s.data.iter().map(|&v| v as f32 / 255.0).collect()) }
    }
}

/// The color mode of a document. `StudioSession::color_mode` has no value for duotone and
/// multichannel documents, so [`mode_of`] gives the complete answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Rgb,
    Gray,
    /// A gray image that prints with 1 to 4 inks. The session shows `ColorMode::Gray`.
    Duotone,
    Indexed,
    Bitmap,
    Cmyk,
    Lab,
    /// Independent ink channels. The session shows `ColorMode::Cmyk` or `ColorMode::Gray`.
    Multichannel,
}

/// The mode fields of the session, as this area saw them last.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    color: ColorMode,
    depth: BitDepth,
    palette: Vec<Rgba8>,
}

impl Default for Seen {
    fn default() -> Self {
        Self { color: ColorMode::Rgb, depth: BitDepth::U8, palette: Vec::new() }
    }
}

#[derive(Clone, Default)]
pub struct State {
    /// High-precision pixels by layer id. `Layer.pixels` keeps an 8-bit copy for the canvas
    /// and for commands that work with 8 bits. Read the pixels of a layer with [`resolve`]:
    /// it includes the changes that such a command made. A layer without an entry has exactly
    /// its 8-bit values.
    pub layers: HashMap<u32, DeepBuffer>,
    /// The mode of the last conversion. Read it with [`mode_of`].
    mode: Mode,
    space: Space,
    /// The inks of a duotone document.
    inks: Vec<Ink>,
    links: HashMap<u32, sync::Version>,
    /// The inks of the layers before the last conversion from CMYK to RGB or Lab.
    former: HashMap<u32, mode::Former>,
    cache: sync::Cache,
    seen: Seen,
    /// The color samplers of the info panel. Read a color with [`info::sample_color`].
    pub samplers: Vec<info::Sampler>,
    /// The state comes from a project file, and the session does not have its mode yet.
    loaded: bool,
    /// The mode fields of the session before an undo step that changed the mode.
    undone: Option<Seen>,
}

impl State {
    pub fn layer(&self, id: u32) -> Option<&DeepBuffer> {
        self.layers.get(&id)
    }
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        *self = Self::default();
    }

    fn restore_from(&mut self, snapshot: &Self) {
        // The mode fields are in the session, and this function cannot change the session.
        // It remembers the old values, so `mode_of` and `sync` can see that they are stale.
        let before = self.undone.take().unwrap_or_else(|| self.seen.clone());
        *self = snapshot.clone();
        self.undone = (before != self.seen).then_some(before);
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        chunks::save(self)
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        chunks::load(self, chunks)
    }
}

/// The restored mode fields, if an undo step changed the mode and the session still has the
/// values from before this step.
fn restored(session: &StudioSession) -> Option<&Seen> {
    let state = &session.v5.deep;
    let before = state.undone.as_ref()?;
    (before.color == session.color_mode && before.depth == session.bit_depth).then_some(&state.seen)
}

/// Brings the mode fields of the session up to date after an undo step.
fn follow_undo(session: &mut StudioSession) {
    if let Some(seen) = restored(session).cloned() {
        session.color_mode = seen.color;
        session.bit_depth = seen.depth;
        session.indexed_palette = seen.palette;
    }
    session.doc.mode = session.color_mode;
    session.doc.depth = session.bit_depth;
    session.v5.deep.undone = None;
    remember(session);
}

/// Records the mode fields of the session for the undo history.
fn remember(session: &mut StudioSession) {
    let seen = Seen { color: session.color_mode, depth: session.bit_depth, palette: session.indexed_palette.clone() };
    session.v5.deep.seen = seen;
}

fn color_of(session: &StudioSession) -> ColorMode {
    restored(session).map_or(session.color_mode, |s| s.color)
}

/// The bit depth of the document.
pub fn depth_of(session: &StudioSession) -> BitDepth {
    restored(session).map_or(session.bit_depth, |s| s.depth)
}

/// The value of `StudioSession::color_mode` for a mode.
fn base_mode(mode: Mode, space: Space) -> ColorMode {
    match mode {
        Mode::Rgb => ColorMode::Rgb,
        Mode::Gray | Mode::Duotone => ColorMode::Gray,
        Mode::Indexed => ColorMode::Indexed,
        Mode::Bitmap => ColorMode::Bitmap,
        Mode::Cmyk => ColorMode::Cmyk,
        Mode::Lab => ColorMode::Lab,
        Mode::Multichannel if space == Space::Gray => ColorMode::Gray,
        Mode::Multichannel => ColorMode::Cmyk,
    }
}

/// The color mode of the document, with duotone and multichannel.
pub fn mode_of(session: &StudioSession) -> Mode {
    let (state, color) = (&session.v5.deep, color_of(session));
    if base_mode(state.mode, state.space) == color {
        return state.mode;
    }
    match color {
        ColorMode::Rgb => Mode::Rgb,
        ColorMode::Gray => Mode::Gray,
        ColorMode::Cmyk => Mode::Cmyk,
        ColorMode::Lab => Mode::Lab,
        ColorMode::Indexed => Mode::Indexed,
        ColorMode::Bitmap => Mode::Bitmap,
    }
}

/// The color space of the native channels.
pub fn space_of(session: &StudioSession) -> Space {
    match mode_of(session) {
        Mode::Rgb => Space::Rgb,
        Mode::Gray | Mode::Duotone => Space::Gray,
        Mode::Cmyk => Space::Cmyk,
        Mode::Lab => Space::Lab,
        Mode::Bitmap => Space::Bitmap,
        Mode::Multichannel => session.v5.deep.space,
        // An indexed document without a color table has no positions to store.
        Mode::Indexed if palette_of(session).is_empty() => Space::Rgb,
        Mode::Indexed => Space::Indexed,
    }
}

/// The inks of a duotone document. Other documents give an empty list.
pub fn inks_of(session: &StudioSession) -> &[Ink] {
    if mode_of(session) == Mode::Duotone { &session.v5.deep.inks } else { &[] }
}

/// The color table of an indexed document.
pub fn palette_of(session: &StudioSession) -> Vec<[u8; 3]> {
    let table = restored(session).map_or(&session.indexed_palette, |s| &s.palette);
    table.iter().take(256).map(|c| [c.r, c.g, c.b]).collect()
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "deep"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        mode::OVERRIDES
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        [mode::params(id), edits::params(id), info::params(id)].into_iter().find(|p| !p.is_empty()).unwrap_or(&[])
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        if id.starts_with("filter.deep.")
            && let Some(result) = super::smart::apply_as_smart_filter(session, id, params)
        {
            return result;
        }
        let p = Params(params);
        let result = mode::dispatch(session, id, p).or_else(|| edits::dispatch(session, id, p)).or_else(|| info::dispatch(session, id, p));
        result.unwrap_or_else(|| Err(format!("Unknown command: {id}")))
    }

    fn open(&self, session: &mut StudioSession, name: &str, bytes: &[u8]) -> Option<Result<(), String>> {
        codec::open(session, name, bytes)
    }

    fn save(&self, session: &StudioSession, request: &SaveRequest) -> Option<Result<Vec<u8>, String>> {
        codec::save(session, request)
    }

    fn after_open(&self, session: &mut StudioSession, _name: &str, _bytes: &[u8]) {
        // A project file restores the state of this area, but not the mode of the session.
        if std::mem::take(&mut session.v5.deep.loaded) {
            let seen = session.v5.deep.seen.clone();
            (session.color_mode, session.bit_depth, session.indexed_palette) = (seen.color, seen.depth, seen.palette);
            (session.doc.mode, session.doc.depth) = (session.color_mode, session.bit_depth);
            session.v5.deep.undone = None;
        }
    }
}
