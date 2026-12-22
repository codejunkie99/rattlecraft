//! Metadata of image files: EXIF, XMP and IPTC.
//!
//! The reader keeps the text, camera and position data and leaves out what an edit makes
//! wrong: the small preview picture and the private notes of the camera maker, whose
//! positions in the file change.

use super::bytes::{Put, Reader, text};
use super::png;
use super::xml::{self, Element, Node};

const MAX_ENTRIES: usize = 4096;
const MAX_VALUE: usize = 16 << 20;
/// The largest body of one JPEG segment.
const MAX_SEGMENT: usize = 65_533;

const DC: &str = "http://purl.org/dc/elements/1.1/";
const XMP: &str = "http://ns.adobe.com/xap/1.0/";
const EXIF_NS: &str = "http://ns.adobe.com/exif/1.0/";
const TIFF_NS: &str = "http://ns.adobe.com/tiff/1.0/";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// One value of an EXIF directory. The numbers in `data` are big-endian.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub tag: u16,
    pub kind: u16,
    pub count: u32,
    pub data: Vec<u8>,
}

impl Entry {
    fn ascii(tag: u16, s: &str) -> Self {
        let mut data: Vec<u8> = s.bytes().filter(|b| *b != 0).collect();
        data.push(0);
        Self { tag, kind: 2, count: data.len() as u32, data }
    }

    fn short(tag: u16, v: u16) -> Self {
        Self { tag, kind: 3, count: 1, data: v.to_be_bytes().to_vec() }
    }

    fn long(tag: u16, v: u32) -> Self {
        Self { tag, kind: 4, count: 1, data: v.to_be_bytes().to_vec() }
    }

    fn rational(tag: u16, n: u32, d: u32) -> Self {
        Self { tag, kind: 5, count: 1, data: [n.to_be_bytes(), d.to_be_bytes()].concat() }
    }

    fn text(&self) -> String {
        text(&self.data).trim_end_matches('\0').trim().to_string()
    }

    /// The numbers of the entry.
    pub fn numbers(&self) -> Vec<f64> {
        let word = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        let d = &self.data;
        match self.kind {
            1 | 7 => d.iter().map(|v| *v as f64).collect(),
            3 => d.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]]) as f64).collect(),
            4 => d.chunks_exact(4).map(|b| word(b) as f64).collect(),
            9 => d.chunks_exact(4).map(|b| word(b) as i32 as f64).collect(),
            5 => d.chunks_exact(8).map(|b| word(b) as f64 / word(&b[4..]).max(1) as f64).collect(),
            10 => d
                .chunks_exact(8)
                .map(|b| {
                    let q = word(&b[4..]) as i32;
                    word(b) as i32 as f64 / if q == 0 { 1.0 } else { q as f64 }
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn number(&self) -> Option<f64> {
        self.numbers().first().copied()
    }
}

/// The size of one number of a type and the number of bytes that a byte order change moves.
fn type_size(kind: u16) -> Option<(usize, usize)> {
    Some(match kind {
        1 | 2 | 6 | 7 => (1, 1),
        3 | 8 => (2, 2),
        4 | 9 | 11 => (4, 4),
        5 | 10 => (8, 4),
        12 => (8, 8),
        _ => return None,
    })
}

fn swap(kind: u16, data: &mut [u8]) {
    if let Some((_, unit)) = type_size(kind) {
        if unit > 1 {
            data.chunks_exact_mut(unit).for_each(|c| c.reverse());
        }
    }
}

/// The directories of an EXIF block.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Exif {
    pub image: Vec<Entry>,
    pub photo: Vec<Entry>,
    pub gps: Vec<Entry>,
    pub interop: Vec<Entry>,
}

/// Tags of the first directory that describe the picture. The other tags describe how the
/// source file stores its pixels.
const IMAGE_TAGS: &[u16] = &[
    0x010E, 0x010F, 0x0110, 0x0112, 0x011A, 0x011B, 0x0128, 0x0131, 0x0132, 0x013B, 0x013C, 0x4746, 0x4749, 0x8298, 0x9C9B, 0x9C9C, 0x9C9D, 0x9C9E,
    0x9C9F,
];
const MAKER_NOTE: u16 = 0x927C;

struct Tiff<'a> {
    bytes: &'a [u8],
    little: bool,
}

impl<'a> Tiff<'a> {
    /// Reads the header. Returns the position of the first directory too.
    fn new(bytes: &'a [u8]) -> Option<(Self, u32)> {
        let little = if bytes.starts_with(b"II*\0") {
            true
        } else if bytes.starts_with(b"MM\0*") {
            false
        } else {
            return None;
        };
        let t = Self { bytes, little };
        let first = t.u32(4)?;
        Some((t, first))
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let b: [u8; 2] = self.bytes.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b: [u8; 4] = self.bytes.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    }

    /// The places of the 12-byte entries of a directory.
    fn places(&self, at: u32) -> Vec<usize> {
        let at = at as usize;
        let n = self.u16(at).unwrap_or(0) as usize;
        (0..n.min(MAX_ENTRIES)).map(|i| at + 2 + i * 12).take_while(|p| p + 12 <= self.bytes.len()).collect()
    }

