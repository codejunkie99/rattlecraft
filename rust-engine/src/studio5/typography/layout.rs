//! Line layout: runs of one font, line breaks, justification, positions of glyphs and carets.

use std::collections::HashMap;
use std::sync::Arc;

use rayon::prelude::*;

use super::bidi::{self, Direction};
use super::fonts::{FontInstance, Library, Resolved};
use super::hyphen;
use super::linebreak::{Break, Kinsoku, line_breaks};
use super::model::{Align, Caps, CharStyle, Composer, Kerning, KinsokuRule, ParagraphStyle, Position, TextDirection, TextModel};
use super::shape::{self, Flow, Input, NO_GLYPH, ShapedGlyph};
use super::unicode::{self, Script, Vertical};

/// Size of superscript and subscript, their shift, and the size of small capitals.
const SCRIPT_SIZE: f32 = 0.583;
const SCRIPT_SHIFT: f32 = 0.333;
const SMALL_CAPS: f32 = 0.7;
const TAB: f32 = 36.0;

/// A glyph in the space of the text. y grows downward.
#[derive(Clone, Debug)]
pub struct Placed {
    pub font: Arc<FontInstance>,
    pub id: u16,
    pub x: f32,
    pub y: f32,
    /// Pixels for one font unit.
    pub scale: (f32, f32),
    /// Length of the characters of the glyph along the line, and their start on the line.
    pub advance: f32,
    pub left: f32,
    /// The first glyph of its characters. Lines under the text follow these glyphs.
    pub lead: bool,
    /// Character of the text to which the glyph belongs.
    pub cluster: usize,
    /// Index of the style range.
    pub span: usize,
    pub line: usize,
    /// The glyph is turned by 90 degrees to the right: letters in a vertical line.
    pub turned: bool,
}

/// A line of text. In vertical text, a line is a column: the values left and right are positions
/// from the top of the text, and the baseline is the middle of the column, measured from
/// [`Layout::origin`] to the left.
#[derive(Clone, Debug, Default)]
pub struct Line {
    /// Range of characters. A line feed at the end is not in the range.
    pub start: usize,
    pub end: usize,
    pub baseline: f32,
    pub ascent: f32,
    pub descent: f32,
    pub left: f32,
    pub right: f32,
    pub right_to_left: bool,
    /// Left and right edge of each character, and true for right-to-left characters.
    pub edges: Vec<(f32, f32, bool)>,
    /// The line ends with the paragraph.
    pub last: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub glyphs: Vec<Placed>,
    pub lines: Vec<Line>,
    /// First character that is not visible because the box is too small.
    pub overflow: Option<usize>,
    pub missing_fonts: Vec<String>,
    pub missing_characters: Vec<char>,
    /// Scripts in the text whose shaping is not complete.
    pub limited_scripts: Vec<String>,
    /// The lines are columns from right to left.
    pub vertical: bool,
    /// x of the right edge of vertical text.
    pub origin: f32,
}

/// A part of a paragraph with one font, script and direction.
struct Piece {
    start: usize,
    end: usize,
    level: u8,
    script: Script,
    font: Arc<FontInstance>,
    span: usize,
    scale: (f32, f32),
    shift: f32,
    /// Upright glyphs in a vertical line.
    upright: bool,
    /// The characters stand next to each other in one place of a vertical line.
    combined: bool,
    glyphs: Vec<ShapedGlyph>,
}

impl Piece {
    /// Pixels for one font unit along the line.
    fn unit(&self) -> f32 {
        if self.upright { self.scale.1 } else { self.scale.0 }
    }
}

struct Paragraph {
    start: usize,
    levels: Vec<u8>,
    base: u8,
    pieces: Vec<Piece>,
    breaks: Vec<Break>,
    /// Width of each character. The first character of a cluster has the complete width.
    widths: Vec<f32>,
    /// Width of the hyphen that a break before each character shows, or 0.
    hyphens: Vec<f32>,
}

struct Context<'a> {
    chars: &'a [char],
    spans: Vec<u32>,
    styles: Vec<&'a CharStyle>,
    fonts: Vec<Resolved>,
    vertical: bool,
    /// Length of a line, and size of the box across the lines.
    along: Option<f32>,
    across: Option<f32>,
}

impl Context<'_> {
    /// Changes a position along a line and across the lines to a point of the text.
    fn point(&self, origin: f32, u: f32, v: f32) -> (f32, f32) {
        if self.vertical { (origin - v, u) } else { (u, v) }
    }

    /// The distance that puts turned letters in the middle of the column.
    fn center(&self, piece: &Piece) -> f32 {
        let m = &piece.font.metrics;
        if self.vertical && !piece.upright { (m.ascent + m.descent) / 2.0 * piece.scale.1 } else { 0.0 }
    }
}

