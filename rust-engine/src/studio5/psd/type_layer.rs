//! Type layers: the block `TySh` with its transform, its engine data and its warp.
//!
//! The engine data is a text format with dictionaries. The writer changes only the entries
//! that the model has, and keeps all other entries of the file.

use super::bytes::{Put, Reader};
use crate::studio5::descriptor::{Descriptor, Item};
use crate::studio5::typography::model::{Align, AntiAlias, Caps, CharStyle, Composer, Kerning, ParagraphStyle, Position, TextModel, Warp};
use crate::studio5::typography::render::WARP_STYLES;

/// A value of the engine data. A number keeps its text.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Dict(Vec<(String, Node)>),
    List(Vec<Node>),
    Number(String),
    Bool(bool),
    Text(Vec<u8>),
    Name(String),
}

/// The engine data of a new type layer.
const TEMPLATE: &[u8] = b"<< /EngineDict << /Editor << /Text () >> /ParagraphRun << /DefaultRunData << /ParagraphSheet <<
/DefaultStyleSheet 0 /Properties << >> >> /Adjustments << /Axis [ 1.0 0.0 1.0 ] /XY [ 0.0 0.0 ] >> >> /RunArray [ ]
/RunLengthArray [ ] /IsJoinable 1 >> /StyleRun << /DefaultRunData << /StyleSheet << /StyleSheetData << >> >> >> /RunArray [ ]
/RunLengthArray [ ] /IsJoinable 2 >> /GridInfo << /GridIsOn false /ShowGrid false /GridSize 18.0 /GridLeading 22.0
/GridColor << /Type 1 /Values [ 0.0 0.0 0.0 1.0 ] >> /GridLeadingFillColor << /Type 1 /Values [ 0.0 0.0 0.0 1.0 ] >>
/AlignLineHeightToGridFlags false >> /AntiAlias 4 /UseFractionalGlyphWidths true /Rendered << /Version 1 /Shapes <<
/WritingDirection 0 /Children [ << /ShapeType 0 /Procession 0 /Lines << /WritingDirection 0 /Children [ ] >> /Cookie <<
/Photoshop << /ShapeType 0 /PointBase [ 0.0 0.0 ] /Base << /ShapeType 0 /TransformPoint0 [ 1.0 0.0 ]
/TransformPoint1 [ 0.0 1.0 ] /TransformPoint2 [ 0.0 0.0 ] >> >> >> >> ] >> >> >> /ResourceDict << /KinsokuSet [ ]
/MojiKumiSet [ ] /TheNormalStyleSheet 0 /TheNormalParagraphSheet 0 /ParagraphSheetSet [ << /Name (Normal)
/DefaultStyleSheet 0 /Properties << /Justification 0 /FirstLineIndent 0.0 /StartIndent 0.0 /EndIndent 0.0 /SpaceBefore 0.0
/SpaceAfter 0.0 /AutoHyphenate false /AutoLeading 1.2 /LeadingType 0 /Hanging false /EveryLineComposer false >> >> ]
/StyleSheetSet [ << /Name (Normal) /StyleSheetData << /Font 0 /FontSize 12.0 /FauxBold false /FauxItalic false
/AutoLeading true /Leading 0.0 /HorizontalScale 1.0 /VerticalScale 1.0 /Tracking 0 /AutoKerning true /Kerning 0
/BaselineShift 0.0 /FontCaps 0 /FontBaseline 0 /Underline false /Strikethrough false /Ligatures true /DLigatures false
/FillColor << /Type 1 /Values [ 1.0 0.0 0.0 0.0 ] >> /FillFlag true /StrokeFlag false >> >> ] /FontSet [ ]
/SuperscriptSize .583 /SuperscriptPosition .333 /SubscriptSize .583 /SubscriptPosition .333 /SmallCapSize .7 >> >>";

impl Node {
    fn get(&self, key: &str) -> Option<&Node> {
        match self {
            Node::Dict(d) => d.iter().find(|e| e.0 == key).map(|e| &e.1),
            _ => None,
        }
    }

    fn at(&self, path: &[&str]) -> Option<&Node> {
        path.iter().try_fold(self, |n, k| n.get(k))
    }

    fn at_mut(&mut self, path: &[&str]) -> Option<&mut Node> {
        let mut n = self;
        for k in path {
            let Node::Dict(d) = n else { return None };
            n = &mut d.iter_mut().find(|e| e.0 == *k)?.1;
        }
        Some(n)
    }

    fn set(&mut self, key: &str, value: Node) {
        if let Node::Dict(d) = self {
            match d.iter_mut().find(|e| e.0 == key) {
                Some(e) => e.1 = value,
                None => d.push((key.into(), value)),
            }
        }
    }

    fn list(&self) -> &[Node] {
        match self {
            Node::List(l) => l,
            _ => &[],
        }
    }

