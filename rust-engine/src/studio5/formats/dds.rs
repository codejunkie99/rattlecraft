//! DirectDraw surfaces (DDS): the first picture of the file, as plain pixels or in the block
//! formats BC1 to BC5 and BC7.

use rayon::prelude::*;

use super::bytes::Reader;
use super::pictures::{size, surface};
use crate::rt_core::raster::Surface;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Block {
    Bc1,
    Bc2,
    Bc3,
    Bc4,
    Bc5,
    Bc7,
}

/// Four pixels in each row of a block.
type Pixels = [[u8; 4]; 16];

pub fn read(b: &[u8]) -> Result<Surface, String> {
    let mut r = Reader::new(b, "DDS");
    if r.take(4)? != b"DDS " || r.u32le()? != 124 {
        return Err("The file is not a DDS picture".into());
    }
    r.skip(4)?;
    let (h, w) = (r.u32le()?, r.u32le()?);
    let (w, h) = size(w, h)?;
    r.seek(80)?;
    let flags = r.u32le()?;
    let code = r.array::<4>()?;
    let bits = r.u32le()? as usize;
    let mut masks = [r.u32le()?, r.u32le()?, r.u32le()?, r.u32le()?];
    r.seek(128)?;
    if flags & 4 == 0 {
        // Without the flag for an alpha channel, the fourth mask has no meaning.
        if flags & 1 == 0 {
            masks[3] = 0;
        }
        // A gray picture has only the first mask.
        if flags & 0x20000 != 0 || (masks[1] | masks[2]) == 0 {
            (masks[1], masks[2]) = (masks[0], masks[0]);
        }
        return plain(&mut r, w, h, bits, masks);
    }
    let block = match &code {
        b"DXT1" => Block::Bc1,
        b"DXT2" | b"DXT3" => Block::Bc2,
        b"DXT4" | b"DXT5" => Block::Bc3,
        b"ATI1" | b"BC4U" => Block::Bc4,
        b"ATI2" | b"BC5U" => Block::Bc5,
        b"DX10" => {
            let format = r.u32le()?;
            r.skip(16)?;
            match format {
                27..=29 => return plain(&mut r, w, h, 32, [0xff, 0xff00, 0xff_0000, 0xff00_0000]),
                87 | 91 => return plain(&mut r, w, h, 32, [0xff_0000, 0xff00, 0xff, 0xff00_0000]),
                88 | 93 => return plain(&mut r, w, h, 32, [0xff_0000, 0xff00, 0xff, 0]),
                61 => return plain(&mut r, w, h, 8, [0xff, 0xff, 0xff, 0]),
                70..=72 => Block::Bc1,
                73..=75 => Block::Bc2,
                76..=78 => Block::Bc3,
                79 | 80 => Block::Bc4,
                82 | 83 => Block::Bc5,
                97..=99 => Block::Bc7,
                _ => return Err(format!("The DDS format with the number {format} is not supported")),
            }
        }
        _ => return Err(format!("The DDS format {:?} is not supported", String::from_utf8_lossy(&code))),
    };
    let bytes = if matches!(block, Block::Bc1 | Block::Bc4) { 8 } else { 16 };
    let columns = w.div_ceil(4);
    let data = r.take(columns * h.div_ceil(4) * bytes)?;
    let mut out = vec![0u8; w * h * 4];
    out.par_chunks_mut(w * 16).zip(data.par_chunks_exact(columns * bytes)).for_each(|(rows, blocks)| {
        for (i, b) in blocks.chunks_exact(bytes).enumerate() {
            let p = decode(block, b);
            for (y, row) in rows.chunks_exact_mut(w * 4).enumerate() {
                for x in 0..4.min(w - i * 4) {
                    let at = (i * 4 + x) * 4;
                    row[at..at + 4].copy_from_slice(&p[y * 4 + x]);
                }
            }
        }
    });
    Ok(surface(w, h, out))
}