    fn entry(&self, p: usize) -> Option<Entry> {
        let (tag, kind, count) = (self.u16(p)?, self.u16(p + 2)?, self.u32(p + 4)?);
        let size = type_size(kind)?.0.checked_mul(count as usize)?;
        if size > MAX_VALUE {
            return None;
        }
        let from = if size <= 4 { p + 8 } else { self.u32(p + 8)? as usize };
        let mut data = self.bytes.get(from..from.checked_add(size)?)?.to_vec();
        if self.little {
            swap(kind, &mut data);
        }
        Some(Entry { tag, kind, count, data })
    }

    /// Reads a directory. Entries that are damaged are left out, because one bad value must
    /// not remove the good ones.
    fn directory(&self, at: u32, budget: &mut usize) -> Vec<Entry> {
        let mut out: Vec<Entry> = Vec::new();
        for e in self.places(at).into_iter().filter_map(|p| self.entry(p)) {
            if e.data.len() > *budget {
                break;
            }
            *budget -= e.data.len();
            if !out.iter().any(|o| o.tag == e.tag) {
                out.push(e);
            }
        }
        out
    }
}

/// Writes a directory for the position `at` of the file.
fn directory_bytes(entries: &[Entry], at: u32, little: bool) -> Vec<u8> {
    let mut list: Vec<&Entry> = entries.iter().collect();
    list.sort_by_key(|e| e.tag);
    let head = 2 + 12 * list.len() + 4;
    let mut out: Vec<u8> = Vec::new();
    let mut body: Vec<u8> = Vec::new();
    let put16 = |out: &mut Vec<u8>, v: u16| if little { out.u16le(v) } else { out.u16be(v) };
    let put32 = |out: &mut Vec<u8>, v: u32| if little { out.u32le(v) } else { out.u32be(v) };
    put16(&mut out, list.len() as u16);
    for e in list {
        put16(&mut out, e.tag);
        put16(&mut out, e.kind);
        put32(&mut out, e.count);
        let mut data = e.data.clone();
        if little {
            swap(e.kind, &mut data);
        }
        if data.len() <= 4 {
            data.resize(4, 0);
            out.extend_from_slice(&data);
        } else {
            put32(&mut out, at + (head + body.len()) as u32);
            body.extend_from_slice(&data);
            if body.len() % 2 == 1 {
                body.push(0);
            }
        }
    }
    put32(&mut out, 0);
    out.extend_from_slice(&body);
    out
}

impl Exif {
    /// Orientation and resolution alone do not count, because the pixels and the header of a
    /// file hold them after the file is open.
    pub fn is_empty(&self) -> bool {
        self.image.iter().all(|e| matches!(e.tag, 0x0112 | 0x011A | 0x011B | 0x0128)) && self.photo.is_empty() && self.gps.is_empty()
    }