    fn number(&self) -> Option<f64> {
        match self {
            Node::Number(s) => s.parse().ok(),
            _ => None,
        }
    }

    fn numbers(&self) -> Vec<f64> {
        self.list().iter().filter_map(Node::number).collect()
    }

    fn write(&self, out: &mut Vec<u8>, tabs: usize) {
        let line = |out: &mut Vec<u8>, n: usize| {
            out.push(b'\n');
            out.extend(std::iter::repeat_n(b'\t', n));
        };
        match self {
            Node::Dict(d) => {
                out.put(b"<<");
                for (key, value) in d {
                    line(out, tabs + 1);
                    out.push(b'/');
                    out.put(key.as_bytes());
                    if matches!(value, Node::Dict(_)) {
                        line(out, tabs + 1)
                    } else {
                        out.push(b' ')
                    }
                    value.write(out, tabs + 1);
                }
                line(out, tabs);
                out.put(b">>");
            }
            Node::List(l) => {
                let lines = l.iter().any(|v| matches!(v, Node::Dict(_)));
                out.push(b'[');
                for v in l {
                    if lines {
                        line(out, tabs)
                    } else {
                        out.push(b' ')
                    }
                    v.write(out, tabs);
                }
                if lines {
                    line(out, tabs)
                } else {
                    out.push(b' ')
                }
                out.push(b']');
            }
            Node::Number(s) => out.put(s.as_bytes()),
            Node::Bool(b) => out.put(if *b { "true" } else { "false" }.as_bytes()),
            Node::Name(s) => {
                out.push(b'/');
                out.put(s.as_bytes());
            }
            Node::Text(t) => {
                out.push(b'(');
                for b in t {
                    if matches!(b, b'(' | b')' | b'\\') {
                        out.push(b'\\');
                    }
                    out.push(*b);
                }
                out.push(b')');
            }
        }
    }
}

struct Parser<'a> {
    data: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn space(&mut self) {
        while self.data.get(self.at).is_some_and(|b| b.is_ascii_whitespace() || *b == 0) {
            self.at += 1;
        }
    }

    fn word(&mut self) -> String {
        let start = self.at;
        while self.data.get(self.at).is_some_and(|b| !b.is_ascii_whitespace() && !b"<>[]()/".contains(b)) {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.data[start..self.at]).into_owned()
    }

    fn node(&mut self, depth: u32) -> Option<Node> {
        if depth > 64 {
            return None;
        }
        self.space();
        let first = *self.data.get(self.at)?;
        match first {
            b'<' => {
                self.data[self.at..].starts_with(b"<<").then_some(())?;
                self.at += 2;
                let mut out = Vec::new();
                loop {
                    self.space();
                    if self.data[self.at..].starts_with(b">>") {
                        self.at += 2;
                        return Some(Node::Dict(out));
                    }
                    if self.data.get(self.at) != Some(&b'/') {
                        return None;
                    }
                    self.at += 1;
                    let key = self.word();
                    out.push((key, self.node(depth + 1)?));
                }
            }
            b'[' => {
                self.at += 1;
                let mut out = Vec::new();
                loop {
                    self.space();
                    if self.data.get(self.at) == Some(&b']') {
                        self.at += 1;
                        return Some(Node::List(out));
                    }
                    out.push(self.node(depth + 1)?);
                }
            }
            b'(' => {
                let mut out = Vec::new();
                loop {
                    self.at += 1;
                    match *self.data.get(self.at)? {
                        b')' => {
                            self.at += 1;
                            return Some(Node::Text(out));
                        }
                        b'\\' => {
                            self.at += 1;
                            out.push(*self.data.get(self.at)?);
                        }
                        b => out.push(b),
                    }
                }
            }
            b'/' => {
                self.at += 1;
                Some(Node::Name(self.word()))
            }
            _ => {
                let w = self.word();
                match w.as_str() {
                    "true" => Some(Node::Bool(true)),
                    "false" => Some(Node::Bool(false)),
                    _ => w.parse::<f64>().ok().filter(|v| v.is_finite()).map(|_| Node::Number(w)),
                }
            }
        }
    }
}

pub fn parse(data: &[u8]) -> Option<Node> {
    Parser { data, at: 0 }.node(0)
}

fn decode(b: &[u8]) -> String {
    match b.strip_prefix(&[0xFE, 0xFF]) {
        Some(b) => String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        None => b.iter().map(|b| *b as char).collect(),
    }
}

fn encode(s: &str) -> Node {
    Node::Text([0xFE, 0xFF].into_iter().chain(s.encode_utf16().flat_map(u16::to_be_bytes)).collect())
}

fn text_of(n: Option<&Node>) -> Option<String> {
    match n? {
        Node::Text(t) => Some(decode(t)),
        _ => None,
    }
}

