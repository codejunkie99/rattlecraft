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
use crate::studio5::compositor::composite_output_deep;
use crate::studio5::layout::artboards;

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

/// True when a flat image has the float values of one layer. The compositor multiplies and divides by alpha, so a small
/// error is possible. It draws no value below 0.
fn same_values(flat: &DeepBuffer, layer: &DeepBuffer) -> bool {
    let near = |a: f32, b: f32| (a - b.max(0.0)).abs() <= 1.0e-5 * (1.0 + b.abs());
    (flat.w, flat.h, flat.rgba.len()) == (layer.w, layer.h, layer.rgba.len())
        && flat.rgba.par_chunks(1 << 16).zip(layer.rgba.par_chunks(1 << 16)).all(|(a, b)| {
            let mut pixels = a.chunks_exact(4).zip(b.chunks_exact(4));
            pixels.all(|(p, q)| near(p[3], q[3]) && (p[3] <= 0.0 || (0..3).all(|c| near(p[c], q[c]))))
        })
}

/// Flattens the document.
///
/// When one layer alone gives the complete image, the result is the exact content of this
/// layer. So a file that opens and saves without a change keeps each bit.
pub(super) fn flatten(session: &StudioSession) -> Result<Version, String> {
    let image = session.composite_output();
    let doc = &session.doc;
    let depth = depth_of(session);
    // The 8-bit image does not show a change of less than one level, and it does not show a change above white. When other
    // layers can make such a change, the float values decide. A document with artboards has only 8 bits here.
    let others = doc.layers.iter().filter(|l| l.flags.visible).count() > 1;
    let compare = depth != BitDepth::U8 && others && artboards::live(session, doc).is_empty();
    let flat = if compare { Some(composite_output_deep(session)) } else { None };
    let full = doc
        .layers
        .iter()
        .rev()
        .filter(|l| l.flags.visible && l.has_pixels && (l.offset_x, l.offset_y) == (0, 0) && (l.pixels.w, l.pixels.h) == (doc.w, doc.h));
    for layer in full.take(4) {
        if looks_equal(&image, &layer.pixels)
            && let Some(v) = current(session, layer.id)?
            && flat.as_ref().is_none_or(|f| same_values(f, &v.pixels()))
        {
            return Ok(v);
        }
    }
    let tools = Tools::of(session);
    let conv = tools.conversion(session);
    if depth == BitDepth::U8 {
        return Version::from_surface(&conv, &image);
    }
    let deep = flat.unwrap_or_else(|| composite_output_deep(session));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::doc::Layer;
    use crate::studio5::deep::store;

    #[test]
    fn a_layer_with_a_change_above_white_is_in_the_flat_image() {
        let mut s = StudioSession::new_blank("t", 8, 8, Rgba8::white());
        s.bit_depth = BitDepth::F32;
        let id = s.doc.layers[0].id;
        store(&mut s, id, DeepBuffer::new(8, 8, [7.5, 7.5, 7.5, 1.0].repeat(64)).unwrap()).unwrap();
        assert_eq!(flat_pixels(&s).unwrap().get(2, 2), [7.5, 7.5, 7.5, 1.0]);
        // The 8-bit image is white with and without this layer.
        s.doc.add_layer(Layer::new_raster(0, b"paint", 4, 4, Rgba8::white()));
        let flat = flat_pixels(&s).unwrap();
        for (x, want) in [(2, 1.0), (6, 7.5)] {
            assert!((flat.get(x, x)[0] - want).abs() < 1e-4, "{:?} at {x}", flat.get(x, x));
        }
    }
}