    /// Reads a TIFF structure, which is also the content of an EXIF block.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let (t, first) = Tiff::new(bytes)?;
        let mut budget = MAX_VALUE;
        let root = t.directory(first, &mut budget);
        let sub = |list: &[Entry], tag: u16| -> Option<u32> { list.iter().find(|e| e.tag == tag)?.number().map(|v| v as u32) };
        let mut out = Self::default();
        if let Some(at) = sub(&root, 0x8769) {
            out.photo = t.directory(at, &mut budget);
        }
        if let Some(at) = sub(&root, 0x8825) {
            out.gps = t.directory(at, &mut budget);
        }
        if let Some(at) = sub(&out.photo, 0xA005) {
            out.interop = t.directory(at, &mut budget);
        }
        out.photo.retain(|e| e.tag != MAKER_NOTE && e.tag != 0xA005);
        out.image = root.into_iter().filter(|e| IMAGE_TAGS.contains(&e.tag)).collect();
        Some(out)
    }

    fn get(&self, tag: u16) -> Option<&Entry> {
        self.image.iter().find(|e| e.tag == tag)
    }

    pub fn orientation(&self) -> u16 {
        self.get(0x0112).and_then(Entry::number).map_or(1, |v| v as u16)
    }

    pub fn set(&mut self, e: Entry) {
        self.image.retain(|o| o.tag != e.tag);
        self.image.push(e);
    }

    pub fn set_upright(&mut self) {
        if self.get(0x0112).is_some() {
            self.set(Entry::short(0x0112, 1));
        }
    }

    fn set_text(&mut self, tag: u16, value: &str) {
        self.image.retain(|o| o.tag != tag);
        if !value.is_empty() {
            self.image.push(Entry::ascii(tag, value));
        }
    }

    /// The pixels in an inch.
    pub fn resolution(&self) -> Option<f64> {
        let v = self.get(0x011A)?.number()?;
        let unit = self.get(0x0128).and_then(Entry::number).unwrap_or(2.0) as u16;
        match unit {
            2 => Some(v),
            3 => Some(v * 2.54),
            _ => None,
        }
    }

    /// The sub-directories for a block that starts at `at`. Returns the pointers for the
    /// first directory and the bytes.
    fn sub_directories(&self, at: u32, little: bool) -> (Vec<Entry>, Vec<u8>) {
        let mut pointers: Vec<Entry> = Vec::new();
        let mut out: Vec<u8> = Vec::new();
        let mut photo = self.photo.clone();
        if !self.interop.is_empty() {
            photo.push(Entry::long(0xA005, at));
            out = directory_bytes(&self.interop, at, little);
        }
        if !photo.is_empty() {
            let here = at + out.len() as u32;
            pointers.push(Entry::long(0x8769, here));
            out.extend(directory_bytes(&photo, here, little));
        }
        if !self.gps.is_empty() {
            let here = at + out.len() as u32;
            pointers.push(Entry::long(0x8825, here));
            out.extend(directory_bytes(&self.gps, here, little));
        }
        (pointers, out)
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let first = |pointers: Vec<Entry>| {
            let mut all = self.image.clone();
            all.extend(pointers);
            directory_bytes(&all, 8, false)
        };
        // The size of the first directory does not depend on the values of the pointers.
        let size = first(self.sub_directories(0, false).0).len() as u32;
        let (pointers, subs) = self.sub_directories(8 + size, false);
        let mut out = b"MM\0*\0\0\0\x08".to_vec();
        out.extend(first(pointers));
        out.extend(subs);
        out
    }

    /// Latitude and longitude in degrees and the height in meters.
    pub fn position(&self) -> Option<(f64, f64, Option<f64>)> {
        let find = |tag: u16| self.gps.iter().find(|e| e.tag == tag);
        let angle = |value: u16, side: u16, negative: &str| -> Option<f64> {
            let v = find(value)?.numbers();
            let part = |i: usize| v.get(i).copied().unwrap_or(0.0);
            let deg = v.first().copied()? + part(1) / 60.0 + part(2) / 3600.0;
            Some(if find(side)?.text().eq_ignore_ascii_case(negative) { -deg } else { deg })
        };
        let below = find(5).and_then(Entry::number) == Some(1.0);
        let height = find(6).and_then(Entry::number).map(|h| if below { -h } else { h });
        Some((angle(2, 1, "S")?, angle(4, 3, "W")?, height))
    }

    /// Camera values with readable names.
    pub fn camera(&self) -> Vec<(&'static str, String)> {
        let num = |v: f64| super::gradients::round(v, 2).to_string();
        let mut out: Vec<(&'static str, String)> = Vec::new();
        for (tag, name) in [(0x010F, "make"), (0x0110, "model"), (0x0131, "software"), (0x0132, "dateTime")] {
            if let Some(e) = self.get(tag) {
                out.push((name, e.text()));
            }
        }
        for e in &self.photo {
            let item = match (e.tag, e.number()) {
                (0x829A, Some(v)) if v > 0.0 && v < 0.5 => ("exposureTime", format!("1/{} s", (1.0 / v).round())),
                (0x829A, Some(v)) => ("exposureTime", format!("{} s", num(v))),
                (0x829D, Some(v)) => ("aperture", format!("f/{}", num(v))),
                (0x8827, Some(v)) => ("iso", num(v)),
                (0x920A, Some(v)) => ("focalLength", format!("{} mm", num(v))),
                (0xA405, Some(v)) => ("focalLength35mm", format!("{} mm", num(v))),
                (0x9204, Some(v)) => ("exposureBias", format!("{} EV", num(v))),
                (0x9003, _) => ("dateTaken", e.text()),
                (0xA434, _) => ("lens", e.text()),
                _ => continue,
            };
            out.push(item);
        }
        out
    }
}

/// The text that a person edits in the File Info dialog.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Info {
    pub title: String,
    /// Authors with `;` between them.
    pub author: String,
    pub copyright: String,
    pub description: String,
    pub keywords: Vec<String>,
    /// 0 to 5 stars, or -1 for a rejected picture.
    pub rating: i32,
}

/// One data set of an IPTC block: record, number and bytes.
pub type DataSet = (u8, u8, Vec<u8>);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    pub exif: Exif,
    pub xmp: Option<Element>,
    pub iptc: Vec<DataSet>,
}

fn next_data_set(r: &mut Reader) -> Result<Option<DataSet>, String> {
    // Some programs add zeros at the end.
    if r.left() < 5 || r.u8()? != 0x1C {
        return Ok(None);
    }
    let (record, number, n) = (r.u8()?, r.u8()?, r.u16be()? as usize);
    let size = if n & 0x8000 != 0 { r.take(n & 0x7FFF)?.iter().fold(0usize, |v, b| v.saturating_mul(256).saturating_add(*b as usize)) } else { n };
    Ok(Some((record, number, r.take(size)?.to_vec())))
}

pub fn read_iptc(bytes: &[u8]) -> Vec<DataSet> {
    let mut r = Reader::new(bytes, "IPTC");
    let mut out = Vec::new();
    while let Ok(Some(d)) = next_data_set(&mut r) {
        if out.len() == MAX_ENTRIES {
            break;
        }
        out.push(d);
    }
    out
}

pub fn write_iptc(sets: &[DataSet]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    for (record, number, data) in sets {
        out.extend_from_slice(&[0x1C, *record, *number]);
        if data.len() < 0x8000 {
            out.u16be(data.len() as u16);
        } else {
            out.u16be(0x8004);
            out.u32be(data.len() as u32);
        }
        out.extend_from_slice(data);
    }
    out
}

