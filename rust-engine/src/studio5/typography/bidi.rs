//! Bidirectional text: embedding levels and visual order (UAX 9), with explicit formatting
//! characters, isolates and bracket pairs.

use std::collections::HashMap;

use super::unicode::{Bidi, bidi_class, bracket};

const MAX_DEPTH: u8 = 125;
/// Maximum number of open brackets that the bracket rule keeps (BD16).
const MAX_BRACKETS: usize = 63;
const NONE: u32 = u32::MAX;

/// The direction of a paragraph.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Direction {
    /// The first strong character gives the direction. Without one, the direction is left to right.
    #[default]
    Auto,
    LeftToRight,
    RightToLeft,
}

/// Paired isolate characters: for each initiator its terminator, and the opposite.
fn match_isolates(classes: &[Bidi]) -> Vec<u32> {
    let mut pair = vec![NONE; classes.len()];
    let mut open: Vec<usize> = Vec::new();
    for (i, class) in classes.iter().enumerate() {
        match class {
            Bidi::LRI | Bidi::RLI | Bidi::FSI => open.push(i),
            Bidi::PDI => {
                if let Some(o) = open.pop() {
                    pair[o] = i as u32;
                    pair[i] = o as u32;
                }
            }
            Bidi::B => open.clear(),
            _ => {}
        }
    }
    pair
}

