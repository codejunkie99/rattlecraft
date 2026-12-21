//! The flattened document in its own mode and depth.

use rayon::prelude::*;

use super::DeepBuffer;
use super::depth_of;
use super::native::NativeBuffer;
use super::pixels::Transfer;
use super::sync::{Tools, Version, current};
use crate::rt_core::color::BitDepth;
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;

/// True when two images look equal. A compositor can change a value by one level. The color
/// of a pixel with little coverage can change more, because it has a small effect.
fn looks_equal(a: &Surface, b: &Surface) -> bool {
    (a.w, a.h) == (b.w, b.h)
        && a.data.par_chunks(1 << 16).zip(b.data.par_chunks(1 << 16)).all(|(a, b)| {
            a == b
                || a.chunks_exact(4).zip(b.chunks_exact(4)).all(|(p, q)| {
                    let a = p[3] as u32;
                    p[3].abs_diff(q[3]) <= 1 && (0..3).all(|c| p[c].abs_diff(q[c]) as u32 * a <= 510 - a)
                })
        })
}

/// Flattens the document.
///
/// When one layer alone gives the complete image, the result is the exact content of this
/// layer. So a file that opens and saves without a change keeps each bit.
pub(super) fn flatten(session: &StudioSession) -> Result<Version, String> {
    let image = session.composite_output();
    let doc = &session.doc;
    let full = doc
        .layers
        .iter()
        .rev()
        .filter(|l| l.flags.visible && l.has_pixels && (l.offset_x, l.offset_y) == (0, 0) && (l.pixels.w, l.pixels.h) == (doc.w, doc.h));
    for layer in full.take(4) {
        if looks_equal(&image, &layer.pixels)
            && let Some(v) = current(session, layer.id)?
        {
            return Ok(v);
        }
    }
    let tools = Tools::of(session);
    let conv = tools.conversion(session);
    let depth = depth_of(session);
    if depth == BitDepth::U8 {
        return Version::from_surface(&conv, &image);
    }
    let deep = crate::studio5::compositor::composite_output_deep(session);
    deep.check()?;
    // A compositor without deep blending returns the encoded 8-bit image. In a 32-bit
    // document these values are not linear light, so the function converts them.
    let eight = DeepBuffer::from_surface_as(&image, Transfer::Encoded);
    let only_8_bits = (deep.w, deep.h) == (image.w, image.h) && deep.rgba == eight.rgba;
    let rgba = if only_8_bits { DeepBuffer::from_surface_as(&image, Transfer::of(depth)) } else { deep };
    Version::from_deep(&conv, None, rgba)
}

/// The flattened document as float pixels in the transfer curve of the document. The result
/// does not depend on the color mode: a CMYK document gives its RGB rendition.
pub fn flat_pixels(session: &StudioSession) -> Result<DeepBuffer, String> {
    Ok(flatten(session)?.pixels())
}

/// The native channels of the flattened document, for the channels panel and for file
/// formats. The result is `None` in an RGB document.
pub fn flat_native(session: &StudioSession) -> Result<Option<NativeBuffer>, String> {
    Ok(flatten(session)?.native)
}

/// Brings an 8-bit image into the colors that the document mode can show. The compositor
/// calls it for a flat image, because blending can make a color that the mode does not have.
pub fn conform(session: &StudioSession, image: &mut Surface) -> Result<(), String> {
    use super::Space;
    if matches!(super::space_of(session), Space::Rgb | Space::Cmyk | Space::Cmy | Space::Lab) || image.w == 0 || image.h == 0 {
        return Ok(());
    }
    let tools = Tools::of(session);
    let v = Version::from_surface(&tools.conversion(session), image)?;
    image.data.clone_from(&v.copy.data);
    Ok(())
}
