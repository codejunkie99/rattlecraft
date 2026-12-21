//! PNG files with 16 bits per channel, and gray, indexed and bitmap files.

use std::io::Write;
use std::sync::Arc;

use flate2::{Compress, Compression, FlushCompress, Status};
use image::{DynamicImage, ImageFormat};
use rayon::prelude::*;

use super::super::native::{NativeBuffer, Samples, Space};
use super::{Image, check_size};

/// Finds the data of the first chunk with this name before the pixels.
fn chunk<'a>(b: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    let mut at = 8usize;
    loop {
        let len = u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize;
        let kind = b.get(at + 4..at + 8)?;
        let data = b.get(at + 8..at.checked_add(8)?.checked_add(len)?)?;
        if kind == name {
            return Some(data);
        }
        if kind == b"IDAT" {
            return None;
        }
        at += 12 + len;
    }
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Decodes a 16-bit file. Files with fewer bits give `None`: the base decoder opens them.
pub fn decode(b: &[u8]) -> Option<Result<Image, String>> {
    let head = chunk(b, b"IHDR").filter(|h| h.len() == 13)?;
    if head[8] != 16 {
        return None;
    }
    let channels = [1, 0, 3, 0, 2, 0, 4].get(head[9] as usize).copied().unwrap_or(4) as u64;
    let (w, h) = (u32_at(head, 0)? as u64, u32_at(head, 4)? as u64);
    if let Err(e) = check_size(w, h, w * channels * 2, b.len()) {
        return Some(Err(e));
    }
    let image = match image::load_from_memory_with_format(b, ImageFormat::Png) {
        Ok(v) => v,
        Err(e) => return Some(Err(format!("The PNG file is damaged: {e}"))),
    };
    let (w, h) = (image.width() as usize, image.height() as usize);
    let opaque = |v: Vec<u16>, n: usize| v.chunks_exact(n).flat_map(|p| p.iter().copied().chain([65535])).collect::<Vec<u16>>();
    let (space, data) = match image {
        DynamicImage::ImageLuma16(v) => (Space::Gray, opaque(v.into_raw(), 1)),
        DynamicImage::ImageLumaA16(v) => (Space::Gray, v.into_raw()),
        DynamicImage::ImageRgb16(v) => (Space::Rgb, opaque(v.into_raw(), 3)),
        other => (Space::Rgb, other.into_rgba16().into_raw()),
    };
    let mut out = Image::new(w, h, space, Samples::U16(Arc::new(data)));
    // Unit 1 is pixels per meter.
    out.ppi = chunk(b, b"pHYs").filter(|d| d.len() == 9 && d[8] == 1).and_then(|d| u32_at(d, 0)).map(|v| v as f64 * 0.0254);
    Some(Ok(out))
}

/// Compresses data into a zlib stream. The parts are independent, so the function uses all
/// processors and the result does not depend on their number.
pub(in crate::studio5::deep) fn zlib(data: &[u8]) -> Result<Vec<u8>, String> {
    const PART: usize = 1 << 18;
    let count = data.len().div_ceil(PART).max(1);
    let parts: Vec<Vec<u8>> = (0..count)
        .into_par_iter()
        .map(|i| {
            let part = &data[i * PART..data.len().min((i + 1) * PART)];
            let mut c = Compress::new(Compression::new(6), false);
            let mut out = Vec::with_capacity(part.len() / 2 + 1024);
            let flush = if i + 1 == count { FlushCompress::Finish } else { FlushCompress::Sync };
            loop {
                let used = c.total_in() as usize;
                let before = out.len();
                let status = c.compress_vec(&part[used..], &mut out, flush).map_err(|e| e.to_string())?;
                let full = out.len() == out.capacity();
                match status {
                    Status::StreamEnd => return Ok(out),
                    // A sync flush is complete when the function did not fill the buffer.
                    _ if flush == FlushCompress::Sync && c.total_in() as usize == part.len() && !full => return Ok(out),
                    _ if out.len() == before && !full => return Err("The compression stopped".to_string()),
                    _ => out.reserve(out.len().max(1024)),
                }
            }
        })
        .collect::<Result<_, String>>()?;
    let mut out = vec![0x78, 0x9c];
    parts.iter().for_each(|p| out.extend(p));
    let (mut a, mut b) = (1u32, 0u32);
    for c in data.chunks(5552) {
        c.iter().for_each(|v| {
            a += *v as u32;
            b += a;
        });
        (a, b) = (a % 65521, b % 65521);
    }
    out.extend((b << 16 | a).to_be_bytes());
    Ok(out)
}

