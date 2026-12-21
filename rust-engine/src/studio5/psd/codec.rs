//! Compression of image planes: raw, PackBits, ZIP, and ZIP with prediction, for samples of
//! 1, 8, 16 and 32 bits.
//!
//! A plane has `rows` rows. Each row starts at a byte limit. Samples are big-endian, as in the
//! file. The merged image of a PSD file is one plane with `height * channels` rows.

use std::io::{Read, Write};

use flate2::Compression as Level;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use rayon::prelude::*;

use super::bytes::{Put, Reader};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    Raw = 0,
    Rle = 1,
    Zip = 2,
    ZipPrediction = 3,
}

impl Compression {
    pub fn from_code(code: u16) -> Result<Self, String> {
        Ok(match code {
            0 => Self::Raw,
            1 => Self::Rle,
            2 => Self::Zip,
            3 => Self::ZipPrediction,
            _ => return Err(format!("the compression method {code} is unknown")),
        })
    }
}

/// The largest ratio that DEFLATE can reach. A larger claim is a damaged file.
const MAX_ZIP_RATIO: usize = 1032;

pub fn row_bytes(width: usize, depth: u16) -> usize {
    match depth {
        1 => width.div_ceil(8),
        16 => width * 2,
        32 => width * 4,
        _ => width,
    }
}

/// Decodes a plane that starts with its 2-byte compression code. `wide` is true for PSB files.
pub fn decode_with_code(data: &[u8], width: usize, rows: usize, depth: u16, wide: bool) -> Result<Vec<u8>, String> {
    let mut r = Reader::new(data);
    let method = Compression::from_code(r.u16()?)?;
    decode(method, r.rest(), width, rows, depth, wide)
}

/// Decodes one plane. The result has `row_bytes(width, depth) * rows` bytes. The function
/// allocates no more memory than the data can fill.
pub fn decode(method: Compression, data: &[u8], width: usize, rows: usize, depth: u16, wide: bool) -> Result<Vec<u8>, String> {
    let stride = row_bytes(width, depth);
    let size = stride.checked_mul(rows).ok_or("the image is too large")?;
    if size == 0 {
        return Ok(Vec::new());
    }
    match method {
        Compression::Raw => data.get(..size).map(<[u8]>::to_vec).ok_or_else(|| "the image data is not complete".into()),
        Compression::Rle => decode_rle(data, stride, rows, wide),
        Compression::Zip | Compression::ZipPrediction => {
            if size / MAX_ZIP_RATIO > data.len() {
                return Err("the image data is not complete".into());
            }
            let mut out = Vec::new();
            ZlibDecoder::new(data).take(size as u64).read_to_end(&mut out).map_err(|e| format!("the ZIP data is damaged: {e}"))?;
            if out.len() != size {
                return Err("the image data is not complete".into());
            }
            if method == Compression::ZipPrediction {
                out.par_chunks_mut(stride).for_each(|row| undo_prediction(row, depth));
            }
            Ok(out)
        }
    }
}

/// Encodes one plane and returns the 2-byte compression code and the data. PackBits falls back
/// to raw data when a row is too long for the 2-byte length of a PSD file.
pub fn encode_with_code(method: Compression, plane: &[u8], width: usize, rows: usize, depth: u16, wide: bool) -> Vec<u8> {
    let stride = row_bytes(width, depth);
    debug_assert_eq!(plane.len(), stride * rows);
    let mut out = Vec::new();
    let raw = |out: &mut Vec<u8>| {
        Put::u16(out, Compression::Raw as u16);
        out.put(plane);
    };
    if plane.is_empty() {
        raw(&mut out);
        return out;
    }
    match method {
        Compression::Raw => raw(&mut out),
        Compression::Rle => match encode_rle(plane, stride, wide) {
            Some(data) => {
                Put::u16(&mut out, Compression::Rle as u16);
                out.put(&data);
            }
            None => raw(&mut out),
        },
        Compression::Zip | Compression::ZipPrediction => {
            Put::u16(&mut out, method as u16);
            let mut enc = ZlibEncoder::new(out, Level::new(6));
            // Writing to a `Vec` cannot fail.
            if method == Compression::ZipPrediction {
                let mut copy = plane.to_vec();
                copy.par_chunks_mut(stride).for_each(|row| predict(row, depth));
                let _ = enc.write_all(&copy);
            } else {
                let _ = enc.write_all(plane);
            }
            out = enc.finish().unwrap_or_default();
        }
    }
    out
}

