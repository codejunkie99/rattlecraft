//! OpenType layout: the `GSUB`, `GPOS`, `GDEF` and `kern` tables.
//!
//! The code reads the tables with bounds checks and does not trust any number in them. Each run
//! has a budget of steps, so that a damaged font cannot stop the program. The rules for skipped
//! glyphs, ligature components and mark attachment are those of current shaping engines, because
//! font designers test their fonts with these engines.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use super::fonts::Tag;
use super::reader::Data;

/// Longest sequence of glyphs in one rule.
const MAX_CONTEXT: usize = 64;
/// Deepest nesting of contextual rules.
const MAX_NESTING: u8 = 6;

// Flags of a lookup. The glyph classes use the same bits.
const RIGHT_TO_LEFT: u16 = 1;
pub const BASE: u8 = 2;
pub const LIGATURE: u8 = 4;
pub const MARK: u8 = 8;
const MARK_FILTERING_SET: u16 = 0x10;
const MARK_CLASS: u16 = 0xFF00;

/// Properties of a glyph in the buffer.
pub mod flag {
    pub const SUBSTITUTED: u16 = 1;
    pub const LIGATED: u16 = 2;
    pub const MULTIPLIED: u16 = 4;
    /// The character has no glyph of its own when no rule uses it.
    pub const IGNORABLE: u16 = 8;
    /// The character stays in the text for the rules, but it is not visible.
    pub const HIDDEN: u16 = 16;
    pub const NON_JOINER: u16 = 32;
    pub const JOINER: u16 = 64;
    /// The Unicode character is a mark.
    pub const UNICODE_MARK: u16 = 128;
    /// A line break before this glyph changes the shape of the text.
    pub const UNSAFE: u16 = 256;
    /// A ligature must not connect this glyph with the glyph before it.
    pub const BARRIER: u16 = 512;
}

/// One glyph with its position, in font units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Glyph {
    pub id: u16,
    /// Index of the first character that belongs to the glyph.
    pub cluster: u32,
    pub code: char,
    pub mask: u32,
    pub flags: u16,
    /// `BASE`, `LIGATURE`, `MARK` or 0.
    pub class: u8,
    pub(super) mark_class: u8,
    /// Number of the ligature that the glyph is, or that a mark belongs to.
    pub(super) lig_id: u16,
    /// Component of the ligature for a mark. 0 for the ligature glyph.
    pub(super) lig_component: u8,
    /// Number of components of a ligature glyph.
    pub(super) lig_count: u8,
    pub x_advance: i32,
    pub y_advance: i32,
    pub x_offset: i32,
    pub y_offset: i32,
    /// Distance to the glyph to which this glyph is attached, or 0.
    pub(super) attached: i32,
    pub(super) cursive: bool,
}

impl Glyph {
    pub fn has(&self, flag: u16) -> bool {
        self.flags & flag != 0
    }

    pub fn is_mark(&self) -> bool {
        self.class == MARK
    }

    fn components(&self) -> u8 {
        if self.class == LIGATURE && self.lig_count > 0 { self.lig_count } else { 1 }
    }
}

/// A set of glyph numbers.
#[derive(Clone, Debug, Default)]
struct GlyphSet(Vec<u64>);

impl GlyphSet {
    fn contains(&self, glyph: u16) -> bool {
        self.0.get(glyph as usize >> 6).is_some_and(|w| w >> (glyph & 63) & 1 == 1)
    }

    fn insert_range(&mut self, start: u16, end: u16) {
        let (start, end) = (start as usize, end as usize);
        if self.0.len() <= end >> 6 {
            self.0.resize((end >> 6) + 1, 0);
        }
        for word in start >> 6..=end >> 6 {
            let low = if word == start >> 6 { start & 63 } else { 0 };
            let high = if word == end >> 6 { end & 63 } else { 63 };
            self.0[word] |= (u64::MAX >> (63 - high)) & (u64::MAX << low);
        }
    }

    /// Adds the glyphs of a coverage table. The budget limits the work for a damaged table.
    fn insert_coverage(&mut self, t: Data, budget: &mut usize) -> Option<()> {
        let count = t.u16(2)? as usize;
        for i in 0..count {
            let (start, end) = match t.u16(0)? {
                1 => (t.u16(4 + i * 2)?, t.u16(4 + i * 2)?),
                2 => (t.u16(4 + i * 6)?, t.u16(6 + i * 6)?),
                _ => return None,
            };
            if end < start {
                continue;
            }
            *budget = budget.checked_sub(1 + (end - start) as usize / 64)?;
            self.insert_range(start, end);
        }
        Some(())
    }
}

/// The index of a glyph in a coverage table.
fn coverage(t: Data, glyph: u16) -> Option<usize> {
    let count = t.u16(2)? as usize;
    let (mut low, mut high) = (0, count);
    match t.u16(0)? {
        1 => {
            while low < high {
                let mid = (low + high) / 2;
                match t.u16(4 + mid * 2)?.cmp(&glyph) {
                    std::cmp::Ordering::Equal => return Some(mid),
                    std::cmp::Ordering::Less => low = mid + 1,
                    std::cmp::Ordering::Greater => high = mid,
                }
            }
            None
        }
        2 => {
            while low < high {
                let mid = (low + high) / 2;
                let at = 4 + mid * 6;
                let (start, end) = (t.u16(at)?, t.u16(at + 2)?);
                if glyph < start {
                    high = mid;
                } else if glyph > end {
                    low = mid + 1;
                } else {
                    return Some(t.u16(at + 4)? as usize + (glyph - start) as usize);
                }
            }
            None
        }
        _ => None,
    }
}