/// Selects for each row the filter with the smallest sum of differences.
fn filtered(rows: &[u8], len: usize, bpp: usize, plain: bool) -> Vec<u8> {
    let mut out = vec![0u8; rows.len() / len * (len + 1)];
    let zero = vec![0u8; len];
    out.par_chunks_exact_mut(len + 1).enumerate().for_each(|(y, o)| {
        let row = &rows[y * len..(y + 1) * len];
        let up = if y == 0 { &zero[..] } else { &rows[(y - 1) * len..y * len] };
        if plain {
            o[1..].copy_from_slice(row);
            return;
        }
        let left = |v: &[u8], x: usize| if x >= bpp { v[x - bpp] } else { 0 };
        let value = |kind: u8, x: usize| {
            let (a, b, c) = (left(row, x) as i32, up[x] as i32, left(up, x) as i32);
            let p = match kind {
                0 => 0,
                1 => a,
                2 => b,
                3 => (a + b) / 2,
                _ => {
                    let (pa, pb, pc) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
            };
            row[x].wrapping_sub(p as u8)
        };
        let cost = |kind: u8| (0..len).map(|x| (value(kind, x) as i8).unsigned_abs() as u64).sum::<u64>();
        let best = (0..5u8).min_by_key(|k| cost(*k)).unwrap_or(0);
        o[0] = best;
        o[1..].iter_mut().enumerate().for_each(|(x, o)| *o = value(best, x));
    });
    out
}

/// The CRC of a chunk, from the crate that makes the gzip checksum.
fn crc(parts: [&[u8]; 2]) -> u32 {
    let mut c = flate2::Crc::new();
    parts.iter().for_each(|p| c.update(p));
    c.sum()
}

fn write_chunk(out: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) -> Result<(), String> {
    let len = u32::try_from(data.len()).map_err(|_| "The PNG file is too large")?;
    let mut put = |b: &[u8]| out.write_all(b).map_err(|e| e.to_string());
    put(&len.to_be_bytes())?;
    put(name)?;
    put(data)?;
    put(&crc([name, data]).to_be_bytes())
}

/// Packs values with fewer than 8 bits into rows of bytes.
pub(super) fn pack(values: impl Iterator<Item = u8>, w: usize, bits: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, v) in values.enumerate() {
        let x = i % w;
        if x * bits % 8 == 0 {
            out.push(0);
        }
        if let Some(b) = out.last_mut() {
            *b |= v << (8 - bits - x * bits % 8);
        }
    }
    out
}

pub fn encode(n: &NativeBuffer, palette: &[[u8; 3]], ppi: f64) -> Result<Vec<u8>, String> {
    let (w, k) = (n.w as usize, n.space.colors());
    let mut table: Vec<[u8; 3]> = Vec::new();
    let mut clear = None;
    let (color, bits, rows): (u8, usize, Vec<u8>) = match (&n.samples, n.space) {
        (Samples::U8(v), Space::Indexed) => {
            table = palette.to_vec();
            if v.chunks_exact(2).any(|p| p[1] < 128) {
                if table.len() < 256 {
                    table.push([255; 3]);
                    clear = Some(table.len() - 1);
                } else {
                    return encode(&expand(n, palette), &[], ppi);
                }
            }
            let bits = match table.len() {
                0..=2 => 1,
                3..=4 => 2,
                5..=16 => 4,
                _ => 8,
            };
            let last = table.len().saturating_sub(1);
            let index = v.chunks_exact(2).map(|p| clear.filter(|_| p[1] < 128).unwrap_or(p[0] as usize).min(last) as u8);
            (3, bits, pack(index, w, bits))
        }
        (Samples::U8(v), Space::Bitmap) if v.chunks_exact(2).all(|p| p[1] == 255) => {
            (0, 1, pack(v.chunks_exact(2).map(|p| u8::from(p[0] >= 128)), w, 1))
        }
        (samples, Space::Gray | Space::Rgb | Space::Bitmap) => {
            let alpha = match samples {
                Samples::U8(v) => v.par_chunks_exact(k + 1).any(|p| p[k] != 255),
                Samples::U16(v) => v.par_chunks_exact(k + 1).any(|p| p[k] != 65535),
                Samples::F32(_) => return Err("A PNG file has 16 bits at most".into()),
            };
            let used = if alpha { k + 1 } else { k };
            let rows: Vec<u8> = match samples {
                Samples::U16(v) => v.chunks_exact(k + 1).flat_map(|p| p[..used].iter().flat_map(|v| v.to_be_bytes())).collect(),
                Samples::U8(v) => v.chunks_exact(k + 1).flat_map(|p| p[..used].iter().copied()).collect(),
                Samples::F32(_) => Vec::new(),
            };
            let bits = if matches!(samples, Samples::U16(_)) { 16 } else { 8 };
            ((if k == 3 { 2 } else { 0 }) + if alpha { 4 } else { 0 }, bits, rows)
        }
        _ => return Err("The PNG format does not support this color mode".into()),
    };
    let samples = [1, 0, 3, 1, 2, 0, 4][color as usize];
    let len = (w * samples * bits).div_ceil(8);
    let mut out = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
    let mut head = Vec::from(n.w.to_be_bytes());
    head.extend(n.h.to_be_bytes());
    head.extend([bits as u8, color, 0, 0, 0]);
    write_chunk(&mut out, b"IHDR", &head)?;
    let meter = (ppi / 0.0254).round().clamp(1.0, 4e9) as u32;
    write_chunk(&mut out, b"pHYs", &[&meter.to_be_bytes()[..], &meter.to_be_bytes(), &[1]].concat())?;
    if !table.is_empty() {
        write_chunk(&mut out, b"PLTE", &table.concat())?;
    }
    if let Some(i) = clear {
        let mut t = vec![255u8; i];
        t.push(0);
        write_chunk(&mut out, b"tRNS", &t)?;
    }
    write_chunk(&mut out, b"IDAT", &zlib(&filtered(&rows, len, (samples * bits / 8).max(1), bits < 8 || color == 3))?)?;
    write_chunk(&mut out, b"IEND", &[])?;
    Ok(out)
}

/// Replaces the positions in the color table by colors.
pub(super) fn expand(n: &NativeBuffer, palette: &[[u8; 3]]) -> NativeBuffer {
    let Samples::U8(v) = &n.samples else { return n.clone() };
    let data = v.chunks_exact(2).flat_map(|p| {
        let c = palette.get(p[0] as usize).copied().unwrap_or_default();
        [c[0], c[1], c[2], p[1]]
    });
    NativeBuffer { w: n.w, h: n.h, space: Space::Rgb, samples: Samples::U8(Arc::new(data.collect())) }
}
