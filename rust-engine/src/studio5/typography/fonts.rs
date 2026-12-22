//! Font files: names, character map, metrics, variation axes, embedding rights and outlines.
//! The font library: bundled fonts, fonts that the user opens, fonts of the document and system
//! fonts, with style matching and fallback.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, RwLock};

use rayon::prelude::*;
use ttf_parser::{Face, GlyphId};

use super::otl::LayoutTables;
use super::reader::Data;
use super::unicode::Script;
use crate::io_policy::IoPolicy;
use crate::studio5::outline::{Outline, Seg};
use crate::text_engine::TypeFont;

/// Largest font file that the library reads.
const MAX_FONT_BYTES: usize = 256 << 20;
/// Largest number of faces in one collection file.
const MAX_FACES: u32 = 256;
/// Limits of the search in the system font directories.
const MAX_SYSTEM_FILES: usize = 20_000;
const MAX_DEPTH: usize = 6;

pub type Tag = [u8; 4];

/// The text of a tag, for messages and for JSON.
pub fn tag_name(tag: Tag) -> String {
    tag.iter().map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '?' }).collect::<String>().trim_end().to_string()
}

/// Reads a tag of one to four printable ASCII characters.
pub fn parse_tag(name: &str) -> Option<Tag> {
    let b = name.as_bytes();
    if b.is_empty() || b.len() > 4 || !b.iter().all(|c| (0x20..0x7F).contains(c)) {
        return None;
    }
    let mut tag = *b"    ";
    tag[..b.len()].copy_from_slice(b);
    Some(tag)
}

// ---------------------------------------------------------------------------------------------
// Character map

/// Glyph numbers of the characters of a font, in blocks of 256 characters.
#[derive(Clone, Default)]
pub struct CharMap {
    blocks: Vec<Option<Box<[u16; 256]>>>,
}

impl CharMap {
    /// Reads the best Unicode subtable of `cmap`: full Unicode, then the basic plane, then symbol.
    fn parse(cmap: Data) -> Option<Self> {
        let count = cmap.u16(2)? as usize;
        let mut best: Option<(u8, Data)> = None;
        for i in 0..count.min(64) {
            let at = 4 + i * 8;
            let rank = match (cmap.u16(at)?, cmap.u16(at + 2)?) {
                (3, 10) => 9,
                (0, 6) => 8,
                (0, 4) => 7,
                (3, 1) => 6,
                (0, 3) => 5,
                (0, 2) => 4,
                (0, 1) => 3,
                (0, 0) => 2,
                (3, 0) => 1,
                (1, 0) => 0,
                _ => continue,
            };
            if best.is_none_or(|b| rank > b.0)
                && let Some(t) = cmap.table32(at + 4)
                && matches!(t.u16(0), Some(0 | 4 | 6 | 10 | 12 | 13))
            {
                best = Some((rank, t));
            }
        }
        let (rank, table) = best?;
        let mut map = CharMap::default();
        // The Macintosh Roman table is only correct for ASCII without a conversion.
        map.read_subtable(table, if rank == 0 { 0x7F } else { 0x10FFFF });
        if rank == 1 {
            // Symbol fonts have their characters at U+F000. Make them available as ASCII also.
            for c in 0x20..0x100u32 {
                if let (None, Some(g)) = (map.get(c), map.get(0xF000 + c)) {
                    map.set(c, g);
                }
            }
        }
        Some(map)
    }

    fn read_subtable(&mut self, t: Data, last: u32) -> Option<()> {
        // A damaged table can repeat ranges. The budget is more than all code points.
        let mut budget = 0x12_0000u32;
        let mut put = |map: &mut Self, c: u32, g: u32| -> bool {
            budget = budget.saturating_sub(1);
            if c <= last && g != 0 && g <= 0xFFFF {
                map.set(c, g as u16);
            }
            budget > 0
        };
        match t.u16(0)? {
            0 => {
                for c in 0..256 {
                    put(self, c, t.u8(6 + c as usize)? as u32);
                }
            }
            4 => {
                let segments = t.u16(6)? as usize / 2;
                let (ends, starts) = (14, 16 + segments * 2);
                let (deltas, offsets) = (starts + segments * 2, starts + segments * 4);
                for i in 0..segments {
                    let (Some(end), Some(start)) = (t.u16(ends + i * 2), t.u16(starts + i * 2)) else { break };
                    let (Some(delta), Some(offset)) = (t.u16(deltas + i * 2), t.u16(offsets + i * 2)) else { break };
                    for c in start..=end {
                        if c == 0xFFFF {
                            break;
                        }
                        let g = if offset == 0 || offset == 0xFFFF {
                            c.wrapping_add(delta)
                        } else {
                            let at = offsets + i * 2 + offset as usize + (c - start) as usize * 2;
                            match t.u16(at) {
                                Some(g) if g != 0 => g.wrapping_add(delta),
                                _ => 0,
                            }
                        };
                        if !put(self, c as u32, g as u32) {
                            return None;
                        }
                    }
                }
            }
            6 => {
                let first = t.u16(6)? as u32;
                for i in 0..t.u16(8)? as u32 {
                    put(self, first + i, t.u16(10 + i as usize * 2)? as u32);
                }
            }
            10 => {
                let first = t.u32(12)?;
                for i in 0..t.u32(16)?.min(0x11_0000) {
                    if !put(self, first.checked_add(i)?, t.u16(20 + i as usize * 2)? as u32) {
                        return None;
                    }
                }
            }
            format @ (12 | 13) => {
                for i in 0..t.u32(12)?.min(0x11_0000) as usize {
                    let at = 16 + i * 12;
                    let (start, end, glyph) = (t.u32(at)?, t.u32(at + 4)?, t.u32(at + 8)?);
                    if start > 0x10FFFF {
                        break;
                    }
                    for c in start..=end.min(0x10FFFF) {
                        let g = if format == 12 { glyph.saturating_add(c - start) } else { glyph };
                        if !put(self, c, g) {
                            return None;
                        }
                    }
                }
            }
            _ => {}
        }
        Some(())
    }