/// The class of a glyph in a class definition table. Glyphs that are not in the table have class 0.
fn class_of(t: Data, glyph: u16) -> u16 {
    let find = || match t.u16(0)? {
        1 => {
            let i = glyph.checked_sub(t.u16(2)?)?;
            if i < t.u16(4)? { t.u16(6 + i as usize * 2) } else { None }
        }
        2 => {
            let (mut low, mut high) = (0, t.u16(2)? as usize);
            while low < high {
                let mid = (low + high) / 2;
                let at = 4 + mid * 6;
                if glyph < t.u16(at)? {
                    high = mid;
                } else if glyph > t.u16(at + 2)? {
                    low = mid + 1;
                } else {
                    return t.u16(at + 4);
                }
            }
            None
        }
        _ => None,
    };
    find().unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// Tables

/// Glyph classes, mark sets and the variation data for positions.
#[derive(Default)]
struct Gdef {
    bytes: Vec<u8>,
    /// Class bit and mark attachment class of each glyph. Empty without a class table.
    classes: Vec<(u8, u8)>,
    mark_sets: Vec<GlyphSet>,
    variations: Option<usize>,
}

impl Gdef {
    fn parse(bytes: &[u8], glyphs: u16) -> Option<Self> {
        let t = Data(bytes);
        let version = t.u32(0)?;
        if version >> 16 != 1 {
            return None;
        }
        let mut classes = Vec::new();
        if let Some(table) = t.table16(4) {
            let marks = t.table16(10);
            classes = (0..glyphs)
                .map(|g| {
                    let class = match class_of(table, g) {
                        1 => BASE,
                        2 => LIGATURE,
                        3 => MARK,
                        _ => 0,
                    };
                    (class, if class == MARK { marks.map_or(0, |m| class_of(m, g) as u8) } else { 0 })
                })
                .collect();
        }
        let mut mark_sets = Vec::new();
        if version >= 0x0001_0002
            && let Some(sets) = t.table16(12)
        {
            let mut budget = 1 << 20;
            for i in 0..sets.u16(2).unwrap_or(0) as usize {
                let mut set = GlyphSet::default();
                if let Some(c) = sets.table32(4 + i * 4)
                    && set.insert_coverage(c, &mut budget).is_none()
                    && budget == 0
                {
                    break;
                }
                mark_sets.push(set);
            }
        }
        let variations = if version >= 0x0001_0003 { t.u32(14).map(|o| o as usize).filter(|&o| o != 0 && o < bytes.len()) } else { None };
        Some(Self { bytes: if variations.is_some() { bytes.to_vec() } else { Vec::new() }, classes, mark_sets, variations })
    }

    /// The change of a value at these axis values.
    fn delta(&self, outer: u16, inner: u16, coords: &[i16]) -> Option<f32> {
        let store = Data(&self.bytes).from(self.variations?)?;
        let regions = store.table32(2)?;
        let axes = regions.u16(0)? as usize;
        if outer >= store.u16(6)? {
            return None;
        }
        let d = store.table32(8 + outer as usize * 4)?;
        let (items, words, count) = (d.u16(0)?, d.u16(2)?, d.u16(4)? as usize);
        if inner >= items {
            return None;
        }
        let long = words & 0x8000 != 0;
        let words = (words & 0x7FFF) as usize;
        let (large, small) = if long { (4, 2) } else { (2, 1) };
        let row = words * large + count.checked_sub(words)? * small;
        let start = 6 + count * 2 + inner as usize * row;
        let mut sum = 0.0;
        for k in 0..count {
            let at = if k < words { start + k * large } else { start + words * large + (k - words) * small };
            let value = match if k < words { large } else { small } {
                4 => d.u32(at)? as i32 as f32,
                2 => f32::from(d.i16(at)?),
                _ => f32::from(d.u8(at)? as i8),
            };
            let region = d.u16(6 + k * 2)? as usize;
            let mut scale = 1.0;
            for a in 0..axes {
                let at = 4 + (region * axes + a) * 6;
                let (start, peak, end) = (regions.i16(at)?, regions.i16(at + 2)?, regions.i16(at + 4)?);
                let v = coords.get(a).copied().unwrap_or(0);
                if peak == 0 || start > peak || peak > end || start < 0 && end > 0 || v == peak {
                    continue;
                }
                if v <= start || v >= end {
                    scale = 0.0;
                    break;
                }
                let part = |a: i16, b: i16| (i32::from(a) - i32::from(b)) as f32;
                scale *= if v < peak { part(v, start) / part(peak, start) } else { part(end, v) / part(end, peak) };
            }
            sum += value * scale;
        }
        Some(sum)
    }
}

struct Subtable {
    at: usize,
    first: GlyphSet,
}

/// A lookup with the kind of its rules after the extension type is removed.
struct Lookup {
    kind: u16,
    flags: u16,
    mark_set: Option<u16>,
    /// Glyphs that can start a rule of the lookup.
    first: GlyphSet,
    subtables: Vec<Subtable>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Language {
    required: Option<u16>,
    features: Vec<u16>,
}

struct ScriptRecord {
    tag: Tag,
    default: Option<Language>,
    languages: Vec<(Tag, Language)>,
}

/// `GSUB` or `GPOS`.
pub struct LayoutTable {
    bytes: Vec<u8>,
    positions: bool,
    scripts: Vec<ScriptRecord>,
    features: Vec<Tag>,
    lookup_list: usize,
    lookups: Vec<OnceLock<Option<Box<Lookup>>>>,
}

impl LayoutTable {
    fn parse(bytes: &[u8], positions: bool) -> Option<Self> {
        let t = Data(bytes);
        if t.u16(0)? != 1 {
            return None;
        }
        // Damaged tables can repeat large lists. The budget is far above the size of real tables.
        let mut budget = 200_000usize;
        let mut language = |l: Data| -> Option<Language> {
            let count = l.u16(4)? as usize;
            budget = budget.checked_sub(count + 1)?;
            Some(Language {
                required: l.u16(2).filter(|&r| r != 0xFFFF),
                features: (0..count).map_while(|i| l.u16(6 + i * 2)).collect(),
            })
        };
        let mut scripts = Vec::new();
        if let Some(list) = t.table16(4) {
            for i in 0..list.u16(0)?.min(512) as usize {
                let (Some(tag), Some(s)) = (list.tag(2 + i * 6), list.table16(6 + i * 6)) else { continue };
                let default = s.table16(0).and_then(&mut language);
                let mut languages = Vec::new();
                for k in 0..s.u16(2).unwrap_or(0).min(1024) as usize {
                    if let (Some(tag), Some(l)) = (s.tag(4 + k * 6), s.table16(8 + k * 6))
                        && let Some(l) = language(l)
                    {
                        languages.push((tag, l));
                    }
                }
                scripts.push(ScriptRecord { tag, default, languages });
            }
        }
        let features = t.table16(6).map_or(Vec::new(), |list| (0..list.u16(0).unwrap_or(0) as usize).map_while(|i| list.tag(2 + i * 6)).collect());
        let lookup_list = t.u16(8)? as usize;
        let count = if lookup_list == 0 { 0 } else { t.u16(lookup_list).unwrap_or(0) as usize };
        Some(Self {
            bytes: bytes.to_vec(),
            positions,
            scripts,
            features,
            lookup_list,
            lookups: (0..count).map(|_| OnceLock::new()).collect(),
        })
    }

    fn data(&self) -> Data<'_> {
        Data(&self.bytes)
    }

    fn lookup(&self, index: u16) -> Option<&Lookup> {
        self.lookups.get(index as usize)?.get_or_init(|| self.read_lookup(index).map(Box::new)).as_deref()
    }

    fn read_lookup(&self, index: u16) -> Option<Lookup> {
        let t = self.data();
        let start = self.lookup_list + t.u16(self.lookup_list + 2 + index as usize * 2)? as usize;
        let extension = if self.positions { 9 } else { 7 };
        let (mut kind, flags, count) = (t.u16(start)?, t.u16(start + 2)?, t.u16(start + 4)? as usize);
        let extended = kind == extension;
        let mut budget = 1usize << 20;
        let mut lookup = Lookup { kind, flags, mark_set: None, first: GlyphSet::default(), subtables: Vec::new() };
        for i in 0..count {
            let mut at = start + t.u16(start + 6 + i * 2)? as usize;
            if extended {
                if t.u16(at)? != 1 {
                    continue;
                }
                let sub = t.u16(at + 2)?;
                // All subtables of a lookup must have the same type.
                if sub == extension || !lookup.subtables.is_empty() && sub != kind {
                    continue;
                }
                kind = sub;
                at = at.checked_add(t.u32(at + 4)? as usize)?;
            }
            // Types 5 and 6 (types 7 and 8 for positions) have their coverage in the first input table.
            let context = kind == if self.positions { 7 } else { 5 };
            let chain = kind == if self.positions { 8 } else { 6 };
            let Some(format) = t.u16(at) else { continue };
            let cover = if context && format == 3 {
                at + 6
            } else if chain && format == 3 {
                at + 4 + t.u16(at + 2)? as usize * 2 + 2
            } else {
                at + 2
            };
            let Some(table) = t.u16(cover).filter(|&o| o != 0).and_then(|o| t.from(at + o as usize)) else { continue };
            let mut first = GlyphSet::default();
            if first.insert_coverage(table, &mut budget).is_none() && budget < 2048 {
                break;
            }
            let words = first.0.len().max(lookup.first.0.len());
            lookup.first.0.resize(words, 0);
            lookup.first.0.iter_mut().zip(&first.0).for_each(|(a, b)| *a |= b);
            lookup.subtables.push(Subtable { at, first });
        }
        lookup.kind = kind;
        if flags & MARK_FILTERING_SET != 0 {
            lookup.mark_set = Some(t.u16(start + 6 + count * 2)?);
        }
        Some(lookup)
    }

    /// The language system for the first script tag that the table has.
    fn language(&self, scripts: &[Tag], languages: &[Tag]) -> Option<&Language> {
        let find = |tag: &Tag| self.scripts.iter().find(|s| s.tag == *tag);
        let script = scripts.iter().find_map(find).or_else(|| [b"DFLT", b"dflt", b"latn"].into_iter().find_map(find))?;
        languages.iter().find_map(|l| script.languages.iter().find(|r| r.0 == *l)).map(|r| &r.1).or(script.default.as_ref())
    }

    pub fn has_script(&self, tags: &[Tag]) -> bool {
        self.scripts.iter().any(|s| tags.contains(&s.tag))
    }

    /// The feature table replacements for these axis values.
    fn feature_variations(&self, coords: &[i16]) -> Option<Data<'_>> {
        let t = self.data();
        if t.u16(2)? < 1 || coords.iter().all(|&c| c == 0) && coords.is_empty() {
            return None;
        }
        let v = t.table32(10)?;
        for i in 0..v.u32(4)?.min(4096) as usize {
            let conditions = v.table32(8 + i * 8);
            let holds = conditions.is_none_or(|c| {
                (0..c.u16(0).unwrap_or(0) as usize).all(|k| {
                    let test = || {
                        let r = c.table32(2 + k * 4)?;
                        let value = coords.get(r.u16(2)? as usize).copied().unwrap_or(0);
                        Some(r.u16(0)? == 1 && value >= r.i16(4)? && value <= r.i16(6)?)
                    };
                    test().unwrap_or(false)
                })
            });
            if holds {
                return v.table32(12 + i * 8);
            }
        }
        None
    }

    /// The lookups of a feature.
    fn feature_lookups(&self, index: u16, replaced: Option<Data>) -> Vec<u16> {
        let read = |f: Data| -> Vec<u16> { (0..f.u16(2).unwrap_or(0) as usize).map_while(|i| f.u16(4 + i * 2)).collect() };
        if let Some(r) = replaced {
            for i in 0..r.u16(4).unwrap_or(0) as usize {
                if r.u16(6 + i * 6) == Some(index)
                    && let Some(f) = r.table32(8 + i * 6)
                {
                    return read(f);
                }
            }
        }
        self.data().table16(6).and_then(|l| l.table16(6 + index as usize * 6)).map_or(Vec::new(), read)
    }
}