/// Pixels with one bit mask for each channel. A channel without a mask is opaque or black.
fn plain(r: &mut Reader, w: usize, h: usize, bits: usize, masks: [u32; 4]) -> Result<Surface, String> {
    if !matches!(bits, 8 | 16 | 24 | 32) || masks[0] == 0 {
        return Err(format!("A DDS picture with {bits} bits in this layout is not supported"));
    }
    let bytes = bits / 8;
    let data = r.take(w * h * bytes)?;
    let part = |v: u32, m: u32| (((v & m) >> m.trailing_zeros()) as u64 * 255 / (m >> m.trailing_zeros()) as u64) as u8;
    let mut out = Vec::with_capacity(w * h * 4);
    for p in data.chunks_exact(bytes) {
        let v = p.iter().rev().fold(0u32, |v, b| v << 8 | *b as u32);
        out.extend([0, 1, 2].map(|i| if masks[i] == 0 { 0 } else { part(v, masks[i]) }));
        out.push(if masks[3] == 0 { 255 } else { part(v, masks[3]) });
    }
    Ok(surface(w, h, out))
}

fn decode(block: Block, b: &[u8]) -> Pixels {
    let mut p = [[0, 0, 0, 255]; 16];
    match block {
        Block::Bc1 => colors(b, true, &mut p),
        Block::Bc2 => {
            colors(&b[8..], false, &mut p);
            for (i, p) in p.iter_mut().enumerate() {
                p[3] = (b[i / 2] >> (i % 2 * 4) & 15) * 17;
            }
        }
        Block::Bc3 => {
            colors(&b[8..], false, &mut p);
            let a = ramp(b);
            p.iter_mut().zip(a).for_each(|(p, a)| p[3] = a);
        }
        Block::Bc4 => p.iter_mut().zip(ramp(b)).for_each(|(p, v)| *p = [v, v, v, 255]),
        Block::Bc5 => {
            let (x, y) = (ramp(b), ramp(&b[8..]));
            for (i, p) in p.iter_mut().enumerate() {
                // Two channels hold the direction of a normal map. The length is 1.
                let (u, v) = (x[i] as f32 / 127.5 - 1.0, y[i] as f32 / 127.5 - 1.0);
                let z = (1.0 - u * u - v * v).max(0.0).sqrt();
                *p = [x[i], y[i], ((z + 1.0) * 127.5).round() as u8, 255];
            }
        }
        Block::Bc7 => return bc7(b),
    }
    p
}

/// The color part of BC1, BC2 and BC3.
fn colors(b: &[u8], hole: bool, out: &mut Pixels) {
    let word = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let (c0, c1) = (word(0), word(2));
    let rgb = |c: u16| {
        let (r, g, b) = (c >> 11, c >> 5 & 63, c & 31);
        [(r << 3 | r >> 2) as u32, (g << 2 | g >> 4) as u32, (b << 3 | b >> 2) as u32]
    };
    let (e0, e1) = (rgb(c0), rgb(c1));
    let mix = |m: u32, n: u32| {
        let c: [u8; 3] = std::array::from_fn(|i| ((e0[i] * m + e1[i] * n) / (m + n)) as u8);
        [c[0], c[1], c[2], 255]
    };
    let table = if c0 > c1 || !hole { [mix(1, 0), mix(0, 1), mix(2, 1), mix(1, 2)] } else { [mix(1, 0), mix(0, 1), mix(1, 1), [0; 4]] };
    let bits = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    out.iter_mut().enumerate().for_each(|(i, p)| *p = table[(bits >> (2 * i) & 3) as usize]);
}

/// One channel with 8 levels: the alpha channel of BC3, and BC4 and BC5.
fn ramp(b: &[u8]) -> [u8; 16] {
    let (a, c) = (b[0] as u32, b[1] as u32);
    let level = |i: u32| match i {
        0 => a,
        1 => c,
        _ if a > c => ((8 - i) * a + (i - 1) * c) / 7,
        6 => 0,
        7 => 255,
        _ => ((6 - i) * a + (i - 1) * c) / 5,
    };
    let bits = b[2..8].iter().rev().fold(0u64, |v, b| v << 8 | *b as u64);
    std::array::from_fn(|i| level((bits >> (3 * i) & 7) as u32) as u8)
}