    fn set(&mut self, c: u32, glyph: u16) {
        let block = (c >> 8) as usize;
        if block >= self.blocks.len() {
            self.blocks.resize(block + 1, None);
        }
        self.blocks[block].get_or_insert_with(|| Box::new([0; 256]))[(c & 255) as usize] = glyph;
    }

    fn get(&self, c: u32) -> Option<u16> {
        self.blocks.get((c >> 8) as usize)?.as_ref().map(|b| b[(c & 255) as usize]).filter(|&g| g != 0)
    }

    pub fn glyph(&self, c: char) -> Option<u16> {
        self.get(c as u32)
    }

    fn coverage(&self) -> Coverage {
        let mut blocks = Vec::new();
        for (i, block) in self.blocks.iter().enumerate() {
            let Some(b) = block else { continue };
            let mut bits = [0u64; 4];
            b.iter().enumerate().filter(|(_, g)| **g != 0).for_each(|(k, _)| bits[k >> 6] |= 1 << (k & 63));
            blocks.push((i as u16, bits));
        }
        Coverage { blocks }
    }
}

/// The characters of a font, without glyph numbers. The library keeps this for system fonts.
#[derive(Clone, Default)]
pub struct Coverage {
    blocks: Vec<(u16, [u64; 4])>,
}

impl Coverage {
    pub fn contains(&self, c: char) -> bool {
        let c = c as u32;
        let Ok(i) = self.blocks.binary_search_by_key(&((c >> 8) as u16), |b| b.0) else { return false };
        self.blocks[i].1[(c >> 6 & 3) as usize] >> (c & 63) & 1 == 1
    }

    pub fn count(&self) -> usize {
        self.blocks.iter().flat_map(|b| b.1).map(|b| b.count_ones() as usize).sum()
    }
}

// ---------------------------------------------------------------------------------------------
// Information about a face

/// A variation axis.
#[derive(Clone, Debug, PartialEq)]
pub struct Axis {
    pub tag: Tag,
    pub name: String,
    pub min: f32,
    pub default: f32,
    pub max: f32,
    pub hidden: bool,
}

/// A named style of a variable font, with one value for each axis.
#[derive(Clone, Debug, PartialEq)]
pub struct Instance {
    pub name: String,
    pub values: Vec<f32>,
}

/// The right to put a font in a document (`fsType` in the `OS/2` table).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Embedding {
    Installable,
    Editable,
    PreviewAndPrint,
    Restricted,
    /// Only bitmaps of the font can be in a document.
    BitmapOnly,
}

impl Embedding {
    fn from_bits(bits: u16) -> Self {
        // With more than one usage bit, the least restrictive one applies.
        if bits & 0x0200 != 0 {
            Embedding::BitmapOnly
        } else if bits & 0x0008 != 0 {
            Embedding::Editable
        } else if bits & 0x0004 != 0 {
            Embedding::PreviewAndPrint
        } else if bits & 0x0002 != 0 {
            Embedding::Restricted
        } else {
            Embedding::Installable
        }
    }

    /// True when a document that stays editable can contain the font.
    pub fn allows_editable_documents(self) -> bool {
        matches!(self, Embedding::Installable | Embedding::Editable)
    }

    pub fn label(self) -> &'static str {
        match self {
            Embedding::Installable => "installable",
            Embedding::Editable => "editable",
            Embedding::PreviewAndPrint => "previewAndPrint",
            Embedding::Restricted => "restricted",
            Embedding::BitmapOnly => "bitmapOnly",
        }
    }
}

/// Names and style of one face.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceInfo {
    pub family: String,
    pub style: String,
    /// The family name for programs that know only four styles in a family.
    pub legacy_family: String,
    pub full_name: String,
    pub postscript: String,
    /// 1 to 1000. Regular is 400, and bold is 700.
    pub weight: u16,
    /// Percent of the normal width.
    pub width: f32,
    pub slanted: bool,
    pub monospaced: bool,
    pub embedding: Embedding,
    pub axes: Vec<Axis>,
    pub instances: Vec<Instance>,
    pub glyphs: u16,
    /// False for fonts that have only bitmaps without color.
    pub outlines: bool,
}

const MAC_ROMAN: &str =
    "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø¿¡¬√ƒ≈∆«»…\u{A0}ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔ\u{F8FF}ÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";

/// A string of the `name` table. English names have priority.
fn read_name(names: Data, id: u16) -> Option<String> {
    let count = names.u16(2)? as usize;
    let storage = names.u16(4)? as usize;
    let mut best: Option<(u8, String)> = None;
    for i in 0..count.min(4096) {
        let at = 6 + i * 12;
        if names.u16(at + 6)? != id {
            continue;
        }
        let (platform, encoding, language) = (names.u16(at)?, names.u16(at + 2)?, names.u16(at + 4)?);
        let rank = match (platform, encoding, language) {
            (3, 1 | 10 | 0, 0x409) => 5,
            (3, 1 | 10 | 0, l) if l & 0x3FF == 9 => 4,
            (0, _, _) => 3,
            (3, 1 | 10 | 0, _) => 2,
            (1, 0, 0) => 1,
            _ => continue,
        };
        if best.as_ref().is_some_and(|b| b.0 >= rank) {
            continue;
        }
        let (length, offset) = (names.u16(at + 8)? as usize, names.u16(at + 10)? as usize);
        let Some(raw) = names.0.get(storage + offset..storage + offset + length) else { continue };
        let text: String = if platform == 1 {
            raw.iter().map(|&b| if b < 128 { b as char } else { MAC_ROMAN.chars().nth(b as usize - 128).unwrap_or('?') }).collect()
        } else {
            char::decode_utf16(raw.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]]))).map(|c| c.unwrap_or('\u{FFFD}')).collect()
        };
        let text: String = text.chars().filter(|c| !c.is_control()).take(256).collect::<String>().trim().to_string();
        if !text.is_empty() {
            best = Some((rank, text));
        }
    }
    best.map(|b| b.1)
}

