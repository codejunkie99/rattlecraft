//! TIFF files: 1 to 64 bits per channel, RGB, gray, palette, CMYK and Lab, in strips or tiles.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::Value;

use super::super::native::{NativeBuffer, Samples, Space};
use super::super::pixels::finite;
use super::png::{expand, pack, zlib};
use super::{Image, check_size};
use crate::studio5::params::Params;

// ---------------------------------------------------------------------------------------
// Compression

/// Decodes the LZW data of TIFF: codes of 9 to 12 bits with the first bit at the top. The
/// result has at most `limit` bytes.
pub fn lzw_decode(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    let bad = || "The LZW data is damaged".to_string();
    // Each entry is a part of the output: a start and a length.
    let mut table: Vec<(usize, usize)> = Vec::with_capacity(4096);
    let mut out: Vec<u8> = Vec::with_capacity(limit);
    let (mut acc, mut have, mut width) = (0u32, 0u32, 9u32);
    let mut before: Option<(usize, usize)> = None;
    for b in data {
        acc = acc << 8 | *b as u32;
        have += 8;
        if have < width {
            continue;
        }
        have -= width;
        let code = (acc >> have) as usize & ((1 << width) - 1);
        acc &= (1 << have) - 1;
        if code == CLEAR {
            table.clear();
            width = 9;
            before = None;
            continue;
        }
        if code == END || out.len() >= limit {
            break;
        }
        let at = out.len();
        match before {
            None if code < 256 => out.push(code as u8),
            None => return Err(bad()),
            Some((start, len)) => {
                if code < 256 {
                    out.push(code as u8);
                } else {
                    let (s, l) = match (code - 258).cmp(&table.len()) {
                        std::cmp::Ordering::Less => table[code - 258],
                        // The entry that this step makes: the text before and its first byte.
                        std::cmp::Ordering::Equal => (start, len + 1),
                        std::cmp::Ordering::Greater => return Err(bad()),
                    };
                    for i in s..s + l {
                        let v = *out.get(i).ok_or_else(bad)?;
                        out.push(v);
                    }
                }
                // The new entry is the text before plus the first byte of this text. These
                // bytes are next to each other in the output.
                if table.len() < 4096 - 258 {
                    table.push((start, len + 1));
                }
            }
        }
        before = Some((at, out.len() - at));
        // TIFF changes the width one code early.
        width = match table.len() + 258 + 1 {
            0..=511 => 9,
            512..=1023 => 10,
            1024..=2047 => 11,
            _ => 12,
        };
    }
    out.truncate(limit);
    Ok(out)
}

/// The bits of the next code when the encoder table has `next` entries. The table of the
/// decoder is one entry shorter at the same position.
fn code_width(next: u32) -> u32 {
    match next {
        0..=511 => 9,
        512..=1023 => 10,
        1024..=2047 => 11,
        _ => 12,
    }
}

pub fn lzw_encode(data: &[u8]) -> Vec<u8> {
    struct Bits {
        out: Vec<u8>,
        acc: u32,
        have: u32,
    }
    impl Bits {
        fn put(&mut self, code: u32, width: u32) {
            self.acc = self.acc << width | code;
            self.have += width;
            while self.have >= 8 {
                self.have -= 8;
                self.out.push((self.acc >> self.have) as u8);
            }
            self.acc &= (1 << self.have) - 1;
        }
    }
    const SIZE: usize = 1 << 14;
    let mut bits = Bits { out: Vec::with_capacity(data.len() / 2 + 16), acc: 0, have: 0 };
    // A hash table from (text, next byte) to the code of the longer text.
    let mut keys = vec![u32::MAX; SIZE];
    let mut codes = vec![0u16; SIZE];
    let (mut next, mut width) = (258u32, 9);
    bits.put(256, 9);
    let mut text: Option<u32> = None;
    for b in data {
        let Some(t) = text else {
            text = Some(*b as u32);
            continue;
        };
        let key = t << 8 | *b as u32;
        let mut slot = (key.wrapping_mul(0x9e37_79b1) >> 18) as usize;
        while keys[slot] != u32::MAX && keys[slot] != key {
            slot = (slot + 1) % SIZE;
        }
        if keys[slot] == key {
            text = Some(codes[slot] as u32);
            continue;
        }
        bits.put(t, width);
        text = Some(*b as u32);
        keys[slot] = key;
        codes[slot] = next as u16;
        next += 1;
        if next == 4094 {
            bits.put(256, width);
            keys.fill(u32::MAX);
            (next, width) = (258, 9);
        } else {
            width = code_width(next);
        }
    }
    if let Some(t) = text {
        bits.put(t, width);
        // The decoder adds an entry for this code, so the width can change here too.
        next += 1;
        if next == 4094 {
            bits.put(256, width);
            next = 258;
        }
        width = code_width(next);
    }
    bits.put(257, width);
    if bits.have > 0 {
        let rest = 8 - bits.have;
        bits.put(0, rest);
    }
    bits.out
}

