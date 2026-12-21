//! Old picture formats: PCX, WBMP, XBM and XPM, and the list of the other small readers.
//!
//! The base decoders read TGA files. Each reader here checks the size of the picture against
//! the length of the file before it allocates the pixels.

use super::bytes::{Reader, text};
use super::ora::{Imported, Node, assemble};
use super::{dds, icons};
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::Surface;

/// The limit in bytes for the decoded pixels of all layers of one file.
pub(super) const MAX_BYTES: u64 = 2 << 30;

/// Checks the sides of a picture.
pub(super) fn size(w: u32, h: u32) -> Result<(usize, usize), String> {
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM {
        return Err(format!("The picture has {w} x {h} pixels. Each side can have 1 to {MAX_DIM}."));
    }
    if w as u64 * h as u64 * 4 > MAX_BYTES {
        return Err(format!("The picture with {w} x {h} pixels needs more than {} MB", MAX_BYTES >> 20));
    }
    Ok((w as usize, h as usize))
}

pub(super) fn surface(w: usize, h: usize, data: Vec<u8>) -> Surface {
    let mut s = Surface::blank(1, 1);
    (s.w, s.h, s.data) = (w as u32, h as u32, data);
    s
}

/// Reads a picture that the base decoders do not know. The result has all sizes of an icon,
/// the smallest first. `None`: the file has another format.
pub fn read(name: &str, b: &[u8]) -> Option<Result<Vec<(String, Surface)>, String>> {
    let ext = name.rsplit_once('.').map_or_else(String::new, |(_, e)| e.to_ascii_lowercase());
    let one = |r: Result<Surface, String>| Some(r.map(|s| vec![("Background".to_string(), s)]));
    if b.starts_with(b"DDS ") {
        return one(dds::read(b));
    }
    if b.starts_with(b"icns") {
        return Some(icons::read_icns(b));
    }
    if b.starts_with(&[0, 0, 1, 0]) && ext == "ico" {
        // The base decoder gets a second chance with an unusual file.
        return icons::read_ico(b).ok().map(Ok);
    }
    if b.starts_with(&[0, 0, 2, 0]) && ext == "cur" {
        return Some(icons::read_ico(b));
    }
    if b.starts_with(&[10]) && (ext == "pcx" || matches!(b.get(1..3), Some([0..=5, 0 | 1])) && b.get(64) == Some(&0)) {
        return one(pcx(b));
    }
    if ext == "wbmp" {
        return one(wbmp(b));
    }
    if ext == "xbm" {
        return one(xbm(&text(b)));
    }
    if ext == "xpm" || b.starts_with(b"/* XPM */") {
        return one(xpm(b));
    }
    None
}

/// Puts the pictures into a document with the size of the last one. Only the last one is
/// visible.
pub fn document(list: Vec<(String, Surface)>) -> Imported {
    let last = list.len().saturating_sub(1);
    let (w, h) = list.iter().fold((1, 1), |a, (_, s)| (a.0.max(s.w), a.1.max(s.h)));
    let nodes = list.into_iter().enumerate().map(|(i, (name, s))| {
        let mut n = Node::layer(&name, s);
        n.layer.flags.visible = i == last;
        n.selected = i == last;
        n
    });
    let (doc, deep) = assemble(w, h, 72, nodes.collect());
    Imported { doc, deep, icc: None, notes: Vec::new() }
}

fn pcx(b: &[u8]) -> Result<Surface, String> {
    let mut r = Reader::new(b, "PCX");
    let (magic, _, rle, bits) = (r.u8()?, r.u8()?, r.u8()?, r.u8()? as usize);
    if magic != 10 || rle > 1 {
        return Err("The file is not a PCX picture".into());
    }
    let (x0, y0, x1, y1) = (r.u16le()? as u32, r.u16le()? as u32, r.u16le()? as u32, r.u16le()? as u32);
    if x1 < x0 || y1 < y0 {
        return Err(r.damaged());
    }
    let (w, h) = size(x1 - x0 + 1, y1 - y0 + 1)?;
    r.skip(4)?;
    let small_table = r.take(48)?;
    r.skip(1)?;
    let (planes, line) = (r.u8()? as usize, r.u16le()? as usize);
    if !matches!((bits, planes), (8, 1 | 3 | 4) | (1, 1..=4) | (2 | 4, 1)) {
        return Err(format!("A PCX picture with {planes} planes of {bits} bits is not supported"));
    }
    r.seek(128)?;
    let (packed, row) = (r.peek(r.left()), line * planes);
    let raw = row * h;
    // Two bytes give at most 63 bytes.
    if line * 8 < w * bits || raw > packed.len().saturating_mul(32) {
        return Err(r.damaged());
    }
    let mut data = Vec::with_capacity(raw);
    let mut next = packed.iter().copied();
    while data.len() < raw {
        let c = next.next().ok_or_else(|| r.damaged())?;
        if rle == 1 && c >= 0xC0 {
            let v = next.next().ok_or_else(|| r.damaged())?;
            let n = ((c & 63) as usize).min(raw - data.len());
            data.resize(data.len() + n, v);
        } else {
            data.push(c);
        }
    }
    let large_table = b.len().checked_sub(769).filter(|&at| at >= 128 && b[at] == 12).map(|at| &b[at + 1..]);
    let color = |n: usize| match (bits * planes, large_table) {
        (1, _) => [n as u8 * 255; 3],
        (8, Some(t)) => [t[n * 3], t[n * 3 + 1], t[n * 3 + 2]],
        (8, None) => [n as u8; 3],
        _ => [small_table[n * 3], small_table[n * 3 + 1], small_table[n * 3 + 2]],
    };
    let mut out = Vec::with_capacity(w * h * 4);
    for v in data.chunks_exact(row) {
        for x in 0..w {
            if bits == 8 && planes >= 3 {
                out.extend([v[x], v[line + x], v[2 * line + x], if planes == 4 { v[3 * line + x] } else { 255 }]);
                continue;
            }
            let (at, shift) = (x * bits / 8, 8 - bits - x * bits % 8);
            let n = (0..planes).fold(0, |n, k| n | (v[k * line + at] as usize >> shift & ((1 << bits) - 1)) << (k * bits));
            out.extend(color(n));
            out.push(255);
        }
    }
    Ok(surface(w, h, out))
}

