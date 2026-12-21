//! Text: the fonts of the repository, kerning, measurement, line breaks and glyph images.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use ttf_parser::gpos::{PairAdjustment, PositioningSubtable};
use ttf_parser::{Face, GlyphId, OutlineBuilder, Tag};

use crate::path::{PathBuilder, Point};
use crate::raster::Mask;
use crate::style::TextStyle;

/// The height of a line divided by the font size. The value puts the texts of the screenshots
/// in `docs/screenshots` at the correct device pixel.
pub(crate) const LINE_HEIGHT: f32 = 1.25;

struct Font {
    face: Face<'static>,
    /// 1 / units per em.
    unit: f32,
    kerning: Vec<Vec<PairAdjustment<'static>>>,
}

impl Font {
    fn new(data: &'static [u8]) -> Self {
        let face = Face::parse(data, 0).expect("the fonts of the repository are valid");
        let mut kerning = Vec::new();
        if let Some(gpos) = face.tables().gpos {
            let mut lookups: Vec<u16> = gpos
                .features
                .into_iter()
                .filter(|f| f.tag == Tag::from_bytes(b"kern"))
                .flat_map(|f| f.lookup_indices.into_iter())
                .collect();
            lookups.sort_unstable();
            lookups.dedup();
            for index in lookups {
                let Some(lookup) = gpos.lookups.get(index) else { continue };
                let pairs: Vec<_> = lookup
                    .subtables
                    .into_iter::<PositioningSubtable>()
                    .filter_map(|s| match s {
                        PositioningSubtable::Pair(p) => Some(p),
                        _ => None,
                    })
                    .collect();
                if !pairs.is_empty() {
                    kerning.push(pairs);
                }
            }
        }
        Self { unit: 1.0 / face.units_per_em() as f32, face, kerning }
    }

    /// The change of the advance of `a` when `b` follows, in font units.
    fn kern(&self, a: GlyphId, b: GlyphId) -> i32 {
        let mut sum = 0;
        for lookup in &self.kerning {
            // Only the first subtable that knows the pair has an effect.
            let hit = lookup.iter().find_map(|pair| match pair {
                PairAdjustment::Format1 { coverage, sets } => {
                    let set = sets.get(coverage.get(a)?)?;
                    set.get(b).map(|(first, _)| first.x_advance as i32)
                }
                PairAdjustment::Format2 { coverage, classes, matrix } => {
                    coverage.get(a)?;
                    matrix.get((classes.0.get(a), classes.1.get(b))).map(|(first, _)| first.x_advance as i32)
                }
            });
            sum += hit.unwrap_or(0);
        }
        sum
    }
}

const REGULAR: usize = 0;
const MEDIUM: usize = 1;
const SEMIBOLD: usize = 2;
const MONO: usize = 3;

static FONTS: LazyLock<[Font; 4]> = LazyLock::new(|| {
    [
        Font::new(include_bytes!("../../../../assets/fonts/Inter-Regular.ttf")),
        Font::new(include_bytes!("../../../../assets/fonts/Inter-Medium.ttf")),
        Font::new(include_bytes!("../../../../assets/fonts/Inter-SemiBold.ttf")),
        Font::new(include_bytes!("../../../../assets/fonts/JetBrainsMono-Regular.ttf")),
    ]
});

