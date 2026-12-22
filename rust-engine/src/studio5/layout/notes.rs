//! Notes on the canvas, with an export to JSON, XFDF and PDF annotations.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::args::{number, opt_number, opt_rgb};
use super::geom::IRect;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::params::{ParamSpec, Params, Unit};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Note {
    pub id: u32,
    pub x: f64,
    pub y: f64,
    /// The name that the user gives. The program never fills it from the system.
    pub author: String,
    pub text: String,
    pub color: [u8; 3],
    pub open: bool,
}

impl Default for Note {
    fn default() -> Self {
        Self { id: 0, x: 0.0, y: 0.0, author: String::new(), text: String::new(), color: [255, 230, 80], open: false }
    }
}

const MAX_NOTES: usize = 10_000;
const MAX_TEXT: usize = 100_000;

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "note.add",
        label: "Add Note…",
        menu: "Image",
        shortcut: None,
        description: "Add a note with a text, an author name, a position and a color",
    },
    CommandSpec {
        id: "note.edit",
        label: "Edit Note…",
        menu: "Image",
        shortcut: None,
        description: "Change the text, author, position, color or open state of a note",
    },
    CommandSpec { id: "note.delete", label: "Delete Note", menu: "Image", shortcut: None, description: "Delete one note, or all notes" },
    CommandSpec { id: "note.list", label: "List Notes", menu: "Image", shortcut: None, description: "Show all notes" },
    CommandSpec {
        id: "note.export",
        label: "Export Notes…",
        menu: "File",
        shortcut: None,
        description: "Write the notes to a JSON file or to an XFDF file with PDF annotations",
    },
    CommandSpec { id: "note.import", label: "Import Notes…", menu: "File", shortcut: None, description: "Add the notes of a JSON file" },
];

const X: ParamSpec = ParamSpec::text("x", "X (empty = center)", "");
const Y: ParamSpec = ParamSpec::text("y", "Y (empty = center)", "");
const TEXT: ParamSpec = ParamSpec::text("text", "Text", "");
const AUTHOR: ParamSpec = ParamSpec::text("author", "Author", "");
const COLOR: ParamSpec = ParamSpec::color("color", "Color", [255, 230, 80]);
const FORMATS: &[&str] = &["json", "xfdf"];

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "note.add" => {
            static P: [ParamSpec; 6] = [TEXT, AUTHOR, X, Y, COLOR, ParamSpec::bool("open", "Open", false)];
            &P
        }
        "note.edit" => {
            static P: [ParamSpec; 7] = [
                ParamSpec::int("id", "Note id", Unit::None, 1, i32::MAX, 1),
                TEXT,
                AUTHOR,
                ParamSpec::float("x", "X", Unit::Pixels, -1e6, 1e6, 0.0),
                ParamSpec::float("y", "Y", Unit::Pixels, -1e6, 1e6, 0.0),
                COLOR,
                ParamSpec::bool("open", "Open", false),
            ];
            &P
        }
        "note.delete" => {
            static P: [ParamSpec; 2] =
                [ParamSpec::int("id", "Note id", Unit::None, 0, i32::MAX, 0), ParamSpec::bool("all", "Delete all notes", false)];
            &P
        }
        "note.export" => {
            static P: [ParamSpec; 2] = [
                ParamSpec::file("path", "File", &["json", "xfdf"], true),
                ParamSpec::choice("format", "Format (empty = from the file name)", FORMATS, 0),
            ];
            &P
        }
        "note.import" => {
            static P: [ParamSpec; 1] = [ParamSpec::file("path", "File", &["json"], false)];
            &P
        }
        _ => &[],
    }
}

pub fn run(session: &mut StudioSession, id: &str, p: Params) -> Option<Result<Value, String>> {
    Some(match id {
        "note.add" => add(session, p),
        "note.edit" => edit(session, p),
        "note.delete" => delete(session, p),
        "note.list" => {
            let notes = &session.v5.layout.content.notes;
            Ok(json!({"ok": true, "count": notes.len(), "notes": notes}))
        }
        "note.export" => export(session, p),
        "note.import" => import(session, p),
        _ => return None,
    })
}

fn read_text(p: Params, key: &str, limit: usize) -> Result<Option<String>, String> {
    let text = p.str(key)?;
    if text.is_some_and(|t| t.chars().count() > limit) {
        return Err(format!("`{key}` must have at most {limit} characters"));
    }
    Ok(text.map(str::to_string))
}

