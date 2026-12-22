//! Raw files: a reader for DNG and TIFF/EP, demosaicing and the color of the camera.

use std::collections::HashMap;

use rayon::prelude::*;
use serde_json::{Value, json};

use super::color::{D50, D65, REC2020_PRIMARIES, SPACES, Xy, adapt, rgb_to_xyz, xy_to_temperature, xy_to_xyz, xyz_to_xy};
use super::develop::{DevelopParams, Frame, RenderOptions, develop_frame};
use super::fastmath::smoothstep;
use super::linalg::Mat3;
use super::merge::{NewLayer, new_document, round};
use super::plane::Plane;
use crate::rt_core::color::BitDepth;
use crate::session::StudioSession;
use crate::studio5::params::Params;

/// Larger images need too much memory.
const MAX_PIXELS: usize = 250_000_000;

/// A TIFF file with its byte order.
struct Tiff<'a> {
    d: &'a [u8],
    little: bool,
}

#[derive(Clone, Copy)]
struct Entry {
    kind: u16,
    count: usize,
    at: usize,
}

type Ifd = HashMap<u16, Entry>;

impl<'a> Tiff<'a> {
    fn open(d: &'a [u8]) -> Option<(Self, usize)> {
        let little = match d.get(..4)? {
            [b'I', b'I', 42, 0] => true,
            [b'M', b'M', 0, 42] => false,
            _ => return None,
        };
        let t = Self { d, little };
        let first = t.u32(4)? as usize;
        Some((t, first))
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let b: [u8; 2] = self.d.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b: [u8; 4] = self.d.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    }

    /// Reads a directory and the position of the next directory.
    fn ifd(&self, at: usize) -> Option<(Ifd, usize)> {
        let n = self.u16(at)? as usize;
        let mut out = Ifd::new();
        for i in 0..n {
            let e = at + 2 + i * 12;
            let (tag, kind, count) = (self.u16(e)?, self.u16(e + 2)?, self.u32(e + 4)? as usize);
            let size = match kind {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 | 13 => 4,
                5 | 10 | 12 => 8,
                _ => continue,
            };
            let bytes = count.checked_mul(size)?;
            let start = if bytes <= 4 { e + 8 } else { self.u32(e + 8)? as usize };
            if start.checked_add(bytes).is_some_and(|end| end <= self.d.len()) {
                out.insert(tag, Entry { kind, count, at: start });
            }
        }
        Some((out, self.u32(at + 2 + n * 12).unwrap_or(0) as usize))
    }

    fn number(&self, e: &Entry, i: usize) -> Option<f64> {
        let signed = |v: u32| v as i32 as f64;
        Some(match e.kind {
            1 | 2 | 7 => *self.d.get(e.at + i)? as f64,
            6 => *self.d.get(e.at + i)? as i8 as f64,
            3 => self.u16(e.at + i * 2)? as f64,
            8 => self.u16(e.at + i * 2)? as i16 as f64,
            4 | 13 => self.u32(e.at + i * 4)? as f64,
            9 => signed(self.u32(e.at + i * 4)?),
            11 => f32::from_bits(self.u32(e.at + i * 4)?) as f64,
            5 | 10 => {
                let (a, b) = (self.u32(e.at + i * 8)?, self.u32(e.at + i * 8 + 4)?);
                let (a, b) = if e.kind == 5 { (a as f64, b as f64) } else { (signed(a), signed(b)) };
                if b == 0.0 { 0.0 } else { a / b }
            }
            12 => {
                let (a, b) = (self.u32(e.at + i * 8)? as u64, self.u32(e.at + i * 8 + 4)? as u64);
                f64::from_bits(if self.little { b << 32 | a } else { a << 32 | b })
            }
            _ => return None,
        })
        .filter(|v| v.is_finite())
    }

    fn numbers(&self, d: &Ifd, tag: u16) -> Vec<f64> {
        d.get(&tag).map_or_else(Vec::new, |e| (0..e.count.min(1 << 22)).map_while(|i| self.number(e, i)).collect())
    }

    fn one(&self, d: &Ifd, tag: u16) -> Option<f64> {
        d.get(&tag).and_then(|e| self.number(e, 0))
    }

    fn text(&self, d: &Ifd, tag: u16) -> String {
        let b = d.get(&tag).and_then(|e| self.d.get(e.at..e.at + e.count)).unwrap_or(&[]);
        String::from_utf8_lossy(b).trim_matches(['\0', ' ']).to_string()
    }
}

/// The colors of the filter in front of the sensor, for the active area.
#[derive(Clone, Debug, PartialEq)]
pub struct Cfa {
    pub w: usize,
    pub h: usize,
    /// 0 is red, 1 is green and 2 is blue.
    pub colors: Vec<u8>,
}

impl Cfa {
    #[inline(always)]
    pub fn at(&self, x: usize, y: usize) -> usize {
        self.colors[y % self.h * self.w + x % self.w] as usize
    }
}

/// The data of a raw file before the demosaicing.
pub struct RawImage {
    /// One plane with a filter pattern, or three planes of a linear file. White is 1.
    pub planes: Vec<Plane>,
    pub cfa: Option<Cfa>,
    /// The camera color of a white object, with the largest value 1.
    pub neutral: [f64; 3],
    /// From balanced camera colors to linear working light.
    pub to_work: Mat3,
    pub baseline_exposure: f64,
    /// Left, top, width and height of the picture in the active area.
    pub crop: [usize; 4],
    pub orientation: u16,
    pub camera: String,
    pub bits: u32,
    pub compression: u32,
    /// Color temperature of the light when the photo was taken.
    pub temperature: f64,
}

/// The name of a camera format that the reader cannot decode.
fn other_format(d: &[u8]) -> Option<&'static str> {
    let has = |at: usize, s: &[u8]| d.get(at..at + s.len()) == Some(s);
    Some(if has(4, b"ftypcrx") {
        "Canon CR3"
    } else if has(0, b"II*\0") && has(8, b"CR") {
        "Canon CR2"
    } else if has(0, b"FUJIFILMCCD-RAW") {
        "Fujifilm RAF"
    } else if has(0, b"IIU\0") {
        "Panasonic RW2"
    } else if has(0, b"IIRO") || has(0, b"IIRS") || has(0, b"MMOR") {
        "Olympus ORF"
    } else if has(0, b"FOVb") {
        "Sigma X3F"
    } else if has(0, b"\0MRM") {
        "Minolta MRW"
    } else {
        return None;
    })
}