pub fn layout(model: &TextModel, library: &Library) -> Layout {
    let chars: Vec<char> = model.text.chars().collect();
    let mut spans = Vec::with_capacity(chars.len());
    for (i, s) in model.spans.iter().enumerate() {
        spans.extend(std::iter::repeat_n(i as u32, s.0));
    }
    spans.resize(chars.len(), 0);
    let styles: Vec<&CharStyle> = if model.spans.is_empty() { vec![&model.base] } else { model.spans.iter().map(|s| &s.1).collect() };
    let mut cache: HashMap<(&str, &str, String), Resolved> = HashMap::new();
    let mut out = Layout::default();
    let fonts: Vec<Resolved> = styles
        .iter()
        .map(|s| {
            let key = (s.family.as_str(), s.style.as_str(), format!("{:?}", s.axes));
            let found = cache.entry(key).or_insert_with(|| library.resolve(&s.family, &s.style, &s.axis_values())).clone();
            let name = format!("{} {}", s.family, s.style);
            if !found.exact && !out.missing_fonts.contains(&name) {
                out.missing_fonts.push(name);
            }
            found
        })
        .collect();
    let (along, across) = if model.vertical { (model.height, model.width) } else { (model.width, model.height) };
    out.vertical = model.vertical;
    out.origin = if model.vertical { model.width.unwrap_or(0.0) } else { 0.0 };
    let context = Context { chars: &chars, spans, styles, fonts, vertical: model.vertical, along, across };
    let mut ranges = Vec::new();
    let mut start = 0;
    for part in chars.split(|&c| c == '\n') {
        ranges.push((start, start + part.len()));
        start += part.len() + 1;
    }
    let default = ParagraphStyle::default();
    let style_of = |i: usize| model.paragraphs.get(i).unwrap_or(&default);
    let paragraphs: Vec<(Paragraph, Vec<char>)> =
        ranges.par_iter().enumerate().map(|(i, r)| shape_paragraph(&context, *r, style_of(i), library)).collect();
    for (_, missing) in &paragraphs {
        for &c in missing {
            if !out.missing_characters.contains(&c) && out.missing_characters.len() < 256 {
                out.missing_characters.push(c);
            }
        }
    }
    let mut y = 0.0f32;
    for (i, (p, _)) in paragraphs.iter().enumerate() {
        let style = style_of(i);
        for piece in p.pieces.iter().filter(|p| p.script.needs_complex_shaping()) {
            let name = piece.script.label();
            if !out.limited_scripts.contains(&name) {
                out.limited_scripts.push(name);
            }
        }
        if i > 0 {
            y += style.space_before;
        }
        place_paragraph(&context, p, style, &mut y, &mut out);
        y += style.space_after;
    }
    out
}

/// The characters to show for a character, with capitals.
fn display(c: char, style: &CharStyle, small_feature: bool) -> (Vec<char>, bool) {
    let upper = |c: char| -> Vec<char> {
        if c == 'i' && matches!(style.language.get(..2), Some("tr" | "az")) { vec!['İ'] } else { c.to_uppercase().collect() }
    };
    match style.caps {
        Caps::All => (upper(c), false),
        Caps::Small if !small_feature && c.is_lowercase() => (upper(c), true),
        _ => (vec![c], false),
    }
}

