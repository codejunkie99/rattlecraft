//! Fonts, paragraphs, text on a path and text warp.
//!
//! A type layer has a [`model::TextModel`]. The model is the source of the pixels of the layer.
//! `StudioSession::type_specs` keeps a simple copy for older code. When older code changes that
//! copy or the undo history restores older pixels, [`State`] finds the model that belongs to them.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::params::{ParamSpec, Params, Unit};
use super::{Area, AreaState, Chunk};
use crate::pro_tools::{BezierNode, VectorPath};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::{Document, FillSpec, Layer, LayerKind};
use crate::rt_core::raster::{Mask8, Surface};
use crate::session::{CommandSpec, StudioSession};
use crate::text_engine::{TextAlign, TypeFont, TypeLayerSpec};

pub mod bidi;
pub mod color;
pub mod fonts;
pub mod hyphen;
pub mod layout;
pub mod linebreak;
pub mod model;
pub mod otl;
pub mod reader;
pub mod render;
pub mod shape;
#[cfg(test)]
mod tests;
pub mod unicode;
#[rustfmt::skip]
mod unicode_tables;

use fonts::{Entry, Library, Source};
use layout::Layout;
use model::{Align, AntiAlias, CharStyle, Kerning, ParagraphStyle, PathFrame, TextModel, Warp};

const fn command(id: &'static str, label: &'static str, description: &'static str) -> CommandSpec {
    CommandSpec { id, label, menu: "Type", shortcut: None, description }
}

pub const COMMANDS: &[CommandSpec] = &[
    command("type.edit", "Edit Text…", "Replace, insert or delete text, or change the text box"),
    command("type.setStyle", "Character and Paragraph…", "Set the character and paragraph style of a range of text"),
    command("type.findReplace", "Find and Replace Text…", "Replace text in one or all type layers"),
    command("type.changeCase", "Change Case…", "Change the case of the letters of a type layer"),
    command("type.convertToShape", "Convert to Shape", "Change a type layer to a fill layer with the shape of the letters"),
    command("type.createWorkPath", "Create Work Path", "Make paths from the outlines of the letters"),
    command("type.mask", "Type Mask Selection…", "Make a selection with the shape of text"),
    command("type.transform", "Transform Type…", "Move, scale, rotate or skew a type layer. The text stays editable"),
    command("type.orientation.horizontal", "Horizontal", "Change a type layer to horizontal lines"),
    command("type.orientation.vertical", "Vertical", "Change a type layer to columns from right to left"),
    command("type.info", "Type Layer Information", "Text, styles, lines, caret, selection and fonts of a type layer"),
    command("type.listFonts", "List Fonts", "List the font families with their styles"),
    command("type.loadFont", "Load Font File…", "Add the fonts of a TrueType or OpenType file to the library"),
    command("type.matchFont", "Match Font…", "Rank the fonts by their similarity to the letters in the selection"),
    command("type.pasteLoremIpsum", "Paste Lorem Ipsum", "Insert sample text"),
    command("type.saveStylePreset", "Save Type Style…", "Save the style at a position of the text as a preset"),
    command("type.applyStylePreset", "Apply Type Style…", "Apply a saved character or paragraph style"),
];

const ALIGNS: &[&str] = &["left", "center", "right", "justifyLeft", "justifyCenter", "justifyRight", "justifyAll"];
const CAPS: &[&str] = &["normal", "all", "small"];
const POSITIONS: &[&str] = &["normal", "superscript", "subscript"];
const KERNING: &[&str] = &["metric", "none"];
const AA: &[&str] = &["none", "sharp", "crisp", "strong", "smooth"];
const CASES: &[&str] = &["upper", "lower", "title", "sentence", "toggle"];

const FONT_FAMILY: ParamSpec = ParamSpec::text("family", "Font family", "Inter");
const FONT_STYLE: ParamSpec = ParamSpec::text("style", "Font style", "SemiBold");
const SIZE: ParamSpec = ParamSpec::float("size", "Size", Unit::Pixels, 0.1, 5000.0, 42.0);
const COLOR: ParamSpec = ParamSpec::color("color", "Color", [0, 0, 0]);

static NEW: &[ParamSpec] =
    &[ParamSpec::text("text", "Text", "RattleCraft"), FONT_FAMILY, FONT_STYLE, SIZE, ParamSpec::bool("vertical", "Vertical text", false)];
static EDIT: &[ParamSpec] = &[ParamSpec::text("text", "Text", "")];
static SET_STYLE: &[ParamSpec] = &[
    FONT_FAMILY,
    FONT_STYLE,
    SIZE,
    COLOR,
    ParamSpec::float("tracking", "Tracking (1/1000 em)", Unit::None, -1000.0, 10000.0, 0.0),
    ParamSpec::choice("kerning", "Kerning", KERNING, 0),
    ParamSpec::float("scaleX", "Horizontal scale", Unit::Percent, 1.0, 1000.0, 100.0),
    ParamSpec::float("scaleY", "Vertical scale", Unit::Percent, 1.0, 1000.0, 100.0),
    ParamSpec::float("baselineShift", "Baseline shift", Unit::Pixels, -5000.0, 5000.0, 0.0),
    ParamSpec::choice("caps", "Capitals", CAPS, 0),
    ParamSpec::choice("position", "Position", POSITIONS, 0),
    ParamSpec::bool("fauxBold", "Faux bold", false),
    ParamSpec::bool("fauxItalic", "Faux italic", false),
    ParamSpec::bool("underline", "Underline", false),
    ParamSpec::bool("strikethrough", "Strikethrough", false),
    ParamSpec::choice("align", "Alignment", ALIGNS, 0),
    ParamSpec::bool("hanging", "Hanging punctuation", false),
    ParamSpec::bool("hyphenate", "Hyphenate English words", false),
    ParamSpec::choice("antiAlias", "Anti-aliasing", AA, 4),
];
static FIND: &[ParamSpec] = &[
    ParamSpec::text("find", "Find", ""),
    ParamSpec::text("replace", "Replace with", ""),
    ParamSpec::bool("caseSensitive", "Case sensitive", true),
    ParamSpec::bool("wholeWord", "Whole words only", false),
    ParamSpec::bool("allLayers", "All type layers", true),
];
static CASE: &[ParamSpec] = &[ParamSpec::choice("mode", "Case", CASES, 0)];
static MASK: &[ParamSpec] = &[ParamSpec::text("text", "Text", "RattleCraft"), FONT_FAMILY, FONT_STYLE, SIZE];
static TRANSFORM: &[ParamSpec] = &[
    ParamSpec::float("moveX", "Move right", Unit::Pixels, -30000.0, 30000.0, 0.0),
    ParamSpec::float("moveY", "Move down", Unit::Pixels, -30000.0, 30000.0, 0.0),
    ParamSpec::float("scaleX", "Width", Unit::Percent, -10000.0, 10000.0, 100.0),
    ParamSpec::float("scaleY", "Height", Unit::Percent, -10000.0, 10000.0, 100.0),
    ParamSpec::float("rotate", "Rotate", Unit::Degrees, -360.0, 360.0, 0.0),
    ParamSpec::float("skew", "Skew", Unit::Degrees, -89.0, 89.0, 0.0),
];
static WARP: &[ParamSpec] = &[
    ParamSpec::choice("kind", "Style", &render::WARP_STYLES, 0),
    ParamSpec::float("bend", "Bend", Unit::Percent, -100.0, 100.0, 45.0),
    ParamSpec::float("horizontal", "Horizontal distortion", Unit::Percent, -100.0, 100.0, 0.0),
    ParamSpec::float("vertical", "Vertical distortion", Unit::Percent, -100.0, 100.0, 0.0),
    ParamSpec::bool("verticalAxis", "Bend along the vertical axis", false),
];
static ON_PATH: &[ParamSpec] = &[
    ParamSpec::text("text", "Text", "RATTLE CRAFT"),
    ParamSpec::float("size", "Size", Unit::Pixels, 0.1, 5000.0, 28.0),
    ParamSpec::float("start", "Start", Unit::Percent, 0.0, 100.0, 0.0),
    ParamSpec::bool("flip", "Other side of the path", false),
];
static LOAD: &[ParamSpec] = &[
    ParamSpec::file("path", "Font file", &["ttf", "otf", "ttc", "otc"], false),
    ParamSpec::bool("embed", "Save the font in the project file", true),
];
static MATCH: &[ParamSpec] =
    &[ParamSpec::text("text", "Letters in the selection", ""), ParamSpec::int("count", "Number of results", Unit::None, 1, 100, 10)];