/// Reads a DNG or TIFF/EP file. `Ok(None)` is a file without raw data, for example a normal TIFF.
pub fn read_raw(d: &[u8]) -> Result<Option<RawImage>, String> {
    if let Some(n) = other_format(d) {
        return Err(format!("{n} files are not supported. Convert the file to DNG"));
    }
    let Some((t, first)) = Tiff::open(d) else { return Ok(None) };
    let damaged = || "The raw file is damaged".to_string();
    let (main, mut next) = t.ifd(first).ok_or_else(damaged)?;
    let mut all = vec![main.clone()];
    let mut places: Vec<usize> = t.numbers(&main, 330).iter().take(16).map(|v| *v as usize).collect();
    while next != 0 && all.len() < 16 {
        let Some((i, n)) = t.ifd(next) else { break };
        places.extend(t.numbers(&i, 330).iter().take(16).map(|v| *v as usize));
        all.push(i);
        next = if n > next { n } else { 0 };
    }
    all.extend(places.iter().take(32).filter_map(|p| t.ifd(*p)).map(|i| i.0));
    let size = |i: &Ifd| t.one(i, 256).unwrap_or(0.0) * t.one(i, 257).unwrap_or(0.0);
    let raw = all
        .iter()
        .filter(|i| matches!(t.one(i, 262).map(|v| v as u32), Some(32803 | 34892)))
        .max_by(|a, b| (t.one(a, 254).unwrap_or(0.0) == 0.0).cmp(&(t.one(b, 254).unwrap_or(0.0) == 0.0)).then(size(a).total_cmp(&size(b))));
    let Some(raw) = raw else { return Ok(None) };
    let camera = {
        let model = t.text(&main, 50708);
        if model.is_empty() { format!("{} {}", t.text(&main, 271), t.text(&main, 272)).trim().to_string() } else { model }
    };
    let get = |tag: u16, default: f64| t.one(raw, tag).unwrap_or(default);
    let (w, h) = (get(256, 0.0) as usize, get(257, 0.0) as usize);
    let linear = get(262, 0.0) as u32 == 34892;
    let spp = get(277, 1.0) as usize;
    if w == 0 || h == 0 || w.checked_mul(h).is_none_or(|n| n > MAX_PIXELS) {
        return Err(format!("The raw image size {w} x {h} is not supported"));
    }
    if spp != if linear { 3 } else { 1 } {
        return Err(format!("Raw data with {spp} samples per pixel is not supported"));
    }
    let bits = get(258, 16.0) as u32;
    let compression = get(259, 1.0) as u32;
    if get(339, 1.0) as u32 != 1 {
        return Err("Raw data with floating point numbers is not supported".into());
    }
    let samples = read_samples(&t, raw, (w, h, spp), bits, compression, &camera)?;
    let largest = if bits >= 16 { 65535.0 } else { ((1u32 << bits) - 1) as f64 };

    // The active area of the sensor.
    let area = t.numbers(raw, 50829);
    let [top, left, bottom, right] = match area[..] {
        [a, b, c, d] if a < c && b < d && c as usize <= h && d as usize <= w => [a as usize, b as usize, c as usize, d as usize],
        _ => [0, 0, h, w],
    };
    let (aw, ah) = (right - left, bottom - top);
    let table = t.numbers(raw, 50712);
    let dims = t.numbers(raw, 50713);
    let (rows, cols) = match dims[..] {
        [r, c] if (1.0..=16.0).contains(&r) && (1.0..=16.0).contains(&c) => (r as usize, c as usize),
        _ => (1, 1),
    };
    let black = t.numbers(raw, 50714);
    let (delta_h, delta_v) = (t.numbers(raw, 50715), t.numbers(raw, 50716));
    let white = t.numbers(raw, 50717);
    let planes: Vec<Plane> = (0..spp)
        .map(|k| {
            let white = white.get(k).or(white.first()).copied().unwrap_or(largest);
            Plane::from_fn(aw, ah, |x, y| {
                let v = samples[((y + top) * w + x + left) * spp + k] as usize;
                let v = if table.is_empty() { v as f64 } else { table[v.min(table.len() - 1)] };
                let b = black.get((y % rows * cols + x % cols) * spp + k).or(black.first()).copied().unwrap_or(0.0);
                let b = b + delta_h.get(x).unwrap_or(&0.0) + delta_v.get(y).unwrap_or(&0.0);
                ((v - b) / (white - b).max(1.0)).clamp(-0.1, 1.0) as f32
            })
        })
        .collect();
    let cfa = if linear { None } else { Some(read_pattern(&t, raw)?) };
    let (neutral, to_work, temperature) = camera_color(&t, &main);
    let (origin, extent) = (t.numbers(raw, 50719), t.numbers(raw, 50720));
    let crop = match (&origin[..], &extent[..]) {
        ([x, y], [cw, ch]) if *x >= 0.0 && *y >= 0.0 && *cw >= 1.0 && *ch >= 1.0 && x + cw <= aw as f64 + 0.5 && y + ch <= ah as f64 + 0.5 => {
            [*x as usize, *y as usize, *cw as usize, *ch as usize]
        }
        _ => [0, 0, aw, ah],
    };
    let orientation = t.one(&main, 274).or(t.one(raw, 274)).unwrap_or(1.0) as u16;
    let baseline_exposure = t.one(&main, 50730).unwrap_or(0.0).clamp(-10.0, 10.0);
    Ok(Some(RawImage { planes, cfa, neutral, to_work, baseline_exposure, crop, orientation, camera, bits, compression, temperature }))
}

fn read_pattern(t: &Tiff, raw: &Ifd) -> Result<Cfa, String> {
    if t.one(raw, 50711).unwrap_or(1.0) as u32 != 1 {
        return Err("A sensor with moved rows is not supported".into());
    }
    let dims = t.numbers(raw, 33421);
    let (h, w) = match dims[..] {
        [r, c] if (1.0..=16.0).contains(&r) && (1.0..=16.0).contains(&c) => (r as usize, c as usize),
        _ => (2, 2),
    };
    let names = t.numbers(raw, 50710);
    let colors: Option<Vec<u8>> = t
        .numbers(raw, 33422)
        .iter()
        .map(|v| {
            let c = if names.is_empty() { *v as u8 } else { names.iter().position(|n| n == v)? as u8 };
            (c < 3).then_some(c)
        })
        .collect();
    let colors = colors.ok_or("The colors of the sensor are not red, green and blue")?;
    if colors.len() != w * h || (0..3).any(|c| !colors.contains(&c)) {
        return Err("The color pattern of the sensor is not complete".into());
    }
    Ok(Cfa { w, h, colors })
}

