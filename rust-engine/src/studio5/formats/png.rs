//! PNG files: an encoder with palettes, 16-bit samples and extra chunks, and a decoder with
//! limits.
//!
//! The encoder splits the pixel data into blocks of a fixed size and compresses them in
//! parallel. The result does not depend on the number of threads.

use std::io::Cursor;

use flate2::{Compress, Compression, FlushCompress, Status};
use image::codecs::png::PngDecoder;
use image::{DynamicImage, ImageDecoder};
use rayon::prelude::*;

use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::Surface;
use crate::studio5::zip::crc32;

pub const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Gray = 0,
    Rgb = 2,
    Indexed = 3,
    GrayAlpha = 4,
    Rgba = 6,
}

impl Color {
    fn channels(self) -> usize {
        match self {
            Color::Gray | Color::Indexed => 1,
            Color::GrayAlpha => 2,
            Color::Rgb => 3,
            Color::Rgba => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effort {
    /// A quick compression for temporary files and large documents.
    Fast,
    Normal,
    /// Tries several row filters and keeps the smallest result.
    Best,
}

/// The picture for the encoder.
pub struct Image<'a> {
    pub w: u32,
    pub h: u32,
    pub color: Color,
    /// Bits of one sample: 1, 2, 4, 8 or 16.
    pub depth: u8,
    /// Rows without filter bytes. Each row starts at a byte. 16-bit samples are big-endian.
    pub rows: &'a [u8],
    pub palette: &'a [[u8; 3]],
    /// Data of the `tRNS` chunk: the alpha values of the first palette entries.
    pub transparency: &'a [u8],
    /// Chunks between the header and the palette, for example `iCCP` and `pHYs`.
    pub chunks: Vec<([u8; 4], Vec<u8>)>,
}

impl<'a> Image<'a> {
    pub fn new(w: u32, h: u32, color: Color, depth: u8, rows: &'a [u8]) -> Self {
        Self { w, h, color, depth, rows, palette: &[], transparency: &[], chunks: Vec::new() }
    }

    /// The number of bytes of one row.
    pub fn stride(&self) -> usize {
        (self.w as usize * self.color.channels() * self.depth as usize).div_ceil(8)
    }

    pub fn encode(&self, effort: Effort) -> Result<Vec<u8>, String> {
        let stride = self.stride();
        if self.w == 0 || self.h == 0 || self.rows.len() != stride * self.h as usize {
            return Err("The PNG picture has the wrong size".into());
        }
        // Filters do not help palette pictures or samples with less than 8 bits.
        let plain = self.color == Color::Indexed || self.depth < 8;
        let step = (self.color.channels() * self.depth as usize / 8).max(1);
        let data = match effort {
            Effort::Best => {
                let filters: &[Filter] = if plain {
                    &[Filter::None, Filter::Sub, Filter::Up, Filter::Adaptive]
                } else {
                    &[Filter::None, Filter::Sub, Filter::Up, Filter::Average, Filter::Paeth, Filter::Adaptive]
                };
                let tries: Vec<Vec<u8>> =
                    filters.par_iter().map(|&f| zlib_stream(&filter_rows(self.rows, stride, step, f), 9)).collect();
                tries.into_iter().min_by_key(Vec::len).unwrap_or_default()
            }
            _ => {
                let filter = if plain { Filter::None } else { Filter::Adaptive };
                zlib(&filter_rows(self.rows, stride, step, filter), if effort == Effort::Fast { 2 } else { 6 })
            }
        };
        let mut out = SIGNATURE.to_vec();
        let mut head = Vec::with_capacity(13);
        head.extend_from_slice(&self.w.to_be_bytes());
        head.extend_from_slice(&self.h.to_be_bytes());
        head.extend_from_slice(&[self.depth, self.color as u8, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &head);
        for (kind, body) in &self.chunks {
            chunk(&mut out, kind, body);
        }
        if self.color == Color::Indexed {
            chunk(&mut out, b"PLTE", self.palette.as_flattened());
        }
        if !self.transparency.is_empty() {
            chunk(&mut out, b"tRNS", self.transparency);
        }
        // Some readers accept only chunks below 2 GiB, so write several.
        for part in data.chunks(1 << 30) {
            chunk(&mut out, b"IDAT", part);
        }
        chunk(&mut out, b"IEND", &[]);
        Ok(out)
    }
}

/// Appends one chunk with its length and check sum.
pub fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// The body of an `iCCP` chunk.
pub fn icc_chunk(profile: &[u8]) -> Vec<u8> {
    let mut body = b"ICC Profile\0\0".to_vec();
    body.extend_from_slice(&zlib(profile, 6));
    body
}

/// The body of a `pHYs` chunk for a resolution in pixels per inch.
pub fn resolution_chunk(ppi: f64) -> Vec<u8> {
    let n = ((ppi / 0.0254).round().clamp(1.0, i32::MAX as f64) as u32).to_be_bytes();
    [&n[..], &n[..], &[1]].concat()
}

/// Encodes straight-alpha RGBA pixels. An opaque picture is written without an alpha channel.
pub fn encode_surface(s: &Surface, effort: Effort, chunks: Vec<([u8; 4], Vec<u8>)>) -> Result<Vec<u8>, String> {
    if s.data.par_chunks(1 << 16).all(|c| c.chunks_exact(4).all(|p| p[3] == 255)) {
        let rgb: Vec<u8> = s.data.par_chunks(1 << 16).flat_map_iter(|c| c.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]])).collect();
        return Image { chunks, ..Image::new(s.w, s.h, Color::Rgb, 8, &rgb) }.encode(effort);
    }
    Image { chunks, ..Image::new(s.w, s.h, Color::Rgba, 8, &s.data) }.encode(effort)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Filter {
    None = 0,
    Sub = 1,
    Up = 2,
    Average = 3,
    Paeth = 4,
    /// The filter with the smallest sum of absolute differences, for each row.
    Adaptive,
}

fn filter_rows(rows: &[u8], stride: usize, step: usize, filter: Filter) -> Vec<u8> {
    let mut out = vec![0u8; (stride + 1) * (rows.len() / stride)];
    let zero = vec![0u8; stride];
    out.par_chunks_exact_mut(stride + 1).enumerate().for_each(|(y, dst)| {
        let row = &rows[y * stride..][..stride];
        let up = if y == 0 { &zero[..] } else { &rows[(y - 1) * stride..][..stride] };
        if filter != Filter::Adaptive {
            dst[0] = filter as u8;
            filter_row(&mut dst[1..], row, up, step, filter);
            return;
        }
        let mut best = u64::MAX;
        let mut buf = vec![0u8; stride];
        for f in [Filter::None, Filter::Sub, Filter::Up, Filter::Average, Filter::Paeth] {
            filter_row(&mut buf, row, up, step, f);
            let cost: u64 = buf.iter().map(|&b| (b as i8).unsigned_abs() as u64).sum();
            if cost < best {
                best = cost;
                dst[0] = f as u8;
                dst[1..].copy_from_slice(&buf);
            }
        }
    });
    out
}

fn filter_row(dst: &mut [u8], row: &[u8], up: &[u8], step: usize, filter: Filter) {
    let n = step.min(row.len());
    match filter {
        Filter::Sub => {
            dst[..n].copy_from_slice(&row[..n]);
            for ((d, &v), &left) in dst[n..].iter_mut().zip(&row[n..]).zip(row) {
                *d = v.wrapping_sub(left);
            }
        }
        Filter::Up => {
            for ((d, &v), &u) in dst.iter_mut().zip(row).zip(up) {
                *d = v.wrapping_sub(u);
            }
        }
        Filter::Average => {
            for i in 0..row.len() {
                let left = if i < step { 0 } else { row[i - step] as u16 };
                dst[i] = row[i].wrapping_sub(((left + up[i] as u16) / 2) as u8);
            }
        }
        Filter::Paeth => {
            for i in 0..row.len() {
                let (a, c) = if i < step { (0, 0) } else { (row[i - step] as i16, up[i - step] as i16) };
                let b = up[i] as i16;
                let (pa, pb, pc) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
                let p = if pa <= pb && pa <= pc {
                    a
                } else if pb <= pc {
                    b
                } else {
                    c
                };
                dst[i] = row[i].wrapping_sub(p as u8);
            }
        }
        Filter::None | Filter::Adaptive => dst.copy_from_slice(row),
    }
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    // 5552 is the largest number of bytes that cannot overflow 32 bits.
    for block in data.chunks(5552) {
        for &v in block {
            a += v as u32;
            b += a;
        }
        a %= 65_521;
        b %= 65_521;
    }
    b << 16 | a
}

fn deflate(data: &[u8], level: u32, last: bool) -> Vec<u8> {
    let mut z = Compress::new(Compression::new(level), false);
    // The space is enough for data that does not compress. The library writes a wrong stream
    // at level 1 if the output becomes full during a flush.
    let mut out = Vec::with_capacity(data.len() + data.len() / 64 + 256);
    let flush = if last { FlushCompress::Finish } else { FlushCompress::Sync };
    loop {
        let rest = &data[z.total_in() as usize..];
        let before = (z.total_in(), z.total_out());
        let status = z.compress_vec(rest, &mut out, flush);
        let full = out.len() == out.capacity();
        match status {
            Ok(Status::StreamEnd) => return out,
            // A sync flush is complete when the encoder leaves free space in the output.
            Ok(_) if !last && !full && z.total_in() as usize == data.len() => return out,
            Ok(_) if !full && before == (z.total_in(), z.total_out()) => return out,
            _ => out.reserve(out.capacity().max(1024)),
        }
    }
}

fn wrap_zlib(data: &[u8], level: u32, parts: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::with_capacity(parts.iter().map(Vec::len).sum::<usize>() + 6);
    out.extend_from_slice(&[0x78, if level >= 7 { 0xda } else { 0x9c }]);
    parts.iter().for_each(|p| out.extend_from_slice(p));
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// Compresses data in parallel blocks of 512 KiB.
pub fn zlib(data: &[u8], level: u32) -> Vec<u8> {
    const BLOCK: usize = 1 << 19;
    let count = data.len().div_ceil(BLOCK).max(1);
    let parts: Vec<Vec<u8>> = (0..count)
        .into_par_iter()
        .map(|i| deflate(&data[i * BLOCK..data.len().min((i + 1) * BLOCK)], level, i + 1 == count))
        .collect();
    wrap_zlib(data, level, &parts)
}

/// Compresses data as one block for the smallest size.
fn zlib_stream(data: &[u8], level: u32) -> Vec<u8> {
    wrap_zlib(data, level, &[deflate(data, level, true)])
}

/// A decoded picture. `deep` has 16-bit RGBA samples if the file has 16 bits per sample.
pub struct Decoded {
    pub surface: Surface,
    pub deep: Option<Vec<u16>>,
    pub icc: Option<Vec<u8>>,
}

/// Reads the size from the header.
pub fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let head = bytes.strip_prefix(SIGNATURE)?.get(..16)?;
    let n = |i: usize| u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    (&head[4..8] == b"IHDR").then(|| (n(8), n(12)))
}

/// Decodes a PNG file with sides up to 16384 pixels.
pub fn decode(bytes: &[u8]) -> Result<Decoded, String> {
    let error = |e: image::ImageError| format!("The PNG file is damaged: {e}");
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIM);
    limits.max_image_height = Some(MAX_DIM);
    limits.max_alloc = Some(3 << 30);
    let mut decoder = PngDecoder::with_limits(Cursor::new(bytes), limits).map_err(error)?;
    let icc = decoder.icc_profile().ok().flatten();
    let img = DynamicImage::from_decoder(decoder).map_err(error)?;
    let deep = match &img {
        DynamicImage::ImageLuma16(_) | DynamicImage::ImageLumaA16(_) | DynamicImage::ImageRgb16(_) | DynamicImage::ImageRgba16(_) => {
            Some(img.to_rgba16().into_raw())
        }
        _ => None,
    };
    let rgba = img.into_rgba8();
    let mut surface = Surface::blank(1, 1);
    (surface.w, surface.h) = rgba.dimensions();
    surface.data = rgba.into_raw();
    if surface.w == 0 || surface.h == 0 || surface.w > MAX_DIM || surface.h > MAX_DIM {
        return Err("The PNG file has a size that is not supported".into());
    }
    Ok(Decoded { surface, deep, icc })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize) -> Vec<u8> {
        let mut x = 0x9e37_79b9u32;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x >> 24) as u8
            })
            .collect()
    }

    #[test]
    fn zlib_blocks_join_into_one_stream() {
        use std::io::Read;
        for n in [0, 1, 5, 70_000, 1 << 19, (1 << 19) + 1, 1_700_000] {
            for data in [noise(n), vec![7; n], (0..n).map(|i| (i / 100) as u8).collect()] {
                for level in [1, 6, 9] {
                    let z = zlib(&data, level);
                    let mut back = Vec::new();
                    flate2::read::ZlibDecoder::new(&z[..]).read_to_end(&mut back).unwrap();
                    assert!(back == data, "{n} bytes, level {level}");
                }
            }
        }
    }

    #[test]
    fn every_color_type_and_depth_survives() {
        let (w, h) = (37u32, 11u32);
        for (color, depth) in [(Color::Gray, 1), (Color::Gray, 8), (Color::Gray, 16), (Color::GrayAlpha, 8), (Color::GrayAlpha, 16)]
            .into_iter()
            .chain([(Color::Rgb, 8), (Color::Rgb, 16), (Color::Rgba, 8), (Color::Rgba, 16)])
        {
            let stride = Image::new(w, h, color, depth, &[]).stride();
            let mut rows = noise(stride * h as usize);
            if depth == 1 {
                // The unused bits of the last byte must be zero for a comparison.
                rows.chunks_exact_mut(stride).for_each(|r| r[stride - 1] &= 0xf8);
            }
            for effort in [Effort::Fast, Effort::Normal, Effort::Best] {
                let png = Image::new(w, h, color, depth, &rows).encode(effort).unwrap();
                assert_eq!(dimensions(&png), Some((w, h)));
                let img = image::load_from_memory(&png).unwrap();
                match (color, depth) {
                    (Color::Rgba, 8) => assert_eq!(img.to_rgba8().as_raw(), &rows),
                    (Color::Rgb, 8) => assert_eq!(img.to_rgb8().as_raw(), &rows),
                    (Color::Rgba, 16) => {
                        let be: Vec<u8> = img.to_rgba16().as_raw().iter().flat_map(|v| v.to_be_bytes()).collect();
                        assert_eq!(be, rows);
                    }
                    (Color::Gray, 1) => {
                        let bits: Vec<u8> = rows.chunks_exact(stride).flat_map(|r| (0..w as usize).map(|x| (r[x / 8] >> (7 - x % 8) & 1) * 255)).collect();
                        assert_eq!(img.to_luma8().as_raw(), &bits);
                    }
                    _ => assert_eq!(img.width(), w),
                }
            }
        }
        assert!(Image::new(3, 3, Color::Rgb, 8, &[0; 5]).encode(Effort::Fast).is_err());
    }

    #[test]
    fn a_palette_picture_has_its_colors_and_alpha() {
        let palette = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [9, 9, 9]];
        // 5 pixels with 2 bits: 0 1 2 3 1
        let rows = [0b0001_1011, 0b0100_0000];
        let img = Image { palette: &palette, transparency: &[0, 128], ..Image::new(5, 1, Color::Indexed, 2, &rows) };
        let s = decode(&img.encode(Effort::Best).unwrap()).unwrap().surface;
        assert_eq!(s.data, [255, 0, 0, 0, 0, 255, 0, 128, 0, 0, 255, 255, 9, 9, 9, 255, 0, 255, 0, 128]);
    }

    #[test]
    fn profile_resolution_and_damage() {
        let mut s = Surface::blank(3, 2);
        s.data.copy_from_slice(&noise(24));
        let icc = noise(500);
        let chunks = vec![(*b"iCCP", icc_chunk(&icc)), (*b"pHYs", resolution_chunk(300.0))];
        let png = encode_surface(&s, Effort::Normal, chunks).unwrap();
        let d = decode(&png).unwrap();
        assert_eq!(d.surface.data, s.data);
        assert_eq!(d.icc.as_deref(), Some(&icc[..]));
        assert!(d.deep.is_none());
        assert!(png.windows(13).any(|w| w == [b'p', b'H', b'Y', b's', 0, 0, 0x2e, 0x23, 0, 0, 0x2e, 0x23, 1]), "300 ppi is 11811 pixels per meter");
        for n in 0..png.len() {
            let _ = decode(&png[..n]);
            let mut b = png.clone();
            b[n] ^= 0x41;
            let _ = decode(&b);
        }
        assert!(decode(b"").is_err());
        let opaque = Surface::new(4, 4, crate::rt_core::color::Rgba8::new(1, 2, 3, 255));
        let png = encode_surface(&opaque, Effort::Best, Vec::new()).unwrap();
        assert_eq!(png[25], Color::Rgb as u8, "no alpha channel for an opaque picture");
        assert_eq!(decode(&png).unwrap().surface.data, opaque.data);
    }
}