static LOREM: &[ParamSpec] = &[ParamSpec::int("paragraphs", "Paragraphs", Unit::None, 1, 20, 1)];
static FONT_LIST: &[ParamSpec] = &[ParamSpec::bool("system", "System fonts", true)];
static PRESET: &[ParamSpec] = &[ParamSpec::text("name", "Name", "Style 1")];

/// Keys of the character and paragraph styles in the command parameters.
const CHAR_KEYS: [&str; 21] = [
    "upright",
    "tateChuYoko",
    "family",
    "style",
    "size",
    "leading",
    "tracking",
    "kerning",
    "manualKerning",
    "scaleX",
    "scaleY",
    "baselineShift",
    "fauxBold",
    "fauxItalic",
    "caps",
    "position",
    "underline",
    "strikethrough",
    "language",
    "features",
    "axes",
];
const PARAGRAPH_KEYS: [&str; 13] = [
    "align",
    "hanging",
    "hyphenate",
    "indentLeft",
    "indentRight",
    "indentFirst",
    "spaceBefore",
    "spaceAfter",
    "autoLeading",
    "direction",
    "composer",
    "kinsoku",
    "tabs",
];

// ---------------------------------------------------------------------------------------------
// State

/// A model with the pixels that it made.
#[derive(Clone, Debug)]
struct Version {
    model: TextModel,
    /// The copy for older code at the time of the version. `None` for a version from a file.
    spec: Option<TypeLayerSpec>,
    /// Hash of the pixels, and position of the layer.
    hash: u64,
    offset: (i32, i32),
}

/// A named character or paragraph style.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub character: CharStyle,
    pub paragraph: ParagraphStyle,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    /// Versions of each type layer by layer id. The last one is the newest.
    layers: HashMap<u32, Vec<Arc<Version>>>,
    pub presets: BTreeMap<String, Preset>,
    /// Fonts that the user opened. They stay when the document changes.
    pub fonts: Vec<Arc<Entry>>,
    /// PostScript names of the user fonts that the project file must contain.
    pub embedded: Vec<String>,
    /// Fonts from the project file.
    pub document_fonts: Vec<Arc<Entry>>,
    /// Do not search the system font directories.
    pub no_system_fonts: bool,
}

/// Most versions that the state keeps for one layer. The undo history has 32 steps.
const MAX_VERSIONS: usize = 40;

#[derive(Serialize, Deserialize)]
struct Saved {
    layers: Vec<SavedLayer>,
    presets: BTreeMap<String, Preset>,
}

#[derive(Serialize, Deserialize)]
struct SavedLayer {
    id: u32,
    model: TextModel,
    hash: u64,
    offset: (i32, i32),
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        self.layers.clear();
        self.presets.clear();
        self.document_fonts.clear();
    }

    fn restore_from(&mut self, snapshot: &Self) {
        self.layers = snapshot.layers.clone();
        self.presets = snapshot.presets.clone();
        self.document_fonts = snapshot.document_fonts.clone();
    }

    fn save_chunks(&self) -> Vec<Chunk> {
        let mut layers: Vec<SavedLayer> = self
            .layers
            .iter()
            .filter_map(|(id, v)| v.last().map(|v| SavedLayer { id: *id, model: v.model.clone(), hash: v.hash, offset: v.offset }))
            .collect();
        layers.sort_by_key(|l| l.id);
        if layers.is_empty() && self.presets.is_empty() {
            return Vec::new();
        }
        let saved = Saved { layers, presets: self.presets.clone() };
        let mut chunks = serde_json::to_vec(&saved).map(|data| vec![Chunk::new("typography", data)]).unwrap_or_default();
        // Fonts go into the file only when a layer uses them and their license permits it.
        let user = self.fonts.iter().filter(|f| self.embedded.contains(&f.info.postscript));
        for font in user.chain(&self.document_fonts).filter(|f| f.info.embedding.allows_editable_documents() && self.uses_family(&f.info.family)) {
            if let Some(data) = font.file() {
                chunks.push(Chunk::new(format!("font{}", chunks.len()), data));
            }
        }
        chunks
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        let Some(chunk) = chunks.iter().find(|c| c.name == "typography") else { return Ok(()) };
        let saved: Saved = serde_json::from_slice(&chunk.data).map_err(|e| format!("The type layers in the file are damaged: {e}"))?;
        for l in &saved.layers {
            l.model.check()?;
        }
        for p in saved.presets.values() {
            p.character.check()?;
            p.paragraph.check()?;
        }
        self.presets = saved.presets;
        // A damaged font does not stop the file. The layers then show a missing font.
        self.document_fonts = chunks
            .iter()
            .filter(|c| c.name.starts_with("font"))
            .take(256)
            .filter_map(|c| Library::read_file(c.data.clone(), Source::Document, None).ok())
            .flatten()
            .collect();
        self.layers = saved
            .layers
            .into_iter()
            .map(|l| (l.id, vec![Arc::new(Version { spec: None, model: l.model, hash: l.hash, offset: l.offset })]))
            .collect();
        Ok(())
    }
}

impl State {
    /// Gives a copied layer the text with the styles of its single characters.
    pub fn copy_layer(&mut self, from: u32, to: u32) {
        if let Some(v) = self.layers.get(&from).cloned() {
            self.layers.insert(to, v);
        }
    }

    pub fn remove(&mut self, layer: u32) {
        self.layers.remove(&layer);
    }

    fn uses_family(&self, family: &str) -> bool {
        self.layers.values().filter_map(|v| v.last()).any(|v| v.model.base.family == family || v.model.spans.iter().any(|s| s.1.family == family))
    }
}

/// A fast hash of the pixels of a layer.
fn hash_pixels(s: &Surface) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64 ^ (u64::from(s.w) << 32 | u64::from(s.h));
    for c in s.data.chunks(8) {
        let mut b = [0u8; 8];
        b[..c.len()].copy_from_slice(c);
        h = (h ^ u64::from_le_bytes(b)).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
    }
    h
}

/// The fonts that a session can use.
pub fn library(session: &StudioSession) -> Library {
    let state = &session.v5.typography;
    let mut l = Library::default();
    l.user = state.fonts.clone();
    l.document = state.document_fonts.clone();
    l.no_system = state.no_system_fonts;
    l.io = session.io.clone();
    l
}

fn same_spec(a: &TypeLayerSpec, b: &TypeLayerSpec) -> bool {
    a.text == b.text
        && a.font == b.font
        && a.size_px == b.size_px
        && a.color == b.color
        && (a.x, a.y) == (b.x, b.y)
        && a.line_height == b.line_height
        && a.tracking == b.tracking
        && a.align == b.align
}

fn bundled_name(font: TypeFont) -> (&'static str, &'static str) {
    match font {
        TypeFont::InterRegular => ("Inter", "Regular"),
        TypeFont::InterMedium => ("Inter", "Medium"),
        TypeFont::InterSemiBold => ("Inter", "SemiBold"),
        TypeFont::JetBrainsMono => ("JetBrains Mono", "Regular"),
    }
}

fn rgba(c: Rgba8) -> [u8; 4] {
    [c.r, c.g, c.b, c.a]
}

/// The distance from the top of the old text box to its first baseline.
fn first_ascent(style: &CharStyle, library: &Library) -> f32 {
    let m = library.resolve(&style.family, &style.style, &style.axis_values()).instance.metrics;
    m.ascent / m.units_per_em * style.size * style.scale_y / 100.0
}

