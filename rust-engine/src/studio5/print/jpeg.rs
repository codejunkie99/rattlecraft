//! A baseline JPEG encoder for the `DCTDecode` streams of a PDF file.
//!
//! The encoder of the `image` crate has no CMYK. This one writes 1, 3 or 4 components without
//! chroma subsampling, because thin colored lines lose their color on paper with subsampling.
//! Each row of blocks is one restart interval, so the rows can be encoded in parallel.

use std::ops::Range;

use rayon::prelude::*;

/// JPEG stores each side with 16 bits.
pub const MAX_SIDE: u32 = 65535;

/// Position in the 8 x 8 block for each step of the zigzag order.
const ZIGZAG: [u8; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49,
    56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// Quantization tables of annex K.1, row by row.
const LUMA: [u16; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, 12, 12, 14, 19, 26, 58, 60, 55, 14, 13, 16, 24, 40, 57, 69, 56, 14, 17, 22, 29, 51, 87, 80, 62, 18,
    22, 37, 56, 68, 109, 103, 77, 24, 35, 55, 64, 81, 104, 113, 92, 49, 64, 78, 87, 103, 121, 120, 101, 72, 92, 95, 98, 112, 100, 103,
    99,
];
const CHROMA: [u16; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, 18, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
];

/// The number of codes for each length from 1 to 16 bits, and the symbols (annex K.3).
struct Table {
    lengths: [u8; 16],
    symbols: &'static [u8],
}

const DC_LUMA: Table =
    Table { lengths: [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0], symbols: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11] };
const DC_CHROMA: Table =
    Table { lengths: [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0], symbols: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11] };
const AC_LUMA: Table = Table {
    lengths: [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d],
    symbols: &[
        0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81,
        0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18,
        0x19, 0x1a, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
        0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75,
        0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99,
        0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3,
        0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5,
        0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
    ],
};
const AC_CHROMA: Table = Table {
    lengths: [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77],
    symbols: &[
        0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13, 0x22, 0x32, 0x81, 0x08,
        0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0, 0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25,
        0xf1, 0x17, 0x18, 0x19, 0x1a, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47,
        0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74,
        0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97,
        0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba,
        0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe2, 0xe3, 0xe4,
        0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
    ],
};

/// Code and code length for each symbol.
type Codes = [(u16, u8); 256];

fn codes(t: &Table) -> Codes {
    let mut out = [(0, 0); 256];
    let (mut code, mut k) = (0u32, 0);
    for (i, &n) in t.lengths.iter().enumerate() {
        for _ in 0..n {
            out[t.symbols[k] as usize] = (code as u16, i as u8 + 1);
            code += 1;
            k += 1;
        }
        code <<= 1;
    }
    out
}

/// The quantization table for a quality from 1 to 100. The scale is the scale of libjpeg.
fn quantizer(base: &[u16; 64], quality: u8) -> [u8; 64] {
    let q = quality.clamp(1, 100) as u32;
    let scale = if q < 50 { 5000 / q } else { 200 - 2 * q };
    base.map(|v| ((v as u32 * scale + 50) / 100).clamp(1, 255) as u8)
}

struct Bits {
    out: Vec<u8>,
    hold: u64,
    count: u32,
}

impl Bits {
    fn put(&mut self, value: u32, n: u32) {
        self.hold = self.hold << n | value as u64;
        self.count += n;
        while self.count >= 8 {
            self.count -= 8;
            let b = (self.hold >> self.count) as u8;
            self.out.push(b);
            // A zero byte after 0xFF tells the decoder that this is not a marker.
            if b == 0xFF {
                self.out.push(0);
            }
        }
        self.hold &= (1 << self.count) - 1;
    }

    fn finish(mut self) -> Vec<u8> {
        if self.count > 0 {
            let n = 8 - self.count;
            self.put((1 << n) - 1, n);
        }
        self.out
    }
}