/// The font has color layers or pictures.
pub(super) fn has_pictures(face: &Face) -> bool {
    [b"COLR", b"sbix", b"CBDT"].iter().any(|tag| face.raw_face().table(ttf_parser::Tag::from_bytes(tag)).is_some())
}

/// Weight, width in percent and slant that a style name describes.
pub fn describe_style(style: &str) -> (Option<u16>, Option<f32>, bool) {
    let mut s: String = style.to_lowercase();
    s.retain(|c| !matches!(c, ' ' | '-' | '_'));
    let mut take = |words: &[&str]| -> bool {
        for w in words {
            if let Some(i) = s.find(w) {
                s.replace_range(i..i + w.len(), " ");
                return true;
            }
        }
        false
    };
    let slanted = take(&["italic", "oblique", "slanted", "kursiv", "inclined"]);
    let width = [
        (50.0, &["ultracondensed", "ultranarrow"] as &[&str]),
        (62.5, &["extracondensed", "extranarrow"]),
        (87.5, &["semicondensed", "seminarrow", "demicondensed"]),
        (75.0, &["condensed", "narrow", "compressed", "cond"]),
        (112.5, &["semiexpanded", "semiextended", "semiwide"]),
        (150.0, &["extraexpanded", "extraextended"]),
        (200.0, &["ultraexpanded", "ultraextended", "ultrawide"]),
        (125.0, &["expanded", "extended", "wide"]),
    ]
    .into_iter()
    .find(|(_, words)| take(words))
    .map(|w| w.0);
    let weight = [
        (950, &["extrablack", "ultrablack"] as &[&str]),
        (200, &["extralight", "ultralight"]),
        (800, &["extrabold", "ultrabold", "heavy"]),
        (600, &["semibold", "demibold", "demi"]),
        (100, &["thin", "hairline"]),
        (300, &["light"]),
        (500, &["medium"]),
        (700, &["bold"]),
        (900, &["black"]),
        (400, &["regular", "normal", "book", "roman"]),
    ]
    .into_iter()
    .find(|(_, words)| take(words))
    .map(|w| w.0);
    (weight, width, slanted)
}

impl FaceInfo {
    fn read(face: &Face) -> Self {
        let raw = face.raw_face();
        let table = |tag: &Tag| raw.table(ttf_parser::Tag::from_bytes(tag)).map(Data);
        let names = table(b"name");
        let name = |id: u16| names.and_then(|n| read_name(n, id));
        let postscript = name(6);
        let legacy_family = name(1).or_else(|| postscript.clone()).unwrap_or_else(|| "Unnamed font".into());
        let family = name(16).unwrap_or_else(|| legacy_family.clone());
        let style = name(17).or_else(|| name(2)).unwrap_or_else(|| "Regular".into());
        let os2 = table(b"OS/2").filter(|t| t.len() >= 68);
        let named = describe_style(&style);
        let weight = os2.and_then(|t| t.u16(4)).filter(|w| (1..=1000).contains(w));
        // Some old fonts store the class 1 to 9 as the weight.
        let weight = weight.map(|w| if w < 10 { w * 100 } else { w }).or(named.0).unwrap_or(if face.is_bold() { 700 } else { 400 });
        let widths = [50.0, 62.5, 75.0, 87.5, 100.0, 112.5, 125.0, 150.0, 200.0];
        let width = os2.and_then(|t| t.u16(6)).and_then(|w| widths.get(w.wrapping_sub(1) as usize).copied()).or(named.1).unwrap_or(100.0);
        let axes: Vec<Axis> = face
            .variation_axes()
            .into_iter()
            .take(64)
            .map(|a| Axis {
                tag: a.tag.to_bytes(),
                name: name(a.name_id).unwrap_or_else(|| tag_name(a.tag.to_bytes())),
                min: a.min_value.min(a.def_value),
                default: a.def_value,
                max: a.max_value.max(a.def_value),
                hidden: a.hidden,
            })
            .collect();
        let instances = table(b"fvar").and_then(|t| read_instances(t, axes.len(), &name)).unwrap_or_default();
        FaceInfo {
            full_name: name(4).unwrap_or_else(|| format!("{family} {style}")),
            postscript: postscript.unwrap_or_else(|| format!("{}-{}", family.replace(' ', ""), style.replace(' ', ""))),
            family,
            legacy_family,
            weight,
            width,
            slanted: face.is_italic() || face.is_oblique() || named.2,
            style,
            monospaced: face.is_monospaced(),
            embedding: Embedding::from_bits(os2.and_then(|t| t.u16(8)).unwrap_or(0)),
            axes,
            instances,
            glyphs: face.number_of_glyphs(),
            outlines: face.tables().glyf.is_some() || face.tables().cff.is_some() || face.tables().cff2.is_some() || has_pictures(&face),
        }
    }

    pub fn axis(&self, tag: Tag) -> Option<&Axis> {
        self.axes.iter().find(|a| a.tag == tag)
    }
}

