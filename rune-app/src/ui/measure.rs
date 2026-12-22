//! Text widths of the interface font. The view needs them to place popovers under their buttons and to shorten long
//! names, because the framework does not report the size of an element to the view.

/// Advance widths of Inter for the characters 32 to 126, in 1/1000 em, for the weights 400, 500 and 600.
#[rustfmt::skip]
const ADVANCE: [[u16; 95]; 3] = [
    [
        281, 288, 466, 633, 642, 982, 644, 300, 365, 365, 501, 662, 288, 460, 288, 360, 631, 407, 610,
        618, 646, 593, 620, 566, 619, 620, 288, 302, 662, 662, 662, 511, 966, 690, 654, 730, 722, 601,
        590, 746, 743, 269, 571, 672, 565, 903, 753, 765, 639, 765, 644, 642, 646, 744, 690, 985, 682,
        679, 629, 365, 360, 365, 471, 456, 323, 562, 612, 571, 612, 583, 370, 613, 591, 242, 242, 549,
        242, 876, 591, 600, 612, 612, 376, 528, 327, 591, 562, 818, 546, 562, 552, 426, 333, 426, 662,
    ],
    [
        267, 304, 495, 639, 646, 993, 653, 313, 369, 369, 521, 667, 303, 462, 303, 370, 646, 415, 616,
        627, 656, 603, 630, 571, 629, 630, 303, 315, 667, 667, 667, 527, 982, 709, 657, 733, 722, 603,
        589, 748, 745, 272, 575, 688, 565, 913, 756, 767, 642, 769, 648, 646, 653, 740, 709, 1003, 701,
        696, 641, 369, 370, 369, 477, 463, 337, 568, 618, 577, 618, 587, 379, 620, 602, 252, 252, 559,
        252, 888, 602, 604, 618, 618, 387, 539, 340, 602, 575, 829, 557, 575, 559, 440, 346, 440, 667,
    ],
    [
        252, 321, 523, 644, 650, 1004, 663, 326, 373, 373, 540, 673, 319, 465, 319, 379, 660, 423, 623,
        636, 666, 612, 640, 576, 640, 640, 319, 329, 673, 673, 673, 543, 999, 728, 659, 737, 722, 605,
        588, 749, 746, 277, 580, 703, 565, 922, 759, 769, 645, 773, 652, 650, 660, 736, 728, 1020, 720,
        713, 652, 373, 379, 373, 481, 469, 351, 574, 624, 583, 624, 591, 389, 625, 612, 262, 262, 569,
        262, 900, 612, 609, 624, 624, 397, 549, 353, 612, 587, 839, 569, 588, 566, 455, 359, 455, 673,
    ],
];

fn advance(c: char, weight: f32) -> f32 {
    let i = c as usize;
    if (32..127).contains(&i) {
        let i = i - 32;
        let (lo, hi, k) = if weight <= 500.0 { (0, 1, (weight - 400.0) / 100.0) } else { (1, 2, (weight - 500.0) / 100.0) };
        let k = k.clamp(0.0, 1.0);
        return (ADVANCE[lo][i] as f32 * (1.0 - k) + ADVANCE[hi][i] as f32 * k) / 1000.0;
    }
    match c {
        '…' => 0.86,
        '·' | '‘' | '’' => 0.3,
        '×' | '−' | '±' | '–' => 0.66,
        '—' | '⌘' | '⌥' | '⇧' | '⌃' | '←' | '→' | '↑' | '↓' => 1.0,
        // Wide characters: Hangul, CJK, kana, full-width forms and emoji.
        '\u{1100}'..='\u{11ff}' | '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}' => 1.0,
        c if c as u32 >= 0x1f000 => 1.25,
        c if c.is_control() => 0.0,
        _ => 0.6,
    }
}

/// Width of one line of text in logical pixels.
pub fn width(text: &str, size: f32, weight: f32) -> f32 {
    text.chars().map(|c| advance(c, weight)).sum::<f32>() * size
}

pub fn ty(text: &str) -> f32 {
    width(text, 12.0, 450.0)
}

pub fn med(text: &str) -> f32 {
    width(text, 12.0, 500.0)
}

pub fn small(text: &str) -> f32 {
    width(text, 11.0, 450.0)
}

/// The text, shortened with an ellipsis so that it fits into `max` pixels.
pub fn fit(text: &str, max: f32, size: f32, weight: f32) -> String {
    if width(text, size, weight) <= max {
        return text.to_string();
    }
    let room = max - advance('…', weight) * size;
    let mut used = 0.0;
    let mut out = String::new();
    for c in text.chars() {
        used += advance(c, weight) * size;
        if used > room {
            break;
        }
        out.push(c);
    }
    let kept = out.trim_end().len();
    out.truncate(kept);
    out.push('…');
    out
}

/// A file name or path: the end is the important part, so the middle is removed.
pub fn fit_middle(text: &str, max: f32, size: f32, weight: f32) -> String {
    if width(text, size, weight) <= max {
        return text.to_string();
    }
    let room = max - advance('…', weight) * size;
    let chars: Vec<char> = text.chars().collect();
    let (mut head, mut tail, mut used) = (0usize, chars.len(), 0.0);
    // Take two characters from the end for each character from the start.
    while head < tail {
        let from_end = head * 2 >= chars.len() - tail;
        let c = if from_end { chars[tail - 1] } else { chars[head] };
        used += advance(c, weight) * size;
        if used > room {
            break;
        }
        if from_end { tail -= 1 } else { head += 1 }
    }
    chars[..head].iter().chain(std::iter::once(&'…')).chain(&chars[tail..]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widths_grow_with_text_size_and_weight() {
        assert_eq!(ty(""), 0.0);
        assert!(ty("Layer 10") > ty("Layer 1"));
        assert!(width("Opacity", 12.0, 600.0) > width("Opacity", 12.0, 400.0));
        assert!((width("Opacity", 24.0, 450.0) - 2.0 * ty("Opacity")).abs() < 0.01);
        // "Opacity" in Inter Regular at 1000 px has a width of 3670 px in FreeType. The table has no kerning.
        assert!((width("Opacity", 1000.0, 400.0) / 3670.0 - 1.0).abs() < 0.01);
    }

    #[test]
    fn long_names_become_shorter_than_the_limit() {
        for name in
            ["Background copy with a very long name", "Überlagerungsebene für Schatten", "背景レイヤーのコピー 背景レイヤー", "🙂🙂🙂🙂🙂🙂🙂🙂🙂🙂"]
        {
            for max in [40.0, 80.0, 120.0] {
                let a = fit(name, max, 12.0, 450.0);
                assert!(ty(&a) <= max + 0.01, "{a}");
                assert!(a.ends_with('…'));
                let b = fit_middle(name, max, 12.0, 450.0);
                assert!(ty(&b) <= max + 0.01, "{b}");
                assert!(b.contains('…'));
            }
        }
        assert_eq!(fit("Sky", 200.0, 12.0, 450.0), "Sky");
        assert!(fit_middle("a-very-long-file-name.psd", 90.0, 12.0, 450.0).ends_with(".psd"));
    }
}
