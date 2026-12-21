//! File formats with 16-bit and floating point channels.
//!
//! A file opens in its own mode and depth: a gray TIFF file gives a grayscale document and an
//! OpenEXR file gives a 32-bit document. Files with only 8-bit RGB data stay with the base
//! decoders, except TIFF.

use rayon::prelude::*;
use serde_json::Value;

use super::native::{NativeBuffer, Samples, Space};
use super::pixels::{Planes, Transfer, decode as to_linear, encode as to_encoded};
use super::resample::{self, Kernel};
use super::sync::store_native;
use super::{Mode, base_mode, depth_of, flat, mode_of, palette_of, remember};
use crate::rt_core::color::{BitDepth, Rgba8};
use crate::rt_core::doc::Document;
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::Mask8;
use crate::session::StudioSession;
use crate::studio5::SaveRequest;
use crate::studio5::params::Params;

pub mod exr;
mod piz;
pub mod png;
pub mod simple;
#[cfg(test)]
mod tests;
pub mod tiff;

/// A decoded file. The channels are interleaved, with straight alpha at the end. Integer RGB
/// and gray values are encoded, and floating point values are linear light.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub native: NativeBuffer,
    /// Pixels per inch.
    pub ppi: Option<f64>,
    /// Channels that are not colors and not transparency, in 8 bits.
    pub extra: Vec<Vec<u8>>,
}

impl Image {
    fn new(w: usize, h: usize, space: Space, samples: Samples) -> Self {
        Self { native: NativeBuffer { w: w as u32, h: h as u32, space, samples }, ppi: None, extra: Vec::new() }
    }
}

/// Checks the size of an image before the decoder allocates memory. `raw` is the number of
/// bytes in each row of the file data. No compression method of these formats makes data more
/// than about 1100 times smaller.
fn check_size(w: u64, h: u64, raw: u64, file: usize) -> Result<(usize, usize), String> {
    if w == 0 || h == 0 {
        return Err("The image has no pixels".into());
    }
    if w > MAX_DIM as u64 || h > MAX_DIM as u64 {
        return Err(format!("The image has {w}x{h} pixels. Each side can have {MAX_DIM}."));
    }
    if raw.saturating_mul(h) > (file as u64).saturating_mul(1100).saturating_add(65536) {
        return Err(format!("The file is too short for {w}x{h} pixels"));
    }
    Ok((w as usize, h as usize))
}

/// Decodes a file that this area handles. `None` means that another decoder takes the file.
pub fn decode(bytes: &[u8]) -> Option<Result<Image, String>> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => png::decode(bytes),
        [b'I', b'I', 42 | 43, 0, ..] | [b'M', b'M', 0, 42 | 43, ..] => tiff::decode(bytes),
        [0x76, 0x2f, 0x31, 0x01, ..] => Some(exr::decode(bytes)),
        [b'#', b'?', ..] => Some(simple::decode_hdr(bytes)),
        [b'P', b'F' | b'f', c, ..] if c.is_ascii_whitespace() => Some(simple::decode_pfm(bytes)),
        [b'P', b'1'..=b'7', c, ..] if c.is_ascii_whitespace() || *c == b'#' => simple::decode_pnm(bytes),
        _ => None,
    }
}

/// Opens a file as a new document.
pub(super) fn open(session: &mut StudioSession, name: &str, bytes: &[u8]) -> Option<Result<(), String>> {
    let image = match decode(bytes)? {
        Ok(v) => v,
        Err(e) => return Some(Err(e)),
    };
    Some(install(session, name, image))
}

