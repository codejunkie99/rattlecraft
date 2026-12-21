//! Color palettes: Adobe ACO, ACT and ASE, GIMP GPL, and RIFF and JASC PAL.

use serde::{Deserialize, Serialize};

use super::bytes::{Put, Reader, text_file, utf16_len_z};
use super::colors::{SwatchColor, hex};
use super::groups;

/// How a printing program uses the color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SwatchKind {
    /// A process color that changes all objects that use it.
    Global,
    /// A premixed ink.
    Spot,
    #[default]
    Normal,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Swatch {
    pub name: String,
    #[serde(flatten)]
    pub color: SwatchColor,
    #[serde(default)]
    pub kind: SwatchKind,
}

impl Swatch {
    pub fn new(name: impl Into<String>, color: SwatchColor) -> Self {
        Self { name: name.into(), color, kind: SwatchKind::Normal }
    }

    /// A swatch without a name gets its color value as the name.
    fn named(name: String, color: SwatchColor) -> Self {
        let name = if name.trim().is_empty() { hex(color.to_rgb8()) } else { name };
        Self::new(name, color)
    }
}

/// Swatches in the order of a file, each with the name of its group. The name is empty for a
/// swatch without a group.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Palette {
    pub entries: Vec<(String, Swatch)>,
    /// The index of the transparent color of an ACT file.
    pub transparent: Option<u8>,
    /// Colors that the reader did not import, because their color book has no public formula.
    pub skipped: usize,
}

impl Palette {
    fn flat(swatches: Vec<Swatch>) -> Self {
        Self { entries: swatches.into_iter().map(|s| (String::new(), s)).collect(), ..Self::default() }
    }

    pub fn swatches(&self) -> impl Iterator<Item = &Swatch> {
        self.entries.iter().map(|e| &e.1)
    }
}

/// The largest number of colors that a reader accepts.
const MAX_COLORS: usize = 65_535;

/// Reads a palette file. The content decides about the format. The file name helps only for
/// ACT files, which have no signature.
pub fn read(name: &str, bytes: &[u8]) -> Result<Palette, String> {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let p = if bytes.starts_with(b"ASEF") {
        read_ase(bytes)?
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"PAL ") {
        read_riff(bytes)?
    } else if bytes.starts_with(b"JASC-PAL") {
        read_jasc(bytes)?
    } else if text_file(&bytes[..bytes.len().min(64)]).trim_start().starts_with("GIMP Palette") {
        read_gpl(bytes)?
    } else if ext == "act" || (ext == "pal" && bytes.len() == 768) {
        read_act(bytes)?
    } else if ext == "aco" || matches!(bytes, [0, 1 | 2, ..]) {
        read_aco(bytes)?
    } else {
        return Err("The file is not a known palette (ACO, ACT, ASE, GPL or PAL)".into());
    };
    if p.entries.is_empty() {
        return Err(if p.skipped > 0 {
            "The palette has only color book colors, which have no public formula".into()
        } else {
            "The palette has no colors".to_string()
        });
    }
    Ok(p)
}

// ---- Adobe Color (.aco) ------------------------------------------------------------------

pub(super) fn aco_color(space: u16, v: [u16; 4]) -> Option<SwatchColor> {
    let unit = |v: u16| v as f32 / 65535.0;
    let signed = |v: u16| v as i16 as f32 / 100.0;
    Some(match space {
        0 => SwatchColor::Rgb([unit(v[0]), unit(v[1]), unit(v[2])]),
        1 => SwatchColor::Hsb([unit(v[0]), unit(v[1]), unit(v[2])]),
        // 0 is full ink.
        2 => SwatchColor::Cmyk(v.map(|c| 1.0 - unit(c))),
        7 => SwatchColor::Lab([v[0].min(10_000) as f32 / 100.0, signed(v[1]), signed(v[2])]),
        // The value is ink in units of 0.01 %, like the gray values in Photoshop descriptors.
        8 => SwatchColor::Gray(1.0 - v[0].min(10_000) as f32 / 10_000.0),
        9 => SwatchColor::Cmyk(v.map(|c| c.min(10_000) as f32 / 10_000.0)),
        _ => return None,
    })
}