pub fn packbits_decode(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(limit);
    let mut at = 0;
    while out.len() < limit && at < data.len() {
        let n = data[at] as i8 as i32;
        at += 1;
        if n >= 0 {
            out.extend(data.get(at..at + n as usize + 1).ok_or("The PackBits data is damaged")?);
            at += n as usize + 1;
        } else if n != -128 {
            let v = *data.get(at).ok_or("The PackBits data is damaged")?;
            out.resize(out.len() + (1 - n) as usize, v);
            at += 1;
        }
    }
    out.truncate(limit);
    Ok(out)
}

pub fn packbits_encode(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 128 + 1);
    let run = |at: usize| data[at..].iter().take(128).take_while(|v| **v == data[at]).count();
    let mut at = 0;
    while at < data.len() {
        let n = run(at);
        if n >= 3 {
            out.extend([(1 - n as i32) as i8 as u8, data[at]]);
            at += n;
            continue;
        }
        let start = at;
        while at < data.len() && at - start < 128 && run(at) < 3 {
            at += 1;
        }
        out.push((at - start - 1) as u8);
        out.extend(&data[start..at]);
    }
    out
}

// ---------------------------------------------------------------------------------------
// Reading

struct Entry {
    kind: u16,
    count: usize,
    /// The position of the values in the file.
    at: usize,
}

struct File<'a> {
    b: &'a [u8],
    little: bool,
    entries: HashMap<u16, Entry>,
}

fn value_size(kind: u16) -> usize {
    match kind {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16 | 17 | 18 => 8,
        _ => 0,
    }
}

impl<'a> File<'a> {
    /// An unsigned number with 1 to 8 bytes.
    fn uint(&self, at: usize, n: usize) -> Option<u64> {
        let v = self.b.get(at..at.checked_add(n)?)?;
        let add = |a: u64, b: &u8| a << 8 | *b as u64;
        Some(if self.little { v.iter().rev().fold(0, add) } else { v.iter().fold(0, add) })
    }

    fn open(b: &'a [u8]) -> Option<Self> {
        let little = b.first()? == &b'I';
        let mut f = File { b, little, entries: HashMap::new() };
        let big = f.uint(2, 2)? == 43;
        let (word, head) = if big { (8, 8) } else { (4, 2) };
        let first = usize::try_from(f.uint(if big { 8 } else { 4 }, word)?).ok()?;
        let count = usize::try_from(f.uint(first, head)?).ok()?;
        let size = 4 + 2 * word;
        if count.checked_mul(size)? > b.len() {
            return None;
        }
        for i in 0..count {
            let at = first.checked_add(head)?.checked_add(i * size)?;
            let (tag, kind) = (f.uint(at, 2)? as u16, f.uint(at + 2, 2)? as u16);
            let count = usize::try_from(f.uint(at + 4, word)?).ok()?;
            let bytes = count.checked_mul(value_size(kind))?;
            let place = at + 4 + word;
            let at = if bytes <= word { place } else { usize::try_from(f.uint(place, word)?).ok()? };
            // A value outside of the file is the same as a missing value.
            if bytes > 0 && at.checked_add(bytes).is_some_and(|end| end <= b.len()) {
                f.entries.entry(tag).or_insert(Entry { kind, count, at });
            }
        }
        Some(f)
    }

    fn numbers(&self, tag: u16) -> Vec<u64> {
        let Some(e) = self.entries.get(&tag).filter(|e| matches!(e.kind, 1 | 3 | 4 | 6 | 7 | 13 | 16)) else { return Vec::new() };
        let n = value_size(e.kind);
        (0..e.count).filter_map(|i| self.uint(e.at + i * n, n)).collect()
    }

    fn number(&self, tag: u16, default: u64) -> u64 {
        self.numbers(tag).first().copied().unwrap_or(default)
    }

    fn ratio(&self, tag: u16) -> Option<f64> {
        let e = self.entries.get(&tag).filter(|e| e.kind == 5)?;
        let (a, b) = (self.uint(e.at, 4)?, self.uint(e.at + 4, 4)?);
        (b > 0).then(|| a as f64 / b as f64)
    }
}