/// Reads all strips or tiles.
fn read_samples(t: &Tiff, raw: &Ifd, (w, h, spp): (usize, usize, usize), bits: u32, compression: u32, camera: &str) -> Result<Vec<u16>, String> {
    if !matches!(bits, 8 | 10 | 12 | 14 | 16) {
        return Err(format!("Raw data with {bits} bits is not supported"));
    }
    match compression {
        1 | 7 => {}
        34892 => return Err("DNG files with lossy JPEG compression are not supported".into()),
        8 => return Err("DNG files with Deflate compression are not supported".into()),
        34713 => return Err("Nikon NEF files with compression are not supported. Convert the file to DNG".into()),
        32767 => return Err("Sony ARW files with compression are not supported. Convert the file to DNG".into()),
        65535 => return Err("Pentax PEF files with compression are not supported. Convert the file to DNG".into()),
        c => return Err(format!("The raw compression {c} of `{camera}` is not supported")),
    }
    let tiled = raw.contains_key(&324);
    let (offsets, counts) = if tiled { (t.numbers(raw, 324), t.numbers(raw, 325)) } else { (t.numbers(raw, 273), t.numbers(raw, 279)) };
    let (tw, th) = if tiled {
        (t.one(raw, 322).unwrap_or(0.0) as usize, t.one(raw, 323).unwrap_or(0.0) as usize)
    } else {
        (w, (t.one(raw, 278).unwrap_or(h as f64) as usize).min(h))
    };
    if tw == 0 || th == 0 || tw > 65_536 || th > 65_536 || tw * th > MAX_PIXELS {
        return Err("The raw file has a wrong tile size".into());
    }
    let (nx, ny) = (w.div_ceil(tw), h.div_ceil(th));
    if offsets.len() < nx * ny {
        return Err("The raw file does not contain all tiles".into());
    }
    let parts: Vec<Vec<u16>> = (0..nx * ny)
        .into_par_iter()
        .map(|i| {
            let start = offsets[i] as usize;
            let data = t.d.get(start..).ok_or("The raw file is not complete")?;
            let rows = if tiled { th } else { th.min(h - i * th) };
            let n = tw * spp;
            if compression == 7 {
                let data = counts.get(i).and_then(|c| data.get(..*c as usize)).unwrap_or(data);
                let v = decode_ljpeg(data, n * rows)?;
                return Ok(v);
            }
            let line = (n * bits as usize).div_ceil(8);
            let data = data.get(..line * rows).ok_or("The raw file is not complete")?;
            Ok(data.chunks_exact(line).flat_map(|r| unpack(r, n, bits, t.little)).collect())
        })
        .collect::<Result<_, String>>()?;
    let mut out = vec![0u16; w * h * spp];
    out.par_chunks_mut(w * spp).enumerate().for_each(|(y, row)| {
        for tx in 0..nx {
            let p = &parts[y / th * nx + tx];
            let n = tw.min(w - tx * tw) * spp;
            row[tx * tw * spp..][..n].copy_from_slice(&p[y % th * tw * spp..][..n]);
        }
    });
    Ok(out)
}

/// One row of packed values. Values with 10, 12 and 14 bits start with the highest bit.
fn unpack(row: &[u8], n: usize, bits: u32, little: bool) -> Vec<u16> {
    match bits {
        8 => row[..n].iter().map(|v| *v as u16).collect(),
        16 => row.chunks_exact(2).map(|b| if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) }).collect(),
        _ => {
            let (mut acc, mut have, mut bytes) = (0u32, 0u32, row.iter());
            (0..n)
                .map(|_| {
                    while have < bits {
                        acc = acc << 8 | *bytes.next().unwrap_or(&0) as u32;
                        have += 8;
                    }
                    have -= bits;
                    (acc >> have & ((1 << bits) - 1)) as u16
                })
                .collect()
        }
    }
}

/// Reads bits of the coded data of a JPEG file. A zero byte after 0xFF is not data.
struct Bits<'a> {
    d: &'a [u8],
    at: usize,
    acc: u64,
    have: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.have <= 48 {
            let b = match self.d.get(self.at) {
                Some(0xFF) if self.d.get(self.at + 1) == Some(&0) => {
                    self.at += 2;
                    0xFF
                }
                // A marker ends the data. The reader then gets zeros.
                Some(0xFF) | None => 0,
                Some(v) => {
                    self.at += 1;
                    *v
                }
            };
            self.acc = self.acc << 8 | b as u64;
            self.have += 8;
        }
    }

    fn peek16(&mut self) -> usize {
        if self.have < 16 {
            self.fill();
        }
        (self.acc >> (self.have - 16) & 0xFFFF) as usize
    }

    fn take(&mut self, n: u32) -> u32 {
        if self.have < n {
            self.fill();
        }
        self.have -= n;
        (self.acc >> self.have & ((1 << n) - 1)) as u32
    }
}

/// Decodes a lossless JPEG image (process SOF3) to `n` values in reading order.
pub fn decode_ljpeg(d: &[u8], n: usize) -> Result<Vec<u16>, String> {
    let bad = |s: &str| format!("The lossless JPEG data is damaged: {s}");
    if d.get(..2) != Some(&[0xFF, 0xD8]) {
        return Err(bad("no start"));
    }
    // For each 16-bit prefix, a table contains the code length and the number of extra bits.
    let mut tables: [Option<Vec<(u8, u8)>>; 4] = [None, None, None, None];
    let (mut at, mut precision, mut size, mut restart) = (2, 0u32, (0usize, 0usize, 0usize), 0usize);
    let word = |i: usize| d.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize);
    let (selectors, predictor, shift) = loop {
        while d.get(at) == Some(&0xFF) && d.get(at + 1) == Some(&0xFF) {
            at += 1;
        }
        let (Some(0xFF), Some(&m), Some(len)) = (d.get(at), d.get(at + 1), word(at + 2)) else { return Err(bad("no image data")) };
        let body = d.get(at + 4..at + 2 + len.max(2)).ok_or_else(|| bad("short segment"))?;
        at += 2 + len.max(2);
        match m {
            0xC4 => {
                let mut b = body;
                while b.len() >= 17 {
                    let (id, counts) = (b[0] as usize & 15, &b[1..17]);
                    let total: usize = counts.iter().map(|c| *c as usize).sum();
                    let values = b.get(17..17 + total).ok_or_else(|| bad("short code table"))?;
                    let mut table = vec![(0u8, 0u8); 65536];
                    let (mut code, mut k) = (0usize, 0);
                    for (i, c) in counts.iter().enumerate() {
                        let free = 15 - i;
                        for _ in 0..*c {
                            let (a, e) = (code << free, (code + 1) << free);
                            if e > 65536 || values[k] > 16 {
                                return Err(bad("wrong code table"));
                            }
                            table[a..e].fill((i as u8 + 1, values[k]));
                            code += 1;
                            k += 1;
                        }
                        code <<= 1;
                    }
                    *tables.get_mut(id).ok_or_else(|| bad("wrong table number"))? = Some(table);
                    b = &b[17 + total..];
                }
            }
            0xC3 => {
                let [p, h1, h0, w1, w0, c, ..] = *body else { return Err(bad("short frame")) };
                (precision, size) = (p as u32, (u16::from_be_bytes([w1, w0]) as usize, u16::from_be_bytes([h1, h0]) as usize, c as usize));
            }
            0xC0..=0xC2 | 0xC5..=0xC7 | 0xC9..=0xCF => return Err("The JPEG data in the raw file is not lossless".into()),
            0xDD => restart = body.get(..2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]) as usize),
            0xDA => {
                let c = *body.first().unwrap_or(&0) as usize;
                if c != size.2 || body.len() < c * 2 + 4 {
                    return Err(bad("wrong scan"));
                }
                let s: Vec<usize> = (0..c).map(|i| (body[2 + i * 2] >> 4) as usize).collect();
                break (s, body[1 + c * 2], (body[3 + c * 2] & 15) as u32);
            }
            _ => {}
        }
    };
    let (w, h, c) = size;
    if !(2..=16).contains(&precision) || w == 0 || h == 0 || !(1..=4).contains(&c) || !(1..=7).contains(&predictor) || shift >= precision {
        return Err(bad("wrong frame"));
    }
    if w * c * h < n || n > MAX_PIXELS * 3 {
        return Err(bad("wrong size"));
    }
    if restart % w != 0 {
        return Err("Lossless JPEG data with restart markers inside a row is not supported".into());
    }
    let codes: Vec<&Vec<(u8, u8)>> =
        selectors.iter().map(|s| tables.get(*s).and_then(|t| t.as_ref()).ok_or_else(|| bad("missing code table"))).collect::<Result<_, _>>()?;
    let line = w * c;
    let rows = n.div_ceil(line);
    let mut out = vec![0i32; line * rows];
    let mut bits = Bits { d, at, acc: 0, have: 0 };
    let start = 1i32 << (precision - shift - 1);
    let mut first_row = 0;
    for y in 0..rows {
        // The reader supports restart markers at the start of a row, as the cameras write them.
        if restart > 0 && y > 0 && (y * w) % restart == 0 {
            while d.get(bits.at).is_some() && !(d[bits.at] == 0xFF && d.get(bits.at + 1).is_some_and(|m| (0xD0..=0xD7).contains(m))) {
                bits.at += 1;
            }
            bits = Bits { d, at: bits.at + 2, acc: 0, have: 0 };
            first_row = y;
        }
        for x in 0..w {
            for k in 0..c {
                let i = y * line + x * c + k;
                let (len, extra) = codes[k][bits.peek16()];
                if len == 0 {
                    return Err(bad("wrong code"));
                }
                bits.take(len as u32);
                let diff = match extra {
                    0 => 0,
                    16 => 32768,
                    e => {
                        let v = bits.take(e as u32) as i32;
                        if v < 1 << (e - 1) { v - (1 << e) + 1 } else { v }
                    }
                };
                let predicted = if y == first_row {
                    if x == 0 { start } else { out[i - c] }
                } else if x == 0 {
                    out[i - line]
                } else {
                    let (a, b, q) = (out[i - c], out[i - line], out[i - line - c]);
                    match predictor {
                        1 => a,
                        2 => b,
                        3 => q,
                        4 => a + b - q,
                        5 => a + ((b - q) >> 1),
                        6 => b + ((a - q) >> 1),
                        _ => (a + b) >> 1,
                    }
                };
                out[i] = (predicted + diff) & 0xFFFF;
            }
        }
    }
    out.truncate(n);
    Ok(out.into_iter().map(|v| ((v as u32) << shift) as u16).collect())
}