/// The dictionary `over` with the missing entries of `base`.
fn merge(base: Option<&Node>, over: Option<&Node>) -> Node {
    let mut out = base.cloned().unwrap_or(Node::Dict(Vec::new()));
    if let Some(Node::Dict(d)) = over {
        d.iter().for_each(|(k, v)| out.set(k, v.clone()));
    }
    out
}

struct Values<'a>(&'a Node);

impl Values<'_> {
    fn number(&self, key: &str, default: f32, low: f32, high: f32) -> f32 {
        self.0.get(key).and_then(Node::number).map_or(default, |v| v as f32).clamp(low, high)
    }

    /// A factor from 0.01 to 10 as a percentage. The calculation has more digits than the
    /// result, so 1.2 gives exactly 120.
    fn percent(&self, key: &str, default: f64) -> f32 {
        let v = self.0.get(key).and_then(Node::number).filter(|v| v.is_finite()).unwrap_or(default);
        (v.clamp(0.01, 10.0) * 100.0) as f32
    }

    fn flag(&self, key: &str, default: bool) -> bool {
        match self.0.get(key) {
            Some(Node::Bool(b)) => *b,
            _ => default,
        }
    }
}

fn color(n: Option<&Node>) -> [u8; 4] {
    let v = n.and_then(|n| n.get("Values")).map(Node::numbers).unwrap_or_default();
    let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    match v[..] {
        [a, g] => [byte(g), byte(g), byte(g), byte(a)],
        [a, r, g, b] => [byte(r), byte(g), byte(b), byte(a)],
        [a, c, m, y, k] => [byte((1.0 - c) * (1.0 - k)), byte((1.0 - m) * (1.0 - k)), byte((1.0 - y) * (1.0 - k)), byte(a)],
        _ => [0, 0, 0, 255],
    }
}

fn char_style(data: &Node, fonts: &[String]) -> CharStyle {
    let v = Values(data);
    let font = fonts.get(v.number("Font", 0.0, 0.0, 65535.0) as usize);
    let mut features = std::collections::BTreeMap::new();
    if !v.flag("Ligatures", true) {
        features.insert("liga".to_string(), 0);
    }
    if v.flag("DLigatures", false) {
        features.insert("dlig".to_string(), 1);
    }
    CharStyle {
        // The file has only the PostScript name of the font. The font library knows this name.
        family: font.cloned().unwrap_or_default(),
        style: String::new(),
        size: v.number("FontSize", 12.0, 0.1, 5000.0),
        leading: (!v.flag("AutoLeading", true)).then(|| v.number("Leading", 0.0, 0.0, 5000.0)),
        tracking: v.number("Tracking", 0.0, -1000.0, 10000.0),
        kerning: if v.flag("AutoKerning", true) { Kerning::Metric } else { Kerning::None },
        manual_kerning: v.number("Kerning", 0.0, -1000.0, 10000.0),
        scale_x: v.percent("HorizontalScale", 1.0),
        scale_y: v.percent("VerticalScale", 1.0),
        baseline_shift: v.number("BaselineShift", 0.0, -5000.0, 5000.0),
        color: color(data.get("FillColor")),
        faux_bold: v.flag("FauxBold", false),
        faux_italic: v.flag("FauxItalic", false),
        caps: match v.number("FontCaps", 0.0, 0.0, 9.0) as u8 {
            1 => Caps::Small,
            2 => Caps::All,
            _ => Caps::Normal,
        },
        position: match v.number("FontBaseline", 0.0, 0.0, 9.0) as u8 {
            1 => Position::Superscript,
            2 => Position::Subscript,
            _ => Position::Normal,
        },
        underline: v.flag("Underline", false),
        strikethrough: v.flag("Strikethrough", false),
        features,
        ..CharStyle::default()
    }
}

const ALIGNS: [Align; 7] =
    [Align::Left, Align::Right, Align::Center, Align::JustifyLeft, Align::JustifyRight, Align::JustifyCenter, Align::JustifyAll];

fn paragraph_style(data: &Node) -> ParagraphStyle {
    let v = Values(data);
    let length = |k: &str| v.number(k, 0.0, -5000.0, 5000.0);
    ParagraphStyle {
        align: ALIGNS[v.number("Justification", 0.0, 0.0, 6.0) as usize],
        indent_left: length("StartIndent"),
        indent_right: length("EndIndent"),
        indent_first: length("FirstLineIndent"),
        space_before: length("SpaceBefore"),
        space_after: length("SpaceAfter"),
        auto_leading: v.percent("AutoLeading", 1.2),
        composer: if v.flag("EveryLineComposer", false) { Composer::EveryLine } else { Composer::SingleLine },
        hanging: v.flag("Hanging", false),
        hyphenate: v.flag("AutoHyphenate", false),
        ..ParagraphStyle::default()
    }
}

