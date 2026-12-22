//! Pen telemetry and the brush engine.

pub mod abr;
pub mod bristle;
pub mod brush;
pub mod commands;
pub mod curve;
pub mod dabs;
pub mod erodible;
pub mod gimp;
pub mod library;
pub mod mixer;
pub mod painter;
pub mod pen;
pub mod preview;
pub mod stamp;
pub mod stroke;
pub mod symmetry;
pub mod tip;
pub mod util;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use serde_json::Value;

use super::params::ParamSpec;
use super::{Area, AreaState, Chunk};
use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};
use brush::Brush;
use curve::PressureCurve;
use dabs::MouseRule;
use library::Library;
use pen::{MAX_SAMPLES, RecordedStroke, Recording};
use symmetry::Symmetry;

/// The settings of the pen and the brushes. All of them are settings of the application, so
/// they stay on undo and on a new document. Only the centre of the symmetry belongs to the
/// document.
#[derive(Clone, Default)]
pub struct State {
    /// `None` is the built-in library. A new session is then cheap to make.
    library: Option<Arc<Library>>,
    /// `None` is the hard round brush.
    brush: Option<Arc<Brush>>,
    /// `None` is the linear curve.
    curve: Option<Arc<PressureCurve>>,
    pub symmetry: Symmetry,
    /// How the pressure of a mouse is made.
    pub mouse: MouseRule,
    pub recording_on: bool,
    pub recording: Arc<Recording>,
    /// The shape of worn erodible tips, by the name of the brush.
    pub wear: HashMap<String, erodible::Wear>,
}

impl State {
    pub fn library(&self) -> Arc<Library> {
        self.library.clone().unwrap_or_else(library::built_in)
    }

    pub fn set_library(&mut self, library: Arc<Library>) {
        self.library = Some(library);
    }

    pub fn reset_library(&mut self) {
        self.library = None;
    }

    /// The current brush.
    pub fn brush(&self) -> Arc<Brush> {
        static ROUND: LazyLock<Arc<Brush>> = LazyLock::new(|| Arc::new(Brush { name: "Hard Round".into(), ..Brush::round(30.0, 100.0) }));
        self.brush.clone().unwrap_or_else(|| ROUND.clone())
    }

    /// Sets the current brush without a change.
    pub fn set_brush(&mut self, brush: Arc<Brush>) {
        self.brush = Some(brush);
    }

    /// Selects a preset. "Protect texture" keeps the pattern and the scale of the last brush.
    pub fn select(&mut self, preset: Arc<Brush>) {
        let old = self.brush();
        if old.protect_texture && old.texture.enabled && preset.texture.enabled {
            let mut b = (*preset).clone();
            b.texture.pattern = old.texture.pattern.clone();
            b.texture.scale = old.texture.scale;
            b.protect_texture = true;
            self.brush = Some(Arc::new(b));
        } else {
            self.brush = Some(preset);
        }
    }

    pub fn curve(&self) -> Arc<PressureCurve> {
        static LINEAR: LazyLock<Arc<PressureCurve>> = LazyLock::new(|| Arc::new(PressureCurve::default()));
        self.curve.clone().unwrap_or_else(|| LINEAR.clone())
    }

    pub fn set_curve(&mut self, curve: Arc<PressureCurve>) {
        self.curve = Some(curve);
    }

    /// Adds a stroke to the recording. The recording stops at [`MAX_SAMPLES`] samples.
    pub fn record(&mut self, (width, height): (u32, u32), stroke: RecordedStroke) {
        let used: usize = self.recording.strokes.iter().map(|s| s.samples.len()).sum();
        if used + stroke.samples.len() > MAX_SAMPLES {
            self.recording_on = false;
            return;
        }
        let r = Arc::make_mut(&mut self.recording);
        (r.width, r.height) = (width, height);
        r.strokes.push(stroke);
    }
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        self.symmetry.center = None;
    }

    /// Nothing here is a part of the document history.
    fn restore_from(&mut self, _snapshot: &Self) {}

    fn save_chunks(&self) -> Vec<Chunk> {
        if self.symmetry == Symmetry::default() {
            return Vec::new();
        }
        serde_json::to_vec(&self.symmetry).map(|d| vec![Chunk::new("symmetry", d)]).unwrap_or_default()
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        if let Some(c) = chunks.iter().find(|c| c.name == "symmetry") {
            let s: Symmetry = serde_json::from_slice(&c.data).map_err(|e| format!("The paint symmetry is damaged: {e}"))?;
            s.validate()?;
            self.symmetry = s;
        }
        Ok(())
    }
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "stylus"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        commands::COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        commands::OVERRIDES
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        commands::params(id)
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        commands::dispatch(session, id, params)
    }
}
