//! OpenEXR files: half, float and integer channels in scan lines or tiles.

use std::io::Read;
use std::sync::Arc;

use rayon::prelude::*;
use serde_json::Value;

use super::super::native::{D65, NativeBuffer, SRGB_PRIMARIES, Samples, Space, adapt, invert, rgb_to_xyz};
use super::super::pixels::finite;
use super::png::zlib;
use super::{Image, check_size, piz};
use crate::studio5::params::Params;

/// Converts a 16-bit floating point number. The result is exact.
pub fn half_to_f32(v: u16) -> f32 {
    let (sign, e, m) = ((v as u32 & 0x8000) << 16, v as u32 >> 10 & 31, v as u32 & 0x3ff);
    f32::from_bits(match (e, m) {
        (0, 0) => sign,
        // Numbers without the hidden bit: the value is m * 2^-24.
        (0, _) => sign | (m as f32 * f32::from_bits(0x3380_0000)).to_bits(),
        (31, _) => sign | 0x7f80_0000 | m << 13,
        _ => sign | (e + 112) << 23 | m << 13,
    })
}

/// Rounds to the nearest 16-bit floating point number, and to the even number in the middle.
/// Values above the range become the largest finite number.
pub fn half_from_f32(v: f32) -> u16 {
    let bits = v.to_bits();
    let (sign, abs) = ((bits >> 16 & 0x8000) as u16, bits & 0x7fff_ffff);
    if abs > 0x7f80_0000 {
        return sign | 0x7e00;
    }
    // 65504 is the largest finite number.
    if abs >= 0x477f_e000 {
        return sign | 0x7bff;
    }
    if abs < 0x3880_0000 {
        // The step of small numbers is 2^-24. The sum of two numbers rounds to even.
        let sum = f32::from_bits(abs) + 0.5;
        return sign | (sum.to_bits() - 0.5f32.to_bits()) as u16;
    }
    let m = abs - 0x3800_0000;
    let half = m >> 13;
    let rest = m & 0x1fff;
    let up = rest > 0x1000 || rest == 0x1000 && half & 1 == 1;
    sign | (half + u32::from(up)) as u16
}

/// A position in the file.
struct Cursor<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let v = self.at.checked_add(n).and_then(|end| self.b.get(self.at..end)).ok_or("The EXR file is too short")?;
        self.at += n;
        Ok(v)
    }

    fn u32(&mut self) -> Result<u32, String> {
        let v = self.take(4)?;
        Ok(u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
    }

    fn i32(&mut self) -> Result<i32, String> {
        Ok(self.u32()? as i32)
    }

    fn text(&mut self) -> Result<&'a str, String> {
        let rest = self.b.get(self.at..).unwrap_or(&[]);
        let n = rest.iter().take(256).position(|c| *c == 0).ok_or("The EXR file has a damaged name")?;
        self.at += n + 1;
        std::str::from_utf8(&rest[..n]).map_err(|_| "The EXR file has a damaged name".into())
    }
}

#[derive(Clone, Debug)]
struct Channel {
    name: String,
    /// 0 is a 32-bit integer, 1 a half and 2 a float.
    kind: u32,
    step: (usize, usize),
}

impl Channel {
    fn bytes(&self) -> usize {
        if self.kind == 1 { 2 } else { 4 }
    }
}

#[derive(Clone, Debug, Default)]
struct Header {
    channels: Vec<Channel>,
    compression: u8,
    /// x and y of the first and of the last pixel.
    data: [i32; 4],
    display: Option<[i32; 4]>,
    tile: Option<(usize, usize)>,
    /// Pixels per inch.
    density: Option<f32>,
    chromaticities: Option<[f32; 8]>,
    chunks: Option<usize>,
    kind: String,
}