fn shape_paragraph(cx: &Context, (start, end): (usize, usize), style: &ParagraphStyle, library: &Library) -> (Paragraph, Vec<char>) {
    let text = &cx.chars[start..end];
    let n = text.len();
    let direction = match style.direction {
        TextDirection::Auto => Direction::Auto,
        TextDirection::Ltr => Direction::LeftToRight,
        TextDirection::Rtl => Direction::RightToLeft,
    };
    let (base, levels) = bidi::resolve(text, direction);
    let kinsoku = match style.kinsoku {
        KinsokuRule::None => Kinsoku::None,
        KinsokuRule::Weak => Kinsoku::Weak,
        KinsokuRule::Strict => Kinsoku::Strict,
    };
    let mut breaks = line_breaks(text, kinsoku);
    // Common characters take the script before them, or the first script of the paragraph.
    let first = text.iter().map(|&c| unicode::script(c)).find(|s| s.is_real()).unwrap_or(Script::LATIN);
    let mut last = first;
    let scripts: Vec<Script> = text
        .iter()
        .map(|&c| {
            let s = unicode::script(c);
            if s.is_real() {
                last = s;
            }
            last
        })
        .collect();
    let forms = if scripts.contains(&Script::ARABIC) { shape::joining_forms(text) } else { Vec::new() };
    // The font of each grapheme cluster.
    let mut missing = Vec::new();
    let mut fonts: Vec<Option<Arc<FontInstance>>> = vec![None; n];
    let mut known: HashMap<(Vec<char>, u32), Option<Arc<FontInstance>>> = HashMap::new();
    let clusters = unicode::grapheme_boundaries(text);
    for w in clusters.windows(2) {
        let span = cx.spans.get(start + w[0]).copied().unwrap_or(0);
        let map = &cx.fonts[span as usize].instance.font.map;
        let needed = |c: &char| !unicode::is_default_ignorable(*c) && !c.is_whitespace() && !c.is_control();
        let has = |c: &char| {
            map.glyph(*c).is_some() || unicode::decompose(*c).is_some_and(|(a, b)| map.glyph(a).is_some() && (b == '\0' || map.glyph(b).is_some()))
        };
        if text[w[0]..w[1]].iter().filter(|c| needed(c)).all(has) {
            continue;
        }
        let wanted: Vec<char> = text[w[0]..w[1]].iter().copied().filter(|c| needed(c)).collect();
        let found = known
            .entry((wanted.clone(), span))
            .or_insert_with(|| {
                let like = &cx.fonts[span as usize].instance.font.info;
                library.fallback(&wanted, scripts[w[0]], like).or_else(|| library.fallback(&wanted[..1], scripts[w[0]], like))
            })
            .clone();
        if found.is_none() {
            missing.push(wanted[0]);
        }
        fonts[w[0]..w[1]].iter_mut().for_each(|f| *f = found.clone());
    }
    let upright = if cx.vertical { upright_characters(cx, text, start, &fonts) } else { vec![false; n] };
    let combined = |i: usize| cx.vertical && cx.styles[cx.spans[start + i] as usize].tate_chu_yoko;
    let mut pieces: Vec<Piece> = Vec::new();
    let mut i = 0;
    while i < n {
        let span = cx.spans[start + i] as usize;
        let own = cx.styles[span];
        let smcp = |s: usize| cx.fonts[s].instance.font.layout().features().contains(b"smcp");
        let has_smcp = own.caps == Caps::Small && smcp(span);
        let small = display(text[i], own, has_smcp).1;
        let control = matches!(text[i], '\t' | '\u{2028}');
        let mut e = i + 1;
        while e < n
            && !control
            && !matches!(text[e], '\t' | '\u{2028}')
            && levels[e] == levels[i]
            && scripts[e] == scripts[i]
            && fonts[e] == fonts[i]
            && (upright[e] == upright[i] || combined(i) && combined(e))
            && (cx.spans[start + e] as usize == span || cx.styles[cx.spans[start + e] as usize].same_shape(own))
            && (own.caps != Caps::Small || has_smcp || display(text[e], own, has_smcp).1 == small || unicode::is_mark(text[e]))
        {
            e += 1;
        }
        let font = fonts[i].clone().unwrap_or_else(|| cx.fonts[span].instance.clone());
        let part = match own.position {
            Position::Normal => 1.0,
            _ => SCRIPT_SIZE,
        } * if small { SMALL_CAPS } else { 1.0 };
        let shift = own.baseline_shift
            + match own.position {
                Position::Normal => 0.0,
                Position::Superscript => own.size * SCRIPT_SHIFT,
                Position::Subscript => -own.size * SCRIPT_SHIFT,
            };
        let unit = own.size * part / font.metrics.units_per_em;
        let scale = (unit * own.scale_x / 100.0, unit * own.scale_y / 100.0);
        let mut piece = Piece {
            start: i,
            end: e,
            level: levels[i],
            script: scripts[i],
            font,
            span,
            scale,
            shift,
            upright: upright[i] || combined(i),
            combined: combined(i),
            glyphs: Vec::new(),
        };
        if !control {
            piece.glyphs = shape_piece(cx, text, start, &piece, i, e, &forms);
            if piece.combined {
                let factor = combine(&mut piece);
                piece.scale.0 *= factor;
            }
        }
        pieces.push(piece);
        i = e;
    }
    let mut widths = vec![0.0f32; n];
    for piece in &pieces {
        for g in &piece.glyphs {
            widths[g.cluster as usize] += g.advance as f32 * piece.unit();
        }
        add_tracking(cx, start, piece, &clusters, &mut widths);
    }
    let hyphens = hyphen_widths(cx, start, text, style, base, &pieces, &mut breaks);
    (Paragraph { start, levels, base, pieces, breaks, widths, hyphens }, missing)
}

/// Finds the characters that stay upright in a vertical line (UAX 50). Marks follow their base.
fn upright_characters(cx: &Context, text: &[char], start: usize, fonts: &[Option<Arc<FontInstance>>]) -> Vec<bool> {
    let mut out: Vec<bool> = Vec::with_capacity(text.len());
    for (i, &c) in text.iter().enumerate() {
        let span = cx.spans[start + i] as usize;
        let upright = match unicode::vertical_orientation(c) {
            _ if i > 0 && unicode::is_mark(c) => out[i - 1],
            Vertical::Upright | Vertical::TransformedUpright => true,
            // Letters that join cannot stand on top of each other.
            Vertical::Rotated => cx.styles[span].upright && unicode::script(c) != Script::ARABIC,
            Vertical::TransformedRotated => {
                let font = fonts[i].as_ref().unwrap_or(&cx.fonts[span].instance);
                let features = font.font.layout().features();
                cx.styles[span].upright || features.contains(b"vert") || features.contains(b"vrt2")
            }
        };
        out.push(upright);
    }
    out
}

/// Changes a horizontal run to one upright group in a vertical line (tate-chu-yoko). The group
/// gets the length of one em. The result is the factor for its width.
///
/// The line places the glyphs in visual order and moves on by the advance of each one. Only the
/// last glyph has an advance, so that all glyphs of the group are at the same height.
fn combine(piece: &mut Piece) -> f32 {
    let m = &piece.font.metrics;
    let total: i32 = piece.glyphs.iter().map(|g| g.advance).sum();
    let baseline = (m.units_per_em / 2.0 + (m.ascent + m.descent) / 2.0) as i32;
    let mut pen = -total / 2;
    let first = piece.glyphs.first().map_or(0, |g| g.cluster);
    let mut visual: Vec<&mut ShapedGlyph> = piece.glyphs.iter_mut().collect();
    if piece.level & 1 == 1 {
        visual.reverse();
    }
    let last = visual.len().saturating_sub(1);
    for (i, g) in visual.into_iter().enumerate() {
        let advance = std::mem::replace(&mut g.advance, if i == last { m.units_per_em as i32 } else { 0 });
        g.x += pen;
        g.y -= baseline;
        g.cluster = first;
        pen += advance;
    }
    (m.units_per_em / total.max(1) as f32).min(1.0)
}

