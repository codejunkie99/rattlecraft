//! Radiance HDR, PFM and PNM files.

use std::sync::Arc;

use rayon::prelude::*;

use super::super::native::{NativeBuffer, Samples, Space};
use super::{Image, check_size};

/// A position in the header of a text-based format.
struct Text<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Text<'a> {
    /// The next line without the line end.
    fn line(&mut self) -> Option<&'a [u8]> {
        let rest = self.b.get(self.at..)?;
        let n = rest.iter().position(|c| *c == b'\n')?;
        self.at += n + 1;
        Some(rest[..n].strip_suffix(b"\r").unwrap_or(&rest[..n]))
    }

    /// The next word. Spaces and comments before it do not count.
    fn word(&mut self) -> Option<&'a str> {
        loop {
            match self.b.get(self.at)? {
                b'#' => self.at += self.b[self.at..].iter().position(|c| *c == b'\n')? + 1,
                c if c.is_ascii_whitespace() => self.at += 1,
                _ => break,
            }
        }
        let rest = &self.b[self.at..];
        let n = rest.iter().position(|c| c.is_ascii_whitespace()).unwrap_or(rest.len());
        self.at += n;
        std::str::from_utf8(&rest[..n]).ok()
    }

    fn number(&mut self) -> Option<u64> {
        self.word()?.parse().ok()
    }
}

// ---------------------------------------------------------------------------------------
// Radiance HDR

/// Decodes the pixels of one scan line and returns the position after it.
fn hdr_line(b: &[u8], mut at: usize, out: &mut [[u8; 4]]) -> Option<usize> {
    let w = out.len();
    let head = b.get(at..at + 4)?;
    if (8..32768).contains(&w) && head[0] == 2 && head[1] == 2 && head[2] < 128 {
        if (head[2] as usize) << 8 | head[3] as usize != w {
            return None;
        }
        at += 4;
        for ch in 0..4 {
            let mut x = 0;
            while x < w {
                let n = *b.get(at)? as usize;
                at += 1;
                if n > 128 {
                    let v = *b.get(at)?;
                    at += 1;
                    out.get_mut(x..x + n - 128)?.iter_mut().for_each(|p| p[ch] = v);
                    x += n - 128;
                } else {
                    let v = b.get(at..at + n).filter(|v| !v.is_empty())?;
                    at += n;
                    out.get_mut(x..x + n)?.iter_mut().zip(v).for_each(|(p, v)| p[ch] = *v);
                    x += n;
                }
            }
        }
        return Some(at);
    }
    // The old form: a pixel (1, 1, 1, n) repeats the pixel before it.
    let (mut x, mut shift) = (0, 0u32);
    while x < w {
        let p: [u8; 4] = b.get(at..at + 4)?.try_into().ok()?;
        at += 4;
        if p[..3] == [1, 1, 1] {
            let n = (p[3] as usize).checked_shl(shift).filter(|n| *n <= w)?;
            let before = *out.get(x.checked_sub(1)?)?;
            out.get_mut(x..x + n)?.fill(before);
            x += n;
            shift += 8;
        } else {
            out[x] = p;
            x += 1;
            shift = 0;
        }
    }
    Some(at)
}

fn rgbe_to_float(p: [u8; 4]) -> [f32; 3] {
    if p[3] == 0 {
        return [0.0; 3];
    }
    // A power of two multiplies exactly, also for very small numbers.
    let f = 2.0f64.powi(p[3] as i32 - 136);
    [(p[0] as f64 * f) as f32, (p[1] as f64 * f) as f32, (p[2] as f64 * f) as f32]
}

fn float_to_rgbe(v: [f32; 3]) -> [u8; 4] {
    let v = v.map(|v| if v > 0.0 { v.min(1.7e38) as f64 } else { 0.0 });
    let max = v[0].max(v[1]).max(v[2]);
    if max < 1e-38 {
        return [0; 4];
    }
    // `max` is less than 2^e and not less than 2^(e-1).
    let mut e = max.log2().floor() as i32 + 1;
    if max >= 2.0f64.powi(e) {
        e += 1;
    } else if max < 2.0f64.powi(e - 1) {
        e -= 1;
    }
    if (max * 2.0f64.powi(8 - e)).round() > 255.0 {
        e += 1;
    }
    if e + 128 < 1 {
        return [0; 4];
    }
    let m = v.map(|v| (v * 2.0f64.powi(8 - e)).round().min(255.0) as u8);
    [m[0], m[1], m[2], (e + 128).min(255) as u8]
}