fn read_instances(t: Data, axes: usize, name: &dyn Fn(u16) -> Option<String>) -> Option<Vec<Instance>> {
    let (start, axis_count, axis_size) = (t.u16(4)? as usize, t.u16(8)? as usize, t.u16(10)? as usize);
    let (count, size) = (t.u16(12)? as usize, t.u16(14)? as usize);
    if axis_count != axes || size < 4 + axes * 4 {
        return None;
    }
    let first = start + axis_count * axis_size;
    let mut out = Vec::new();
    for i in 0..count.min(1024) {
        let at = first + i * size;
        let values = (0..axes).map(|a| t.fixed(at + 4 + a * 4)).collect::<Option<Vec<f32>>>()?;
        if let Some(name) = name(t.u16(at)?) {
            out.push(Instance { name, values });
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// A font in memory

#[derive(Clone)]
pub enum FontBytes {
    Static(&'static [u8]),
    Shared(Arc<Vec<u8>>),
}

impl FontBytes {
    pub fn as_slice(&self) -> &[u8] {
        match self {
            FontBytes::Static(b) => b,
            FontBytes::Shared(b) => b,
        }
    }
}

/// Vertical metrics and lines, in font units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub units_per_em: f32,
    pub ascent: f32,
    /// Negative below the baseline.
    pub descent: f32,
    pub line_gap: f32,
    pub x_height: f32,
    pub cap_height: f32,
    pub underline_position: f32,
    pub underline_thickness: f32,
    pub strike_position: f32,
    pub strike_thickness: f32,
}

/// One face of a font file, ready for use.
pub struct FontFile {
    pub info: FaceInfo,
    pub map: CharMap,
    bytes: FontBytes,
    index: u32,
    layout: OnceLock<LayoutTables>,
    instances: Mutex<HashMap<Vec<i16>, Arc<FontInstance>>>,
}

impl std::fmt::Debug for FontFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FontFile({})", self.info.full_name)
    }
}

impl FontFile {
    pub fn parse(bytes: FontBytes, index: u32) -> Result<Arc<Self>, String> {
        let data = bytes.as_slice();
        if data.len() > MAX_FONT_BYTES {
            return Err(format!("The font file is larger than {} MB", MAX_FONT_BYTES >> 20));
        }
        let (info, map) = read_face(data, index)?;
        Ok(Arc::new(Self { info, map, index, layout: OnceLock::new(), instances: Mutex::default(), bytes }))
    }

    pub fn bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }

    /// Calls `f` with the parsed face, set to the axis values of `coords`.
    fn with_face<T>(&self, axes: &[(Tag, f32)], f: impl FnOnce(&Face) -> T) -> Option<T> {
        let mut face = Face::parse(self.bytes.as_slice(), self.index).ok()?;
        for &(tag, value) in axes {
            face.set_variation(ttf_parser::Tag::from_bytes(&tag), value);
        }
        Some(f(&face))
    }

    /// The layout tables. The first call reads them.
    pub fn layout(&self) -> &LayoutTables {
        self.layout.get_or_init(|| {
            let Ok(face) = Face::parse(self.bytes.as_slice(), self.index) else { return LayoutTables::default() };
            let raw = face.raw_face();
            let table = |tag: &Tag| raw.table(ttf_parser::Tag::from_bytes(tag)).unwrap_or(&[]);
            LayoutTables::parse(table(b"GSUB"), table(b"GPOS"), table(b"GDEF"), table(b"kern"), self.info.glyphs)
        })
    }

    /// The font with these axis values. Axes that are not in the list keep their default value.
    pub fn instance(self: &Arc<Self>, axes: &[(Tag, f32)]) -> Arc<FontInstance> {
        let mut used: Vec<(Tag, f32)> = Vec::new();
        for axis in &self.info.axes {
            if let Some(&(tag, value)) = axes.iter().rev().find(|a| a.0 == axis.tag) {
                let value = if value.is_finite() { value.clamp(axis.min, axis.max) } else { axis.default };
                if value != axis.default {
                    used.push((tag, value));
                }
            }
        }
        let (coords, metrics) = self
            .with_face(&used, |f| (f.variation_coordinates().iter().map(|c| c.get()).collect::<Vec<i16>>(), read_metrics(f)))
            .unwrap_or_else(|| (Vec::new(), read_no_metrics()));
        let mut cache = self.instances.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(found) = cache.get(&coords) {
            return found.clone();
        }
        let instance = Arc::new(FontInstance { font: self.clone(), axes: used, coords: coords.clone(), metrics, outlines: RwLock::default() });
        // A drag of an axis slider makes many instances. Keep the memory small.
        if cache.len() >= 16 {
            cache.clear();
        }
        cache.insert(coords, instance.clone());
        instance
    }

    /// A copy of the font as a file with one face, for a document.
    pub fn standalone(&self) -> Option<Vec<u8>> {
        let d = Data(self.bytes.as_slice());
        if d.tag(0)? != *b"ttcf" {
            return Some(d.0.to_vec());
        }
        let start = d.u32(12 + self.index as usize * 4)? as usize;
        let count = d.u16(start + 4)? as usize;
        let mut out = d.0.get(start..start + 12)?.to_vec();
        out.resize(12 + count * 16, 0);
        for i in 0..count {
            let record = d.0.get(start + 12 + i * 16..start + 28 + i * 16)?;
            let (offset, length) = (d.u32(start + 20 + i * 16)? as usize, d.u32(start + 24 + i * 16)? as usize);
            let table = d.0.get(offset..offset.checked_add(length)?)?;
            out[12 + i * 16..28 + i * 16].copy_from_slice(record);
            let position = u32::try_from(out.len()).ok()?;
            out[20 + i * 16..24 + i * 16].copy_from_slice(&position.to_be_bytes());
            out.extend_from_slice(table);
            out.resize(out.len().next_multiple_of(4), 0);
        }
        Some(out)
    }
}

/// Reads the information and the character map of a face.
fn read_face(data: &[u8], index: u32) -> Result<(FaceInfo, CharMap), String> {
    let face = Face::parse(data, index).map_err(|e| format!("The font file is damaged or not supported: {e}"))?;
    let cmap = face.raw_face().table(ttf_parser::Tag::from_bytes(b"cmap")).unwrap_or(&[]);
    let mut map = CharMap::parse(Data(cmap)).unwrap_or_default();
    // Glyph numbers outside the font are damage.
    let glyphs = face.number_of_glyphs();
    for block in map.blocks.iter_mut().flatten() {
        block.iter_mut().filter(|g| **g >= glyphs).for_each(|g| *g = 0);
    }
    Ok((FaceInfo::read(&face), map))
}