pub fn read_aco(bytes: &[u8]) -> Result<Palette, String> {
    let mut r = Reader::new(bytes, "ACO");
    let mut out: Option<Palette> = None;
    // The file has a section for version 1 and after it a section with names for version 2.
    while r.left() >= 4 {
        let version = r.u16be()?;
        let count = r.u16be()? as usize;
        if !matches!(version, 1 | 2) || (version == 1 && out.is_some()) {
            // Newer programs add other blocks after the two sections.
            if out.is_some() {
                break;
            }
            return Err(format!("ACO version {version} is not supported"));
        }
        r.fits(count, if version == 1 { 10 } else { 14 })?;
        let mut p = Palette::default();
        let mut kept = Vec::new();
        for i in 0..count {
            let space = r.u16be()?;
            let v = [r.u16be()?, r.u16be()?, r.u16be()?, r.u16be()?];
            let name = if version == 2 {
                let units = r.u32be()? as usize;
                r.utf16be(units)?
            } else {
                String::new()
            };
            match aco_color(space, v) {
                Some(c) => {
                    p.entries.push((String::new(), Swatch::named(groups::plain_name(&name), c)));
                    kept.push(i);
                }
                None => p.skipped += 1,
            }
        }
        if version == 2 {
            if let Some(names) = groups::read(r.peek(r.left()), count) {
                for (e, i) in p.entries.iter_mut().zip(kept) {
                    e.0 = names[i].clone();
                }
            }
        }
        out = Some(p);
        if version == 2 {
            break;
        }
    }
    out.ok_or_else(|| r.damaged())
}

/// Writes the sections for version 1 and version 2. A gray color is written as RGB, because
/// programs disagree about the direction of the gray scale in this format.
pub fn write_aco(swatches: &[Swatch]) -> Result<Vec<u8>, String> {
    let count = u16::try_from(swatches.len()).map_err(|_| "An ACO file can have at most 65535 colors")?;
    let unit = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let mut out = Vec::new();
    for version in [1u16, 2] {
        out.u16be(version);
        out.u16be(count);
        for s in swatches {
            let (space, v) = match s.color {
                SwatchColor::Rgb(c) => (0u16, [unit(c[0]), unit(c[1]), unit(c[2]), 0]),
                SwatchColor::Hsb(c) => (1, [unit(c[0]), unit(c[1]), unit(c[2]), 0]),
                SwatchColor::Cmyk(c) => (2, c.map(|v| unit(1.0 - v))),
                SwatchColor::Lab([l, a, b]) => {
                    let ab = |v: f32| (v.clamp(-128.0, 127.0) * 100.0).round() as i16 as u16;
                    (7, [(l.clamp(0.0, 100.0) * 100.0).round() as u16, ab(a), ab(b), 0])
                }
                SwatchColor::Gray(v) => (0, [unit(v), unit(v), unit(v), 0]),
            };
            out.u16be(space);
            v.iter().for_each(|&c| out.u16be(c));
            if version == 2 {
                out.u32be(utf16_len_z(&s.name) as u32);
                out.utf16be_z(&s.name);
            }
        }
    }
    Ok(out)
}

// ---- Adobe Color Table (.act) --------------------------------------------------------------

pub fn read_act(bytes: &[u8]) -> Result<Palette, String> {
    if !matches!(bytes.len(), 768 | 772) {
        return Err("An ACT file must have 768 or 772 bytes".into());
    }
    let (count, transparent) = match bytes.get(768..772) {
        Some(t) => (u16::from_be_bytes([t[0], t[1]]) as usize, u16::from_be_bytes([t[2], t[3]])),
        None => (256, 0xffff),
    };
    let count = if (1..=256).contains(&count) { count } else { 256 };
    let colors = bytes[..count * 3].chunks_exact(3).map(|c| Swatch::named(String::new(), SwatchColor::from_rgb8([c[0], c[1], c[2]])));
    let mut p = Palette::flat(colors.collect());
    p.transparent = u8::try_from(transparent).ok().filter(|&t| (t as usize) < count);
    Ok(p)
}

/// Writes a color table with its count and its transparent index.
pub fn write_act(colors: &[[u8; 3]], transparent: Option<u8>) -> Result<Vec<u8>, String> {
    if colors.is_empty() || colors.len() > 256 {
        return Err(format!("An ACT file has 1 to 256 colors, and this palette has {}", colors.len()));
    }
    let mut out = colors.as_flattened().to_vec();
    out.resize(768, 0);
    out.u16be(colors.len() as u16);
    out.u16be(transparent.map_or(0xffff, u16::from));
    Ok(out)
}

// ---- Adobe Swatch Exchange (.ase) ------------------------------------------------------------

const GROUP_START: u16 = 0xc001;
const GROUP_END: u16 = 0xc002;
const COLOR: u16 = 1;