/// The end of each run in UTF-16 units, and its sheet.
fn runs<'a>(root: &'a Node, key: &str, path: &[&str]) -> Vec<(usize, Option<&'a Node>)> {
    let Some(run) = root.at(&["EngineDict", key]) else { return Vec::new() };
    let mut end = 0usize;
    let lengths = run.get("RunLengthArray").map(Node::numbers).unwrap_or_default();
    let sheets = run.get("RunArray").map_or(&[][..], Node::list);
    lengths
        .into_iter()
        .zip(sheets)
        .map(|(n, sheet)| {
            end = end.saturating_add(n.max(0.0) as usize);
            (end, sheet.at(path))
        })
        .collect()
}

/// The default sheet of the styles or of the paragraphs.
fn normal<'a>(root: &'a Node, set: &str, index: &str, data: &str) -> Option<&'a Node> {
    let r = root.get("ResourceDict")?;
    let i = r.get(index).and_then(Node::number).unwrap_or(0.0).max(0.0) as usize;
    r.get(set)?.list().get(i)?.get(data)
}

fn fonts(root: &Node) -> Vec<String> {
    let list = root.at(&["ResourceDict", "FontSet"]).map_or(&[][..], Node::list);
    // Each style has a copy of its name, so a damaged name with many bytes needs too much memory.
    list.iter().map(|f| text_of(f.get("Name")).filter(|n| n.len() <= 1024).unwrap_or_default()).collect()
}

/// The parts of the block: the text descriptor, the data after it, and the engine data.
fn split(data: &[u8]) -> Option<(Descriptor, usize, Node)> {
    let (d, n) = Descriptor::parse_versioned(data.get(52..)?).ok()?;
    let Some(Item::Raw(engine)) = d.get("EngineData") else { return None };
    let root = parse(engine)?;
    Some((d, 52 + n, root))
}

const WARP_ROTATE: [&str; 2] = ["Hrzn", "Vrtc"];

fn read_warp(data: &[u8]) -> Option<Warp> {
    let (d, _) = Descriptor::parse_versioned(data.get(2..)?).ok()?;
    let name = d.enumeration("warpStyle")?.strip_prefix("warp")?.to_string();
    let style = WARP_STYLES.iter().find(|s| s.eq_ignore_ascii_case(&name))?.to_string();
    let percent = |k: &str| d.number(k).unwrap_or(0.0).clamp(-100.0, 100.0) as f32;
    Some(Warp {
        style,
        bend: percent("warpValue"),
        horizontal: percent("warpPerspective"),
        vertical: percent("warpPerspectiveOther"),
        vertical_axis: d.enumeration("warpRotate") == Some(WARP_ROTATE[1]),
    })
}

/// Reads the block. `None`: the data is damaged, or the model has no place for it (vertical
/// text and text on a path).
pub fn read(data: &[u8]) -> Option<TextModel> {
    let mut r = Reader::new(data);
    r.skip(2).ok()?;
    let mut t = [0f64; 6];
    for v in &mut t {
        *v = r.f64().ok()?;
    }
    let (d, end, root) = split(data)?;
    if d.enumeration("Ornt") == Some("Vrtc") {
        return None;
    }
    let raw = text_of(root.at(&["EngineDict", "Editor", "Text"]))?;
    let raw = raw.strip_suffix('\r').unwrap_or(&raw);
    let names = fonts(&root);
    let base = normal(&root, "StyleSheetSet", "TheNormalStyleSheet", "StyleSheetData");
    let styles: Vec<(usize, CharStyle)> =
        runs(&root, "StyleRun", &["StyleSheet", "StyleSheetData"]).into_iter().map(|(n, s)| (n, char_style(&merge(base, s), &names))).collect();
    let normal_paragraph = normal(&root, "ParagraphSheetSet", "TheNormalParagraphSheet", "Properties");
    let sheets: Vec<(usize, ParagraphStyle)> = runs(&root, "ParagraphRun", &["ParagraphSheet", "Properties"])
        .into_iter()
        .map(|(n, s)| (n, paragraph_style(&merge(normal_paragraph, s))))
        .collect();
    let first = styles.first().map_or_else(|| char_style(&merge(base, None), &names), |s| s.1.clone());
    let sheet = |i: usize| sheets.get(i).map(|s| s.1.clone()).unwrap_or_default();

    let mut m = TextModel::new("", first, sheet(0));
    let (mut at, mut run, mut row) = (0usize, 0usize, 0usize);
    for c in raw.chars() {
        while run + 1 < styles.len() && at >= styles[run].0 {
            run += 1;
        }
        at += c.len_utf16();
        let c = match c {
            '\r' | '\n' | '\u{2029}' | '\u{85}' => '\n',
            '\u{3}' | '\u{B}' | '\u{2028}' => '\u{2028}',
            '\t' => c,
            c if c.is_control() => continue,
            c => c,
        };
        m.text.push(c);
        let style = styles.get(run).map_or(&m.base, |s| &s.1);
        match m.spans.last_mut() {
            Some(last) if last.1 == *style => last.0 += 1,
            _ => m.spans.push((1, style.clone())),
        }
        if c == '\n' {
            while row + 1 < sheets.len() && at >= sheets[row].0 {
                row += 1;
            }
            m.paragraphs.push(sheet(row));
        }
    }
    m.transform = t.map(|v| v as f32);
    let shape = root.at(&["EngineDict", "Rendered", "Shapes", "Children"]).and_then(|c| c.list().first());
    match shape.and_then(|s| s.get("ShapeType")).and_then(Node::number).unwrap_or(0.0) as i32 {
        0 => {}
        1 => {
            let b = shape.and_then(|s| s.at(&["Cookie", "Photoshop", "BoxBounds"])).map(Node::numbers).unwrap_or_default();
            let [l, top, right, bottom] = b[..] else { return None };
            (m.width, m.height) = (Some((right - l) as f32), Some((bottom - top) as f32));
            m.transform[4] = (t[4] + t[0] * l + t[2] * top) as f32;
            m.transform[5] = (t[5] + t[1] * l + t[3] * top) as f32;
        }
        _ => return None,
    }
    m.anti_alias = match d.enumeration("AntA") {
        Some("Anno") => AntiAlias::None,
        Some("antiAliasSharp") => AntiAlias::Sharp,
        Some("AnCr") => AntiAlias::Crisp,
        Some("AnSt") => AntiAlias::Strong,
        _ => AntiAlias::Smooth,
    };
    m.warp = read_warp(&data[end..]);
    m.check().ok()?;
    Some(m)
}