/// The temperature of a light source of the Exif standard.
fn illuminant(v: f64) -> f64 {
    match v as u32 {
        3 | 17 => 2856.0,
        24 => 3200.0,
        2 | 14 => 4150.0,
        23 => 5003.0,
        1 | 4 | 9 | 18 | 20 => 5503.0,
        10 | 19 | 21 => 6504.0,
        11 | 22 => 7504.0,
        12 => 6430.0,
        13 => 5000.0,
        15 => 3450.0,
        _ => 5003.0,
    }
}

/// The color transform of the DNG specification: neutral color, transform and temperature.
fn camera_color(t: &Tiff, main: &Ifd) -> ([f64; 3], Mat3, f64) {
    let matrix = |tag: u16| -> Option<Mat3> {
        let v = t.numbers(main, tag);
        let m = Mat3(v.try_into().ok()?);
        (m.is_finite() && m.det().abs() > 1e-9).then_some(m)
    };
    let three =
        |tag: u16| -> Option<[f64; 3]> { t.numbers(main, tag).try_into().ok().filter(|v: &[f64; 3]| v.iter().all(|c| *c > 1e-4 && *c < 100.0)) };
    let from_xyz = |white: Xy| rgb_to_xyz(REC2020_PRIMARIES, D65).inverse().unwrap_or(Mat3::IDENTITY).mul(&adapt(white, D65));
    let unit = |v: [f64; 3]| {
        let m = v[0].max(v[1]).max(v[2]);
        v.map(|c| c / m)
    };
    let Some(first) = matrix(50721).or(matrix(50722)) else {
        // A file without color data. The colors of the sensor are then the sRGB colors.
        let m = Mat3(SPACES.srgb_to_work.map(|v| v as f64));
        return (unit(three(50728).unwrap_or([1.0; 3])), m, 6504.0);
    };
    let second = matrix(50722).unwrap_or(first);
    let (t1, t2) = (t.one(main, 50778).map_or(5003.0, illuminant), t.one(main, 50779).map_or(6504.0, illuminant));
    let balance = three(50727).map_or(Mat3::IDENTITY, |b| Mat3::diag(b[0], b[1], b[2]));
    // The part of the first matrix for a temperature. The specification uses 1 / temperature.
    let part =
        |kelvin: f64| if (t1 - t2).abs() < 1.0 { 1.0 } else { ((1.0 / kelvin.max(1000.0) - 1.0 / t2) / (1.0 / t1 - 1.0 / t2)).clamp(0.0, 1.0) };
    let mix = |a: Mat3, b: Mat3, g: f64| Mat3(std::array::from_fn(|i| a.0[i] * g + b.0[i] * (1.0 - g)));
    let calibration = |g: f64| balance.mul(&mix(matrix(50723).unwrap_or(Mat3::IDENTITY), matrix(50724).unwrap_or(Mat3::IDENTITY), g));
    let to_camera = |g: f64| calibration(g).mul(&mix(first, second, g));
    // The white point and the matrix depend on each other.
    let shot_white = t.numbers(main, 50729);
    let mut white: Xy = match shot_white[..] {
        [x, y] if x > 0.1 && y > 0.1 && x + y < 1.0 => (x, y),
        _ => D50,
    };
    let shot = three(50728);
    if let Some(n) = shot {
        for _ in 0..30 {
            let Some(i) = to_camera(part(xy_to_temperature(white).0)).inverse() else { break };
            let next = xyz_to_xy(i.vec(n));
            if !(next.0 > 0.05 && next.1 > 0.05 && next.0 + next.1 < 1.0) {
                break;
            }
            let done = (next.0 - white.0).abs() + (next.1 - white.1).abs() < 1e-7;
            white = next;
            if done {
                break;
            }
        }
    }
    let kelvin = xy_to_temperature(white).0;
    let g = part(kelvin);
    let neutral = unit(shot.unwrap_or_else(|| to_camera(g).vec(xy_to_xyz(white)).map(|v| v.max(1e-3))));
    // The planes are already divided by the neutral color.
    let balanced = Mat3::diag(neutral[0], neutral[1], neutral[2]);
    let forward = matrix(50964).or(matrix(50965)).map(|f| mix(matrix(50964).unwrap_or(f), matrix(50965).unwrap_or(f), g));
    let to_work = match forward {
        Some(f) => {
            let c = calibration(g).inverse().unwrap_or(Mat3::IDENTITY);
            let r = c.vec(neutral).map(|v| 1.0 / v.max(1e-6));
            from_xyz(D50).mul(&f).mul(&Mat3::diag(r[0], r[1], r[2])).mul(&c).mul(&balanced)
        }
        None => from_xyz(white).mul(&to_camera(g).inverse().unwrap_or(Mat3::IDENTITY)).mul(&balanced),
    };
    // White stays at the value 1 of the green channel.
    let gray = to_work.vec([1.0; 3])[1];
    (neutral, if gray > 1e-6 { to_work.scale(1.0 / gray) } else { to_work }, kelvin)
}