fn wbmp(b: &[u8]) -> Result<Surface, String> {
    let mut r = Reader::new(b, "WBMP");
    if r.u16be()? != 0 {
        return Err("Only WBMP pictures of the type 0 are supported".into());
    }
    let mut number = || {
        let mut n = 0u32;
        for _ in 0..5 {
            let c = r.u8()?;
            n = n.checked_mul(128).ok_or_else(|| r.damaged())? | (c & 127) as u32;
            if c < 128 {
                return Ok(n);
            }
        }
        Err::<u32, String>(r.damaged())
    };
    let (w, h) = (number()?, number()?);
    let (w, h) = size(w, h)?;
    let line = w.div_ceil(8);
    let data = r.take(line * h)?;
    let bit = |x: usize, y: usize| data[y * line + x / 8] >> (7 - x % 8) & 1 == 1;
    Ok(black_and_white(w, h, bit))
}

/// `white` tells if a pixel is white.
fn black_and_white(w: usize, h: usize, white: impl Fn(usize, usize) -> bool) -> Surface {
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let v = if white(x, y) { 255 } else { 0 };
            out.extend([v, v, v, 255]);
        }
    }
    surface(w, h, out)
}

fn xbm(s: &str) -> Result<Surface, String> {
    let bad = || "The XBM file is damaged or incomplete".to_string();
    let side = |key: &str| {
        let line = s.lines().find(|l| l.trim_start().starts_with("#define") && l.split_whitespace().nth(1).is_some_and(|n| n.ends_with(key)));
        line.and_then(|l| l.split_whitespace().nth(2)?.parse::<u32>().ok()).ok_or_else(bad)
    };
    let (w, h) = size(side("width")?, side("height")?)?;
    let (head, body) = s.split_once('{').ok_or_else(bad)?;
    // The old version of the format has values with 16 bits.
    let wide = head.contains("short");
    let line = if wide { w.div_ceil(16) * 2 } else { w.div_ceil(8) };
    // Each byte needs at least one character, so a short file cannot make a large picture.
    if line * h > body.len() * 2 {
        return Err(bad());
    }
    let mut data: Vec<u8> = Vec::with_capacity(line * h);
    for t in body.split(|c: char| c == ',' || c == '}' || c.is_whitespace()).filter(|t| !t.is_empty() && *t != ";") {
        let hex = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"));
        let v = hex.map_or_else(|| t.parse(), |h| u16::from_str_radix(h, 16)).map_err(|_| bad())?;
        data.extend(&v.to_le_bytes()[..if wide { 2 } else { 1 }]);
    }
    if data.len() < line * h {
        return Err(bad());
    }
    // The first pixel is the lowest bit, and a set bit is black.
    Ok(black_and_white(w, h, |x, y| data[y * line + x / 8] >> (x % 8) & 1 == 0))
}

/// The texts in quotation marks. The format does not use escapes in practice.
fn quoted(b: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut rest = b;
    while let Some(a) = rest.iter().position(|&c| c == b'"') {
        let tail = &rest[a + 1..];
        let Some(e) = tail.iter().position(|&c| c == b'"') else { break };
        out.push(&tail[..e]);
        rest = &tail[e + 1..];
    }
    out
}