/// Finds the IPTC block in a list of Photoshop image resources.
fn iptc_resource(bytes: &[u8]) -> Option<&[u8]> {
    let mut r = Reader::new(bytes, "resource");
    while r.left() >= 12 {
        if !r.take(4).ok()?.starts_with(b"8BIM") {
            return None;
        }
        let id = r.u16be().ok()?;
        let name = r.u8().ok()? as usize;
        r.skip(name + (name + 1) % 2).ok()?;
        let size = r.u32be().ok()? as usize;
        let data = r.take(size).ok()?;
        if id == 0x0404 {
            return Some(data);
        }
        r.skip(size % 2).ok()?;
    }
    None
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// The prefixes of a document for a namespace.
fn prefixes(root: &Element, uri: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut todo = vec![root];
    while let Some(e) = todo.pop() {
        for (k, v) in &e.attrs {
            if let Some(p) = k.strip_prefix("xmlns:") {
                if v.as_str() == uri && !out.iter().any(|o| o == p) {
                    out.push(p.to_string());
                }
            }
        }
        todo.extend(e.elements());
    }
    out
}

/// Collects each `rdf:Description`.
fn descriptions<'a>(e: &'a Element, out: &mut Vec<&'a Element>) {
    if local(&e.name) == "Description" {
        out.push(e);
        return;
    }
    for c in e.elements() {
        descriptions(c, out);
    }
}

/// Reads the values of a property: the text, the items of a list, or an attribute.
fn property(root: &Element, uri: &str, name: &str) -> Vec<String> {
    let names: Vec<String> = prefixes(root, uri).iter().map(|p| format!("{p}:{name}")).collect();
    let mut list = Vec::new();
    descriptions(root, &mut list);
    for d in list {
        if let Some(a) = d.attrs.iter().find(|a| names.contains(&a.0)) {
            return vec![a.1.clone()];
        }
        let Some(p) = d.elements().find(|e| names.contains(&e.name)) else { continue };
        let mut items: Vec<String> = Vec::new();
        for l in p.elements() {
            items.extend(l.elements().filter(|e| local(&e.name) == "li").map(|e| e.text().trim().to_string()));
        }
        if items.is_empty() {
            items.push(p.text().trim().to_string());
        }
        return items;
    }
    Vec::new()
}

/// Removes all properties for which `unwanted` returns true.
fn remove_properties(e: &mut Element, unwanted: &dyn Fn(&str) -> bool) {
    if local(&e.name) == "Description" {
        e.attrs.retain(|a| !unwanted(&a.0));
        e.children.retain(|c| match c {
            Node::Element(c) => !unwanted(&c.name),
            _ => true,
        });
        return;
    }
    for c in e.elements_mut() {
        remove_properties(c, unwanted);
    }
}

/// Text with at most `max` bytes that ends at the end of a character.
fn limited(s: &str, max: usize) -> Vec<u8> {
    let mut n = s.len().min(max);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    s.as_bytes()[..n].to_vec()
}

fn is_webp(bytes: &[u8]) -> bool {
    bytes.starts_with(b"RIFF") && bytes.get(8..12).is_some_and(|b| b == b"WEBP")
}

impl Metadata {
    pub fn is_empty(&self) -> bool {
        self.exif.is_empty() && self.xmp.is_none() && self.iptc.is_empty()
    }

    /// Reads the metadata of a JPEG, PNG, WebP or TIFF file. Damaged blocks are left out.
    pub fn read(bytes: &[u8]) -> Self {
        let mut out = Self::default();
        if bytes.starts_with(&[0xFF, 0xD8]) {
            for (marker, body) in jpeg_segments(bytes) {
                if marker == 0xE1 {
                    if let Some(b) = body.strip_prefix(b"Exif\0\0") {
                        out.exif = Exif::parse(b).unwrap_or_default();
                    } else if let Some(b) = body.strip_prefix(b"http://ns.adobe.com/xap/1.0/\0") {
                        out.xmp = xml::parse(b).ok();
                    }
                } else if marker == 0xED {
                    if let Some(b) = body.strip_prefix(b"Photoshop 3.0\0") {
                        out.iptc = iptc_resource(b).map(read_iptc).unwrap_or_default();
                    }
                }
            }
        } else if bytes.starts_with(&png::SIGNATURE) {
            for (kind, body) in png_chunks(bytes) {
                if kind == b"eXIf" {
                    out.exif = Exif::parse(body).unwrap_or_default();
                } else if kind == b"iTXt" {
                    // Keyword, compression flag and method, language, translated keyword, text.
                    if let Some(rest) = body.strip_prefix(b"XML:com.adobe.xmp\0\0\0") {
                        out.xmp = rest.splitn(3, |b| *b == 0).nth(2).and_then(|b| xml::parse(b).ok());
                    }
                }
            }
        } else if is_webp(bytes) {
            for (kind, body) in webp_chunks(bytes) {
                if kind == b"EXIF" {
                    out.exif = Exif::parse(body.strip_prefix(b"Exif\0\0").unwrap_or(body)).unwrap_or_default();
                } else if kind == b"XMP " {
                    out.xmp = xml::parse(body).ok();
                }
            }
        } else if let Some((t, first)) = Tiff::new(bytes) {
            out.exif = Exif::parse(bytes).unwrap_or_default();
            let mut budget = 4 * MAX_VALUE;
            for e in t.directory(first, &mut budget) {
                if e.tag == 700 {
                    out.xmp = xml::parse(&e.data).ok();
                } else if e.tag == 33_723 {
                    // Some programs store the bytes as numbers with 4 bytes.
                    let mut d = e.data.clone();
                    if e.kind == 4 && t.little {
                        swap(4, &mut d);
                    }
                    out.iptc = read_iptc(&d);
                }
            }
        }
        out
    }