pub fn decode_hdr(b: &[u8]) -> Result<Image, String> {
    let mut t = Text { b, at: 0 };
    let short = || "The HDR header is incomplete".to_string();
    let mut xyz = false;
    loop {
        let line = t.line().ok_or_else(short)?;
        if line.is_empty() {
            break;
        }
        if let Some(format) = line.strip_prefix(b"FORMAT=") {
            xyz = match format.trim_ascii() {
                b"32-bit_rle_rgbe" => false,
                b"32-bit_rle_xyze" => true,
                other => return Err(format!("The HDR format {} is not supported", String::from_utf8_lossy(other))),
            };
        }
    }
    let size = std::str::from_utf8(t.line().ok_or_else(short)?).map_err(|_| short())?;
    let words: Vec<&str> = size.split_ascii_whitespace().collect();
    let &[a, n, c, m] = words.as_slice() else { return Err(short()) };
    let (n, m): (u64, u64) = (n.parse().map_err(|_| short())?, m.parse().map_err(|_| short())?);
    // The first axis is the axis of the scan lines.
    let rows = match (a, c) {
        ("-Y" | "+Y", "+X" | "-X") => true,
        ("+X" | "-X", "-Y" | "+Y") => false,
        _ => return Err("The HDR file has an unknown orientation".into()),
    };
    let (len, count) = check_size(m, n, m * 4, b.len())?;
    let mut data = vec![[0u8; 4]; len * count];
    let mut at = t.at;
    for (y, line) in data.chunks_exact_mut(len).enumerate() {
        at = hdr_line(b, at, line).ok_or_else(|| format!("Scan line {y} of the HDR file is damaged"))?;
    }
    let (w, h) = if rows { (len, count) } else { (count, len) };
    let mut out = vec![0.0f32; w * h * 4];
    out.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, row)| {
        for (x, o) in row.chunks_exact_mut(4).enumerate() {
            let (line, pos) = if rows {
                (if a == "-Y" { y } else { h - 1 - y }, if c == "+X" { x } else { w - 1 - x })
            } else {
                (if a == "+X" { x } else { w - 1 - x }, if c == "-Y" { y } else { h - 1 - y })
            };
            let mut v = rgbe_to_float(data[line * len + pos]);
            if xyz {
                let [x, y, z] = v;
                v = [3.2406 * x - 1.5372 * y - 0.4986 * z, -0.9689 * x + 1.8758 * y + 0.0415 * z, 0.0557 * x - 0.2040 * y + 1.0570 * z];
            }
            o[..3].copy_from_slice(&v);
            o[3] = 1.0;
        }
    });
    Ok(Image::new(w, h, Space::Rgb, Samples::F32(Arc::new(out))))
}

/// Compresses one channel of a scan line. Runs of 4 and more equal bytes become two bytes.
fn hdr_runs(v: &[u8], out: &mut Vec<u8>) {
    let run = |at: usize| v[at..].iter().take(127).take_while(|x| **x == v[at]).count();
    let mut x = 0;
    while x < v.len() {
        let n = run(x);
        if n >= 4 {
            out.extend([128 + n as u8, v[x]]);
            x += n;
            continue;
        }
        let start = x;
        while x < v.len() && x - start < 128 && run(x) < 4 {
            x += 1;
        }
        out.push((x - start) as u8);
        out.extend(&v[start..x]);
    }
}