/// Two parts: bit `i` is the part of pixel `i`.
const PARTS_2: [u16; 64] = [
    0xCCCC, 0x8888, 0xEEEE, 0xECC8, 0xC880, 0xFEEC, 0xFEC8, 0xEC80, 0xC800, 0xFFEC, 0xFE80, 0xE800, 0xFFE8, 0xFF00, 0xFFF0, 0xF000,
    0xF710, 0x008E, 0x7100, 0x08CE, 0x008C, 0x7310, 0x3100, 0x8CCE, 0x088C, 0x3110, 0x6666, 0x366C, 0x17E8, 0x0FF0, 0x718E, 0x399C,
    0xAAAA, 0xF0F0, 0x5A5A, 0x33CC, 0x3C3C, 0x55AA, 0x9696, 0xA55A, 0x73CE, 0x13C8, 0x324C, 0x3BDC, 0x6996, 0xC33C, 0x9966, 0x0660,
    0x0272, 0x04E4, 0x4E40, 0x2720, 0xC936, 0x936C, 0x39C6, 0x639C, 0x9336, 0x9CC6, 0x817E, 0xE718, 0xCCF0, 0x0FCC, 0x7744, 0xEE22,
];
/// Three parts: two bits for each pixel.
const PARTS_3: [u32; 64] = [
    0xAA685050, 0x6A5A5040, 0x5A5A4200, 0x5450A0A8, 0xA5A50000, 0xA0A05050, 0x5555A0A0, 0x5A5A5050, 0xAA550000, 0xAA555500, 0xAAAA5500,
    0x90909090, 0x94949494, 0xA4A4A4A4, 0xA9A59450, 0x2A0A4250, 0xA5945040, 0x0A425054, 0xA5A5A500, 0x55A0A0A0, 0xA8A85454, 0x6A6A4040,
    0xA4A45000, 0x1A1A0500, 0x0050A4A4, 0xAAA59090, 0x14696914, 0x69691400, 0xA08585A0, 0xAA821414, 0x50A4A450, 0x6A5A0200, 0xA9A58000,
    0x5090A0A8, 0xA8A09050, 0x24242424, 0x00AA5500, 0x24924924, 0x24499224, 0x50A50A50, 0x500AA550, 0xAAAA4444, 0x66660000, 0xA5A0A5A0,
    0x50A050A0, 0x69286928, 0x44AAAA44, 0x66666600, 0xAA444444, 0x54A854A8, 0x95809580, 0x96969600, 0xA85454A8, 0x80959580, 0xAA141414,
    0x96960000, 0xAAAA1414, 0xA05050A0, 0xA0A5A5A0, 0x96000000, 0x40804080, 0xA9A8A9A8, 0xAAAAAA44, 0x2A4A5254,
];
/// The pixel of the second part whose index has one bit less, with two parts.
const ANCHOR_2: [u8; 64] = [
    15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 2, 8, 2, 2, 8, 8, 15, 2, 8, 2, 2, 8, 8, 2, 2, 15, 15, 6, 8, 2, 8, 15, 15, 2, 8,
    2, 2, 2, 15, 15, 6, 6, 2, 6, 8, 15, 15, 2, 2, 15, 15, 15, 15, 15, 2, 2, 15,
];
/// The same for the second and the third of three parts.
const ANCHOR_3: [[u8; 64]; 2] = [
    [
        3, 3, 15, 15, 8, 3, 15, 15, 8, 8, 6, 6, 6, 5, 3, 3, 3, 3, 8, 15, 3, 3, 6, 10, 5, 8, 8, 6, 8, 5, 15, 15, 8, 15, 3, 5, 6, 10, 8, 15, 15, 3, 15, 5,
        15, 15, 15, 15, 3, 15, 5, 5, 5, 8, 5, 10, 5, 10, 8, 13, 15, 12, 3, 3,
    ],
    [
        15, 8, 8, 3, 15, 15, 3, 8, 15, 15, 15, 15, 15, 15, 15, 8, 15, 8, 15, 3, 15, 8, 15, 8, 3, 15, 6, 10, 15, 15, 10, 8, 15, 3, 15, 10, 10, 8, 9, 10, 6,
        15, 8, 15, 3, 6, 6, 8, 15, 3, 15, 15, 15, 15, 15, 15, 15, 15, 15, 15, 3, 15, 15, 8,
    ],
];