/// Adds the break points inside words, and finds the width of the hyphen at each of them.
fn hyphen_widths(cx: &Context, start: usize, text: &[char], style: &ParagraphStyle, base: u8, pieces: &[Piece], breaks: &mut [Break]) -> Vec<f32> {
    let mut widths = vec![0.0f32; text.len()];
    if base & 1 == 1 {
        return widths;
    }
    let mut points: Vec<usize> = (1..text.len()).filter(|&i| text[i - 1] == '\u{AD}' && breaks[i] == Break::Allowed).collect();
    let mut i = 0;
    while style.hyphenate && i < text.len() {
        let end = (i..text.len()).find(|&k| !text[k].is_alphabetic()).unwrap_or(text.len());
        if end > i && cx.styles[cx.spans[start + i] as usize].language.starts_with("en") {
            points.extend(hyphen::break_points(&text[i..end]).into_iter().map(|p| i + p));
        }
        i = end.max(i + 1);
    }
    // Many points are in the same piece.
    let mut known: Option<(usize, Option<(u16, f32)>)> = None;
    for i in points {
        let k = pieces.partition_point(|p| p.end < i);
        let found = match known {
            Some((piece, found)) if piece == k => found,
            _ => pieces.get(k).filter(|p| p.level & 1 == 0).and_then(hyphen_of),
        };
        known = Some((k, found));
        if let Some((_, width)) = found {
            breaks[i] = Break::Allowed;
            widths[i] = width;
        }
    }
    widths
}

/// The hyphen in the font of a piece: glyph and width in pixels.
fn hyphen_of(piece: &Piece) -> Option<(u16, f32)> {
    let map = &piece.font.font.map;
    let id = map.glyph('\u{2010}').or_else(|| map.glyph('-'))?;
    Some((id, piece.font.advance(id) * piece.scale.0)).filter(|_| !piece.upright)
}

/// Extra space after a character, in pixels.
fn extra_space(style: &CharStyle) -> f32 {
    (style.tracking + style.manual_kerning) / 1000.0 * style.size * style.scale_x / 100.0
}

fn add_tracking(cx: &Context, start: usize, piece: &Piece, clusters: &[usize], widths: &mut [f32]) {
    if cx.styles.iter().all(|s| s.tracking == 0.0 && s.manual_kerning == 0.0) {
        return;
    }
    let from = clusters.partition_point(|&c| c < piece.start);
    for &c in clusters[from..].iter().take_while(|&&c| c < piece.end) {
        let extra = extra_space(cx.styles[cx.spans[start + c] as usize]);
        // Characters of one ligature share the first position of the ligature.
        let at = piece.glyphs.partition_point(|g| g.cluster as usize <= c).checked_sub(1).map_or(c, |i| piece.glyphs[i].cluster as usize);
        widths[at] += extra;
    }
}

fn shape_piece(cx: &Context, text: &[char], offset: usize, piece: &Piece, from: usize, to: usize, forms: &[u8]) -> Vec<ShapedGlyph> {
    let style = cx.styles[piece.span];
    let small_feature = style.caps == Caps::Small && piece.font.font.layout().features().contains(b"smcp");
    let (mut chars, mut clusters, mut barriers) = (Vec::with_capacity(to - from), Vec::with_capacity(to - from), Vec::new());
    for i in from..to {
        if i > from && cx.spans[offset + i] != cx.spans[offset + i - 1] {
            barriers.push(i as u32);
        }
        if style.caps == Caps::Normal {
            chars.push(text[i]);
            clusters.push(i as u32);
        } else {
            for c in display(text[i], style, small_feature).0 {
                chars.push(c);
                clusters.push(i as u32);
            }
        }
    }
    let mut features = style.feature_values();
    if small_feature {
        features.push((*b"smcp", 1));
    }
    if (style.tracking != 0.0 || style.manual_kerning != 0.0) && !piece.script.is_cjk() && piece.script != Script::ARABIC {
        // Letters with extra space between them must not be joined.
        features.extend([(*b"liga", 0), (*b"clig", 0)].into_iter().filter(|f| !style.features.contains_key(&super::fonts::tag_name(f.0))));
    }
    shape::shape(&Input {
        font: &piece.font,
        chars: &chars,
        clusters: &clusters,
        forms: if piece.script == Script::ARABIC && !forms.is_empty() && chars.len() == to - from { &forms[from..to] } else { &[] },
        barriers: &barriers,
        script: piece.script,
        language: &style.language,
        flow: if piece.upright && !piece.combined {
            Flow::TopToBottom
        } else if piece.level & 1 == 1 {
            Flow::RightToLeft
        } else {
            Flow::LeftToRight
        },
        features: &features,
        kerning: style.kerning == Kerning::Metric,
    })
}