fn header(c: &mut Cursor) -> Result<Option<Header>, String> {
    let mut h = Header { compression: 255, ..Header::default() };
    let mut any = false;
    loop {
        let name = c.text()?;
        if name.is_empty() {
            break;
        }
        any = true;
        c.text()?;
        let size = c.u32()? as usize;
        let mut v = Cursor { b: c.take(size)?, at: 0 };
        let mut rect = || -> Result<[i32; 4], String> { Ok([v.i32()?, v.i32()?, v.i32()?, v.i32()?]) };
        match name {
            "channels" => loop {
                let name = v.text()?;
                if name.is_empty() {
                    break;
                }
                let kind = v.u32()?;
                v.take(4)?;
                let step = (v.u32()? as usize, v.u32()? as usize);
                if kind > 2 || step.0 == 0 || step.1 == 0 || step.0 > 16 || step.1 > 16 || h.channels.len() >= 1024 {
                    return Err("The EXR file has an invalid channel list".into());
                }
                h.channels.push(Channel { name: name.into(), kind, step });
            },
            "compression" => h.compression = v.take(1)?[0],
            "dataWindow" => h.data = rect()?,
            "displayWindow" => h.display = Some(rect()?),
            "tiles" => h.tile = Some((v.u32()? as usize, v.u32()? as usize)),
            "xDensity" => h.density = Some(f32::from_bits(v.u32()?)),
            "chunkCount" => h.chunks = Some(v.u32()? as usize),
            "chromaticities" => {
                let mut p = [0.0f32; 8];
                for p in &mut p {
                    *p = f32::from_bits(v.u32()?);
                }
                h.chromaticities = Some(p);
            }
            "type" => h.kind = String::from_utf8_lossy(v.b).into_owned(),
            _ => {}
        }
    }
    Ok(any.then_some(h))
}

/// The scan lines in one chunk for each compression method.
fn chunk_lines(compression: u8) -> Option<usize> {
    match compression {
        0..=2 => Some(1),
        3 => Some(16),
        4 => Some(32),
        _ => None,
    }
}

fn run_lengths(data: &[u8], need: usize) -> Result<Vec<u8>, String> {
    let bad = || "The RLE data of the EXR file is damaged".to_string();
    let mut out = Vec::with_capacity(need);
    let mut at = 0;
    while at < data.len() {
        let n = data[at] as i8 as i32;
        at += 1;
        if n < 0 {
            out.extend(data.get(at..at + (-n) as usize).ok_or_else(bad)?);
            at += (-n) as usize;
        } else {
            let v = *data.get(at).ok_or_else(bad)?;
            out.resize(out.len() + n as usize + 1, v);
            at += 1;
        }
        if out.len() > need {
            return Err(bad());
        }
    }
    Ok(out)
}

/// Undoes the byte differences, and puts the two halves of the data together.
fn join_halves(mut v: Vec<u8>) -> Vec<u8> {
    for i in 1..v.len() {
        v[i] = v[i].wrapping_add(v[i - 1]).wrapping_sub(128);
    }
    let half = v.len().div_ceil(2);
    (0..v.len()).map(|i| if i % 2 == 0 { v[i / 2] } else { v[half + i / 2] }).collect()
}

fn split_halves(v: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = v.iter().step_by(2).chain(v.iter().skip(1).step_by(2)).copied().collect();
    for i in (1..out.len()).rev() {
        out[i] = out[i].wrapping_sub(out[i - 1]).wrapping_add(128);
    }
    out
}

/// The number of samples from `from` for `n` positions with a step.
fn sampled(from: i64, n: usize, step: usize) -> usize {
    let step = step as i64;
    ((from + n as i64 - 1).div_euclid(step) - (from - 1).div_euclid(step)).max(0) as usize
}

/// One block of pixels: the position, the size, and the values of the selected channels.
struct Block<'a> {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    data: &'a [u8],
}

