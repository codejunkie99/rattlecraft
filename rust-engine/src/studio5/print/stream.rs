//! Image data as one zlib stream, compressed in parallel.
//!
//! The PDF writer and the PNG writer use the same stream format: rows with the row filters
//! of PNG. The rows are divided into bands of a fixed size, so the bytes do not depend on
//! the number of threads.

use std::io::Write;
use std::ops::Range;

use flate2::Compression;
use flate2::write::DeflateEncoder;
use rayon::prelude::*;

/// Raw bytes in one band. A larger band compresses a little better and uses fewer threads.
const BAND_BYTES: usize = 512 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowFilter {
    /// Only the row data.
    None,
    /// A zero byte before each row. PNG needs this byte.
    Zero,
    /// The filter byte of PNG and the filter with the smallest differences for each row.
    Best,
}

/// The size of the rows in a stream.
#[derive(Clone, Copy, Debug)]
pub struct Rows {
    pub count: u32,
    /// Bytes in one row.
    pub bytes: usize,
    /// Bytes from a sample to the same sample of the next pixel. 1 for less than 8 bits.
    pub step: usize,
    pub filter: RowFilter,
}

/// Compresses the rows that `read` gives. `read` gets a range of rows and returns their bytes
/// without padding. Missing bytes are zero.
pub fn zlib_rows(rows: Rows, read: &(dyn Fn(Range<u32>) -> Vec<u8> + Sync)) -> Vec<u8> {
    let per_band = (BAND_BYTES / rows.bytes.max(1)).clamp(1, 1 << 20) as u32;
    let bands: Vec<(Vec<u8>, u32, u64)> = (0..rows.count.div_ceil(per_band))
        .into_par_iter()
        .map(|b| {
            let first = b * per_band;
            let last = (first + per_band).min(rows.count);
            let raw = filtered(rows, first..last, read);
            (deflate(&raw), adler32(&raw), raw.len() as u64)
        })
        .collect();
    let mut out = Vec::with_capacity(bands.iter().map(|b| b.0.len()).sum::<usize>() + 8);
    // Deflate with a window of 32 KB, default level.
    out.extend_from_slice(&[0x78, 0x9C]);
    let mut sum = 1;
    for (data, adler, len) in bands {
        out.extend_from_slice(&data);
        sum = adler32_join(sum, adler, len);
    }
    // An empty last block closes the stream.
    out.extend_from_slice(&[0x03, 0x00]);
    out.extend_from_slice(&sum.to_be_bytes());
    out
}

/// Compresses a small block of data, for example a page description.
pub fn zlib(data: &[u8]) -> Vec<u8> {
    let rows = Rows { count: 1, bytes: data.len(), step: 1, filter: RowFilter::None };
    zlib_rows(rows, &|_| data.to_vec())
}

/// Deflate blocks that end at a byte boundary, so other blocks can follow.
fn deflate(data: &[u8]) -> Vec<u8> {
    let mut e = DeflateEncoder::new(Vec::with_capacity(data.len() / 4 + 64), Compression::default());
    // Writing into a vector cannot fail.
    let _ = e.write_all(data);
    e.flush_finish().unwrap_or_default()
}

fn filtered(rows: Rows, range: Range<u32>, read: &(dyn Fn(Range<u32>) -> Vec<u8> + Sync)) -> Vec<u8> {
    let n = rows.bytes;
    let count = range.len();
    if rows.filter == RowFilter::None {
        let mut data = read(range);
        data.resize(count * n, 0);
        return data;
    }
    let best = rows.filter == RowFilter::Best;
    // The filters use the row above. The first row of the image has a row of zeros above it.
    let with_above = best && range.start > 0;
    let mut data = read(if with_above { range.start - 1..range.end } else { range });
    data.resize((count + with_above as usize) * n, 0);
    let zeros = vec![0u8; n];
    let (above, body) = data.split_at(if with_above { n } else { 0 });
    let mut above = if with_above { above } else { &zeros[..] };
    let mut out = Vec::with_capacity(count * (n + 1));
    let mut trial = vec![0u8; n];
    let mut chosen = vec![0u8; n];
    for row in body.chunks_exact(n.max(1)).take(count) {
        if !best {
            out.push(0);
            out.extend_from_slice(row);
            continue;
        }
        let mut kind = 0u8;
        let mut score = u64::MAX;
        for f in 0..5u8 {
            filter_row(f, row, above, rows.step, &mut trial);
            let s: u64 = trial.iter().map(|&v| (v as i8).unsigned_abs() as u64).sum();
            if s < score {
                (score, kind) = (s, f);
                std::mem::swap(&mut trial, &mut chosen);
            }
        }
        out.push(kind);
        out.extend_from_slice(&chosen);
        above = row;
    }
    out
}

/// The filters of the PNG specification: none, sub, up, average, Paeth.
fn filter_row(kind: u8, row: &[u8], above: &[u8], step: usize, out: &mut [u8]) {
    let step = step.min(row.len());
    let n = row.len();
    match kind {
        0 => out.copy_from_slice(row),
        1 => {
            out[..step].copy_from_slice(&row[..step]);
            for i in step..n {
                out[i] = row[i].wrapping_sub(row[i - step]);
            }
        }
        2 => {
            for i in 0..n {
                out[i] = row[i].wrapping_sub(above[i]);
            }
        }
        3 => {
            for i in 0..step {
                out[i] = row[i].wrapping_sub(above[i] / 2);
            }
            for i in step..n {
                out[i] = row[i].wrapping_sub(((row[i - step] as u16 + above[i] as u16) / 2) as u8);
            }
        }
        _ => {
            for i in 0..step {
                out[i] = row[i].wrapping_sub(above[i]);
            }
            for i in step..n {
                out[i] = row[i].wrapping_sub(paeth(row[i - step], above[i], above[i - step]));
            }
        }
    }
}

