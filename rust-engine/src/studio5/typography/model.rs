//! The text of a type layer: characters, styles of ranges, paragraphs, frame and transform.
//!
//! All positions are numbers of characters (Unicode code points) from the start of the text.
//! Lengths are pixels in the space of the text. The transform maps them to the document.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::fonts::{Tag, parse_tag};

/// Longest text of one layer.
pub const MAX_CHARS: usize = 400_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Caps {
    #[default]
    Normal,
    All,
    Small,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Position {
    #[default]
    Normal,
    Superscript,
    Subscript,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kerning {
    /// The kerning of the font.
    #[default]
    Metric,
    None,
}

/// The style of a range of characters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CharStyle {
    pub family: String,
    pub style: String,
    pub size: f32,
    /// Distance between baselines. `None` is automatic leading.
    pub leading: Option<f32>,
    /// Extra space after each character, in 1/1000 of the size.
    pub tracking: f32,
    pub kerning: Kerning,
    /// Extra space after each character of the range, in 1/1000 of the size.
    pub manual_kerning: f32,
    /// Percent.
    pub scale_x: f32,
    pub scale_y: f32,
    /// Positive values move the characters up.
    pub baseline_shift: f32,
    pub color: [u8; 4],
    pub faux_bold: bool,
    pub faux_italic: bool,
    pub caps: Caps,
    pub position: Position,
    pub underline: bool,
    pub strikethrough: bool,
    pub language: String,
    /// OpenType features that differ from the default, for example `{"liga": 0, "ss01": 1}`.
    pub features: BTreeMap<String, u16>,
    /// In vertical text: do not turn the letters, and put a short group of digits in one place.
    pub upright: bool,
    pub tate_chu_yoko: bool,
    /// Axis values of a variable font, for example `{"wght": 650}`.
    pub axes: BTreeMap<String, f32>,
}

impl Default for CharStyle {
    fn default() -> Self {
        Self {
            family: "Inter".into(),
            style: "SemiBold".into(),
            size: 42.0,
            leading: None,
            tracking: 0.0,
            kerning: Kerning::Metric,
            manual_kerning: 0.0,
            scale_x: 100.0,
            scale_y: 100.0,
            baseline_shift: 0.0,
            color: [0, 0, 0, 255],
            faux_bold: false,
            faux_italic: false,
            caps: Caps::Normal,
            position: Position::Normal,
            underline: false,
            strikethrough: false,
            language: "en".into(),
            features: BTreeMap::new(),
            upright: false,
            tate_chu_yoko: false,
            axes: BTreeMap::new(),
        }
    }
}

fn in_range(name: &str, value: f32, low: f32, high: f32) -> Result<(), String> {
    if value.is_finite() && (low..=high).contains(&value) { Ok(()) } else { Err(format!("'{name}' must be from {low} to {high}")) }
}

impl CharStyle {
    pub fn check(&self) -> Result<(), String> {
        in_range("size", self.size, 0.1, 5000.0)?;
        in_range("leading", self.leading.unwrap_or(1.0), 0.0, 5000.0)?;
        in_range("tracking", self.tracking, -1000.0, 10000.0)?;
        in_range("manualKerning", self.manual_kerning, -1000.0, 10000.0)?;
        in_range("scaleX", self.scale_x, 1.0, 1000.0)?;
        in_range("scaleY", self.scale_y, 1.0, 1000.0)?;
        in_range("baselineShift", self.baseline_shift, -5000.0, 5000.0)?;
        if let Some(name) = self.features.keys().chain(self.axes.keys()).find(|k| parse_tag(k).is_none()) {
            return Err(format!("'{name}' is not an OpenType tag. A tag has one to four ASCII characters"));
        }
        if self.axes.values().any(|v| !v.is_finite()) {
            return Err("'axes' must have finite numbers".into());
        }
        if self.features.len() > 64 || self.axes.len() > 64 {
            return Err("'features' and 'axes' can have at most 64 entries".into());
        }
        Ok(())
    }

    pub fn axis_values(&self) -> Vec<(Tag, f32)> {
        self.axes.iter().filter_map(|(k, v)| Some((parse_tag(k)?, *v))).collect()
    }

    pub fn feature_values(&self) -> Vec<(Tag, u16)> {
        self.features.iter().filter_map(|(k, v)| Some((parse_tag(k)?, *v))).collect()
    }

    /// True when both styles give the same glyphs at the same distances. Color and lines can differ.
    pub fn same_shape(&self, other: &Self) -> bool {
        let plain = |s: &Self| CharStyle { color: [0; 4], underline: false, strikethrough: false, leading: None, ..s.clone() };
        self == other || plain(self) == plain(other)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    /// Justified. The name gives the alignment of the last line.
    JustifyLeft,
    JustifyCenter,
    JustifyRight,
    JustifyAll,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Composer {
    /// Selects all line breaks of a paragraph together.
    #[default]
    EveryLine,
    SingleLine,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TextDirection {
    #[default]
    Auto,
    Ltr,
    Rtl,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KinsokuRule {
    None,
    Weak,
    #[default]
    Strict,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ParagraphStyle {
    pub align: Align,
    pub indent_left: f32,
    pub indent_right: f32,
    pub indent_first: f32,
    pub space_before: f32,
    pub space_after: f32,
    /// Automatic leading in percent of the size.
    pub auto_leading: f32,
    pub direction: TextDirection,
    pub composer: Composer,
    pub kinsoku: KinsokuRule,
    /// Put quotation marks, full stops, commas and hyphens at the edges outside the text box.
    pub hanging: bool,
    /// Divide English words at the end of a line.
    pub hyphenate: bool,
    /// Positions of left tab stops. After the last one, stops repeat each 36 pixels.
    pub tabs: Vec<f32>,
}

impl Default for ParagraphStyle {
    fn default() -> Self {
        Self {
            align: Align::Left,
            indent_left: 0.0,
            indent_right: 0.0,
            indent_first: 0.0,
            space_before: 0.0,
            space_after: 0.0,
            auto_leading: 120.0,
            direction: TextDirection::Auto,
            composer: Composer::EveryLine,
            kinsoku: KinsokuRule::Strict,
            hanging: false,
            hyphenate: false,
            tabs: Vec::new(),
        }
    }
}

impl ParagraphStyle {
    pub fn check(&self) -> Result<(), String> {
        in_range("indentLeft", self.indent_left, -5000.0, 5000.0)?;
        in_range("indentRight", self.indent_right, -5000.0, 5000.0)?;
        in_range("indentFirst", self.indent_first, -5000.0, 5000.0)?;
        in_range("spaceBefore", self.space_before, -5000.0, 5000.0)?;
        in_range("spaceAfter", self.space_after, -5000.0, 5000.0)?;
        in_range("autoLeading", self.auto_leading, 1.0, 1000.0)?;
        if self.tabs.len() > 100 || self.tabs.iter().any(|t| !t.is_finite() || *t < 0.0 || *t > 100_000.0) {
            return Err("'tabs' must have at most 100 positions from 0 to 100000".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AntiAlias {
    None,
    Sharp,
    Crisp,
    Strong,
    #[default]
    Smooth,
}

/// A warp of the complete text block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Warp {
    pub style: String,
    /// Percent from -100 to 100, as are the distortions.
    pub bend: f32,
    pub horizontal: f32,
    pub vertical: f32,
    /// Bend along the vertical axis.
    pub vertical_axis: bool,
}

/// Text along a line. The points are in document pixels, before the transform of the layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathFrame {
    pub points: Vec<[f32; 2]>,
    pub closed: bool,
    /// Start of the text in percent of the length.
    pub start: f32,
    /// Put the text on the other side of the path.
    pub flip: bool,
}

/// The content of a type layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextModel {
    pub text: String,
    /// Number of characters and style of each range. The sum is the length of the text.
    pub spans: Vec<(usize, CharStyle)>,
    /// The style of the next character in an empty text.
    pub base: CharStyle,
    /// One style for each paragraph. Line feeds divide the paragraphs.
    pub paragraphs: Vec<ParagraphStyle>,
    /// Width of the text box. `None` is point text.
    pub width: Option<f32>,
    /// Height of the text box. Lines below it are not visible.
    pub height: Option<f32>,
    /// Columns from right to left.
    #[serde(default)]
    pub vertical: bool,
    /// Maps the text to the document: x' = a x + c y + e, y' = b x + d y + f.
    pub transform: [f32; 6],
    pub anti_alias: AntiAlias,
    pub warp: Option<Warp>,
    pub path: Option<PathFrame>,
}

/// Changes the line ends of other systems to the characters of the model: a line feed ends a
/// paragraph, and U+2028 ends a line.
pub fn clean(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    text.chars()
        .filter_map(|c| match c {
            '\r' | '\u{2029}' | '\u{85}' => Some('\n'),
            '\u{B}' | '\u{3}' => Some('\u{2028}'),
            '\n' | '\t' => Some(c),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

impl TextModel {
    pub fn new(text: &str, style: CharStyle, paragraph: ParagraphStyle) -> Self {
        let text = clean(text);
        let count = text.chars().count();
        Self {
            paragraphs: vec![paragraph; text.matches('\n').count() + 1],
            spans: if count == 0 { Vec::new() } else { vec![(count, style.clone())] },
            base: style,
            text,
            width: None,
            height: None,
            vertical: false,
            transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            anti_alias: AntiAlias::Smooth,
            warp: None,
            path: None,
        }
    }

    pub fn len(&self) -> usize {
        self.spans.iter().map(|s| s.0).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// The style of the character at `at`, or of the last character.
    pub fn style_at(&self, at: usize) -> &CharStyle {
        let mut end = 0;
        self.spans
            .iter()
            .find(|s| {
                end += s.0;
                at < end
            })
            .or(self.spans.last())
            .map_or(&self.base, |s| &s.1)
    }

    /// The range in order and inside the text.
    pub fn clamp(&self, start: usize, end: usize) -> (usize, usize) {
        let n = self.len();
        (start.min(end).min(n), start.max(end).min(n))
    }

    pub fn paragraph_at(&self, at: usize) -> usize {
        self.text.chars().take(at).filter(|&c| c == '\n').count()
    }

    /// Replaces a range of characters. The new text gets the style of the character before it.
    pub fn replace(&mut self, start: usize, end: usize, text: &str) -> Result<(), String> {
        let (start, end) = self.clamp(start, end);
        let new = clean(text);
        let count = new.chars().count();
        if self.len() - (end - start) + count > MAX_CHARS {
            return Err(format!("The text can have at most {MAX_CHARS} characters"));
        }
        // A replacement keeps the style of the first character that it replaces.
        let style = if end > start { self.style_at(start) } else { self.style_at(start.saturating_sub(1)) }.clone();
        let chars: Vec<char> = self.text.chars().collect();
        let paragraph = chars[..start].iter().filter(|&&c| c == '\n').count();
        let removed = chars[start..end].iter().filter(|&&c| c == '\n').count();
        let own = self.paragraphs.get(paragraph).cloned().unwrap_or_default();
        let last = (paragraph + 1 + removed).min(self.paragraphs.len());
        self.paragraphs.splice((paragraph + 1).min(last)..last, std::iter::repeat_n(own, new.matches('\n').count()));
        self.text = chars[..start].iter().copied().chain(new.chars()).chain(chars[end..].iter().copied()).collect();
        let after = self.cut(end).1;
        self.spans = self.cut(start).0;
        if count > 0 {
            self.spans.push((count, style.clone()));
        }
        self.spans.extend(after);
        self.base = style;
        self.join_spans();
        Ok(())
    }

    /// The spans before and after a position.
    fn cut(&self, at: usize) -> (Vec<(usize, CharStyle)>, Vec<(usize, CharStyle)>) {
        let (mut before, mut after, mut position) = (Vec::new(), Vec::new(), 0);
        for (n, style) in &self.spans {
            let left = at.saturating_sub(position).min(*n);
            if left > 0 {
                before.push((left, style.clone()));
            }
            if left < *n {
                after.push((n - left, style.clone()));
            }
            position += n;
        }
        (before, after)
    }

    fn join_spans(&mut self) {
        let mut out: Vec<(usize, CharStyle)> = Vec::with_capacity(self.spans.len());
        for (n, style) in self.spans.drain(..) {
            match out.last_mut() {
                Some(last) if last.1 == style => last.0 += n,
                _ if n > 0 => out.push((n, style)),
                _ => {}
            }
        }
        self.spans = out;
    }

    /// Changes the style of a range. An empty text changes its base style.
    pub fn set_style(&mut self, start: usize, end: usize, change: &mut dyn FnMut(&mut CharStyle) -> Result<(), String>) -> Result<(), String> {
        let (start, end) = self.clamp(start, end);
        if self.is_empty() {
            return change(&mut self.base);
        }
        let rest = self.cut(end).1;
        let (mut out, _) = self.cut(start);
        let first = out.len();
        let mut position = 0;
        for (n, style) in &self.spans {
            let (a, b) = (position.max(start), (position + n).min(end));
            if a < b {
                out.push((b - a, style.clone()));
            }
            position += n;
        }
        for span in &mut out[first..] {
            change(&mut span.1)?;
        }
        out.extend(rest);
        self.spans = out;
        self.join_spans();
        Ok(())
    }

    /// Checks a model from a file.
    pub fn check(&self) -> Result<(), String> {
        let count = self.text.chars().count();
        if count > MAX_CHARS || self.spans.iter().try_fold(0usize, |a, s| a.checked_add(s.0)) != Some(count) {
            return Err("The style ranges do not agree with the text".into());
        }
        if self.paragraphs.len() != self.text.matches('\n').count() + 1 {
            return Err("The paragraph styles do not agree with the text".into());
        }
        self.spans.iter().try_for_each(|s| s.1.check())?;
        self.base.check()?;
        self.paragraphs.iter().try_for_each(ParagraphStyle::check)?;
        for (name, v) in [("width", self.width), ("height", self.height)] {
            if let Some(v) = v {
                in_range(name, v, 1.0, 100_000.0)?;
            }
        }
        if self.transform.iter().any(|v| !v.is_finite() || v.abs() > 1e6) {
            return Err("The transform has values that are too large".into());
        }
        if let Some(p) = &self.path
            && (p.points.len() > 100_000 || p.points.iter().flatten().any(|v| !v.is_finite() || v.abs() > 1e6))
        {
            return Err("The path has values that are too large".into());
        }
        Ok(())
    }
}