/// Decodes the image. In a file with several parts, the function takes the first part with
/// colors.
pub fn decode(b: &[u8]) -> Result<Image, String> {
    let mut c = Cursor { b, at: 4 };
    let version = c.u32()?;
    if version & 0xff != 2 {
        return Err(format!("The EXR version {} is not supported", version & 0xff));
    }
    if version & 0x800 != 0 {
        return Err("EXR files with deep data are not supported".into());
    }
    let several = version & 0x1000 != 0;
    let mut parts = Vec::new();
    loop {
        match header(&mut c)? {
            Some(h) => parts.push(h),
            None if several => break,
            None => return Err("The EXR file has no header".into()),
        }
        if !several {
            break;
        }
        if parts.len() > 4096 {
            return Err("The EXR file has too many parts".into());
        }
    }
    let used = parts.iter().position(|p| !p.kind.starts_with("deep") && pick(&p.channels).is_some()).ok_or("The EXR file has no color channels")?;
    let h = &parts[used];
    let tiled = h.tile.filter(|_| if several { h.kind.starts_with("tiledimage") } else { version & 0x200 != 0 });
    let [x0, y0, x1, y1] = h.data.map(|v| v as i64);
    let raw = h.channels.iter().map(|c| c.bytes() as u64).sum::<u64>() * (x1 - x0 + 1).max(0) as u64;
    let (w, ht) = check_size((x1 - x0 + 1).max(0) as u64, (y1 - y0 + 1).max(0) as u64, raw, b.len())?;
    let lines = chunk_lines(h.compression).ok_or_else(|| {
        let name = ["PXR24", "B44", "B44A", "DWAA", "DWAB"].get((h.compression as usize).wrapping_sub(5)).unwrap_or(&"unknown");
        format!("The EXR compression {name} is not supported")
    })?;
    let (tw, th) = tiled.unwrap_or((w, lines));
    if tw == 0 || th == 0 || tw > 1 << 16 || th > 1 << 16 {
        return Err("The EXR file has invalid tiles".into());
    }
    let count = w.div_ceil(tw) * ht.div_ceil(th);
    // The tables of the parts before this part.
    let mut skip = 0usize;
    for p in &parts[..used] {
        skip = skip.saturating_add(p.chunks.ok_or("A part of the EXR file has no chunk count")?);
    }
    c.take(skip.checked_mul(8).ok_or("The EXR file is damaged")?)?;
    let table = c.take(count * 8)?;
    let blocks: Vec<Block> = table
        .chunks_exact(8)
        .map(|o| -> Result<Block, String> {
            let at = u64::from_le_bytes([o[0], o[1], o[2], o[3], o[4], o[5], o[6], o[7]]);
            let mut c = Cursor { b, at: usize::try_from(at).unwrap_or(usize::MAX) };
            if several && c.u32()? as usize != used {
                return Err("The EXR file has a damaged offset table".into());
            }
            let (x, y) = if tiled.is_some() {
                let v = [c.u32()?, c.u32()?, c.u32()?, c.u32()?].map(|v| v as usize);
                if v[2] != 0 || v[3] != 0 {
                    return Err("The EXR file has a damaged tile".into());
                }
                (v[0].saturating_mul(tw), v[1].saturating_mul(th))
            } else {
                (0, usize::try_from(c.i32()? as i64 - y0).unwrap_or(usize::MAX))
            };
            if x >= w || y >= ht || y % th != 0 {
                return Err("The EXR file has a block outside of the image".into());
            }
            let size = c.u32()? as usize;
            Ok(Block { x, y, w: tw.min(w - x), h: th.min(ht - y), data: c.take(size)? })
        })
        .collect::<Result<_, _>>()?;
    let wanted = pick(&h.channels).ok_or("The EXR file has no color channels")?;
    let n = wanted.len();

    // Each block gives its pixels, and one task writes them into the image.
    let mut out = vec![0.0f32; w * ht * n];
    for group in blocks.chunks(64) {
        let done: Vec<Vec<f32>> = group.par_iter().map(|b| block_pixels(h, b, (x0, y0), &wanted)).collect::<Result<_, _>>()?;
        for (b, v) in group.iter().zip(done) {
            for y in 0..b.h {
                out[((b.y + y) * w + b.x) * n..][..b.w * n].copy_from_slice(&v[y * b.w * n..][..b.w * n]);
            }
        }
    }
    finish(h, out, w, ht, &wanted)
}