/// A subtable of the `kern` table with horizontal kerning.
struct Kern {
    at: usize,
    format: u8,
}

/// All layout tables of a font.
#[derive(Default)]
pub struct LayoutTables {
    gdef: Gdef,
    pub gsub: Option<LayoutTable>,
    pub gpos: Option<LayoutTable>,
    kern_bytes: Vec<u8>,
    kern: Vec<Kern>,
    plans: Mutex<HashMap<PlanKey, Arc<Plan>>>,
}

impl LayoutTables {
    pub fn parse(gsub: &[u8], gpos: &[u8], gdef: &[u8], kern: &[u8], glyphs: u16) -> Self {
        let subtables = read_kern(Data(kern)).unwrap_or_default();
        Self {
            gdef: Gdef::parse(gdef, glyphs).unwrap_or_default(),
            gsub: LayoutTable::parse(gsub, false),
            gpos: LayoutTable::parse(gpos, true),
            kern_bytes: if subtables.is_empty() { Vec::new() } else { kern.to_vec() },
            kern: subtables,
            plans: Mutex::default(),
        }
    }

    pub fn has_glyph_classes(&self) -> bool {
        !self.gdef.classes.is_empty()
    }

    /// The feature tags of both tables, without duplicates.
    pub fn features(&self) -> Vec<Tag> {
        let mut out: Vec<Tag> = self.gsub.iter().chain(&self.gpos).flat_map(|t| t.features.iter().copied()).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Kerning of two glyphs in the `kern` table.
    pub fn kern_pair(&self, left: u16, right: u16) -> i32 {
        let t = Data(&self.kern_bytes);
        let mut sum = 0;
        for k in &self.kern {
            let value = || match k.format {
                0 => {
                    let (mut low, mut high) = (0, t.u16(k.at)? as usize);
                    let wanted = u32::from(left) << 16 | u32::from(right);
                    while low < high {
                        let mid = (low + high) / 2;
                        let at = k.at + 8 + mid * 6;
                        match t.u32(at)?.cmp(&wanted) {
                            std::cmp::Ordering::Equal => return t.i16(at + 4),
                            std::cmp::Ordering::Less => low = mid + 1,
                            std::cmp::Ordering::Greater => high = mid,
                        }
                    }
                    None
                }
                _ => {
                    // Offsets in format 2 count from the start of the subtable header.
                    let start = k.at - 6;
                    let class = |at: usize, glyph: u16| {
                        let c = start + t.u16(at)? as usize;
                        let i = glyph.checked_sub(t.u16(c)?).filter(|&i| Some(i) < t.u16(c + 2))?;
                        t.u16(c + 4 + i as usize * 2)
                    };
                    let (l, r) = (class(k.at + 2, left)?, class(k.at + 4, right)?);
                    let at = l as usize + r as usize;
                    if at < t.u16(k.at + 6)? as usize { None } else { t.i16(start + at) }
                }
            };
            sum += i32::from(value().unwrap_or(0));
        }
        sum
    }

    pub fn has_kern_table(&self) -> bool {
        !self.kern.is_empty()
    }

    /// The class and the mark class of a glyph.
    pub fn glyph_class(&self, glyph: u16) -> Option<(u8, u8)> {
        self.gdef.classes.get(glyph as usize).copied()
    }
}

fn read_kern(t: Data) -> Option<Vec<Kern>> {
    let mut out = Vec::new();
    let new = t.u16(0)? != 0;
    let (count, mut at) = if new { (t.u32(4)? as usize, 8) } else { (t.u16(2)? as usize, 4) };
    for _ in 0..count.min(64) {
        // Windows: version, length, format and flags. Apple: length, flags and format, tuple.
        let (length, format, horizontal, header) = if new {
            let c = t.u16(at + 4)?;
            (t.u32(at)? as usize, c & 0xFF, c & 0xE000 == 0, 8)
        } else {
            let c = t.u16(at + 4)?;
            (t.u16(at + 2)? as usize, c >> 8, c & 0x7 == 1, 6)
        };
        if horizontal && (format == 0 || format == 2 && !new) {
            out.push(Kern { at: at + header, format: format as u8 });
        }
        if length < header {
            break;
        }
        at += length;
    }
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// Plans: which lookups apply to a run

/// Bits in the mask of a glyph. A lookup changes only glyphs with one of its bits.
pub mod mask {
    pub const ALL: u32 = 1;
    pub const FRACTION: u32 = 2;
    pub const NUMERATOR: u32 = 4;
    pub const DENOMINATOR: u32 = 8;
    /// Forms of the Arabic letters: isolated, final, initial, medial.
    pub const FORMS: [u32; 4] = [16, 32, 64, 128];
}

/// A feature for a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Feature {
    pub tag: Tag,
    /// 1 switches the feature on. Larger numbers select one of the alternates.
    pub value: u16,
    pub mask: u32,
    /// Features in a later stage see the result of the stages before.
    pub stage: u8,
    /// A joiner (U+200D) between glyphs stops the rules of this feature.
    pub manual_joiner: bool,
}

impl Feature {
    pub fn new(tag: &Tag, stage: u8) -> Self {
        Self { tag: *tag, value: 1, mask: mask::ALL, stage, manual_joiner: false }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PlanKey {
    pub scripts: Vec<Tag>,
    pub languages: Vec<Tag>,
    pub substitutions: Vec<Feature>,
    pub positions: Vec<Feature>,
    pub coords: Vec<i16>,
}

#[derive(Clone, Copy, Debug)]
struct Step {
    lookup: u16,
    mask: u32,
    value: u16,
    manual_joiner: bool,
    stage: u8,
}

/// The lookups of a run in the order of their use.
#[derive(Default)]
pub struct Plan {
    substitutions: Vec<Step>,
    positions: Vec<Step>,
    /// Tags of the position features that the font has for this script.
    pub has_mark: bool,
    pub has_kern: bool,
    /// The Arabic forms that the font has in `GSUB`.
    pub has_forms: bool,
}

impl LayoutTables {
    pub fn plan(&self, key: PlanKey) -> Arc<Plan> {
        if let Some(p) = self.plans.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
            return p.clone();
        }
        let mut plan = Plan::default();
        let mut found: Vec<Tag> = Vec::new();
        if let Some(t) = &self.gsub {
            plan.substitutions = steps(t, &key, &key.substitutions, &mut found);
            plan.has_forms = found.iter().any(|t| matches!(t, b"init" | b"medi" | b"fina"));
        }
        if let Some(t) = &self.gpos {
            found.clear();
            plan.positions = steps(t, &key, &key.positions, &mut found);
            plan.has_mark = found.contains(b"mark");
            plan.has_kern = found.contains(b"kern");
        }
        let plan = Arc::new(plan);
        let mut cache = self.plans.lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() >= 256 {
            cache.clear();
        }
        cache.insert(key, plan.clone());
        plan
    }
}

fn steps(t: &LayoutTable, key: &PlanKey, features: &[Feature], found: &mut Vec<Tag>) -> Vec<Step> {
    let language = t.language(&key.scripts, &key.languages);
    let replaced = t.feature_variations(&key.coords);
    let mut out: Vec<Step> = Vec::new();
    if let Some(index) = language.and_then(|l| l.required) {
        out.extend(t.feature_lookups(index, replaced).into_iter().map(|lookup| Step { lookup, mask: mask::ALL, value: 1, manual_joiner: false, stage: 0 }));
    }
    for f in features {
        let mut indices: Vec<u16> =
            language.map_or(Vec::new(), |l| l.features.iter().copied().filter(|&i| t.features.get(i as usize) == Some(&f.tag)).collect());
        if indices.is_empty() && matches!(&f.tag, b"vert" | b"vrt2") {
            // Many fonts have the vertical forms only in the tables of another script.
            indices.extend(t.features.iter().position(|x| *x == f.tag).map(|i| i as u16));
        }
        if !indices.is_empty() {
            found.push(f.tag);
        }
        if f.value == 0 {
            continue;
        }
        for i in indices {
            out.extend(t.feature_lookups(i, replaced).into_iter().take(4096).map(|lookup| Step {
                lookup,
                mask: f.mask,
                value: f.value,
                manual_joiner: f.manual_joiner,
                stage: f.stage,
            }));
        }
    }
    // The order in a stage is the order in the lookup list. One lookup runs one time.
    out.sort_by_key(|s| (s.stage, s.lookup));
    out.dedup_by(|b, a| {
        let same = a.stage == b.stage && a.lookup == b.lookup;
        if same {
            a.mask |= b.mask;
            a.manual_joiner |= b.manual_joiner;
            a.value = a.value.max(b.value);
        }
        same
    });
    out
}

// ---------------------------------------------------------------------------------------------
// Application

enum Skip {
    Yes,
    Maybe,
    No,
}

/// What a rule compares with a glyph.
#[derive(Clone, Copy)]
enum Kind<'a> {
    Glyph,
    Class(Option<Data<'a>>),
    /// Offsets of coverage tables from this subtable.
    Coverage(Data<'a>),
}

/// A list of 16-bit values in a rule.
#[derive(Clone, Copy)]
struct Items<'a> {
    data: Data<'a>,
    at: usize,
    count: usize,
    kind: Kind<'a>,
}

impl Items<'_> {
    fn test(&self, i: usize, glyph: u16) -> bool {
        let Some(value) = self.data.u16(self.at + i * 2) else { return false };
        match self.kind {
            Kind::Glyph => value == glyph,
            Kind::Class(t) => t.map_or(0, |t| class_of(t, glyph)) == value,
            Kind::Coverage(base) => value != 0 && base.from(value as usize).is_some_and(|c| coverage(c, glyph).is_some()),
        }
    }
}

/// The settings of the lookup that is in use.
#[derive(Clone, Copy)]
struct Rule {
    flags: u16,
    mark_set: Option<u16>,
    mask: u32,
    value: u16,
    manual_joiner: bool,
    nesting: u8,
}

struct Matched {
    positions: [usize; MAX_CONTEXT],
    count: usize,
    end: usize,
    components: u32,
}

/// A run of glyphs in logical order, with the tables of its font.
pub struct Run<'a> {
    pub glyphs: Vec<Glyph>,
    tables: &'a LayoutTables,
    coords: &'a [i16],
    pub backward: bool,
    pub vertical: bool,
    last_ligature: u16,
    /// Steps that remain. At zero, no more rules apply.
    budget: Cell<i64>,
    longest: usize,
}