/// Makes a model from the data of an old type layer. The old renderer had no kerning and no
/// contextual forms, so the model switches them off.
fn from_spec(spec: &TypeLayerSpec, library: &Library) -> TextModel {
    let (family, style) = bundled_name(spec.font);
    let size = if spec.size_px.is_finite() { spec.size_px.clamp(0.1, 5000.0) } else { 42.0 };
    let character = CharStyle {
        family: family.into(),
        style: style.into(),
        size,
        leading: Some((size * spec.line_height).round().clamp(0.0, 5000.0)),
        tracking: (spec.tracking / size * 1000.0).clamp(-1000.0, 10000.0),
        kerning: Kerning::None,
        color: rgba(spec.color),
        features: [("calt".to_string(), 0)].into(),
        ..CharStyle::default()
    };
    let align = match spec.align {
        TextAlign::Left => Align::Left,
        TextAlign::Center => Align::Center,
        TextAlign::Right => Align::Right,
    };
    let ascent = first_ascent(&character, library);
    let mut model = TextModel::new(&spec.text, character, ParagraphStyle { align, ..ParagraphStyle::default() });
    model.transform = [1.0, 0.0, 0.0, 1.0, spec.x as f32, spec.y as f32 + ascent.round()];
    model
}

/// The copy of a model for older code: the first style of the text.
fn simple_spec(model: &TextModel, library: &Library) -> TypeLayerSpec {
    let s = model.style_at(0);
    let font = match (s.family.as_str(), s.style.as_str()) {
        ("JetBrains Mono", _) => TypeFont::JetBrainsMono,
        (_, "Medium") => TypeFont::InterMedium,
        (_, "SemiBold" | "Bold") => TypeFont::InterSemiBold,
        _ => TypeFont::InterRegular,
    };
    let p = model.paragraphs.first().cloned().unwrap_or_default();
    let ascent = if model.width.is_some() { 0.0 } else { first_ascent(s, library).round() };
    TypeLayerSpec {
        text: model.text.clone(),
        font,
        size_px: s.size,
        color: Rgba8::new(s.color[0], s.color[1], s.color[2], s.color[3]),
        x: model.transform[4].round() as i32,
        y: (model.transform[5] - ascent).round() as i32,
        line_height: s.leading.map_or(p.auto_leading / 100.0, |l| l / s.size),
        tracking: s.tracking / 1000.0 * s.size,
        align: match p.align {
            Align::Center | Align::JustifyCenter => TextAlign::Center,
            Align::Right | Align::JustifyRight => TextAlign::Right,
            _ => TextAlign::Left,
        },
    }
}

/// Applies the changes that older code made in its copy to all of the text.
fn merge_spec(model: &mut TextModel, old: &TypeLayerSpec, new: &TypeLayerSpec) -> Result<(), String> {
    if old.text != new.text {
        // Replace only the part that changed, so that the other text keeps its styles.
        let (a, b): (Vec<char>, Vec<char>) = (model.text.chars().collect(), model::clean(&new.text).chars().collect());
        let head = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
        let tail = a[head..].iter().rev().zip(b[head..].iter().rev()).take_while(|(x, y)| x == y).count();
        model.replace(head, a.len() - tail, &b[head..b.len() - tail].iter().collect::<String>())?;
    }
    let n = model.len();
    model.set_style(0, n, &mut |s| {
        if old.size_px != new.size_px {
            s.size = (s.size * new.size_px / old.size_px.max(0.1)).clamp(0.1, 5000.0);
        }
        if old.color != new.color {
            s.color = rgba(new.color);
        }
        if old.font != new.font {
            let (family, style) = bundled_name(new.font);
            (s.family, s.style) = (family.into(), style.into());
        }
        if old.tracking != new.tracking {
            s.tracking = new.tracking / s.size * 1000.0;
        }
        if old.line_height != new.line_height {
            s.leading = Some(s.size * new.line_height);
        }
        s.check()
    })?;
    if old.align != new.align {
        let align = match new.align {
            TextAlign::Left => Align::Left,
            TextAlign::Center => Align::Center,
            TextAlign::Right => Align::Right,
        };
        model.paragraphs.iter_mut().for_each(|p| p.align = align);
    }
    model.transform[4] += (new.x - old.x) as f32;
    model.transform[5] += (new.y - old.y) as f32;
    Ok(())
}

/// The model of a type layer.
pub fn model_of(session: &StudioSession, id: u32) -> Result<TextModel, String> {
    let index = session.doc.find_layer_index(id).ok_or("The document has no layer with this id")?;
    let layer = &session.doc.layers[index];
    let spec = session.type_specs.get(&id).filter(|_| layer.kind == LayerKind::Text).ok_or("The layer is not a type layer")?;
    let offset = (layer.offset_x, layer.offset_y);
    let versions = session.v5.typography.layers.get(&id).map_or(&[][..], |v| v.as_slice());
    let hash = hash_pixels(&layer.pixels);
    let found = versions.iter().rev().find(|v| v.hash == hash && v.spec.as_ref().map_or(v.model.text == spec.text, |s| same_spec(s, spec)));
    let mut model = match (found, versions.last()) {
        (Some(v), _) => {
            let mut m = v.model.clone();
            m.transform[4] += (offset.0 - v.offset.0) as f32;
            m.transform[5] += (offset.1 - v.offset.1) as f32;
            m
        }
        (None, Some(last)) => {
            let mut m = last.model.clone();
            // Without the old copy, only a change of the text is certain.
            let old = last.spec.clone().unwrap_or_else(|| TypeLayerSpec { text: last.model.text.clone(), ..spec.clone() });
            merge_spec(&mut m, &old, spec)?;
            m
        }
        (None, None) => {
            let mut m = from_spec(spec, &library(session));
            m.transform[4] += offset.0 as f32;
            m.transform[5] += offset.1 as f32;
            m
        }
    };
    model.paragraphs.resize(model.text.matches('\n').count() + 1, ParagraphStyle::default());
    Ok(model)
}

/// The model and the layout of a type layer. The UI uses them for the caret and the selection.
pub fn layout_of(session: &StudioSession, id: u32) -> Result<(TextModel, Layout), String> {
    let model = model_of(session, id)?;
    let layout = layout::layout(&model, &library(session));
    Ok((model, layout))
}

/// Draws a model and stores it as the content of a layer. The caller adds the undo step.
fn store(session: &mut StudioSession, id: u32, model: TextModel, raster: render::Raster) -> Result<(), String> {
    let index = session.doc.find_layer_index(id).ok_or("The document has no layer with this id")?;
    let spec = simple_spec(&model, &library(session));
    let layer = &mut session.doc.layers[index];
    layer.name = layer_name(&model.text).into_bytes();
    (layer.offset_x, layer.offset_y) = (raster.x, raster.y);
    layer.pixels = raster.surface;
    layer.has_pixels = true;
    layer.kind = LayerKind::Text;
    let version = Version { model, spec: Some(spec.clone()), hash: hash_pixels(&layer.pixels), offset: (raster.x, raster.y) };
    session.type_specs.insert(id, spec);
    let versions = session.v5.typography.layers.entry(id).or_default();
    versions.push(Arc::new(version));
    if versions.len() > MAX_VERSIONS {
        versions.remove(0);
    }
    session.dirty = true;
    Ok(())
}

/// Draws a type layer again after older code changed its entry in `type_specs`. The function adds
/// no undo step.
pub fn redraw(session: &mut StudioSession, id: u32) -> Result<(), String> {
    let model = model_of(session, id)?;
    model.check()?;
    let (_, raster) = draw(session, &model);
    store(session, id, model, raster)
}

fn layer_name(text: &str) -> String {
    let name: String = text.chars().map(|c| if c.is_control() || c == '\u{2028}' { ' ' } else { c }).take(24).collect();
    if name.trim().is_empty() { "Type".into() } else { name }
}

fn draw(session: &StudioSession, model: &TextModel) -> (Layout, render::Raster) {
    let layout = layout::layout(model, &library(session));
    let shapes = render::shapes(model, &layout);
    let raster = render::rasterize(&shapes, model.anti_alias, session.doc.w, session.doc.h);
    (layout, raster)
}