/// Parts, partition bits, rotation bits, index selection bits, color bits, alpha bits, a bit for
/// each end color, a shared bit for each part, index bits, second index bits.
const MODES: [[usize; 10]; 8] = [
    [3, 4, 0, 0, 4, 0, 1, 0, 3, 0],
    [2, 6, 0, 0, 6, 0, 0, 1, 3, 0],
    [3, 6, 0, 0, 5, 0, 0, 0, 2, 0],
    [2, 6, 0, 0, 7, 0, 1, 0, 2, 0],
    [1, 0, 2, 1, 5, 6, 0, 0, 2, 3],
    [1, 0, 2, 0, 7, 8, 0, 0, 2, 2],
    [1, 0, 0, 0, 7, 7, 1, 0, 4, 0],
    [2, 6, 0, 0, 5, 5, 1, 0, 2, 0],
];

fn weight(bits: usize, index: usize) -> u32 {
    match bits {
        2 => [0, 21, 43, 64][index & 3],
        3 => [0, 9, 18, 27, 37, 46, 55, 64][index & 7],
        _ => [0, 4, 9, 13, 17, 21, 26, 30, 34, 38, 43, 47, 51, 55, 60, 64][index & 15],
    }
}

fn bc7(b: &[u8]) -> Pixels {
    let mut v = b.iter().take(16).rev().fold(0u128, |v, b| v << 8 | *b as u128);
    let mode = v.trailing_zeros() as usize;
    // A block without a mode is transparent.
    let Some(&[parts, pb, rb, sb, cb, ab, own, shared, ib, ib2]) = MODES.get(mode) else { return [[0; 4]; 16] };
    let mut take = |n: usize| {
        let out = (v & ((1 << n) - 1)) as usize;
        v >>= n;
        out
    };
    take(mode + 1);
    let (part, rotation, swap) = (take(pb), take(rb), take(sb) == 1);
    let mut ends = [[0u32; 4]; 6];
    for c in 0..4 {
        for e in ends.iter_mut().take(parts * 2) {
            e[c] = take(if c == 3 { ab } else { cb }) as u32;
        }
    }
    let (mut color_bits, mut alpha_bits) = (cb, ab);
    if own + shared > 0 {
        let mut last = 0;
        for (i, e) in ends.iter_mut().enumerate().take(parts * 2) {
            if own == 1 || i % 2 == 0 {
                last = take(1) as u32;
            }
            e.iter_mut().for_each(|v| *v = *v << 1 | last);
        }
        color_bits += 1;
        alpha_bits += usize::from(ab > 0);
    }
    for e in ends.iter_mut().take(parts * 2) {
        for (c, v) in e.iter_mut().enumerate() {
            let n = if c == 3 { alpha_bits } else { color_bits };
            *v = if c == 3 && ab == 0 { 255 } else { *v << (8 - n) | *v >> (2 * n - 8) };
        }
    }
    let place = |i: usize| match parts {
        1 => 0,
        2 => (PARTS_2[part] >> i & 1) as usize,
        _ => (PARTS_3[part] >> (2 * i) & 3) as usize,
    };
    let anchor = |i: usize| {
        i == 0 || (parts == 2 && i == ANCHOR_2[part] as usize) || (parts == 3 && (i == ANCHOR_3[0][part] as usize || i == ANCHOR_3[1][part] as usize))
    };
    let first: [usize; 16] = std::array::from_fn(|i| take(ib - usize::from(anchor(i))));
    let second: [usize; 16] = if ib2 == 0 { first } else { std::array::from_fn(|i| take(ib2 - usize::from(i == 0))) };
    let ib2 = if ib2 == 0 { ib } else { ib2 };
    std::array::from_fn(|i| {
        let e = place(i) * 2;
        let (mut wc, mut wa) = (weight(ib, first[i]), weight(ib2, second[i]));
        if swap {
            (wc, wa) = (wa, wc);
        }
        let mut p: [u8; 4] = std::array::from_fn(|c| {
            let w = if c == 3 { wa } else { wc };
            ((ends[e][c] * (64 - w) + ends[e + 1][c] * w + 32) >> 6) as u8
        });
        if rotation > 0 {
            p.swap(3, rotation - 1);
        }
        p
    })
}