impl<'a> Run<'a> {
    pub fn new(tables: &'a LayoutTables, coords: &'a [i16], glyphs: Vec<Glyph>, backward: bool, vertical: bool) -> Self {
        let n = glyphs.len();
        let mut run = Self {
            glyphs,
            tables,
            coords,
            backward,
            vertical,
            last_ligature: 0,
            budget: Cell::new(n as i64 * 4096 + 65_536),
            longest: n.saturating_mul(32).max(1024),
        };
        for i in 0..n {
            run.classify(i, None);
        }
        run
    }

    /// Sets the class of the glyph at `i` from `GDEF`. Without `GDEF`, the character gives the class.
    fn classify(&mut self, i: usize, guess: Option<u8>) {
        let g = &mut self.glyphs[i];
        if self.tables.has_glyph_classes() {
            (g.class, g.mark_class) = self.tables.glyph_class(g.id).unwrap_or((0, 0));
        } else if let Some(class) = guess {
            g.class = class;
        } else if !g.has(flag::SUBSTITUTED) {
            g.class = if g.has(flag::UNICODE_MARK) && !g.has(flag::IGNORABLE) { MARK } else { BASE };
        }
    }

    fn spend(&self, steps: usize) -> bool {
        let left = self.budget.get() - steps as i64;
        self.budget.set(left);
        left > 0
    }

    /// Applies the substitutions of one stage of a plan.
    pub fn substitute(&mut self, plan: &Plan, stage: u8) {
        if let Some(table) = &self.tables.gsub {
            for step in plan.substitutions.iter().filter(|s| s.stage == stage) {
                self.apply_step(table, step);
            }
        }
    }

    pub fn substitution_stages(plan: &Plan) -> u8 {
        plan.substitutions.last().map_or(0, |s| s.stage)
    }

    pub fn position(&mut self, plan: &Plan) {
        if let Some(table) = &self.tables.gpos {
            for step in &plan.positions {
                self.apply_step(table, step);
            }
        }
    }

    fn apply_step(&mut self, table: &'a LayoutTable, step: &Step) {
        let Some(lookup) = table.lookup(step.lookup) else { return };
        let rule = Rule {
            flags: lookup.flags,
            mark_set: lookup.mark_set,
            mask: step.mask,
            value: step.value,
            manual_joiner: step.manual_joiner,
            nesting: 0,
        };
        if !table.positions && lookup.kind == 8 {
            for i in (0..self.glyphs.len()).rev() {
                if self.starts(lookup, &rule, i) {
                    self.apply_lookup(table, lookup, &rule, i);
                }
            }
            return;
        }
        let mut i = 0;
        while i < self.glyphs.len() && self.budget.get() > 0 {
            let next = if self.starts(lookup, &rule, i) { self.apply_lookup(table, lookup, &rule, i) } else { None };
            i = next.unwrap_or(i + 1);
        }
    }

    fn starts(&self, lookup: &Lookup, rule: &Rule, i: usize) -> bool {
        let g = &self.glyphs[i];
        lookup.first.contains(g.id) && g.mask & rule.mask != 0 && self.is_used(rule, g)
    }

    /// Tries the subtables in order. The result is the position after the rule that applied.
    fn apply_lookup(&mut self, table: &'a LayoutTable, lookup: &Lookup, rule: &Rule, i: usize) -> Option<usize> {
        let glyph = self.glyphs.get(i)?.id;
        for sub in &lookup.subtables {
            if !sub.first.contains(glyph) || !self.spend(1) {
                continue;
            }
            let Some(t) = table.data().from(sub.at) else { continue };
            let done = if table.positions {
                match lookup.kind {
                    1 => self.single_position(t, i),
                    2 => self.pair_position(t, rule, i),
                    3 => self.cursive(t, rule, i),
                    4 => self.mark_to_base(t, rule, i, false),
                    5 => self.mark_to_base(t, rule, i, true),
                    6 => self.mark_to_mark(t, rule, i),
                    7 => self.context(table, t, rule, i),
                    8 => self.chain(table, t, rule, i),
                    _ => None,
                }
            } else {
                match lookup.kind {
                    1 => self.single(t, i),
                    2 => self.multiple(t, i),
                    3 => self.alternate(t, rule, i),
                    4 => self.ligature(t, rule, i),
                    5 => self.context(table, t, rule, i),
                    6 => self.chain(table, t, rule, i),
                    8 => self.reverse_chain(t, rule, i),
                    _ => None,
                }
            };
            if done.is_some() {
                return done;
            }
        }
        None
    }

    // --- Matching ---------------------------------------------------------------------------