/// The shape of the samples in a strip or a tile.
struct Layout {
    bits: usize,
    float: bool,
    little: bool,
    compression: u64,
    predictor: u64,
    /// The bits of each byte are in the reverse order.
    reversed: bool,
    /// Samples of each pixel in one chunk.
    n: usize,
}

impl Layout {
    /// Gives `w * h * n` samples. Integers keep their codes, and floats become `f32` bits.
    fn chunk(&self, data: &[u8], w: usize, h: usize) -> Result<Vec<u32>, String> {
        let row = (w * self.n * self.bits).div_ceil(8);
        let need = row * h;
        let turned: Vec<u8>;
        let data = if self.reversed {
            turned = data.iter().map(|b| b.reverse_bits()).collect();
            &turned[..]
        } else {
            data
        };
        let mut raw = match self.compression {
            1 => data.get(..need).ok_or("The image data is too short")?.to_vec(),
            5 => lzw_decode(data, need)?,
            8 | 32946 => {
                let mut v = Vec::with_capacity(need);
                flate2::read::ZlibDecoder::new(data)
                    .take(need as u64)
                    .read_to_end(&mut v)
                    .map_err(|e| format!("The Deflate data is damaged: {e}"))?;
                v
            }
            32773 => packbits_decode(data, need)?,
            other => return Err(format!("The compression {other} is not supported")),
        };
        if raw.len() != need {
            return Err("The image data is too short".into());
        }
        if self.predictor == 3 {
            raw.chunks_exact_mut(row).for_each(|r| self.undo_float(r));
        }
        let bytes = self.bits / 8;
        let count = w * self.n;
        let mut out = Vec::with_capacity(count * h);
        for r in raw.chunks_exact(row) {
            let start = out.len();
            if self.bits < 8 || self.bits == 12 {
                let (mut acc, mut have) = (0u32, 0);
                let mut src = r.iter();
                for _ in 0..count {
                    while have < self.bits {
                        acc = acc << 8 | *src.next().unwrap_or(&0) as u32;
                        have += 8;
                    }
                    have -= self.bits;
                    out.push(acc >> have & ((1 << self.bits) - 1));
                    acc &= (1 << have) - 1;
                }
            } else {
                // The floating point predictor writes the high byte first.
                let little = self.little && self.predictor != 3;
                for v in r.chunks_exact(bytes) {
                    let add = |a: u64, b: &u8| a << 8 | *b as u64;
                    let v = if little { v.iter().rev().fold(0, add) } else { v.iter().fold(0, add) };
                    out.push(match (self.float, self.bits) {
                        (true, 16) => super::exr::half_to_f32(v as u16).to_bits(),
                        (true, 24) => float24(v as u32).to_bits(),
                        (true, 64) => (f64::from_bits(v) as f32).to_bits(),
                        // 64-bit integers keep the high part.
                        (false, 64) => (v >> 32) as u32,
                        _ => v as u32,
                    });
                }
            }
            if self.predictor == 2 {
                let mask = if self.bits >= 32 { u32::MAX } else { (1 << self.bits) - 1 };
                let line = &mut out[start..];
                for i in self.n..count {
                    line[i] = line[i].wrapping_add(line[i - self.n]) & mask;
                }
            }
        }
        Ok(out)
    }

    /// Predictor 3: byte differences in planes, with the high bytes first.
    fn undo_float(&self, row: &mut [u8]) {
        let bytes = self.bits / 8;
        for i in self.n..row.len() {
            row[i] = row[i].wrapping_add(row[i - self.n]);
        }
        let count = row.len() / bytes;
        let planes = row.to_vec();
        for (i, v) in row.chunks_exact_mut(bytes).enumerate() {
            v.iter_mut().enumerate().for_each(|(k, v)| *v = planes[k * count + i]);
        }
    }
}

/// A number with 1 sign bit, 7 exponent bits and 16 fraction bits.
fn float24(v: u32) -> f32 {
    let sign = if v >> 23 & 1 == 1 { -1.0 } else { 1.0 };
    let (e, m) = ((v >> 16 & 0x7f) as i32, (v & 0xffff) as f64);
    let value = match e {
        0 => m * 2.0f64.powi(-62 - 16),
        127 => return if m == 0.0 { sign * f32::INFINITY } else { f32::NAN },
        _ => (1.0 + m / 65536.0) * 2.0f64.powi(e - 63),
    };
    sign * value as f32
}