/// The scaled forward transform of Arai, Agui and Nakajima. Each output value has a scale
/// factor that [`divisors`] removes.
fn transform(d: &mut [f32; 64]) {
    let mut pass = |start: usize, step: usize| {
        let at = |i: usize| start + i * step;
        let (a, b) = (d[at(0)], d[at(7)]);
        let (t0, t7) = (a + b, a - b);
        let (a, b) = (d[at(1)], d[at(6)]);
        let (t1, t6) = (a + b, a - b);
        let (a, b) = (d[at(2)], d[at(5)]);
        let (t2, t5) = (a + b, a - b);
        let (a, b) = (d[at(3)], d[at(4)]);
        let (t3, t4) = (a + b, a - b);

        let (e0, e3, e1, e2) = (t0 + t3, t0 - t3, t1 + t2, t1 - t2);
        d[at(0)] = e0 + e1;
        d[at(4)] = e0 - e1;
        let z = (e2 + e3) * std::f32::consts::FRAC_1_SQRT_2;
        d[at(2)] = e3 + z;
        d[at(6)] = e3 - z;

        let (o0, o1, o2) = (t4 + t5, t5 + t6, t6 + t7);
        let z5 = (o0 - o2) * 0.382_683_43;
        let z2 = 0.541_196_1 * o0 + z5;
        let z4 = 1.306_563 * o2 + z5;
        let z3 = o1 * std::f32::consts::FRAC_1_SQRT_2;
        let (p, q) = (t7 + z3, t7 - z3);
        d[at(5)] = q + z2;
        d[at(3)] = q - z2;
        d[at(1)] = p + z4;
        d[at(7)] = p - z4;
    };
    for row in 0..8 {
        pass(row * 8, 1);
    }
    for col in 0..8 {
        pass(col, 8);
    }
}

/// One factor for each coefficient: 1 / (quantizer x scale of the transform).
fn divisors(q: &[u8; 64]) -> [f32; 64] {
    const S: [f64; 8] = [1.0, 1.387_039_845, 1.306_562_965, 1.175_875_602, 1.0, 0.785_694_958, 0.541_196_100, 0.275_899_379];
    std::array::from_fn(|i| (1.0 / (q[i] as f64 * S[i / 8] * S[i % 8] * 8.0)) as f32)
}

struct Component {
    divisors: [f32; 64],
    dc: Codes,
    ac: Codes,
}

fn encode_block(bits: &mut Bits, block: &mut [f32; 64], c: &Component, last_dc: &mut i32) {
    transform(block);
    let coef = |i: usize| (block[i] * c.divisors[i]).round() as i32;
    // The size class of a value and its bits. Negative values use the one's complement.
    let class = |v: i32| 32 - v.unsigned_abs().leading_zeros();
    let low = |v: i32, n: u32| (if v < 0 { v - 1 } else { v }) as u32 & ((1u32 << n) - 1);
    let dc = coef(0);
    let diff = dc - *last_dc;
    *last_dc = dc;
    let n = class(diff);
    let (code, len) = c.dc[n as usize];
    bits.put(code as u32, len as u32);
    bits.put(low(diff, n), n);
    let mut run = 0;
    for &z in &ZIGZAG[1..] {
        // Baseline JPEG has at most 10 bits for these values.
        let v = coef(z as usize).clamp(-1023, 1023);
        if v == 0 {
            run += 1;
            continue;
        }
        while run >= 16 {
            let (code, len) = c.ac[0xF0];
            bits.put(code as u32, len as u32);
            run -= 16;
        }
        let n = class(v);
        let (code, len) = c.ac[(run << 4 | n) as usize];
        bits.put(code as u32, len as u32);
        bits.put(low(v, n), n);
        run = 0;
    }
    if run > 0 {
        let (code, len) = c.ac[0];
        bits.put(code as u32, len as u32);
    }
}

fn segment(out: &mut Vec<u8>, marker: u8, body: &[u8]) {
    out.extend_from_slice(&[0xFF, marker]);
    out.extend_from_slice(&(body.len() as u16 + 2).to_be_bytes());
    out.extend_from_slice(body);
}

