//! Character properties, grapheme clusters, words, and canonical composition.
//!
//! The data comes from the Unicode Character Database (see `unicode_tables.pl`). The first use
//! of a property expands its run table into blocks, so that one lookup is two array reads.

use std::collections::HashMap;
use std::sync::LazyLock;

use super::unicode_tables as data;

const SYMBOLS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz!#$%&*+,-./:;<=>?@^_|~";
/// Code points below this limit use the block table. The other code points use the run list.
const BLOCK_LIMIT: u32 = 0x20000;

/// A property with one byte for each code point.
struct RunMap {
    index: Vec<u16>,
    blocks: Vec<[u8; 128]>,
    /// First code point and value of each run, in order.
    runs: Vec<(u32, u8)>,
}

impl RunMap {
    /// Reads a run table. Each value has `width` symbols.
    fn parse(table: &str, width: usize) -> Self {
        let b = table.as_bytes();
        let symbol = |c: u8| SYMBOLS.iter().position(|&s| s == c).unwrap_or(0) as u32;
        let (mut runs, mut at, mut c) = (Vec::new(), 0, 0u32);
        while at + width <= b.len() {
            let value = b[at..at + width].iter().fold(0, |v, &s| v * 52 + symbol(s));
            at += width;
            let mut n = 0u32;
            while at < b.len() && b[at].is_ascii_digit() {
                n = n.saturating_mul(10).saturating_add((b[at] - b'0') as u32);
                at += 1;
            }
            runs.push((c, value as u8));
            c = c.saturating_add(n.max(1));
        }
        let mut blocks: Vec<[u8; 128]> = Vec::new();
        let mut index = Vec::with_capacity((BLOCK_LIMIT / 128) as usize);
        let mut known: HashMap<[u8; 128], u16> = HashMap::new();
        let mut run = 0;
        for block in 0..BLOCK_LIMIT / 128 {
            let mut values = [0u8; 128];
            for (i, v) in values.iter_mut().enumerate() {
                let c = block * 128 + i as u32;
                while run + 1 < runs.len() && runs[run + 1].0 <= c {
                    run += 1;
                }
                *v = runs[run].1;
            }
            index.push(*known.entry(values).or_insert_with(|| {
                blocks.push(values);
                (blocks.len() - 1) as u16
            }));
        }
        Self { index, blocks, runs }
    }

    fn get(&self, c: char) -> u8 {
        let c = c as u32;
        if c < BLOCK_LIMIT {
            return self.blocks[self.index[(c >> 7) as usize] as usize][(c & 127) as usize];
        }
        let i = self.runs.partition_point(|r| r.0 <= c);
        self.runs[i.saturating_sub(1)].1
    }
}

macro_rules! property {
    ($name:ident, $table:ident, $width:expr) => {
        static $name: LazyLock<RunMap> = LazyLock::new(|| RunMap::parse(data::$table, $width));
    };
}
property!(BIDI, BIDI, 1);
property!(LINE_BREAK, LINE_BREAK, 1);
property!(GRAPHEME, GRAPHEME, 1);
property!(SCRIPT, SCRIPT, 2);
property!(JOINING, JOINING, 1);
property!(VERTICAL, VERTICAL, 1);
property!(CATEGORY, CATEGORY, 1);
property!(COMBINING, COMBINING, 1);

// ---------------------------------------------------------------------------------------------
// Bidirectional class

/// Bidirectional class of a character (UAX 9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bidi {
    L,
    R,
    AL,
    EN,
    ES,
    ET,
    AN,
    CS,
    NSM,
    BN,
    B,
    S,
    WS,
    ON,
    LRE,
    LRO,
    RLE,
    RLO,
    PDF,
    LRI,
    RLI,
    FSI,
    PDI,
}

pub const BIDI_CLASSES: [Bidi; 23] = {
    use Bidi::*;
    [L, R, AL, EN, ES, ET, AN, CS, NSM, BN, B, S, WS, ON, LRE, LRO, RLE, RLO, PDF, LRI, RLI, FSI, PDI]
};

pub fn bidi_class(c: char) -> Bidi {
    BIDI_CLASSES[(BIDI.get(c) as usize).min(BIDI_CLASSES.len() - 1)]
}