fn real(v: f32) -> Node {
    let s = format!("{v}");
    Node::Number(if s.contains('.') { s } else { s + ".0" })
}

fn int(v: f32) -> Node {
    Node::Number(format!("{}", v.round() as i32))
}

/// Writes the entries of a style. `old` is the style of the same run in the file: entries with
/// the same value keep their text, for example a CMYK color.
fn write_style(n: &mut Node, s: &CharStyle, font: usize, old: Option<&CharStyle>) {
    let mut set = |key: &str, same: fn(&CharStyle, &CharStyle) -> bool, value: Node| {
        if !old.is_some_and(|o| same(o, s)) {
            n.set(key, value);
        }
    };
    set("Font", |a, b| (&a.family, &a.style) == (&b.family, &b.style), Node::Number(font.to_string()));
    set("FontSize", |a, b| a.size == b.size, real(s.size));
    set("FauxBold", |a, b| a.faux_bold == b.faux_bold, Node::Bool(s.faux_bold));
    set("FauxItalic", |a, b| a.faux_italic == b.faux_italic, Node::Bool(s.faux_italic));
    set("AutoLeading", |a, b| a.leading.is_none() == b.leading.is_none(), Node::Bool(s.leading.is_none()));
    set("Leading", |a, b| a.leading == b.leading, real(s.leading.unwrap_or(0.0)));
    set("HorizontalScale", |a, b| a.scale_x == b.scale_x, real(s.scale_x / 100.0));
    set("VerticalScale", |a, b| a.scale_y == b.scale_y, real(s.scale_y / 100.0));
    set("Tracking", |a, b| a.tracking == b.tracking, int(s.tracking));
    set("AutoKerning", |a, b| a.kerning == b.kerning, Node::Bool(s.kerning == Kerning::Metric));
    set("Kerning", |a, b| a.manual_kerning == b.manual_kerning, int(s.manual_kerning));
    set("BaselineShift", |a, b| a.baseline_shift == b.baseline_shift, real(s.baseline_shift));
    set("FontCaps", |a, b| a.caps == b.caps, Node::Number(s.caps_code().to_string()));
    set("FontBaseline", |a, b| a.position == b.position, Node::Number(s.position_code().to_string()));
    set("Underline", |a, b| a.underline == b.underline, Node::Bool(s.underline));
    set("Strikethrough", |a, b| a.strikethrough == b.strikethrough, Node::Bool(s.strikethrough));
    set("Ligatures", |a, b| a.features.get("liga") == b.features.get("liga"), Node::Bool(s.features.get("liga") != Some(&0)));
    set("DLigatures", |a, b| a.features.get("dlig") == b.features.get("dlig"), Node::Bool(s.features.get("dlig").is_some_and(|v| *v > 0)));
    let [r, g, b, a] = s.color.map(|v| real(v as f32 / 255.0));
    let values = vec![("Type".into(), Node::Number("1".into())), ("Values".into(), Node::List(vec![a, r, g, b]))];
    set("FillColor", |a, b| a.color == b.color, Node::Dict(values));
}

trait Codes {
    fn caps_code(&self) -> u8;
    fn position_code(&self) -> u8;
}

