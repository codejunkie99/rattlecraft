//! Shaping: from characters to positioned glyphs.
//!
//! The order of the work: normalization for the font, joining forms, substitution (`GSUB`),
//! advances, positioning (`GPOS` or `kern`), and the correction of marks and hidden characters.

use ttf_parser::{Face, GlyphId};

use super::fonts::{FontInstance, Tag};
use super::otl::{Feature, Glyph, MARK, Plan, PlanKey, Run, flag, mask};
use super::unicode::{self, Joining, Script};

/// Glyph number for a character that must not be visible.
pub const NO_GLYPH: u16 = 0xFFFF;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Flow {
    #[default]
    LeftToRight,
    RightToLeft,
    /// Upright glyphs in a vertical line.
    TopToBottom,
}

/// Text of one font, script, language and direction.
pub struct Input<'a> {
    pub font: &'a FontInstance,
    pub chars: &'a [char],
    /// Position in the paragraph of each character. More than one character can have the same
    /// position, for example the two letters of a capital sharp s.
    pub clusters: &'a [u32],
    /// Joining form of each character (see [`joining_forms`]). Empty for text without joining.
    pub forms: &'a [u8],
    /// Positions at which a ligature must stop, in ascending order.
    pub barriers: &'a [u32],
    pub script: Script,
    pub language: &'a str,
    pub flow: Flow,
    /// Features that differ from the default. Value 0 switches a feature off.
    pub features: &'a [(Tag, u16)],
    pub kerning: bool,
}

/// A glyph of the result, in font units. The list has the logical order of the text also for
/// right-to-left text.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShapedGlyph {
    pub id: u16,
    pub cluster: u32,
    /// Advance along the line.
    pub advance: i32,
    pub x: i32,
    pub y: i32,
    /// A line break before this glyph needs new shaping.
    pub unsafe_to_break: bool,
    pub mark: bool,
}

/// OpenType language system tags for a language code such as `tr` or `zh-Hant`.
pub fn language_tags(code: &str) -> Vec<Tag> {
    const TAGS: &str = "ar ARA,az AZE,be BEL,bg BGR,bs BOS,ca CAT,crh CRT,cs CSY,cy WEL,da DAN,de DEU,el ELL,en ENG,eo NTO,es ESP,et ETI,\
        eu EUQ,fa FAR,fi FIN,fr FRA,ga IRI,gd GAE,gl GAL,he IWR,hi HIN,hr HRV,hu HUN,is ISL,it ITA,ja JAN,kk KAZ,ko KOR,ku KUR,la LAT,\
        lt LTH,lv LVI,mk MKD,mo MOL,mt MTS,nb NOR,nl NLD,nn NYN,no NOR,pl PLK,pt PTG,ro ROM,ru RUS,sd SND,sk SKY,sl SLV,sq SQI,sr SRB,\
        sv SVE,th THA,tr TRK,tt TAT,ug UYG,uk UKR,ur URD,vi VIT,yi JII";
    let lower = code.to_ascii_lowercase();
    let main = lower.split(['-', '_']).next().unwrap_or("");
    if main == "zh" {
        return if lower.contains("hk") {
            vec![*b"ZHH ", *b"ZHT "]
        } else if lower.contains("hant") || lower.contains("tw") {
            vec![*b"ZHT "]
        } else {
            vec![*b"ZHS "]
        };
    }
    TAGS.split(',')
        .map(|e| e.trim())
        .find_map(|e| e.split_once(' ').filter(|(c, _)| *c == main))
        .map(|(_, t)| [t.as_bytes()[0], t.as_bytes()[1], t.as_bytes()[2], b' '])
        .into_iter()
        .collect()
}

/// The joining form of each letter: 0 none, 1 isolated, 2 final, 3 initial, 4 medial. The text
/// must be a complete paragraph, because the letters on both sides decide the form.
pub fn joining_forms(text: &[char]) -> Vec<u8> {
    let mut forms = vec![0u8; text.len()];
    // The last character that is not transparent, and whether it can join the next one.
    let mut last: Option<(usize, Joining)> = None;
    for (i, &c) in text.iter().enumerate() {
        let kind = unicode::joining_type(c);
        if kind == Joining::Transparent {
            continue;
        }
        let from_left = last.is_some_and(|(_, k)| matches!(k, Joining::Dual | Joining::Left | Joining::Causing));
        let joins = from_left && matches!(kind, Joining::Dual | Joining::Right | Joining::Causing);
        if joins && let Some((p, _)) = last {
            forms[p] = match forms[p] {
                1 => 3,
                2 => 4,
                f => f,
            };
        }
        if matches!(kind, Joining::Dual | Joining::Right | Joining::Left) {
            forms[i] = if joins { 2 } else { 1 };
        }
        last = Some((i, kind));
    }
    forms
}