fn decode_rle(data: &[u8], stride: usize, rows: usize, wide: bool) -> Result<Vec<u8>, String> {
    let entry = if wide { 4 } else { 2 };
    let table = rows.checked_mul(entry).filter(|&t| t <= data.len()).ok_or("the image data is not complete")?;
    let (table, body) = data.split_at(table);
    let mut offsets = Vec::with_capacity(rows + 1);
    let mut at = 0usize;
    offsets.push(0);
    for e in table.chunks_exact(entry) {
        at += e.iter().fold(0usize, |v, &b| v << 8 | b as usize);
        offsets.push(at);
    }
    // Two bytes give 128 bytes at most, so this check also limits the allocation.
    if at > body.len() || (at / 2).saturating_mul(128) + 128 < stride * rows {
        return Err("the image data is not complete".into());
    }
    let mut out = vec![0u8; stride * rows];
    let ok = out.par_chunks_mut(stride).enumerate().all(|(y, row)| unpack_row(&body[offsets[y]..offsets[y + 1]], row));
    if ok { Ok(out) } else { Err("the PackBits data is damaged".into()) }
}

/// Decodes one PackBits row. Returns false when the data does not fill the row.
pub fn unpack_row(src: &[u8], row: &mut [u8]) -> bool {
    let (mut i, mut o) = (0, 0);
    while o < row.len() {
        let Some(&head) = src.get(i) else { return false };
        i += 1;
        if head < 128 {
            let n = (head as usize + 1).min(row.len() - o);
            let Some(s) = src.get(i..i + n) else { return false };
            row[o..o + n].copy_from_slice(s);
            i += head as usize + 1;
            o += n;
        } else if head > 128 {
            let n = (257 - head as usize).min(row.len() - o);
            let Some(&v) = src.get(i) else { return false };
            row[o..o + n].fill(v);
            i += 1;
            o += n;
        }
    }
    true
}

/// Encodes one row with PackBits.
pub fn pack_row(row: &[u8], out: &mut Vec<u8>) {
    fn literals(s: &[u8], out: &mut Vec<u8>) {
        for part in s.chunks(128) {
            out.push(part.len() as u8 - 1);
            out.extend_from_slice(part);
        }
    }
    let (mut i, mut start) = (0, 0);
    while i < row.len() {
        let v = row[i];
        let run = row[i..].iter().take(128).take_while(|&&b| b == v).count();
        if run >= 3 {
            literals(&row[start..i], out);
            out.push((257 - run) as u8);
            out.push(v);
            start = i + run;
        }
        i += run;
    }
    literals(&row[start..], out);
}

/// Returns `None` when a row needs more bytes than the length table can store.
fn encode_rle(plane: &[u8], stride: usize, wide: bool) -> Option<Vec<u8>> {
    const ROWS: usize = 32;
    let parts: Vec<(Vec<u32>, Vec<u8>)> = plane
        .par_chunks(stride * ROWS)
        .map(|rows| {
            let mut body = Vec::with_capacity(rows.len() / 2);
            let lengths = rows
                .chunks(stride)
                .map(|row| {
                    let start = body.len();
                    pack_row(row, &mut body);
                    (body.len() - start) as u32
                })
                .collect();
            (lengths, body)
        })
        .collect();
    let rows = plane.len() / stride;
    let mut out = Vec::with_capacity(rows * 4 + parts.iter().map(|p| p.1.len()).sum::<usize>());
    for n in parts.iter().flat_map(|p| &p.0) {
        if wide {
            Put::u32(&mut out, *n);
        } else {
            Put::u16(&mut out, u16::try_from(*n).ok()?);
        }
    }
    for (_, body) in &parts {
        out.put(body);
    }
    Some(out)
}