fn read_no_metrics() -> Metrics {
    Metrics {
        units_per_em: 1000.0,
        ascent: 800.0,
        descent: -200.0,
        line_gap: 0.0,
        x_height: 500.0,
        cap_height: 700.0,
        underline_position: -100.0,
        underline_thickness: 50.0,
        strike_position: 250.0,
        strike_thickness: 50.0,
    }
}

fn read_metrics(f: &Face) -> Metrics {
    let em = f32::from(f.units_per_em());
    let (mut ascent, mut descent) = (f32::from(f.ascender()), f32::from(f.descender()));
    // Some fonts store the descender as a positive number.
    if descent > 0.0 {
        descent = -descent;
    }
    if ascent - descent < em * 0.1 || ascent - descent > em * 20.0 {
        (ascent, descent) = (em * 0.8, em * -0.2);
    }
    let height = |c: char| f.glyph_index(c).and_then(|g| f.glyph_bounding_box(g)).map(|b| f32::from(b.y_max));
    let cap_height = f.capital_height().map(f32::from).filter(|&h| h > 0.0).or_else(|| height('H')).unwrap_or(ascent * 0.75);
    let x_height = f.x_height().map(f32::from).filter(|&h| h > 0.0).or_else(|| height('x')).unwrap_or(cap_height * 0.7);
    let line = |m: Option<ttf_parser::LineMetrics>, position: f32| {
        let m = m.filter(|m| m.thickness > 0);
        (m.map_or(position, |m| f32::from(m.position)), m.map_or(em * 0.05, |m| f32::from(m.thickness)))
    };
    let (underline_position, underline_thickness) = line(f.underline_metrics(), em * -0.1);
    let (strike_position, strike_thickness) = line(f.strikeout_metrics(), x_height * 0.5);
    Metrics {
        units_per_em: em,
        ascent,
        descent,
        line_gap: f32::from(f.line_gap()).max(0.0),
        x_height,
        cap_height,
        underline_position,
        underline_thickness,
        strike_position,
        strike_thickness,
    }
}

/// A font with fixed axis values. It keeps the outlines of the glyphs that the text used.
pub struct FontInstance {
    pub font: Arc<FontFile>,
    pub axes: Vec<(Tag, f32)>,
    /// Normalized axis values (2.14 fixed point), for the variation rules in the layout tables.
    pub coords: Vec<i16>,
    pub metrics: Metrics,
    outlines: RwLock<HashMap<u16, Arc<Outline>>>,
}

impl std::fmt::Debug for FontInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FontInstance({}, {:?})", self.font.info.full_name, self.axes)
    }
}

impl PartialEq for FontInstance {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.font, &other.font) && self.coords == other.coords
    }
}

struct Pen(Outline);

impl ttf_parser::OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to(x, y);
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.quad_to(cx, cy, x, y);
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.0.cubic_to(ax, ay, bx, by, x, y);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

impl FontInstance {
    /// Calls `f` with the parsed face at the axis values of this instance.
    pub fn with_face<T>(&self, f: impl FnOnce(&Face) -> T) -> Option<T> {
        self.font.with_face(&self.axes, f)
    }

    /// The outline of a glyph in font units, with y up. Each contour is closed.
    pub fn outline(&self, glyph: u16) -> Arc<Outline> {
        if let Some(found) = self.outlines.read().unwrap_or_else(|e| e.into_inner()).get(&glyph) {
            return found.clone();
        }
        let outline = Arc::new(self.read_outline(glyph).unwrap_or_default());
        self.outlines.write().unwrap_or_else(|e| e.into_inner()).entry(glyph).or_insert(outline).clone()
    }

    fn read_outline(&self, glyph: u16) -> Option<Outline> {
        self.with_face(|face| {
            if !composite_is_small(face, glyph) {
                return None;
            }
            let mut pen = Pen(Outline::new());
            face.outline_glyph(GlyphId(glyph), &mut pen)?;
            let ok = pen.0.segs.iter().all(|s| match *s {
                Seg::Move(x, y) | Seg::Line(x, y) => x.is_finite() && y.is_finite(),
                Seg::Quad(a, b, x, y) => [a, b, x, y].iter().all(|v| v.is_finite()),
                Seg::Cubic(a, b, c, d, x, y) => [a, b, c, d, x, y].iter().all(|v| v.is_finite()),
                Seg::Close => true,
            });
            ok.then_some(pen.0)
        })?
    }

    pub fn advance(&self, glyph: u16) -> f32 {
        self.with_face(|f| f.glyph_hor_advance(GlyphId(glyph))).flatten().map_or(0.0, f32::from)
    }
}

/// Checks that the tree of components of a TrueType glyph has a normal size. A damaged font can
/// describe a tree with an extreme number of parts.
fn composite_is_small(face: &Face, glyph: u16) -> bool {
    fn visit(loca: Data, long: bool, glyf: Data, glyph: u16, depth: u32, budget: &mut u32) -> Option<()> {
        *budget = budget.checked_sub(1)?;
        if depth > 12 {
            return None;
        }
        let g = glyph as usize;
        let (start, end) = if long {
            (loca.u32(g * 4).unwrap_or(0) as usize, loca.u32(g * 4 + 4).unwrap_or(0) as usize)
        } else {
            (loca.u16(g * 2).unwrap_or(0) as usize * 2, loca.u16(g * 2 + 2).unwrap_or(0) as usize * 2)
        };
        let d = Data(glyf.0.get(start..end.max(start)).unwrap_or(&[]));
        if d.i16(0).is_none_or(|n| n >= 0) {
            return Some(());
        }
        let mut at = 10;
        while let (Some(flags), Some(child)) = (d.u16(at), d.u16(at + 2)) {
            visit(loca, long, glyf, child, depth + 1, budget)?;
            at += if flags & 1 != 0 { 8 } else { 6 };
            at += match flags {
                f if f & 0x08 != 0 => 2,
                f if f & 0x40 != 0 => 4,
                f if f & 0x80 != 0 => 8,
                _ => 0,
            };
            if flags & 0x20 == 0 {
                break;
            }
        }
        Some(())
    }
    let raw = face.raw_face();
    let table = |tag: &Tag| raw.table(ttf_parser::Tag::from_bytes(tag)).map(Data);
    let (Some(loca), Some(glyf)) = (table(b"loca"), table(b"glyf")) else { return true };
    let long = face.tables().head.index_to_location_format == ttf_parser::head::IndexToLocationFormat::Long;
    visit(loca, long, glyf, glyph, 0, &mut 512).is_some()
}

