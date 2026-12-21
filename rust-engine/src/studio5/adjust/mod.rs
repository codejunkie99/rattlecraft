//! Adjustment layers and image adjustments with the complete Photoshop parameters.

use std::sync::Arc;

use serde_json::Value;

use super::{Area, AreaState};
use crate::session::{CommandSpec, StudioSession};

pub mod curve;
pub mod fields;
pub mod gradient;
pub mod looks;
pub mod lut;
pub mod model;
pub mod prepare;
pub mod tone;

pub use model::Adjustment;
pub use prepare::prepare;

pub const COMMANDS: &[CommandSpec] = &[];

/// The prepared form of one adjustment: tables and constants that are ready for fast use.
///
/// All methods calculate the same formula in 32-bit floating point. A result can be above 1. A
/// document with 8 or 16 bits per channel must clip it, and a document with 32 bits keeps it.
pub trait PixelAdjustment: Send + Sync {
    /// Changes one straight RGB color. The values use the transfer curve of documents with 8 and
    /// 16 bits per channel (sRGB). The range 0..1 is nominal, and larger values are possible.
    fn apply(&self, rgb: [f32; 3]) -> [f32; 3];

    /// The same adjustment for a color in linear light. Documents with 32 bits per channel store
    /// linear light.
    #[inline(always)]
    fn apply_linear(&self, rgb: [f32; 3]) -> [f32; 3] {
        let t = tone::transfer();
        t.decode3(self.apply(t.encode3(rgb)))
    }

    /// True if the adjustment changes no color. The caller can then skip it.
    fn is_identity(&self) -> bool {
        false
    }

    /// True if [`PixelAdjustment::apply_row_u8`] adds noise below one 8-bit step.
    fn dither(&self) -> bool {
        false
    }

    /// Changes straight RGBA values. The alpha stays. Each pixel has the result of
    /// [`PixelAdjustment::apply`], but this function needs only one virtual call for the row.
    fn apply_row(&self, row: &mut [f32]) {
        for p in row.chunks_exact_mut(4) {
            [p[0], p[1], p[2]] = self.apply([p[0], p[1], p[2]]);
        }
    }

    /// The same as [`PixelAdjustment::apply_row`] for linear light.
    fn apply_row_linear(&self, row: &mut [f32]) {
        for p in row.chunks_exact_mut(4) {
            [p[0], p[1], p[2]] = self.apply_linear([p[0], p[1], p[2]]);
        }
    }

    /// Changes straight RGBA bytes. `x` and `y` are the document position of the first pixel.
    /// They select the noise of an adjustment with dither.
    fn apply_row_u8(&self, row: &mut [u8], x: u32, y: u32) {
        let dither = self.dither();
        for (i, p) in row.chunks_exact_mut(4).enumerate() {
            let c = self.apply(tone::unit3([p[0], p[1], p[2]]));
            if dither {
                let noise = |c| tone::dither_noise(x.wrapping_add(i as u32), y, c);
                for (k, v) in c.into_iter().enumerate() {
                    p[k] = tone::to_byte_dithered(v, noise(k as u32));
                }
            } else {
                [p[0], p[1], p[2]] = c.map(tone::to_byte);
            }
        }
    }
}

#[derive(Clone, Default)]
pub struct State {}

impl State {
    /// Returns the prepared adjustment of a layer. `None` means that the layer uses the
    /// parameters in `Layer.adjustment`.
    pub fn adjustment_for(&self, _layer_id: u32) -> Option<Arc<dyn PixelAdjustment>> {
        None
    }
}

impl AreaState for State {}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "adjust"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn dispatch(&self, _session: &mut StudioSession, id: &str, _params: &Value) -> Result<Value, String> {
        Err(format!("Unknown command: {id}"))
    }
}