fn install(session: &mut StudioSession, name: &str, image: Image) -> Result<(), String> {
    let native = image.native;
    native.check()?;
    let (w, h, space, depth) = (native.w, native.h, native.space, native.samples.depth());
    let mode = match space {
        Space::Rgb => Mode::Rgb,
        Space::Gray => Mode::Gray,
        Space::Cmyk => Mode::Cmyk,
        Space::Lab => Mode::Lab,
        Space::Bitmap => Mode::Bitmap,
        Space::Cmy | Space::Indexed => return Err("The file has an unknown color space".into()),
    };
    let mut doc = Document::new(w, h, Rgba8::new(255, 255, 255, 255));
    if let Some(ppi) = image.ppi.filter(|v| v.is_finite()) {
        doc.ppi = ppi.round().clamp(1.0, 9600.0) as u32;
    }
    let id = doc.layers[0].id;
    session.replace_document(doc, name, None);
    session.color_mode = base_mode(mode, space);
    session.bit_depth = depth;
    session.indexed_palette.clear();
    (session.doc.mode, session.doc.depth) = (session.color_mode, depth);
    (session.v5.deep.mode, session.v5.deep.space) = (mode, space);
    store_native(session, id, native)?;
    if let Some(l) = session.doc.layers.first_mut()
        && l.pixels.data.par_chunks(1 << 16).any(|c| c.chunks_exact(4).any(|p| p[3] != 255))
    {
        l.name = b"Layer 0".to_vec();
    }
    for (i, data) in image.extra.into_iter().enumerate().filter(|(_, d)| d.len() == w as usize * h as usize) {
        session.alpha_channels.push(crate::studio_pro3::AlphaChannel {
            name: format!("Alpha {}", i + 1),
            mask: Mask8 { w, h, data },
            visible: false,
            tint: Rgba8::new(255, 0, 0, 128),
        });
    }
    remember(session);
    Ok(())
}

/// The channels at another depth. RGB and gray values change between encoded values (8 and
/// 16 bits) and linear light (32 bits).
pub(super) fn at_depth(n: &NativeBuffer, depth: BitDepth) -> NativeBuffer {
    let (from, to) = (Transfer::of(n.samples.depth()), Transfer::of(depth));
    if from == to || !matches!(n.space, Space::Rgb | Space::Gray) {
        return n.with_depth(depth);
    }
    let f = if to == Transfer::Linear { to_linear } else { to_encoded };
    let mut p = n.to_planes();
    let k = p.n - 1;
    p.for_rows(|_, row| row.chunks_exact_mut(k + 1).for_each(|v| v[..k].iter_mut().for_each(|v| *v = f(*v))));
    NativeBuffer::from_planes(&p, n.space, depth)
}

/// Puts the image on white, for formats without transparency.
fn on_white(n: &NativeBuffer) -> NativeBuffer {
    let mut p = n.to_planes();
    if p.is_opaque() {
        return n.clone();
    }
    let k = p.n - 1;
    p.for_rows(|_, row| {
        for v in row.chunks_exact_mut(k + 1) {
            let a = v[k];
            v[..k].iter_mut().for_each(|v| *v = *v * a + 1.0 - a);
            v[k] = 1.0;
        }
    });
    NativeBuffer::from_planes(&p, n.space, n.samples.depth())
}

fn scaled(n: NativeBuffer, percent: u32) -> Result<NativeBuffer, String> {
    if percent == 100 {
        return Ok(n);
    }
    let size = |v: u32| (v as u64 * percent.clamp(1, 1600) as u64 / 100).max(1);
    let (w, h) = (size(n.w), size(n.h));
    if w > MAX_DIM as u64 || h > MAX_DIM as u64 {
        return Err(format!("The scaled image has {w}x{h} pixels. Each side can have {MAX_DIM}."));
    }
    // Positions in a color table and bits have no values between them.
    let kernel = if matches!(n.space, Space::Indexed | Space::Bitmap) { Kernel::Nearest } else { Kernel::Bicubic };
    Ok(NativeBuffer::from_planes(&resample::resize(&n.to_planes(), w as usize, h as usize, kernel), n.space, n.samples.depth()))
}

/// The number of bits in the file, from the parameter `bits`.
fn bits(params: &Value, default: BitDepth, allowed: &[u32]) -> Result<BitDepth, String> {
    let p = Params(params);
    if !p.has("bits") {
        return Ok(default);
    }
    match p.u32("bits", 0, 0..=64)? {
        8 if allowed.contains(&8) => Ok(BitDepth::U8),
        16 if allowed.contains(&16) => Ok(BitDepth::U16),
        32 if allowed.contains(&32) => Ok(BitDepth::F32),
        n => Err(format!("`bits` is {n}, but this format has {allowed:?}")),
    }
}