    pub fn info(&self) -> Info {
        let utf8 = self.iptc.iter().any(|d| d.0 == 1 && d.1 == 90);
        let find = |name: &str, number: u8, tag: u16| -> Vec<String> {
            let from_xmp = self.xmp.as_ref().map(|x| property(x, DC, name)).unwrap_or_default();
            let from_iptc: Vec<String> = self
                .iptc
                .iter()
                .filter(|d| d.0 == 2 && d.1 == number)
                .map(|d| if utf8 { String::from_utf8_lossy(&d.2).trim().to_string() } else { text(&d.2).trim().to_string() })
                .collect();
            let from_exif: Vec<String> = self.exif.get(tag).map(Entry::text).into_iter().collect();
            [from_xmp, from_iptc, from_exif].into_iter().find(|v| v.iter().any(|s| !s.is_empty())).unwrap_or_default()
        };
        let first = |v: Vec<String>| v.into_iter().next().unwrap_or_default();
        let stars = self.xmp.as_ref().and_then(|x| property(x, XMP, "Rating").first().and_then(|v| v.parse::<f64>().ok()));
        let stars = stars.or_else(|| self.exif.get(0x4746).and_then(Entry::number));
        Info {
            title: first(find("title", 5, 0)),
            author: find("creator", 80, 0x013B).join("; "),
            copyright: first(find("rights", 116, 0x8298)),
            description: first(find("description", 120, 0x010E)),
            keywords: find("subject", 25, 0).into_iter().filter(|k| !k.is_empty()).collect(),
            rating: stars.map_or(0, |v| (v as i32).clamp(-1, 5)),
        }
    }

    /// Writes the texts into all three blocks, so that each program finds the same values.
    pub fn set_info(&mut self, info: &Info) {
        self.exif.set_text(0x010E, &info.description);
        self.exif.set_text(0x013B, &info.author);
        self.exif.set_text(0x8298, &info.copyright);
        self.exif.image.retain(|e| !matches!(e.tag, 0x4746 | 0x4749 | 0x9C9B..=0x9C9F));
        if info.rating > 0 {
            self.exif.set(Entry::short(0x4746, info.rating as u16));
        }
        let authors: Vec<&str> = info.author.split(';').map(str::trim).filter(|a| !a.is_empty()).collect();
        self.set_iptc(info, &authors);
        self.set_xmp(info, &authors);
    }

    fn set_iptc(&mut self, info: &Info, authors: &[&str]) {
        let utf8 = self.iptc.iter().any(|d| d.0 == 1 && d.1 == 90);
        self.iptc.retain(|d| d.0 == 2 && !matches!(d.1, 0 | 5 | 25 | 80 | 116 | 120));
        if !utf8 {
            // The new block says that all texts are UTF-8. Numbers from 200 hold no text.
            for d in self.iptc.iter_mut().filter(|d| d.1 < 200) {
                d.2 = text(&d.2).into_bytes();
            }
        }
        let mut sets: Vec<DataSet> = vec![(1, 90, b"\x1b%G".to_vec()), (2, 0, vec![0, 4])];
        // The limits come from the IPTC standard.
        if !info.title.is_empty() {
            sets.push((2, 5, limited(&info.title, 64)));
        }
        if !info.copyright.is_empty() {
            sets.push((2, 116, limited(&info.copyright, 128)));
        }
        if !info.description.is_empty() {
            sets.push((2, 120, limited(&info.description, 2000)));
        }
        for a in authors {
            sets.push((2, 80, limited(a, 32)));
        }
        for k in &info.keywords {
            sets.push((2, 25, limited(k, 64)));
        }
        sets.append(&mut self.iptc);
        sets.sort_by_key(|d| (d.0, d.1));
        self.iptc = if sets.len() > 2 { sets } else { Vec::new() };
    }

    fn set_xmp(&mut self, info: &Info, authors: &[&str]) {
        fn list(d: &mut Element, name: &str, kind: &str, items: &[&str]) {
            if items.iter().all(|i| i.is_empty()) {
                return;
            }
            let mut l = Element::new(kind);
            for i in items {
                let mut li = Element::new("rdf:li").with_text(*i);
                if kind == "rdf:Alt" {
                    li = li.with("xml:lang", "x-default");
                }
                l.children.push(Node::Element(li));
            }
            let mut p = Element::new(name);
            p.children.push(Node::Element(l));
            d.children.push(Node::Element(p));
        }
        let keywords: Vec<&str> = info.keywords.iter().map(String::as_str).collect();
        let mut d = Element::new("rdf:Description").with("rdf:about", "").with("xmlns:dc", DC).with("xmlns:xmp", XMP);
        list(&mut d, "dc:title", "rdf:Alt", &[info.title.as_str()]);
        list(&mut d, "dc:creator", "rdf:Seq", authors);
        list(&mut d, "dc:rights", "rdf:Alt", &[info.copyright.as_str()]);
        list(&mut d, "dc:description", "rdf:Alt", &[info.description.as_str()]);
        list(&mut d, "dc:subject", "rdf:Bag", &keywords);
        if info.rating != 0 {
            d.children.push(Node::Element(Element::new("xmp:Rating").with_text(info.rating.to_string())));
        }
        let mut root = match self.xmp.take() {
            Some(x) if has_rdf(&x) => x,
            _ => {
                let mut r = Element::new("x:xmpmeta").with("xmlns:x", "adobe:ns:meta/");
                r.children.push(Node::Element(Element::new("rdf:RDF").with("xmlns:rdf", RDF)));
                r
            }
        };
        let mut old: Vec<String> = Vec::new();
        for p in prefixes(&root, DC) {
            old.extend(["title", "creator", "rights", "description", "subject"].iter().map(|n| format!("{p}:{n}")));
        }
        old.extend(prefixes(&root, XMP).iter().map(|p| format!("{p}:Rating")));
        remove_properties(&mut root, &|k: &str| old.iter().any(|o| o == k));
        if !d.children.is_empty() {
            add_to_rdf(&mut root, d);
        } else if !has_content(&root) {
            return;
        }
        self.xmp = Some(root);
    }

