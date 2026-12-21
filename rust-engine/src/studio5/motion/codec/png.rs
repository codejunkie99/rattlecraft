//! PNG image data: row filters, compression and chunks. The APNG writer, the MOV writer and the
//! store for video frames use these functions.

use std::io::Write;

use flate2::write::ZlibEncoder;
use flate2::{Compression, Crc};
use rayon::prelude::*;

use crate::rt_core::raster::Surface;

pub const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// The pixel formats that this writer uses. All have 8 bits per channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    Rgb,
    Palette,
    Rgba,
}

impl Color {
    pub fn channels(self) -> usize {
        match self {
            Color::Rgb => 3,
            Color::Palette => 1,
            Color::Rgba => 4,
        }
    }

    /// The color type in the `IHDR` chunk.
    pub fn code(self) -> u8 {
        match self {
            Color::Rgb => 2,
            Color::Palette => 3,
            Color::Rgba => 6,
        }
    }
}

/// Adds a chunk with its length and check sum.
pub fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], parts: &[&[u8]]) {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    out.extend_from_slice(&(len as u32).to_be_bytes());
    let mut crc = Crc::new();
    crc.update(kind);
    out.extend_from_slice(kind);
    for p in parts {
        crc.update(p);
        out.extend_from_slice(p);
    }
    out.extend_from_slice(&crc.sum().to_be_bytes());
}