/// The mirrored form of a character for right-to-left text.
pub fn mirrored(c: char) -> Option<char> {
    static MAP: LazyLock<HashMap<char, char>> = LazyLock::new(|| pairs(data::MIRROR).flat_map(|(a, b)| [(a, b), (b, a)]).collect());
    MAP.get(&c).copied()
}

/// For a paired bracket: true for an opening bracket, and the character that identifies the pair.
pub fn bracket(c: char) -> Option<(bool, char)> {
    static MAP: LazyLock<HashMap<char, (bool, char)>> = LazyLock::new(|| {
        pairs(data::BRACKETS)
            .flat_map(|(open, close)| {
                // U+2329 and U+232A are canonically equivalent to U+3008 and U+3009.
                let id = if open == '\u{2329}' { '\u{3008}' } else { open };
                [(open, (true, id)), (close, (false, id))]
            })
            .collect()
    });
    MAP.get(&c).copied()
}

fn base36(s: &str) -> i64 {
    i64::from_str_radix(s, 36).unwrap_or(0)
}

/// Reads pairs of characters: difference to the previous first character, difference in the pair.
fn pairs(table: &'static str) -> impl Iterator<Item = (char, char)> {
    let mut last = 0i64;
    table.split(',').filter_map(move |e| {
        let (a, b) = e.split_once(' ')?;
        last += base36(a);
        Some((char::from_u32(last as u32)?, char::from_u32((last + base36(b)) as u32)?))
    })
}

// ---------------------------------------------------------------------------------------------
// Scripts

/// A script. The value is the index in the script table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Script(pub u8);

impl Script {
    pub const COMMON: Script = Script(0);
    pub const INHERITED: Script = Script(1);
    pub const UNKNOWN: Script = Script(2);
    pub const LATIN: Script = Script::from_code("Latn");
    pub const GREEK: Script = Script::from_code("Grek");
    pub const CYRILLIC: Script = Script::from_code("Cyrl");
    pub const HEBREW: Script = Script::from_code("Hebr");
    pub const ARABIC: Script = Script::from_code("Arab");
    pub const HAN: Script = Script::from_code("Hani");
    pub const HIRAGANA: Script = Script::from_code("Hira");
    pub const KATAKANA: Script = Script::from_code("Kana");
    pub const HANGUL: Script = Script::from_code("Hang");
    pub const BOPOMOFO: Script = Script::from_code("Bopo");
    pub const THAI: Script = Script::from_code("Thai");
    pub const LAO: Script = Script::from_code("Laoo");

    /// Finds a script by its ISO 15924 code. Each code has four letters.
    pub const fn from_code(code: &str) -> Script {
        let (names, code) = (data::SCRIPT_NAMES.as_bytes(), code.as_bytes());
        let mut i = 0;
        while i + 4 <= names.len() {
            if names[i] == code[0] && names[i + 1] == code[1] && names[i + 2] == code[2] && names[i + 3] == code[3] {
                return Script((i / 5) as u8);
            }
            i += 5;
        }
        Script::UNKNOWN
    }