/// Adds notes with new ids and returns the ids. The caller has added the undo step.
fn insert(session: &mut StudioSession, notes: Vec<Note>) -> Vec<u32> {
    let content = &mut session.v5.layout.content;
    let top = content.notes.iter().map(|n| n.id).max().unwrap_or(0).saturating_add(1);
    let mut next = content.next_note_id.max(top);
    let mut ids = Vec::new();
    for n in notes {
        ids.push(next);
        content.notes.push(Note { id: next, ..n });
        next = next.saturating_add(1);
    }
    content.next_note_id = next;
    ids
}

fn add(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    if session.v5.layout.content.notes.len() >= MAX_NOTES {
        return Err(format!("A document can have at most {MAX_NOTES} notes"));
    }
    let position = |key: &str, center: f64| -> Result<f64, String> {
        let empty = p.str(key).ok().flatten().is_some_and(|s| s.trim().is_empty());
        Ok(if empty { None } else { opt_number(p, key, -1e6..=1e6)? }.unwrap_or(center))
    };
    let note = Note {
        x: position("x", session.doc.w as f64 / 2.0)?,
        y: position("y", session.doc.h as f64 / 2.0)?,
        text: read_text(p, "text", MAX_TEXT)?.unwrap_or_default(),
        author: read_text(p, "author", 255)?.unwrap_or_default(),
        color: opt_rgb(p, "color")?.unwrap_or(Note::default().color),
        open: p.bool("open", false)?,
        ..Note::default()
    };
    session.push_history("Add Note");
    let id = insert(session, vec![note])[0];
    let notes = &session.v5.layout.content.notes;
    Ok(json!({"ok": true, "id": id, "note": notes.last(), "count": notes.len()}))
}

fn edit(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let id = p.u32("id", 0, 0..=i32::MAX as u32)?;
    if id == 0 {
        return Err("Missing `id`: the note to change".into());
    }
    let notes = &session.v5.layout.content.notes;
    let i = notes.iter().position(|n| n.id == id).ok_or_else(|| format!("There is no note with the id {id}"))?;
    let old = notes[i].clone();
    let new = Note {
        id,
        x: number(p, "x", old.x, -1e6..=1e6)?,
        y: number(p, "y", old.y, -1e6..=1e6)?,
        text: read_text(p, "text", MAX_TEXT)?.unwrap_or_else(|| old.text.clone()),
        author: read_text(p, "author", 255)?.unwrap_or_else(|| old.author.clone()),
        color: opt_rgb(p, "color")?.unwrap_or(old.color),
        open: p.bool("open", old.open)?,
    };
    if new != old {
        session.push_history("Edit Note");
        session.v5.layout.content.notes[i] = new.clone();
    }
    Ok(json!({"ok": true, "id": id, "note": new}))
}

fn delete(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let all = p.bool("all", false)?;
    let id = p.u32("id", 0, 0..=i32::MAX as u32)?;
    let notes = &session.v5.layout.content.notes;
    if !all && id == 0 {
        return Err("Missing `id`: the note to delete, or use `all`".into());
    }
    if !all && !notes.iter().any(|n| n.id == id) {
        return Err(format!("There is no note with the id {id}"));
    }
    let before = notes.len();
    if before > 0 {
        session.push_history("Delete Note");
        session.v5.layout.content.notes.retain(|n| !all && n.id != id);
    }
    let count = session.v5.layout.content.notes.len();
    Ok(json!({"ok": true, "removed": before - count, "count": count}))
}

fn xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push('\t'),
            // XML 1.0 has no other control characters.
            c if (c as u32) < 32 || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
            c => out.push(c),
        }
    }
    out
}

/// The size of a note symbol on a page in points.
const ICON: f64 = 20.0;

/// The rectangle of a note on a page. The origin of a PDF page is the bottom left corner.
fn page_rect(n: &Note, area: IRect, ppi: u32) -> [f64; 4] {
    let k = 72.0 / ppi.max(1) as f64;
    let (x, top) = ((n.x - area.x as f64) * k, (area.y as f64 + area.h as f64 - n.y) * k);
    [x, top - ICON, x + ICON, top].map(|v| (v * 1000.0).round() / 1000.0)
}