    /// Removes the position from the EXIF and XMP blocks.
    pub fn remove_gps(&mut self) {
        self.exif.gps.clear();
        if let Some(x) = self.xmp.as_mut() {
            let own = prefixes(x, EXIF_NS);
            remove_properties(x, &|k: &str| k.split_once(':').is_some_and(|(p, n)| n.starts_with("GPS") && own.iter().any(|o| o == p)));
        }
    }

    /// Corrects the values that describe the pixels, after an edit of the picture.
    pub fn set_picture(&mut self, w: u32, h: u32, ppi: u32) {
        if !self.exif.is_empty() {
            self.exif.set(Entry::short(0x0112, 1));
            self.exif.set(Entry::rational(0x011A, ppi, 1));
            self.exif.set(Entry::rational(0x011B, ppi, 1));
            self.exif.set(Entry::short(0x0128, 2));
            for e in self.exif.photo.iter_mut() {
                match e.tag {
                    0xA002 => *e = Entry::long(0xA002, w),
                    0xA003 => *e = Entry::long(0xA003, h),
                    _ => {}
                }
            }
        }
        if let Some(x) = self.xmp.as_mut() {
            let (tiff, exif) = (prefixes(x, TIFF_NS), prefixes(x, EXIF_NS));
            const PIXELS: [&str; 6] = ["Orientation", "XResolution", "YResolution", "ResolutionUnit", "ImageWidth", "ImageLength"];
            remove_properties(x, &|k: &str| {
                k.split_once(':').is_some_and(|(p, n)| {
                    (tiff.iter().any(|o| o == p) && PIXELS.contains(&n))
                        || (exif.iter().any(|o| o == p) && (n == "PixelXDimension" || n == "PixelYDimension"))
                })
            });
        }
    }

    pub fn xmp_bytes(&self) -> Option<Vec<u8>> {
        let x = self.xmp.as_ref()?;
        let mut out = String::from("<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n");
        x.write(&mut out, None);
        out.push_str("\n<?xpacket end=\"w\"?>");
        Some(out.into_bytes())
    }

    /// Adds the metadata to an encoded file and keeps all other blocks of it. A file of
    /// another format stays the same.
    pub fn embed(&self, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
        if self.is_empty() {
            return Ok(bytes);
        }
        let exif = if self.exif.is_empty() { None } else { Some(self.exif.to_bytes()) };
        let iptc = if self.iptc.is_empty() { None } else { Some(write_iptc(&self.iptc)) };
        let xmp = self.xmp_bytes();
        if bytes.starts_with(&[0xFF, 0xD8]) {
            embed_jpeg(&bytes, exif, xmp, iptc)
        } else if bytes.starts_with(&png::SIGNATURE) {
            // The header is always the first chunk. It ends 33 bytes after the start.
            let (head, rest) = bytes.split_at_checked(33).ok_or("The PNG file is damaged")?;
            let mut out = head.to_vec();
            if let Some(e) = exif {
                png::chunk(&mut out, b"eXIf", &e);
            }
            if let Some(x) = xmp {
                let mut body = b"XML:com.adobe.xmp\0\0\0\0\0".to_vec();
                body.extend_from_slice(&x);
                png::chunk(&mut out, b"iTXt", &body);
            }
            out.extend_from_slice(rest);
            Ok(out)
        } else if is_webp(&bytes) {
            embed_webp(&bytes, exif, xmp)
        } else {
            Ok(self.embed_tiff(bytes, xmp, iptc))
        }
    }

