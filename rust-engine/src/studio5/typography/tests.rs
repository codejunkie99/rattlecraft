//! Tests of the typography area: fonts, shaping, layout, rendering and commands.

use std::sync::Arc;

use serde_json::{Value, json};

use super::fonts::{FontBytes, FontFile, FontInstance, Library, parse_tag};
use super::layout::layout;
use super::model::{Align, CharStyle, Composer, ParagraphStyle, TextModel, Warp};
use super::shape::{Flow, Input, ShapedGlyph, joining_forms, shape};
use super::unicode::Script;
use super::{State, layout_of, model_of, render, unicode};
use crate::session::StudioSession;
use crate::studio5::AreaState;
use crate::text_engine::TypeFont;

fn inter() -> Arc<FontInstance> {
    FontFile::parse(FontBytes::Static(TypeFont::InterRegular.font_bytes()), 0).unwrap().instance(&[])
}

fn shaped(font: &Arc<FontInstance>, text: &str, features: &[(&str, u16)]) -> Vec<ShapedGlyph> {
    let chars: Vec<char> = text.chars().collect();
    let clusters: Vec<u32> = (0..chars.len() as u32).collect();
    let forms = joining_forms(&chars);
    let features: Vec<_> = features.iter().map(|(t, v)| (parse_tag(t).unwrap(), *v)).collect();
    shape(&Input {
        font,
        chars: &chars,
        clusters: &clusters,
        forms: &forms,
        barriers: &[],
        script: Script::LATIN,
        language: "en",
        flow: Flow::LeftToRight,
        features: &features,
        kerning: true,
    })
}

fn library() -> Library {
    // The tests must not depend on the fonts of the computer.
    let mut l = Library::default();
    l.no_system = true;
    l
}

fn style(size: f32) -> CharStyle {
    CharStyle { style: "Regular".into(), size, ..CharStyle::default() }
}

fn boxed(text: &str, size: f32, width: f32, align: Align) -> TextModel {
    let mut m = TextModel::new(text, style(size), ParagraphStyle { align, ..ParagraphStyle::default() });
    m.width = Some(width);
    m
}

fn session() -> StudioSession {
    let mut s = StudioSession::new_showcase_doc();
    s.v5.typography.no_system_fonts = true;
    s
}