/// Width of a range without the spaces at its end.
fn trimmed(text: &[char], sums: &[f64], start: usize, end: usize) -> (usize, f32) {
    let mut e = end;
    while e > start && (text[e - 1].is_whitespace() && text[e - 1] != '\u{A0}' || text[e - 1] == '\u{2028}') {
        e -= 1;
    }
    (e, (sums[e] - sums[start]) as f32)
}

/// Selects the line breaks of a paragraph. The result has the end of each line.
fn break_lines(p: &Paragraph, text: &[char], style: &ParagraphStyle, width: Option<f32>) -> Vec<usize> {
    let n = text.len();
    let Some(width) = width else {
        let mut out: Vec<usize> = (1..n).filter(|&i| p.breaks[i] == Break::Mandatory).collect();
        out.push(n);
        return out;
    };
    let mut sums = vec![0.0f64; n + 1];
    for i in 0..n {
        sums[i + 1] = sums[i] + f64::from(p.widths[i]);
    }
    let room = |first: bool| (width - style.indent_left - style.indent_right - if first { style.indent_first } else { 0.0 }).max(1.0);
    let mut out = Vec::new();
    let mut start = 0;
    // Mandatory breaks divide the paragraph into parts.
    let mut parts: Vec<usize> = (1..n).filter(|&i| p.breaks[i] == Break::Mandatory).collect();
    parts.push(n);
    for part in parts {
        let has_tab = text[start..part].contains(&'\t');
        let total = if style.composer == Composer::EveryLine && !has_tab { best_breaks(p, text, &sums, start, part, &room) } else { None };
        match total {
            Some(lines) => out.extend(lines),
            None => greedy_breaks(p, text, style, start, part, &room, &mut out),
        }
        out.push(part);
        start = part;
    }
    out
}

/// Fills each line as far as possible. A word that is wider than the line breaks between letters.
fn greedy_breaks(p: &Paragraph, text: &[char], style: &ParagraphStyle, start: usize, end: usize, room: &dyn Fn(bool) -> f32, out: &mut Vec<usize>) {
    let mut line = start;
    while line < end {
        let limit = room(line == 0);
        let (mut good, mut any, mut x) = (None, line + 1, 0.0f32);
        let mut i = line;
        let mut full = false;
        while i < end {
            x = if text[i] == '\t' { next_tab(style, x) } else { x + p.widths[i] };
            i += 1;
            let ink = if text[i - 1].is_whitespace() { 0.0 } else { x };
            if ink > limit + 0.01 {
                full = true;
                break;
            }
            if i < end && p.breaks[i] == Break::Allowed && (p.hyphens[i] == 0.0 || x + p.hyphens[i] <= limit + 0.01) {
                good = Some(i);
            }
            if i < end && !unicode::is_mark(text[i]) && p.widths[i] > 0.0 {
                any = i;
            }
        }
        if !full {
            break;
        }
        line = good.unwrap_or(any).max(line + 1);
        if line < end {
            out.push(line);
        }
    }
}

/// Finds the breaks with the smallest sum of penalties for all lines (Knuth and Plass). The
/// result is `None` when a word does not fit in a line.
fn best_breaks(p: &Paragraph, text: &[char], sums: &[f64], start: usize, end: usize, room: &dyn Fn(bool) -> f32) -> Option<Vec<usize>> {
    let mut points = vec![start];
    points.extend((start + 1..end).filter(|&i| p.breaks[i] == Break::Allowed));
    points.push(end);
    // For each point: the smallest penalty, and the point before it.
    let mut best: Vec<(f64, usize)> = vec![(f64::INFINITY, 0); points.len()];
    best[0].0 = 0.0;
    let mut first = 0;
    for j in 1..points.len() {
        let mut k = first;
        while k < j {
            let limit = room(points[k] == 0);
            let used = trimmed(text, sums, points[k], points[j]).1;
            if used > limit + 0.01 {
                if k == first {
                    // Spaces do not count, so later lines from this point are too long also.
                    first += 1;
                }
                k += 1;
                continue;
            }
            let hyphen = if points[j] < end { p.hyphens[points[j]] } else { 0.0 };
            if used + hyphen > limit + 0.01 {
                k += 1;
                continue;
            }
            // The last line has no penalty for its free space. A hyphen has a fixed penalty.
            let ratio = if j + 1 == points.len() { 0.0 } else { f64::from((limit - used - hyphen) / limit) };
            let penalty = if hyphen > 0.0 { 50.0 } else { 0.0 };
            let total = best[k].0 + (1.0 + 100.0 * ratio.powi(3) + penalty).powi(2);
            if total < best[j].0 {
                best[j] = (total, k);
            }
            k += 1;
        }
        if first >= j {
            return None;
        }
    }
    let mut out = Vec::new();
    let mut j = points.len() - 1;
    if !best[j].0.is_finite() {
        return None;
    }
    while best[j].1 > 0 {
        j = best[j].1;
        out.push(points[j]);
    }
    out.reverse();
    Some(out)
}

fn next_tab(style: &ParagraphStyle, x: f32) -> f32 {
    style
        .tabs
        .iter()
        .copied()
        .filter(|&t| t > x + 0.01)
        .fold(None, |a: Option<f32>, t| Some(a.map_or(t, |a| a.min(t))))
        .unwrap_or(((x + 0.01) / TAB).floor() * TAB + TAB)
}