/// Encodes the document. `None` means that another encoder takes the request.
pub(super) fn save(session: &StudioSession, request: &SaveRequest) -> Option<Result<Vec<u8>, String>> {
    let plain =
        mode_of(session) == Mode::Rgb && depth_of(session) == BitDepth::U8 && !request.params.get("bits").is_some_and(|b| b.as_u64() != Some(8));
    match request.ext {
        "png" | "pnm" | "ppm" | "pgm" if plain => None,
        // The formats area changes a document with colors to gray.
        "pgm" if mode_of(session) != Mode::Gray => None,
        "png" | "tif" | "tiff" | "exr" | "hdr" | "pfm" | "pnm" | "ppm" | "pgm" | "pbm" | "pam" => Some(encode(session, request)),
        _ => None,
    }
}

fn encode(session: &StudioSession, request: &SaveRequest) -> Result<Vec<u8>, String> {
    let version = flat::flatten(session)?;
    let depth = depth_of(session);
    let mode = mode_of(session);
    let ppi = session.doc.ppi as f64;
    // The gray channel of a duotone and the inks of a multichannel document do not show the
    // colors, so these modes use RGB.
    let native = version.native.clone().filter(|_| !matches!(mode, Mode::Duotone | Mode::Multichannel | Mode::Rgb));
    let rgb = || NativeBuffer::from_planes(&Planes::from(version.pixels()), Space::Rgb, depth);
    let light = |n: NativeBuffer| -> Result<NativeBuffer, String> { Ok(at_depth(&scaled(n, request.scale_pct)?, BitDepth::F32)) };
    let gray_or_rgb = || native.clone().filter(|n| n.space == Space::Gray).unwrap_or_else(rgb);
    match request.ext {
        "exr" => exr::encode(&light(gray_or_rgb())?, &exr::Options::from_params(request.params)?),
        "hdr" => simple::encode_hdr(&light(on_white(&rgb()))?),
        "pfm" => simple::encode_pfm(&light(on_white(&gray_or_rgb()))?),
        "tif" | "tiff" => {
            let n = scaled(native.unwrap_or_else(rgb), request.scale_pct)?;
            let n = if matches!(n.space, Space::Indexed | Space::Bitmap) { n } else { at_depth(&n, bits(request.params, depth, &[8, 16, 32])?) };
            tiff::encode(&n, &palette_of(session), ppi, &tiff::Options::from_params(request.params)?)
        }
        "png" => {
            let n =
                scaled(native.filter(|n| matches!(n.space, Space::Gray | Space::Indexed | Space::Bitmap)).unwrap_or_else(rgb), request.scale_pct)?;
            let default = if depth == BitDepth::U8 { BitDepth::U8 } else { BitDepth::U16 };
            let n = if matches!(n.space, Space::Indexed | Space::Bitmap) { n } else { at_depth(&n, bits(request.params, default, &[8, 16])?) };
            png::encode(&n, &palette_of(session), ppi)
        }
        ext => {
            let bitmap = native.clone().filter(|n| n.space == Space::Bitmap && matches!(ext, "pbm" | "pnm"));
            let n = match (ext, bitmap) {
                (_, Some(n)) => n,
                ("pbm", None) => return Err("A PBM file has only black and white. Change the document to Bitmap mode.".into()),
                ("ppm", None) => rgb(),
                ("pgm", None) if native.as_ref().is_none_or(|n| n.space != Space::Gray) => {
                    return Err("A PGM file has only gray values. Change the document to Grayscale mode, or use PPM.".into());
                }
                _ => gray_or_rgb(),
            };
            let n = scaled(if ext == "pam" { n } else { on_white(&n) }, request.scale_pct)?;
            let default = if depth == BitDepth::U8 { BitDepth::U8 } else { BitDepth::U16 };
            let n = if n.space == Space::Bitmap { n } else { at_depth(&n, bits(request.params, default, &[8, 16])?) };
            simple::encode_pnm(&n, ext == "pam")
        }
    }
}