/// Checks a changed model, draws it and stores it with one undo step. Commands with `continues`
/// that follow each other, with the same label and the same layer, make one step together.
fn commit(session: &mut StudioSession, id: u32, model: TextModel, label: &str, continues: bool) -> Result<Value, String> {
    model.check()?;
    let (layout, raster) = draw(session, &model);
    if continues {
        // The history adds the active layer to the key, but a command can change another layer.
        session.push_history_merged(label, &format!("type.{label}.{id}"));
    } else {
        // Without a key of its own, the command can be a part of a series of its caller.
        session.push_history(label);
    }
    let result = summary(id, &model, &layout);
    store(session, id, model, raster)?;
    Ok(result)
}

fn summary(id: u32, model: &TextModel, layout: &Layout) -> Value {
    json!({
        "ok": true,
        "layer_id": id,
        "characters": model.len(),
        "lines": layout.lines.len(),
        "bounds": layout.bounds().map(|b| document_box(model, b)),
        "overflowAt": layout.overflow,
        "missingFonts": layout.missing_fonts,
        "missingCharacters": layout.missing_characters.iter().collect::<String>(),
        "limitedScripts": layout.limited_scripts,
    })
}

/// The box in document pixels around a box in text space.
fn document_box(model: &TextModel, b: [f32; 4]) -> [f32; 4] {
    let p = [(b[0], b[1]), (b[2], b[1]), (b[2], b[3]), (b[0], b[3])].map(|(x, y)| to_document(model, x, y));
    p.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])])
}

/// A point of the text space in the document.
pub fn to_document(model: &TextModel, x: f32, y: f32) -> [f32; 2] {
    let m = model.transform;
    [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]
}

/// A point of the document in the text space.
pub fn to_text(model: &TextModel, x: f32, y: f32) -> Option<[f32; 2]> {
    let m = model.transform;
    let d = m[0] * m[3] - m[1] * m[2];
    let (x, y) = (x - m[4], y - m[5]);
    (d.abs() > 1e-9).then(|| [(m[3] * x - m[2] * y) / d, (m[0] * y - m[1] * x) / d])
}

// ---------------------------------------------------------------------------------------------
// Parameters

/// Replaces the values of `keys` that the parameters have.
fn merge<T: Serialize + DeserializeOwned>(value: &T, p: &Params, keys: &[&str]) -> Result<T, String> {
    let mut v = serde_json::to_value(value).map_err(|e| e.to_string())?;
    for &k in keys {
        if let Some(new) = p.get(k) {
            v[k] = new.clone();
            // Test each value alone, so that the message can name it.
            serde_json::from_value::<T>(v.clone()).map_err(|e| format!("'{k}' is wrong: {e}"))?;
        }
    }
    serde_json::from_value(v).map_err(|e| e.to_string())
}

/// `"leading": null` and `"leading": "auto"` select automatic leading.
fn auto_leading(p: &Params) -> bool {
    p.0.get("leading").is_some_and(|v| v.is_null() || v == "auto")
}

fn merge_character(style: &CharStyle, p: &Params) -> Result<CharStyle, String> {
    let mut new: CharStyle = if auto_leading(p) {
        // The other keys of the call still apply.
        let mut v = p.0.clone();
        v["leading"] = Value::Null;
        merge(&CharStyle { leading: None, ..style.clone() }, &Params(&v), &CHAR_KEYS)?
    } else {
        merge(style, p, &CHAR_KEYS)?
    };
    if let Some(font) = p.str("font")?
        && !p.has("family")
    {
        let (family, face) = bundled_name(TypeFont::from_key(font));
        (new.family, new.style) = (family.into(), face.into());
    }
    if p.has("color") {
        let c = style.color;
        new.color = rgba(p.color("color", Rgba8::new(c[0], c[1], c[2], c[3]))?);
    }
    new.check()?;
    Ok(new)
}

fn merge_paragraph(style: &ParagraphStyle, p: &Params) -> Result<ParagraphStyle, String> {
    let new: ParagraphStyle = merge(style, p, &PARAGRAPH_KEYS)?;
    new.check()?;
    Ok(new)
}

fn optional(p: &Params, key: &str, low: f32, high: f32) -> Result<Option<f32>, String> {
    if p.has(key) { p.f32(key, 0.0, low..=high).map(Some) } else { Ok(None) }
}

fn index(p: &Params, key: &str) -> Result<Option<usize>, String> {
    if p.has(key) { p.u32(key, 0, 0..=model::MAX_CHARS as u32).map(|v| Some(v as usize)) } else { Ok(None) }
}

/// The type layer of a command: the parameter `layerId`, or the active layer.
fn target(session: &StudioSession, p: &Params) -> Result<u32, String> {
    let id = if p.has("layerId") {
        p.u32("layerId", 0, 0..=u32::MAX)?
    } else {
        session.doc.layers.get(session.active_layer_idx()).ok_or("The document has no layer")?.id
    };
    model_of(session, id).map(|_| id)
}

fn check_locks(session: &StudioSession, id: u32) -> Result<(), String> {
    let layer = session.doc.find_layer_index(id).map(|i| &session.doc.layers[i]).ok_or("The document has no layer with this id")?;
    if layer.flags.locked_all || layer.flags.locked_pixels { Err("The type layer is locked".into()) } else { Ok(()) }
}

/// A model from the parameters of a command that makes new text.
fn new_model(session: &StudioSession, p: &Params, text: &str, size: f32) -> Result<TextModel, String> {
    let base = CharStyle { size, color: rgba(session.foreground), ..CharStyle::default() };
    let style = merge_character(&base, p)?;
    let paragraph = merge_paragraph(&ParagraphStyle::default(), p)?;
    let text = p.str_or("text", text)?;
    if text.chars().count() > model::MAX_CHARS {
        return Err(format!("The text can have at most {} characters", model::MAX_CHARS));
    }
    let mut m = TextModel::new(text, style, paragraph);
    m.width = optional(p, "width", 1.0, 100_000.0)?;
    m.height = optional(p, "height", 1.0, 100_000.0)?;
    m.anti_alias = merge_anti_alias(m.anti_alias, p)?;
    let (x, y) = (p.f32("x", (session.doc.w / 6) as f32, -30000.0..=30000.0)?, p.f32("y", (session.doc.h / 3) as f32, -30000.0..=30000.0)?);
    m.vertical = p.bool("vertical", false)?;
    let is_box = m.width.is_some() || m.vertical && m.height.is_some();
    // `x` and `y` are the top left corner. The origin of a column without a box is its middle.
    let (dx, dy) = match (is_box, m.vertical) {
        (true, _) => (0.0, 0.0),
        (false, true) => (m.base.size / 2.0, 0.0),
        (false, false) => (0.0, first_ascent(&m.base, &library(session)).round()),
    };
    m.transform = [1.0, 0.0, 0.0, 1.0, x + dx, y + dy];
    Ok(m)
}

fn merge_anti_alias(old: AntiAlias, p: &Params) -> Result<AntiAlias, String> {
    match p.get("antiAlias") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|_| format!("'antiAlias' must be one of {}", AA.join(", "))),
        None => Ok(old),
    }
}

/// Adds a type layer above the active layer.
fn add_layer(session: &mut StudioSession, model: TextModel, label: &str) -> Result<Value, String> {
    model.check()?;
    let (layout, raster) = draw(session, &model);
    session.push_history(label);
    let index = session.doc.add_layer(Layer::new_raster(0, b"Type", 1, 1, Rgba8::transparent()));
    let id = session.doc.layers[index].id;
    let result = summary(id, &model, &layout);
    store(session, id, model, raster)?;
    Ok(result)
}