pub fn encode_hdr(n: &NativeBuffer) -> Result<Vec<u8>, String> {
    let (Samples::F32(v), Space::Rgb) = (&n.samples, n.space) else { return Err("An HDR file needs floating point RGB values".into()) };
    let w = n.w as usize;
    let mut out = format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {} +X {}\n", n.h, n.w).into_bytes();
    let lines: Vec<Vec<u8>> = v
        .par_chunks(w * 4)
        .map(|row| {
            let p: Vec<[u8; 4]> = row.chunks_exact(4).map(|p| float_to_rgbe([p[0], p[1], p[2]])).collect();
            if !(8..32768).contains(&w) {
                return p.concat();
            }
            let mut line = vec![2, 2, (w >> 8) as u8, w as u8];
            for ch in 0..4 {
                hdr_runs(&p.iter().map(|p| p[ch]).collect::<Vec<u8>>(), &mut line);
            }
            line
        })
        .collect();
    lines.iter().for_each(|l| out.extend(l));
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// PFM

pub fn decode_pfm(b: &[u8]) -> Result<Image, String> {
    let short = || "The PFM header is incomplete".to_string();
    let color = b.get(1) == Some(&b'F');
    let mut t = Text { b, at: 2 };
    let (w, h) = (t.number().ok_or_else(short)?, t.number().ok_or_else(short)?);
    let scale: f64 = t.word().and_then(|s| s.parse().ok()).filter(|v: &f64| v.is_finite() && *v != 0.0).ok_or("The PFM file has an invalid scale")?;
    let n = if color { 3 } else { 1 };
    let (w, h) = check_size(w, h, w.saturating_mul(n as u64 * 4), b.len())?;
    let len = w * n * 4;
    let data = b.get(t.at + 1..).and_then(|d| d.get(..len * h)).ok_or("The PFM file is too short")?;
    let mut out = vec![1.0f32; w * h * (n + 1)];
    // The first row in the file is the bottom row.
    out.par_chunks_exact_mut(w * (n + 1)).zip(data.par_chunks_exact(len).rev()).for_each(|(row, src)| {
        for (p, s) in row.chunks_exact_mut(n + 1).zip(src.chunks_exact(n * 4)) {
            for (v, c) in p.iter_mut().zip(s.chunks_exact(4)) {
                let c = [c[0], c[1], c[2], c[3]];
                *v = super::super::pixels::finite(if scale < 0.0 { f32::from_le_bytes(c) } else { f32::from_be_bytes(c) });
            }
        }
    });
    Ok(Image::new(w, h, if color { Space::Rgb } else { Space::Gray }, Samples::F32(Arc::new(out))))
}

pub fn encode_pfm(n: &NativeBuffer) -> Result<Vec<u8>, String> {
    let (Samples::F32(v), Space::Rgb | Space::Gray) = (&n.samples, n.space) else { return Err("A PFM file needs floating point values".into()) };
    let k = n.space.colors();
    let mut out = format!("{}\n{} {}\n-1.0\n", if k == 3 { "PF" } else { "Pf" }, n.w, n.h).into_bytes();
    out.reserve(v.len() * 4);
    for row in v.chunks_exact(n.w as usize * (k + 1)).rev() {
        row.chunks_exact(k + 1).for_each(|p| p[..k].iter().for_each(|v| out.extend(v.to_le_bytes())));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// PNM and PAM

/// Decodes files with more than 8 bits, and bitmaps. The base decoder opens the other files.
pub fn decode_pnm(b: &[u8]) -> Option<Result<Image, String>> {
    let kind = *b.get(1)?;
    let mut t = Text { b, at: 2 };
    let (w, h, max, n);
    if kind == b'7' {
        let (mut size, mut top, mut depth) = ([0u64; 2], 0, 0);
        loop {
            let key = t.word()?;
            match key {
                "ENDHDR" => break,
                "WIDTH" => size[0] = t.number()?,
                "HEIGHT" => size[1] = t.number()?,
                "MAXVAL" => top = t.number()?,
                "DEPTH" => depth = t.number()?,
                "TUPLTYPE" => {
                    t.word()?;
                }
                _ => return None,
            }
        }
        (w, h, max, n) = (size[0], size[1], top, depth);
    } else {
        (w, h) = (t.number()?, t.number()?);
        max = if matches!(kind, b'1' | b'4') { 1 } else { t.number()? };
        n = if matches!(kind, b'3' | b'6') { 3 } else { 1 };
    }
    let bitmap = matches!(kind, b'1' | b'4');
    if !bitmap && (max < 256 || max > 65535 || !(1..=4).contains(&n)) {
        return None;
    }
    Some(pnm_pixels(b, t, kind, w, h, max as u32, n as usize))
}

fn pnm_pixels(b: &[u8], mut t: Text, kind: u8, w: u64, h: u64, max: u32, n: usize) -> Result<Image, String> {
    let short = || "The PNM file is too short".to_string();
    let bitmap = matches!(kind, b'1' | b'4');
    // One value needs one byte in a text file with bits, and two bytes in the other files.
    let row = match kind {
        b'4' => w.div_ceil(8),
        b'1' => w,
        _ => w.saturating_mul(2 * n as u64),
    };
    if row.saturating_mul(h) > b.len() as u64 {
        return Err(short());
    }
    let (w, h) = check_size(w, h, row, b.len())?;
    let count = w * h * n;
    let raw: Vec<u16> = match kind {
        b'4' => {
            let data = b.get(t.at + 1..).and_then(|d| d.get(..row as usize * h)).ok_or_else(short)?;
            data.chunks_exact(row as usize).flat_map(|r| (0..w).map(|x| (r[x / 8] >> (7 - x % 8) & 1) as u16)).collect()
        }
        b'1' => {
            // The digits of a P1 file can touch each other.
            let mut v = Vec::with_capacity(count);
            let mut comment = false;
            for c in b.get(t.at..).ok_or_else(short)? {
                match c {
                    b'\n' => comment = false,
                    b'#' => comment = true,
                    b'0' | b'1' if !comment && v.len() < count => v.push((c - b'0') as u16),
                    _ => {}
                }
            }
            v
        }
        b'2' | b'3' => (0..count).map_while(|_| t.number().map(|v| v.min(max as u64) as u16)).collect(),
        _ => {
            let data = b.get(t.at + 1..).and_then(|d| d.get(..count * 2)).ok_or_else(short)?;
            data.chunks_exact(2).map(|c| (u16::from_be_bytes([c[0], c[1]]) as u32).min(max) as u16).collect()
        }
    };
    if raw.len() != count {
        return Err(short());
    }
    if bitmap {
        // 1 is black in the file.
        let v = raw.iter().flat_map(|v| [if *v == 0 { 255 } else { 0 }, 255]).collect();
        return Ok(Image::new(w, h, Space::Bitmap, Samples::U8(Arc::new(v))));
    }
    let wide = |v: u16| if max == 65535 { v } else { ((v as u64 * 65535 + max as u64 / 2) / max as u64) as u16 };
    let (space, alpha) = (if n < 3 { Space::Gray } else { Space::Rgb }, n == 2 || n == 4);
    let mut out = Vec::with_capacity(w * h * (n + usize::from(!alpha)));
    for p in raw.chunks_exact(n) {
        out.extend(p.iter().map(|v| wide(*v)));
        if !alpha {
            out.push(65535);
        }
    }
    Ok(Image::new(w, h, space, Samples::U16(Arc::new(out))))
}

/// Writes PBM, PGM or PPM, or PAM when `pam` is true. Only PAM keeps the transparency.
pub fn encode_pnm(n: &NativeBuffer, pam: bool) -> Result<Vec<u8>, String> {
    let (w, h, k) = (n.w as usize, n.h as usize, n.space.colors());
    if let (Space::Bitmap, Samples::U8(v), false) = (n.space, &n.samples, pam) {
        let mut out = format!("P4\n{w} {h}\n").into_bytes();
        for row in v.chunks_exact(w * 2) {
            out.extend(row.chunks(16).map(|c| c.chunks_exact(2).enumerate().fold(0u8, |b, (i, p)| b | u8::from(p[0] < 128) << (7 - i))));
        }
        return Ok(out);
    }
    let used = if pam { k + 1 } else { k };
    let max = if matches!(n.samples, Samples::U8(_)) { 255 } else { 65535 };
    let mut out = if pam {
        let kind = if k == 3 { "RGB_ALPHA" } else { "GRAYSCALE_ALPHA" };
        format!("P7\nWIDTH {w}\nHEIGHT {h}\nDEPTH {used}\nMAXVAL {max}\nTUPLTYPE {kind}\nENDHDR\n")
    } else {
        format!("{}\n{w} {h}\n{max}\n", if k == 3 { "P6" } else { "P5" })
    }
    .into_bytes();
    match &n.samples {
        Samples::U8(v) => v.chunks_exact(k + 1).for_each(|p| out.extend(&p[..used])),
        Samples::U16(v) => v.chunks_exact(k + 1).for_each(|p| p[..used].iter().for_each(|v| out.extend(v.to_be_bytes()))),
        Samples::F32(_) => return Err("A PNM file has 8 or 16 bits".into()),
    }
    Ok(out)
}