    /// False for glyphs that the flags of the lookup exclude.
    fn is_used(&self, rule: &Rule, g: &Glyph) -> bool {
        if u16::from(g.class) & rule.flags & 0x0E != 0 {
            return false;
        }
        if g.class != MARK {
            return true;
        }
        if rule.flags & MARK_FILTERING_SET != 0 {
            return rule.mark_set.and_then(|s| self.tables.gdef.mark_sets.get(s as usize)).is_some_and(|s| s.contains(g.id));
        }
        rule.flags & MARK_CLASS == 0 || rule.flags >> 8 == u16::from(g.mark_class)
    }

    fn skip(&self, rule: &Rule, g: &Glyph, context: bool, positions: bool) -> Skip {
        if !self.is_used(rule, g) {
            return Skip::Yes;
        }
        let ignorable = g.has(flag::IGNORABLE) && !g.has(flag::SUBSTITUTED);
        if ignorable
            && (positions || context || !g.has(flag::NON_JOINER))
            && (positions || context || !rule.manual_joiner || !g.has(flag::JOINER))
            && (positions || !g.has(flag::HIDDEN))
        {
            return Skip::Maybe;
        }
        Skip::No
    }

    /// The next glyph that the lookup uses, in one direction. `test` compares it with the rule.
    /// Without a comparison (`None`), each glyph that is not ignorable agrees.
    fn step(&self, rule: &Rule, from: usize, forward: bool, context: bool, positions: bool, test: impl Fn(&Glyph) -> Option<bool>) -> Option<usize> {
        let mut i = from;
        loop {
            i = if forward { i + 1 } else { i.checked_sub(1)? };
            let g = self.glyphs.get(i)?;
            if !self.spend(1) {
                return None;
            }
            let skip = self.skip(rule, g, context, positions);
            if matches!(skip, Skip::Yes) {
                continue;
            }
            let agrees = if !context && g.mask & rule.mask == 0 { Some(false) } else { test(g) };
            if agrees == Some(true) || agrees.is_none() && matches!(skip, Skip::No) {
                return Some(i);
            }
            if matches!(skip, Skip::No) {
                return None;
            }
        }
    }

    /// Matches the glyphs of a rule after the first glyph.
    fn match_input(&self, rule: &Rule, start: usize, items: Items, positions: bool, ligature: bool) -> Option<Matched> {
        if items.count + 1 > MAX_CONTEXT {
            return None;
        }
        let first = &self.glyphs[start];
        let mut m = Matched { positions: [start; MAX_CONTEXT], count: items.count + 1, end: start + 1, components: u32::from(first.components()) };
        // Marks on different components of a ligature must not combine, except when the lookup
        // ignores the ligature between them.
        let mut may_skip_base: Option<bool> = None;
        for i in 0..items.count {
            let at = self.step(rule, m.end - 1, true, false, positions, |g| Some(items.test(i, g.id)))?;
            let g = &self.glyphs[at];
            if ligature && (m.end - 1..at).any(|k| self.glyphs[k + 1].has(flag::BARRIER)) {
                return None;
            }
            if first.lig_id != 0 && first.lig_component != 0 {
                if g.lig_id != first.lig_id || g.lig_component != first.lig_component {
                    let skip = *may_skip_base.get_or_insert_with(|| {
                        (0..start)
                            .rev()
                            .take_while(|&k| self.glyphs[k].lig_id == first.lig_id)
                            .find(|&k| self.glyphs[k].lig_component == 0)
                            .is_some_and(|k| !self.is_used(rule, &self.glyphs[k]))
                    });
                    if !skip {
                        return None;
                    }
                }
            } else if g.lig_id != 0 && g.lig_component != 0 && g.lig_id != first.lig_id {
                return None;
            }
            m.components += u32::from(g.components());
            m.positions[i + 1] = at;
            m.end = at + 1;
        }
        Some(m)
    }

    /// Matches glyphs before or after the input. The result is the position of the last glyph.
    fn match_around(&self, rule: &Rule, from: usize, forward: bool, items: Items, positions: bool) -> Option<usize> {
        let mut at = from;
        for i in 0..items.count {
            at = self.step(rule, at, forward, true, positions, |g| Some(items.test(i, g.id)))?;
        }
        Some(at)
    }

    /// Marks the glyphs from `start` to `end`: a line break inside them needs new shaping.
    fn unsafe_to_break(&mut self, start: usize, end: usize) {
        let end = end.min(self.glyphs.len());
        if start + 1 >= end {
            return;
        }
        let lowest = self.glyphs[start..end].iter().map(|g| g.cluster).min().unwrap_or(0);
        for g in &mut self.glyphs[start..end] {
            if g.cluster != lowest {
                g.flags |= flag::UNSAFE;
            }
        }
    }

    fn merge_clusters(&mut self, start: usize, end: usize) {
        let end = end.min(self.glyphs.len());
        if start + 1 >= end {
            return;
        }
        let lowest = self.glyphs[start..end].iter().map(|g| g.cluster).min().unwrap_or(0);
        // Glyphs of the same character stay together.
        let (first, last) = (self.glyphs[start].cluster, self.glyphs[end - 1].cluster);
        let mut from = start;
        let mut to = end;
        while from > 0 && self.glyphs[from - 1].cluster == first {
            from -= 1;
        }
        while to < self.glyphs.len() && self.glyphs[to].cluster == last {
            to += 1;
        }
        self.glyphs[from..to].iter_mut().for_each(|g| g.cluster = lowest);
    }

    // --- Substitution -----------------------------------------------------------------------

    fn replace(&mut self, i: usize, glyph: u16, guess: Option<u8>) {
        self.glyphs[i].id = glyph;
        self.glyphs[i].flags |= flag::SUBSTITUTED;
        self.classify(i, guess);
    }

    fn single(&mut self, t: Data, i: usize) -> Option<usize> {
        let glyph = self.glyphs[i].id;
        let index = coverage(t.table16(2)?, glyph)?;
        let new = match t.u16(0)? {
            1 => glyph.wrapping_add(t.u16(4)?),
            2 if index < t.u16(4)? as usize => t.u16(6 + index * 2)?,
            _ => return None,
        };
        self.replace(i, new, None);
        Some(i + 1)
    }

    fn multiple(&mut self, t: Data, i: usize) -> Option<usize> {
        let index = coverage(t.table16(2)?, self.glyphs[i].id)?;
        if index >= t.u16(4)? as usize {
            return None;
        }
        let sequence = t.table16(6 + index * 2)?;
        let count = sequence.u16(0)? as usize;
        let ids = (0..count).map(|k| sequence.u16(2 + k * 2)).collect::<Option<Vec<u16>>>()?;
        match count {
            0 => {
                // The characters of a removed glyph belong to the glyph before or after it.
                let cluster = self.glyphs[i].cluster;
                let alone = !self.glyphs.iter().enumerate().any(|(k, g)| k != i && g.cluster == cluster);
                self.glyphs.remove(i);
                if alone && i == 0 && !self.glyphs.is_empty() {
                    let old = self.glyphs[0].cluster;
                    self.glyphs.iter_mut().take_while(|g| g.cluster == old).for_each(|g| g.cluster = cluster);
                }
                Some(i)
            }
            1 => {
                self.replace(i, ids[0], None);
                Some(i + 1)
            }
            _ => {
                if self.glyphs.len() + count > self.longest || !self.spend(count) {
                    return None;
                }
                let guess = if self.glyphs[i].class == LIGATURE { Some(BASE) } else { None };
                let source = self.glyphs[i];
                self.glyphs.splice(i..i + 1, std::iter::repeat_n(source, count));
                for (k, id) in ids.into_iter().enumerate() {
                    let g = &mut self.glyphs[i + k];
                    if g.lig_id == 0 {
                        g.lig_component = (k & 0x0F) as u8;
                    }
                    g.flags |= flag::MULTIPLIED;
                    if k > 0 {
                        g.flags &= !flag::BARRIER;
                    }
                    self.replace(i + k, id, guess);
                }
                Some(i + count)
            }
        }
    }

    fn alternate(&mut self, t: Data, rule: &Rule, i: usize) -> Option<usize> {
        let index = coverage(t.table16(2)?, self.glyphs[i].id)?;
        if index >= t.u16(4)? as usize {
            return None;
        }
        let set = t.table16(6 + index * 2)?;
        let number = rule.value as usize;
        if number == 0 || number > set.u16(0)? as usize {
            return None;
        }
        self.replace(i, set.u16(number * 2)?, None);
        Some(i + 1)
    }