/// Decodes the first image. `None` means that the file uses JPEG, fax or YCbCr data, which the
/// base decoder can read.
pub fn decode(b: &[u8]) -> Option<Result<Image, String>> {
    let Some(f) = File::open(b) else { return Some(Err("The TIFF file is damaged".into())) };
    let compression = f.number(259, 1);
    let photometric = f.number(262, 1);
    if !matches!(compression, 1 | 5 | 8 | 32946 | 32773) || !matches!(photometric, 0..=3 | 5 | 8 | 9) {
        return None;
    }
    Some(read(&f, compression, photometric))
}

fn read(f: &File, compression: u64, photometric: u64) -> Result<Image, String> {
    let spp = f.number(277, 1);
    if !(1..=32).contains(&spp) {
        return Err(format!("The TIFF file has {spp} channels"));
    }
    let spp = spp as usize;
    let all_bits = f.numbers(258);
    let bits = all_bits.first().copied().unwrap_or(1);
    if all_bits.iter().take(spp).any(|v| *v != bits) {
        return Err("The channels of the TIFF file have different depths".into());
    }
    let format = f.number(339, 1);
    let float = format == 3;
    let known = if float { matches!(bits, 16 | 24 | 32 | 64) } else { matches!(bits, 1 | 2 | 4 | 8 | 12 | 16 | 32 | 64) };
    if !known || format == 2 && photometric != 8 || format > 4 {
        return Err(format!("The TIFF file has {bits}-bit samples of the format {format}, which are not supported"));
    }
    let bits = bits as usize;
    let predictor = f.number(317, 1);
    if !(1..=3).contains(&predictor) || predictor == 3 && !float || predictor == 2 && bits % 8 != 0 {
        return Err(format!("The predictor {predictor} is not supported for this file"));
    }
    let (w, h) = (f.number(256, 0), f.number(257, 0));
    let (w, h) = check_size(w, h, (w.saturating_mul((spp * bits) as u64)).div_ceil(8), f.b.len())?;
    if w * h * spp > 1 << 29 {
        return Err(format!("The image is too large: {w}x{h} pixels with {spp} channels"));
    }

    // The chunks are strips or tiles.
    let tiled = f.entries.contains_key(&322);
    let (cw, ch) = if tiled { (f.number(322, 0), f.number(323, 0)) } else { (w as u64, f.number(278, u64::MAX).min(h as u64)) };
    if cw == 0 || ch == 0 || cw > 1 << 16 || ch > 1 << 16 || cw * ch * (spp * bits) as u64 / 8 > (f.b.len() as u64 + 64) * 1100 {
        return Err("The TIFF file has invalid strips or tiles".into());
    }
    let (cw, ch) = (cw as usize, ch as usize);
    let (across, down) = (w.div_ceil(cw), h.div_ceil(ch));
    let planar = f.number(284, 1) == 2 && spp > 1;
    let planes = if planar { spp } else { 1 };
    let (offsets, counts) = (f.numbers(if tiled { 324 } else { 273 }), f.numbers(if tiled { 325 } else { 279 }));
    if offsets.len() < across * down * planes || counts.len() < offsets.len().min(across * down * planes) && compression != 1 {
        return Err("The TIFF file does not list all strips or tiles".into());
    }
    let n = if planar { 1 } else { spp };
    let layout = Layout { bits, float, little: f.little, compression, predictor, reversed: f.number(266, 1) == 2, n };
    let mut raw = vec![0u32; w * h * spp];
    // One task for each row of chunks.
    raw.par_chunks_mut(w * spp * ch).enumerate().try_for_each(|(cy, out)| -> Result<(), String> {
        let lines = out.len() / (w * spp);
        for plane in 0..planes {
            for cx in 0..across {
                let i = plane * across * down + cy * across + cx;
                let rows = if tiled { ch } else { lines };
                let need = (cw * n * bits).div_ceil(8) * rows;
                let start = usize::try_from(offsets[i]).unwrap_or(usize::MAX);
                let len = counts.get(i).map_or(need, |v| usize::try_from(*v).unwrap_or(usize::MAX));
                let data = f.b.get(start..start.saturating_add(len).min(f.b.len())).ok_or_else(|| format!("Part {i} is outside of the TIFF file"))?;
                let part = layout.chunk(data, cw, rows).map_err(|e| format!("Part {i} of the TIFF file: {e}"))?;
                let x0 = cx * cw;
                let used = cw.min(w - x0);
                for y in 0..lines {
                    let src = &part[y * cw * n..][..used * n];
                    let dst = &mut out[(y * w + x0) * spp..][..used * spp];
                    if planar {
                        dst.chunks_exact_mut(spp).zip(src).for_each(|(d, s)| d[plane] = *s);
                    } else {
                        dst.copy_from_slice(src);
                    }
                }
            }
        }
        Ok(())
    })?;
    let mut image = colors(f, raw, w, h, spp, bits, float, photometric)?;
    let unit = match f.number(296, 2) {
        2 => 1.0,
        3 => 2.54,
        _ => 0.0,
    };
    image.ppi = f.ratio(282).map(|v| v * unit).filter(|v| *v > 0.0);
    turn(&mut image, f.number(274, 1));
    Ok(image)
}