fn xpm_color(v: &str) -> Option<[u8; 4]> {
    if let Some(h) = v.strip_prefix('#') {
        let n = h.len() / 3;
        if !h.is_ascii() || n == 0 || n > 4 || h.len() % 3 != 0 {
            return None;
        }
        let part = |i: usize| u32::from_str_radix(&h[i * n..(i + 1) * n], 16).ok().map(|x| (x * 255 / ((1 << (4 * n)) - 1)) as u8);
        return Some([part(0)?, part(1)?, part(2)?, 255]);
    }
    let rgb = match v.to_ascii_lowercase().as_str() {
        "none" | "transparent" => return Some([0; 4]),
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "red" => [255, 0, 0],
        "green" => [0, 255, 0],
        "blue" => [0, 0, 255],
        "yellow" => [255, 255, 0],
        "cyan" => [0, 255, 255],
        "magenta" => [255, 0, 255],
        "gray" | "grey" => [190, 190, 190],
        _ => return None,
    };
    Some([rgb[0], rgb[1], rgb[2], 255])
}

fn xpm(b: &[u8]) -> Result<Surface, String> {
    let bad = || "The XPM file is damaged or incomplete".to_string();
    let list = quoted(b);
    let head = text(list.first().ok_or_else(bad)?);
    let n: Vec<u32> = head.split_whitespace().map_while(|t| t.parse().ok()).collect();
    let [w, h, colors, per, ..] = n[..] else { return Err(bad()) };
    let ((w, h), colors, per) = (size(w, h)?, colors as usize, per as usize);
    if !(1..=8).contains(&per) || list.len() < colors.saturating_add(1 + h) {
        return Err(bad());
    }
    let mut table = std::collections::HashMap::new();
    for line in &list[1..=colors] {
        let (key, rest) = (line.get(..per).ok_or_else(bad)?, text(&line[per..]));
        let words: Vec<&str> = rest.split_whitespace().collect();
        // The key `c` is the color for a color screen. The other keys are for gray screens.
        let at = words.iter().position(|w| *w == "c").ok_or("An XPM color has no value for a color screen")?;
        let value = words.get(at + 1).ok_or_else(bad)?;
        table.insert(key, xpm_color(value).ok_or_else(|| format!("The XPM color {value:?} is not known"))?);
    }
    let rows = &list[1 + colors..][..h];
    if rows.iter().any(|r| r.len() < w * per) {
        return Err(bad());
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for row in rows {
        for key in row.chunks_exact(per).take(w) {
            out.extend(table.get(key).ok_or_else(bad)?);
        }
    }
    Ok(surface(w, h, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(name: &str, b: &[u8]) -> Result<Surface, String> {
        read(name, b).unwrap().map(|mut l| l.remove(0).1)
    }

    /// 3x2 pixels with a table: 0 is black, and 1 is orange.
    fn pcx_file() -> Vec<u8> {
        let mut f = vec![10, 5, 1, 8, 0, 0, 0, 0, 2, 0, 1, 0, 72, 0, 72, 0];
        f.resize(65, 0);
        f.extend([1, 4, 0]);
        f.resize(128, 0);
        f.extend([0xC3, 1, 0, 0, 0xC5, 0]);
        f.push(12);
        f.extend([0, 0, 0, 255, 128, 0]);
        f.resize(f.len() + 762, 9);
        f
    }

    #[test]
    fn small_files_have_their_pixels() {
        let s = pixels("a.pcx", &pcx_file()).unwrap();
        assert_eq!((s.w, s.h), (3, 2));
        assert_eq!(s.data[..8], [255, 128, 0, 255, 255, 128, 0, 255]);
        assert_eq!(s.data[12..16], [0, 0, 0, 255]);
        let s = pixels("a.wbmp", &[0, 0, 9, 1, 0b1000_0000, 0b1000_0000]).unwrap();
        assert_eq!((s.w, s.h, s.data[0], s.data[4], s.data[32]), (9, 1, 255, 0, 255));
        let s = pixels("a.xbm", b"#define a_width 9\n#define a_height 1\nstatic char a_bits[] = { 0x01, 0x01 };").unwrap();
        assert_eq!((s.data[0], s.data[4], s.data[32]), (0, 255, 0));
        let s = pixels("a.xpm", b"/* XPM */ static char *a[] = { \"2 1 2 1\", \"a c #f80\", \"b c None\", \"ab\" };").unwrap();
        assert_eq!(s.data, [255, 136, 0, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn cut_files_give_errors() {
        let f = pcx_file();
        for n in 1..134 {
            assert!(pixels("a.pcx", &f[..n]).is_err(), "{n}");
        }
        for (name, f) in [("a.wbmp", &[0u8, 0, 9, 1, 0x80, 0x80][..]), ("a.xpm", &b"\"2 1 2 1\", \"a c #f80\", \"b c None\", \"ab\""[..])] {
            for n in 0..f.len() {
                assert!(pixels(name, &f[..n]).is_err(), "{name} {n}");
            }
        }
        assert!(pixels("a.xbm", b"#define a_width 9000\n#define a_height 9000\n{ 0x01 }").is_err());
        assert!(pixels("a.wbmp", &[0, 0, 0xff, 0x7f, 0xff, 0x7f, 1]).is_err());
    }
}