impl Codes for CharStyle {
    fn caps_code(&self) -> u8 {
        match self.caps {
            Caps::Normal => 0,
            Caps::Small => 1,
            Caps::All => 2,
        }
    }

    fn position_code(&self) -> u8 {
        match self.position {
            Position::Normal => 0,
            Position::Superscript => 1,
            Position::Subscript => 2,
        }
    }
}

fn write_paragraph(n: &mut Node, p: &ParagraphStyle) {
    let align = ALIGNS.iter().position(|a| *a == p.align).unwrap_or(0);
    n.set("Justification", Node::Number(align.to_string()));
    n.set("FirstLineIndent", real(p.indent_first));
    n.set("StartIndent", real(p.indent_left));
    n.set("EndIndent", real(p.indent_right));
    n.set("SpaceBefore", real(p.space_before));
    n.set("SpaceAfter", real(p.space_after));
    n.set("AutoHyphenate", Node::Bool(p.hyphenate));
    n.set("AutoLeading", real(p.auto_leading / 100.0));
    n.set("Hanging", Node::Bool(p.hanging));
    n.set("EveryLineComposer", Node::Bool(p.composer == Composer::EveryLine));
}

/// New data of the block. `old` is the block of the file, and `font` gives the PostScript name
/// of a style.
pub fn write(old: Option<&[u8]>, m: &TextModel, font: impl Fn(&CharStyle) -> String) -> Result<Vec<u8>, String> {
    let parts = old.and_then(|o| split(o).map(|p| (o, p)));
    let (mut d, tail, mut root) = match parts {
        Some((o, (d, end, root))) => (d, o.get(end..).unwrap_or(&[]).to_vec(), root),
        None => {
            let none = |a: &str, b: &str| Item::Enum(a.into(), b.into());
            let d = Descriptor::new("TxLr")
                .with("Txt ", Item::Text(String::new()))
                .with("textGridding", none("textGridding", "None"))
                .with("Ornt", none("Ornt", "Hrzn"))
                .with("AntA", none("Annt", "AnSm"))
                .with("TextIndex", Item::Int(0));
            (d, Vec::new(), parse(TEMPLATE).ok_or("the type template is damaged")?)
        }
    };
    let text: String = m
        .text
        .chars()
        .map(|c| match c {
            '\n' => '\r',
            '\u{2028}' => '\u{3}',
            c => c,
        })
        .collect();
    let names = fonts(&root);
    let base = normal(&root, "StyleSheetSet", "TheNormalStyleSheet", "StyleSheetData");
    let old_styles: Vec<(Node, CharStyle)> = root.at(&["EngineDict", "StyleRun", "RunArray"]).map_or(Vec::new(), |r| {
        let style = |n: &Node| char_style(&merge(base, n.at(&["StyleSheet", "StyleSheetData"])), &names);
        r.list().iter().map(|n| (n.clone(), style(n))).collect()
    });
    // The reader joins runs with the same style, so a span can have another index than its run.
    let old_run = |i: usize, s: &CharStyle| {
        let same = |r: &&(Node, CharStyle)| r.1 == *s;
        old_styles.iter().skip(i).find(same).or_else(|| old_styles.iter().find(same)).or(old_styles.get(i)).or(old_styles.first())
    };
    let old_sheets: Vec<Node> = root.at(&["EngineDict", "ParagraphRun", "RunArray"]).map_or(Vec::new(), |r| r.list().to_vec());
    let dict = |key: &str, n: Node| Node::Dict(vec![(key.into(), n)]);
    let empty = || Node::Dict(Vec::new());
    let count = |n: usize| Node::Number(n.to_string());

    // The last run also has the character that ends the text.
    let mut chars = m.text.chars();
    let mut names = names.clone();
    let mut styles = Vec::new();
    let mut lengths = Vec::new();
    let spans = if m.spans.is_empty() { vec![(0, m.base.clone())] } else { m.spans.clone() };
    for (i, (n, s)) in spans.iter().enumerate() {
        let name = font(s);
        let index = names.iter().position(|f| *f == name).unwrap_or_else(|| {
            names.push(name.clone());
            names.len() - 1
        });
        let (mut run, was) = match old_run(i, s) {
            Some((n, was)) => (n.clone(), Some(was)),
            None => (dict("StyleSheet", dict("StyleSheetData", empty())), None),
        };
        if let Some(data) = run.at_mut(&["StyleSheet", "StyleSheetData"]) {
            write_style(data, s, index, was);
        }
        styles.push(run);
        let units: usize = chars.by_ref().take(*n).map(char::len_utf16).sum();
        lengths.push(count(units + (i + 1 == spans.len()) as usize));
    }
    let mut sheets = Vec::new();
    let mut sizes = Vec::new();
    for (i, line) in m.text.split('\n').enumerate() {
        let mut run = old_sheets.get(i).or(old_sheets.last()).cloned().unwrap_or_else(|| {
            let sheet = Node::Dict(vec![("DefaultStyleSheet".into(), count(0)), ("Properties".into(), empty())]);
            dict("ParagraphSheet", sheet)
        });
        if let (Some(data), Some(p)) = (run.at_mut(&["ParagraphSheet", "Properties"]), m.paragraphs.get(i)) {
            write_paragraph(data, p);
        }
        sheets.push(run);
        sizes.push(count(line.encode_utf16().count() + 1));
    }
    let (aa, code) = match m.anti_alias {
        AntiAlias::None => ("Anno", 0),
        AntiAlias::Crisp => ("AnCr", 1),
        AntiAlias::Strong => ("AnSt", 2),
        AntiAlias::Smooth => ("AnSm", 3),
        AntiAlias::Sharp => ("antiAliasSharp", 4),
    };
    let engine = root.at_mut(&["EngineDict"]).ok_or("the engine data has no text")?;
    if let Some(n) = engine.at_mut(&["Editor"]) {
        n.set("Text", encode(&format!("{text}\r")));
    }
    for (key, array, size) in [("StyleRun", styles, lengths), ("ParagraphRun", sheets, sizes)] {
        if let Some(n) = engine.at_mut(&[key]) {
            n.set("RunArray", Node::List(array));
            n.set("RunLengthArray", Node::List(size));
        }
    }
    engine.set("AntiAlias", count(code));
    if let Some(Node::List(shapes)) = engine.at_mut(&["Rendered", "Shapes", "Children"])
        && let Some(shape) = shapes.first_mut()
    {
        let kind = m.width.is_some() as usize;
        shape.set("ShapeType", count(kind));
        if let Some(n) = shape.at_mut(&["Cookie", "Photoshop"]) {
            n.set("ShapeType", count(kind));
            if let Some(w) = m.width {
                let h = m.height.unwrap_or(100_000.0);
                n.set("BoxBounds", Node::List(vec![real(0.0), real(0.0), real(w), real(h)]));
            }
        }
    }
    let set: Vec<Node> = names
        .iter()
        .map(|n| {
            Node::Dict(vec![("Name".into(), encode(n)), ("Script".into(), count(0)), ("FontType".into(), count(0)), ("Synthetic".into(), count(0))])
        })
        .collect();
    for key in ["ResourceDict", "DocumentResources"] {
        if let Some(n) = root.at_mut(&[key]) {
            let mut list = n.get("FontSet").map_or(Vec::new(), |f| f.list().to_vec());
            // The fonts of the file keep all their entries.
            list.extend(set.iter().skip(list.len()).cloned());
            n.set("FontSet", Node::List(list));
        }
    }
    let mut data = b"\n\n".to_vec();
    root.write(&mut data, 0);
    d.set("Txt ", Item::Text(text));
    d.set("AntA", Item::Enum("Annt".into(), aa.into()));
    d.set("EngineData", Item::Raw(data));
    // These boxes belong to the old text.
    d.items.retain(|i| i.0 != "bounds" && i.0 != "boundingBox");

    let mut out = Vec::new();
    Put::u16(&mut out, 1);
    m.transform.iter().for_each(|v| Put::f64(&mut out, *v as f64));
    Put::u16(&mut out, 50);
    d.write_versioned(&mut out);
    if !tail.is_empty() && read_warp(&tail) == m.warp {
        out.put(&tail);
        return Ok(out);
    }
    let w = m.warp.clone().unwrap_or(Warp { style: "none".into(), bend: 0.0, horizontal: 0.0, vertical: 0.0, vertical_axis: false });
    let (head, rest) = w.style.split_at(w.style.chars().next().map_or(0, char::len_utf8));
    let style = format!("warp{}{rest}", head.to_uppercase());
    Put::u16(&mut out, 1);
    Descriptor::new("warp")
        .with("warpStyle", Item::Enum("warpStyle".into(), style))
        .with("warpValue", Item::Double(w.bend as f64))
        .with("warpPerspective", Item::Double(w.horizontal as f64))
        .with("warpPerspectiveOther", Item::Double(w.vertical as f64))
        .with("warpRotate", Item::Enum("Ornt".into(), WARP_ROTATE[w.vertical_axis as usize].into()))
        .write_versioned(&mut out);
    out.put(&[0; 16]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compares the fields one by one, so that a failure names the field.
    fn assert_same(got: &TextModel, want: &TextModel) {
        assert_eq!(got.text, want.text, "text");
        assert_eq!(got.spans.len(), want.spans.len(), "number of spans");
        for (i, (a, b)) in got.spans.iter().zip(&want.spans).enumerate() {
            assert_eq!(a, b, "span {i}");
        }
        assert_eq!(got.base, want.base, "base");
        assert_eq!(got.paragraphs.len(), want.paragraphs.len(), "number of paragraphs");
        for (i, (a, b)) in got.paragraphs.iter().zip(&want.paragraphs).enumerate() {
            assert_eq!(a, b, "paragraph {i}");
        }
        assert_eq!((got.width, got.height), (want.width, want.height), "width and height");
        assert_eq!(got.transform, want.transform, "transform");
        assert_eq!(got.warp, want.warp, "warp");
        assert_eq!(got, want, "vertical, anti_alias or path");
    }

    #[test]
    fn a_type_layer_survives_write_and_read() {
        let name = |s: &CharStyle| s.family.clone();
        let base = CharStyle { family: "MyriadPro-Regular".into(), style: String::new(), size: 30.5, ..CharStyle::default() };
        let mut m = TextModel::new("One (1) \\ two\nÜ😀 three", base, ParagraphStyle::default());
        m.set_style(4, 9, &mut |s| {
            (s.family, s.faux_bold, s.tracking, s.leading) = ("Arial-BoldMT".into(), true, 25.0, Some(40.0));
            s.color = [255, 128, 0, 255];
            Ok(())
        })
        .unwrap();
        (m.paragraphs[1].align, m.paragraphs[1].space_before) = (Align::Right, 6.0);
        (m.width, m.height) = (Some(200.0), Some(90.0));
        m.transform = [2.0, 0.5, -0.5, 2.0, 12.5, 40.0];
        m.warp = Some(Warp { style: "arcLower".into(), bend: 25.0, horizontal: -10.0, vertical: 5.0, vertical_axis: true });
        let block = write(None, &m, name).unwrap();
        assert_same(&read(&block).unwrap(), &m);

        // A second change starts with the block of the file.
        m.replace(0, 3, "Two").unwrap();
        m.warp = None;
        let block = write(Some(&block), &m, name).unwrap();
        assert_same(&read(&block).unwrap(), &m);
        for n in 0..block.len() {
            let _ = read(&block[..n]);
        }
    }

    /// The engine data of a block as text.
    fn engine(block: &[u8]) -> String {
        let (d, _) = Descriptor::parse_versioned(&block[52..]).unwrap();
        let Some(Item::Raw(e)) = d.get("EngineData") else { panic!("no engine data") };
        String::from_utf8_lossy(e).split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn a_text_change_keeps_the_entries_of_each_run() {
        let name = |s: &CharStyle| s.family.clone();
        let base = CharStyle { family: "MyriadPro-Regular".into(), style: String::new(), ..CharStyle::default() };
        let mut m = TextModel::new("abcdef", base, ParagraphStyle::default());
        for (from, to, size) in [(0, 2, 20.0), (2, 4, 30.0), (4, 6, 40.0)] {
            m.set_style(from, to, &mut |s| {
                s.size = size;
                Ok(())
            })
            .unwrap();
        }
        // The first two runs get the same model style, a CMYK color and different unknown entries.
        let block = write(None, &m, name).unwrap();
        let (mut d, end, mut root) = split(&block).unwrap();
        let Some(Node::List(runs)) = root.at_mut(&["EngineDict", "StyleRun", "RunArray"]) else { panic!("no runs") };
        for (i, run) in runs.iter_mut().enumerate() {
            let data = run.at_mut(&["StyleSheet", "StyleSheetData"]).unwrap();
            data.set("FontSize", real([20.0, 20.0, 40.0][i]));
            data.set("Language", int(i as f32));
            data.set("FillColor", parse(b"<< /Type 2 /Values [ 1.0 .25 .5 .75 0.0 ] >>").unwrap());
        }
        let mut data = Vec::new();
        root.write(&mut data, 0);
        d.set("EngineData", Item::Raw(data));
        let mut file = block[..52].to_vec();
        d.write_versioned(&mut file);
        file.extend(&block[end..]);

        let mut m = read(&file).unwrap();
        assert_eq!(m.spans.len(), 2);
        m.replace(0, 1, "x").unwrap();
        let new = write(Some(&file), &m, name).unwrap();
        assert_eq!(read(&new).unwrap(), m);
        let text = engine(&new);
        assert_eq!(text.matches("/Type 2 /Values [ 1.0 .25 .5 .75 0.0 ]").count(), 2, "{text}");
        assert!(text.contains("/Language 0") && text.contains("/Language 2") && !text.contains("/Language 1"), "{text}");
    }

    #[test]
    fn the_anti_aliasing_has_the_codes_of_photoshop() {
        let mut m = TextModel::new("a", CharStyle::default(), ParagraphStyle::default());
        for (aa, code) in [(AntiAlias::None, 0), (AntiAlias::Crisp, 1), (AntiAlias::Strong, 2), (AntiAlias::Smooth, 3), (AntiAlias::Sharp, 4)] {
            m.anti_alias = aa;
            let block = write(None, &m, |s| s.family.clone()).unwrap();
            assert!(engine(&block).contains(&format!("/AntiAlias {code} ")));
        }
    }
}