/// Converts the codes of the file into native channels.
#[allow(clippy::too_many_arguments)]
fn colors(f: &File, raw: Vec<u32>, w: usize, h: usize, spp: usize, bits: usize, float: bool, photometric: u64) -> Result<Image, String> {
    let (space, k) = match photometric {
        2 => (Space::Rgb, 3),
        5 => (Space::Cmyk, 4),
        8 | 9 => (Space::Lab, 3),
        _ if bits == 1 && spp == 1 && photometric != 3 => (Space::Bitmap, 1),
        _ => (Space::Gray, 1),
    };
    if spp < k {
        return Err(format!("The TIFF file has {spp} channels, but its color space needs {k}"));
    }
    let kinds = f.numbers(338);
    // Without a description, one additional channel is transparency.
    let alpha = match kinds.iter().position(|v| *v == 1 || *v == 2) {
        Some(i) if k + i < spp => Some((k + i, kinds[i] == 1)),
        None if kinds.is_empty() && spp == k + 1 => Some((k, false)),
        _ => None,
    };
    if photometric == 3 {
        if float || bits > 8 {
            return Err("A TIFF file with a color table has 8 bits at most".into());
        }
        let map = f.numbers(320);
        let size = 1usize << bits;
        if map.len() < 3 * size {
            return Err("The color table of the TIFF file is incomplete".into());
        }
        // Old programs wrote 8-bit values into the 16-bit table.
        let shift = if map.iter().all(|v| *v < 256) { 0 } else { 8 };
        let data = raw.chunks_exact(spp).flat_map(|p| {
            let i = p[0] as usize;
            let a = alpha.map_or(255, |(c, _)| (p[c] * 255 / (size as u32 - 1)) as u8);
            [(map[i] >> shift) as u8, (map[size + i] >> shift) as u8, (map[2 * size + i] >> shift) as u8, a]
        });
        return Ok(Image::new(w, h, Space::Rgb, Samples::U8(Arc::new(data.collect()))));
    }
    let max = if bits >= 32 { u32::MAX } else { (1u32 << bits) - 1 };
    let extra: Vec<Vec<u8>> = (k..spp)
        .filter(|c| alpha.is_none_or(|(a, _)| a != *c))
        .map(|c| {
            raw.chunks_exact(spp)
                .map(|p| {
                    if float {
                        (f32::from_bits(p[c]).clamp(0.0, 1.0) * 255.0 + 0.5) as u8
                    } else {
                        ((p[c] as u64 * 255 + max as u64 / 2) / max as u64) as u8
                    }
                })
                .collect()
        })
        .collect();
    let mut image = if float {
        let mut out = vec![1.0f32; w * h * (k + 1)];
        out.par_chunks_mut((k + 1) << 12).zip(raw.par_chunks(spp << 12)).for_each(|(o, s)| {
            for (o, p) in o.chunks_exact_mut(k + 1).zip(s.chunks_exact(spp)) {
                for (o, v) in o[..k].iter_mut().zip(p) {
                    *o = finite(f32::from_bits(*v));
                }
                if let Some((c, joined)) = alpha {
                    o[k] = finite(f32::from_bits(p[c]));
                    if joined && o[k] != 0.0 {
                        let a = o[k];
                        o[..k].iter_mut().for_each(|v| *v /= a);
                    }
                }
                match photometric {
                    0 => o[0] = 1.0 - o[0],
                    8 | 9 => (o[0], o[1], o[2]) = (o[0] / 100.0, (o[1] + 128.0) / 255.0, (o[2] + 128.0) / 255.0),
                    _ => {}
                }
            }
        });
        Image::new(w, h, space, Samples::F32(Arc::new(out)))
    } else {
        // 8-bit files give 8-bit codes. All other files give 16-bit codes.
        let top = if bits <= 8 { 255u64 } else { 65535 };
        let signed = photometric == 8;
        let mut out = vec![0u16; w * h * (k + 1)];
        out.par_chunks_mut((k + 1) << 12).zip(raw.par_chunks(spp << 12)).for_each(|(o, s)| {
            let code = |v: u32| if max as u64 == top { v as u64 } else { (v as u64 * top + max as u64 / 2) / max as u64 };
            for (o, p) in o.chunks_exact_mut(k + 1).zip(s.chunks_exact(spp)) {
                let a = alpha.map_or(top, |(c, _)| code(p[c]));
                for (c, (o, v)) in o[..k].iter_mut().zip(p).enumerate() {
                    let mut v = code(*v);
                    if alpha.is_some_and(|(_, joined)| joined) && a != 0 && space != Space::Lab {
                        v = ((v * top + a / 2) / a).min(top);
                    }
                    *o = match (photometric, c) {
                        (0, _) => top - v,
                        // CIELab stores signed values, and the native code has an offset.
                        (8, 1 | 2) if signed => v ^ (top / 2 + 1),
                        // ICCLab with 16 bits uses 0xff00 for the lightness 100.
                        (9, 0) if top == 65535 => (v * 65535 / 65280).min(65535),
                        _ => v,
                    } as u16;
                }
                o[k] = a as u16;
            }
        });
        let samples = if bits <= 8 { Samples::U8(Arc::new(out.iter().map(|v| *v as u8).collect())) } else { Samples::U16(Arc::new(out)) };
        Image::new(w, h, space, samples)
    };
    image.extra = extra;
    Ok(image)
}