/// Encodes an image with 1 (gray), 3 (RGB) or 4 (CMYK, 0 = no ink) bytes for each pixel.
/// `read` gives packed rows for a range of rows.
pub fn encode(w: u32, h: u32, channels: usize, quality: u8, read: &(dyn Fn(Range<u32>) -> Vec<u8> + Sync)) -> Result<Vec<u8>, String> {
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!("JPEG cannot store an image of {w} x {h} pixels. The limit is {MAX_SIDE} pixels for each side"));
    }
    if !matches!(channels, 1 | 3 | 4) {
        return Err(format!("JPEG cannot store {channels} channels"));
    }
    let (luma, chroma) = (quantizer(&LUMA, quality), quantizer(&CHROMA, quality));
    let part = |chroma_part: bool| Component {
        divisors: divisors(if chroma_part { &chroma } else { &luma }),
        dc: codes(if chroma_part { &DC_CHROMA } else { &DC_LUMA }),
        ac: codes(if chroma_part { &AC_CHROMA } else { &AC_LUMA }),
    };
    // Only YCbCr has color differences. The four inks use the table for lightness.
    let is_chroma = |c: usize| channels == 3 && c > 0;
    let parts = [part(false), part(true)];

    let mut out = vec![0xFF, 0xD8];
    if channels == 4 {
        // Adobe marker, transform 0: the four values are cyan, magenta, yellow and black.
        segment(&mut out, 0xEE, b"Adobe\0\x64\0\0\0\0\0");
    } else {
        segment(&mut out, 0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    }
    for (id, table) in [(0u8, &luma), (1, &chroma)] {
        if id == 0 || channels == 3 {
            let mut body = vec![id];
            body.extend(ZIGZAG.iter().map(|&z| table[z as usize]));
            segment(&mut out, 0xDB, &body);
        }
    }
    let mut frame = vec![8];
    frame.extend_from_slice(&(h as u16).to_be_bytes());
    frame.extend_from_slice(&(w as u16).to_be_bytes());
    frame.push(channels as u8);
    let mut scan = vec![channels as u8];
    for c in 0..channels {
        let id = c as u8 + 1;
        frame.extend_from_slice(&[id, 0x11, is_chroma(c) as u8]);
        scan.extend_from_slice(&[id, if is_chroma(c) { 0x11 } else { 0 }]);
    }
    scan.extend_from_slice(&[0, 63, 0]);
    segment(&mut out, 0xC0, &frame);
    for (id, table) in [(0x00u8, &DC_LUMA), (0x10, &AC_LUMA), (0x01, &DC_CHROMA), (0x11, &AC_CHROMA)] {
        if id & 1 == 0 || channels == 3 {
            segment(&mut out, 0xC4, &[&[id], &table.lengths[..], table.symbols].concat());
        }
    }
    let per_row = w.div_ceil(8);
    segment(&mut out, 0xDD, &(per_row as u16).to_be_bytes());
    segment(&mut out, 0xDA, &scan);

    let stride = w as usize * channels;
    let rows: Vec<Vec<u8>> = (0..h.div_ceil(8))
        .into_par_iter()
        .map(|by| {
            let range = by * 8..(by * 8 + 8).min(h);
            let lines = range.len();
            let mut data = read(range);
            data.resize(stride * lines, 0);
            let mut bits = Bits { out: Vec::with_capacity(stride), hold: 0, count: 0 };
            let mut last = [0i32; 4];
            let mut blocks = [[0f32; 64]; 4];
            for bx in 0..per_row as usize {
                for y in 0..8 {
                    // The last pixel repeats outside the image, so no edge appears there.
                    let line = &data[y.min(lines - 1) * stride..][..stride];
                    for x in 0..8 {
                        let p = &line[(bx * 8 + x).min(w as usize - 1) * channels..][..channels];
                        let i = y * 8 + x;
                        if let [r, g, b] = *p {
                            let (r, g, b) = (r as f32, g as f32, b as f32);
                            blocks[0][i] = 0.299 * r + 0.587 * g + 0.114 * b - 128.0;
                            blocks[1][i] = -0.168_735_9 * r - 0.331_264_1 * g + 0.5 * b;
                            blocks[2][i] = 0.5 * r - 0.418_687_6 * g - 0.081_312_4 * b;
                        } else {
                            for (block, v) in blocks.iter_mut().zip(p) {
                                block[i] = *v as f32 - 128.0;
                            }
                        }
                    }
                }
                for c in 0..channels {
                    encode_block(&mut bits, &mut blocks[c], &parts[is_chroma(c) as usize], &mut last[c]);
                }
            }
            bits.finish()
        })
        .collect();
    let count = rows.len();
    out.reserve(rows.iter().map(|r| r.len() + 2).sum::<usize>() + 2);
    for (i, row) in rows.into_iter().enumerate() {
        out.extend_from_slice(&row);
        if i + 1 < count {
            out.extend_from_slice(&[0xFF, 0xD0 + (i % 8) as u8]);
        }
    }
    out.extend_from_slice(&[0xFF, 0xD9]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32, channels: usize) -> Vec<u8> {
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                for c in 0..channels as u32 {
                    v.push(((x * (3 + c) + y * 2) % 200 + 20 * c) as u8);
                }
            }
        }
        v
    }

    fn encoded(data: &[u8], w: u32, h: u32, channels: usize, quality: u8) -> Vec<u8> {
        let stride = w as usize * channels;
        encode(w, h, channels, quality, &|r| data[r.start as usize * stride..r.end as usize * stride].to_vec()).unwrap()
    }

    #[test]
    fn the_transform_matches_the_definition() {
        let mut block: [f32; 64] = std::array::from_fn(|i| ((i * 37 + i * i) % 251) as f32 - 128.0);
        let input = block;
        transform(&mut block);
        let d = divisors(&[1; 64]);
        for v in 0..8 {
            for u in 0..8 {
                let norm = |k: usize| if k == 0 { std::f64::consts::FRAC_1_SQRT_2 } else { 1.0 };
                let mut sum = 0.0;
                for y in 0..8 {
                    for x in 0..8 {
                        let cos = |p: usize, k: usize| ((2 * p + 1) as f64 * k as f64 * std::f64::consts::PI / 16.0).cos();
                        sum += input[y * 8 + x] as f64 * cos(x, u) * cos(y, v);
                    }
                }
                let want = sum * norm(u) * norm(v) / 4.0;
                let got = (block[v * 8 + u] * d[v * 8 + u]) as f64;
                assert!((got - want).abs() < 1e-3, "{u} {v}: {got} {want}");
            }
        }
    }

    #[test]
    fn a_decoder_reads_gray_and_rgb_images() {
        // Sizes that are and are not multiples of 8, and more than 8 rows of blocks.
        for (w, h) in [(1, 1), (8, 8), (17, 70), (33, 9)] {
            for channels in [1, 3] {
                let data = picture(w, h, channels);
                let jpg = encoded(&data, w, h, channels, 100);
                let img = image::load_from_memory_with_format(&jpg, image::ImageFormat::Jpeg).unwrap();
                assert_eq!((img.width(), img.height()), (w, h));
                let got = if channels == 1 { img.to_luma8().into_raw() } else { img.to_rgb8().into_raw() };
                let worst = got.iter().zip(&data).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                assert!(worst <= 6, "{w}x{h}x{channels}: {worst}");
            }
        }
    }

    #[test]
    fn a_lower_quality_makes_a_smaller_file() {
        let data = picture(200, 100, 3);
        let sizes: Vec<usize> = [100, 90, 50, 10, 1].iter().map(|q| encoded(&data, 200, 100, 3, *q).len()).collect();
        assert!(sizes.windows(2).all(|p| p[1] < p[0]), "{sizes:?}");
    }

    #[test]
    fn cmyk_files_have_four_components_and_the_adobe_marker() {
        let data = picture(20, 20, 4);
        let jpg = encoded(&data, 20, 20, 4, 95);
        let has = |m: &[u8]| jpg.windows(m.len()).any(|w| w == m);
        assert!(has(b"\xFF\xEE\0\x0EAdobe"));
        assert!(has(&[0xFF, 0xC0, 0, 20, 8, 0, 20, 0, 20, 4]));
    }

    #[test]
    fn impossible_sizes_give_errors() {
        let none = |_: Range<u32>| Vec::new();
        assert!(encode(0, 4, 3, 90, &none).is_err());
        assert!(encode(4, 70000, 3, 90, &none).is_err());
        assert!(encode(4, 4, 2, 90, &none).is_err());
        // Missing data gives a black image, not a panic.
        assert!(encode(9, 9, 3, 90, &none).is_ok());
    }
}