    pub fn code(self) -> &'static str {
        data::SCRIPT_NAMES.split(' ').nth(self.0 as usize).unwrap_or("Zzzz")
    }

    /// The English name, for messages.
    pub fn label(self) -> String {
        data::SCRIPT_LABELS.split(' ').nth(self.0 as usize).unwrap_or("Unknown").replace('_', " ")
    }

    pub fn is_real(self) -> bool {
        self.0 > 2
    }

    pub fn is_cjk(self) -> bool {
        matches!(self, Script::HAN | Script::HIRAGANA | Script::KATAKANA | Script::HANGUL | Script::BOPOMOFO)
    }

    /// Scripts with syllable reordering or stacking that this engine does not do. The glyphs of
    /// these scripts appear, but their order and forms can be wrong.
    pub fn needs_complex_shaping(self) -> bool {
        const COMPLEX: &str = "Deva Beng Guru Gujr Orya Taml Telu Knda Mlym Sinh Khmr Mymr Tibt Bali Batk Beng Brah Bugi \
            Buhd Cakm Cham Diak Dogr Gong Gonm Gran Hano Java Kali Kawi Khar Khoj Lana Lepc Limb Mahj Maka Marc Modi Mult \
            Nand Newa Phag Rjng Saur Shrd Sidd Sind Soyo Sund Sylo Tagb Takr Tale Talu Tavt Tglg Tirh Zanb Mong";
        self.is_real() && COMPLEX.contains(self.code())
    }

    /// OpenType script tags, in the order in which a font is searched.
    pub fn opentype_tags(self) -> Vec<[u8; 4]> {
        let code = self.code();
        let tags: &[&str] = match code {
            "Zyyy" | "Zinh" | "Zzzz" => &[],
            "Hira" | "Kana" => &["kana"],
            "Laoo" => &["lao "],
            "Yiii" => &["yi  "],
            "Nkoo" => &["nko "],
            "Vaii" => &["vai "],
            "Beng" => &["bng3", "bng2", "beng"],
            "Deva" => &["dev3", "dev2", "deva"],
            "Gujr" => &["gjr3", "gjr2", "gujr"],
            "Guru" => &["gur3", "gur2", "guru"],
            "Knda" => &["knd3", "knd2", "knda"],
            "Mlym" => &["mlm3", "mlm2", "mlym"],
            "Orya" => &["ory3", "ory2", "orya"],
            "Taml" => &["tml3", "tml2", "taml"],
            "Telu" => &["tel3", "tel2", "telu"],
            "Mymr" => &["mym2", "mymr"],
            _ => {
                let mut t = [0u8; 4];
                t.copy_from_slice(&code.as_bytes()[..4]);
                t[0] = t[0].to_ascii_lowercase();
                return vec![t];
            }
        };
        tags.iter().map(|t| [t.as_bytes()[0], t.as_bytes()[1], t.as_bytes()[2], t.as_bytes()[3]]).collect()
    }
}

pub fn script(c: char) -> Script {
    Script(SCRIPT.get(c))
}

// ---------------------------------------------------------------------------------------------
// Other classes

/// Line break class (UAX 14) as an index in `LINE_BREAK_NAMES`.
pub fn line_break_class(c: char) -> u8 {
    LINE_BREAK.get(c)
}

/// Joining type of a letter in a cursive script.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joining {
    None,
    Right,
    Left,
    Dual,
    Causing,
    Transparent,
}

pub fn joining_type(c: char) -> Joining {
    match JOINING.get(c) {
        1 => Joining::Right,
        2 => Joining::Left,
        3 => Joining::Dual,
        4 => Joining::Causing,
        5 => Joining::Transparent,
        _ => Joining::None,
    }
}

/// Orientation of a character in vertical text (UAX 50).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vertical {
    Rotated,
    Upright,
    TransformedRotated,
    TransformedUpright,
}