/// Replaces single pixels that are much brighter than all neighbors of the same color.
pub fn remove_hot_pixels(p: &mut Plane, cfa: &Cfa) -> usize {
    let src = p.clone();
    let count = std::sync::atomic::AtomicUsize::new(0);
    p.rows_mut(|y, row| {
        for (x, v) in row.iter_mut().enumerate() {
            let color = cfa.at(x, y);
            let mut near = [0.0f32; 24];
            let mut n = 0;
            for v in y.saturating_sub(2)..(y + 3).min(src.h) {
                for u in x.saturating_sub(2)..(x + 3).min(src.w) {
                    if (u, v) != (x, y) && cfa.at(u, v) == color {
                        near[n] = src.at(u, v);
                        n += 1;
                    }
                }
            }
            let near = &mut near[..n];
            near.sort_unstable_by(f32::total_cmp);
            if n >= 3 && *v > near[n - 1] * 1.8 + 0.04 {
                *v = near[n / 2];
                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    });
    count.into_inner()
}

/// The weighted mean of the known pixels in a neighborhood.
fn fill_color(p: &Plane, r: usize, known: impl Fn(usize, usize) -> bool + Sync) -> Plane {
    Plane::from_fn(p.w, p.h, |x, y| {
        if known(x, y) {
            return p.at(x, y);
        }
        let (mut sum, mut total) = (0.0f32, 0.0f32);
        for v in y.saturating_sub(r)..(y + r + 1).min(p.h) {
            for u in x.saturating_sub(r)..(x + r + 1).min(p.w) {
                if known(u, v) {
                    let d = (u.abs_diff(x).pow(2) + v.abs_diff(y).pow(2)) as f32;
                    let k = 1.0 / (d * d);
                    sum += p.at(u, v) * k;
                    total += k;
                }
            }
        }
        if total > 0.0 { sum / total } else { 0.0 }
    })
}

/// Bilinear interpolation for each pattern, also X-Trans. With `guided`, red and blue follow the
/// green channel, which gives less color noise at edges.
pub fn demosaic_bilinear(p: &Plane, cfa: &Cfa, guided: bool) -> [Plane; 3] {
    let r = if cfa.w == 2 && cfa.h == 2 { 1 } else { 2 };
    let green = fill_color(p, r, |x, y| cfa.at(x, y) == 1);
    let other = |c: usize| {
        if guided {
            fill_color(&p.zip(&green, |a, g| a - g), r.max(2), |x, y| cfa.at(x, y) == c).zip(&green, |d, g| d + g)
        } else {
            fill_color(p, r, |x, y| cfa.at(x, y) == c)
        }
    };
    let (red, blue) = (other(0), other(2));
    [red, green, blue]
}

/// The mirror image of a position outside of the plane. It keeps the colors of a Bayer pattern.
fn mirror(i: isize, n: usize) -> usize {
    let n = n as isize;
    let i = if i < 0 { -i } else { i };
    (if i >= n { 2 * n - 2 - i } else { i }).clamp(0, n - 1) as usize
}

/// The best method for a Bayer pattern. Green takes the four directions with weights: a direction
/// with a small change has a large weight, so the interpolation goes along an edge and not across
/// it. The difference to green changes slowly, so red and blue interpolate this difference.
pub fn demosaic_directional(p: &Plane, cfa: &Cfa) -> [Plane; 3] {
    let green = Plane::from_fn(p.w, p.h, |x, y| {
        let v = p.at(x, y);
        if cfa.at(x, y) == 1 {
            return v;
        }
        let at = |dx: isize, dy: isize| p.at(mirror(x as isize + dx, p.w), mirror(y as isize + dy, p.h));
        let (mut sum, mut total) = (0.0f32, 0.0f32);
        for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            let (near, same) = (at(dx, dy), at(2 * dx, 2 * dy));
            let change = (at(-dx, -dy) - near).abs() + (v - same).abs() + 0.5 * (at(3 * dx, 3 * dy) - near).abs();
            let k = 1.0 / (1e-3 + change);
            sum += k * (near + 0.5 * (v - same));
            total += k;
        }
        sum / total
    });
    let difference = p.zip(&green, |v, g| v - g);
    let other = |c: usize| {
        Plane::from_fn(p.w, p.h, |x, y| {
            let own = cfa.at(x, y);
            if own == c {
                return p.at(x, y);
            }
            let at = |dx: isize, dy: isize| difference.at(mirror(x as isize + dx, p.w), mirror(y as isize + dy, p.h));
            let mean = if own != 1 {
                (at(-1, -1) + at(1, -1) + at(-1, 1) + at(1, 1)) / 4.0
            } else if cfa.at(x + 1, y) == c {
                (at(-1, 0) + at(1, 0)) / 2.0
            } else {
                (at(0, -1) + at(0, 1)) / 2.0
            };
            green.at(x, y) + mean
        })
    };
    let (red, blue) = (other(0), other(2));
    [red, green, blue]
}

/// The linear filters of Malvar, He and Cutler for a Bayer pattern.
pub fn demosaic_malvar(p: &Plane, cfa: &Cfa) -> [Plane; 3] {
    let channel = |c: usize| {
        Plane::from_fn(p.w, p.h, |x, y| {
            let own = cfa.at(x, y);
            let v = p.at(x, y);
            if own == c {
                return v;
            }
            let at = |dx: isize, dy: isize| p.at(mirror(x as isize + dx, p.w), mirror(y as isize + dy, p.h));
            let (h1, v1) = (at(-1, 0) + at(1, 0), at(0, -1) + at(0, 1));
            let (h2, v2) = (at(-2, 0) + at(2, 0), at(0, -2) + at(0, 2));
            if c == 1 {
                return (4.0 * v + 2.0 * (h1 + v1) - h2 - v2) / 8.0;
            }
            let diagonal = at(-1, -1) + at(1, -1) + at(-1, 1) + at(1, 1);
            if own != 1 {
                return (6.0 * v + 2.0 * diagonal - 1.5 * (h2 + v2)) / 8.0;
            }
            // A green pixel has the color in its row or in its column.
            if cfa.at(x + 1, y) == c {
                (5.0 * v + 4.0 * h1 - diagonal - h2 + 0.5 * v2) / 8.0
            } else {
                (5.0 * v + 4.0 * v1 - diagonal - v2 + 0.5 * h2) / 8.0
            }
        })
    };
    [channel(0), channel(1), channel(2)]
}

/// Options of the raw converter.
pub struct RawOptions {
    pub demosaic: String,
    pub hot_pixels: bool,
    pub recover: bool,
}

/// Converts raw data to linear working light with the orientation of the camera. The second value
/// is the number of repaired pixels.
pub fn convert(mut raw: RawImage, o: &RawOptions) -> (Frame, usize) {
    let balance: [f32; 3] = raw.neutral.map(|n| (1.0 / n.max(1e-4)) as f32);
    let mut repaired = 0;
    let mut rgb: [Plane; 3] = match raw.cfa.take() {
        Some(cfa) => {
            let mut p = std::mem::take(&mut raw.planes[0]);
            if o.hot_pixels {
                repaired = remove_hot_pixels(&mut p, &cfa);
            }
            // The interpolation has fewer errors when a gray object has equal values.
            p.rows_mut(|y, row| row.iter_mut().enumerate().for_each(|(x, v)| *v *= balance[cfa.at(x, y)]));
            let bayer = cfa.w == 2
                && cfa.h == 2
                && cfa.colors.iter().filter(|c| **c == 1).count() == 2
                && cfa.colors[0] != cfa.colors[1]
                && cfa.colors[0] != cfa.colors[2];
            match o.demosaic.as_str() {
                "bilinear" => demosaic_bilinear(&p, &cfa, false),
                "malvar" if bayer && p.w > 4 && p.h > 4 => demosaic_malvar(&p, &cfa),
                _ if bayer && p.w > 4 && p.h > 4 => demosaic_directional(&p, &cfa),
                _ => demosaic_bilinear(&p, &cfa, true),
            }
        }
        None => {
            let mut it = std::mem::take(&mut raw.planes).into_iter();
            std::array::from_fn(|k| it.next().unwrap_or_default().map(|v| v * balance[k]))
        }
    };
    let m = raw.to_work.as_f32();
    let top = balance[0].max(balance[1]).max(balance[2]);
    let low = balance[0].min(balance[1]).min(balance[2]);
    let [r, g, b] = &mut rgb;
    r.data.par_iter_mut().zip(g.data.par_iter_mut()).zip(b.data.par_iter_mut()).with_min_len(4096).for_each(|((r, g), b)| {
        let mut v = [*r, *g, *b];
        if o.recover {
            // A clipped channel takes the mean of the channels that still have information.
            let clip: [f32; 3] = std::array::from_fn(|k| smoothstep(0.94, 0.995, v[k] / balance[k]));
            let open: f32 = clip.iter().map(|c| 1.0 - c).sum();
            if open < 3.0 {
                let mean = if open > 1e-3 { v.iter().zip(&clip).map(|(v, c)| v * (1.0 - c)).sum::<f32>() / open } else { top };
                let all = clip[0].min(clip[1]).min(clip[2]);
                let target = mean + (top - mean) * all;
                for (v, c) in v.iter_mut().zip(&clip) {
                    *v += (v.max(target) - *v) * c;
                }
            }
        } else {
            v = v.map(|c| c.min(low));
        }
        let v = super::color::mul3(&m, v);
        (*r, *g, *b) = (v[0].max(0.0), v[1].max(0.0), v[2].max(0.0));
    });
    let [x, y, w, h] = raw.crop;
    let f = super::merge::crop_frame(&Frame { rgb, alpha: None }, (x, y, w, h));
    (oriented(f, raw.orientation), repaired)
}

/// Turns an image as the Exif orientation says.
fn oriented(f: Frame, orientation: u16) -> Frame {
    if !(2..=8).contains(&orientation) {
        return f;
    }
    let (w, h) = (f.w(), f.h());
    let (ow, oh) = if orientation >= 5 { (h, w) } else { (w, h) };
    let turn = |p: &Plane| {
        Plane::from_fn(ow, oh, |x, y| {
            let (u, v) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            p.at(u, v)
        })
    };
    Frame { rgb: [turn(&f.rgb[0]), turn(&f.rgb[1]), turn(&f.rgb[2])], alpha: None }
}

/// `file.openRaw`: opens a raw file as a document with 16 bits.
pub fn open(session: &mut StudioSession, params: &Value) -> Result<Value, String> {
    let q = Params(params);
    let path = q.str("path")?.ok_or("missing path")?;
    let ev = q.f32("ev", 0.0, -10.0..=10.0)?;
    let warmth = q.f32("warmth", 0.0, -100.0..=100.0)?;
    let demosaic = q.str_or("demosaic", "auto")?;
    if !matches!(demosaic, "auto" | "bilinear" | "malvar") {
        return Err(format!("Unknown value `{demosaic}` for `demosaic`. Use `auto`, `bilinear` or `malvar`"));
    }
    let o = RawOptions { demosaic: demosaic.into(), hot_pixels: q.bool("hotPixels", true)?, recover: q.bool("recoverHighlights", true)? };
    let settings = q.get("settings").cloned().unwrap_or_else(|| json!({}));
    let (mut p, unknown) = DevelopParams::from_json(&settings)?;
    let bytes = session.io.read(path)?;
    let title = std::path::Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
    let Some(raw) = read_raw(&bytes)? else {
        // The first version of the command also opened its own test format and normal TIFF files.
        let s = crate::formats_pro::decode_raw_bytes(&bytes, ev, warmth)?;
        let (w, h) = (s.w, s.h);
        new_document(
            session,
            &title,
            true,
            w,
            h,
            BitDepth::U8,
            vec![NewLayer { name: "Background".into(), pixels: s, deep: None, mask: None, offset: (0, 0) }],
        );
        return Ok(json!({"ok": true, "w": w, "h": h, "bitDepth": 8, "raw": false}));
    };
    p.exposure = (p.exposure + ev).clamp(-5.0, 5.0);
    // The old parameter has the range -1 to 1.
    let warm = if warmth.abs() <= 1.0 { warmth * 100.0 } else { warmth };
    p.temperature = (p.temperature + warm).clamp(-100.0, 100.0);
    let (camera, bits, compression, kelvin, baseline) = (raw.camera.clone(), raw.bits, raw.compression, raw.temperature, raw.baseline_exposure);
    let pattern = raw.cfa.as_ref().map_or("linear", |c| {
        if (c.w, c.h) == (2, 2) {
            "bayer"
        } else if (c.w, c.h) == (6, 6) {
            "xtrans"
        } else {
            "other"
        }
    });
    let (mut f, repaired) = convert(raw, &o);
    let gain = baseline.exp2() as f32;
    if gain != 1.0 {
        f.rgb.iter_mut().for_each(|c| *c = c.map(|v| v * gain));
    }
    let (out, _) = develop_frame(f, &p, &RenderOptions { raw: true, ..Default::default() });
    let (w, h) = (out.w() as u32, out.h() as u32);
    let layer = NewLayer { name: "Background".into(), pixels: out.to_surface(), deep: Some(out.to_deep()), mask: None, offset: (0, 0) };
    new_document(session, &title, true, w, h, BitDepth::U16, vec![layer]);
    session.v5.photo.last_develop = p;
    Ok(json!({
        "ok": true,
        "w": w,
        "h": h,
        "bitDepth": 16,
        "raw": true,
        "camera": camera,
        "sensor": pattern,
        "sampleBits": bits,
        "compression": if compression == 7 { "lossless JPEG" } else { "none" },
        "temperature": round(kelvin),
        "baselineExposure": round(baseline),
        "repairedPixels": repaired,
        "unknownParameters": unknown,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::photo::testkit::{Scene, psnr_planes};

    /// Writes bits from the highest to the lowest.
    #[derive(Default)]
    struct Writer {
        out: Vec<u8>,
        acc: u64,
        have: u32,
        stuff: bool,
    }

    impl Writer {
        fn put(&mut self, v: u32, n: u32) {
            self.acc = self.acc << n | v as u64;
            self.have += n;
            while self.have >= 8 {
                self.have -= 8;
                let b = (self.acc >> self.have) as u8;
                self.out.push(b);
                if b == 0xFF && self.stuff {
                    self.out.push(0);
                }
            }
        }

        fn end(&mut self) {
            if self.have > 0 {
                self.put(if self.stuff { (1 << (8 - self.have)) - 1 } else { 0 }, 8 - self.have);
            }
        }
    }

    /// A lossless JPEG image with predictor 1 and codes of 5 bits.
    fn ljpeg(v: &[u16], w: usize, c: usize, precision: u8) -> Vec<u8> {
        let h = v.len() / w / c;
        let mut o = vec![0xFF, 0xD8, 0xFF, 0xC4, 0, 2 + 17 + 17, 0, 0, 0, 0, 0, 17];
        o.extend([0u8; 11]);
        o.extend(0..17u8);
        o.extend([0xFF, 0xC3, 0, (8 + 3 * c) as u8, precision, (h >> 8) as u8, h as u8, (w >> 8) as u8, w as u8, c as u8]);
        (0..c).for_each(|k| o.extend([k as u8, 0x11, 0]));
        o.extend([0xFF, 0xDA, 0, (6 + 2 * c) as u8, c as u8]);
        (0..c).for_each(|k| o.extend([k as u8, 0]));
        o.extend([1, 0, 0]);
        let mut b = Writer { stuff: true, ..Default::default() };
        for y in 0..h {
            for i in 0..w * c {
                let at = y * w * c + i;
                let p = if i >= c {
                    v[at - c] as i32
                } else if y > 0 {
                    v[at - w * c] as i32
                } else {
                    1 << (precision - 1)
                };
                let d = (v[at] as i32 - p) as i16 as i32;
                let e = 32 - d.unsigned_abs().leading_zeros();
                b.put(e, 5);
                if e > 0 && e < 16 {
                    b.put((if d < 0 { d + (1 << e) - 1 } else { d }) as u32, e);
                }
            }
        }
        b.end();
        o.extend(b.out);
        o.extend([0xFF, 0xD9]);
        o
    }

    struct Dng {
        little: bool,
        bits: u32,
        packed: bool,
        tile: Option<(usize, usize)>,
        pattern: Vec<u8>,
        linear: bool,
        orientation: u16,
    }

    const NEUTRAL: [f64; 3] = [0.5, 1.0, 0.7];
    const BLACK: f64 = 64.0;

    /// Writes a DNG file. A simulated sensor sees the colors of linear sRGB light.
    fn dng(rgb: &[Plane; 3], o: &Dng) -> Vec<u8> {
        let (w, h) = (rgb[0].w, rgb[0].h);
        let n = (o.pattern.len() as f64).sqrt() as usize;
        let white = ((1u32 << o.bits) - 1) as f64;
        let black = BLACK.min(white / 16.0).floor();
        let value = |k: usize, x: usize, y: usize| (rgb[k].at(x, y) as f64 * NEUTRAL[k] * (white - black) + black).round().clamp(0.0, white) as u16;
        let spp = if o.linear { 3 } else { 1 };
        let at = |x: usize, y: usize, s: usize| {
            if x < w && y < h { value(if o.linear { s } else { o.pattern[y % n * n + x % n] as usize }, x, y) } else { 0 }
        };
        let (tw, th) = o.tile.unwrap_or((w, h));
        let mut blocks = Vec::new();
        for ty in 0..h.div_ceil(th) {
            for tx in 0..w.div_ceil(tw) {
                let v: Vec<u16> =
                    (0..th).flat_map(|y| (0..tw * spp).map(move |i| (y, i))).map(|(y, i)| at(tx * tw + i / spp, ty * th + y, i % spp)).collect();
                blocks.push(if o.packed {
                    if spp == 1 { ljpeg(&v, tw / 2, 2, o.bits as u8) } else { ljpeg(&v, tw, 3, o.bits as u8) }
                } else if o.bits == 16 {
                    v.iter().flat_map(|v| if o.little { v.to_le_bytes() } else { v.to_be_bytes() }).collect()
                } else {
                    let mut b = Writer::default();
                    for row in v.chunks(tw * spp) {
                        row.iter().for_each(|v| b.put(*v as u32, o.bits));
                        b.end();
                    }
                    b.out
                });
            }
        }
        let u16b = |v: u16| if o.little { v.to_le_bytes() } else { v.to_be_bytes() };
        let u32b = |v: u32| if o.little { v.to_le_bytes() } else { v.to_be_bytes() };
        let short = |v: &[u16]| (3u16, v.len(), v.iter().flat_map(|v| u16b(*v)).collect::<Vec<u8>>());
        let long = |v: &[u32]| (4u16, v.len(), v.iter().flat_map(|v| u32b(*v)).collect::<Vec<u8>>());
        let ratio = |v: &[f64]| {
            (10u16, v.len(), v.iter().flat_map(|v| [u32b((v * 100_000.0).round() as i32 as u32), u32b(100_000)].concat()).collect::<Vec<u8>>())
        };
        // The camera colors are linear sRGB colors, so the matrix goes from XYZ to sRGB.
        let to_camera = rgb_to_xyz(super::super::color::SRGB_PRIMARIES, D65).inverse().unwrap();
        let balance = Mat3::diag(NEUTRAL[0], NEUTRAL[1], NEUTRAL[2]).mul(&to_camera);
        let sizes: Vec<u32> = blocks.iter().map(|b| b.len() as u32).collect();
        let build = |offsets: &[u32]| {
            let mut tags = vec![
                (254u16, long(&[0])),
                (256, long(&[w as u32])),
                (257, long(&[h as u32])),
                (258, short(&vec![o.bits as u16; spp])),
                (259, short(&[if o.packed { 7 } else { 1 }])),
                (262, short(&[if o.linear { 34892 } else { 32803 }])),
                (274, short(&[o.orientation])),
                (277, short(&[spp as u16])),
                (50706, (1, 4, vec![1, 4, 0, 0])),
                (50708, (2, 9, b"Test Cam\0".to_vec())),
                (50714, short(&vec![black as u16; spp])),
                (50717, long(&vec![white as u32; spp])),
                (50721, ratio(&balance.0)),
                (50728, ratio(&NEUTRAL)),
                (50730, ratio(&[0.0])),
                (50778, short(&[21])),
            ];
            if o.tile.is_some() {
                tags.extend([(322, long(&[tw as u32])), (323, long(&[th as u32])), (324, long(offsets)), (325, long(&sizes))]);
            } else {
                tags.extend([(273, long(offsets)), (278, long(&[h as u32])), (279, long(&sizes))]);
            }
            if !o.linear {
                tags.extend([(33421, short(&[n as u16, n as u16])), (33422, (1, n * n, o.pattern.clone()))]);
            }
            tags.sort_by_key(|t| t.0);
            let mut out: Vec<u8> = if o.little { b"II*\0".to_vec() } else { b"MM\0*".to_vec() };
            out.extend(u32b(8));
            out.extend(u16b(tags.len() as u16));
            let mut extra = Vec::new();
            let base = 8 + 2 + tags.len() * 12 + 4;
            for (tag, (kind, count, data)) in &tags {
                out.extend(u16b(*tag));
                out.extend(u16b(*kind));
                out.extend(u32b(*count as u32));
                if data.len() <= 4 {
                    let mut d = data.clone();
                    d.resize(4, 0);
                    out.extend(d);
                } else {
                    out.extend(u32b((base + extra.len()) as u32));
                    extra.extend(data);
                    extra.resize(extra.len().next_multiple_of(2), 0);
                }
            }
            out.extend(u32b(0));
            out.extend(extra);
            out
        };
        let mut at = build(&vec![0; blocks.len()]).len() as u32;
        let offsets: Vec<u32> = sizes.iter().map(|s| (at, at += s).0).collect();
        let mut out = build(&offsets);
        blocks.iter().for_each(|b| out.extend(b));
        out
    }

    fn bayer() -> Dng {
        Dng { little: true, bits: 14, packed: false, tile: None, pattern: vec![0, 1, 1, 2], linear: false, orientation: 1 }
    }

    fn scene(w: usize, h: usize) -> [Plane; 3] {
        Scene(6).planes(w, h, |x, y| (x * 0.5, y * 0.5)).map(|p| p.map(|v| v.clamp(0.0, 0.9)))
    }

    fn options(demosaic: &str) -> RawOptions {
        RawOptions { demosaic: demosaic.into(), hot_pixels: true, recover: true }
    }

    /// The truth in linear working light.
    fn work(rgb: &[Plane; 3]) -> [Plane; 3] {
        let m = SPACES.srgb_to_work;
        std::array::from_fn(|k| {
            Plane::from_fn(rgb[0].w, rgb[0].h, |x, y| super::super::color::mul3(&m, [rgb[0].at(x, y), rgb[1].at(x, y), rgb[2].at(x, y)])[k])
        })
    }

    #[test]
    fn all_encodings_give_the_same_picture() {
        let s = scene(96, 64);
        let truth = work(&s);
        for little in [true, false] {
            for (bits, packed, tile) in [
                (16, false, None),
                (14, false, None),
                (12, false, Some((32, 32))),
                (10, false, None),
                (14, true, Some((48, 32))),
                (16, true, None),
                (12, true, None),
            ] {
                let d = dng(&s, &Dng { little, bits, packed, tile, linear: true, ..bayer() });
                let r = read_raw(&d).unwrap().unwrap();
                assert_eq!((r.bits, r.camera.as_str(), r.cfa.is_none()), (bits, "Test Cam", true));
                let (f, _) = convert(r, &options("auto"));
                let q = psnr_planes(&f.rgb, &truth, 0);
                assert!(q > if bits == 10 { 48.0 } else { 55.0 }, "{little} {bits} {packed} {tile:?}: {q}");
            }
        }
    }

    #[test]
    fn the_demosaicing_restores_the_colors() {
        let s = scene(120, 90);
        let truth = work(&s);
        let quality = |pattern: Vec<u8>, method: &str| {
            let r = read_raw(&dng(&s, &Dng { pattern, ..bayer() })).unwrap().unwrap();
            psnr_planes(&convert(r, &options(method)).0.rgb, &truth, 4)
        };
        for pattern in [vec![0, 1, 1, 2], vec![2, 1, 1, 0], vec![1, 0, 2, 1], vec![1, 2, 0, 1]] {
            let (fast, linear, best) = (quality(pattern.clone(), "bilinear"), quality(pattern.clone(), "malvar"), quality(pattern.clone(), "auto"));
            // The smallest details of this scene have a size of 6 pixels. There, bilinear
            // interpolation has small errors, and a linear filter gains only 0.8 to 1.7 dB.
            assert!(fast > 28.0 && linear > fast + 0.5 && best > fast + 3.5, "{pattern:?}: {fast} {linear} {best}");
        }
        #[rustfmt::skip]
        let xtrans = vec![
            1, 2, 1, 1, 0, 1,
            0, 1, 0, 2, 1, 2,
            1, 2, 1, 1, 0, 1,
            1, 0, 1, 1, 2, 1,
            2, 1, 2, 0, 1, 0,
            1, 0, 1, 1, 2, 1,
        ];
        let q = quality(xtrans, "auto");
        assert!(q > 27.0, "{q}");
    }

    #[test]
    fn a_gray_object_is_gray_and_hot_pixels_go_away() {
        let mut s: [Plane; 3] = std::array::from_fn(|_| Plane::new(40, 30, 0.25));
        s[1].data[15 * 40 + 20] = 0.95;
        let hot = Dng { pattern: vec![0, 1, 1, 2], ..bayer() };
        let r = read_raw(&dng(&s, &hot)).unwrap().unwrap();
        assert!((r.temperature - 6504.0).abs() < 150.0, "{}", r.temperature);
        let (f, n) = convert(r, &options("auto"));
        // The pixel (20, 15) is green in this pattern.
        assert_eq!(n, 1);
        for p in &f.rgb {
            assert!(p.data.iter().all(|v| (v - 0.25).abs() < 0.002), "{:?}", p.percentiles(&[0.0, 1.0]));
        }
    }

    #[test]
    fn the_orientation_turns_the_picture() {
        let s: [Plane; 3] = std::array::from_fn(|_| Plane::from_fn(40, 20, |x, y| if x < 20 && y < 10 { 0.8 } else { 0.1 }));
        // The bright corner is at the top left of the sensor.
        for (o, size, corner) in [(1, (40, 20), (2, 2)), (3, (40, 20), (37, 17)), (6, (20, 40), (17, 2)), (8, (20, 40), (2, 37))] {
            let r = read_raw(&dng(&s, &Dng { orientation: o, linear: true, ..bayer() })).unwrap().unwrap();
            let f = convert(r, &options("auto")).0;
            assert_eq!((f.w(), f.h()), size);
            assert!(f.rgb[1].at(corner.0, corner.1) > 0.7, "{o}");
        }
    }

    #[test]
    fn damaged_files_give_errors_and_no_panic() {
        let s = scene(32, 24);
        for o in [bayer(), Dng { packed: true, tile: Some((16, 16)), ..bayer() }] {
            let d = dng(&s, &o);
            assert!(read_raw(&d).unwrap().is_some());
            for n in (0..d.len()).step_by(7) {
                let _ = read_raw(&d[..n]);
            }
            for i in 0..d.len().min(600) {
                for bit in [1, 0x80] {
                    let mut x = d.clone();
                    x[i] ^= bit;
                    if let Ok(Some(r)) = read_raw(&x)
                        && r.planes[0].data.len() < 1 << 16
                    {
                        convert(r, &options("auto"));
                    }
                }
            }
        }
        assert!(read_raw(b"").unwrap().is_none() && read_raw(b"II*\0\x08\0\0\0").is_err());
        assert!(read_raw(b"II*\0\x10\0\0\0CR\x02\0").err().unwrap().contains("CR2"));
        assert!(read_raw(b"FUJIFILMCCD-RAW 0201").err().unwrap().contains("RAF"));
    }

    #[test]
    fn the_command_opens_a_deep_document() {
        let dir = std::env::temp_dir().join(format!("photo-raw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("photo ü.dng");
        std::fs::write(&path, dng(&scene(64, 48), &bayer())).unwrap();
        let mut session = StudioSession::new_blank("t", 8, 8, crate::rt_core::color::Rgba8::black());
        let r = session.dispatch("file.openRaw", &json!({"path": path.display().to_string()})).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!((r["w"].as_u64(), r["h"].as_u64(), r["bitDepth"].as_u64(), r["sensor"].as_str()), (Some(64), Some(48), Some(16), Some("bayer")));
        assert_eq!(session.bit_depth, BitDepth::U16);
        let id = session.doc.layers[0].id;
        let d = &session.v5.deep.layers[&id];
        assert_eq!((d.w, d.h, d.rgba.len()), (64, 48, 64 * 48 * 4));
        assert_eq!(session.dispatch("file.openRaw", &json!({})).unwrap_err(), "missing path");
    }
}