pub fn read_ase(bytes: &[u8]) -> Result<Palette, String> {
    let mut r = Reader::new(bytes, "ASE");
    if r.take(4)? != b"ASEF" {
        return Err("The file is not an ASE file".into());
    }
    let major = r.u16be()?;
    r.u16be()?;
    if major != 1 {
        return Err(format!("ASE version {major} is not supported"));
    }
    let blocks = r.u32be()? as usize;
    r.fits(blocks, 2)?;
    let mut p = Palette::default();
    let mut group = String::new();
    for _ in 0..blocks {
        let kind = r.u16be()?;
        // Some programs write no length for the end of a group.
        let size = if r.left() == 0 && kind == GROUP_END { 0 } else { r.u32be()? as usize };
        let mut b = Reader::new(r.take(size)?, "ASE");
        let name = |b: &mut Reader| -> Result<String, String> {
            let n = b.u16be()? as usize;
            b.utf16be(n)
        };
        match kind {
            GROUP_START => group = name(&mut b)?,
            GROUP_END => group.clear(),
            COLOR => {
                let name = name(&mut b)?;
                let model: [u8; 4] = b.array()?;
                let color = match &model {
                    b"RGB " => SwatchColor::Rgb([b.f32be()?, b.f32be()?, b.f32be()?]),
                    b"CMYK" => SwatchColor::Cmyk([b.f32be()?, b.f32be()?, b.f32be()?, b.f32be()?]),
                    b"LAB " | b"Lab " => {
                        let l = b.f32be()?;
                        // The standard range of the lightness is 0 to 1.
                        SwatchColor::Lab([if l <= 1.0 { l * 100.0 } else { l }, b.f32be()?, b.f32be()?])
                    }
                    b"Gray" | b"GRAY" => SwatchColor::Gray(b.f32be()?),
                    _ => return Err(format!("The ASE color model {:?} is not known", String::from_utf8_lossy(&model))),
                };
                if !color.is_finite() || p.entries.len() >= MAX_COLORS {
                    return Err(r.damaged());
                }
                let mut s = Swatch::named(name, color);
                s.kind = match b.u16be().unwrap_or(2) {
                    0 => SwatchKind::Global,
                    1 => SwatchKind::Spot,
                    _ => SwatchKind::Normal,
                };
                p.entries.push((group.clone(), s));
            }
            // Other blocks are not colors.
            _ => {}
        }
    }
    Ok(p)
}

fn ase_name(out: &mut Vec<u8>, name: &str) {
    // The length has 16 bits and counts the zero at the end.
    let mut name = name.to_string();
    while utf16_len_z(&name) > u16::MAX as usize {
        name.pop();
    }
    out.u16be(utf16_len_z(&name) as u16);
    out.utf16be_z(&name);
}

/// Writes groups of swatches. A group with an empty name writes its colors without a group.
pub fn write_ase(list: &[(String, Vec<Swatch>)]) -> Vec<u8> {
    let mut blocks: Vec<(u16, Vec<u8>)> = Vec::new();
    for (group, swatches) in list {
        if !group.is_empty() {
            let mut b = Vec::new();
            ase_name(&mut b, group);
            blocks.push((GROUP_START, b));
        }
        for s in swatches {
            let mut b = Vec::new();
            ase_name(&mut b, &s.name);
            match s.color {
                SwatchColor::Rgb(_) | SwatchColor::Hsb(_) => {
                    b.put(b"RGB ");
                    let c = if let SwatchColor::Rgb(c) = s.color { c } else { s.color.to_rgb() };
                    c.iter().for_each(|&v| b.f32be(v));
                }
                SwatchColor::Cmyk(c) => {
                    b.put(b"CMYK");
                    c.iter().for_each(|&v| b.f32be(v));
                }
                SwatchColor::Lab([l, a, bb]) => {
                    b.put(b"LAB ");
                    [l / 100.0, a, bb].iter().for_each(|&v| b.f32be(v));
                }
                SwatchColor::Gray(v) => {
                    b.put(b"Gray");
                    b.f32be(v);
                }
            }
            b.u16be(match s.kind {
                SwatchKind::Global => 0,
                SwatchKind::Spot => 1,
                SwatchKind::Normal => 2,
            });
            blocks.push((COLOR, b));
        }
        if !group.is_empty() {
            blocks.push((GROUP_END, Vec::new()));
        }
    }
    let mut out = b"ASEF".to_vec();
    out.u16be(1);
    out.u16be(0);
    out.u32be(blocks.len() as u32);
    for (kind, body) in blocks {
        out.u16be(kind);
        out.u32be(body.len() as u32);
        out.put(&body);
    }
    out
}