/// The number of faces in a font file.
pub fn face_count(data: &[u8]) -> u32 {
    ttf_parser::fonts_in_collection(data).unwrap_or(1).clamp(1, MAX_FACES)
}

// ---------------------------------------------------------------------------------------------
// The library

/// Where a font comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    /// The document contains the font.
    Document,
    /// The user opened the font file.
    User,
    Bundled,
    System,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Document => "document",
            Source::User => "file",
            Source::Bundled => "bundled",
            Source::System => "system",
        }
    }
}

/// A face that the library knows. The library reads the file of a system font on demand.
pub struct Entry {
    pub info: FaceInfo,
    pub coverage: Coverage,
    pub source: Source,
    pub path: Option<PathBuf>,
    index: u32,
    loaded: OnceLock<Option<Arc<FontFile>>>,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Entry({}, {:?})", self.info.full_name, self.source)
    }
}

impl Entry {
    fn from_font(font: Arc<FontFile>, source: Source, path: Option<PathBuf>) -> Self {
        let loaded = OnceLock::new();
        let (info, coverage, index) = (font.info.clone(), font.map.coverage(), font.index);
        let _ = loaded.set(Some(font));
        Self { info, coverage, source, path, index, loaded }
    }

    /// The font as a file with one face. `None` for a system font that no layer used.
    pub fn file(&self) -> Option<Vec<u8>> {
        self.loaded.get()?.as_ref()?.standalone()
    }

    fn load(&self, io: &IoPolicy) -> Option<Arc<FontFile>> {
        self.loaded
            .get_or_init(|| {
                let bytes = io.read(self.path.as_ref()?).ok()?;
                FontFile::parse(FontBytes::Shared(Arc::new(bytes)), self.index).ok()
            })
            .clone()
    }
}

static BUNDLED: LazyLock<Vec<Arc<Entry>>> = LazyLock::new(|| {
    [TypeFont::InterRegular, TypeFont::InterMedium, TypeFont::InterSemiBold, TypeFont::JetBrainsMono]
        .iter()
        .filter_map(|f| FontFile::parse(FontBytes::Static(f.font_bytes()), 0).ok())
        .map(|f| Arc::new(Entry::from_font(f, Source::Bundled, None)))
        .collect()
});

/// The system fonts, for sessions without file limits. All sessions of the process share the list.
static SYSTEM: Mutex<Option<Arc<Vec<Arc<Entry>>>>> = Mutex::new(None);

/// The directories in which this system keeps its fonts.
pub fn system_directories() -> Vec<PathBuf> {
    let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut out: Vec<PathBuf> = Vec::new();
    if cfg!(target_os = "windows") {
        let windows = env("WINDIR").or_else(|| env("SystemRoot")).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        out.push(windows.join("Fonts"));
        out.extend(env("LOCALAPPDATA").map(|d| d.join("Microsoft").join("Windows").join("Fonts")));
    } else if cfg!(target_os = "macos") {
        out.extend(["/System/Library/Fonts", "/Library/Fonts", "/Network/Library/Fonts"].map(PathBuf::from));
        out.extend(env("HOME").map(|d| d.join("Library/Fonts")));
    } else {
        let shared = env("XDG_DATA_DIRS")
            .map_or_else(|| vec![PathBuf::from("/usr/share"), PathBuf::from("/usr/local/share")], |v| std::env::split_paths(&v).collect());
        out.extend(["/usr/share/fonts", "/usr/local/share/fonts"].map(PathBuf::from));
        out.extend(shared.into_iter().filter(|d| d.is_absolute()).map(|d| d.join("fonts")));
        if let Some(home) = env("HOME") {
            out.push(env("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")).join("fonts"));
            out.push(home.join(".fonts"));
        }
    }
    let mut seen = HashSet::new();
    out.retain(|d| seen.insert(d.clone()));
    out
}

fn is_font_path(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "ttf" | "otf" | "ttc" | "otc")
}

/// Finds the fonts in the directories. Damaged files and directories without access are not
/// errors: the list does not contain them.
fn scan(directories: &[PathBuf], io: &IoPolicy) -> Vec<Arc<Entry>> {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut open: Vec<(PathBuf, usize)> = directories.iter().rev().map(|d| (d.clone(), 0)).collect();
    while let Some((directory, depth)) = open.pop() {
        let Ok(items) = io.read_dir(&directory) else { continue };
        for item in items {
            if files.len() >= MAX_SYSTEM_FILES {
                break;
            }
            if is_font_path(&item) {
                files.push(item);
            } else if depth < MAX_DEPTH && item.extension().is_none() {
                open.push((item, depth + 1));
            }
        }
    }
    let mut seen = HashSet::new();
    files.retain(|f| seen.insert(f.clone()));
    files
        .par_iter()
        .flat_map_iter(|path| {
            let bytes = io.read(path).unwrap_or_default();
            let faces: Vec<Arc<Entry>> = (0..face_count(&bytes))
                .filter_map(|index| {
                    let (info, map) = read_face(&bytes, index).ok()?;
                    Some(Arc::new(Entry {
                        info,
                        coverage: map.coverage(),
                        source: Source::System,
                        path: Some(path.clone()),
                        index,
                        loaded: OnceLock::new(),
                    }))
                })
                .collect();
            faces
        })
        .collect()
}