pub fn vertical_orientation(c: char) -> Vertical {
    match VERTICAL.get(c) {
        1 => Vertical::Upright,
        2 => Vertical::TransformedRotated,
        3 => Vertical::TransformedUpright,
        _ => Vertical::Rotated,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Other,
    /// Nonspacing or enclosing mark.
    Mark,
    SpacingMark,
    Format,
    Punctuation,
    Symbol,
}

pub fn category(c: char) -> Category {
    match CATEGORY.get(c) {
        1 => Category::Mark,
        2 => Category::SpacingMark,
        3 => Category::Format,
        4 => Category::Punctuation,
        5 => Category::Symbol,
        _ => Category::Other,
    }
}

pub fn is_mark(c: char) -> bool {
    c >= '\u{300}' && matches!(category(c), Category::Mark | Category::SpacingMark)
}

pub fn combining_class(c: char) -> u8 {
    if c < '\u{300}' { 0 } else { data::COMBINING_VALUES[COMBINING.get(c) as usize] }
}

/// The combining class that sorts marks for display. Hebrew points use the order of the SBL
/// Hebrew manual, and shadda goes before the other Arabic marks. Fonts expect this order.
pub fn display_combining_class(c: char) -> u8 {
    match combining_class(c) {
        10 => 22,
        11 => 15,
        12 => 16,
        13 => 17,
        14 => 23,
        15 => 18,
        16 => 19,
        17 => 20,
        18 => 21,
        19 => 14,
        20 => 24,
        21 => 12,
        22 => 25,
        23 => 13,
        24 => 10,
        25 => 11,
        27 => 28,
        28 => 29,
        29 => 30,
        30 => 31,
        31 => 32,
        32 => 33,
        33 => 27,
        c => c,
    }
}

/// Characters that have no glyph of their own when the font does not use them.
pub fn is_default_ignorable(c: char) -> bool {
    matches!(c as u32,
        0xAD | 0x34F | 0x61C | 0x17B4..=0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F
        | 0xFE00..=0xFE0F | 0xFEFF | 0xFFF0..=0xFFF8 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

pub fn is_variation_selector(c: char) -> bool {
    matches!(c as u32, 0x180B..=0x180D | 0x180F | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF)
}

// ---------------------------------------------------------------------------------------------
// Composition

struct Canonical {
    parts: HashMap<char, (char, char)>,
    whole: HashMap<(char, char), char>,
}

static CANONICAL: LazyLock<Canonical> = LazyLock::new(|| {
    let mut t = Canonical { parts: HashMap::new(), whole: HashMap::new() };
    let mut last = 0;
    for entry in data::DECOMPOSITION.split(',') {
        let Some(split) = entry.find([' ', '!']) else { continue };
        last += base36(&entry[..split]);
        let mut parts = entry[split + 1..].split(' ').map(|p| char::from_u32(base36(p) as u32).unwrap_or('\0'));
        let (Some(c), Some(a), Some(b)) = (char::from_u32(last as u32), parts.next(), parts.next()) else { continue };
        t.parts.insert(c, (a, b));
        if b != '\0' && entry.as_bytes()[split] == b' ' {
            t.whole.insert((a, b), c);
        }
    }
    t
});

const HANGUL_BASE: u32 = 0xAC00;

/// One step of the canonical decomposition. The second character is `'\0'` when there is only one.
pub fn decompose(c: char) -> Option<(char, char)> {
    if c < '\u{C0}' {
        return None;
    }
    let h = (c as u32).wrapping_sub(HANGUL_BASE);
    if h < 11172 {
        let part = |v: u32| char::from_u32(v).unwrap_or('\0');
        return Some(if h % 28 == 0 {
            (part(0x1100 + h / 588), part(0x1161 + h % 588 / 28))
        } else {
            (part(HANGUL_BASE + h / 28 * 28), part(0x11A7 + h % 28))
        });
    }
    CANONICAL.parts.get(&c).copied()
}

/// The canonical composition of two characters.
pub fn compose(a: char, b: char) -> Option<char> {
    let (x, y) = (a as u32, b as u32);
    if (0x1100..0x1113).contains(&x) && (0x1161..0x1176).contains(&y) {
        return char::from_u32(HANGUL_BASE + ((x - 0x1100) * 21 + (y - 0x1161)) * 28);
    }
    if (0x11A8..0x11C3).contains(&y) && (HANGUL_BASE..HANGUL_BASE + 11172).contains(&x) && (x - HANGUL_BASE) % 28 == 0 {
        return char::from_u32(x + y - 0x11A7);
    }
    CANONICAL.whole.get(&(a, b)).copied()
}

/// Arabic presentation forms for fonts without the `isol`, `fina`, `init` and `medi` features.
/// `form` is 0 isolated, 1 final, 2 initial or 3 medial.
pub fn arabic_form(letter: char, form: u8) -> Option<char> {
    ARABIC.0.get(&(letter, form)).copied()
}

/// The lam-alef ligature for a lam with an alef. `form` is 0 isolated or 1 final.
pub fn lam_alef(alef: char, form: u8) -> Option<char> {
    ARABIC.1.get(&(alef, form)).copied()
}

type ArabicForms = (HashMap<(char, u8), char>, HashMap<(char, u8), char>);

static ARABIC: LazyLock<ArabicForms> = LazyLock::new(|| {
    let mut t: ArabicForms = Default::default();
    for entry in data::ARABIC_FORMS.split(',') {
        let v: Vec<char> = entry.split(' ').filter_map(|p| char::from_u32(base36(p) as u32)).collect();
        match v[..] {
            [shape, form, letter] => t.0.entry((letter, form as u8)).or_insert(shape),
            [shape, form, _, alef] => t.1.entry((alef, form as u8)).or_insert(shape),
            _ => continue,
        };
    }
    t
});

// ---------------------------------------------------------------------------------------------
// Grapheme clusters (UAX 29)

const CR: u8 = 1;
const LF: u8 = 2;
const CONTROL: u8 = 3;
const EXTEND: u8 = 4;
const ZWJ: u8 = 5;
const REGIONAL: u8 = 6;
const PREPEND: u8 = 7;
const SPACING: u8 = 8;
const HANGUL_L: u8 = 9;
const HANGUL_V: u8 = 10;
const HANGUL_T: u8 = 11;
const HANGUL_LV: u8 = 12;
const PICTOGRAPHIC: u8 = 13;
/// Not in the table: the code makes it from `HANGUL_LV` with the syllable number.
const HANGUL_LVT: u8 = 14;

fn grapheme_class(c: char) -> u8 {
    let class = GRAPHEME.get(c);
    if class == HANGUL_LV && (c as u32 - HANGUL_BASE) % 28 != 0 { HANGUL_LVT } else { class }
}

/// Finds grapheme cluster boundaries one character at a time.
#[derive(Default)]
struct GraphemeState {
    last: Option<u8>,
    regional: bool,
    /// The text before is a pictograph, extending characters, and perhaps a joiner.
    pictograph: bool,
}

impl GraphemeState {
    /// Reads the next character. Returns true when a cluster starts at this character.
    fn next(&mut self, c: char) -> bool {
        let class = grapheme_class(c);
        let boundary = match self.last {
            None => true,
            Some(CR) => class != LF,
            Some(LF | CONTROL) => true,
            Some(last) => match (last, class) {
                (_, CR | LF | CONTROL) => true,
                (HANGUL_L, HANGUL_L | HANGUL_V | HANGUL_LV | HANGUL_LVT) => false,
                (HANGUL_LV | HANGUL_V, HANGUL_V | HANGUL_T) => false,
                (HANGUL_LVT | HANGUL_T, HANGUL_T) => false,
                (_, EXTEND | ZWJ | SPACING) => false,
                (PREPEND, _) => false,
                (ZWJ, PICTOGRAPHIC) => !self.pictograph,
                (REGIONAL, REGIONAL) => !self.regional,
                _ => true,
            },
        };
        self.regional = class == REGIONAL && !(self.last == Some(REGIONAL) && self.regional);
        // Only one joiner is possible between two pictographs, and it must be the last character.
        self.pictograph = class == PICTOGRAPHIC || self.pictograph && self.last != Some(ZWJ) && matches!(class, EXTEND | ZWJ);
        self.last = Some(class);
        boundary
    }
}

/// Positions of the grapheme cluster boundaries, with 0 and the text length.
pub fn grapheme_boundaries(text: &[char]) -> Vec<usize> {
    let mut state = GraphemeState::default();
    let mut out: Vec<usize> = text.iter().enumerate().filter(|&(_, &c)| state.next(c)).map(|(i, _)| i).collect();
    out.push(text.len());
    out
}

/// The start of the line of text (after a line feed) that contains `at`.
fn paragraph_start(text: &[char], at: usize) -> usize {
    text[..at.min(text.len())].iter().rposition(|&c| c == '\n').map_or(0, |i| i + 1)
}

/// The end of the line of text (before a line feed) that contains `at`.
fn paragraph_end(text: &[char], at: usize) -> usize {
    let at = at.min(text.len());
    text[at..].iter().position(|&c| c == '\n').map_or(text.len(), |i| at + i)
}

/// The boundary after `at`. A position inside a cluster gives the end of this cluster.
pub fn next_grapheme(text: &[char], at: usize) -> usize {
    // A cluster rule needs at most the text from the last line feed.
    let start = paragraph_start(text, at);
    let mut state = GraphemeState::default();
    text[start..].iter().enumerate().find(|&(i, &c)| state.next(c) && start + i > at).map_or(text.len(), |(i, _)| start + i)
}

/// The boundary before `at`.
pub fn previous_grapheme(text: &[char], at: usize) -> usize {
    let at = at.min(text.len());
    let start = paragraph_start(text, at.saturating_sub(1));
    let mut state = GraphemeState::default();
    text[start..at].iter().enumerate().filter(|&(_, &c)| state.next(c)).last().map_or(start, |(i, _)| start + i)
}

// ---------------------------------------------------------------------------------------------
// Words (UAX 29, without dictionaries)

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum WordClass {
    Other,
    Space,
    NewLine,
    Letter,
    Number,
    Katakana,
    Joiner,
    MidLetter,
    MidNumber,
    MidBoth,
    Extend,
}

fn word_class(c: char) -> WordClass {
    use WordClass::*;
    match c {
        '\n' | '\r' | '\u{B}' | '\u{C}' | '\u{85}' | '\u{2028}' | '\u{2029}' => NewLine,
        '\'' | '.' | '\u{2018}' | '\u{2019}' | '\u{2024}' | '\u{FE52}' | '\u{FF07}' | '\u{FF0E}' => MidBoth,
        ':' | '\u{B7}' | '\u{387}' | '\u{55F}' | '\u{5F4}' | '\u{2027}' | '\u{FE13}' | '\u{FE55}' | '\u{FF1A}' => MidLetter,
        ',' | ';' | '\u{37E}' | '\u{589}' | '\u{60C}' | '\u{60D}' | '\u{66C}' | '\u{7F8}' | '\u{2044}' | '\u{FE10}' | '\u{FE14}' | '\u{FE50}'
        | '\u{FE54}' | '\u{FF0C}' | '\u{FF1B}' => MidNumber,
        '_' | '\u{202F}' | '\u{203F}' | '\u{2040}' | '\u{2054}' | '\u{FF3F}' => Joiner,
        _ if c.is_whitespace() => Space,
        _ if is_mark(c) || matches!(category(c), Category::Format) => Extend,
        _ => {
            let s = script(c);
            if s == Script::KATAKANA || matches!(c, '\u{30FC}' | '\u{FF70}') {
                Katakana
            } else if matches!(s, Script::HAN | Script::HIRAGANA) {
                Other
            } else if c.is_alphabetic() {
                Letter
            } else if c.is_numeric() && c.to_digit(10).is_some() || matches!(bidi_class(c), Bidi::EN | Bidi::AN) && c.is_numeric() {
                Number
            } else {
                Other
            }
        }
    }
}

/// Positions of the word boundaries, with 0 and the text length. A run of spaces is one
/// segment. Each ideograph is one segment, because a dictionary is not available.
pub fn word_boundaries(text: &[char]) -> Vec<usize> {
    use WordClass::*;
    let mut out = vec![0];
    // Extending characters belong to the character before them.
    let mut items: Vec<(usize, WordClass)> = Vec::new();
    for (i, &c) in text.iter().enumerate() {
        let class = word_class(c);
        if class == Extend && items.last().is_some_and(|l| l.1 != NewLine) {
            continue;
        }
        items.push((i, if class == Extend { Other } else { class }));
    }
    let mark = |k: usize| text[items[k].0];
    let hebrew = |k: usize| items[k].1 == Letter && script(mark(k)) == Script::HEBREW;
    for i in 1..items.len() {
        let (a, b) = (items[i - 1].1, items[i].1);
        let (before, after) = (i.checked_sub(2).map(|k| items[k].1), items.get(i + 1).map(|n| n.1));
        let joined = match (a, b) {
            (Letter | Number, Letter | Number) | (Katakana, Katakana) | (Space, Space) => true,
            (Letter | Number | Katakana | Joiner, Joiner) | (Joiner, Letter | Number | Katakana) => true,
            (Letter, MidLetter | MidBoth) if after == Some(Letter) => true,
            (MidLetter | MidBoth, Letter) if before == Some(Letter) => true,
            (Number, MidNumber | MidBoth) => after == Some(Number),
            (MidNumber | MidBoth, Number) => before == Some(Number),
            // Hebrew uses the quotation marks inside abbreviations and foreign names.
            (Letter, _) if hebrew(i - 1) && mark(i) == '\'' => true,
            (Letter, _) if hebrew(i - 1) && mark(i) == '"' => i + 1 < items.len() && hebrew(i + 1),
            (_, Letter) if hebrew(i) && mark(i - 1) == '"' => i >= 2 && hebrew(i - 2),
            _ => text[items[i - 1].0] == '\r' && text[items[i].0] == '\n',
        };
        if !joined {
            out.push(items[i].0);
        }
    }
    if !text.is_empty() {
        out.push(text.len());
    }
    out
}

/// The word or the run of spaces at `at`.
pub fn word_at(text: &[char], at: usize) -> (usize, usize) {
    let at = at.min(text.len());
    let (start, end) = (paragraph_start(text, at), paragraph_end(text, at));
    let b = word_boundaries(&text[start..end]);
    let i = b.partition_point(|&p| start + p <= at);
    if i >= b.len() {
        // At the end of a line, the last word is the result.
        return if b.len() >= 2 { (start + b[b.len() - 2], end) } else { (at, at) };
    }
    (start + b[i - 1], start + b[i])
}

fn is_word_start(c: char) -> bool {
    !matches!(word_class(c), WordClass::Space | WordClass::NewLine)
}

/// The start of the next word after `at`, or the end of the line of text.
pub fn next_word(text: &[char], at: usize) -> usize {
    let at = at.min(text.len());
    let (start, end) = (paragraph_start(text, at), paragraph_end(text, at));
    if at == end {
        return (at + 1).min(text.len());
    }
    word_boundaries(&text[start..end]).into_iter().map(|b| b + start).find(|&b| b > at && (b == end || is_word_start(text[b]))).unwrap_or(end)
}

/// The start of the word before `at`, or the end of the line of text before.
pub fn previous_word(text: &[char], at: usize) -> usize {
    let at = at.min(text.len());
    let (start, end) = (paragraph_start(text, at), paragraph_end(text, at));
    if at == start {
        return at.saturating_sub(1);
    }
    word_boundaries(&text[start..end])
        .into_iter()
        .map(|b| b + start)
        .filter(|&b| b < at && (b == start || is_word_start(text[b])))
        .last()
        .unwrap_or(start)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn enumerations_agree_with_the_generated_names() {
        let names: Vec<String> = BIDI_CLASSES.iter().map(|b| format!("{b:?}")).collect();
        assert_eq!(names.join(" "), data::BIDI_NAMES);
        assert!(data::SCRIPT_NAMES.split(' ').all(|c| c.len() == 4 && c.is_ascii()));
        assert_eq!(data::SCRIPT_NAMES.split(' ').count(), data::SCRIPT_LABELS.split(' ').count());
        assert!(data::SCRIPT_NAMES.split(' ').count() < 256, "one byte must be enough");
    }

    #[test]
    fn properties_have_the_values_of_the_standard() {
        assert_eq!(bidi_class('a'), Bidi::L);
        assert_eq!(bidi_class('א'), Bidi::R);
        assert_eq!(bidi_class('ب'), Bidi::AL);
        assert_eq!(bidi_class('٣'), Bidi::AN);
        assert_eq!(bidi_class('\u{2067}'), Bidi::RLI);
        assert_eq!(bidi_class('\u{10FFFF}'), Bidi::BN);
        assert_eq!(bidi_class('\u{1E800}'), Bidi::R);
        for (c, s) in [
            ('a', "Latn"),
            ('λ', "Grek"),
            ('Я', "Cyrl"),
            ('א', "Hebr"),
            ('ش', "Arab"),
            ('漢', "Hani"),
            ('ひ', "Hira"),
            ('カ', "Kana"),
            ('한', "Hang"),
            ('9', "Zyyy"),
            ('\u{301}', "Zinh"),
            ('\u{20000}', "Hani"),
            ('\u{E0100}', "Zinh"),
        ] {
            assert_eq!(script(c).code(), s, "{c:?}");
        }
        assert_eq!(Script::LATIN.label(), "Latin");
        assert_eq!(Script::HIRAGANA.opentype_tags(), [*b"kana"]);
        assert_eq!(Script::HEBREW.opentype_tags(), [*b"hebr"]);
        assert!(Script::from_code("Deva").needs_complex_shaping() && !Script::ARABIC.needs_complex_shaping());
        assert_eq!(joining_type('ب'), Joining::Dual);
        assert_eq!(joining_type('ا'), Joining::Right);
        assert_eq!(joining_type('\u{64E}'), Joining::Transparent);
        assert_eq!(joining_type('\u{200D}'), Joining::Causing);
        assert_eq!((combining_class('\u{301}'), combining_class('\u{5B0}'), combining_class('\u{327}')), (230, 10, 202));
        assert_eq!((display_combining_class('\u{5BC}'), display_combining_class('\u{651}')), (12, 27));
        assert_eq!(vertical_orientation('漢'), Vertical::Upright);
        assert_eq!(vertical_orientation('a'), Vertical::Rotated);
        assert_eq!(vertical_orientation('。'), Vertical::TransformedUpright);
        assert_eq!(vertical_orientation('ー'), Vertical::TransformedRotated);
        assert!(is_mark('\u{301}') && is_mark('\u{5B0}') && !is_mark('a'));
        assert_eq!(mirrored('('), Some(')'));
        assert_eq!(mirrored('»'), Some('«'));
        assert_eq!(mirrored('a'), None);
        assert_eq!(bracket('['), Some((true, '[')));
        assert_eq!(bracket('」'), Some((false, '「')));
        assert_eq!(bracket('\u{232A}'), bracket('\u{3009}'));
    }

    #[test]
    fn composition_and_decomposition_are_inverse() {
        assert_eq!(decompose('é'), Some(('e', '\u{301}')));
        assert_eq!(compose('e', '\u{301}'), Some('é'));
        assert_eq!(decompose('\u{212B}'), Some(('Å', '\0')));
        assert_eq!(compose('\u{5E9}', '\u{5C1}'), None, "composition exclusion");
        assert_eq!(decompose('\u{FB2A}'), Some(('\u{5E9}', '\u{5C1}')));
        assert_eq!(decompose('한'), Some(('하', '\u{11AB}')));
        assert_eq!(compose('하', '\u{11AB}'), Some('한'));
        assert_eq!(compose('\u{1112}', '\u{1161}'), Some('하'));
        assert_eq!(decompose('a'), None);
        for (&c, &(a, b)) in &CANONICAL.parts {
            if let Some(w) = compose(a, b) {
                assert_eq!(w, c);
            }
        }
        assert_eq!(arabic_form('ب', 2), Some('\u{FE91}'));
        assert_eq!(lam_alef('ا', 1), Some('\u{FEFC}'));
    }

    #[test]
    fn grapheme_clusters_keep_marks_emoji_and_syllables_together() {
        let count = |s: &str| grapheme_boundaries(&chars(s)).len() - 1;
        assert_eq!(count("abc"), 3);
        assert_eq!(count("e\u{301}a"), 2);
        assert_eq!(count("\r\n"), 1);
        assert_eq!(count("👨‍👩‍👧‍👦"), 1);
        assert_eq!(count("🇩🇪🇫🇷🇮"), 3);
        assert_eq!(count("👍🏽"), 1);
        assert_eq!(count("한국"), 2);
        assert_eq!(count("\u{1112}\u{1161}\u{11AB}"), 1);
        assert_eq!(grapheme_boundaries(&[]), [0]);
        let s = chars("a👨‍👩‍👧e\u{301}\n\u{301}z\n\nq");
        let b = grapheme_boundaries(&s);
        for w in b.windows(2) {
            assert_eq!(next_grapheme(&s, w[0]), w[1]);
            assert_eq!(previous_grapheme(&s, w[1]), w[0]);
        }
        assert_eq!(next_grapheme(&s, s.len()), s.len());
        assert_eq!(previous_grapheme(&s, 0), 0);
        // A position inside a cluster goes to the limits of the cluster.
        assert_eq!((previous_grapheme(&s, 3), next_grapheme(&s, 3)), (1, 6));
    }

    #[test]
    fn words_have_the_expected_limits() {
        let words = |s: &str| -> Vec<String> {
            let s = chars(s);
            word_boundaries(&s).windows(2).map(|w| s[w[0]..w[1]].iter().collect()).collect()
        };
        assert_eq!(words("Can't stop, 3.14 or 1,000!"), ["Can't", " ", "stop", ",", " ", "3.14", " ", "or", " ", "1,000", "!"]);
        assert_eq!(words("snake_case e\u{301}t  x"), ["snake_case", " ", "e\u{301}t", "  ", "x"]);
        assert_eq!(words("漢字カタカナ"), ["漢", "字", "カタカナ"]);
        assert_eq!(words("שלום עולם"), ["שלום", " ", "עולם"]);
        assert_eq!(words("צה\"ל 'ג' \"א\""), ["צה\"ל", " ", "'", "ג'", " ", "\"", "א", "\""]);
        assert!(words("").is_empty());
        let s = &chars("One two,  three\nfour");
        assert_eq!(next_word(s, 0), 4);
        assert_eq!(next_word(s, 4), 7, "punctuation is a separate word");
        assert_eq!(next_word(s, 8), 10);
        assert_eq!(next_word(s, 10), 15);
        assert_eq!(next_word(s, 15), 16);
        assert_eq!(previous_word(s, 16), 15);
        assert_eq!(previous_word(s, 15), 10);
        assert_eq!(previous_word(s, 5), 4);
        assert_eq!(word_at(s, 5), (4, 7));
        assert_eq!(word_at(s, 15), (10, 15));
    }
}