/// The positions of R, G, B, A or Y, A in the channel list. A layer name can come before the
/// name of the channel. Channels without a layer come first.
fn pick(channels: &[Channel]) -> Option<Vec<Option<usize>>> {
    let mut layers = vec![""];
    layers.extend(channels.iter().filter_map(|c| c.name.rsplit_once('.').map(|p| p.0)));
    for layer in layers {
        let find = |name: &str| channels.iter().position(|c| c.name.rsplit_once('.').unwrap_or(("", c.name.as_str())) == (layer, name));
        let alpha = find("A");
        let rgb = [find("R"), find("G"), find("B")];
        if rgb.iter().any(Option::is_some) {
            return Some(vec![rgb[0], rgb[1], rgb[2], alpha]);
        }
        if let (Some(y), Some(a), Some(b)) = (find("Y"), find("RY"), find("BY")) {
            return Some(vec![Some(a), Some(y), Some(b), alpha]);
        }
        if let Some(y) = find("Y").or_else(|| find("Z")) {
            return Some(vec![Some(y), alpha]);
        }
    }
    // A file with one unknown channel is a gray image.
    (channels.len() == 1).then(|| vec![Some(0), None])
}

fn block_pixels(h: &Header, b: &Block, origin: (i64, i64), wanted: &[Option<usize>]) -> Result<Vec<f32>, String> {
    let (left, top) = (origin.0 + b.x as i64, origin.1 + b.y as i64);
    let sizes: Vec<(usize, usize)> = h.channels.iter().map(|c| (sampled(left, b.w, c.step.0), sampled(top, b.h, c.step.1))).collect();
    let need: usize = h.channels.iter().zip(&sizes).map(|(c, s)| c.bytes() * s.0 * s.1).sum();
    let data: Vec<u8> = if h.compression == 0 || b.data.len() == need {
        // A writer stores a block without compression when the compression does not help.
        b.data.get(..need).ok_or("A block of the EXR file is too short")?.to_vec()
    } else {
        match h.compression {
            1 => join_halves(run_lengths(b.data, need)?),
            2 | 3 => {
                let mut v = Vec::with_capacity(need);
                flate2::read::ZlibDecoder::new(b.data)
                    .take(need as u64 + 1)
                    .read_to_end(&mut v)
                    .map_err(|e| format!("The ZIP data of the EXR file is damaged: {e}"))?;
                join_halves(v)
            }
            _ => {
                let shapes: Vec<piz::Shape> =
                    h.channels.iter().zip(&sizes).map(|(c, s)| piz::Shape { w: s.0, h: s.1, words: c.bytes() / 2, step: c.step.1 }).collect();
                piz::decode(b.data, &shapes, top, b.h)?
            }
        }
    };
    if data.len() != need {
        return Err("A block of the EXR file has a wrong size".into());
    }
    let n = wanted.len();
    let mut out = vec![0.0f32; b.w * b.h * n];
    // A missing channel is black, and a missing alpha channel is opaque.
    for (i, _) in wanted.iter().enumerate().filter(|(i, w)| w.is_none() && *i + 1 == n) {
        out.iter_mut().skip(i).step_by(n).for_each(|v| *v = 1.0);
    }
    let mut at = 0;
    // The last line of a channel with fewer lines.
    let mut kept: Vec<Vec<f32>> = vec![Vec::new(); h.channels.len()];
    for y in 0..b.h {
        for (i, c) in h.channels.iter().enumerate() {
            let here = (top + y as i64).rem_euclid(c.step.1 as i64) == 0;
            if here {
                let len = sizes[i].0 * c.bytes();
                let row = data.get(at..at + len).ok_or("A block of the EXR file has a wrong size")?;
                at += len;
                if wanted.contains(&Some(i)) {
                    kept[i] = match c.kind {
                        1 => row.chunks_exact(2).map(|v| half_to_f32(u16::from_le_bytes([v[0], v[1]]))).collect(),
                        2 => row.chunks_exact(4).map(|v| f32::from_le_bytes([v[0], v[1], v[2], v[3]])).collect(),
                        _ => row.chunks_exact(4).map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]) as f32).collect(),
                    };
                }
            }
            for (k, _) in wanted.iter().enumerate().filter(|(_, w)| **w == Some(i)) {
                let line = &mut out[y * b.w * n..][..b.w * n];
                for (x, p) in line.chunks_exact_mut(n).enumerate() {
                    let pos = if c.step.0 == 1 { x } else { sampled(left, x + 1, c.step.0).saturating_sub(1) };
                    p[k] = kept[i].get(pos).copied().unwrap_or(0.0);
                }
            }
        }
    }
    Ok(out)
}

