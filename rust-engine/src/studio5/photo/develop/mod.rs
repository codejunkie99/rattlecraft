//! The Camera Raw filter: one set of parameters and a renderer that works with linear light.
//!
//! A smart filter stores the JSON of [`DevelopParams`] and calls [`develop_surface`] or
//! [`develop_deep`]. A dialog calls [`preview`] for a fast result with a reduced size.

pub mod auto;
pub mod color;
pub mod detail;
pub mod lines;
pub mod masks;
pub mod optics;
pub mod params;
pub mod presets;
pub mod render;
#[cfg(test)]
mod tests;
pub mod tone;

use serde_json::Value;

use crate::rt_core::raster::Surface;
use crate::studio5::deep::DeepBuffer;
pub use params::DevelopParams;
pub use render::{Frame, RenderOptions};

/// What a render found out about the image.
#[derive(Clone, Debug, Default)]
pub struct Report {
    /// The settings with the values of the automatic functions.
    pub resolved: DevelopParams,
    /// Number of lines that the upright function used.
    pub lines: usize,
}

/// Renders a frame in linear working light. Resolves the automatic functions first.
pub fn develop_frame(f: Frame, p: &DevelopParams, o: &RenderOptions) -> (Frame, Report) {
    let resolved = auto::resolve(p, &f, o.raw);
    let r = render::render(f, &resolved, o);
    (r.frame, Report { resolved, lines: r.lines })
}

/// True when the settings change nothing, so that the pixels can stay as they are.
pub fn is_identity(p: &DevelopParams, o: &RenderOptions) -> bool {
    p.is_neutral() && !o.raw && o.lens.is_none()
}

/// Applies the filter to an 8-bit image. Neutral settings return the same pixels.
pub fn develop_surface(s: &Surface, p: &DevelopParams, o: &RenderOptions) -> (Surface, Report) {
    if is_identity(p, o) || s.w == 0 || s.h == 0 {
        return (s.clone_surface(), Report { resolved: p.clone(), lines: 0 });
    }
    let (f, report) = develop_frame(Frame::from_surface(s), p, o);
    (f.to_surface(), report)
}

/// Applies the filter to a deep image. `o.hdr` selects linear values without an upper limit, as
/// 32-bit documents store them. Otherwise the values are encoded.
pub fn develop_deep(b: &DeepBuffer, p: &DevelopParams, o: &RenderOptions) -> (DeepBuffer, Report) {
    if is_identity(p, o) || b.w == 0 || b.h == 0 {
        return (b.clone(), Report { resolved: p.clone(), lines: 0 });
    }
    let (f, report) = develop_frame(Frame::from_deep(b, o.hdr), p, o);
    (f.to_deep(), report)
}

/// A fast result for a dialog: the long side of the image is at most `max_side` pixels.
pub fn preview(s: &Surface, p: &DevelopParams, o: &RenderOptions, max_side: u32) -> (Surface, Report) {
    let long = s.w.max(s.h);
    let max_side = max_side.clamp(16, 8192);
    if long <= max_side {
        return develop_surface(s, p, o);
    }
    let k = max_side as f32 / long as f32;
    let size = |v: u32| ((v as f32 * k).round() as usize).max(1);
    let f = Frame::from_surface(s).resized(size(s.w), size(s.h));
    let (f, report) = develop_frame(f, p, &RenderOptions { scale: o.scale * k, ..*o });
    (f.to_surface(), report)
}

/// Applies the filter with JSON settings, as a smart filter stores them.
pub fn apply_json(s: &Surface, settings: &Value) -> Result<Surface, String> {
    let (p, _) = DevelopParams::from_json(settings)?;
    Ok(develop_surface(s, &p, &RenderOptions::default()).0)
}
