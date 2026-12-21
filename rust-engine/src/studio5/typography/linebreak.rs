//! Line break opportunities (UAX 14, with the number and hyphen rules of Unicode 16), with levels
//! of strictness for Chinese, Japanese and Korean text (kinsoku).

use super::unicode::{self, Vertical, line_break_class, vertical_orientation};

/// What is possible between two characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Break {
    No,
    Allowed,
    Mandatory,
}

/// Rules for characters that must not start or end a line in Chinese and Japanese text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kinsoku {
    /// No rules for wide punctuation.
    None,
    /// Small kana and the prolonged sound mark can start a line.
    Weak,
    /// Small kana and the prolonged sound mark cannot start a line.
    #[default]
    Strict,
}

macro_rules! classes {
    ($($name:ident = $value:expr),* $(,)?) => { $(const $name: u8 = $value;)* };
}
// The first values are the positions in `LINE_BREAK_NAMES`. A test compares the lists.
classes! {
    XX = 0, AI = 1, AL = 2, B2 = 3, BA = 4, BB = 5, BK = 6, CB = 7, CJ = 8, CL = 9, CM = 10, CP = 11, CR = 12, EB = 13,
    EM = 14, EX = 15, GL = 16, HL = 17, HY = 18, ID = 19, IN = 20, IS = 21, JL = 22, JT = 23, JV = 24, LF = 25, NL = 26,
    NS = 27, NU = 28, OP = 29, PO = 30, PR = 31, QU = 32, RI = 33, SA = 34, SG = 35, SP = 36, SY = 37, WJ = 38, ZW = 39,
    ZWJ = 40, QU_PI = 41, QU_PF = 42, OP_WIDE = 43, CP_WIDE = 44, SA_MARK = 45, HANGUL = 46, H2 = 47, H3 = 48,
}

/// The class of a character after rule LB1.
fn class(c: char, kinsoku: Kinsoku) -> u8 {
    let class = match line_break_class(c) {
        XX | AI | SG | SA => AL,
        SA_MARK => CM,
        CJ if kinsoku == Kinsoku::Strict => NS,
        CJ => ID,
        HANGUL => {
            if (c as u32).wrapping_sub(0xAC00) % 28 == 0 {
                H2
            } else {
                H3
            }
        }
        class => class,
    };
    let wide = || matches!(vertical_orientation(c), Vertical::Upright | Vertical::TransformedUpright | Vertical::TransformedRotated);
    if kinsoku == Kinsoku::None && matches!(class, OP_WIDE | CP_WIDE | CL | NS | EX | IS | OP) && c >= '\u{2E80}' && wide() {
        return ID;
    }
    class
}

fn is_break_class(c: u8) -> bool {
    matches!(c, BK | CR | LF | NL)
}

fn is_korean(c: u8) -> bool {
    matches!(c, JL | JV | JT | H2 | H3)
}