/// Converts the channels to straight alpha and to the primaries of sRGB, and puts the data
/// window into the display window.
fn finish(h: &Header, mut data: Vec<f32>, w: usize, ht: usize, wanted: &[Option<usize>]) -> Result<Image, String> {
    let n = wanted.len();
    let color = n == 4;
    let name = |i: usize| wanted[i].map_or("", |c| h.channels[c].name.rsplit('.').next().unwrap_or(""));
    let luma = color && name(0) == "RY";
    // The luminance of the primaries of the file.
    let p = h.chromaticities.filter(|p| p.iter().all(|v| v.is_finite()) && p[1] * p[3] * p[5] * p[7] != 0.0);
    let to_xyz =
        p.map(|p| rgb_to_xyz([[p[0] as f64, p[1] as f64], [p[2] as f64, p[3] as f64], [p[4] as f64, p[5] as f64]], [p[6] as f64, p[7] as f64]));
    let yw = to_xyz.map_or([0.2126, 0.7152, 0.0722], |m| m[1].map(|v| v as f32));
    let same = p.is_none_or(|p| p.iter().zip([0.64, 0.33, 0.30, 0.60, 0.15, 0.06, 0.3127, 0.3290]).all(|(a, b)| (a - b).abs() < 1e-4));
    let matrix = to_xyz.zip(p).filter(|_| !same && color).map(|(m, p)| {
        let white = |x: f64, y: f64| [x / y, 1.0, (1.0 - x - y) / y];
        let from = white(p[6] as f64, p[7] as f64);
        let to = invert(&rgb_to_xyz(SRGB_PRIMARIES, D65));
        multiply(&to, &multiply(&adapt(from, white(D65[0], D65[1])), &m))
    });
    let has_alpha = wanted[n - 1].is_some();
    data.par_chunks_mut(n << 12).for_each(|c| {
        for p in c.chunks_exact_mut(n) {
            p.iter_mut().for_each(|v| *v = finite(*v));
            if luma {
                let (y, r, b) = (p[1], (p[0] + 1.0) * p[1], (p[2] + 1.0) * p[1]);
                (p[0], p[1], p[2]) = (r, (y - yw[0] * r - yw[2] * b) / yw[1], b);
            }
            if let Some(m) = &matrix {
                let v = [p[0] as f64, p[1] as f64, p[2] as f64];
                (0..3).for_each(|i| p[i] = (m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2]) as f32);
            }
            let a = p[n - 1];
            // The colors of the file include the alpha value. A pixel with color and without
            // coverage emits light: it keeps its color.
            if has_alpha && a != 0.0 && a != 1.0 {
                p[..n - 1].iter_mut().for_each(|v| *v /= a);
            }
        }
    });
    let space = if color { Space::Rgb } else { Space::Gray };
    let mut image = match h.display {
        Some(d) if d != h.data && d[2] >= d[0] && d[3] >= d[1] => {
            let (dw, dh) = (d[2] as i64 - d[0] as i64 + 1, d[3] as i64 - d[1] as i64 + 1);
            let limit = crate::rt_core::geom::MAX_DIM as i64;
            // A display window that is much larger than the data can be a damaged number.
            if dw > limit || dh > limit || (dw * dh) as usize > (w * ht).saturating_mul(64).max(1 << 24) {
                return Err(format!("The EXR image has {dw}x{dh} pixels, which is too large"));
            }
            let (dw, dh) = (dw as usize, dh as usize);
            let (ox, oy) = (h.data[0] as i64 - d[0] as i64, h.data[1] as i64 - d[1] as i64);
            let mut full = vec![0.0f32; dw * dh * n];
            // Pixels outside of the data are transparent when the file has an alpha channel.
            if !has_alpha {
                full.iter_mut().skip(n - 1).step_by(n).for_each(|v| *v = 1.0);
            }
            for y in 0..ht {
                let ty = oy + y as i64;
                let (from, to) = ((-ox).clamp(0, w as i64) as usize, (dw as i64 - ox).clamp(0, w as i64) as usize);
                if ty < 0 || ty >= dh as i64 || from >= to {
                    continue;
                }
                let start = (ty as usize * dw + (from as i64 + ox) as usize) * n;
                full[start..start + (to - from) * n].copy_from_slice(&data[(y * w + from) * n..(y * w + to) * n]);
            }
            Image::new(dw, dh, space, Samples::F32(Arc::new(full)))
        }
        _ => Image::new(w, ht, space, Samples::F32(Arc::new(data))),
    };
    image.ppi = h.density.filter(|v| *v > 0.0).map(f64::from);
    Ok(image)
}