/// Changes the length table of a PackBits plane between 2 and 4 bytes for each row. The packed
/// rows do not change. Other compression methods have the same bytes in both formats.
pub fn convert_rle_table(data: &[u8], rows: usize, from_wide: bool, to_wide: bool) -> Result<Vec<u8>, String> {
    let mut r = Reader::new(data);
    if from_wide == to_wide || r.u16()? != Compression::Rle as u16 {
        return Ok(data.to_vec());
    }
    let rows = r.count(rows, if from_wide { 4 } else { 2 })?;
    let mut out = Vec::with_capacity(data.len() + rows * 2);
    Put::u16(&mut out, Compression::Rle as u16);
    for _ in 0..rows {
        if from_wide {
            let n = r.u32()?;
            Put::u16(&mut out, u16::try_from(n).map_err(|_| "a row is too long for a PSD file")?);
        } else {
            Put::u32(&mut out, r.u16()? as u32);
        }
    }
    out.put(r.rest());
    Ok(out)
}

/// Replaces each sample with the difference to the sample on its left.
fn predict(row: &mut [u8], depth: u16) {
    match depth {
        16 => {
            for x in (1..row.len() / 2).rev() {
                let v = get16(row, x).wrapping_sub(get16(row, x - 1));
                row[x * 2..x * 2 + 2].copy_from_slice(&v.to_be_bytes());
            }
        }
        _ => {
            if depth == 32 {
                split_bytes(row);
            }
            for x in (1..row.len()).rev() {
                row[x] = row[x].wrapping_sub(row[x - 1]);
            }
        }
    }
}

fn undo_prediction(row: &mut [u8], depth: u16) {
    match depth {
        16 => {
            for x in 1..row.len() / 2 {
                let v = get16(row, x).wrapping_add(get16(row, x - 1));
                row[x * 2..x * 2 + 2].copy_from_slice(&v.to_be_bytes());
            }
        }
        _ => {
            for x in 1..row.len() {
                row[x] = row[x].wrapping_add(row[x - 1]);
            }
            if depth == 32 {
                join_bytes(row);
            }
        }
    }
}

fn get16(row: &[u8], x: usize) -> u16 {
    u16::from_be_bytes([row[x * 2], row[x * 2 + 1]])
}

/// Prediction for 32-bit samples stores the first bytes of all samples, then all second
/// bytes, and so on.
fn split_bytes(row: &mut [u8]) {
    let src = row.to_vec();
    let w = row.len() / 4;
    for (x, s) in src.chunks_exact(4).enumerate() {
        for b in 0..4 {
            row[b * w + x] = s[b];
        }
    }
}