fn place_paragraph(cx: &Context, p: &Paragraph, style: &ParagraphStyle, y: &mut f32, out: &mut Layout) {
    let text = &cx.chars[p.start..p.start + p.levels.len()];
    let ends = break_lines(p, text, style, cx.along);
    let mut start = 0;
    let count = ends.len();
    for (k, end) in ends.into_iter().enumerate() {
        // The tallest style of the line gives its leading.
        let range = p.start + start..p.start + end;
        let mut used: Vec<usize> = cx.spans.get(range).unwrap_or(&[]).iter().map(|&s| s as usize).collect();
        used.dedup();
        if used.is_empty() {
            used.push(cx.spans.get((p.start + start).min(cx.spans.len().saturating_sub(1))).map_or(0, |&s| s as usize));
        }
        let (mut ascent, mut descent, mut leading) = (0.0f32, 0.0f32, 0.0f32);
        for &s in &used {
            let (st, m) = (cx.styles[s], &cx.fonts[s].instance.metrics);
            let unit = st.size / m.units_per_em * st.scale_y / 100.0;
            // The baseline of a column is its middle.
            let half = st.size * st.scale_x / 200.0;
            ascent = ascent.max(if cx.vertical { half } else { m.ascent * unit });
            descent = descent.max(if cx.vertical { half } else { -m.descent * unit });
            leading = leading.max(st.leading.unwrap_or(st.size * style.auto_leading / 100.0));
        }
        if out.lines.is_empty() {
            *y += if cx.along.is_some() || cx.vertical && cx.across.is_some() { ascent } else { 0.0 };
        } else {
            *y += leading;
        }
        if let Some(h) = cx.across
            && *y + descent > h + 0.01
        {
            if out.overflow.is_none() {
                out.overflow = Some(p.start + start);
            }
            return;
        }
        let last = k + 1 == count || p.breaks.get(end) == Some(&Break::Mandatory);
        let line = Line {
            start: p.start + start,
            end: p.start + end,
            baseline: *y,
            ascent,
            descent,
            right_to_left: p.base & 1 == 1,
            last,
            ..Line::default()
        };
        place_line(cx, p, style, (start, end), line, out);
        start = end;
    }
}

