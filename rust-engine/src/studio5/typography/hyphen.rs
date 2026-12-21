//! Hyphenation of English words with patterns (the method of Liang).
//!
//! A pattern is a group of letters with digits between them. A full stop is the start or the end
//! of a word. The largest digit at a position wins: an odd digit permits a break, and an even
//! digit forbids it. The list is short. It covers common prefixes, endings and pairs of
//! consonants, so many words have fewer break points than in a dictionary.

use std::collections::HashMap;
use std::sync::LazyLock;

const PATTERNS: &str = "
.un1 .un2i .un2an .dis1 .dis2h .dis2a .mis1 .over1 .under1 .inter1 .inter2i .trans1 .trans2i .sub1 .super1 .super2i .con1 .com1
.ex1 .non1 .out1
b1b c1c d1d f1f g1g l1l m1m n1n p1p r1r s1s t1t z1z
b2bed. d2ded. f2fed. g2ged. l2led. m2med. n2ned. p2ped. r2red. s2sed. z2zed.
1ing. 1ings. b1b2ing d1d2ing g1g2ing m1m2ing n1n2ing p1p2ing r1r2ing t1t2ing ad2d3ing f2f3ing l2l3ing s2s3ing z2z3ing
3ble. 3bles. 3cle. 3cles. 3dle. 3dles. 3fle. 3gle. 3gles. 3ple. 3ples. 3tle. 3tles. 3zle. c2kle
1ness. 1ment. 1ments. 1less. 1ful. 1fully. 1tion 1sion 1gion 1ture 1sure. 1tive 1sive 1tial 1cial 1cious 1tious 1cian 1tient 1cient
1tain 1ward. 1wards. 1ship. 1hood. 1where. 1thing. 1self. 1selves. 1graph
n1t n2t3ing n2ted. n2ts n2tl n2tn n2tm n1d n2d3ing n2ded. n2ds n2dn n2dly. n1s n2s3ing n2sed. n2ses. n1f n1v n1c n2c3ing n2ced. n2cer. n2ces. n2ch
l1t l2t3ing l2ted. l2ts l2th l1d l2d3ing l2ded. l2der. l2dh l2ds l1v l2v3ing l2ved. l2ves. l2ver. l1m l2m3ing l2med.
r1t r2t3ing r2ted. r2ter. r2th r2ts r2tl r1d r2d3ing r2ded. r2der. r2dl r2dn r2ds r1m r2m3ing r2med. r2mer. r1n r2n3ing r2ned. r2ner. r2nm r2ns
r1p r2p3ing r2ped. r1s r2s3ing r2sed. r2ses. r2sh r1v r2v3ing r2ved. r2ver. r2ves. r1k r2k3ing r2ked. r2ker. r1g r2g3ing r2ged. r2ger. r2ges. r1f
c1t c2t3ing c2ted. c2tly. c2tn c2tf c2ts p1t p2t3ing p2ted. p2table p2tly. p2tn m1p m2p3ing m2ped. m2per. m2pt m1b m2b3ing m2bed.
x1p x1c x1t x2t3ing x2ted.";

/// For each group of letters, the digits before, between and after its letters.
static TABLE: LazyLock<HashMap<Vec<u8>, Vec<u8>>> = LazyLock::new(|| {
    let mut table = HashMap::new();
    for pattern in PATTERNS.split_ascii_whitespace() {
        let (mut letters, mut digits) = (Vec::new(), vec![0u8]);
        for b in pattern.bytes() {
            if b.is_ascii_digit() {
                if let Some(d) = digits.last_mut() {
                    *d = b - b'0';
                }
            } else {
                letters.push(b);
                digits.push(0);
            }
        }
        table.insert(letters, digits);
    }
    table
});

/// Positions in a word before which a break is possible. At least two letters stay before a
/// break and three after it, and both parts have a vowel.
pub fn break_points(word: &[char]) -> Vec<usize> {
    let n = word.len();
    if !(5..=64).contains(&n) || !word.iter().all(|c| c.is_ascii_alphabetic()) {
        return Vec::new();
    }
    let mut text = vec![b'.'];
    text.extend(word.iter().map(|c| c.to_ascii_lowercase() as u8));
    text.push(b'.');
    let mut level = vec![0u8; text.len() + 1];
    for start in 0..text.len() {
        for end in start + 1..=text.len().min(start + 8) {
            if let Some(digits) = TABLE.get(&text[start..end]) {
                for (i, &d) in digits.iter().enumerate() {
                    level[start + i] = level[start + i].max(d);
                }
            }
        }
    }
    // Letter i of the word is byte i + 1 of the text.
    let vowel = |part: &[u8]| part.iter().any(|b| b"aeiouy".contains(b));
    (2..=n - 3).filter(|&i| level[i + 1] % 2 == 1 && vowel(&text[1..=i]) && vowel(&text[i + 1..=n])).collect()
}

#[cfg(test)]
mod tests {
    use super::break_points;

    #[test]
    fn words_break_at_syllables() {
        for expected in [
            "win-ter",
            "run-ning",
            "call-ing",
            "string",
            "thing",
            "called",
            "hap-pi-ness",
            "na-tion",
            "lit-tle",
            "com-puter",
            "un-der-stand",
            "mo-ment",
            "start-ing",
            "friend-ship",
            "child-hood",
            "doc-tor",
            "unite",
            "cap-tain",
            "govern-ment",
            "sim-ple",
            "abcde",
            "it's",
        ] {
            let word: Vec<char> = expected.chars().filter(|&c| c != '-').collect();
            let mut out = String::new();
            let points = break_points(&word);
            for (i, c) in word.iter().enumerate() {
                if points.contains(&i) {
                    out.push('-');
                }
                out.push(*c);
            }
            assert_eq!(out, expected);
        }
    }
}