    /// Writes a new first directory at the end of a TIFF file, so that no data moves.
    fn embed_tiff(&self, mut bytes: Vec<u8>, xmp: Option<Vec<u8>>, iptc: Option<Vec<u8>>) -> Vec<u8> {
        let Some((little, first)) = Tiff::new(&bytes).map(|(t, first)| (t.little, first)) else { return bytes };
        let mut add: Vec<Entry> = self.exif.image.iter().filter(|e| !matches!(e.tag, 0x0112 | 0x011A | 0x011B | 0x0128)).cloned().collect();
        if let Some(x) = xmp {
            add.push(Entry { tag: 700, kind: 1, count: x.len() as u32, data: x });
        }
        if let Some(x) = iptc {
            add.push(Entry { tag: 33_723, kind: 7, count: x.len() as u32, data: x });
        }
        if bytes.len() % 2 == 1 {
            bytes.push(0);
        }
        let (pointers, subs) = self.exif.sub_directories(bytes.len() as u32, little);
        add.extend(pointers);
        // The old entries keep their value fields, because their data stays in its place.
        let mut rows: Vec<(u16, [u8; 12])> = Vec::new();
        let following;
        {
            let t = Tiff { bytes: &bytes, little };
            let places = t.places(first);
            following = t.u32(places.last().map_or(first as usize + 2, |p| p + 12)).unwrap_or(0);
            for p in places {
                let Some(tag) = t.u16(p) else { continue };
                if tag == 0x8769 || tag == 0x8825 || add.iter().any(|e| e.tag == tag) {
                    continue;
                }
                let mut row = [0u8; 12];
                row.copy_from_slice(&bytes[p..p + 12]);
                rows.push((tag, row));
            }
        }
        let start = bytes.len() + subs.len();
        // `made` has its own count and end. Take its entries and its data, and leave room for
        // the old entries in front of the data.
        let made = directory_bytes(&add, (start + 12 * rows.len()) as u32, little);
        let own = 2 + 12 * add.len();
        for c in made[2..own].chunks_exact(12) {
            let tag = if little { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) };
            let mut row = [0u8; 12];
            row.copy_from_slice(c);
            rows.push((tag, row));
        }
        rows.sort_by_key(|r| r.0);
        bytes.extend_from_slice(&subs);
        if little {
            bytes.u16le(rows.len() as u16)
        } else {
            bytes.u16be(rows.len() as u16)
        }
        for r in &rows {
            bytes.extend_from_slice(&r.1);
        }
        if little {
            bytes.u32le(following)
        } else {
            bytes.u32be(following)
        }
        bytes.extend_from_slice(&made[own + 4..]);
        let start = start as u32;
        bytes[4..8].copy_from_slice(&if little { start.to_le_bytes() } else { start.to_be_bytes() });
        bytes
    }
}

fn has_rdf(e: &Element) -> bool {
    e.name == "rdf:RDF" || e.elements().any(has_rdf)
}

fn add_to_rdf(e: &mut Element, d: Element) {
    if e.name == "rdf:RDF" {
        e.children.push(Node::Element(d));
        return;
    }
    for c in e.elements_mut() {
        if has_rdf(c) {
            add_to_rdf(c, d);
            return;
        }
    }
}

fn has_content(root: &Element) -> bool {
    let mut list = Vec::new();
    descriptions(root, &mut list);
    list.iter().any(|d| d.elements().next().is_some() || d.attrs.iter().any(|a| !a.0.starts_with("xmlns") && local(&a.0) != "about"))
}

/// The segments of a JPEG file before the pixels: marker and body.
fn jpeg_segments(bytes: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = Vec::new();
    let mut at = 2usize;
    while let Some(head) = bytes.get(at..at + 2) {
        if head[0] != 0xFF {
            break;
        }
        match head[1] {
            0xFF => at += 1,
            0xDA | 0xD9 => break,
            0x01 | 0xD0..=0xD7 => at += 2,
            marker => {
                let Some(b) = bytes.get(at + 2..at + 4) else { break };
                let n = u16::from_be_bytes([b[0], b[1]]) as usize;
                let Some(body) = bytes.get(at + 4..at + 2 + n) else { break };
                out.push((marker, body));
                at += 2 + n;
            }
        }
    }
    out
}

fn embed_jpeg(bytes: &[u8], exif: Option<Vec<u8>>, xmp: Option<Vec<u8>>, iptc: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
    fn put(out: &mut Vec<u8>, marker: u8, head: &[u8], body: &[u8], what: &str) -> Result<(), String> {
        let n = head.len() + body.len();
        if n > MAX_SEGMENT {
            return Err(format!("The {what} data has {n} bytes, which is too large for a JPEG file. Set `metadata` to \"copyright\" or \"none\"."));
        }
        out.extend_from_slice(&[0xFF, marker]);
        out.u16be(n as u16 + 2);
        out.extend_from_slice(head);
        out.extend_from_slice(body);
        Ok(())
    }
    // The JFIF segment must stay the first one.
    let at = match jpeg_segments(bytes).first() {
        Some((0xE0, body)) => 6 + body.len(),
        _ => 2,
    };
    let mut out = bytes[..at].to_vec();
    if let Some(e) = exif {
        put(&mut out, 0xE1, b"Exif\0\0", &e, "EXIF")?;
    }
    if let Some(x) = xmp {
        put(&mut out, 0xE1, b"http://ns.adobe.com/xap/1.0/\0", &x, "XMP")?;
    }
    if let Some(mut i) = iptc {
        let mut head = b"Photoshop 3.0\x008BIM\x04\x04\0\0".to_vec();
        head.u32be(i.len() as u32);
        if i.len() % 2 == 1 {
            i.push(0);
        }
        put(&mut out, 0xED, &head, &i, "IPTC")?;
    }
    out.extend_from_slice(&bytes[at..]);
    Ok(out)
}