fn place_line(cx: &Context, p: &Paragraph, style: &ParagraphStyle, (start, end): (usize, usize), mut line: Line, out: &mut Layout) {
    let text = &cx.chars[p.start..p.start + p.levels.len()];
    let levels = bidi::line_levels(text, &p.levels, p.base, start, end);
    // The parts of the pieces in this line, in logical order.
    struct Part<'a> {
        piece: &'a Piece,
        from: usize,
        to: usize,
        level: u8,
        glyphs: Vec<ShapedGlyph>,
    }
    let mut parts: Vec<Part> = Vec::new();
    let first = p.pieces.partition_point(|x| x.end <= start);
    for piece in p.pieces[first..].iter().take_while(|x| x.start < end) {
        let (a, b) = (piece.start.max(start), piece.end.min(end));
        // The clusters of the glyphs are in ascending order.
        let place = |at: usize| piece.glyphs.partition_point(|g| (g.cluster as usize) < at);
        let cut = |at: usize| {
            at > piece.start && at < piece.end && !piece.glyphs.get(place(at)).is_some_and(|g| g.cluster as usize == at && !g.unsafe_to_break)
        };
        let glyphs = if cut(a) || cut(b) {
            let forms = if piece.script == Script::ARABIC { shape::joining_forms(text) } else { Vec::new() };
            let mut glyphs = shape_piece(cx, text, p.start, piece, a, b, &forms);
            if piece.combined {
                // A group that a line break divides loses its length of one em, but not its letters.
                glyphs.iter_mut().for_each(|g| g.y -= piece.font.metrics.ascent as i32);
            }
            glyphs
        } else {
            piece.glyphs[place(a)..place(b)].to_vec()
        };
        // Spaces at the end of a line can have another level than their piece.
        let mut from = a;
        while from < b {
            let level = levels[from - start];
            let to = (from..b).find(|&i| levels[i - start] != level).unwrap_or(b);
            let glyphs = glyphs.iter().filter(|g| (from..to).contains(&(g.cluster as usize))).copied().collect();
            parts.push(Part { piece, from, to, level, glyphs });
            from = to;
        }
    }
    let boundaries = unicode::grapheme_boundaries(&text[start..end]);
    let mut content = end;
    while content > start && (text[content - 1].is_whitespace() && text[content - 1] != '\u{A0}') {
        content -= 1;
    }
    // Clusters: first character, end, width in pixels.
    let mut widths = vec![0.0f32; end - start];
    let mut heads = vec![false; end - start + 1];
    heads[end - start] = true;
    for part in &parts {
        heads[part.from - start] = true;
        for g in &part.glyphs {
            widths[g.cluster as usize - start] += g.advance as f32 * part.piece.unit();
            heads[g.cluster as usize - start] = true;
        }
    }
    for &c in &boundaries[..boundaries.len() - 1] {
        let extra = extra_space(cx.styles[cx.spans[p.start + start + c] as usize]);
        if extra != 0.0 {
            let head = (0..=c).rev().find(|&h| heads[h]).unwrap_or(c);
            widths[head] += extra;
        }
    }
    let mut x = 0.0;
    for i in 0..end - start {
        if text[start + i] == '\t' {
            widths[i] = next_tab(style, x) - x;
        }
        x += widths[i];
    }
    let indent = if start == 0 { style.indent_first } else { 0.0 };
    // A break inside a word shows a hyphen at the end of the line.
    let hyphen = if p.hyphens.get(end).is_some_and(|&w| w > 0.0) { parts.last().and_then(|x| Some((x.piece, hyphen_of(x.piece)?))) } else { None };
    let hyphen_width = hyphen.map_or(0.0, |h| h.1.1);
    let natural: f32 = widths[..content - start].iter().sum::<f32>() + hyphen_width;
    let (left, room) = match cx.along {
        Some(w) => {
            let (a, b) =
                if line.right_to_left { (style.indent_left, style.indent_right + indent) } else { (style.indent_left + indent, style.indent_right) };
            (a, (w - a - b).max(0.0))
        }
        None => (0.0, 0.0),
    };
    // Hanging punctuation makes the line wider by the marks at its edges.
    let hang = |i: usize, marks: &str| {
        if style.hanging && cx.along.is_some() && content > start && marks.contains(text[i]) { widths[i - start] } else { 0.0 }
    };
    let (hang_start, hang_end) =
        (hang(start, "\"'\u{2018}\u{201C}\u{AB}"), hang(content.max(start + 1) - 1, "\"'.,-\u{2019}\u{201D}\u{BB}\u{2010}\u{2013}\u{2014}"));
    let (left, room) = (left - if line.right_to_left { hang_end } else { hang_start }, room + hang_start + hang_end);
    let free = room - natural;
    let mut align = match style.align {
        Align::JustifyLeft => Align::Left,
        Align::JustifyCenter => Align::Center,
        Align::JustifyRight => Align::Right,
        other => other,
    };
    // Left means the start of the line for text in one direction only, as the names say.
    let justified = matches!(style.align, Align::JustifyLeft | Align::JustifyCenter | Align::JustifyRight | Align::JustifyAll);
    if justified && cx.along.is_some() && (!line.last || style.align == Align::JustifyAll) && free > 0.0 && content > start {
        let spaces: Vec<usize> = (start..content).filter(|&i| matches!(text[i], ' ' | '\u{A0}')).map(|i| i - start).collect();
        // Text without spaces, such as Japanese, gets the space between its characters.
        let places: Vec<usize> =
            if spaces.is_empty() { (0..content - start).filter(|&i| heads[i] && i > 0).map(|i| i - 1).collect() } else { spaces };
        let places: Vec<usize> = places.into_iter().map(|i| (0..=i).rev().find(|&h| heads[h]).unwrap_or(i)).collect();
        if !places.is_empty() {
            for &i in &places {
                widths[i] += free / places.len() as f32;
            }
            align = Align::Left;
        }
    } else if style.align == Align::JustifyAll {
        align = if line.right_to_left { Align::Right } else { Align::Left };
    }
    let visible: f32 = widths[..content - start].iter().sum::<f32>() + hyphen_width;
    let total: f32 = widths.iter().sum();
    let mut pen = match align {
        Align::Center => left + (room - visible) / 2.0,
        Align::Right => left + room - visible,
        _ => left,
    };
    line.left = pen;
    line.right = pen + visible;
    // Spaces at the end of a right-to-left line are on its left side.
    if p.base & 1 == 1 {
        pen -= total - visible;
    }
    line.edges = vec![(pen, pen, p.base & 1 == 1); end - start];
    let order = bidi::visual_order(&parts.iter().map(|x| x.level).collect::<Vec<_>>());
    let index = out.lines.len();
    for k in order {
        let part = &parts[k];
        let backward = part.level & 1 == 1;
        let shaped_backward = part.piece.level & 1 == 1;
        let mut list: Vec<usize> = (part.from - start..part.to - start).filter(|&i| heads[i]).collect();
        if backward {
            list.reverse();
        }
        let next_head = |c: usize| (c + 1..=end - start).find(|&i| heads[i]).unwrap_or(end - start).min(part.to - start);
        for head in list {
            let width = widths[head];
            let next = next_head(head);
            // The characters of a ligature share its width.
            let inner = &boundaries[boundaries.partition_point(|&b| b < head)..boundaries.partition_point(|&b| b < next)];
            let share = width / inner.len().max(1) as f32;
            for i in head..next {
                let slot = inner.iter().rposition(|&b| b <= i).unwrap_or(0) as f32;
                let l = if backward { pen + width - share * (slot + 1.0) } else { pen + share * slot };
                line.edges[i] = (l, l + share, backward);
            }
            let scale = part.piece.scale;
            let place = |at: usize| part.glyphs.partition_point(|g| (g.cluster as usize) < start + at);
            let own = &part.glyphs[place(head)..place(head + 1)];
            // Extra space goes after the glyphs in the direction of the text.
            let natural: f32 = own.iter().map(|g| g.advance as f32 * part.piece.unit()).sum();
            let mut at = if shaped_backward { pen + width - natural } else { pen };
            let glyphs: Vec<&ShapedGlyph> = if shaped_backward { own.iter().rev().collect() } else { own.iter().collect() };
            let mut lead = true;
            for g in glyphs {
                let advance = g.advance as f32 * part.piece.unit();
                if g.id != NO_GLYPH {
                    let (gx, gy) = (g.x as f32 * scale.0, g.y as f32 * scale.1);
                    let base = line.baseline - part.piece.shift;
                    let (u, v) = if part.piece.upright { (at - gy, base - gx) } else { (at + gx, base - gy + cx.center(part.piece)) };
                    let (x, y) = cx.point(out.origin, u, v);
                    out.glyphs.push(Placed {
                        font: part.piece.font.clone(),
                        id: g.id,
                        x,
                        y,
                        scale,
                        advance: width,
                        left: pen,
                        lead: std::mem::take(&mut lead),
                        cluster: p.start + start + head,
                        span: cx.spans[p.start + start + head] as usize,
                        line: index,
                        turned: cx.vertical && !part.piece.upright,
                    });
                }
                at += advance;
            }
            pen += width;
        }
    }
    if let Some((piece, (id, width))) = hyphen {
        let (x, y) = cx.point(out.origin, pen, line.baseline - piece.shift + cx.center(piece));
        out.glyphs.push(Placed {
            font: piece.font.clone(),
            id,
            x,
            y,
            scale: piece.scale,
            advance: width,
            left: pen,
            lead: true,
            cluster: p.start + end - 1,
            span: cx.spans[p.start + end - 1] as usize,
            line: index,
            turned: cx.vertical,
        });
    }
    out.lines.push(line);
}