// ---------------------------------------------------------------------------------------------
// Commands

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "typography"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        &["type.new", "type.rasterize", "type.warp", "type.onPath"]
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        match id {
            "type.new" => NEW,
            "type.edit" => EDIT,
            "type.setStyle" => SET_STYLE,
            "type.findReplace" => FIND,
            "type.changeCase" => CASE,
            "type.mask" => MASK,
            "type.transform" => TRANSFORM,
            "type.warp" => WARP,
            "type.onPath" => ON_PATH,
            "type.loadFont" => LOAD,
            "type.matchFont" => MATCH,
            "type.pasteLoremIpsum" => LOREM,
            "type.listFonts" => FONT_LIST,
            "type.saveStylePreset" | "type.applyStylePreset" => PRESET,
            _ => &[],
        }
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        let p = Params(params);
        match id {
            "type.new" => {
                let m = new_model(session, &p, "RattleCraft", 42.0)?;
                add_layer(session, m, "New Type Layer")
            }
            "type.edit" => edit(session, &p),
            "type.setStyle" => set_style(session, &p),
            "type.findReplace" => find_replace(session, &p),
            "type.changeCase" => change_case(session, &p),
            "type.rasterize" => rasterize(session, &p),
            "type.convertToShape" => convert_to_shape(session, &p),
            "type.createWorkPath" => create_work_path(session, &p),
            "type.mask" => mask(session, &p),
            "type.transform" => transform(session, &p),
            "type.warp" => warp(session, &p),
            "type.onPath" => on_path(session, &p),
            "type.orientation.horizontal" => orientation(session, &p, false),
            "type.orientation.vertical" => orientation(session, &p, true),
            "type.info" => info(session, &p),
            "type.listFonts" => list_fonts(session, &p),
            "type.loadFont" => load_font(session, &p),
            "type.matchFont" => match_font(session, &p),
            "type.pasteLoremIpsum" => lorem_ipsum(session, &p),
            "type.saveStylePreset" => save_preset(session, &p),
            "type.applyStylePreset" => apply_preset(session, &p),
            _ => Err(format!("Unknown command: {id}")),
        }
    }
}

/// Replaces the characters from `start` to `end` with `text`. Without a range, all text changes.
fn edit(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let id = target(session, p)?;
    check_locks(session, id)?;
    let mut m = model_of(session, id)?;
    let n = m.len();
    let frame = ["width", "height", "x", "y"].iter().any(|k| p.0.get(k).is_some());
    if !p.has("text") && !frame {
        return Err("Missing parameter 'text' (or 'width', 'height', 'x', 'y')".into());
    }
    if let Some(text) = p.str("text")? {
        let start = index(p, "start")?;
        let end = index(p, "end")?.unwrap_or(start.unwrap_or(n));
        if start.unwrap_or(0) > n || end > n || start.unwrap_or(0) > end {
            return Err(format!("The range is not inside the text. The text has {n} characters"));
        }
        m.replace(start.unwrap_or(0), end, text)?;
    }
    for (key, field) in [("width", &mut m.width), ("height", &mut m.height)] {
        match p.0.get(key) {
            Some(Value::Null) => *field = None,
            Some(_) => *field = optional(p, key, 1.0, 100_000.0)?,
            None => {}
        }
    }
    for (key, i) in [("x", 4), ("y", 5)] {
        m.transform[i] = p.f32(key, m.transform[i], -1e6..=1e6)?;
    }
    commit(session, id, m, "Edit Type", p.bool("continueEdit", false)?)
}

/// The range of a command: `start` and `end`, or all text.
fn range(p: &Params, m: &TextModel) -> Result<(usize, usize), String> {
    let (start, end) = (index(p, "start")?.unwrap_or(0), index(p, "end")?.unwrap_or(m.len()));
    if start > end || end > m.len() {
        return Err(format!("The range is not inside the text. The text has {} characters", m.len()));
    }
    Ok((start, end))
}

fn set_style(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let id = target(session, p)?;
    check_locks(session, id)?;
    let mut m = model_of(session, id)?;
    let (start, end) = range(p, &m)?;
    let character = p.has("color") || p.has("font") || auto_leading(p) || CHAR_KEYS.iter().any(|k| p.has(k));
    let paragraph = PARAGRAPH_KEYS.iter().any(|k| p.has(k));
    if !character && !paragraph && !p.has("antiAlias") {
        return Err(format!("Missing parameter: give at least one of {}, color, {}, antiAlias", CHAR_KEYS.join(", "), PARAGRAPH_KEYS.join(", ")));
    }
    if character {
        m.set_style(start, end, &mut |s| {
            *s = merge_character(s, p)?;
            Ok(())
        })?;
    }
    if paragraph {
        let (first, last) = (m.paragraph_at(start), m.paragraph_at(end));
        for style in m.paragraphs.iter_mut().take(last + 1).skip(first) {
            *style = merge_paragraph(style, p)?;
        }
    }
    m.anti_alias = merge_anti_alias(m.anti_alias, p)?;
    commit(session, id, m, "Type Style", p.bool("continueEdit", false)?)
}

fn find_replace(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let find: Vec<char> = p.required_str("find")?.chars().collect();
    if find.is_empty() {
        return Err("'find' must not be empty".into());
    }
    let replace = p.str_or("replace", "")?;
    let (exact, words) = (p.bool("caseSensitive", true)?, p.bool("wholeWord", false)?);
    let ids: Vec<u32> = if p.bool("allLayers", true)? && !p.has("layerId") {
        session.doc.layers.iter().map(|l| l.id).filter(|id| model_of(session, *id).is_ok() && check_locks(session, *id).is_ok()).collect()
    } else {
        let id = target(session, p)?;
        check_locks(session, id)?;
        vec![id]
    };
    let same = |a: char, b: char| a == b || !exact && a.to_lowercase().eq(b.to_lowercase());
    let mut changed = Vec::new();
    let mut total = 0;
    for id in ids {
        let mut m = model_of(session, id)?;
        let text: Vec<char> = m.text.chars().collect();
        let limits = if words { unicode::word_boundaries(&text) } else { Vec::new() };
        let mut found = Vec::new();
        let mut i = 0;
        while i + find.len() <= text.len() {
            let end = i + find.len();
            let hit = text[i..end].iter().zip(&find).all(|(a, b)| same(*a, *b))
                && (!words || limits.binary_search(&i).is_ok() && limits.binary_search(&end).is_ok());
            if hit {
                found.push(i);
                i = end;
            } else {
                i += 1;
            }
        }
        for &i in found.iter().rev() {
            m.replace(i, i + find.len(), replace)?;
        }
        if !found.is_empty() {
            total += found.len();
            m.check()?;
            let (_, raster) = draw(session, &m);
            changed.push((id, m, raster));
        }
    }
    let layers = changed.len();
    if layers > 0 {
        session.push_history("Find and Replace Text");
        for (id, m, raster) in changed {
            store(session, id, m, raster)?;
        }
    }
    Ok(json!({"ok": true, "replaced": total, "layers": layers}))
}

fn change_case(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let id = target(session, p)?;
    check_locks(session, id)?;
    let mode = p.str_or("mode", "upper")?;
    if !CASES.contains(&mode) {
        return Err(format!("'mode' must be one of {}", CASES.join(", ")));
    }
    let mut m = model_of(session, id)?;
    let (start, end) = range(p, &m)?;
    let text: Vec<char> = m.text.chars().collect();
    let words = unicode::word_boundaries(&text);
    // Sentence case: a capital letter follows the start of the text, a paragraph or a full stop.
    let mut open = true;
    let mut out: Vec<(usize, String)> = Vec::new();
    for (i, &c) in text.iter().enumerate() {
        let first = open;
        if c.is_alphanumeric() {
            open = false;
        } else if matches!(c, '.' | '!' | '?' | '\n') {
            open = true;
        }
        if i < start || i >= end {
            continue;
        }
        let up = match mode {
            "upper" => true,
            "lower" => false,
            "title" => words.binary_search(&i).is_ok(),
            "sentence" => first,
            _ => !c.is_uppercase(),
        };
        let new: String = if up { c.to_uppercase().collect() } else { c.to_lowercase().collect() };
        if new != c.to_string() {
            out.push((i, new));
        }
    }
    for (i, new) in out.iter().rev() {
        m.replace(*i, i + 1, new)?;
    }
    commit(session, id, m, "Change Case", false)
}

fn rasterize(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let id = target(session, p)?;
    session.push_history("Rasterize Type");
    session.type_specs.remove(&id);
    let index = session.doc.find_layer_index(id).ok_or("The document has no layer with this id")?;
    let layer = &mut session.doc.layers[index];
    layer.kind = LayerKind::Raster;
    session.dirty = true;
    Ok(json!({"ok": true, "layer_id": id, "width": layer.pixels.w, "height": layer.pixels.h}))
}