/// Applies the orientation tag.
fn turn(image: &mut Image, orientation: u64) {
    if !(2..=8).contains(&orientation) {
        return;
    }
    fn map<T: Copy>(v: &[T], w: usize, h: usize, n: usize, o: u64) -> Vec<T> {
        let (nw, nh) = if o >= 5 { (h, w) } else { (w, h) };
        let mut out = Vec::with_capacity(v.len());
        for y in 0..nh {
            for x in 0..nw {
                let (sx, sy) = match o {
                    2 => (w - 1 - x, y),
                    3 => (w - 1 - x, h - 1 - y),
                    4 => (x, h - 1 - y),
                    5 => (y, x),
                    6 => (y, h - 1 - x),
                    7 => (w - 1 - y, h - 1 - x),
                    _ => (w - 1 - y, x),
                };
                out.extend_from_slice(&v[(sy * w + sx) * n..][..n]);
            }
        }
        out
    }
    let b = &mut image.native;
    let (w, h, n) = (b.w as usize, b.h as usize, b.stride());
    b.samples = match &b.samples {
        Samples::U8(v) => Samples::U8(Arc::new(map(v, w, h, n, orientation))),
        Samples::U16(v) => Samples::U16(Arc::new(map(v, w, h, n, orientation))),
        Samples::F32(v) => Samples::F32(Arc::new(map(v, w, h, n, orientation))),
    };
    if orientation >= 5 {
        (b.w, b.h) = (b.h, b.w);
    }
    image.extra.iter_mut().for_each(|e| *e = map(e, w, h, 1, orientation));
}

// ---------------------------------------------------------------------------------------
// Writing

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    None,
    Lzw,
    Deflate,
    PackBits,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub method: Method,
    /// Store differences between pixels. LZW and Deflate files become smaller.
    pub predictor: bool,
    pub big_endian: bool,
    /// The side of a tile in pixels, or 0 for strips.
    pub tile: usize,
    /// One plane for each channel in the file.
    pub planar: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { method: Method::Lzw, predictor: true, big_endian: false, tile: 0, planar: false }
    }
}

impl Options {
    pub fn from_params(v: &Value) -> Result<Self, String> {
        let p = Params(v);
        let method = match p.str_or("compression", "lzw")? {
            "none" => Method::None,
            "lzw" => Method::Lzw,
            "deflate" | "zip" => Method::Deflate,
            "packbits" | "packBits" => Method::PackBits,
            other => return Err(format!("Unknown TIFF compression `{other}`. Use one of: none, lzw, deflate, packbits")),
        };
        let big_endian = match p.str_or("byteOrder", "little")? {
            "little" => false,
            "big" => true,
            other => return Err(format!("Unknown byte order `{other}`. Use one of: little, big")),
        };
        let tile = p.u32("tileSize", 0, 0..=4096)? as usize;
        if !tile.is_multiple_of(16) {
            return Err("`tileSize` must be a multiple of 16".into());
        }
        Ok(Self { method, predictor: p.bool("predictor", true)?, big_endian, tile, planar: p.bool("planar", false)? })
    }
}