// ---- Text palettes and RIFF ------------------------------------------------------------------

/// Reads the numbers at the start of a line and returns the rest of the line.
fn numbers(line: &str, count: usize) -> Option<(Vec<u8>, &str)> {
    let mut rest = line.trim_start();
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let n = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        out.push(rest[..n].parse::<u16>().ok()?.min(255) as u8);
        rest = rest[n..].trim_start();
    }
    Some((out, rest))
}

pub fn read_gpl(bytes: &[u8]) -> Result<Palette, String> {
    let text = text_file(bytes);
    let mut lines = text.lines();
    if !lines.next().unwrap_or("").trim().starts_with("GIMP Palette") {
        return Err("The file is not a GIMP palette".into());
    }
    let mut p = Palette::default();
    let mut group = String::new();
    let mut channels = 3;
    for line in lines {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("Name:") {
            group = name.trim().to_string();
        } else if let Some(c) = line.strip_prefix("Channels:") {
            channels = if c.trim() == "RGBA" { 4 } else { 3 };
        } else if let Some((c, name)) = numbers(line, channels) {
            if p.entries.len() >= MAX_COLORS {
                return Err("The palette has too many colors".into());
            }
            let name = if name == "Untitled" { "" } else { name };
            p.entries.push((group.clone(), Swatch::named(name.to_string(), SwatchColor::from_rgb8([c[0], c[1], c[2]]))));
        }
    }
    Ok(p)
}