/// A font family name for a comparison: case, spaces and hyphens are not important.
fn key(name: &str) -> String {
    name.chars().filter(|c| !matches!(c, ' ' | '-' | '_')).flat_map(char::to_lowercase).collect()
}

/// The result of a search for a font.
#[derive(Clone, Debug)]
pub struct Resolved {
    pub instance: Arc<FontInstance>,
    pub source: Source,
    /// The library has a font with this family and style.
    pub exact: bool,
    /// The library has the family.
    pub family_found: bool,
}

/// The fonts of one session.
#[derive(Clone, Default)]
pub struct Library {
    pub document: Vec<Arc<Entry>>,
    pub user: Vec<Arc<Entry>>,
    /// Do not use system fonts, for results that are the same on each computer.
    pub no_system: bool,
    pub io: IoPolicy,
    system: OnceLock<Arc<Vec<Arc<Entry>>>>,
}

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Library({} document, {} user)", self.document.len(), self.user.len())
    }
}

/// The family that the engine uses when a font is missing.
pub const DEFAULT_FAMILY: &str = "Inter";

impl Library {
    /// Reads all faces of a font file.
    pub fn read_file(bytes: Vec<u8>, source: Source, path: Option<PathBuf>) -> Result<Vec<Arc<Entry>>, String> {
        if bytes.starts_with(b"wOFF") || bytes.starts_with(b"wOF2") {
            return Err("Web fonts (WOFF) are not supported. Use a TrueType or OpenType file".into());
        }
        let count = face_count(&bytes);
        let bytes = Arc::new(bytes);
        let mut faces = Vec::new();
        let mut error = String::new();
        for index in 0..count {
            match FontFile::parse(FontBytes::Shared(bytes.clone()), index) {
                Ok(font) => faces.push(Arc::new(Entry::from_font(font, source, path.clone()))),
                Err(e) => error = e,
            }
        }
        if faces.is_empty() { Err(error) } else { Ok(faces) }
    }

    /// The system fonts. The first call reads the directories.
    pub fn system(&self) -> Arc<Vec<Arc<Entry>>> {
        if self.no_system {
            return Arc::default();
        }
        self.system
            .get_or_init(|| {
                if self.io.is_confined() {
                    return Arc::new(scan(&system_directories(), &self.io));
                }
                let mut shared = SYSTEM.lock().unwrap_or_else(|e| e.into_inner());
                shared.get_or_insert_with(|| Arc::new(scan(&system_directories(), &self.io))).clone()
            })
            .clone()
    }

    /// Reads the system font directories again.
    pub fn refresh_system(&mut self) {
        *SYSTEM.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.system = OnceLock::new();
    }

    /// The faces in order of priority. `system` includes the system fonts.
    pub fn faces(&self, system: bool) -> Vec<Arc<Entry>> {
        let mut out: Vec<Arc<Entry>> = self.document.iter().chain(&self.user).chain(BUNDLED.iter()).cloned().collect();
        if system {
            out.extend(self.system().iter().cloned());
        }
        out
    }

    /// Finds a font by family and style. The style can be the name of a style or of an instance of
    /// a variable font. The family can also be a full name or a PostScript name.
    pub fn resolve(&self, family: &str, style: &str, axes: &[(Tag, f32)]) -> Resolved {
        let wanted = key(family);
        // Search the system fonts only for a family that is not in the other sources.
        for system in [false, true] {
            if system && self.no_system {
                break;
            }
            let faces: Vec<Arc<Entry>> = if system { self.system().iter().cloned().collect() } else { self.faces(false) };
            let mut members: Vec<&Arc<Entry>> = faces.iter().filter(|e| key(&e.info.family) == wanted).collect();
            if members.is_empty() {
                members = faces.iter().filter(|e| key(&e.info.legacy_family) == wanted).collect();
            }
            if let Some(found) = self.pick(&members, style, axes) {
                return found;
            }
            // Programs such as Photoshop name a font by its PostScript name.
            let named = faces.iter().find(|e| key(&e.info.postscript) == wanted || key(&e.info.full_name) == wanted);
            if let Some(entry) = named
                && let Some(font) = entry.load(&self.io)
            {
                return Resolved { instance: font.instance(axes), source: entry.source, exact: true, family_found: true };
            }
        }
        self.missing(style, axes)
    }

    /// The replacement for a font that the library does not have.
    fn missing(&self, style: &str, axes: &[(Tag, f32)]) -> Resolved {
        let faces: Vec<&Arc<Entry>> = BUNDLED.iter().filter(|e| e.info.family == DEFAULT_FAMILY).collect();
        let mut found = self.pick(&faces, style, axes).unwrap_or_else(|| {
            // The bundled fonts are part of the program, so this is only for a damaged program.
            let font = Arc::new(FontFile {
                info: FaceInfo {
                    family: DEFAULT_FAMILY.into(),
                    style: "Regular".into(),
                    legacy_family: DEFAULT_FAMILY.into(),
                    full_name: DEFAULT_FAMILY.into(),
                    postscript: DEFAULT_FAMILY.into(),
                    weight: 400,
                    width: 100.0,
                    slanted: false,
                    monospaced: false,
                    embedding: Embedding::Restricted,
                    axes: Vec::new(),
                    instances: Vec::new(),
                    glyphs: 0,
                    outlines: false,
                },
                map: CharMap::default(),
                bytes: FontBytes::Static(&[]),
                index: 0,
                layout: OnceLock::new(),
                instances: Mutex::default(),
            });
            Resolved { instance: font.instance(&[]), source: Source::Bundled, exact: false, family_found: false }
        });
        found.exact = false;
        found.family_found = false;
        found
    }