fn multiply(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

// ---------------------------------------------------------------------------------------
// Writing

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// 0 none, 1 RLE, 2 ZIP for each line, 3 ZIP for 16 lines, 4 PIZ.
    pub compression: u8,
    pub half: bool,
    pub tile: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self { compression: 3, half: true, tile: 0 }
    }
}

impl Options {
    pub fn from_params(v: &Value) -> Result<Self, String> {
        let p = Params(v);
        let compression = match p.str_or("compression", "zip")? {
            "none" => 0,
            "rle" => 1,
            "zips" => 2,
            "zip" => 3,
            "piz" => 4,
            other => return Err(format!("Unknown EXR compression `{other}`. Use one of: none, rle, zips, zip, piz")),
        };
        let half = match p.str_or("pixelType", "half")? {
            "half" => true,
            "float" => false,
            other => return Err(format!("Unknown pixel type `{other}`. Use one of: half, float")),
        };
        Ok(Self { compression, half, tile: p.u32("tileSize", 0, 0..=4096)? as usize })
    }
}

fn pack_runs(v: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let run = |at: usize| v[at..].iter().take(128).take_while(|x| **x == v[at]).count();
    let mut at = 0;
    while at < v.len() {
        let n = run(at);
        if n >= 3 {
            out.extend([(n - 1) as u8, v[at]]);
            at += n;
            continue;
        }
        let start = at;
        while at < v.len() && at - start < 127 && run(at) < 3 {
            at += 1;
        }
        out.push((-((at - start) as i32)) as i8 as u8);
        out.extend(&v[start..at]);
    }
    out
}