impl Layout {
    /// The line that contains a caret position.
    pub fn line_of(&self, index: usize) -> Option<usize> {
        // At a soft line break, the caret is at the start of the next line.
        self.lines.iter().rposition(|l| l.start <= index).filter(|&k| index <= self.lines[k].end || k + 1 == self.lines.len())
    }

    /// A box along and across the lines as left, top, right and bottom of the text.
    fn turn(&self, b: [f32; 4]) -> [f32; 4] {
        if self.vertical { [self.origin - b[3], b[0], self.origin - b[1], b[2]] } else { b }
    }

    /// The two ends of the caret for a position: x and y of the first, x and y of the second. In
    /// vertical text the caret is a horizontal line.
    pub fn caret_line(&self, index: usize) -> Option<[f32; 4]> {
        self.caret(index).map(|(u, a, b)| self.turn([u, a, u, b]))
    }

    /// The caret for a position: x, top and bottom. For vertical text use [`Layout::caret_line`]:
    /// here the values are the position along the column and the two edges of the column.
    pub fn caret(&self, index: usize) -> Option<(f32, f32, f32)> {
        let line = &self.lines[self.line_of(index)?];
        let x = if let Some(e) = index.checked_sub(line.start).and_then(|i| line.edges.get(i)) {
            if e.2 { e.1 } else { e.0 }
        } else if let Some(e) = line.edges.last() {
            if e.2 { e.0 } else { e.1 }
        } else {
            line.left
        };
        Some((x, line.baseline - line.ascent, line.baseline + line.descent))
    }

    /// The caret position that is nearest to a point.
    pub fn hit(&self, x: f32, y: f32) -> usize {
        let (x, y) = if self.vertical { (y, self.origin - x) } else { (x, y) };
        let Some(line) = self.lines.iter().find(|l| y < l.baseline + l.descent).or(self.lines.last()) else { return 0 };
        let distance = |e: &(f32, f32, bool)| if x < e.0 { e.0 - x } else { (x - e.1).max(0.0) };
        let nearest = line.edges.iter().enumerate().min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)));
        let Some((i, e)) = nearest else { return line.start };
        // The half of the character on the side of its end selects the position after it.
        let after = (x > (e.0 + e.1) / 2.0) != e.2;
        let mut k = i;
        if after {
            while k < line.edges.len() && line.edges[k] == *e {
                k += 1;
            }
        }
        line.start + k
    }

    /// Rectangles (left, top, right, bottom) of a range of characters.
    pub fn selection(&self, start: usize, end: usize) -> Vec<[f32; 4]> {
        let mut out = Vec::new();
        for l in self.lines.iter().filter(|l| l.start < end && l.end > start) {
            let mut parts: Vec<(f32, f32)> = l.edges[start.max(l.start) - l.start..end.min(l.end) - l.start].iter().map(|e| (e.0, e.1)).collect();
            parts.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut joined: Vec<(f32, f32)> = Vec::new();
            for p in parts {
                match joined.last_mut() {
                    Some(j) if p.0 <= j.1 + 0.01 => j.1 = j.1.max(p.1),
                    _ => joined.push(p),
                }
            }
            out.extend(joined.into_iter().map(|(a, b)| self.turn([a, l.baseline - l.ascent, b, l.baseline + l.descent])));
        }
        out
    }

    /// The box of the lines: left, top, right, bottom.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let first = self.lines.first()?;
        let all = self.lines.iter().fold([first.left, first.baseline - first.ascent, first.right, first.baseline + first.descent], |b, l| {
            [b[0].min(l.left), b[1].min(l.baseline - l.ascent), b[2].max(l.right), b[3].max(l.baseline + l.descent)]
        });
        Some(self.turn(all))
    }
}