fn png_chunks(bytes: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut out = Vec::new();
    let mut at = 8usize;
    while let Some(h) = bytes.get(at..at + 8) {
        let n = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as usize;
        let Some(body) = bytes.get(at + 8..at + 8 + n) else { break };
        out.push((&h[4..8], body));
        at += 12 + n;
    }
    out
}

fn webp_chunks(bytes: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut out = Vec::new();
    let mut at = 12usize;
    while let Some(h) = bytes.get(at..at + 8) {
        let n = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize;
        let Some(body) = bytes.get(at + 8..at + 8 + n) else { break };
        out.push((&h[..4], body));
        at += 8 + n + n % 2;
    }
    out
}

fn embed_webp(bytes: &[u8], exif: Option<Vec<u8>>, xmp: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
    fn put(body: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
        body.extend_from_slice(kind);
        body.u32le(data.len() as u32);
        body.extend_from_slice(data);
        if data.len() % 2 == 1 {
            body.push(0);
        }
    }
    let extended = |flags: u8, w: u32, h: u32| {
        // The header stores each side minus 1 with 24 bits.
        let mut x = vec![flags, 0, 0, 0];
        x.extend_from_slice(&w.to_le_bytes()[..3]);
        x.extend_from_slice(&h.to_le_bytes()[..3]);
        x
    };
    let chunks = webp_chunks(bytes);
    let &(kind, b) = chunks.first().ok_or("The WebP file is damaged")?;
    let mut header = if kind == b"VP8X" && b.len() == 10 {
        b.to_vec()
    } else if kind == b"VP8L" && b.len() >= 5 {
        // 14 bits for each side minus 1, and one bit for the opacity.
        let v = u32::from_le_bytes([b[1], b[2], b[3], b[4]]);
        extended(((v >> 28 & 1) as u8) << 4, v & 0x3FFF, v >> 14 & 0x3FFF)
    } else if kind == b"VP8 " && b.len() >= 10 {
        let side = |i: usize| (u16::from_le_bytes([b[i], b[i + 1]]) as u32 & 0x3FFF).max(1) - 1;
        extended(0, side(6), side(8))
    } else {
        return Err("The WebP file is damaged".into());
    };
    header[0] |= (exif.is_some() as u8) << 3 | (xmp.is_some() as u8) << 2;
    let mut body = b"WEBP".to_vec();
    put(&mut body, b"VP8X", &header);
    for (kind, data) in chunks {
        if kind != b"VP8X" && kind != b"EXIF" && kind != b"XMP " {
            put(&mut body, kind, data);
        }
    }
    if let Some(e) = exif {
        put(&mut body, b"EXIF", &e);
    }
    if let Some(x) = xmp {
        put(&mut body, b"XMP ", &x);
    }
    let mut out = b"RIFF".to_vec();
    out.u32le(body.len() as u32);
    out.extend_from_slice(&body);
    Ok(out)
}

/// The pixels in an inch that the file itself states, outside the EXIF block.
pub fn file_resolution(bytes: &[u8]) -> Option<f64> {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let b = jpeg_segments(bytes).into_iter().find(|s| s.0 == 0xE0 && s.1.starts_with(b"JFIF\0"))?.1;
        let v = u16::from_be_bytes([*b.get(8)?, *b.get(9)?]) as f64;
        return match b.get(7)? {
            1 => Some(v),
            2 => Some(v * 2.54),
            _ => None,
        };
    }
    if bytes.starts_with(&png::SIGNATURE) {
        let b = png_chunks(bytes).into_iter().find(|c| c.0 == b"pHYs")?.1;
        let v = u32::from_be_bytes(b.get(..4)?.try_into().ok()?);
        return (b.get(8) == Some(&1)).then_some(v as f64 * 0.0254);
    }
    None
}

/// Writes the resolution into the header of a JPEG or PNG file.
pub fn with_resolution(mut bytes: Vec<u8>, ppi: u32) -> Vec<u8> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF, 0xE0]) && bytes.get(6..11).is_some_and(|b| b == b"JFIF\0") && bytes.len() > 18 {
        let v = (ppi.min(65_535) as u16).to_be_bytes();
        bytes[13] = 1;
        bytes[14..16].copy_from_slice(&v);
        bytes[16..18].copy_from_slice(&v);
    } else if bytes.starts_with(&png::SIGNATURE) && bytes.len() > 33 && !png_chunks(&bytes).iter().any(|c| c.0 == b"pHYs") {
        let mut out = bytes[..33].to_vec();
        png::chunk(&mut out, b"pHYs", &png::resolution_chunk(ppi as f64));
        out.extend_from_slice(&bytes[33..]);
        return out;
    }
    bytes
}

/// Turns pixels so that a picture with the EXIF orientation `o` is upright. A pixel has `n`
/// values. Returns the new pixels, width and height.
pub fn orient<T: Copy>(data: &[T], w: u32, h: u32, n: usize, o: u16) -> (Vec<T>, u32, u32) {
    let (w, h) = (w as usize, h as usize);
    let (nw, nh) = if o >= 5 { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(data.len());
    for y in 0..nh {
        for x in 0..nw {
            let (sx, sy) = match o {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                8 => (w - 1 - y, x),
                _ => (x, y),
            };
            let at = (sy * w + sx) * n;
            out.extend_from_slice(&data[at..at + n]);
        }
    }
    (out, nw as u32, nh as u32)
}