/// The notes as an XFDF file (ISO 19444-1), which adds annotations to a PDF page.
pub fn xfdf(notes: &[Note], canvas: IRect, ppi: u32) -> String {
    let mut out =
        String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xfdf xmlns=\"http://ns.adobe.com/xfdf/\" xml:space=\"preserve\">\n<annots>\n");
    for n in notes {
        let [x0, y0, x1, y1] = page_rect(n, canvas, ppi);
        let [r, g, b] = n.color;
        out.push_str(&format!(
            "<text page=\"0\" name=\"note-{}\" rect=\"{x0},{y0},{x1},{y1}\" color=\"#{r:02X}{g:02X}{b:02X}\" title=\"{}\" icon=\"Note\"><contents>{}</contents></text>\n",
            n.id, xml(&n.author), xml(&n.text)
        ));
    }
    out.push_str("</annots>\n</xfdf>\n");
    out
}

/// A PDF text string with all characters: UTF-16 with a byte order mark, as hexadecimal digits.
fn pdf_text(s: &str) -> String {
    let digits: String = s.encode_utf16().map(|u| format!("{u:04X}")).collect();
    format!("<FEFF{digits}>")
}

/// The annotation dictionaries of the notes inside `area`, for the `/Annots` list of a page
/// that shows this area with 72 points for each inch.
pub fn pdf_annotations(notes: &[Note], area: IRect, ppi: u32) -> Vec<String> {
    let inside = notes.iter().filter(|n| area.contains_point(n.x, n.y));
    inside
        .map(|n| {
            let [x0, y0, x1, y1] = page_rect(n, area, ppi);
            let c = n.color.map(|v| (v as f64 / 255.0 * 1000.0).round() / 1000.0);
            format!(
                "<< /Type /Annot /Subtype /Text /Rect [{x0} {y0} {x1} {y1}] /Contents {} /T {} /C [{} {} {}] /Name /Note /Open {} /F 4 >>",
                pdf_text(&n.text),
                pdf_text(&n.author),
                c[0],
                c[1],
                c[2],
                n.open
            )
        })
        .collect()
}

fn export(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let notes = &session.v5.layout.content.notes;
    if notes.is_empty() {
        return Err("The document has no notes".into());
    }
    let path = p.str("path")?.map(str::trim).filter(|s| !s.is_empty());
    let from_name = path.is_some_and(|p| p.to_lowercase().ends_with(".xfdf")) as usize;
    let format = FORMATS[super::args::choice(p, "format", FORMATS, from_name)?];
    let doc = &session.doc;
    let text = if format == "xfdf" {
        xfdf(notes, IRect::canvas(doc), doc.ppi)
    } else {
        let file = json!({"version": 1, "width": doc.w, "height": doc.h, "ppi": doc.ppi, "notes": notes});
        serde_json::to_string_pretty(&file).map_err(|e| format!("Cannot write the notes: {e}"))?
    };
    let path = path.map_or_else(|| session.io.default_output(&format!("notes.{format}")), std::path::PathBuf::from);
    let count = notes.len();
    let written = session.io.write(&path, text.as_bytes())?;
    Ok(json!({"ok": true, "path": written.display().to_string(), "format": format, "notes": count, "bytes": text.len()}))
}

/// Notes from a file can have wrong values. This function keeps only usable values.
pub fn clean(n: Note) -> Option<Note> {
    let good = |v: f64| v.is_finite() && v.abs() <= 1e6;
    (good(n.x) && good(n.y)).then(|| Note { text: n.text.chars().take(MAX_TEXT).collect(), author: n.author.chars().take(255).collect(), ..n })
}