/// One closed path for each contour of an outline.
fn contours(outline: &super::outline::Outline, name: &str) -> Vec<VectorPath> {
    use super::outline::Seg;
    let mut out: Vec<VectorPath> = Vec::new();
    let node = |x, y| BezierNode { x, y, in_dx: 0.0, in_dy: 0.0, out_dx: 0.0, out_dy: 0.0 };
    let curve = |path: &mut VectorPath, a: (f32, f32), b: (f32, f32), x: f32, y: f32| {
        if let Some(last) = path.nodes.last_mut() {
            (last.out_dx, last.out_dy) = (a.0 - last.x, a.1 - last.y);
        }
        path.nodes.push(BezierNode { in_dx: b.0 - x, in_dy: b.1 - y, ..node(x, y) });
    };
    for s in &outline.segs {
        match *s {
            Seg::Move(x, y) => out.push(VectorPath { name: format!("{name} {}", out.len() + 1), nodes: vec![node(x, y)], closed: true }),
            _ => {
                let Some(path) = out.last_mut() else { continue };
                let (px, py) = path.nodes.last().map_or((0.0, 0.0), |n| (n.x, n.y));
                match *s {
                    Seg::Line(x, y) => path.nodes.push(node(x, y)),
                    Seg::Quad(cx, cy, x, y) => {
                        let part = |a: f32, c: f32| a + (c - a) * 2.0 / 3.0;
                        curve(path, (part(px, cx), part(py, cy)), (part(x, cx), part(y, cy)), x, y);
                    }
                    Seg::Cubic(ax, ay, bx, by, x, y) => curve(path, (ax, ay), (bx, by), x, y),
                    _ => {
                        // The last point repeats the first one. Join them.
                        if path.nodes.len() > 1 {
                            let (first, last) = (path.nodes[0], path.nodes[path.nodes.len() - 1]);
                            if (first.x - last.x).abs() < 0.01 && (first.y - last.y).abs() < 0.01 {
                                path.nodes.pop();
                                (path.nodes[0].in_dx, path.nodes[0].in_dy) = (last.in_dx, last.in_dy);
                            }
                        }
                    }
                }
            }
        }
    }
    out.retain(|p| p.nodes.len() > 1);
    out
}

fn outlines_of(session: &StudioSession, id: u32) -> Result<(TextModel, Vec<render::Shape>), String> {
    let (m, layout) = layout_of(session, id)?;
    let shapes = render::shapes(&m, &layout);
    if shapes.iter().any(|s| s.picture.as_ref().is_some_and(|p| p.bitmap)) {
        return Err("The text has pictures without outlines, for example emoji. Rasterize the layer or remove these characters".into());
    }
    if shapes.is_empty() { Err("The type layer has no visible letters".into()) } else { Ok((m, shapes)) }
}

fn convert_to_shape(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let id = target(session, p)?;
    check_locks(session, id)?;
    let (m, shapes) = outlines_of(session, id)?;
    let mut all = super::outline::Outline::new();
    shapes.iter().for_each(|s| all.append(&s.outline));
    let name = layer_name(&m.text);
    let paths = contours(&all, &name);
    let (w, h) = (session.doc.w, session.doc.h);
    let mut mask = all.fill(w, h, super::outline::FillRule::NonZero);
    session.push_history("Convert Type to Shape");
    let index = session.doc.find_layer_index(id).ok_or("The document has no layer with this id")?;
    let c = shapes[0].color;
    let old = &session.doc.layers[index];
    let mut layer = Layer::new_fill(id, name.as_bytes(), FillSpec::Solid { color: Rgba8::new(c[0], c[1], c[2], c[3]) });
    layer.parent_id = old.parent_id;
    layer.blend = old.blend;
    layer.opacity = old.opacity;
    layer.fill_opacity = old.fill_opacity;
    layer.flags = old.flags;
    layer.effects = old.effects;
    if old.has_mask && old.flags.mask_enabled && (old.mask.w, old.mask.h) == (w, h) {
        for (a, &b) in mask.data.iter_mut().zip(&old.mask.data) {
            *a = ((u32::from(*a) * u32::from(b) + 127) / 255) as u8;
        }
    }
    // The outline is a layer mask and a set of paths. The undo history restores layer masks,
    // but it does not restore the list of vector masks.
    layer.has_mask = true;
    layer.mask = mask;
    layer.flags.mask_enabled = true;
    session.doc.layers[index] = layer;
    session.type_specs.remove(&id);
    let count = paths.len();
    session.active_path_idx = session.paths.len();
    session.paths.extend(paths);
    session.dirty = true;
    Ok(json!({"ok": true, "layer_id": id, "paths": count, "colors": shapes.len()}))
}

fn create_work_path(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let id = target(session, p)?;
    let (_, shapes) = outlines_of(session, id)?;
    let paths: Vec<VectorPath> = shapes.iter().flat_map(|s| contours(&s.outline, "Work Path")).collect();
    let count = paths.len();
    let first = session.paths.len();
    session.active_path_idx = first;
    session.paths.extend(paths);
    session.dirty = true;
    Ok(json!({"ok": true, "paths": count, "firstPath": first}))
}

/// Makes a selection from text, without a new layer.
fn mask(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let m = new_model(session, p, "RattleCraft", 42.0)?;
    m.check()?;
    let layout = layout::layout(&m, &library(session));
    let mut all = super::outline::Outline::new();
    render::shapes(&m, &layout).iter().for_each(|s| all.append(&s.outline));
    let selection: Mask8 = all.fill(session.doc.w, session.doc.h, super::outline::FillRule::NonZero);
    let count = selection.data.iter().filter(|&&v| v > 0).count();
    if count == 0 {
        return Err("The text has no visible pixels in the document".into());
    }
    session.push_history("Type Mask");
    session.doc.selection = selection;
    session.doc.has_selection = true;
    session.dirty = true;
    Ok(json!({"ok": true, "selectedPixels": count, "bounds": layout.bounds().map(|b| document_box(&m, b))}))
}

/// Applies a matrix to a type layer. Other areas can call this for free transform. The matrix
/// maps document points: x' = a x + c y + e, y' = b x + d y + f.
pub fn transform_model(m: &mut TextModel, by: [f32; 6]) {
    let t = m.transform;
    m.transform = [
        by[0] * t[0] + by[2] * t[1],
        by[1] * t[0] + by[3] * t[1],
        by[0] * t[2] + by[2] * t[3],
        by[1] * t[2] + by[3] * t[3],
        by[0] * t[4] + by[2] * t[5] + by[4],
        by[1] * t[4] + by[3] * t[5] + by[5],
    ];
}

fn transform(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let id = target(session, p)?;
    check_locks(session, id)?;
    let (mut m, layout) = layout_of(session, id)?;
    let (sx, sy) = (p.f32("scaleX", 100.0, -10000.0..=10000.0)? / 100.0, p.f32("scaleY", 100.0, -10000.0..=10000.0)? / 100.0);
    if sx == 0.0 || sy == 0.0 {
        return Err("'scaleX' and 'scaleY' must not be 0".into());
    }
    let (s, c) = p.f32("rotate", 0.0, -360.0..=360.0)?.to_radians().sin_cos();
    let k = p.f32("skew", 0.0, -89.0..=89.0)?.to_radians().tan();
    let (dx, dy) = (p.f32("moveX", 0.0, -30000.0..=30000.0)?, p.f32("moveY", 0.0, -30000.0..=30000.0)?);
    // Scale, then skew, then rotate around the center of the text.
    let b = layout.bounds().map_or([m.transform[4], m.transform[5], m.transform[4], m.transform[5]], |b| document_box(&m, b));
    let (cx, cy) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
    let (a00, a01, a10, a11) = (c * sx, (-c * k - s) * sy, s * sx, (-s * k + c) * sy);
    transform_model(&mut m, [a00, a10, a01, a11, cx - a00 * cx - a01 * cy + dx, cy - a10 * cx - a11 * cy + dy]);
    commit(session, id, m, "Transform Type", false)
}