/// One character with its glyph, during normalization.
#[derive(Clone, Copy)]
struct Item {
    c: char,
    glyph: u16,
    cluster: u32,
    form: u8,
    class: u8,
    /// Width class of a space that the font does not have.
    space: u8,
}

/// Shapes a run. Long runs are divided at spaces, so that the time grows in proportion to the
/// length of the text.
pub fn shape(input: &Input) -> Vec<ShapedGlyph> {
    const LONGEST: usize = 2048;
    if input.chars.len() <= LONGEST {
        return shape_part(input, 0, input.chars.len());
    }
    let mut out = Vec::with_capacity(input.chars.len());
    let mut start = 0;
    while start < input.chars.len() {
        let limit = (start + LONGEST).min(input.chars.len());
        let end = if limit == input.chars.len() {
            limit
        } else {
            // A space is the best place. Without a space, use the start of a cluster.
            let space = (start + LONGEST / 2..limit).rev().find(|&i| input.chars[i - 1] == ' ' && !unicode::is_mark(input.chars[i]));
            space.or_else(|| (start + LONGEST / 2..limit).rev().find(|&i| !unicode::is_mark(input.chars[i]))).unwrap_or(limit)
        };
        out.extend(shape_part(input, start, end));
        start = end;
    }
    out
}

fn shape_part(input: &Input, start: usize, end: usize) -> Vec<ShapedGlyph> {
    let font = input.font;
    font.with_face(|face| {
        let backward = input.flow == Flow::RightToLeft;
        let vertical = input.flow == Flow::TopToBottom;
        let tables = font.font.layout();
        let plan = tables.plan(plan_key(input));
        let has_gpos = tables.gpos.is_some();
        let use_kern_table = tables.has_kern_table() && !(has_gpos && plan.has_kern) && input.kerning && !vertical;

        let items = normalize(input, start, end, face, &plan);
        let mut glyphs: Vec<Glyph> = items.iter().map(glyph_of).collect();
        for (i, g) in glyphs.iter_mut().enumerate() {
            // Barriers are positions in the text. The first glyph at or after one gets the flag.
            let from = if i == 0 { items[0].cluster } else { items[i - 1].cluster + 1 };
            let k = input.barriers.partition_point(|&b| b < from);
            if input.barriers.get(k).is_some_and(|&b| b <= g.cluster) {
                g.flags |= flag::BARRIER;
            }
        }
        mark_fractions(&mut glyphs);
        let arabic = input.script == Script::ARABIC && !vertical;
        if arabic && !plan.has_forms {
            presentation_forms(&items, &mut glyphs, font);
        }

        let mut run = Run::new(tables, &font.coords, glyphs, backward, vertical);
        for stage in 0..=Run::substitution_stages(&plan) {
            run.substitute(&plan, stage);
        }

        let em = f32::from(face.units_per_em());
        for g in &mut run.glyphs {
            if vertical {
                let (advance, x, y) = vertical_metrics(face, g.id);
                (g.y_advance, g.x_offset, g.y_offset) = (-advance, -x, -y);
            } else {
                g.x_advance = i32::from(face.glyph_hor_advance(GlyphId(g.id)).unwrap_or(0));
            }
        }
        if has_gpos {
            run.position(&plan);
        }
        if use_kern_table {
            run.apply_kern_table();
        }
        for g in run.glyphs.iter_mut().filter(|g| g.class == MARK) {
            // Without a GPOS table, a mark with an advance is drawn after its base glyph.
            if !has_gpos && !backward && !vertical {
                g.x_offset -= g.x_advance;
            }
            (g.x_advance, g.y_advance) = (0, 0);
        }
        for g in run.glyphs.iter_mut().filter(|g| g.has(flag::IGNORABLE) && !g.has(flag::SUBSTITUTED)) {
            (g.x_advance, g.y_advance, g.x_offset, g.y_offset) = (0, 0, 0, 0);
        }
        run.finish_attachments();
        if !vertical {
            fallback_spaces(&items, &mut run.glyphs, face, em);
            if !has_gpos {
                fallback_marks(&mut run.glyphs, face, backward);
            }
        }
        run.glyphs
            .iter()
            .map(|g| ShapedGlyph {
                id: if g.has(flag::IGNORABLE) && !g.has(flag::SUBSTITUTED) { NO_GLYPH } else { g.id },
                cluster: g.cluster,
                advance: if vertical { -g.y_advance } else { g.x_advance },
                x: g.x_offset,
                y: g.y_offset,
                unsafe_to_break: g.has(flag::UNSAFE),
                mark: g.class == MARK,
            })
            .collect()
    })
    .unwrap_or_default()
}