#[cfg(test)]
mod tests {
    use super::super::bytes::Put;
    use super::*;

    fn file(w: u32, h: u32, code: &[u8; 4], format: Option<u32>, data: &[u8]) -> Vec<u8> {
        let mut f = b"DDS ".to_vec();
        [124, 0x1007, h, w].into_iter().for_each(|v| f.u32le(v));
        f.resize(76, 0);
        [32, 4].into_iter().for_each(|v| f.u32le(v));
        f.extend(code);
        f.resize(128, 0);
        if let Some(n) = format {
            [n, 3, 0, 1, 0].into_iter().for_each(|v| f.u32le(v));
        }
        f.extend(data);
        f
    }

    #[test]
    fn blocks_have_their_colors() {
        // Red and blue ends. The first four pixels use the four colors of the table.
        let s = read(&file(3, 2, b"DXT1", None, &[0, 0xf8, 0x1f, 0, 0b1110_0100, 0, 0, 0])).unwrap();
        assert_eq!((s.w, s.h), (3, 2));
        assert_eq!(s.data[..12], [255, 0, 0, 255, 0, 0, 255, 255, 170, 0, 85, 255]);
        let s = read(&file(4, 4, b"ATI1", None, &[200, 100, 0b10_001_000, 0, 0, 0, 0, 0])).unwrap();
        assert_eq!((s.data[0], s.data[4], s.data[8]), (200, 100, (6 * 200 + 100) / 7));
    }

    #[test]
    fn a_bc7_block_of_mode_6_has_one_color() {
        // Seven bits for each value, then one shared bit for each end: 0x55 * 2 + 1 = 171.
        let mut v: u128 = 1 << 6;
        (0..8).for_each(|i| v |= 0x55 << (7 + 7 * i));
        v |= 0b11 << 63;
        let s = read(&file(4, 4, b"DX10", Some(98), &v.to_le_bytes())).unwrap();
        assert!(s.data.iter().all(|v| *v == 171));
    }

    /// The pixel with the short index is always a pixel of its own part.
    #[test]
    fn the_part_tables_agree_with_the_anchor_tables() {
        for i in 0..64 {
            assert_eq!(PARTS_2[i] >> ANCHOR_2[i] & 1, 1, "{i}");
            assert_eq!((PARTS_2[i] & 1, PARTS_3[i] & 3), (0, 0), "{i}");
            for k in 0..2 {
                assert_eq!(PARTS_3[i] >> (2 * ANCHOR_3[k][i]) & 3, k as u32 + 1, "{i} {k}");
            }
        }
    }

    #[test]
    fn cut_files_give_errors() {
        let f = file(4, 4, b"DX10", Some(98), &[1; 16]);
        for n in 0..f.len() {
            assert!(read(&f[..n]).is_err(), "{n}");
        }
        assert!(read(&file(16000, 16000, b"DXT5", None, &[0; 16])).is_err());
        assert!(read(&file(4, 4, b"ABCD", None, &[0; 16])).is_err());
    }
}