fn warp(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let kind = p.str("style")?.map_or_else(|| p.str_or("kind", "arc"), Ok)?;
    let bend = p.f32("bend", 45.0, -100.0..=100.0)?;
    let found = target(session, p);
    if p.has("layerId") {
        found.clone()?;
    }
    let Ok(id) = found else {
        // Older callers warp the pixels of any layer with four of the styles.
        let old = match kind {
            "arc" => crate::studio_pro3::TextWarp::Arc,
            "wave" => crate::studio_pro3::TextWarp::Wave,
            "flag" => crate::studio_pro3::TextWarp::Flag,
            "bulge" => crate::studio_pro3::TextWarp::Bulge,
            _ => return Err("The active layer is not a type layer. A pixel layer can use only arc, wave, flag and bulge".into()),
        };
        super::edit::edit_active(session, "Warp Type", |s| Ok(crate::studio_pro3::apply_text_warp(s, old, bend.round() as i32)))?;
        return Ok(json!({"ok": true, "kind": old.label(), "editable": false}));
    };
    check_locks(session, id)?;
    if kind != "none" && !render::WARP_STYLES.contains(&kind) {
        return Err(format!("'kind' must be none or one of {}", render::WARP_STYLES.join(", ")));
    }
    let mut m = model_of(session, id)?;
    m.warp = (kind != "none").then_some(Warp {
        style: kind.into(),
        bend,
        horizontal: p.f32("horizontal", 0.0, -100.0..=100.0)?,
        vertical: p.f32("vertical", 0.0, -100.0..=100.0)?,
        vertical_axis: p.bool("verticalAxis", false)?,
    });
    let mut result = commit(session, id, m, "Warp Type", false)?;
    result["kind"] = json!(kind);
    result["editable"] = json!(true);
    Ok(result)
}

fn on_path(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let path = session.paths.get(session.active_path_idx).ok_or("No active vector path")?;
    let points: Vec<[f32; 2]> = path.flatten(24).into_iter().map(|(x, y)| [x, y]).collect();
    if points.len() < 2 {
        return Err("The active path must have at least two points".into());
    }
    let closed = path.closed;
    let mut m = new_model(session, p, "RATTLE CRAFT", 28.0)?;
    // A path has one line of text.
    m = TextModel {
        transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        anti_alias: m.anti_alias,
        ..TextModel::new(&m.text.replace('\n', " "), m.base, m.paragraphs[0].clone())
    };
    m.path = Some(PathFrame { points, closed, start: p.f32("start", 0.0, 0.0..=100.0)?, flip: p.bool("flip", false)? });
    add_layer(session, m, "Type on Path")
}

fn orientation(session: &mut StudioSession, p: &Params, vertical: bool) -> Result<Value, String> {
    let id = target(session, p)?;
    check_locks(session, id)?;
    let (mut m, layout) = layout_of(session, id)?;
    if m.path.is_some() {
        return Err("Text on a path cannot change its orientation".into());
    }
    if m.vertical == vertical {
        return Ok(summary(id, &m, &layout));
    }
    if m.width.is_none() && m.height.is_none() {
        // The top left corner of the first character stays at its place.
        let first = m.style_at(0);
        let (half, ascent) = (first.size / 2.0, first_ascent(first, &library(session)));
        let (x, y) = if vertical { (half, -ascent) } else { (-half, ascent) };
        let to = to_document(&m, x, y);
        (m.transform[4], m.transform[5]) = (to[0], to[1]);
    }
    m.vertical = vertical;
    commit(session, id, m, "Change Type Orientation", false)
}

fn info(session: &StudioSession, p: &Params) -> Result<Value, String> {
    let id = target(session, p)?;
    let (m, layout) = layout_of(session, id)?;
    let mut out = summary(id, &m, &layout);
    out["text"] = json!(m.text);
    out["ranges"] = json!(m.spans.iter().map(|(n, s)| json!({"length": n, "style": s})).collect::<Vec<_>>());
    out["paragraphs"] = json!(m.paragraphs);
    out["transform"] = json!(m.transform);
    out["width"] = json!(m.width);
    out["height"] = json!(m.height);
    out["antiAlias"] = json!(m.anti_alias);
    out["warp"] = json!(m.warp);
    out["vertical"] = json!(m.vertical);
    out["lineList"] = json!(
        layout
            .lines
            .iter()
            .map(
                |l| json!({"start": l.start, "end": l.end, "baseline": l.baseline, "left": l.left, "right": l.right, "rightToLeft": l.right_to_left})
            )
            .collect::<Vec<_>>()
    );
    if let Some(i) = index(p, "index")? {
        out["caret"] =
            json!(layout.caret_line(i.min(m.len())).map(|c| json!({"top": to_document(&m, c[0], c[1]), "bottom": to_document(&m, c[2], c[3])})));
    }
    if p.has("hitX") || p.has("hitY") {
        let point = to_text(&m, p.f32("hitX", 0.0, -1e6..=1e6)?, p.f32("hitY", 0.0, -1e6..=1e6)?);
        out["hit"] = json!(point.map(|q| layout.hit(q[0], q[1])));
    }
    if p.has("start") || p.has("end") {
        let (a, b) = range(p, &m)?;
        out["selection"] = json!(
            layout
                .selection(a, b)
                .into_iter()
                .map(|r| { [(r[0], r[1]), (r[2], r[1]), (r[2], r[3]), (r[0], r[3])].map(|(x, y)| to_document(&m, x, y)) })
                .collect::<Vec<_>>()
        );
    }
    Ok(out)
}

fn list_fonts(session: &StudioSession, p: &Params) -> Result<Value, String> {
    let system = p.bool("system", true)?;
    let mut families: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let faces = library(session).faces(system);
    for e in &faces {
        let i = &e.info;
        families.entry(i.family.clone()).or_default().push(json!({
            "style": i.style, "postScriptName": i.postscript, "weight": i.weight, "width": i.width, "slanted": i.slanted, "monospaced": i.monospaced,
            "source": e.source.label(), "embedding": i.embedding.label(), "glyphs": i.glyphs, "characters": e.coverage.count(),
            "axes": i.axes.iter().map(|a| json!({"tag": fonts::tag_name(a.tag), "name": a.name, "min": a.min, "default": a.default, "max": a.max})).collect::<Vec<_>>(),
            "instances": i.instances.iter().map(|n| n.name.clone()).collect::<Vec<_>>(),
        }));
    }
    let list: Vec<Value> = families.into_iter().map(|(family, styles)| json!({"family": family, "styles": styles})).collect();
    Ok(json!({"families": list, "count": faces.len()}))
}

fn load_font(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let path = p.required_str("path")?;
    let embed = p.bool("embed", true)?;
    let bytes = session.io.read(path)?;
    let faces = Library::read_file(bytes, Source::User, Some(path.into()))?;
    let names: Vec<Value> = faces.iter().map(|f| json!({"family": f.info.family, "style": f.info.style, "postScriptName": f.info.postscript, "embedded": embed && f.info.embedding.allows_editable_documents()})).collect();
    let state = &mut session.v5.typography;
    // A font that is opened again replaces the older one.
    let is_new = |name: &String| faces.iter().any(|f| f.info.postscript == *name);
    state.fonts.retain(|old| !is_new(&old.info.postscript));
    state.embedded.retain(|name| !is_new(name));
    if embed {
        state.embedded.extend(faces.iter().map(|f| f.info.postscript.clone()));
    }
    state.fonts.extend(faces);
    Ok(json!({"loaded": names, "count": names.len()}))
}

/// Grid on which `type.matchFont` compares letters.
const GRID: (usize, usize) = (160, 32);