pub fn encode(n: &NativeBuffer, o: &Options) -> Result<Vec<u8>, String> {
    let (Samples::F32(v), Space::Rgb | Space::Gray) = (&n.samples, n.space) else { return Err("An EXR file needs floating point values".into()) };
    let (w, h, k) = (n.w as usize, n.h as usize, n.space.colors());
    let stride = k + 1;
    let alpha = v.par_chunks_exact(stride).any(|p| p[k] != 1.0);
    // The channels are in alphabetical order: a name and a position in the pixel.
    let mut channels: Vec<(&str, usize)> = if k == 3 { vec![("B", 2), ("G", 1), ("R", 0)] } else { vec![("Y", 0)] };
    if alpha {
        channels.insert(0, ("A", k));
    }
    let mut out = vec![0x76, 0x2f, 0x31, 0x01, 2, if o.tile > 0 { 2 } else { 0 }, 0, 0];
    let mut attribute = |name: &str, kind: &str, data: &[u8]| {
        out.extend(name.as_bytes());
        out.push(0);
        out.extend(kind.as_bytes());
        out.push(0);
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
    };
    let mut list = Vec::new();
    for (name, _) in &channels {
        list.extend(name.as_bytes());
        list.push(0);
        list.extend(if o.half { 1u32 } else { 2 }.to_le_bytes());
        list.extend([0u8; 4]);
        list.extend([1, 0, 0, 0, 1, 0, 0, 0]);
    }
    list.push(0);
    let window: Vec<u8> = [0, 0, w as i32 - 1, h as i32 - 1].iter().flat_map(|v| v.to_le_bytes()).collect();
    attribute("channels", "chlist", &list);
    attribute("compression", "compression", &[o.compression]);
    attribute("dataWindow", "box2i", &window);
    attribute("displayWindow", "box2i", &window);
    attribute("lineOrder", "lineOrder", &[0]);
    attribute("pixelAspectRatio", "float", &1.0f32.to_le_bytes());
    attribute("screenWindowCenter", "v2f", &[0; 8]);
    attribute("screenWindowWidth", "float", &1.0f32.to_le_bytes());
    if o.tile > 0 {
        let side = (o.tile as u32).to_le_bytes();
        attribute("tiles", "tiledesc", &[&side[..], &side, &[0]].concat());
    }
    out.push(0);
    let lines = chunk_lines(o.compression).ok_or("Unknown EXR compression")?;
    let (tw, th) = if o.tile > 0 { (o.tile, o.tile) } else { (w, lines) };
    let (across, down) = (w.div_ceil(tw), h.div_ceil(th));
    let blocks: Vec<Vec<u8>> = (0..across * down)
        .into_par_iter()
        .map(|i| -> Result<Vec<u8>, String> {
            let (tx, ty) = (i % across, i / across);
            let (x0, y0) = (tx * tw, ty * th);
            let (bw, bh) = (tw.min(w - x0), th.min(h - y0));
            let mut raw = Vec::with_capacity(bw * bh * channels.len() * 4);
            for y in y0..y0 + bh {
                for (_, c) in &channels {
                    for p in v[(y * w + x0) * stride..(y * w + x0 + bw) * stride].chunks_exact(stride) {
                        // Colors include the alpha value in this format.
                        let value = if *c < k && p[k] != 1.0 { p[*c] * p[k] } else { p[*c] };
                        if o.half {
                            raw.extend(half_from_f32(value).to_le_bytes());
                        } else {
                            raw.extend(value.to_le_bytes());
                        }
                    }
                }
            }
            let small = match o.compression {
                0 => Vec::new(),
                1 => pack_runs(&split_halves(&raw)),
                2 | 3 => zlib(&split_halves(&raw))?,
                _ => {
                    let shape = piz::Shape { w: bw, h: bh, words: if o.half { 1 } else { 2 }, step: 1 };
                    piz::encode(&raw, &vec![shape; channels.len()], bh)
                }
            };
            let data = if o.compression == 0 || small.len() >= raw.len() { raw } else { small };
            let mut block = Vec::with_capacity(data.len() + 20);
            if o.tile > 0 {
                [tx as u32, ty as u32, 0, 0].iter().for_each(|v| block.extend(v.to_le_bytes()));
            } else {
                block.extend((y0 as i32).to_le_bytes());
            }
            block.extend((data.len() as u32).to_le_bytes());
            block.extend(data);
            Ok(block)
        })
        .collect::<Result<_, String>>()?;
    let mut at = (out.len() + blocks.len() * 8) as u64;
    for b in &blocks {
        out.extend(at.to_le_bytes());
        at += b.len() as u64;
    }
    blocks.iter().for_each(|b| out.extend(b));
    Ok(out)
}