fn glyph_of(i: &Item) -> Glyph {
    let mut flags = 0;
    if unicode::is_default_ignorable(i.c) {
        flags |= flag::IGNORABLE;
        flags |= match i.c {
            '\u{200C}' => flag::NON_JOINER,
            '\u{200D}' => flag::JOINER,
            '\u{34F}' | '\u{180B}'..='\u{180F}' | '\u{E0020}'..='\u{E007F}' => flag::HIDDEN,
            _ => 0,
        };
    }
    if unicode::category(i.c) == unicode::Category::Mark {
        flags |= flag::UNICODE_MARK;
    }
    let form = match i.form {
        0 => 0,
        f => mask::FORMS[usize::from(f - 1) & 3],
    };
    Glyph { id: i.glyph, cluster: i.cluster, code: i.c, mask: mask::ALL | form, flags, ..Glyph::default() }
}

/// The features of a run in their order. The lists agree with the OpenType recommendations for
/// general text and for Arabic.
fn plan_key(input: &Input) -> PlanKey {
    let user = |tag: &Tag| input.features.iter().rev().find(|f| f.0 == *tag).map(|f| f.1);
    let vertical = input.flow == Flow::TopToBottom;
    let joining = !vertical && !input.forms.is_empty() && input.script != Script::LATIN;
    let mut substitutions = vec![Feature::new(b"rvrn", 0)];
    substitutions.push(Feature::new(if input.flow == Flow::RightToLeft { b"rtla" } else { b"ltra" }, 0));
    let mut stage = 1;
    let mut add = |tag: &Tag, stage: u8, mask: u32, manual_joiner: bool| {
        let value = user(tag).unwrap_or(1);
        substitutions.push(Feature { tag: *tag, value, mask, stage, manual_joiner });
    };
    if joining {
        add(b"ccmp", stage, mask::ALL, true);
        add(b"locl", stage, mask::ALL, true);
        for (tag, m) in [(b"isol", 0), (b"fina", 1), (b"medi", 3), (b"init", 2)] {
            stage += 1;
            add(tag, stage, mask::FORMS[m], true);
        }
        stage += 1;
        add(b"rlig", stage, mask::ALL, true);
        stage += 1;
        add(b"rclt", stage, mask::ALL, true);
        add(b"calt", stage, mask::ALL, true);
        stage += 1;
        add(b"mset", stage, mask::ALL, false);
    } else {
        for tag in [b"ccmp", b"locl", b"rlig"] {
            add(tag, stage, mask::ALL, false);
        }
        if vertical {
            // `vrt2` is the older name. A font with both features needs only `vert`.
            let vert = input.font.font.layout().features().contains(b"vert");
            add(if vert { b"vert" } else { b"vrt2" }, stage, mask::ALL, false);
        } else {
            add(b"calt", stage, mask::ALL, false);
            add(b"rclt", stage, mask::ALL, false);
        }
    }
    if !vertical {
        add(b"clig", stage, mask::ALL, false);
        add(b"liga", stage, mask::ALL, false);
    }
    // Fractions with U+2044 are automatic. The masks select the digits before and after it.
    let all = |tag: &Tag, part: u32| if user(tag).unwrap_or(0) > 0 { mask::ALL } else { part };
    for (tag, part) in [(b"frac", mask::FRACTION), (b"numr", mask::NUMERATOR), (b"dnom", mask::DENOMINATOR)] {
        let m = all(tag, part);
        substitutions.push(Feature { tag: *tag, value: user(tag).unwrap_or(1), mask: m, stage, manual_joiner: false });
    }
    let known: Vec<Tag> = substitutions.iter().map(|f| f.tag).collect();
    let mut positions: Vec<Feature> = Vec::new();
    let base: &[&Tag] = if vertical { &[b"abvm", b"blwm", b"mark", b"mkmk"] } else { &[b"abvm", b"blwm", b"mark", b"mkmk", b"curs", b"dist"] };
    positions.extend(base.iter().map(|t| Feature::new(t, 0)));
    if input.kerning && user(b"kern") != Some(0) {
        positions.push(Feature::new(if vertical { b"vkrn" } else { b"kern" }, 0));
    }
    for &(tag, value) in input.features {
        if value == 0 || known.contains(&tag) || &tag == b"kern" {
            continue;
        }
        substitutions.push(Feature { tag, value, mask: mask::ALL, stage, manual_joiner: false });
        positions.push(Feature { tag, value, mask: mask::ALL, stage: 0, manual_joiner: false });
    }
    PlanKey {
        scripts: input.script.opentype_tags(),
        languages: language_tags(input.language),
        substitutions,
        positions,
        coords: input.font.coords.clone(),
    }
}