    /// The best face of a family for a style.
    fn pick(&self, members: &[&Arc<Entry>], style: &str, axes: &[(Tag, f32)]) -> Option<Resolved> {
        let wanted = key(style);
        let done = |entry: &Arc<Entry>, axes: &[(Tag, f32)], exact: bool| {
            let font = entry.load(&self.io)?;
            Some(Resolved { instance: font.instance(axes), source: entry.source, exact, family_found: true })
        };
        if let Some(found) = members.iter().filter(|e| key(&e.info.style) == wanted).find_map(|e| done(e, axes, true)) {
            return Some(found);
        }
        for entry in members {
            if let Some(i) = entry.info.instances.iter().find(|i| key(&i.name) == wanted) {
                let mut values: Vec<(Tag, f32)> = entry.info.axes.iter().map(|a| a.tag).zip(i.values.iter().copied()).collect();
                values.extend_from_slice(axes);
                return done(entry, &values, true);
            }
        }
        let (weight, width, slanted) = describe_style(style);
        let wish = Wish { weight: weight.unwrap_or(400), width: width.unwrap_or(100.0), slanted };
        let mut order: Vec<&Arc<Entry>> = members.to_vec();
        order.sort_by(|a, b| wish.distance(&a.info).total_cmp(&wish.distance(&b.info)));
        order.into_iter().find_map(|entry| {
            // A variable font can have the exact weight, width and slant.
            let mut values: Vec<(Tag, f32)> = Vec::new();
            if weight.is_some() {
                values.push((*b"wght", wish.weight as f32));
            }
            if width.is_some() {
                values.push((*b"wdth", wish.width));
            }
            if slanted && let Some(a) = entry.info.axis(*b"slnt") {
                values.push((a.tag, if a.min < 0.0 { a.min } else { a.max }));
            }
            if slanted && let Some(a) = entry.info.axis(*b"ital") {
                values.push((a.tag, a.max));
            }
            values.extend_from_slice(axes);
            done(entry, &values, style.trim().is_empty() && entry.info.weight == 400)
        })
    }

    /// A font that has all these characters, in a style near to `like`. The result for the same
    /// characters is always the same.
    pub fn fallback(&self, chars: &[char], script: Script, like: &FaceInfo) -> Option<Arc<FontInstance>> {
        let wish = Wish { weight: like.weight, width: like.width, slanted: like.slanted };
        let score = |e: &Entry| {
            let name = key(&e.info.family);
            // General text fonts first, then the other fonts. Fonts for symbols and icons are last.
            let general = [
                "notosans",
                "dejavusans",
                "segoeui",
                "arial",
                "helvetica",
                "liberationsans",
                "hiragino",
                "pingfang",
                "yugothic",
                "meiryo",
                "msyh",
                "microsoftyahei",
                "malgun",
                "applesdgothic",
                "geeza",
                "tahoma",
                "freesans",
                "ipapgothic",
                "ipagothic",
                "wenquanyi",
                "droidsansfallback",
                "sourcehansans",
            ];
            let rank = general.iter().position(|g| name.starts_with(g)).unwrap_or(general.len()) as f32;
            wish.distance(&e.info) + rank * 10.0 + if e.info.monospaced != like.monospaced { 150.0 } else { 0.0 }
        };
        let covers = |e: &Entry| e.info.outlines && chars.iter().all(|&c| e.coverage.contains(c));
        let near = self.faces(false);
        let same = near
            .iter()
            .filter(|e| covers(e))
            .min_by(|a, b| (a.source, score(a)).partial_cmp(&(b.source, score(b))).unwrap_or(std::cmp::Ordering::Equal));
        let chosen = match same {
            Some(e) => Some(e.clone()),
            None => {
                let system = self.system();
                let _ = script;
                system.iter().filter(|e| covers(e)).min_by(|a, b| score(a).total_cmp(&score(b))).cloned()
            }
        }?;
        let font = chosen.load(&self.io)?;
        let mut axes = Vec::new();
        if font.info.axis(*b"wght").is_some() {
            axes.push((*b"wght", like.weight as f32));
        }
        Some(font.instance(&axes))
    }
}

/// A style that the caller wants.
struct Wish {
    weight: u16,
    width: f32,
    slanted: bool,
}

impl Wish {
    /// The distance of a face from the wish. The order is that of CSS: width, slant, weight.
    fn distance(&self, info: &FaceInfo) -> f32 {
        let axis = |tag: &Tag, value: f32| info.axis(*tag).is_some_and(|a| value >= a.min && value <= a.max);
        let width = if axis(b"wdth", self.width) {
            0.0
        } else if self.width <= 100.0 {
            // Narrow faces first, then wide faces.
            if info.width <= self.width { self.width - info.width } else { info.width - self.width + 100.0 }
        } else if info.width >= self.width {
            info.width - self.width
        } else {
            self.width - info.width + 100.0
        };
        let slant =
            if self.slanted == info.slanted || self.slanted && (info.axis(*b"slnt").is_some() || info.axis(*b"ital").is_some()) { 0.0 } else { 1.0 };
        let (want, have) = (self.weight as f32, info.weight as f32);
        let weight = if axis(b"wght", want) {
            0.0
        } else if (400.0..=500.0).contains(&want) {
            if have >= want && have <= 500.0 {
                have - want
            } else if have < want {
                want - have + 100.0
            } else {
                have - want + 1000.0
            }
        } else if want < 400.0 {
            if have <= want { want - have } else { have - want + 1000.0 }
        } else if have >= want {
            have - want
        } else {
            want - have + 1000.0
        };
        width * 10_000.0 + slant * 3000.0 + weight
    }
}