/// Level of the first strong character outside isolates (rules P2 and P3).
fn first_strong(classes: &[Bidi], pair: &[u32], range: std::ops::Range<usize>) -> Option<u8> {
    let mut i = range.start;
    while i < range.end {
        match classes[i] {
            Bidi::L => return Some(0),
            Bidi::R | Bidi::AL => return Some(1),
            Bidi::LRI | Bidi::RLI | Bidi::FSI => {
                if pair[i] == NONE {
                    return None;
                }
                i = pair[i] as usize;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Resolves the paragraph level and the level of each character. The line rule L1 is separate,
/// because it needs the line breaks: see [`line_levels`].
pub fn resolve(text: &[char], direction: Direction) -> (u8, Vec<u8>) {
    let original: Vec<Bidi> = text.iter().map(|&c| bidi_class(c)).collect();
    // Text without right-to-left characters needs no work in a left-to-right paragraph.
    let plain = original.iter().all(|c| {
        use Bidi::*;
        matches!(c, L | EN | ES | ET | CS | NSM | BN | B | S | WS | ON)
    });
    if plain && direction != Direction::RightToLeft {
        return (0, vec![0; text.len()]);
    }
    let pair = match_isolates(&original);
    let base = match direction {
        Direction::LeftToRight => 0,
        Direction::RightToLeft => 1,
        Direction::Auto => first_strong(&original, &pair, 0..text.len()).unwrap_or(0),
    };
    let (mut levels, mut classes) = explicit_levels(&original, &pair, base);
    for sequence in isolating_runs(&original, &pair, &levels) {
        resolve_sequence(text, &original, &pair, &mut classes, &mut levels, &sequence, base);
    }
    // Formatting characters have no width. They take the level of the character before them.
    let mut last = base;
    for (level, class) in levels.iter_mut().zip(&original) {
        if removed(*class) {
            *level = last;
        }
        last = *level;
    }
    (base, levels)
}

/// Characters that rule X9 removes.
fn removed(class: Bidi) -> bool {
    use Bidi::*;
    matches!(class, RLE | LRE | RLO | LRO | PDF | BN)
}

fn next_level(level: u8, right: bool) -> u8 {
    if right { (level + 1) | 1 } else { (level + 2) & !1 }
}

/// Rules X1 to X8.
fn explicit_levels(original: &[Bidi], pair: &[u32], base: u8) -> (Vec<u8>, Vec<Bidi>) {
    #[derive(Clone, Copy)]
    struct Status {
        level: u8,
        forced: Option<Bidi>,
        isolate: bool,
    }
    let bottom = Status { level: base, forced: None, isolate: false };
    let mut stack = vec![bottom];
    let (mut overflow_isolates, mut overflow_embeddings, mut valid_isolates) = (0usize, 0usize, 0usize);
    let mut levels = vec![base; original.len()];
    let mut classes = original.to_vec();
    for i in 0..original.len() {
        let top = stack.last().copied().unwrap_or(bottom);
        match original[i] {
            c @ (Bidi::RLE | Bidi::LRE | Bidi::RLO | Bidi::LRO) => {
                let level = next_level(top.level, matches!(c, Bidi::RLE | Bidi::RLO));
                if level <= MAX_DEPTH && overflow_isolates == 0 && overflow_embeddings == 0 {
                    let forced = match c {
                        Bidi::RLO => Some(Bidi::R),
                        Bidi::LRO => Some(Bidi::L),
                        _ => None,
                    };
                    stack.push(Status { level, forced, isolate: false });
                } else if overflow_isolates == 0 {
                    overflow_embeddings += 1;
                }
            }
            c @ (Bidi::RLI | Bidi::LRI | Bidi::FSI) => {
                let right = match c {
                    Bidi::RLI => true,
                    Bidi::LRI => false,
                    _ => {
                        let end = if pair[i] == NONE { original.len() } else { pair[i] as usize };
                        first_strong(original, pair, i + 1..end) == Some(1)
                    }
                };
                levels[i] = top.level;
                classes[i] = top.forced.unwrap_or(c);
                let level = next_level(top.level, right);
                if level <= MAX_DEPTH && overflow_isolates == 0 && overflow_embeddings == 0 {
                    valid_isolates += 1;
                    stack.push(Status { level, forced: None, isolate: true });
                } else {
                    overflow_isolates += 1;
                }
            }
            Bidi::PDI => {
                if overflow_isolates > 0 {
                    overflow_isolates -= 1;
                } else if valid_isolates > 0 {
                    overflow_embeddings = 0;
                    while stack.len() > 1 && stack.pop().is_some_and(|s| !s.isolate) {}
                    valid_isolates -= 1;
                }
                let top = stack.last().copied().unwrap_or(bottom);
                levels[i] = top.level;
                classes[i] = top.forced.unwrap_or(Bidi::PDI);
            }
            Bidi::PDF => {
                if overflow_isolates == 0 {
                    if overflow_embeddings > 0 {
                        overflow_embeddings -= 1;
                    } else if !top.isolate && stack.len() >= 2 {
                        stack.pop();
                    }
                }
            }
            Bidi::B => {
                levels[i] = base;
                stack.truncate(1);
                (overflow_isolates, overflow_embeddings, valid_isolates) = (0, 0, 0);
            }
            Bidi::BN => {}
            c => {
                levels[i] = top.level;
                classes[i] = top.forced.unwrap_or(c);
            }
        }
    }
    (levels, classes)
}

/// An isolating run sequence: positions of its characters, and the level of the character
/// before and after it.
struct Sequence {
    items: Vec<u32>,
    before: Option<u8>,
    after: Option<u8>,
}

/// Rules X9 and X10.
fn isolating_runs(original: &[Bidi], pair: &[u32], levels: &[u8]) -> Vec<Sequence> {
    let kept: Vec<u32> = (0..original.len()).filter(|&i| !removed(original[i])).map(|i| i as u32).collect();
    let mut sequences: Vec<Sequence> = Vec::new();
    // Sequences that wait for the terminator of an isolate: position of the initiator to number.
    let mut open: HashMap<u32, usize> = HashMap::new();
    let mut start = 0;
    while start < kept.len() {
        let level = levels[kept[start] as usize];
        let mut end = start + 1;
        while end < kept.len() && levels[kept[end] as usize] == level {
            end += 1;
        }
        let (first, last) = (kept[start] as usize, kept[end - 1] as usize);
        let continued = if original[first] == Bidi::PDI && pair[first] != NONE { open.remove(&pair[first]) } else { None };
        let number = continued.unwrap_or_else(|| {
            let before = start.checked_sub(1).map(|p| levels[kept[p] as usize]);
            sequences.push(Sequence { items: Vec::new(), before, after: None });
            sequences.len() - 1
        });
        let s = &mut sequences[number];
        s.items.extend_from_slice(&kept[start..end]);
        if matches!(original[last], Bidi::LRI | Bidi::RLI | Bidi::FSI) {
            s.after = None;
            if pair[last] != NONE {
                open.insert(last as u32, number);
            }
        } else {
            s.after = kept.get(end).map(|&n| levels[n as usize]);
        }
        start = end;
    }
    sequences
}

fn is_neutral(class: Bidi) -> bool {
    use Bidi::*;
    matches!(class, B | S | WS | ON | FSI | LRI | RLI | PDI)
}

/// The strong direction of a class in the neutral rules. Numbers act like right-to-left text.
fn strong(class: Bidi) -> Option<Bidi> {
    match class {
        Bidi::L => Some(Bidi::L),
        Bidi::R | Bidi::EN | Bidi::AN => Some(Bidi::R),
        _ => None,
    }
}

/// Rules W1 to W7, N0 to N2, I1 and I2 for one isolating run sequence.
fn resolve_sequence(
    text: &[char],
    original: &[Bidi],
    pair: &[u32],
    classes: &mut [Bidi],
    levels: &mut [u8],
    sequence: &Sequence,
    base: u8,
) {
    let at: Vec<usize> = sequence.items.iter().map(|&i| i as usize).collect();
    let Some(&first) = at.first() else { return };
    let level = levels[first];
    let side = |other: Option<u8>| if level.max(other.unwrap_or(base)) & 1 == 1 { Bidi::R } else { Bidi::L };
    let (sos, eos) = (side(sequence.before), side(sequence.after));
    let mut t: Vec<Bidi> = at.iter().map(|&i| classes[i]).collect();
    let n = t.len();

    // W1: a mark takes the class of its base.
    let mut last = sos;
    for class in t.iter_mut() {
        if *class == Bidi::NSM {
            *class = if matches!(last, Bidi::LRI | Bidi::RLI | Bidi::FSI | Bidi::PDI) { Bidi::ON } else { last };
        }
        last = *class;
    }
    // W2: European numbers after an Arabic letter are Arabic numbers. W3: Arabic letters are R.
    let mut last_strong = sos;
    for class in t.iter_mut() {
        match *class {
            Bidi::L | Bidi::R | Bidi::AL => last_strong = *class,
            Bidi::EN if last_strong == Bidi::AL => *class = Bidi::AN,
            _ => {}
        }
    }
    t.iter_mut().filter(|c| **c == Bidi::AL).for_each(|c| *c = Bidi::R);
    // W4: one separator between two numbers of the same type.
    for i in 1..n.saturating_sub(1) {
        let (a, b) = (t[i - 1], t[i + 1]);
        if a == b && (t[i] == Bidi::ES && a == Bidi::EN || t[i] == Bidi::CS && matches!(a, Bidi::EN | Bidi::AN)) {
            t[i] = a;
        }
    }
    // W5: terminators next to European numbers. W6: the other separators are neutral.
    let mut i = 0;
    while i < n {
        if t[i] != Bidi::ET {
            i += 1;
            continue;
        }
        let end = (i..n).find(|&k| t[k] != Bidi::ET).unwrap_or(n);
        if i > 0 && t[i - 1] == Bidi::EN || end < n && t[end] == Bidi::EN {
            t[i..end].fill(Bidi::EN);
        }
        i = end;
    }
    // W7: European numbers after L are L.
    let mut last_strong = sos;
    for class in t.iter_mut() {
        match *class {
            Bidi::ES | Bidi::ET | Bidi::CS => *class = Bidi::ON,
            Bidi::L | Bidi::R => last_strong = *class,
            Bidi::EN if last_strong == Bidi::L => *class = Bidi::L,
            _ => {}
        }
    }

    let embedding = if level & 1 == 1 { Bidi::R } else { Bidi::L };
    resolve_brackets(text, original, &at, &mut t, sos, embedding);

    // N1 and N2.
    let mut i = 0;
    while i < n {
        if !is_neutral(t[i]) {
            i += 1;
            continue;
        }
        let end = (i..n).find(|&k| !is_neutral(t[k])).unwrap_or(n);
        let left = if i == 0 { Some(sos) } else { strong(t[i - 1]) };
        let right = if end == n { Some(eos) } else { strong(t[end]) };
        let class = if left == right { left.unwrap_or(embedding) } else { embedding };
        t[i..end].fill(class);
        i = end;
    }
    // I1 and I2.
    for (&i, class) in at.iter().zip(&t) {
        levels[i] = level
            + match (level & 1, class) {
                (0, Bidi::R) => 1,
                (0, Bidi::AN | Bidi::EN) => 2,
                (1, Bidi::L | Bidi::AN | Bidi::EN) => 1,
                _ => 0,
            };
        classes[i] = *class;
    }
    debug_assert!(pair.len() == levels.len());
}

/// Rule N0: both brackets of a pair get the same direction.
fn resolve_brackets(text: &[char], original: &[Bidi], at: &[usize], t: &mut [Bidi], sos: Bidi, embedding: Bidi) {
    let mut open: Vec<(char, usize)> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for i in 0..t.len() {
        if t[i] != Bidi::ON {
            continue;
        }
        match bracket(text[at[i]]) {
            Some((true, id)) => {
                if open.len() == MAX_BRACKETS {
                    break;
                }
                open.push((id, i));
            }
            Some((false, id)) => {
                if let Some(k) = open.iter().rposition(|o| o.0 == id) {
                    pairs.push((open[k].1, i));
                    open.truncate(k);
                }
            }
            None => {}
        }
    }
    if pairs.is_empty() {
        return;
    }
    pairs.sort_unstable();
    // Number of strong characters of each direction before each position. A pair looks only at
    // characters inside it, and rule N0 has not changed these yet.
    let mut count = vec![[0u32; 2]; t.len() + 1];
    for (i, &class) in t.iter().enumerate() {
        count[i + 1] = count[i];
        match strong(class) {
            Some(Bidi::L) => count[i + 1][0] += 1,
            Some(_) => count[i + 1][1] += 1,
            None => {}
        }
    }
    let same = usize::from(embedding == Bidi::R);
    for (a, b) in pairs {
        let inside = |side: usize| count[b][side] > count[a + 1][side];
        let class = if inside(same) {
            embedding
        } else if inside(1 - same) {
            let before = t[..a].iter().rev().find_map(|&c| strong(c)).unwrap_or(sos);
            if before != embedding { before } else { embedding }
        } else {
            continue;
        };
        for i in [a, b] {
            t[i] = class;
            // Marks on a bracket follow the bracket.
            for k in i + 1..t.len() {
                if original[at[k]] != Bidi::NSM {
                    break;
                }
                t[k] = class;
            }
        }
    }
}

/// Rule L1: levels of the characters of one line. `start..end` is the range of the line.
pub fn line_levels(text: &[char], levels: &[u8], base: u8, start: usize, end: usize) -> Vec<u8> {
    let mut out = levels[start..end].to_vec();
    let mut trailing = true;
    for i in (0..out.len()).rev() {
        let class = bidi_class(text[start + i]);
        match class {
            Bidi::S | Bidi::B => {
                out[i] = base;
                trailing = true;
            }
            Bidi::WS | Bidi::LRI | Bidi::RLI | Bidi::FSI | Bidi::PDI => {
                if trailing {
                    out[i] = base;
                }
            }
            c if removed(c) => {
                if trailing {
                    out[i] = base;
                }
            }
            _ => trailing = false,
        }
    }
    out
}

/// Rule L2: the visual order of items (characters or runs) with these levels, from left to right.
pub fn visual_order(levels: &[u8]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..levels.len()).collect();
    let highest = levels.iter().copied().max().unwrap_or(0);
    let Some(lowest_odd) = levels.iter().copied().filter(|l| l & 1 == 1).min() else { return order };
    for level in (lowest_odd..=highest).rev() {
        let mut i = 0;
        while i < order.len() {
            // The items with this level or higher are together in the order at each step.
            if levels[order[i]] < level {
                i += 1;
                continue;
            }
            let end = (i..order.len()).find(|&k| levels[order[k]] < level).unwrap_or(order.len());
            order[i..end].reverse();
            i = end;
        }
    }
    order
}

/// Ranges of equal level, in logical order.
pub fn level_runs(levels: &[u8]) -> Vec<(usize, usize, u8)> {
    let mut out: Vec<(usize, usize, u8)> = Vec::new();
    for (i, &level) in levels.iter().enumerate() {
        match out.last_mut() {
            Some(run) if run.2 == level => run.1 = i + 1,
            _ => out.push((i, i + 1, level)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    /// The text in display order, for one line.
    fn display(s: &str, direction: Direction) -> String {
        let text = chars(s);
        let (base, levels) = resolve(&text, direction);
        let levels = line_levels(&text, &levels, base, 0, text.len());
        visual_order(&levels).into_iter().map(|i| text[i]).collect()
    }

    #[test]
    fn simple_paragraphs() {
        assert_eq!(resolve(&[], Direction::Auto), (0, vec![]));
        assert_eq!(resolve(&chars("abc 1.5"), Direction::Auto), (0, vec![0; 7]));
        let (base, levels) = resolve(&chars("אבג abc 12"), Direction::Auto);
        assert_eq!((base, levels), (1, vec![1, 1, 1, 1, 2, 2, 2, 2, 2, 2]));
        let (base, levels) = resolve(&chars("car אבג 12."), Direction::Auto);
        assert_eq!((base, levels), (0, vec![0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 0]));
        assert_eq!(resolve(&chars("abc"), Direction::RightToLeft), (1, vec![2, 2, 2]));
        assert_eq!(display("he said אבג דהו.", Direction::Auto), "he said והד גבא.");
        assert_eq!(display("אבג (abc)", Direction::Auto), "(abc) גבא".replace('(', "\u{1}").replace(')', "(").replace('\u{1}', ")"));
    }

    #[test]
    fn numbers_brackets_and_isolates() {
        // The examples of rule N0 in UAX 9, with Hebrew letters for the capitals.
        assert_eq!(resolve(&chars("אב(גד[&הו]!)זח"), Direction::RightToLeft).1, vec![1; 14]);
        assert_eq!(resolve(&chars("smith (fabrikam אבג) דהו"), Direction::RightToLeft).1[5..8], [1, 1, 2]);
        assert_eq!(resolve(&chars("אבג book(s)"), Direction::RightToLeft).1, [1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2]);
        // European numbers after an Arabic letter, a price and a date.
        assert_eq!(resolve(&chars("ب 1,2"), Direction::Auto).1, [1, 1, 2, 2, 2]);
        assert_eq!(resolve(&chars("א $5"), Direction::Auto).1, [1, 1, 2, 2]);
        // An isolate does not change the text around it.
        let text = chars("a \u{2067}אב 1\u{2069} b");
        assert_eq!(resolve(&text, Direction::Auto).1, [0, 0, 0, 1, 1, 1, 2, 0, 0, 0]);
        let text = chars("\u{2068}אב\u{2069} abc");
        assert_eq!(resolve(&text, Direction::Auto).0, 0, "the first strong character is outside the isolate");
        // An override sets the direction of all characters.
        assert_eq!(display("a\u{202E}bcd\u{202C}e", Direction::Auto).replace(['\u{202E}', '\u{202C}'], ""), "adcbe");
    }

    #[test]
    fn line_rule_and_order() {
        let text = chars("אב  ");
        let (base, levels) = resolve(&text, Direction::LeftToRight);
        assert_eq!(line_levels(&text, &levels, base, 0, 4), [1, 1, 0, 0], "spaces at the end of a line follow the paragraph");
        assert_eq!(visual_order(&[1, 1, 2, 2, 1]), [4, 2, 3, 1, 0]);
        assert_eq!(visual_order(&[0, 1, 2, 3, 2, 1, 0]), [0, 5, 2, 3, 4, 1, 6]);
        assert_eq!(level_runs(&[0, 0, 1, 1, 0]), [(0, 2, 0), (2, 4, 1), (4, 5, 0)]);
        let mut seen = visual_order(&[3, 2, 1, 5, 4, 4, 1, 0, 2]);
        seen.sort_unstable();
        assert_eq!(seen, (0..9).collect::<Vec<_>>());
    }

    #[test]
    fn deep_and_broken_nesting_is_safe() {
        for c in ['\u{202B}', '\u{2067}', '\u{202E}', '\u{2068}', '(', '\u{202C}', '\u{2069}'] {
            let mut text = vec![c; 3000];
            text.extend("אb1".chars());
            text.extend(['\u{2069}', '\u{202C}', ')'].iter().cycle().take(5000));
            let (_, levels) = resolve(&text, Direction::Auto);
            assert!(levels.iter().all(|&l| l <= MAX_DEPTH + 1));
            assert_eq!(visual_order(&levels).len(), text.len());
        }
        // All pairs and triples of one character of each class.
        let one = ['a', 'א', 'ب', '1', '+', '$', '٣', ',', '\u{301}', '\u{AD}', '\u{2029}', '\t', ' ', '!', '\u{202A}', '\u{202D}',
            '\u{202B}', '\u{202E}', '\u{202C}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}', '(', ')'];
        for a in one {
            for b in one {
                for c in one {
                    let text = [a, b, c];
                    for d in [Direction::Auto, Direction::LeftToRight, Direction::RightToLeft] {
                        let (base, levels) = resolve(&text, d);
                        assert!(levels.iter().all(|&l| l >= base && l <= base + 6), "{text:?} {levels:?}");
                    }
                }
            }
        }
    }
}