    fn ligature(&mut self, t: Data, rule: &Rule, i: usize) -> Option<usize> {
        let index = coverage(t.table16(2)?, self.glyphs[i].id)?;
        if index >= t.u16(4)? as usize {
            return None;
        }
        let set = t.table16(6 + index * 2)?;
        for k in 0..set.u16(0)? as usize {
            let Some(l) = set.table16(2 + k * 2) else { continue };
            let (Some(glyph), Some(count)) = (l.u16(0), l.u16(2)) else { continue };
            if count == 0 {
                continue;
            }
            if count == 1 {
                self.replace(i, glyph, None);
                return Some(i + 1);
            }
            let items = Items { data: l, at: 4, count: count as usize - 1, kind: Kind::Glyph };
            if let Some(m) = self.match_input(rule, i, items, false, true) {
                return Some(self.join(&m, glyph));
            }
        }
        None
    }

    /// Replaces the matched glyphs with one ligature glyph.
    fn join(&mut self, m: &Matched, glyph: u16) -> usize {
        let at = &m.positions[..m.count];
        let start = at[0];
        self.merge_clusters(start, m.end);
        let marks_after = at[1..].iter().all(|&p| self.glyphs[p].is_mark());
        let is_mark = marks_after && self.glyphs[start].is_mark();
        let is_base = marks_after && self.glyphs[start].class == BASE;
        let is_ligature = !is_mark && !is_base;
        let id = if is_ligature {
            self.last_ligature = self.last_ligature.wrapping_add(1).max(1);
            self.last_ligature
        } else {
            0
        };
        let mut last_id = self.glyphs[start].lig_id;
        let mut last_count = u32::from(self.glyphs[start].components());
        let mut so_far = last_count;
        let component = |own: u8, last_count: u32, so_far: u32| {
            let own = if own == 0 { last_count } else { u32::from(own) };
            (so_far - last_count + own.min(last_count)).min(255) as u8
        };
        // Marks between the components belong to the component before them.
        for w in 1..m.count {
            for k in at[w - 1] + 1..at[w] {
                if is_ligature {
                    let g = &mut self.glyphs[k];
                    g.lig_component = component(g.lig_component, last_count, so_far);
                    g.lig_id = id;
                    g.lig_count = 0;
                }
            }
            let g = &self.glyphs[at[w]];
            last_id = g.lig_id;
            last_count = u32::from(g.components());
            so_far += last_count;
        }
        if !is_mark && last_id != 0 {
            for g in &mut self.glyphs[m.end..] {
                if g.lig_id != last_id || g.lig_component == 0 {
                    break;
                }
                g.lig_component = component(g.lig_component, last_count, so_far);
                g.lig_id = id;
            }
        }
        if is_ligature {
            let g = &mut self.glyphs[start];
            g.lig_id = id;
            g.lig_component = 0;
            g.lig_count = m.components.min(255) as u8;
            g.flags &= !flag::UNICODE_MARK;
        }
        self.glyphs[start].flags = self.glyphs[start].flags & !flag::MULTIPLIED | flag::LIGATED;
        self.replace(start, glyph, is_ligature.then_some(LIGATURE));
        // Remove the other components.
        let mut keep = at[1..].iter().copied().peekable();
        let mut index = start + 1;
        let mut write = start + 1;
        while index < m.end {
            if keep.peek() == Some(&index) {
                keep.next();
            } else {
                self.glyphs[write] = self.glyphs[index];
                write += 1;
            }
            index += 1;
        }
        self.glyphs.drain(write..m.end);
        write
    }

    fn reverse_chain(&mut self, t: Data, rule: &Rule, i: usize) -> Option<usize> {
        let index = coverage(t.table16(2)?, self.glyphs[i].id)?;
        let back = Items { data: t, at: 6, count: t.u16(4)? as usize, kind: Kind::Coverage(t) };
        let at = back.at + back.count * 2;
        let ahead = Items { data: t, at: at + 2, count: t.u16(at)? as usize, kind: Kind::Coverage(t) };
        let at = ahead.at + ahead.count * 2;
        if index >= t.u16(at)? as usize {
            return None;
        }
        let glyph = t.u16(at + 2 + index * 2)?;
        let first = self.match_around(rule, i, false, back, false)?;
        let last = self.match_around(rule, i, true, ahead, false)?;
        self.unsafe_to_break(first, last + 1);
        self.replace(i, glyph, None);
        Some(i + 1)
    }

    // --- Contextual rules -------------------------------------------------------------------

    fn context(&mut self, table: &'a LayoutTable, t: Data<'a>, rule: &Rule, i: usize) -> Option<usize> {
        let glyph = self.glyphs[i].id;
        let none = Items { data: t, at: 0, count: 0, kind: Kind::Glyph };
        let format = t.u16(0)?;
        if format == 3 {
            let count = (t.u16(2)? as usize).checked_sub(1)?;
            let input = Items { data: t, at: 8, count, kind: Kind::Coverage(t) };
            return self.apply_sequence(table, rule, i, none, input, none, (t, 8 + count * 2, t.u16(4)? as usize));
        }
        let index = coverage(t.table16(2)?, glyph)?;
        let (kind, set) = match format {
            1 if index < t.u16(4)? as usize => (Kind::Glyph, t.table16(6 + index * 2)?),
            2 => {
                let classes = t.table16(4);
                let class = classes.map_or(0, |c| class_of(c, glyph)) as usize;
                if class >= t.u16(6)? as usize {
                    return None;
                }
                (Kind::Class(classes), t.table16(8 + class * 2)?)
            }
            _ => return None,
        };
        for k in 0..set.u16(0)? as usize {
            let Some(r) = set.table16(2 + k * 2) else { continue };
            let (Some(count), Some(records)) = (r.u16(0).and_then(|c| c.checked_sub(1)), r.u16(2)) else { continue };
            let input = Items { data: r, at: 4, count: count as usize, kind };
            let done = self.apply_sequence(table, rule, i, none, input, none, (r, 4 + count as usize * 2, records as usize));
            if done.is_some() {
                return done;
            }
            if !self.spend(1) {
                return None;
            }
        }
        None
    }