// ---------------------------------------------------------------------------------------------
// Normalization

/// Selects a composed or decomposed form for which the font has glyphs, and sorts the marks.
fn normalize(input: &Input, start: usize, end: usize, face: &Face, plan: &Plan) -> Vec<Item> {
    let map = &input.font.font.map;
    let glyph = |c: char| map.glyph(c);
    let mut out: Vec<Item> = Vec::with_capacity(end - start);
    let mut i = start;
    while i < end {
        let mut c = input.chars[i];
        if input.flow == Flow::RightToLeft
            && let Some(m) = unicode::mirrored(c)
            && glyph(m).is_some()
        {
            c = m;
        }
        let form = input.forms.get(i).copied().unwrap_or(0);
        let cluster = input.clusters[i];
        let item = |c: char, glyph: u16| Item { c, glyph, cluster, form, class: unicode::display_combining_class(c), space: 0 };
        let marks_follow = input.chars.get(i + 1).is_some_and(|&n| i + 1 < end && unicode::is_mark(n));
        // A variation selector picks another glyph for the character before it.
        if let Some(&v) = input.chars.get(i + 1)
            && i + 1 < end
            && unicode::is_variation_selector(v)
            && let Some(g) = face.glyph_variation_index(c, v)
            && g.0 < face.number_of_glyphs()
        {
            out.push(item(c, g.0));
            i += 2;
            continue;
        }
        i += 1;
        let in_cluster = marks_follow || unicode::is_mark(c);
        if !in_cluster && let Some(g) = glyph(c) {
            out.push(item(c, g));
            continue;
        }
        let mut parts = Vec::new();
        if decompose(c, !in_cluster, &glyph, &mut parts, 0) {
            out.extend(parts.into_iter().map(|(c, g)| item(c, g)));
            continue;
        }
        if let Some(g) = glyph(c) {
            out.push(item(c, g));
            continue;
        }
        let space = space_kind(c);
        if space != 0
            && let Some(g) = glyph(' ')
        {
            out.push(Item { space, ..item(c, g) });
        } else if c == '\u{2011}'
            && let Some(g) = glyph('\u{2010}').or_else(|| glyph('-'))
        {
            out.push(item(c, g));
        } else if c == '\u{2010}'
            && let Some(g) = glyph('-')
        {
            out.push(item(c, g));
        } else {
            out.push(item(c, 0));
        }
    }
    if out.iter().all(|i| i.class == 0) {
        return out;
    }
    // Sort the marks of each cluster.
    let mut k = 0;
    while k < out.len() {
        if out[k].class == 0 {
            k += 1;
            continue;
        }
        let end = (k..out.len()).find(|&e| out[e].class == 0).unwrap_or(out.len());
        if end - k <= 32 {
            let first = out[k..end].iter().map(|i| i.cluster).min().unwrap_or(0);
            if out[k..end].windows(2).any(|w| w[0].class > w[1].class) {
                out[k..end].sort_by_key(|i| i.class);
                // Marks that changed their place are one cluster.
                out[k..end].iter_mut().for_each(|i| i.cluster = first);
            }
            if input.script == Script::HEBREW {
                order_hebrew_meteg(&mut out[k..end]);
            } else if input.script == Script::ARABIC {
                order_arabic_marks(&mut out[k..end]);
            }
        }
        k = end;
    }
    // Compose the marks with their base where the font has the composed character.
    let mut result: Vec<Item> = Vec::with_capacity(out.len());
    let mut starter = 0;
    for item in out {
        if !result.is_empty() && unicode::is_mark(item.c) && (starter + 1 == result.len() || result[result.len() - 1].class < item.class) {
            let base = result[starter];
            let whole = unicode::compose(base.c, item.c)
                .or_else(|| if input.script == Script::HEBREW && !plan.has_mark { compose_hebrew(base.c, item.c) } else { None });
            if let Some(w) = whole
                && let Some(g) = glyph(w)
            {
                let cluster = base.cluster.min(item.cluster);
                result[starter] = Item { c: w, glyph: g, class: unicode::display_combining_class(w), cluster, ..base };
                result[starter + 1..].iter_mut().for_each(|i| i.cluster = cluster);
                continue;
            }
        }
        result.push(item);
        if item.class == 0 {
            starter = result.len() - 1;
        }
    }
    result
}