pub fn header(out: &mut Vec<u8>, w: u32, h: u32, color: Color) {
    chunk(out, b"IHDR", &[&w.to_be_bytes(), &h.to_be_bytes(), &[8, color.code(), 0, 0, 0]]);
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i32 + b as i32 - c as i32;
    let (pa, pb, pc) = ((p - a as i32).abs(), (p - b as i32).abs(), (p - c as i32).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Filters rows and compresses them: the content of an `IDAT` chunk. `rows` has `stride` bytes
/// for each row. Palette images use no filter, because their numbers have no order.
pub fn compress(rows: &[u8], stride: usize, color: Color, level: u32) -> Vec<u8> {
    let bpp = color.channels();
    let count = rows.len() / stride;
    let mut filtered = vec![0u8; (stride + 1) * count];
    filtered.par_chunks_mut(stride + 1).enumerate().for_each(|(y, out)| {
        let row = &rows[y * stride..][..stride];
        if color == Color::Palette {
            out[1..].copy_from_slice(row);
            return;
        }
        let zero = Vec::new();
        let up: &[u8] = if y == 0 { &zero } else { &rows[(y - 1) * stride..][..stride] };
        let mut best = u64::MAX;
        let mut line = vec![0u8; stride];
        for filter in 0..5u8 {
            let mut cost = 0u64;
            for i in 0..stride {
                let a = if i >= bpp { row[i - bpp] } else { 0 };
                let b = up.get(i).copied().unwrap_or(0);
                let c = if i >= bpp { up.get(i - bpp).copied().unwrap_or(0) } else { 0 };
                let predicted = match filter {
                    0 => 0,
                    1 => a,
                    2 => b,
                    3 => ((a as u16 + b as u16) / 2) as u8,
                    _ => paeth(a, b, c),
                };
                let v = row[i].wrapping_sub(predicted);
                line[i] = v;
                cost += (v as i8).unsigned_abs() as u64;
            }
            // The smallest sum of differences is the usual estimate for the best compression.
            if cost < best {
                best = cost;
                out[0] = filter;
                out[1..].copy_from_slice(&line);
            }
        }
    });
    zlib(&filtered, level)
}

pub fn zlib(data: &[u8], level: u32) -> Vec<u8> {
    let mut z = ZlibEncoder::new(Vec::with_capacity(data.len() / 3 + 64), Compression::new(level.min(9)));
    // A write into a `Vec` cannot fail.
    let _ = z.write_all(data);
    z.finish().unwrap_or_default()
}

/// Copies a rectangle of pixels as rows with 3 or 4 channels.
pub fn rows(s: &Surface, x: u32, y: u32, w: u32, h: u32, color: Color) -> Vec<u8> {
    let mut out = Vec::with_capacity(w as usize * h as usize * color.channels());
    for row in y..y + h {
        let line = &s.data[(row as usize * s.w as usize + x as usize) * 4..][..w as usize * 4];
        match color {
            Color::Rgba => out.extend_from_slice(line),
            _ => line.chunks_exact(4).for_each(|p| out.extend_from_slice(&p[..3])),
        }
    }
    out
}

pub fn is_opaque(s: &Surface) -> bool {
    s.data.par_chunks(1 << 16).all(|c| c.chunks_exact(4).all(|p| p[3] == 255))
}

/// A complete PNG file. An opaque picture has no alpha channel.
pub fn encode(s: &Surface, level: u32) -> Vec<u8> {
    encode_as(s, if is_opaque(s) { Color::Rgb } else { Color::Rgba }, level)
}

pub fn encode_as(s: &Surface, color: Color, level: u32) -> Vec<u8> {
    let data = compress(&rows(s, 0, 0, s.w, s.h, color), s.w as usize * color.channels(), color, level);
    let mut out = SIGNATURE.to_vec();
    header(&mut out, s.w, s.h, color);
    for part in data.chunks(1 << 30) {
        chunk(&mut out, b"IDAT", &[part]);
    }
    chunk(&mut out, b"IEND", &[]);
    out
}

/// Reads a picture file with the `image` library. `limit` is the largest number of pixels.
pub fn decode(bytes: &[u8], format: image::ImageFormat, limit: u64) -> Result<Surface, String> {
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(limit.saturating_mul(16).saturating_add(1 << 20));
    reader.limits(limits);
    let img = reader.decode().map_err(|e| format!("Cannot read the picture: {e}"))?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || w as u64 * h as u64 > limit {
        return Err(format!("A picture with {w} x {h} pixels is not possible here"));
    }
    Ok(Surface { w, h, fmt: crate::rt_core::color::PixelFormat::rgba8(), data: img.into_rgba8().into_raw() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn noise(w: u32, h: u32, alpha: bool) -> Surface {
        let mut s = Surface::new(w, h, Rgba8::white());
        let mut n = 12345u32;
        for p in s.data.chunks_exact_mut(4) {
            for c in p.iter_mut().take(if alpha { 4 } else { 3 }) {
                n = n.wrapping_mul(1664525).wrapping_add(1013904223);
                *c = (n >> 24) as u8;
            }
        }
        s
    }

    #[test]
    fn files_are_lossless() {
        for (w, h) in [(1, 1), (1, 9), (17, 3), (64, 40)] {
            for alpha in [false, true] {
                let s = noise(w, h, alpha);
                let back = decode(&encode(&s, 4), image::ImageFormat::Png, 1 << 20).unwrap();
                assert_eq!((back.w, back.h, &back.data), (w, h, &s.data), "{w} x {h} {alpha}");
            }
        }
        let s = noise(5, 5, false);
        assert_eq!(encode(&s, 1)[25], 2, "an opaque picture is RGB");
        assert_eq!(encode(&noise(5, 5, true), 1)[25], 6);
    }

    #[test]
    fn a_smooth_picture_compresses_well() {
        let mut s = Surface::new(200, 200, Rgba8::white());
        for y in 0..200 {
            for x in 0..200 {
                s.set_pixel(x, y, Rgba8::new(x as u8, y as u8, (x / 2 + y / 2) as u8, 255));
            }
        }
        assert!(encode(&s, 6).len() < 4000, "{}", encode(&s, 6).len());
    }

    #[test]
    fn damaged_or_too_large_files_give_an_error() {
        let file = encode(&noise(6, 5, true), 6);
        for n in 0..file.len() - 12 {
            assert!(decode(&file[..n], image::ImageFormat::Png, 1 << 20).is_err(), "{n}");
        }
        assert!(decode(&file, image::ImageFormat::Png, 29).is_err(), "more pixels than the limit");
        assert!(decode(&file, image::ImageFormat::Png, 30).is_ok());
    }
}