/// Values of one strip or tile, in the byte order of the file.
fn sample_bytes(codes: &[u32], bytes: usize, big: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(codes.len() * bytes);
    for v in codes {
        if big {
            out.extend(&v.to_be_bytes()[4 - bytes..]);
        } else {
            out.extend(&v.to_le_bytes()[..bytes]);
        }
    }
    out
}

pub fn encode(n: &NativeBuffer, palette: &[[u8; 3]], ppi: f64, o: &Options) -> Result<Vec<u8>, String> {
    if let (Space::Indexed, Samples::U8(v)) = (n.space, &n.samples)
        && v.chunks_exact(2).any(|p| p[1] != 255)
    {
        return encode(&expand(n, palette), &[], ppi, o);
    }
    let (w, h, k) = (n.w as usize, n.h as usize, n.space.colors());
    let stride = k + 1;
    let (bytes, float) = match n.samples {
        Samples::U8(_) => (1, false),
        Samples::U16(_) => (2, false),
        Samples::F32(_) => (4, true),
    };
    let lab = n.space == Space::Lab;
    let code = |i: usize| -> u32 {
        let c = i % stride;
        match &n.samples {
            Samples::U8(v) => v[i] as u32 ^ if lab && (c == 1 || c == 2) { 0x80 } else { 0 },
            Samples::U16(v) => v[i] as u32 ^ if lab && (c == 1 || c == 2) { 0x8000 } else { 0 },
            Samples::F32(v) => match c {
                0 if lab => v[i] * 100.0,
                1 | 2 if lab => v[i] * 255.0 - 128.0,
                _ => v[i],
            }
            .to_bits(),
        }
    };
    let opaque = match &n.samples {
        Samples::U8(v) => v.par_chunks_exact(stride).all(|p| p[k] == 255),
        Samples::U16(v) => v.par_chunks_exact(stride).all(|p| p[k] == 65535),
        Samples::F32(v) => v.par_chunks_exact(stride).all(|p| p[k] == 1.0),
    };
    let bitmap = n.space == Space::Bitmap && opaque;
    let spp = if opaque { k } else { stride };
    let bits = if bitmap { 1 } else { bytes * 8 };
    let predictor = o.predictor && !bitmap && n.space != Space::Indexed && matches!(o.method, Method::Lzw | Method::Deflate);
    let (planes, per) = if o.planar && spp > 1 { (spp, 1) } else { (1, spp) };
    let row = (w * per * bits).div_ceil(8);
    let (cw, ch) = if o.tile > 0 { (o.tile, o.tile) } else { (w, ((1 << 18) / row.max(1)).clamp(1, h)) };
    let (across, down) = (w.div_ceil(cw), h.div_ceil(ch));
    let chunks: Vec<Vec<u8>> = (0..planes * across * down)
        .into_par_iter()
        .map(|i| -> Result<Vec<u8>, String> {
            let (plane, i) = (i / (across * down), i % (across * down));
            let (x0, y0) = (i % across * cw, i / across * ch);
            let rows = if o.tile > 0 { ch } else { ch.min(h - y0) };
            let mut data = Vec::new();
            for y in 0..rows {
                // The part of a tile outside of the image repeats the last pixel.
                let sy = (y0 + y).min(h - 1);
                let line: Vec<u32> = (0..cw)
                    .flat_map(|x| {
                        let at = (sy * w + (x0 + x).min(w - 1)) * stride;
                        (0..per).map(move |c| at + if per == 1 && planes > 1 { plane } else { c })
                    })
                    .map(code)
                    .collect();
                if bitmap {
                    data.extend(pack(line.iter().map(|v| u8::from(*v >= 128)), cw, 1));
                } else if predictor && float {
                    // High bytes first, in planes, as differences.
                    let mut b = vec![0u8; line.len() * 4];
                    for (i, v) in line.iter().enumerate() {
                        v.to_be_bytes().iter().enumerate().for_each(|(k, v)| b[k * line.len() + i] = *v);
                    }
                    for i in (per..b.len()).rev() {
                        b[i] = b[i].wrapping_sub(b[i - per]);
                    }
                    data.extend(b);
                } else {
                    let mut line = line;
                    if predictor {
                        for i in (per..line.len()).rev() {
                            line[i] = line[i].wrapping_sub(line[i - per]);
                        }
                    }
                    data.extend(sample_bytes(&line, bytes, o.big_endian));
                }
            }
            Ok(match o.method {
                Method::None => data,
                Method::Lzw => lzw_encode(&data),
                Method::Deflate => zlib(&data)?,
                // Each row is a separate PackBits stream.
                Method::PackBits => data.chunks((cw * per * bits).div_ceil(8)).flat_map(packbits_encode).collect(),
            })
        })
        .collect::<Result<_, String>>()?;

    // The directory. Each entry has a tag, a type and values.
    let short = |v: usize| (3u16, vec![v as u32]);
    let photometric = match n.space {
        Space::Rgb => 2,
        Space::Cmyk => 5,
        Space::Lab => 8,
        Space::Indexed => 3,
        _ => 1,
    };
    let dpi = (ppi.clamp(1.0, 1e5) * 10_000.0).round() as u32;
    let sizes: Vec<u32> = chunks.iter().map(|c| c.len() as u32).collect();
    let method = match o.method {
        Method::None => 1,
        Method::Lzw => 5,
        Method::Deflate => 8,
        Method::PackBits => 32773,
    };
    let mut tags: Vec<(u16, (u16, Vec<u32>))> = vec![
        (256, (4, vec![n.w])),
        (257, (4, vec![n.h])),
        (258, (3, vec![bits as u32; spp])),
        (259, short(method)),
        (262, short(photometric)),
        (277, short(spp)),
        (282, (5, vec![dpi, 10_000])),
        (283, (5, vec![dpi, 10_000])),
        (284, short(if planes > 1 { 2 } else { 1 })),
        (296, short(2)),
        (339, (3, vec![if float { 3 } else { 1 }; spp])),
    ];
    if predictor {
        tags.push((317, short(if float { 3 } else { 2 })));
    }
    if spp > k {
        tags.push((338, short(2)));
    }
    if n.space == Space::Indexed {
        let map = (0..3).flat_map(|c| (0..256).map(move |i| palette.get(i).map_or(0, |p| p[c] as u32 * 257)));
        tags.push((320, (3, map.collect())));
    }
    let (at_tag, size_tag) = if o.tile > 0 { (324, 325) } else { (273, 279) };
    if o.tile > 0 {
        tags.push((322, short(cw)));
        tags.push((323, short(ch)));
    } else {
        tags.push((278, short(ch)));
    }
    tags.push((at_tag, (4, vec![0; chunks.len()])));
    tags.push((size_tag, (4, sizes.clone())));
    tags.sort_by_key(|t| t.0);

    // The file: header, directory, long values, pixels.
    let count_of = |kind: u16, v: &[u32]| if kind == 5 { v.len() / 2 } else { v.len() };
    let bytes_of = |kind: u16, v: &[u32]| if kind == 3 { v.len() * 2 } else { v.len() * 4 };
    let directory = 8 + 2 + tags.len() * 12 + 4;
    let long: usize = tags.iter().map(|(_, (k, v))| bytes_of(*k, v)).filter(|n| *n > 4).map(|n| n.next_multiple_of(2)).sum();
    let mut at = (directory + long).next_multiple_of(16);
    let total = chunks.iter().fold(at as u64, |a, c| a + c.len() as u64 + 1);
    if total > u32::MAX as u64 {
        return Err("The TIFF file is larger than 4 GB".into());
    }
    let first = at;
    let mut offsets = Vec::with_capacity(chunks.len());
    for c in &chunks {
        offsets.push(at as u32);
        at += c.len().next_multiple_of(2);
    }
    if let Some(t) = tags.iter_mut().find(|t| t.0 == at_tag) {
        t.1.1 = offsets;
    }
    let big = o.big_endian;
    let put = |out: &mut Vec<u8>, kind: u16, v: &[u32]| out.extend(sample_bytes(v, if kind == 3 { 2 } else { 4 }, big));
    let mut out: Vec<u8> = if big { vec![b'M', b'M', 0, 42, 0, 0, 0, 8] } else { vec![b'I', b'I', 42, 0, 8, 0, 0, 0] };
    let mut values = Vec::new();
    put(&mut out, 3, &[tags.len() as u32]);
    for (tag, (kind, v)) in &tags {
        put(&mut out, 3, &[*tag as u32, *kind as u32]);
        put(&mut out, 4, &[count_of(*kind, v) as u32]);
        if bytes_of(*kind, v) > 4 {
            put(&mut out, 4, &[(directory + values.len()) as u32]);
            put(&mut values, *kind, v);
            values.resize(values.len().next_multiple_of(2), 0);
        } else {
            let from = out.len();
            put(&mut out, *kind, v);
            out.resize(from + 4, 0);
        }
    }
    out.extend([0; 4]);
    out.extend(values);
    out.resize(first, 0);
    for c in &chunks {
        out.extend(c);
        out.resize(out.len().next_multiple_of(2), 0);
    }
    Ok(out)
}