fn import(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let bytes = session.io.read(p.required_str("path")?)?;
    let file: Value = serde_json::from_slice(&bytes).map_err(|e| format!("The file is not a JSON file with notes: {e}"))?;
    let list = file.get("notes").unwrap_or(&file).as_array().ok_or("The file has no list of notes")?;
    let mut notes = Vec::new();
    for (i, v) in list.iter().enumerate() {
        let note: Note = serde_json::from_value(v.clone()).map_err(|e| format!("Note {} is damaged: {e}", i + 1))?;
        notes.push(clean(note).ok_or_else(|| format!("Note {} has a position out of range", i + 1))?);
    }
    if notes.is_empty() {
        return Err("The file has no notes".into());
    }
    if session.v5.layout.content.notes.len() + notes.len() > MAX_NOTES {
        return Err(format!("A document can have at most {MAX_NOTES} notes"));
    }
    session.push_history("Import Notes");
    let ids = insert(session, notes);
    Ok(json!({"ok": true, "added": ids.len(), "ids": ids, "count": session.v5.layout.content.notes.len()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::layout::testkit::*;

    #[test]
    fn notes_change_and_undo() {
        let mut s = session(200, 100);
        let r = run_ok(&mut s, "note.add", json!({"text": "Grüße\n„ok“", "author": "Ana", "x": 10.5, "y": 20}));
        assert_eq!((r["id"].as_u64(), r["note"]["x"].as_f64()), (Some(1), Some(10.5)));
        assert_eq!(run_ok(&mut s, "note.add", json!({}))["note"]["x"], 100.0);
        run_ok(&mut s, "note.edit", json!({"id": 1, "color": [1, 2, 3], "x": 5}));
        let n = &s.v5.layout.content.notes[0];
        assert_eq!((n.x, n.y, n.color, n.author.as_str()), (5.0, 20.0, [1, 2, 3], "Ana"));
        assert_eq!(run_ok(&mut s, "note.delete", json!({"id": 1}))["count"], 1);
        assert_eq!(run_ok(&mut s, "note.add", json!({}))["id"], 3, "an id is used only one time");
        undo(&mut s);
        undo(&mut s);
        assert_eq!(s.v5.layout.content.notes.len(), 2);
        assert_eq!(run_ok(&mut s, "note.delete", json!({"all": true}))["removed"], 2);
        assert!(run_err(&mut s, "note.edit", json!({"id": 9, "text": "x"})).contains("no note"));
        assert!(run_err(&mut s, "note.edit", json!({})).contains("Missing `id`"));
        assert!(run_err(&mut s, "note.delete", json!({})).contains("Missing `id`"));
        assert!(run_err(&mut s, "note.export", json!({})).contains("no notes"));
        assert!(run_err(&mut s, "note.add", json!({"x": 1e9})).contains('x'));
        assert!(run_err(&mut s, "note.add", json!({"text": 5})).contains("text"));
    }

    #[test]
    fn exports_have_the_position_on_the_page() {
        let note = Note { id: 4, x: 100.0, y: 50.0, author: "A & \"B\"".into(), text: "<ü>\n2".into(), ..Note::default() };
        // 144 ppi: 100 px are 50 points. The page has a height of 100 points.
        let x = xfdf(std::slice::from_ref(&note), IRect::new(0, 0, 400, 200), 144);
        assert!(x.contains("rect=\"50,55,70,75\"") && x.contains("color=\"#FFE650\""), "{x}");
        assert!(x.contains("title=\"A &amp; &quot;B&quot;\"") && x.contains("<contents>&lt;ü&gt;&#10;2</contents>"));
        let a = pdf_annotations(&[note.clone()], IRect::new(80, 40, 100, 100), 72);
        assert!(a[0].contains("/Rect [20 70 40 90]") && a[0].contains("/Contents <FEFF003C00FC003E000A0032>"), "{a:?}");
        assert!(pdf_annotations(&[note], IRect::new(0, 0, 50, 50), 72).is_empty());
    }

    #[test]
    fn a_json_file_brings_the_notes_back() {
        let mut s = session(200, 100);
        run_ok(&mut s, "note.add", json!({"text": "日本語", "author": "Б", "color": "#102030"}));
        let path = std::env::temp_dir().join(format!("rattlecraft-notes-{}.json", std::process::id()));
        let name = path.to_string_lossy().to_string();
        run_ok(&mut s, "note.export", json!({"path": name}));
        run_ok(&mut s, "note.import", json!({"path": name}));
        let n = &s.v5.layout.content.notes;
        assert_eq!((n.len(), n[1].id, &n[1].text, n[1].color), (2, 2, &n[0].text, [16, 32, 48]));
        for (data, text) in
            [("", "not a JSON"), ("{}", "no list"), ("[]", "no notes"), ("[{\"x\": \"a\"}]", "Note 1"), ("[{\"x\": 1e300}]", "out of range")]
        {
            std::fs::write(&path, data).unwrap();
            let e = run_err(&mut s, "note.import", json!({"path": name}));
            assert!(e.contains(text), "{e}");
        }
        std::fs::remove_file(&path).unwrap();
        assert!(run_err(&mut s, "note.import", json!({})).contains("path"));
    }
}