/// The font for a style. The weight 450 gives Medium: the labels of the menu bar in
/// `docs/screenshots/default.png` have the widths of Inter Medium.
fn font_for(style: TextStyle) -> usize {
    match style {
        TextStyle { mono: true, .. } => MONO,
        TextStyle { weight, .. } if weight <= 400.0 => REGULAR,
        TextStyle { weight, .. } if weight <= 500.0 => MEDIUM,
        _ => SEMIBOLD,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Glyph {
    font: usize,
    id: u16,
    /// Distance from the start of the line, in logical pixels.
    pub x: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Line {
    pub glyphs: Vec<Glyph>,
    pub width: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct TextLayout {
    pub lines: Vec<Line>,
    pub width: f32,
    pub height: f32,
    /// Distances from the baseline to the top and to the bottom of the font.
    ascent: f32,
    descent: f32,
    pub line_height: f32,
    pub size: f32,
    /// Characters that no font of the repository has.
    pub missing: Vec<char>,
}

impl TextLayout {
    /// Distance from the top of a line to its baseline in device pixels.
    ///
    /// The ascent and the descent are rounded first, and the rest of the line height is divided
    /// between top and bottom. This rule gives the pixel row of 253 of the 261 texts that were
    /// compared with the screenshots of the real framework. The other eight differ by one pixel:
    /// six are a single "+", which the real framework moves to the pixel grid.
    pub fn baseline(&self, scale: f32) -> f32 {
        let (up, down) = ((self.ascent * scale).round(), (self.descent * scale).round());
        up + ((self.line_height * scale - up - down) * 0.5).floor()
    }
}

fn shape(text: &str, style: TextStyle, missing: &mut Vec<char>) -> Line {
    let first = font_for(style);
    // The other family is the fallback, for example for symbols that only one of them has.
    let order = if first == MONO { [MONO, MEDIUM] } else { [first, MONO] };
    let mut glyphs: Vec<Glyph> = Vec::new();
    let mut x = 0.0;
    let mut previous: Option<(usize, GlyphId)> = None;
    for c in text.chars() {
        let found = order.iter().find_map(|&f| FONTS[f].face.glyph_index(c).map(|g| (f, g)));
        let (font, id) = found.unwrap_or_else(|| {
            missing.push(c);
            (first, GlyphId(0))
        });
        if let Some((f, before)) = previous
            && f == font
        {
            x += FONTS[f].kern(before, id) as f32 * FONTS[f].unit * style.size;
        }
        glyphs.push(Glyph { font, id: id.0, x });
        let advance = FONTS[font].face.glyph_hor_advance(id).unwrap_or(0);
        x += advance as f32 * FONTS[font].unit * style.size;
        previous = Some((font, id));
    }
    Line { glyphs, width: x }
}

type LayoutKey = (String, u32, u32, bool, Option<u32>);
static LAYOUTS: LazyLock<Mutex<HashMap<LayoutKey, Arc<TextLayout>>>> = LazyLock::new(Default::default);

/// Measures a text. With `wrap` the lines are not longer than this width if possible.
/// A `\n` always starts a new line.
pub(crate) fn layout(text: &str, style: TextStyle, wrap: Option<f32>) -> Arc<TextLayout> {
    let key = (text.to_string(), style.size.to_bits(), style.weight.to_bits(), style.mono, wrap.map(f32::to_bits));
    if let Some(found) = LAYOUTS.lock().unwrap().get(&key) {
        return found.clone();
    }
    let mut missing = Vec::new();
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        match wrap {
            None => lines.push(shape(paragraph, style, &mut missing)),
            Some(limit) => break_lines(paragraph, style, limit, &mut lines, &mut missing),
        }
    }
    missing.sort_unstable();
    missing.dedup();
    let face = &FONTS[font_for(style)];
    let line_height = style.size * LINE_HEIGHT;
    let layout = Arc::new(TextLayout {
        width: lines.iter().map(|l| l.width).fold(0.0, f32::max),
        height: line_height * lines.len() as f32,
        ascent: face.face.ascender() as f32 * face.unit * style.size,
        descent: -face.face.descender() as f32 * face.unit * style.size,
        line_height,
        size: style.size,
        lines,
        missing,
    });
    LAYOUTS.lock().unwrap().insert(key, layout.clone());
    layout
}

fn break_lines(text: &str, style: TextStyle, limit: f32, lines: &mut Vec<Line>, missing: &mut Vec<char>) {
    let mut line = String::new();
    for word in text.split_inclusive(' ') {
        let candidate = format!("{line}{word}");
        let width = shape(candidate.trim_end(), style, &mut Vec::new()).width;
        // The small margin accepts a text in a box that has exactly the measured width.
        if width > limit + 0.01 && !line.is_empty() {
            lines.push(shape(line.trim_end(), style, missing));
            line = word.to_string();
        } else {
            line = candidate;
        }
    }
    lines.push(shape(line.trim_end(), style, missing));
}

struct Outline(PathBuilder);

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to([x, y]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to([x, y]);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.0.quad_to([x1, y1], [x, y]);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.0.cubic_to([x1, y1], [x2, y2], [x, y]);
    }
    fn close(&mut self) {
        self.0.close();
    }
}

/// Horizontal glyph positions in one pixel.
pub(crate) const PHASES: f32 = 4.0;

type GlyphKey = (usize, u16, u32, u8);
static GLYPHS: LazyLock<Mutex<HashMap<GlyphKey, Arc<Mask>>>> = LazyLock::new(Default::default);

/// The image of a glyph with the font size `size` in device pixels. `phase` is the horizontal
/// position in the pixel, from 0 to `PHASES - 1`.
pub(crate) fn glyph_mask(glyph: Glyph, size: f32, phase: u8) -> Arc<Mask> {
    let key = (glyph.font, glyph.id, size.to_bits(), phase);
    if let Some(found) = GLYPHS.lock().unwrap().get(&key) {
        return found.clone();
    }
    let font = &FONTS[glyph.font];
    let k = font.unit * size;
    let mut outline = Outline(PathBuilder::new([k, -k], [phase as f32 / PHASES, 0.0]));
    let mask = match font.face.outline_glyph(GlyphId(glyph.id), &mut outline) {
        Some(_) => {
            let polygons: Vec<Vec<Point>> = outline.0.finish().into_iter().map(|l| l.points).collect();
            Mask::from_polygons(&polygons)
        }
        None => Mask::default(),
    };
    let mask = Arc::new(mask);
    GLYPHS.lock().unwrap().insert(key, mask.clone());
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The widths come from Pillow 12 with raqm (HarfBuzz) at the size of one em in font units.
    #[test]
    fn widths_are_equal_to_the_widths_of_harfbuzz() {
        let cases = [
            ("100 Proofs", TextStyle::new(10.0, 500.0), 50.869_14),
            ("Sym: Off", TextStyle::new(10.0, 500.0), 41.645_51),
            ("Export", TextStyle::new(12.0, 600.0), 38.103_52),
            ("14px", TextStyle::new(11.0, 500.0).mono(), 26.4),
        ];
        for (text, style, expected) in cases {
            let width = layout(text, style, None).width;
            assert!((width - expected).abs() < 0.01, "{text}: {width} instead of {expected}");
        }
    }

    /// The rows were measured in `docs/screenshots/default.png` (scale 2).
    #[test]
    fn baselines_are_at_the_pixels_of_the_reference() {
        for (size, expected) in [(10.0, 19.0), (11.0, 21.0), (12.0, 23.0), (14.0, 27.0)] {
            assert_eq!(layout("Ag", TextStyle::new(size, 500.0), None).baseline(2.0), expected, "{size}");
        }
        assert_eq!(layout("14", TextStyle::new(11.0, 500.0).mono(), None).baseline(2.0), 21.0);
    }

    #[test]
    fn wrapping_breaks_between_words_and_keeps_all_words() {
        let style = TextStyle::new(12.0, 500.0);
        let text = "one two three four five six seven";
        let free = layout(text, style, None);
        assert_eq!(free.lines.len(), 1);
        let limit = free.width / 2.5;
        let wrapped = layout(text, style, Some(limit));
        assert!(wrapped.lines.len() >= 3);
        assert!(wrapped.lines.iter().all(|l| l.width <= limit + 0.01));
        // The six spaces between the words disappear only where a line ends.
        let glyphs: usize = wrapped.lines.iter().map(|l| l.glyphs.len()).sum();
        assert_eq!(glyphs, text.len() - (wrapped.lines.len() - 1));
        assert_eq!(layout(text, style, Some(free.width)).lines.len(), 1);
        // A word that is too long stays complete.
        assert_eq!(layout("abcdefghij", style, Some(5.0)).lines.len(), 1);
    }

    #[test]
    fn a_character_without_a_glyph_is_reported() {
        assert_eq!(layout("a\u{1F600}b", TextStyle::new(12.0, 400.0), None).missing, ['\u{1F600}']);
    }

    #[test]
    fn a_glyph_image_is_sharp_and_moves_with_the_phase() {
        let line = shape("l", TextStyle::new(16.0, 400.0), &mut Vec::new());
        let ink = |phase| glyph_mask(line.glyphs[0], 32.0, phase).coverage.iter().sum::<f32>();
        assert!(ink(0) > 40.0);
        assert!((ink(0) - ink(2)).abs() < 0.2, "the ink does not depend on the phase");
    }
}