/// The result at index `i` is the break between the characters `i - 1` and `i`. The result has
/// one item more than the text. The first item is `No`, and the last item is `Mandatory`.
pub fn line_breaks(text: &[char], kinsoku: Kinsoku) -> Vec<Break> {
    let n = text.len();
    let mut out = vec![Break::No; n + 1];
    if n == 0 {
        return out;
    }
    out[n] = Break::Mandatory;
    let raw: Vec<u8> = text.iter().map(|&c| class(c, kinsoku)).collect();
    // LB9 and LB10: a mark has the class of its base.
    let mut classes = raw.clone();
    for i in 0..n {
        if matches!(raw[i], CM | ZWJ) {
            let base = i.checked_sub(1).map(|p| classes[p]).filter(|b| !is_break_class(*b) && !matches!(*b, SP | ZW));
            classes[i] = base.unwrap_or(AL);
        }
    }
    let numbers = number_ranges(&raw, &classes);
    // The base characters before the break, without marks.
    let mut before = AL;
    let mut before_that: Option<u8> = None;
    // The last class that is not a space, and whether spaces follow it.
    let mut solid: Option<u8> = None;
    // A quotation mark that opens: rule LB15a.
    let mut opens = false;
    let mut regional = 0usize;
    for i in 0..n {
        let attached = i > 0 && matches!(raw[i], CM | ZWJ) && !is_break_class(classes[i - 1]) && !matches!(classes[i - 1], SP | ZW);
        if i > 0 {
            let a = classes[i - 1];
            let b = classes[i];
            out[i] = if a == CR && b == LF {
                Break::No
            } else if is_break_class(a) {
                Break::Mandatory
            } else if attached || numbers[i] {
                Break::No
            } else {
                let next = (i + 1..n).find(|&k| !matches!(raw[k], CM | ZWJ)).map(|k| classes[k]);
                let state = Before { class: before, second: before_that, solid, opens, regional, joiner: raw[i - 1] == ZWJ };
                if allowed(&state, b, next, text[i], raw[i], text[i - 1]) { Break::Allowed } else { Break::No }
            };
        }
        if attached {
            continue;
        }
        let c = classes[i];
        // LB15a: an initial quotation mark after the start of a line, an opening or a space.
        if c == QU_PI {
            opens = i == 0 || is_break_class(before) || matches!(before, OP | OP_WIDE | QU | QU_PI | QU_PF | GL | SP | ZW);
        } else if c != SP {
            opens = false;
        }
        regional = if c == RI { regional + 1 } else { 0 };
        before_that = if i == 0 { None } else { Some(before) };
        before = c;
        if c != SP {
            solid = Some(c);
        }
        if is_break_class(c) {
            solid = None;
        }
    }
    out
}

struct Before {
    class: u8,
    second: Option<u8>,
    solid: Option<u8>,
    opens: bool,
    regional: usize,
    joiner: bool,
}

/// Rules LB6 to LB31 for the position before the class `b`.
fn allowed(s: &Before, b: u8, next: Option<u8>, c: char, raw: u8, previous: char) -> bool {
    let a = s.class;
    let solid = s.solid.unwrap_or(SP);
    // LB6, LB7.
    if is_break_class(b) || matches!(b, SP | ZW) {
        return false;
    }
    // LB8.
    if solid == ZW {
        return true;
    }
    // LB8a.
    if s.joiner {
        return false;
    }
    // LB11, LB12, LB12a.
    if b == WJ || a == WJ || a == GL || b == GL && !matches!(a, SP | BA | HY) {
        return false;
    }
    // LB15c: a number such as `.5` starts after a space.
    if a == SP && b == IS && next == Some(NU) && !matches!(solid, OP | OP_WIDE) {
        return true;
    }
    // LB13, LB14.
    if matches!(b, CL | CP | CP_WIDE | EX | IS | SY) || matches!(solid, OP | OP_WIDE) {
        return false;
    }
    // LB15a, LB15b.
    if s.opens {
        return false;
    }
    if b == QU_PF && next.is_none_or(|n| is_break_class(n) || matches!(n, SP | GL | WJ | CL | QU | QU_PI | QU_PF | CP | CP_WIDE | EX | IS | SY | ZW))
    {
        return false;
    }
    // LB16, LB17, LB18.
    if matches!(solid, CL | CP | CP_WIDE) && b == NS || solid == B2 && b == B2 {
        return false;
    }
    if a == SP {
        return true;
    }
    // LB19, LB20.
    if matches!(b, QU | QU_PI | QU_PF) || matches!(a, QU | QU_PI | QU_PF) {
        return false;
    }
    if a == CB || b == CB {
        return true;
    }
    // LB21, LB21a, LB21b, LB22.
    if matches!(b, BA | HY | NS | IN) || a == BB {
        return false;
    }
    if s.second == Some(HL) && matches!(a, HY | BA) || a == SY && b == HL {
        return false;
    }
    // LB20a: a hyphen at the start of a word stays with the word.
    if (a == HY || previous == '\u{2010}') && b == AL && s.second.is_none_or(|c| is_break_class(c) || matches!(c, SP | ZW | CB | GL)) {
        return false;
    }
    let letter = |c| matches!(c, AL | HL);
    // LB23, LB23a, LB24.
    if letter(a) && b == NU || a == NU && letter(b) {
        return false;
    }
    if a == PR && matches!(b, ID | EB | EM) || matches!(a, ID | EB | EM) && b == PO {
        return false;
    }
    if matches!(a, PR | PO) && letter(b) || letter(a) && matches!(b, PR | PO) {
        return false;
    }
    // LB25. `number_ranges` handles complete numbers.
    if b == NU && matches!(a, PO | PR | HY | IS | NU) {
        return false;
    }
    // LB26, LB27.
    if matches!((a, b), (JL, JL | JV | H2 | H3) | (JV | H2, JV | JT) | (JT | H3, JT)) {
        return false;
    }
    if is_korean(a) && b == PO || a == PR && is_korean(b) {
        return false;
    }
    // LB28, LB29, LB30.
    if letter(a) && letter(b) || a == IS && letter(b) {
        return false;
    }
    if (letter(a) || a == NU) && b == OP || a == CP && (letter(b) || b == NU) {
        return false;
    }
    // LB30a, LB30b.
    if a == RI && b == RI && s.regional % 2 == 1 {
        return false;
    }
    if b == EM && raw == EM && (a == EB || unassigned_pictograph(previous)) {
        return false;
    }
    debug_assert!(c != '\n');
    true
}