/// Splits a character into parts for which the font has glyphs. The result is false when there
/// are no such parts. With `short`, the first part stays composed when possible.
fn decompose(c: char, short: bool, glyph: &dyn Fn(char) -> Option<u16>, out: &mut Vec<(char, u16)>, depth: u8) -> bool {
    let Some((a, b)) = unicode::decompose(c) else { return false };
    let second = if b == '\0' { None } else { glyph(b) };
    if b != '\0' && second.is_none() || depth > 8 {
        return false;
    }
    let first = glyph(a);
    let done = if short && let Some(g) = first {
        out.push((a, g));
        true
    } else if decompose(a, short, glyph, out, depth + 1) {
        true
    } else if let Some(g) = first {
        out.push((a, g));
        true
    } else {
        false
    };
    if done && let Some(g) = second {
        out.push((b, g));
    }
    done
}

/// Precomposed Hebrew letters that Unicode normalization does not produce. Old fonts without
/// mark positions have them.
fn compose_hebrew(a: char, b: char) -> Option<char> {
    let dagesh = "\u{FB30}\u{FB31}\u{FB32}\u{FB33}\u{FB34}\u{FB35}\u{FB36}\0\u{FB38}\u{FB39}\u{FB3A}\u{FB3B}\u{FB3C}\0\u{FB3E}\0\u{FB40}\u{FB41}\0\u{FB43}\u{FB44}\0\u{FB46}\u{FB47}\u{FB48}\u{FB49}\u{FB4A}";
    Some(match (a, b) {
        ('\u{5D9}', '\u{5B4}') => '\u{FB1D}',
        ('\u{5F2}', '\u{5B7}') => '\u{FB1F}',
        ('\u{5D0}', '\u{5B7}') => '\u{FB2E}',
        ('\u{5D0}', '\u{5B8}') => '\u{FB2F}',
        ('\u{5D5}', '\u{5B9}') => '\u{FB4B}',
        ('\u{5D0}'..='\u{5EA}', '\u{5BC}') => dagesh.chars().nth(a as usize - 0x5D0).filter(|&c| c != '\0')?,
        ('\u{FB2A}', '\u{5BC}') | ('\u{FB49}', '\u{5C1}') => '\u{FB2C}',
        ('\u{FB2B}', '\u{5BC}') | ('\u{FB49}', '\u{5C2}') => '\u{FB2D}',
        ('\u{5D1}', '\u{5BF}') => '\u{FB4C}',
        ('\u{5DB}', '\u{5BF}') => '\u{FB4D}',
        ('\u{5E4}', '\u{5BF}') => '\u{FB4E}',
        ('\u{5E9}', '\u{5C1}') => '\u{FB2A}',
        ('\u{5E9}', '\u{5C2}') => '\u{FB2B}',
        _ => return None,
    })
}

/// A meteg goes before a hiriq or sheva that follows a patah or qamats.
fn order_hebrew_meteg(marks: &mut [Item]) {
    for i in 2..marks.len() {
        if matches!(marks[i - 2].class, 20 | 21) && matches!(marks[i - 1].class, 22 | 23) && matches!(marks[i].class, 25 | 220) {
            let cluster = marks[i - 1].cluster.min(marks[i].cluster);
            marks.swap(i - 1, i);
            (marks[i - 1].cluster, marks[i].cluster) = (cluster, cluster);
            break;
        }
    }
}

