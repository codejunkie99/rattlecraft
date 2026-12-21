//! Documents with 16 and 32 bits per channel, and CMYK, Lab and grayscale pixels.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;

use super::{Area, AreaState};
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};

pub const COMMANDS: &[CommandSpec] = &[];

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

#[derive(Clone, Default)]
pub struct State {
    /// High-precision pixels by layer id. `Layer.pixels` keeps an 8-bit copy for the canvas
    /// and for commands that work with 8 bits.
    pub layers: HashMap<u32, DeepBuffer>,
}

impl State {
    pub fn layer(&self, id: u32) -> Option<&DeepBuffer> {
        self.layers.get(&id)
    }
}

impl AreaState for State {}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "deep"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn dispatch(&self, _session: &mut StudioSession, id: &str, _params: &Value) -> Result<Value, String> {
        Err(format!("Unknown command: {id}"))
    }
}