/// The ink of the selection on the grid, and its width divided by its height.
fn selected_ink(session: &StudioSession) -> Result<(Vec<f32>, f32), String> {
    let doc = &session.doc;
    let image = session.composite_rgba();
    let selected = |x: u32, y: u32| x < doc.selection.w && y < doc.selection.h && doc.selection.get(x, y) >= 128;
    let mut area = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..image.h {
        for x in (0..image.w).filter(|&x| selected(x, y)) {
            area = (area.0.min(x), area.1.min(y), area.2.max(x + 1), area.3.max(y + 1));
        }
    }
    if !doc.has_selection || area.0 >= area.2 {
        return Err("Select the letters in the image first".into());
    }
    let light = |x: u32, y: u32| {
        let c = image.get_pixel(x, y);
        let a = f32::from(c.a) / 255.0;
        (0.2126 * f32::from(c.r) + 0.7152 * f32::from(c.g) + 0.0722 * f32::from(c.b)) * a + 255.0 * (1.0 - a)
    };
    // The median of the pixels at the edge of the area is the background.
    let mut edge: Vec<f32> = (area.0..area.2).flat_map(|x| [light(x, area.1), light(x, area.3 - 1)]).collect();
    edge.extend((area.1..area.3).flat_map(|y| [light(area.0, y), light(area.2 - 1, y)]));
    edge.sort_by(f32::total_cmp);
    let background = edge[edge.len() / 2];
    let ink = |x: u32, y: u32| if selected(x, y) { (light(x, y) - background).abs() } else { 0.0 };
    let most = (area.1..area.3).flat_map(|y| (area.0..area.2).map(move |x| (x, y))).map(|(x, y)| ink(x, y)).fold(0.0f32, f32::max);
    if most < 16.0 {
        return Err("The selection has no visible letters".into());
    }
    let mut b = (u32::MAX, u32::MAX, 0, 0);
    for y in area.1..area.3 {
        for x in (area.0..area.2).filter(|&x| ink(x, y) > most * 0.4) {
            b = (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1));
        }
    }
    let (w, h) = ((b.2 - b.0) as f32, (b.3 - b.1) as f32);
    // Each cell is the mean of 3 x 3 samples.
    let mut out = Vec::with_capacity(GRID.0 * GRID.1);
    for j in 0..GRID.1 {
        for i in 0..GRID.0 {
            let mut sum = 0.0;
            for k in 0..9 {
                let x = b.0 as f32 + (i as f32 + ((k % 3) as f32 + 0.5) / 3.0) * w / GRID.0 as f32;
                let y = b.1 as f32 + (j as f32 + ((k / 3) as f32 + 0.5) / 3.0) * h / GRID.1 as f32;
                sum += ink((x as u32).min(b.2 - 1), (y as u32).min(b.3 - 1)) / most;
            }
            out.push(sum / 9.0);
        }
    }
    Ok((out, w / h))
}

/// Ranks the fonts. The command does not recognize letters: the caller gives them in `text`.
fn match_font(session: &StudioSession, p: &Params) -> Result<Value, String> {
    let text = p.required_str("text")?.trim();
    if text.is_empty() || text.chars().count() > 100 {
        return Err("'text' must have 1 to 100 characters: the letters in the selection".into());
    }
    let count = p.u32("count", 10, 1..=100)? as usize;
    let (ink, ratio) = selected_ink(session)?;
    let library = library(session);
    let faces = library.faces(true);
    let score = |e: &Arc<Entry>| -> Option<f32> {
        if !text.chars().all(|c| c.is_whitespace() || e.coverage.contains(c)) {
            return None;
        }
        let style = CharStyle { family: e.info.family.clone(), style: e.info.style.clone(), size: 100.0, ..CharStyle::default() };
        let m = TextModel::new(text, style, ParagraphStyle::default());
        let mut all = super::outline::Outline::new();
        render::shapes(&m, &layout::layout(&m, &library)).iter().for_each(|s| all.append(&s.outline));
        let b = all.bounds()?;
        let (w, h) = (b.2 - b.0, b.3 - b.1);
        if !(w > 0.0 && h > 0.0) {
            return None;
        }
        let grid = all.map(|x, y| ((x - b.0) / w * GRID.0 as f32, (y - b.1) / h * GRID.1 as f32));
        let mask = grid.fill(GRID.0 as u32, GRID.1 as u32, super::outline::FillRule::NonZero);
        let (mut difference, mut sum) = (0.0f32, 0.0f32);
        for (&a, &b) in ink.iter().zip(&mask.data) {
            let b = f32::from(b) / 255.0;
            difference += (a - b).abs();
            sum += a + b;
        }
        let shape = 1.0 - difference / sum.max(1e-3);
        Some(shape * (ratio / (w / h)).min(w / h / ratio).sqrt())
    };
    let mut ranked: Vec<(f32, &Arc<Entry>)> = faces.iter().take(2000).filter_map(|e| Some((score(e)?, e))).collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.info.full_name.cmp(&b.1.info.full_name)));
    let list: Vec<Value> = ranked
        .iter()
        .take(count)
        .map(|&(score, e)| json!({"family": e.info.family, "style": e.info.style, "score": (score * 1000.0).round() / 1000.0, "source": e.source.label()}))
        .collect();
    Ok(json!({"fonts": list, "compared": ranked.len()}))
}

const LOREM_TEXT: &str = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. Duis aute irure dolor in reprehenderit in voluptate velit esse cillum dolore eu fugiat nulla pariatur. Excepteur sint occaecat cupidatat non proident, sunt in culpa qui officia deserunt mollit anim id est laborum.";

fn lorem_ipsum(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let count = p.u32("paragraphs", 1, 1..=20)? as usize;
    let text = vec![LOREM_TEXT; count].join("\n");
    let Ok(id) = target(session, p) else {
        // Without a type layer, make a text box in the middle of the document.
        let (w, h) = (session.doc.w as f32, session.doc.h as f32);
        let v =
            json!({"text": text, "x": w * 0.1, "y": h * 0.1, "width": (w * 0.8).max(1.0), "size": (h / 30.0).clamp(8.0, 200.0), "style": "Regular"});
        let m = new_model(session, &Params(&v), "", 16.0)?;
        return add_layer(session, m, "Paste Lorem Ipsum");
    };
    check_locks(session, id)?;
    let mut m = model_of(session, id)?;
    let at = index(p, "start")?.unwrap_or(m.len()).min(m.len());
    m.replace(at, at, &text)?;
    commit(session, id, m, "Paste Lorem Ipsum", false)
}

fn save_preset(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let id = target(session, p)?;
    let name = p.str_or("name", "Style 1")?.trim().to_string();
    if name.is_empty() || name.chars().count() > 100 {
        return Err("'name' must have 1 to 100 characters".into());
    }
    if session.v5.typography.presets.len() >= 1000 {
        return Err("The document can have at most 1000 type styles".into());
    }
    let m = model_of(session, id)?;
    let at = index(p, "start")?.unwrap_or(0).min(m.len());
    let preset = Preset { character: m.style_at(at).clone(), paragraph: m.paragraphs.get(m.paragraph_at(at)).cloned().unwrap_or_default() };
    let result = json!({"name": name, "character": preset.character, "paragraph": preset.paragraph});
    session.v5.typography.presets.insert(name, preset);
    session.dirty = true;
    Ok(result)
}

/// Applies a preset. `part` is `character`, `paragraph` or `both`.
fn apply_preset(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let id = target(session, p)?;
    check_locks(session, id)?;
    let name = p.str_or("name", "Style 1")?;
    let Some(preset) = session.v5.typography.presets.get(name).cloned() else {
        let names: Vec<&str> = session.v5.typography.presets.keys().map(String::as_str).collect();
        return Err(format!("There is no type style '{name}'. Saved styles: {}", if names.is_empty() { "none".into() } else { names.join(", ") }));
    };
    let part = p.str_or("part", "both")?;
    if !["character", "paragraph", "both"].contains(&part) {
        return Err("'part' must be character, paragraph or both".into());
    }
    let mut m = model_of(session, id)?;
    let (start, end) = range(p, &m)?;
    if part != "paragraph" {
        m.set_style(start, end, &mut |s| {
            *s = preset.character.clone();
            Ok(())
        })?;
    }
    if part != "character" {
        let (first, last) = (m.paragraph_at(start), m.paragraph_at(end));
        m.paragraphs.iter_mut().take(last + 1).skip(first).for_each(|s| *s = preset.paragraph.clone());
    }
    commit(session, id, m, "Apply Type Style", false)
}