/// Hamza and some small signs go before the other Arabic marks (UTR 53).
fn order_arabic_marks(marks: &mut [Item]) {
    let first = |c: char| matches!(c as u32, 0x654 | 0x655 | 0x658 | 0x6DC | 0x6E3 | 0x6E7 | 0x6E8 | 0x8CA | 0x8CB | 0x8CD..=0x8CF | 0x8D3 | 0x8F3);
    let mut start = 0;
    for class in [220, 230] {
        let Some(i) = marks.iter().position(|m| m.class == class) else { continue };
        let count = marks[i..].iter().take_while(|m| m.class == class && first(m.c)).count();
        if count == 0 {
            continue;
        }
        let cluster = marks[start..i + count].iter().map(|m| m.cluster).min().unwrap_or(0);
        marks[start..i + count].rotate_right(count);
        for m in &mut marks[start..i + count] {
            m.cluster = cluster;
        }
        for m in &mut marks[start..start + count] {
            // Keep the list in ascending order. The fallback for mark positions reads the class.
            m.class = if class == 220 { 25 } else { 26 };
        }
        start += count;
    }
}

// ---------------------------------------------------------------------------------------------
// Fallbacks for fonts without the tables

/// Width class of a space: a divisor of the em, or a special value from 100.
fn space_kind(c: char) -> u8 {
    match c {
        '\u{A0}' => 100,
        '\u{2000}' | '\u{2002}' => 2,
        '\u{2001}' | '\u{2003}' | '\u{3000}' => 1,
        '\u{2004}' => 3,
        '\u{2005}' => 4,
        '\u{2006}' => 6,
        '\u{2007}' => 101,
        '\u{2008}' => 102,
        '\u{2009}' => 5,
        '\u{200A}' => 16,
        '\u{202F}' => 103,
        '\u{205F}' => 104,
        _ => 0,
    }
}

fn fallback_spaces(items: &[Item], glyphs: &mut [Glyph], face: &Face, em: f32) {
    if items.iter().all(|i| i.space == 0) {
        return;
    }
    let width = |c: char| face.glyph_index(c).and_then(|g| face.glyph_hor_advance(g)).map(i32::from);
    for g in glyphs {
        let Some(item) = items.iter().find(|i| i.space != 0 && i.cluster == g.cluster && i.c == g.code) else { continue };
        let new = match item.space {
            100 => None,
            101 => ('0'..='9').find_map(width),
            102 => width('.').or_else(|| width(',')),
            103 => width(' ').map(|w| w / 2),
            104 => Some((em * 4.0 / 18.0).round() as i32),
            n => Some((em / f32::from(n)).round() as i32),
        };
        if let Some(w) = new {
            g.x_advance = w;
        }
    }
}

/// Arabic letters from the presentation form blocks, for fonts without `GSUB` forms.
fn presentation_forms(items: &[Item], glyphs: &mut Vec<Glyph>, font: &FontInstance) {
    let map = &font.font.map;
    for (g, item) in glyphs.iter_mut().zip(items) {
        // The table has the order isolated, final, initial, medial.
        if let 1..=4 = item.form
            && let Some(id) = unicode::arabic_form(item.c, item.form - 1).and_then(|c| map.glyph(c))
        {
            g.id = id;
        }
    }
    let mut i = 0;
    while i < glyphs.len() {
        // A lam that joins an alef makes a ligature. Marks between them stay after the ligature.
        let form = glyphs[i].mask;
        if glyphs[i].code == '\u{644}'
            && form & (mask::FORMS[2] | mask::FORMS[3]) != 0
            && let Some(k) = (i + 1..glyphs.len()).find(|&k| !glyphs[k].has(flag::UNICODE_MARK))
            && let Some(id) = unicode::lam_alef(glyphs[k].code, u8::from(form & mask::FORMS[3] != 0)).and_then(|c| map.glyph(c))
        {
            let cluster = glyphs[i].cluster;
            glyphs[i].id = id;
            glyphs[i + 1..k].iter_mut().for_each(|g| g.cluster = cluster);
            glyphs.remove(k);
        }
        i += 1;
    }
}

/// Selects the digits around a fraction slash (U+2044).
fn mark_fractions(glyphs: &mut [Glyph]) {
    let mut i = 0;
    while i < glyphs.len() {
        if glyphs[i].code != '\u{2044}' {
            i += 1;
            continue;
        }
        let digit = |g: &Glyph| g.code.is_numeric() && g.code.to_digit(10).is_some();
        let start = (0..i).rev().take_while(|&k| digit(&glyphs[k])).last().unwrap_or(i);
        let end = (i + 1..glyphs.len()).take_while(|&k| digit(&glyphs[k])).last().map_or(i + 1, |k| k + 1);
        if start < i && end > i + 1 {
            glyphs[start..i].iter_mut().for_each(|g| g.mask |= mask::FRACTION | mask::NUMERATOR);
            glyphs[i].mask |= mask::FRACTION;
            glyphs[i + 1..end].iter_mut().for_each(|g| g.mask |= mask::FRACTION | mask::DENOMINATOR);
            glyphs[start + 1..end].iter_mut().for_each(|g| g.flags |= flag::UNSAFE);
        }
        i = end;
    }
}