/// Reserved pictographs that rule LB30b keeps together with a skin tone.
fn unassigned_pictograph(c: char) -> bool {
    matches!(c as u32, 0x1F8AE..=0x1F8FF | 0x1FA00..=0x1FAFF | 0x1FC00..=0x1FFFD | 0x1F0F6..=0x1F0FF | 0x1F6D8..=0x1F6DB)
        && unicode::category(c) == unicode::Category::Other
}

/// The number rule of UAX 14, section 8.2: `(PR | PO)? (OP | HY)? IS? NU (NU | SY | IS)* (CL | CP)?
/// (PR | PO)?`. The result is true at the positions inside a number.
fn number_ranges(raw: &[u8], classes: &[u8]) -> Vec<bool> {
    let n = raw.len();
    let mut inside = vec![false; n + 1];
    // Positions of the characters that are not attached marks.
    let base: Vec<usize> =
        (0..n).filter(|&i| i == 0 || !matches!(raw[i], CM | ZWJ) || matches!(classes[i - 1], SP | ZW) || is_break_class(classes[i - 1])).collect();
    let get = |k: usize| base.get(k).map(|&i| classes[i]);
    let mut k = 0;
    while k < base.len() {
        if get(k) != Some(NU) {
            k += 1;
            continue;
        }
        let mut start = k;
        if start > 0 && get(start - 1) == Some(IS) {
            start -= 1;
        }
        if start > 0 && matches!(get(start - 1), Some(OP | OP_WIDE | HY)) {
            start -= 1;
        }
        if start > 0 && matches!(get(start - 1), Some(PR | PO)) {
            start -= 1;
        }
        let mut end = k + 1;
        while matches!(get(end), Some(NU | SY | IS)) {
            end += 1;
        }
        let digits_end = end;
        if matches!(get(end), Some(CL | CP | CP_WIDE)) {
            end += 1;
        }
        if matches!(get(end), Some(PR | PO)) {
            end += 1;
        }
        for &i in &base[start + 1..end] {
            inside[i] = true;
        }
        k = digits_end.max(k + 1);
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::super::unicode_tables::LINE_BREAK_NAMES;
    use super::*;

    /// The text with `|` at each opportunity and `¶` at each mandatory break inside the text.
    fn mark(s: &str, kinsoku: Kinsoku) -> String {
        let text: Vec<char> = s.chars().collect();
        let breaks = line_breaks(&text, kinsoku);
        assert_eq!(breaks.len(), text.len() + 1);
        let mut out = String::new();
        for (i, &c) in text.iter().enumerate() {
            match breaks[i] {
                Break::No => {}
                Break::Allowed => out.push('|'),
                Break::Mandatory => out.push('¶'),
            }
            out.push(c);
        }
        out
    }

    #[test]
    fn class_numbers_agree_with_the_table() {
        let names: Vec<&str> = LINE_BREAK_NAMES.split(' ').collect();
        for (value, name) in [
            (XX, "XX"),
            (AL, "AL"),
            (B2, "B2"),
            (BK, "BK"),
            (CJ, "CJ"),
            (CM, "CM"),
            (CR, "CR"),
            (EB, "EB"),
            (EM, "EM"),
            (EX, "EX"),
            (GL, "GL"),
            (HL, "HL"),
            (ID, "ID"),
            (JL, "JL"),
            (JT, "JT"),
            (JV, "JV"),
            (LF, "LF"),
            (NL, "NL"),
            (NS, "NS"),
            (NU, "NU"),
            (OP, "OP"),
            (PO, "PO"),
            (PR, "PR"),
            (QU, "QU"),
            (RI, "RI"),
            (SA, "SA"),
            (SG, "SG"),
            (SP, "SP"),
            (WJ, "WJ"),
            (ZWJ, "ZWJ"),
            (QU_PI, "QUi"),
            (QU_PF, "QUf"),
            (OP_WIDE, "OPw"),
            (CP_WIDE, "CPw"),
            (SA_MARK, "SAm"),
            (HANGUL, "H"),
        ] {
            assert_eq!(names[value as usize], name);
        }
    }

    #[test]
    fn latin_text() {
        let m = |s| mark(s, Kinsoku::Strict);
        assert_eq!(m("The quick (brown) fox."), "The |quick |(brown) |fox.");
        assert_eq!(m("well-known e-mail"), "well-|known |e-|mail");
        assert_eq!(m("a\u{A0}b \u{2060}c"), "a\u{A0}b \u{2060}c");
        assert_eq!(m("$1,234.50 or -5% (12.5)"), "$1,234.50 |or |-5% |(12.5)");
        assert_eq!(m("http://a.b/c 1/2/3"), "http://|a.b/|c |1/2/3");
        assert_eq!(m("run -v x-y -5 .5 ."), "run |-v |x-|y |-5 |.5 .");
        assert_eq!(m("“Quote” he said"), "“Quote” |he |said");
        assert_eq!(m("one—two"), "one|—|two");
        assert_eq!(m("sof\u{AD}ten"), "sof\u{AD}|ten");
        assert_eq!(m("a\nb\u{2028}c\r\nd"), "a\n¶b\u{2028}¶c\r\n¶d");
        assert_eq!(m("e\u{301}a \u{301}b"), "e\u{301}a |\u{301}b");
        assert_eq!(m("a\u{200B}b"), "a\u{200B}|b");
        assert_eq!(m("שלום-עולם אבג"), "שלום-עולם |אבג");
    }

    #[test]
    fn cjk_text_and_kinsoku() {
        assert_eq!(mark("日本語。「漢字」です", Kinsoku::Strict), "日|本|語。|「漢|字」|で|す");
        assert_eq!(mark("きゃっ、ラー", Kinsoku::Strict), "きゃっ、|ラー");
        assert_eq!(mark("きゃっ、ラー", Kinsoku::Weak), "き|ゃ|っ、|ラ|ー");
        assert_eq!(mark("語。「字", Kinsoku::None), "語|。|「|字");
        assert_eq!(mark("한국어 텍스트", Kinsoku::Strict), "한|국|어 |텍|스|트");
        assert_eq!(mark("漢a字", Kinsoku::Strict), "漢|a|字");
    }

    #[test]
    fn emoji_and_flags() {
        assert_eq!(mark("👍🏽👨‍👩‍👧x", Kinsoku::Strict), "👍🏽|👨‍👩‍👧|x");
        assert_eq!(mark("🇩🇪🇫🇷🇮", Kinsoku::Strict), "🇩🇪|🇫🇷|🇮");
    }

    #[test]
    fn limits_of_the_result() {
        assert_eq!(line_breaks(&[], Kinsoku::Strict), [Break::No]);
        assert_eq!(line_breaks(&['a'], Kinsoku::Strict), [Break::No, Break::Mandatory]);
        // A long run of one character of each class must not be slow or fail.
        for c in ['1', '(', '-', '.', '$', ' ', '\u{301}', '“', '\u{200D}', '🇩'] {
            assert_eq!(line_breaks(&vec![c; 20000], Kinsoku::Strict).len(), 20001);
        }
    }
}