/// A name for one line of a text file.
fn one_line(s: &str) -> String {
    s.split(|c: char| c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

pub fn write_gpl(name: &str, swatches: &[Swatch]) -> Vec<u8> {
    let mut out = format!("GIMP Palette\nName: {}\nColumns: 8\n#\n", one_line(name));
    for s in swatches {
        let [r, g, b] = s.color.to_rgb8();
        out.push_str(&format!("{r:3} {g:3} {b:3}\t{}\n", one_line(&s.name)));
    }
    out.into_bytes()
}

pub fn read_jasc(bytes: &[u8]) -> Result<Palette, String> {
    let text = text_file(bytes);
    let mut lines = text.lines().map(str::trim);
    let damaged = || "The JASC palette is damaged".to_string();
    if lines.next() != Some("JASC-PAL") || lines.next().is_none() {
        return Err(damaged());
    }
    let count: usize = lines.next().and_then(|l| l.parse().ok()).ok_or_else(damaged)?;
    let mut out = Vec::new();
    for line in lines.filter(|l| !l.is_empty()).take(count.min(MAX_COLORS)) {
        let (c, _) = numbers(line, 3).ok_or_else(damaged)?;
        out.push(Swatch::named(String::new(), SwatchColor::from_rgb8([c[0], c[1], c[2]])));
    }
    if out.len() != count {
        return Err(damaged());
    }
    Ok(Palette::flat(out))
}

pub fn write_jasc(colors: &[[u8; 3]]) -> Vec<u8> {
    let mut out = format!("JASC-PAL\r\n0100\r\n{}\r\n", colors.len());
    colors.iter().for_each(|[r, g, b]| out.push_str(&format!("{r} {g} {b}\r\n")));
    out.into_bytes()
}

pub fn read_riff(bytes: &[u8]) -> Result<Palette, String> {
    let mut r = Reader::new(bytes, "PAL");
    r.seek(12)?;
    while r.left() >= 8 {
        let id: [u8; 4] = r.array()?;
        let size = r.u32le()? as usize;
        if &id == b"data" {
            let mut b = Reader::new(r.take(size.min(r.left()))?, "PAL");
            let version = b.u16le()?;
            let count = b.u16le()? as usize;
            if version != 0x300 {
                return Err(b.damaged());
            }
            let colors = b.take(b.fits(count, 4)? * 4)?;
            return Ok(Palette::flat(
                colors.chunks_exact(4).map(|c| Swatch::named(String::new(), SwatchColor::from_rgb8([c[0], c[1], c[2]]))).collect(),
            ));
        }
        // Chunks start at even positions.
        r.skip(size.checked_add(size % 2).ok_or_else(|| r.damaged())?)?;
    }
    Err(r.damaged())
}

pub fn write_riff(colors: &[[u8; 3]]) -> Result<Vec<u8>, String> {
    let count = u16::try_from(colors.len()).map_err(|_| "A PAL file can have at most 65535 colors")?;
    let size = colors.len() as u32 * 4 + 4;
    let mut out = b"RIFF".to_vec();
    out.u32le(size + 12);
    out.put(b"PAL data");
    out.u32le(size);
    out.u16le(0x300);
    out.u16le(count);
    colors.iter().for_each(|[r, g, b]| out.put(&[*r, *g, *b, 0]));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: &str = "A very long name ";

    fn samples() -> Vec<Swatch> {
        let mut v = vec![
            Swatch::new("Red <>&\"'", SwatchColor::Rgb([1.0, 0.0, 0.2])),
            Swatch::new("Orange 🍊", SwatchColor::Hsb([0.1, 0.8, 0.9])),
            Swatch::new("Druckfarbe Grün", SwatchColor::Cmyk([0.9, 0.05, 1.0, 0.1])),
            Swatch::new("Lab", SwatchColor::Lab([53.25, 80.5, -67.25])),
            Swatch::new(LONG.repeat(300), SwatchColor::Gray(0.25)),
        ];
        v[2].kind = SwatchKind::Spot;
        v[3].kind = SwatchKind::Global;
        v
    }

    fn near(a: &SwatchColor, b: &SwatchColor) {
        let (x, y) = (serde_json::to_value(a).unwrap(), serde_json::to_value(b).unwrap());
        assert_eq!(x["space"], y["space"]);
        let list = |v: &serde_json::Value| v["values"].as_array().cloned().unwrap_or_else(|| vec![v["values"].clone()]);
        for (p, q) in list(&x).iter().zip(list(&y)) {
            assert!((p.as_f64().unwrap() - q.as_f64().unwrap()).abs() < 1e-2, "{a:?} {b:?}");
        }
    }

    #[test]
    fn aco_keeps_color_spaces_and_names() {
        let s = samples();
        let file = write_aco(&s).unwrap();
        let p = read("x.aco", &file).unwrap();
        for (a, b) in p.swatches().zip(&s) {
            assert_eq!(a.name, b.name);
            match b.color {
                SwatchColor::Gray(_) => assert_eq!(a.color.to_rgb8(), b.color.to_rgb8()),
                _ => near(&a.color, &b.color),
            }
        }
        // A file with only the section for version 1 has no names.
        let v1 = &file[..4 + s.len() * 10];
        assert_eq!(read("x.aco", v1).unwrap().entries[0].1.name, "#ff0033");
    }

    #[test]
    fn aco_from_the_specification() {
        // Version 1 with pure cyan (0 is full ink), Lab white, 25 % ink as gray, wide CMYK
        // and a color of a color book.
        let mut f = vec![0, 1, 0, 5];
        for v in [[2u16, 0, 65535, 65535, 65535], [7, 10_000, 0, 0, 0], [8, 2500, 0, 0, 0], [9, 0, 10_000, 5000, 0], [3, 12, 0, 0, 0]] {
            v.iter().for_each(|&x| f.u16be(x));
        }
        let p = read_aco(&f).unwrap();
        let c: Vec<_> = p.swatches().map(|s| s.color).collect();
        assert_eq!(
            c,
            [
                SwatchColor::Cmyk([1.0, 0.0, 0.0, 0.0]),
                SwatchColor::Lab([100.0, 0.0, 0.0]),
                SwatchColor::Gray(0.75),
                SwatchColor::Cmyk([0.0, 1.0, 0.5, 0.0])
            ]
        );
        assert_eq!(p.skipped, 1);
        assert_eq!(p.entries[1].1.color.to_rgb8(), [255, 255, 255]);
        // Only book colors: there is nothing to import, so this is an error.
        let mut f = vec![0, 1, 0, 1];
        [3u16, 1, 2, 3, 4].iter().for_each(|&x| f.u16be(x));
        assert!(read("a.aco", &f).is_err_and(|e| e.contains("color book")));
    }

    #[test]
    fn act_has_a_count_and_a_transparent_color() {
        let colors: Vec<[u8; 3]> = (0..17).map(|i| [i * 3, i, 255 - i]).collect();
        let f = write_act(&colors, Some(4)).unwrap();
        assert_eq!(f.len(), 772);
        let p = read("x.act", &f).unwrap();
        assert_eq!(p.swatches().map(|s| s.color.to_rgb8()).collect::<Vec<_>>(), colors);
        assert_eq!(p.transparent, Some(4));
        assert_eq!(read_act(&f[..768]).unwrap().entries.len(), 256);
        assert!(read_act(&f[..767]).is_err());
        assert!(write_act(&[], None).is_err());
        assert!(write_act(&vec![[0; 3]; 257], None).is_err());
    }

    #[test]
    fn ase_keeps_groups_kinds_and_all_models() {
        let s = samples();
        let groups = vec![("Print & <Web>".to_string(), s.clone()), (String::new(), s[..1].to_vec()), ("Empty".to_string(), vec![])];
        let f = write_ase(&groups);
        let p = read("x.ase", &f).unwrap();
        assert_eq!(p.entries.len(), 6);
        assert_eq!((p.entries[0].0.as_str(), p.entries[5].0.as_str()), ("Print & <Web>", ""));
        for (a, b) in p.swatches().zip(&s) {
            assert_eq!((&a.name, a.kind), (&b.name, b.kind));
            match b.color {
                SwatchColor::Hsb(_) => assert_eq!(a.color.to_rgb8(), b.color.to_rgb8()),
                _ => near(&a.color, &b.color),
            }
        }
        // A file by hand: one CMYK spot color without a group.
        let mut h = b"ASEF\0\x01\0\0\0\0\0\x01\0\x01\0\0\0\x1e".to_vec();
        h.u16be(2);
        h.utf16be_z("K");
        h.put(b"CMYK");
        [0.0, 0.5, 1.0, 0.25].iter().for_each(|&v| h.f32be(v));
        h.u16be(1);
        // The block length is the exact size of the body: 2 + 4 + 4 + 16 + 2.
        h[15..18].copy_from_slice(&[0, 0, 28]);
        let p = read_ase(&h).unwrap();
        assert_eq!(p.entries[0].1, Swatch { name: "K".into(), color: SwatchColor::Cmyk([0.0, 0.5, 1.0, 0.25]), kind: SwatchKind::Spot });
    }

    #[test]
    fn text_palettes_and_riff() {
        let s = samples();
        let f = write_gpl("My\nPalette", &s);
        let p = read("x.gpl", &f).unwrap();
        assert_eq!(p.entries[0].0, "My Palette");
        for (a, b) in p.swatches().zip(&s) {
            assert_eq!((a.name.trim(), a.color.to_rgb8()), (b.name.trim(), b.color.to_rgb8()));
        }
        let by_hand = b"GIMP Palette\r\n#comment\r\n  0   0   0 Black\r\n255 255 255\r\nbad line\r\n300 1 2\tToo large\r\n";
        let p = read("x.gpl", by_hand).unwrap();
        let v: Vec<_> = p.swatches().map(|s| (s.name.as_str(), s.color.to_rgb8())).collect();
        assert_eq!(v, [("Black", [0; 3]), ("#ffffff", [255; 3]), ("Too large", [255, 1, 2])]);

        let colors: Vec<[u8; 3]> = vec![[1, 2, 3], [255, 0, 128]];
        for f in [write_jasc(&colors), write_riff(&colors).unwrap()] {
            assert_eq!(read("x.pal", &f).unwrap().swatches().map(|s| s.color.to_rgb8()).collect::<Vec<_>>(), colors);
        }
        assert!(read("x.gpl", b"GIMP Palette\nName: empty\n").is_err());
        assert!(read("x.txt", b"hello").is_err());
        assert!(read("x.aco", b"").is_err());
    }

    #[test]
    fn damaged_palettes_give_errors_and_no_panic() {
        let s = samples()[..3].to_vec();
        let colors = [[1, 2, 3], [4, 5, 6]];
        let files = [
            ("a.aco", write_aco(&s).unwrap()),
            ("a.ase", write_ase(&[("G".into(), s.clone())])),
            ("a.gpl", write_gpl("n", &s)),
            ("a.pal", write_riff(&colors).unwrap()),
            ("b.pal", write_jasc(&colors)),
            ("a.act", write_act(&colors, None).unwrap()),
        ];
        for (name, f) in files {
            for n in 0..f.len() {
                let _ = read(name, &f[..n]);
                for v in [0, 1, 0x7f, 0xff] {
                    let mut b = f.clone();
                    b[n] = v;
                    let _ = read(name, &b);
                }
            }
            if name.ends_with("ase") {
                assert!((0..f.len() - 6).all(|n| read(name, &f[..n]).is_err()));
            }
        }
        // A very large count must not allocate memory.
        assert!(read_ase(b"ASEF\0\x01\0\0\xff\xff\xff\xff\0\x01").is_err());
        assert!(read_aco(&[0, 2, 0xff, 0xff, 0, 0]).is_err());
    }
}