fn paeth(left: u8, up: u8, corner: u8) -> u8 {
    let (a, b, c) = (left as i16, up as i16, corner as i16);
    let (pa, pb, pc) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
    if pa <= pb && pa <= pc {
        left
    } else if pb <= pc {
        up
    } else {
        corner
    }
}

const ADLER: u64 = 65521;

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    // 5552 is the largest number of bytes before a 32-bit sum can overflow.
    for block in data.chunks(5552) {
        for &v in block {
            a += v as u32;
            b += a;
        }
        a %= ADLER as u32;
        b %= ADLER as u32;
    }
    b << 16 | a
}

/// The checksum of two blocks of data, from the checksums of the blocks.
fn adler32_join(first: u32, second: u32, second_len: u64) -> u32 {
    let (a1, b1) = ((first & 0xffff) as u64, (first >> 16) as u64);
    let (a2, b2) = ((second & 0xffff) as u64, (second >> 16) as u64);
    let a = (a1 + a2 + ADLER - 1) % ADLER;
    let b = (b1 + b2 + second_len % ADLER * (a1 + ADLER - 1)) % ADLER;
    (b << 16 | a) as u32
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::Read;

    pub fn inflate(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(data).read_to_end(&mut out).unwrap();
        out
    }

    /// Removes the PNG filters.
    pub fn unfilter(data: &[u8], row: usize, step: usize) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        for (y, line) in data.chunks(row + 1).enumerate() {
            for i in 0..row {
                let left = if i >= step { out[y * row + i - step] } else { 0 };
                let up = if y > 0 { out[(y - 1) * row + i] } else { 0 };
                let corner = if y > 0 && i >= step { out[(y - 1) * row + i - step] } else { 0 };
                let guess = match line[0] {
                    0 => 0,
                    1 => left,
                    2 => up,
                    3 => ((left as u16 + up as u16) / 2) as u8,
                    4 => paeth(left, up, corner),
                    k => panic!("filter {k}"),
                };
                out.push(line[1 + i].wrapping_add(guess));
            }
        }
        out
    }

    fn sample(row: usize, count: usize) -> Vec<u8> {
        (0..row * count).map(|i| ((i % row) / 3 + i / row * 2 + (i * 7919 >> 9 & 3)) as u8).collect()
    }

    #[test]
    fn the_checksum_matches_known_values() {
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
        assert_eq!(adler32(b""), 1);
        let data = sample(1000, 100);
        for cut in [0, 1, 777, 65521, 99_999, 100_000] {
            let (a, b) = data.split_at(cut);
            assert_eq!(adler32_join(adler32(a), adler32(b), b.len() as u64), adler32(&data), "{cut}");
        }
    }

    #[test]
    fn many_bands_make_one_valid_stream() {
        // 3000 bytes x 700 rows are four bands.
        let (row, count) = (3000, 700);
        let data = sample(row, count);
        for (filter, step) in [(RowFilter::None, 1), (RowFilter::Zero, 1), (RowFilter::Best, 3), (RowFilter::Best, 8)] {
            let rows = Rows { count: count as u32, bytes: row, step, filter };
            let z = zlib_rows(rows, &|r| data[r.start as usize * row..r.end as usize * row].to_vec());
            let raw = inflate(&z);
            match filter {
                RowFilter::None => assert!(raw == data),
                _ => assert!(unfilter(&raw, row, step) == data, "{filter:?}"),
            }
            if filter == RowFilter::Zero {
                assert!(raw.chunks(row + 1).all(|l| l[0] == 0));
            }
        }
    }

    #[test]
    fn small_and_empty_data_give_valid_streams() {
        assert_eq!(inflate(&zlib(b"")), b"");
        assert_eq!(inflate(&zlib(b"q Q")), b"q Q");
        for filter in [RowFilter::None, RowFilter::Zero, RowFilter::Best] {
            // One pixel, a pixel step that is wider than the row, and no rows.
            for (count, bytes, step) in [(1, 1, 1), (2, 2, 8), (0, 4, 1)] {
                let z = zlib_rows(Rows { count, bytes, step, filter }, &|r| vec![9; r.len() * bytes]);
                let want = count as usize * (bytes + (filter != RowFilter::None) as usize);
                assert_eq!(inflate(&z).len(), want);
            }
        }
        // A reader that gives too few bytes cannot make a stream with a wrong length.
        let z = zlib_rows(Rows { count: 3, bytes: 5, step: 1, filter: RowFilter::Best }, &|_| vec![1; 4]);
        assert_eq!(inflate(&z).len(), 18);
    }

    #[test]
    fn the_filters_make_gradients_smaller() {
        let (row, count) = (1500, 200);
        let data = sample(row, count);
        let read = |r: Range<u32>| data[r.start as usize * row..r.end as usize * row].to_vec();
        let size = |filter| zlib_rows(Rows { count: count as u32, bytes: row, step: 3, filter }, &read).len();
        assert!(size(RowFilter::Best) * 2 < size(RowFilter::None), "{} {}", size(RowFilter::Best), size(RowFilter::None));
    }
}