fn join_bytes(row: &mut [u8]) {
    let src = row.to_vec();
    let w = row.len() / 4;
    for (x, d) in row.chunks_exact_mut(4).enumerate() {
        for b in 0..4 {
            d[b] = src[b * w + x];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic test bytes with runs and noise.
    fn sample(n: usize, seed: u32) -> Vec<u8> {
        let mut s = seed.wrapping_mul(2654435761) | 1;
        let mut out = Vec::with_capacity(n);
        while out.len() < n {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let run = if s & 1 == 0 { 1 } else { (s >> 8) as usize % 300 };
            for _ in 0..run {
                out.push((s >> 24) as u8);
            }
        }
        out.truncate(n);
        out
    }

    #[test]
    fn packbits_matches_the_example_of_the_specification() {
        // The example in Apple Technical Note TN1023.
        let packed = [0xfe, 0xaa, 0x02, 0x80, 0x00, 0x2a, 0xfd, 0xaa, 0x03, 0x80, 0x00, 0x2a, 0x22, 0xf7, 0xaa];
        let plain = [
            0xaa, 0xaa, 0xaa, 0x80, 0x00, 0x2a, 0xaa, 0xaa, 0xaa, 0xaa, 0x80, 0x00, 0x2a, 0x22, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa, 0xaa,
            0xaa,
        ];
        let mut row = [0; 24];
        assert!(unpack_row(&packed, &mut row));
        assert_eq!(row, plain);
        let mut out = Vec::new();
        pack_row(&plain, &mut out);
        assert_eq!(out, packed);
        // The byte 128 has no effect.
        let mut two = [0; 2];
        assert!(unpack_row(&[128, 1, 7, 8], &mut two));
        assert_eq!(two, [7, 8]);
        assert!(!unpack_row(&[128, 1, 7], &mut two));
    }

    #[test]
    fn each_method_restores_each_depth() {
        for depth in [1, 8, 16, 32] {
            for (w, rows) in [(1, 1), (7, 3), (129, 5), (300, 40)] {
                let stride = row_bytes(w, depth);
                let plane = sample(stride * rows, (w + depth as usize) as u32);
                for method in [Compression::Raw, Compression::Rle, Compression::Zip, Compression::ZipPrediction] {
                    for wide in [false, true] {
                        let data = encode_with_code(method, &plane, w, rows, depth, wide);
                        assert_eq!(&data[..2], (method as u16).to_be_bytes());
                        assert_eq!(decode_with_code(&data, w, rows, depth, wide).unwrap(), plane, "{method:?} {depth} {w}");
                        for cut in 0..data.len().min(60) {
                            let _ = decode_with_code(&data[..cut], w, rows, depth, wide);
                            assert!(
                                decode_with_code(&data[..data.len() - 1 - cut.min(data.len() - 1)], w, rows, depth, wide).is_err()
                                    || method as u16 > 1
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn prediction_has_the_layout_of_the_format() {
        let mut row = [1, 3, 6, 5];
        predict(&mut row, 8);
        assert_eq!(row, [1, 2, 3, 255]);
        let mut row = [0x01, 0x00, 0x02, 0x01];
        predict(&mut row, 16);
        assert_eq!(row, [0x01, 0x00, 0x01, 0x01]);
        let mut row = [0x10, 0x20, 0x30, 0x40, 0x11, 0x22, 0x33, 0x44];
        predict(&mut row, 32);
        // The planes are 10 11, 20 22, 30 33, 40 44.
        assert_eq!(row, [0x10, 0x01, 0x0f, 0x02, 0x0e, 0x03, 0x0d, 0x04]);
        undo_prediction(&mut row, 32);
        assert_eq!(row, [0x10, 0x20, 0x30, 0x40, 0x11, 0x22, 0x33, 0x44]);
    }

    #[test]
    fn false_sizes_do_not_allocate_memory() {
        for method in 0..4u16 {
            let mut data = method.to_be_bytes().to_vec();
            data.extend_from_slice(&[0; 600]);
            assert!(decode_with_code(&data, 300_000, 300, 32, false).is_err());
            assert!(decode_with_code(&data, usize::MAX / 8, 300, 32, true).is_err());
        }
        assert!(decode_with_code(&[0, 9, 0, 0], 1, 1, 8, false).is_err());
    }

    #[test]
    fn the_length_table_changes_between_psd_and_psb() {
        let plane = sample(200 * 9, 3);
        let psd = encode_with_code(Compression::Rle, &plane, 200, 9, 8, false);
        let psb = encode_with_code(Compression::Rle, &plane, 200, 9, 8, true);
        assert_eq!(convert_rle_table(&psd, 9, false, true).unwrap(), psb);
        assert_eq!(convert_rle_table(&psb, 9, true, false).unwrap(), psd);
        assert!(convert_rle_table(&psd[..8], 9, false, true).is_err());
        // A row with more than 65535 packed bytes needs PSB. A PSD file gets raw data.
        let noise: Vec<u8> = (0..80_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        assert_eq!(encode_with_code(Compression::Rle, &noise, 80_000, 1, 8, false)[1], 0);
        assert_eq!(encode_with_code(Compression::Rle, &noise, 80_000, 1, 8, true)[1], 1);
    }
}