fn run(s: &mut StudioSession, id: &str, p: Value) -> Value {
    s.dispatch(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

#[test]
fn advances_are_the_values_of_the_font_table() {
    let font = inter();
    let face = ttf_parser::Face::parse(TypeFont::InterRegular.font_bytes(), 0).unwrap();
    let glyphs = shaped(&font, "Hxo7", &[("kern", 0), ("calt", 0)]);
    assert_eq!(glyphs.len(), 4);
    for (g, c) in glyphs.iter().zip("Hxo7".chars()) {
        let id = face.glyph_index(c).unwrap();
        assert_eq!(g.id, id.0);
        assert_eq!(g.advance, i32::from(face.glyph_hor_advance(id).unwrap()));
    }
}

#[test]
fn kerning_moves_pairs_together() {
    let font = inter();
    let sum = |on| shaped(&font, "AVATo", &[("kern", on)]).iter().map(|g| g.advance).sum::<i32>();
    assert!(sum(1) < sum(0), "{} {}", sum(1), sum(0));
}

#[test]
fn justified_lines_fill_the_box() {
    for composer in [Composer::SingleLine, Composer::EveryLine] {
        let mut m = boxed(super::LOREM_TEXT, 16.0, 400.0, Align::JustifyLeft);
        m.paragraphs[0].composer = composer;
        let l = layout(&m, &library());
        assert!(l.lines.len() > 5);
        for line in &l.lines[..l.lines.len() - 1] {
            assert!((line.left - 0.0).abs() < 0.01 && (line.right - 400.0).abs() < 0.05, "{} {}", line.left, line.right);
        }
        assert!(l.lines.last().unwrap().right < 400.0);
        // The lines have all characters, one time each.
        for w in l.lines.windows(2) {
            assert_eq!(w[0].end, w[1].start);
        }
    }
}

#[test]
fn hyphens_show_at_breaks_inside_words() {
    let mut m = boxed("understanding", 30.0, 130.0, Align::Left);
    m.paragraphs[0].hyphenate = true;
    let l = layout(&m, &library());
    assert_eq!(l.lines[0].end, 5, "under-standing");
    let hyphen = l.glyphs.iter().filter(|g| g.line == 0).last().unwrap();
    assert_eq!(Some(hyphen.id), inter().font.map.glyph('\u{2010}').or(inter().font.map.glyph('-')));
    assert!((hyphen.x + hyphen.advance - l.lines[0].right).abs() < 0.01 && l.lines[0].right <= 130.0);
}

#[test]
fn hanging_punctuation_goes_outside_the_box() {
    let mut m = boxed("\u{201C}Hanging\u{201D}", 40.0, 600.0, Align::Left);
    let edge = |m: &TextModel| layout(m, &library()).lines[0].edges.clone();
    let plain = edge(&m);
    m.paragraphs[0].hanging = true;
    let hanging = edge(&m);
    assert_eq!(plain[0].0, 0.0);
    // The first letter is at the edge of the box.
    assert!(hanging[1].0.abs() < 0.01 && hanging[0].0 < -5.0, "{:?}", &hanging[..2]);
}

#[test]
fn a_caret_goes_to_the_same_position_again() {
    for text in ["Hello, world\nSecond line", "abc \u{5D0}\u{5D1}\u{5D2} def", "e\u{301}a", ""] {
        let l = layout(&boxed(text, 20.0, 300.0, Align::Left), &library());
        let chars: Vec<char> = text.chars().collect();
        for i in unicode::grapheme_boundaries(&chars) {
            let (x, top, bottom) = l.caret(i).unwrap();
            let hit = l.hit(x, (top + bottom) / 2.0);
            // Two positions share one place at the border of two directions.
            let (x2, ..) = l.caret(hit).unwrap();
            assert!((x - x2).abs() < 0.01, "{text:?} {i} {hit}: {x} {x2}");
            if !text.contains('\u{5D0}') {
                assert_eq!(hit, i, "{text:?}");
            }
        }
    }
}

#[test]
fn a_warp_without_bend_does_not_move_points() {
    for name in render::WARP_STYLES {
        let warp = Warp { style: name.into(), bend: 0.0, horizontal: 0.0, vertical: 0.0, vertical_axis: false };
        for (x, y) in [(0.0, 0.0), (37.0, 12.0), (100.0, 40.0)] {
            let (a, b) = render::warp_point(&warp, [0.0, 0.0, 100.0, 40.0], x, y);
            assert!((a - x).abs() < 1e-3 && (b - y).abs() < 1e-3, "{name} {x},{y} -> {a},{b}");
        }
        let bent = Warp { bend: 60.0, ..warp };
        let moved = [(20.0, 5.0), (60.0, 33.0), (90.0, 10.0)].iter().any(|&(x, y)| {
            let (a, b) = render::warp_point(&bent, [0.0, 0.0, 100.0, 40.0], x, y);
            assert!(a.is_finite() && b.is_finite());
            (a - x).abs() + (b - y).abs() > 0.5
        });
        assert!(moved, "{name}");
    }
}

#[test]
fn damaged_fonts_do_not_stop_the_program() {
    let good = TypeFont::JetBrainsMono.font_bytes();
    let mut seed = 0x1234_5678_9ABC_DEFFu64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let mut parsed = 0;
    for round in 0..60 {
        let mut bytes = good.to_vec();
        for _ in 0..1 + round {
            // Half of the changes are in the first tables, which hold the layout data.
            let at = if next() % 2 == 0 { next() % bytes.len() } else { next() % 4096 };
            bytes[at] = next() as u8;
        }
        if round % 10 == 9 {
            bytes.truncate(next() % good.len());
        }
        let Ok(font) = FontFile::parse(FontBytes::Shared(Arc::new(bytes)), 0) else { continue };
        parsed += 1;
        let font = font.instance(&[]);
        for g in shaped(&font, "fi -> != === AV e\u{301} 123", &[]) {
            font.outline(g.id);
        }
    }
    assert!(parsed > 10, "{parsed}");
    assert!(FontFile::parse(FontBytes::Shared(Arc::new(Vec::new())), 0).is_err());
}

#[test]
fn unusual_text_does_not_fail() {
    for text in [
        "",
        "\n\n",
        "\u{1F600}\u{1F468}\u{200D}\u{1F469}",
        "\u{10FFFF}\u{E000}",
        "\t\ta\t",
        "\u{202E}abc\u{202C}",
        "\u{301}",
        "\u{0915}\u{094D}\u{0937}",
    ] {
        for width in [None, Some(1.0), Some(200.0)] {
            let mut m = TextModel::new(text, style(24.0), ParagraphStyle::default());
            m.width = width;
            let l = layout(&m, &library());
            assert!(!l.lines.is_empty());
            render::rasterize(&render::shapes(&m, &l), m.anti_alias, 64, 64);
        }
    }
    let m = TextModel::new("a\u{1F600}", style(24.0), ParagraphStyle::default());
    assert_eq!(layout(&m, &library()).missing_characters, ['\u{1F600}']);
}

#[test]
fn edits_keep_text_and_undo_restores_the_model() {
    let mut s = session();
    let r = run(&mut s, "type.new", json!({"text": "Hello world", "x": 10, "y": 10, "size": 30}));
    let id = r["layer_id"].as_u64().unwrap() as u32;
    run(&mut s, "type.setStyle", json!({"start": 0, "end": 5, "color": "#ff0000", "size": 60}));
    run(&mut s, "type.edit", json!({"start": 5, "end": 5, "text": ","}));
    let m = model_of(&s, id).unwrap();
    assert_eq!(m.text, "Hello, world");
    assert_eq!(m.style_at(0).color, [255, 0, 0, 255]);
    assert_eq!((m.style_at(1).size, m.style_at(8).size), (60.0, 30.0));
    assert_eq!(s.type_specs[&id].text, "Hello, world");
    assert!(s.undo());
    assert_eq!(model_of(&s, id).unwrap().text, "Hello world");
    assert_eq!(model_of(&s, id).unwrap().style_at(1).size, 60.0);
    assert!(s.undo());
    assert_eq!(model_of(&s, id).unwrap().style_at(1).size, 30.0);
    assert!(s.redo());
    assert_eq!(model_of(&s, id).unwrap().style_at(1).size, 60.0);
}

#[test]
fn a_continued_edit_is_one_undo_step() {
    let mut s = session();
    run(&mut s, "type.new", json!({"text": "a"}));
    let steps = s.history_labels.len();
    for c in ["b", "c", "d"] {
        let n = model_of(&s, s.doc.layers[s.active_layer_idx()].id).unwrap().len();
        run(&mut s, "type.edit", json!({"start": n, "text": c, "continueEdit": true}));
    }
    let id = s.doc.layers[s.active_layer_idx()].id;
    assert_eq!(model_of(&s, id).unwrap().text, "abcd");
    assert_eq!(s.history_labels.len(), steps + 1);
    s.undo();
    assert_eq!(model_of(&s, id).unwrap().text, "a");
}

#[test]
fn a_failed_command_changes_nothing() {
    let mut s = session();
    let id = run(&mut s, "type.new", json!({"text": "abc"}))["layer_id"].as_u64().unwrap() as u32;
    let steps = s.history_labels.len();
    s.dirty = false;
    for (command, p) in [
        ("type.edit", json!({})),
        ("type.edit", json!({"start": 2, "end": 1, "text": "x"})),
        ("type.edit", json!({"start": 9, "text": "x"})),
        ("type.setStyle", json!({})),
        ("type.setStyle", json!({"size": -4})),
        ("type.setStyle", json!({"align": "middle"})),
        ("type.setStyle", json!({"features": {"toolong": 1}})),
        ("type.warp", json!({"kind": "spiral"})),
        ("type.warp", json!({"bend": 400})),
        ("type.transform", json!({"scaleX": 0})),
        ("type.findReplace", json!({})),
        ("type.changeCase", json!({"mode": "wrong"})),
        ("type.applyStylePreset", json!({"name": "none"})),
        ("type.loadFont", json!({})),
    ] {
        assert!(s.dispatch(command, &p).is_err(), "{command} {p}");
    }
    let index = s.doc.find_layer_index(id).unwrap();
    s.doc.layers[index].flags.locked_all = true;
    assert!(s.dispatch("type.edit", &json!({"text": "x"})).is_err());
    assert!(s.dispatch("type.warp", &json!({})).is_err());
    s.doc.layers[index].flags.locked_all = false;
    assert_eq!((s.history_labels.len(), s.dirty), (steps, false));
    assert_eq!(model_of(&s, id).unwrap().text, "abc");
}

#[test]
fn changes_by_older_code_reach_the_model() {
    let mut s = session();
    let id = run(&mut s, "type.new", json!({"text": "Hello world"}))["layer_id"].as_u64().unwrap() as u32;
    run(&mut s, "type.setStyle", json!({"start": 6, "end": 11, "fauxBold": true}));
    s.type_specs.get_mut(&id).unwrap().text = "Hello new world".into();
    let m = model_of(&s, id).unwrap();
    assert_eq!(m.text, "Hello new world");
    assert!(m.style_at(14).faux_bold && !m.style_at(2).faux_bold);
}

#[test]
fn type_layers_survive_a_project_file() {
    let mut s = session();
    let id = run(&mut s, "type.new", json!({"text": "Save me", "tracking": 50}))["layer_id"].as_u64().unwrap() as u32;
    run(&mut s, "type.setStyle", json!({"start": 0, "end": 4, "underline": true}));
    let before = model_of(&s, id).unwrap();
    let chunks = s.v5.typography.save_chunks();
    let mut loaded = State::default();
    loaded.load_chunks(&chunks).unwrap();
    s.v5.typography = loaded;
    s.v5.typography.no_system_fonts = true;
    assert_eq!(model_of(&s, id).unwrap(), before);
    // Damaged data is an error or a valid state, never a panic.
    let data = &chunks[0].data;
    for i in (0..data.len()).step_by(data.len() / 50 + 1) {
        let mut c = chunks.clone();
        c[0].data[i] = b'9';
        let _ = State::default().load_chunks(&c);
        c[0].data.truncate(i);
        assert!(State::default().load_chunks(&c).is_err());
    }
}

#[test]
fn every_command_works_on_a_type_layer() {
    let mut s = session();
    let id = run(&mut s, "type.new", json!({"text": "one two. three ONE"}))["layer_id"].as_u64().unwrap() as u32;
    assert_eq!(run(&mut s, "type.findReplace", json!({"find": "one", "replace": "1", "caseSensitive": false, "allLayers": false}))["replaced"], 2);
    run(&mut s, "type.changeCase", json!({"mode": "sentence"}));
    assert_eq!(model_of(&s, id).unwrap().text, "1 two. Three 1");
    run(&mut s, "type.changeCase", json!({"mode": "title"}));
    assert_eq!(model_of(&s, id).unwrap().text, "1 Two. Three 1");
    run(&mut s, "type.saveStylePreset", json!({"name": "Big"}));
    run(&mut s, "type.setStyle", json!({"size": 12, "align": "center"}));
    run(&mut s, "type.applyStylePreset", json!({"name": "Big"}));
    assert_eq!(model_of(&s, id).unwrap().style_at(0).size, 42.0);
    let warped = run(&mut s, "type.warp", json!({"kind": "flag", "bend": 40}));
    assert_eq!((&warped["ok"], &warped["kind"]), (&json!(true), &json!("flag")));
    let (m, before) = layout_of(&s, id).unwrap();
    run(&mut s, "type.transform", json!({"rotate": 90, "scaleX": 200, "scaleY": 200}));
    let (m2, after) = layout_of(&s, id).unwrap();
    assert_eq!(m.text, m2.text);
    assert_eq!(before.bounds(), after.bounds());
    assert!((m2.transform[1] - 2.0).abs() < 1e-4 && m2.transform[0].abs() < 1e-4, "{:?}", m2.transform);
    let info = run(&mut s, "type.info", json!({"index": 2, "start": 0, "end": 3, "hitX": 0, "hitY": 0}));
    assert!(info["caret"]["top"].is_array() && info["selection"].is_array() && info["hit"].is_u64());
    let n = s.paths.len();
    assert!(run(&mut s, "type.createWorkPath", json!({}))["paths"].as_u64().unwrap() >= 10);
    assert!(s.paths.len() > n);
    assert!(run(&mut s, "type.mask", json!({"text": "Hi", "size": 80}))["selectedPixels"].as_u64().unwrap() > 100);
    run(&mut s, "type.convertToShape", json!({}));
    let i = s.doc.find_layer_index(id).unwrap();
    assert!(model_of(&s, id).is_err() && s.doc.layers[i].has_mask && s.doc.layers[i].mask.data.iter().any(|&v| v == 255));
    s.undo();
    assert!(model_of(&s, id).is_ok());
    run(&mut s, "type.pasteLoremIpsum", json!({"paragraphs": 2}));
    run(&mut s, "type.rasterize", json!({}));
    assert!(!s.type_specs.contains_key(&id));
    let fonts = run(&mut s, "type.listFonts", json!({"system": false}));
    assert!(fonts["count"].as_u64().unwrap() >= 4);
}

#[test]
fn match_font_finds_the_font_of_the_letters() {
    let mut s = session();
    for (family, style) in [("JetBrains Mono", "Regular"), ("Inter", "SemiBold")] {
        run(&mut s, "file.new", json!({"width": 600, "height": 200, "bg": "white"}));
        s.v5.typography.no_system_fonts = true;
        run(&mut s, "type.new", json!({"text": "Rattle", "x": 40, "y": 40, "size": 90, "family": family, "style": style, "color": "#000000"}));
        run(&mut s, "select.all", json!({}));
        let r = run(&mut s, "type.matchFont", json!({"text": "Rattle"}));
        assert_eq!((&r["fonts"][0]["family"], &r["fonts"][0]["style"]), (&json!(family), &json!(style)), "{r}");
    }
}

#[test]
fn a_project_file_contains_a_font_that_permits_it() {
    let mut s = session();
    let faces = Library::read_file(TypeFont::JetBrainsMono.font_bytes().to_vec(), super::fonts::Source::User, None).unwrap();
    let name = faces[0].info.postscript.clone();
    s.v5.typography.fonts = faces;
    s.v5.typography.embedded = vec![name.clone()];
    run(&mut s, "type.new", json!({"text": "x", "family": "JetBrains Mono", "style": "Regular"}));
    let chunks = s.v5.typography.save_chunks();
    assert_eq!(chunks.len(), 2);
    let mut loaded = State::default();
    loaded.load_chunks(&chunks).unwrap();
    assert_eq!(loaded.document_fonts[0].info.postscript, name);
    // Without the option, the file has only the text.
    s.v5.typography.embedded.clear();
    assert_eq!(s.v5.typography.save_chunks().len(), 1);
}

/// Adds tables to a font file.
fn with_tables(font: &[u8], new: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let count = u16::from_be_bytes([font[4], font[5]]) as usize;
    let mut tables: Vec<([u8; 4], Vec<u8>)> = (0..count)
        .map(|i| {
            let r = &font[12 + i * 16..28 + i * 16];
            let number = |at: usize| u32::from_be_bytes(r[at..at + 4].try_into().unwrap()) as usize;
            (r[..4].try_into().unwrap(), font[number(8)..number(8) + number(12)].to_vec())
        })
        .collect();
    tables.extend(new.iter().map(|(tag, data)| (**tag, data.clone())));
    tables.sort();
    let mut out = font[..4].to_vec();
    out.extend((tables.len() as u16).to_be_bytes());
    out.extend([0; 6]);
    let mut at = 12 + tables.len() * 16;
    for (tag, data) in &tables {
        out.extend(tag);
        for v in [0, at, data.len()] {
            out.extend((v as u32).to_be_bytes());
        }
        at += data.len().next_multiple_of(4);
    }
    for (_, data) in &tables {
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

fn words(list: &[u16]) -> Vec<u8> {
    list.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// Draws the letter A with a font that has the given `COLR` table and a red and a blue color.
fn draw_with_colors(colr: Vec<u8>) -> crate::rt_core::raster::Surface {
    let mut cpal = words(&[0, 2, 1, 2, 0, 14, 0]);
    cpal.extend([0, 0, 255, 255, 255, 0, 0, 255]);
    let font = with_tables(TypeFont::JetBrainsMono.font_bytes(), &[(b"COLR", colr), (b"CPAL", cpal)]);
    let mut l = library();
    l.document = Library::read_file(font, super::fonts::Source::Document, None).unwrap();
    let family = l.document[0].info.family.clone();
    let mut m = TextModel::new("A", CharStyle { family, color: [0, 255, 0, 255], ..style(100.0) }, ParagraphStyle::default());
    m.transform = [1.0, 0.0, 0.0, 1.0, 20.0, 100.0];
    let out = layout(&m, &l);
    let shapes = render::shapes(&m, &out);
    assert!(shapes[0].picture.is_some() && !shapes[0].outline.is_empty());
    render::rasterize(&shapes, m.anti_alias, 128, 128).surface
}

#[test]
fn color_layers_use_the_palette_and_the_text_color() {
    let id = |c: char| mono_glyph(c);
    // A has two layers: H in red, and a full stop in the text color.
    let s = draw_with_colors(words(&[0, 1, 0, 14, 0, 20, 2, id('A'), 0, 2, id('H'), 0, id('.'), 0xFFFF]));
    let count = |c: [u8; 4]| s.data.chunks(4).filter(|p| *p == c).count();
    assert!(count([255, 0, 0, 255]) > 200 && count([0, 255, 0, 255]) > 20 && count([0, 0, 255, 255]) == 0);
}

#[test]
fn a_color_gradient_goes_from_the_first_to_the_last_color() {
    // Version 1: a glyph paint of H with a linear gradient from the left to the right side.
    let mut t = words(&[1, 0, 0, 0, 0, 0, 0, 0, 34, 0, 0, 0, 0, 0, 0, 0, 0]);
    t.extend(words(&[0, 1, mono_glyph('A'), 0, 10]));
    t.extend([10, 0, 0, 6]);
    t.extend(mono_glyph('H').to_be_bytes());
    t.extend([4, 0, 0, 16]);
    t.extend(words(&[0, 0, 600, 0, 0, 100]));
    t.extend([0, 0, 2]);
    t.extend(words(&[0, 0, 0x4000, 0x4000, 1, 0x4000]));
    let s = draw_with_colors(t);
    let row: Vec<[u8; 4]> = (0..128).map(|x| s.get_pixel(x, 65)).filter(|c| c.a == 255).map(|c| [c.r, c.g, c.b, c.a]).collect();
    let (first, last) = (row[0], row[row.len() - 1]);
    assert!(first[0] > 180 && first[2] < 75 && last[0] < 75 && last[2] > 180, "{first:?} {last:?}");
}

/// The glyph of a character in JetBrains Mono.
fn mono_glyph(c: char) -> u16 {
    ttf_parser::Face::parse(TypeFont::JetBrainsMono.font_bytes(), 0).unwrap().glyph_index(c).unwrap().0
}

#[test]
fn vertical_text_has_columns_from_right_to_left() {
    let mut m = TextModel::new("AB\nC", style(40.0), ParagraphStyle::default());
    m.vertical = true;
    let l = layout(&m, &library());
    let [a, b, c] = [0, 1, 2].map(|i| &l.glyphs[i]);
    // Letters are turned, follow each other downward, and the next column is on the left.
    assert!(a.turned && b.y > a.y + 10.0 && c.x < a.x - 40.0 && (c.y - a.y).abs() < 0.01, "{:?}", (a.x, a.y, b.x, b.y, c.x, c.y));
    // The turned letter is as wide as its height was.
    let outline = render::shapes(&m, &l)[0].outline.bounds().unwrap();
    let bounds = l.bounds().unwrap();
    assert!(outline.0 >= bounds[0] - 1.0 && outline.2 <= bounds[2] + 1.0 && outline.1 >= bounds[1] - 1.0 && outline.3 <= bounds[3] + 1.0);
    for i in 0..=4 {
        let c = l.caret_line(i).unwrap();
        assert!((c[1] - c[3]).abs() < 1e-4 && c[2] - c[0] > 30.0);
        assert_eq!(l.hit((c[0] + c[2]) / 2.0, c[1]), i);
    }
    m.spans[0].1.upright = true;
    let l = layout(&m, &library());
    assert!(l.glyphs.iter().all(|g| !g.turned));
    // One em for each letter without vertical metrics.
    assert!((l.glyphs[1].y - l.glyphs[0].y - 40.0).abs() < 0.1);
    m.spans[0].1.upright = false;
    m.spans[0].1.tate_chu_yoko = true;
    let l = layout(&m, &library());
    assert!((l.glyphs[0].y - l.glyphs[1].y).abs() < 0.01 && l.glyphs[1].x > l.glyphs[0].x);
}

#[test]
fn a_vertical_box_wraps_at_its_height() {
    let mut m = TextModel::new("one two three four", style(20.0), ParagraphStyle::default());
    (m.vertical, m.width, m.height) = (true, Some(200.0), Some(90.0));
    let l = layout(&m, &library());
    assert!(l.lines.len() > 1 && l.lines.iter().all(|x| x.right <= 90.1));
    let b = l.bounds().unwrap();
    assert!((b[2] - 200.0).abs() < 0.01 && b[0] >= 0.0, "{b:?}");
}

#[test]
fn orientation_commands_can_be_undone() {
    let mut s = session();
    let id = run(&mut s, "type.new", json!({"text": "Up"}))["layer_id"].as_u64().unwrap() as u32;
    run(&mut s, "type.orientation.vertical", json!({}));
    assert!(model_of(&s, id).unwrap().vertical);
    s.undo();
    assert!(!model_of(&s, id).unwrap().vertical);
    s.redo();
    run(&mut s, "type.orientation.horizontal", json!({}));
    assert!(!model_of(&s, id).unwrap().vertical);
}

/// Run with `--release -- --ignored`. The limit is 200 ms.
#[test]
#[ignore = "a time limit is useful only in a release build"]
fn ten_thousand_words_in_200_ms() {
    let text: String = super::LOREM_TEXT.split(' ').cycle().take(10_000).collect::<Vec<_>>().join(" ");
    let m = boxed(&text, 12.0, 600.0, Align::JustifyLeft);
    let l = library();
    layout(&boxed("warm", 12.0, 600.0, Align::Left), &l);
    let start = std::time::Instant::now();
    let out = layout(&m, &l);
    let time = start.elapsed();
    println!("{} lines in {time:?}", out.lines.len());
    assert!(time.as_millis() <= 200, "{time:?}");
}