/// Advance and origin of a glyph in a vertical line. The origin is the center of the top edge.
fn vertical_metrics(face: &Face, glyph: u16) -> (i32, i32, i32) {
    let id = GlyphId(glyph);
    let x = i32::from(face.glyph_hor_advance(id).unwrap_or(0)) / 2;
    let em = i32::from(face.units_per_em());
    let (ascent, descent) = match (face.typographic_ascender(), face.typographic_descender()) {
        // Fonts for vertical text have an em box here.
        (Some(a), Some(d)) if i32::from(a) - i32::from(d) > 0 => (i32::from(a), i32::from(d)),
        _ => (i32::from(face.ascender()), i32::from(face.descender())),
    };
    let advance = face.glyph_ver_advance(id).map_or(em, i32::from);
    let origin = face.glyph_y_origin(id).map(i32::from).or_else(|| {
        let top = face.glyph_ver_side_bearing(id)?;
        Some(i32::from(face.glyph_bounding_box(id)?.y_max) + i32::from(top))
    });
    // Without vertical metrics, center the ascent and descent in the em.
    (advance, x, origin.unwrap_or(ascent + (em - (ascent - descent)) / 2))
}

/// Places marks above, below or on their base glyph for fonts without `GPOS`.
fn fallback_marks(glyphs: &mut [Glyph], face: &Face, backward: bool) {
    let gap = i32::from(face.units_per_em()) / 16;
    let extent = |g: u16| face.glyph_bounding_box(GlyphId(g)).map(|b| [b.x_min, b.y_min, b.x_max, b.y_max].map(i32::from));
    let mut i = 0;
    while i < glyphs.len() {
        let end = (i + 1..glyphs.len()).find(|&k| !glyphs[k].has(flag::UNICODE_MARK)).unwrap_or(glyphs.len());
        let base = glyphs[i];
        let (start, marks) = (i, i + 1..end);
        i = end;
        let Some(body) = extent(base.id).filter(|_| !base.has(flag::UNICODE_MARK)) else { continue };
        let width = i32::from(face.glyph_hor_advance(GlyphId(base.id)).unwrap_or(0));
        let (mut top, mut bottom) = (body[3], body[1]);
        for k in marks {
            let Some(m) = extent(glyphs[k].id) else { continue };
            let g = &mut glyphs[k];
            let middle = if backward { 0 } else { -base.x_advance } + base.x_offset + (width - (m[2] - m[0])) / 2 - m[0];
            (g.x_offset, g.y_offset) = (middle, base.y_offset);
            match mark_place(g.code) {
                Place::Above => {
                    let up = top + gap - m[1];
                    // The mark can be a little above the base already. Do not move it down much.
                    let up = if up < 0 { up / 2 } else { up };
                    g.y_offset += up;
                    top = m[3] + up;
                }
                Place::Below => {
                    let down = (bottom - gap - m[3]).min(0);
                    g.y_offset += down;
                    bottom = m[1] + down;
                }
                Place::Attached => {}
                Place::TopLeft => g.x_offset = middle - (width - (m[2] - m[0])) / 2,
                Place::TopRight => g.x_offset = middle + (width - (m[2] - m[0])) / 2,
            }
            g.flags |= flag::UNSAFE;
        }
        debug_assert!(start < end);
    }
}

enum Place {
    Above,
    Below,
    Attached,
    TopLeft,
    TopRight,
}

fn mark_place(c: char) -> Place {
    match unicode::combining_class(c) {
        // Hebrew points and Arabic vowels have classes of their own.
        10..=18 | 20 | 22 | 29 | 32 | 220 | 118 | 129 | 132 => Place::Below,
        19 | 25 => Place::TopLeft,
        24 => Place::TopRight,
        21 | 200..=212 => Place::Attached,
        228 => Place::TopLeft,
        232 => Place::TopRight,
        _ => Place::Above,
    }
}