    fn chain(&mut self, table: &'a LayoutTable, t: Data<'a>, rule: &Rule, i: usize) -> Option<usize> {
        let glyph = self.glyphs[i].id;
        let format = t.u16(0)?;
        // The three lists of a rule and its records. `first` is 1 when the list of the input
        // does not contain the first glyph.
        let read = |r: Data<'a>, at: usize, kinds: [Kind<'a>; 3], first: usize| {
            let back = Items { data: r, at: at + 2, count: r.u16(at)? as usize, kind: kinds[0] };
            let at = back.at + back.count * 2;
            let count = (r.u16(at)? as usize).checked_sub(1)?;
            let input = Items { data: r, at: at + 4 - first * 2, count, kind: kinds[1] };
            let at = input.at + count * 2;
            let ahead = Items { data: r, at: at + 2, count: r.u16(at)? as usize, kind: kinds[2] };
            let at = ahead.at + ahead.count * 2;
            Some((back, input, ahead, (r, at + 2, r.u16(at)? as usize)))
        };
        if format == 3 {
            let (back, input, ahead, records) = read(t, 2, [Kind::Coverage(t); 3], 0)?;
            return self.apply_sequence(table, rule, i, back, input, ahead, records);
        }
        let index = coverage(t.table16(2)?, glyph)?;
        let (kinds, set) = match format {
            1 if index < t.u16(4)? as usize => ([Kind::Glyph; 3], t.table16(6 + index * 2)?),
            2 => {
                let classes = [t.table16(4), t.table16(6), t.table16(8)];
                let class = classes[1].map_or(0, |c| class_of(c, glyph)) as usize;
                if class >= t.u16(10)? as usize {
                    return None;
                }
                (classes.map(Kind::Class), t.table16(12 + class * 2)?)
            }
            _ => return None,
        };
        for k in 0..set.u16(0)? as usize {
            let Some((back, input, ahead, records)) = set.table16(2 + k * 2).and_then(|r| read(r, 0, kinds, 1)) else { continue };
            let done = self.apply_sequence(table, rule, i, back, input, ahead, records);
            if done.is_some() {
                return done;
            }
            if !self.spend(1) {
                return None;
            }
        }
        None
    }

    /// Matches a sequence with its context, and applies the nested lookups.
    #[allow(clippy::too_many_arguments)]
    fn apply_sequence(
        &mut self,
        table: &'a LayoutTable,
        rule: &Rule,
        i: usize,
        back: Items,
        input: Items,
        ahead: Items,
        records: (Data, usize, usize),
    ) -> Option<usize> {
        let positions = table.positions;
        let mut m = self.match_input(rule, i, input, positions, false)?;
        let last = self.match_around(rule, m.end - 1, true, ahead, positions)?;
        let first = self.match_around(rule, i, false, back, positions)?;
        self.unsafe_to_break(first, last + 1);
        let (data, at, count) = records;
        for r in 0..count {
            let (Some(sequence), Some(index)) = (data.u16(at + r * 4), data.u16(at + 2 + r * 4)) else { break };
            let sequence = sequence as usize;
            if sequence >= m.count || m.positions[sequence] >= self.glyphs.len() || rule.nesting >= MAX_NESTING || !self.spend(1) {
                continue;
            }
            let Some(lookup) = table.lookup(index) else { continue };
            let place = m.positions[sequence];
            let before = self.glyphs.len();
            let nested = Rule { flags: lookup.flags, mark_set: lookup.mark_set, nesting: rule.nesting + 1, ..*rule };
            if !positions && lookup.kind == 8 && rule.nesting > 0 {
                continue;
            }
            if self.apply_lookup(table, lookup, &nested, place).is_none() {
                continue;
            }
            let mut delta = self.glyphs.len() as isize - before as isize;
            if delta == 0 {
                continue;
            }
            // The nested rule changed the number of glyphs. Correct the positions after it.
            let mut end = m.end as isize + delta;
            if end < place as isize {
                delta += place as isize - end;
                end = place as isize;
            }
            m.end = end as usize;
            let next = sequence + 1;
            let list: Vec<usize> = m.positions[..m.count].to_vec();
            let mut new = list[..next].to_vec();
            if delta > 0 {
                if delta as usize + m.count > MAX_CONTEXT {
                    break;
                }
                for _ in 0..delta {
                    new.push(new[new.len() - 1] + 1);
                }
                new.extend(list[next..].iter().map(|p| p + delta as usize));
            } else {
                let removed = delta.unsigned_abs().min(m.count - next);
                new.extend(list[next + removed..].iter().map(|p| p.saturating_sub(delta.unsigned_abs())));
            }
            m.count = new.len();
            m.positions[..m.count].copy_from_slice(&new);
        }
        Some(m.end.max(i + 1).min(self.glyphs.len()))
    }

    // --- Positions --------------------------------------------------------------------------

    /// The change of a value for the axis values of a variable font.
    fn device(&self, base: Data, at: usize) -> i32 {
        if self.coords.is_empty() {
            return 0;
        }
        let read = || {
            let d = base.table16(at)?;
            if d.u16(4)? != 0x8000 { None } else { self.tables.gdef.delta(d.u16(0)?, d.u16(2)?, self.coords) }
        };
        read().map_or(0, |v| v.round() as i32)
    }

    /// Adds a value record to the position of a glyph. The result is true when the record has a
    /// value that is not zero.
    fn add_value(&mut self, base: Data, at: usize, format: u16, i: usize) -> Option<bool> {
        let mut values = [0i32; 4];
        let mut p = at;
        for (k, v) in values.iter_mut().enumerate() {
            if format >> k & 1 == 1 {
                *v = i32::from(base.i16(p)?);
                p += 2;
            }
        }
        for (k, v) in values.iter_mut().enumerate() {
            if format >> (k + 4) & 1 == 1 {
                *v += self.device(base, p);
                p += 2;
            }
        }
        let g = &mut self.glyphs[i];
        g.x_offset += values[0];
        g.y_offset += values[1];
        if self.vertical {
            // Vertical advances grow downward, and font units grow upward.
            g.y_advance -= values[3];
        } else {
            g.x_advance += values[2];
        }
        Some(values.iter().any(|&v| v != 0))
    }

    fn single_position(&mut self, t: Data, i: usize) -> Option<usize> {
        let index = coverage(t.table16(2)?, self.glyphs[i].id)?;
        let format = t.u16(4)?;
        let at = match t.u16(0)? {
            1 => 6,
            2 if index < t.u16(6)? as usize => 8 + index * record_size(format),
            _ => return None,
        };
        self.add_value(t, at, format, i)?;
        Some(i + 1)
    }

    fn pair_position(&mut self, t: Data, rule: &Rule, i: usize) -> Option<usize> {
        let first = self.glyphs[i].id;
        let index = coverage(t.table16(2)?, first)?;
        let next = self.step(rule, i, true, false, true, |_| None)?;
        let second = self.glyphs[next].id;
        let (format1, format2) = (t.u16(4)?, t.u16(6)?);
        let (size1, size2) = (record_size(format1), record_size(format2));
        let (base, at) = match t.u16(0)? {
            1 => {
                if index >= t.u16(8)? as usize {
                    return None;
                }
                let set = t.table16(10 + index * 2)?;
                let size = 2 + size1 + size2;
                let (mut low, mut high) = (0, set.u16(0)? as usize);
                loop {
                    if low >= high {
                        return None;
                    }
                    let mid = (low + high) / 2;
                    match set.u16(2 + mid * size)?.cmp(&second) {
                        std::cmp::Ordering::Equal => break (set, 4 + mid * size),
                        std::cmp::Ordering::Less => low = mid + 1,
                        std::cmp::Ordering::Greater => high = mid,
                    }
                }
            }
            2 => {
                let class1 = t.table16(8).map_or(0, |c| class_of(c, first)) as usize;
                let class2 = t.table16(10).map_or(0, |c| class_of(c, second)) as usize;
                let (count1, count2) = (t.u16(12)? as usize, t.u16(14)? as usize);
                if class1 >= count1 || class2 >= count2 {
                    return None;
                }
                (t, 16 + (class1 * count2 + class2) * (size1 + size2))
            }
            _ => return None,
        };
        let a = self.add_value(base, at, format1, i)?;
        let b = self.add_value(base, at + size1, format2, next)?;
        if a || b {
            self.unsafe_to_break(i, next + 1);
        }
        Some(if format2 != 0 { next + 1 } else { next })
    }

    fn anchor(&self, base: Data, at: usize) -> Option<(i32, i32)> {
        let a = base.table16(at)?;
        let (x, y) = (i32::from(a.i16(2)?), i32::from(a.i16(4)?));
        Some(match a.u16(0)? {
            1 | 2 => (x, y),
            3 => (x + self.device(a, 6), y + self.device(a, 8)),
            _ => return None,
        })
    }

    fn cursive(&mut self, t: Data, rule: &Rule, i: usize) -> Option<usize> {
        let cover = t.table16(2)?;
        let count = t.u16(4)? as usize;
        let entry = self.anchor(t, 6 + coverage(cover, self.glyphs[i].id).filter(|&k| k < count)? * 4)?;
        let before = self.step(rule, i, false, false, true, |_| None)?;
        let exit = self.anchor(t, 8 + coverage(cover, self.glyphs[before].id).filter(|&k| k < count)? * 4)?;
        self.unsafe_to_break(before, i + 1);
        let g = &mut self.glyphs;
        if self.vertical {
            g[before].y_advance = exit.1 + g[before].y_offset;
            let d = entry.1 + g[i].y_offset;
            g[i].y_advance -= d;
            g[i].y_offset -= d;
        } else if self.backward {
            let d = exit.0 + g[before].x_offset;
            g[before].x_advance -= d;
            g[before].x_offset -= d;
            g[i].x_advance = entry.0 + g[i].x_offset;
        } else {
            g[before].x_advance = exit.0 + g[before].x_offset;
            let d = entry.0 + g[i].x_offset;
            g[i].x_advance -= d;
            g[i].x_offset -= d;
        }
        // One glyph is attached to the other. The flag of the lookup selects which end of the
        // chain stays on the baseline.
        let (mut child, mut parent) = (before, i);
        let (mut x, mut y) = (entry.0 - exit.0, entry.1 - exit.1);
        if rule.flags & RIGHT_TO_LEFT == 0 {
            (child, parent) = (parent, child);
            (x, y) = (-x, -y);
        }
        self.reverse_chain_of(child, parent);
        let g = &mut self.glyphs;
        g[child].cursive = true;
        g[child].attached = parent as i32 - child as i32;
        if self.vertical {
            g[child].x_offset = x;
        } else {
            g[child].y_offset = y;
        }
        if g[parent].attached == -g[child].attached {
            g[parent].attached = 0;
            if self.vertical {
                g[parent].x_offset = 0;
            } else {
                g[parent].y_offset = 0;
            }
        }
        Some(i + 1)
    }

    /// Turns the direction of a cursive chain, so that `start` can get a new parent.
    fn reverse_chain_of(&mut self, start: usize, new_parent: usize) {
        let mut path = Vec::new();
        let mut i = start;
        while self.glyphs[i].attached != 0 && self.glyphs[i].cursive && path.len() < self.glyphs.len() {
            let next = i as i64 + i64::from(self.glyphs[i].attached);
            path.push((i, self.glyphs[i].attached, if self.vertical { self.glyphs[i].x_offset } else { self.glyphs[i].y_offset }));
            self.glyphs[i].attached = 0;
            if next == new_parent as i64 || next < 0 || next as usize >= self.glyphs.len() {
                // The new parent is in the chain. The rest of the chain keeps its direction.
                path.pop();
                break;
            }
            i = next as usize;
        }
        for (i, attached, offset) in path {
            let j = (i as i64 + i64::from(attached)) as usize;
            if self.vertical {
                self.glyphs[j].x_offset = -offset;
            } else {
                self.glyphs[j].y_offset = -offset;
            }
            self.glyphs[j].attached = -attached;
            self.glyphs[j].cursive = true;
        }
    }

    /// Attaches a mark to the base glyph or to the ligature before it.
    fn mark_to_base(&mut self, t: Data, rule: &Rule, i: usize, ligature: bool) -> Option<usize> {
        let mark = coverage(t.table16(2)?, self.glyphs[i].id)?;
        let bases = t.table16(4)?;
        let no_marks = Rule { flags: u16::from(MARK), mark_set: None, ..*rule };
        let mut from = i;
        let base = loop {
            let at = self.step(&no_marks, from, false, false, true, |_| None)?;
            // Only the first glyph of a sequence from one character can be the base.
            let g = &self.glyphs[at];
            let follows = at > 0 && g.has(flag::MULTIPLIED) && g.lig_component != 0 && {
                let p = &self.glyphs[at - 1];
                !p.is_mark() && p.has(flag::MULTIPLIED) && p.lig_id == g.lig_id && p.lig_component + 1 == g.lig_component
            };
            if ligature || !follows || coverage(bases, g.id).is_some() {
                break at;
            }
            from = at;
        };
        let index = coverage(bases, self.glyphs[base].id)?;
        let classes = t.u16(6)? as usize;
        let array = t.table16(10)?;
        if index >= array.u16(0)? as usize {
            return None;
        }
        if !ligature {
            return self.attach(t.table16(8)?, mark, array, 2 + index * classes * 2, classes, i, base);
        }
        let parts = array.table16(2 + index * 2)?;
        let count = parts.u16(0)? as usize;
        let (g, m) = (&self.glyphs[base], &self.glyphs[i]);
        let component = if g.lig_id != 0 && g.lig_id == m.lig_id && m.lig_component > 0 { (m.lig_component as usize).min(count) } else { count };
        self.attach(t.table16(8)?, mark, parts, 2 + component.checked_sub(1)? * classes * 2, classes, i, base)
    }

    fn mark_to_mark(&mut self, t: Data, rule: &Rule, i: usize) -> Option<usize> {
        let mark = coverage(t.table16(2)?, self.glyphs[i].id)?;
        let all = Rule { flags: rule.flags & !0x0E, ..*rule };
        let before = self.step(&all, i, false, false, true, |_| None)?;
        let (a, b) = (&self.glyphs[i], &self.glyphs[before]);
        if !b.is_mark() {
            return None;
        }
        let together = if a.lig_id == b.lig_id {
            a.lig_id == 0 || a.lig_component == b.lig_component
        } else {
            a.lig_id > 0 && a.lig_component == 0 || b.lig_id > 0 && b.lig_component == 0
        };
        if !together {
            return None;
        }
        let index = coverage(t.table16(4)?, b.id)?;
        let classes = t.u16(6)? as usize;
        let array = t.table16(10)?;
        if index >= array.u16(0)? as usize {
            return None;
        }
        self.attach(t.table16(8)?, mark, array, 2 + index * classes * 2, classes, i, before)
    }

    /// Puts the anchor of a mark on the anchor of its base.
    #[allow(clippy::too_many_arguments)]
    fn attach(&mut self, marks: Data, mark: usize, bases: Data, row: usize, classes: usize, i: usize, base: usize) -> Option<usize> {
        if mark >= marks.u16(0)? as usize {
            return None;
        }
        let class = marks.u16(2 + mark * 4)? as usize;
        if class >= classes {
            return None;
        }
        let target = self.anchor(bases, row + class * 2)?;
        let own = self.anchor(marks, 4 + mark * 4)?;
        self.unsafe_to_break(base, i + 1);
        let g = &mut self.glyphs[i];
        g.x_offset = target.0 - own.0;
        g.y_offset = target.1 - own.1;
        g.cursive = false;
        g.attached = base as i32 - i as i32;
        Some(i + 1)
    }

    /// Applies the `kern` table. The table describes pairs in visual order.
    pub fn apply_kern_table(&mut self) {
        let rule = Rule { flags: u16::from(MARK), mark_set: None, mask: mask::ALL, value: 1, manual_joiner: false, nesting: 0 };
        let mut i = 0;
        while i < self.glyphs.len() {
            let Some(next) = (if self.is_used(&rule, &self.glyphs[i]) { self.step(&rule, i, true, false, true, |_| None) } else { None }) else {
                i += 1;
                continue;
            };
            let (a, b) = if self.backward { (next, i) } else { (i, next) };
            let kern = self.tables.kern_pair(self.glyphs[a].id, self.glyphs[b].id);
            if kern != 0 {
                let half = kern >> 1;
                self.glyphs[a].x_advance += half;
                self.glyphs[b].x_advance += kern - half;
                self.glyphs[b].x_offset += kern - half;
                self.unsafe_to_break(i, next + 1);
            }
            i = next;
        }
    }

    /// Changes the offsets of attached glyphs to distances from their own origin.
    pub fn finish_attachments(&mut self) {
        for i in 0..self.glyphs.len() {
            // Follow the chain to its root, and then resolve it from the root to this glyph.
            let mut path = Vec::new();
            let mut k = i;
            while self.glyphs[k].attached != 0 && path.len() < 64 {
                path.push((k, self.glyphs[k].attached));
                let next = k as i64 + i64::from(self.glyphs[k].attached);
                self.glyphs[k].attached = 0;
                if next < 0 || next as usize >= self.glyphs.len() {
                    path.pop();
                    break;
                }
                k = next as usize;
            }
            for &(k, attached) in path.iter().rev() {
                let j = (k as i64 + i64::from(attached)) as usize;
                let parent = self.glyphs[j];
                if self.glyphs[k].cursive {
                    if self.vertical {
                        self.glyphs[k].x_offset += parent.x_offset;
                    } else {
                        self.glyphs[k].y_offset += parent.y_offset;
                    }
                    continue;
                }
                let (mut x, mut y) = (parent.x_offset, parent.y_offset);
                if j < k {
                    if self.backward {
                        for g in &self.glyphs[j + 1..=k] {
                            x += g.x_advance;
                            y += g.y_advance;
                        }
                    } else {
                        for g in &self.glyphs[j..k] {
                            x -= g.x_advance;
                            y -= g.y_advance;
                        }
                    }
                }
                self.glyphs[k].x_offset += x;
                self.glyphs[k].y_offset += y;
            }
        }
    }
}

fn record_size(format: u16) -> usize {
    (format & 0xFF).count_ones() as usize * 2
}
