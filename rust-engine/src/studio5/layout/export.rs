//! The export of artboards to image files and PDF files.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::ZlibEncoder;
use serde_json::{Value, json};

use super::args::{choice, opt_ids, opt_rgb, plain};
use super::artboards::{Artboard, live, render_with};
use super::geom::Tree;
use super::notes;
use crate::rt_core::color::Rgba8;
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::SaveRequest;
use crate::studio5::params::{ParamSpec, Params, Unit};

const FORMATS: &[&str] = &["png", "jpg", "webp", "pdf"];
const MAX_SCALES: usize = 16;

pub const COMMANDS: &[CommandSpec] = &[CommandSpec {
    id: "file.export.artboards",
    label: "Export Artboards…",
    menu: "File",
    shortcut: None,
    description: "Write each artboard to its own PNG, JPEG, WebP or PDF file. The name pattern can have {name}, {index}, {id}, {width}, {height}, {scale} and {suffix}.",
}];

pub fn params(id: &str) -> &'static [ParamSpec] {
    if id != "file.export.artboards" {
        return &[];
    }
    static P: [ParamSpec; 9] = [
        ParamSpec::text("dir", "Folder (empty = output folder)", ""),
        ParamSpec::choice("format", "Format", FORMATS, 0),
        ParamSpec::text("scales", "Scales, for example 1, 2, 3", "1"),
        ParamSpec::int("quality", "Quality (JPEG)", Unit::Percent, 1, 100, 90),
        ParamSpec::text("pattern", "File name", "{name}{suffix}"),
        ParamSpec::text("ids", "Artboard ids (empty = all)", ""),
        ParamSpec::bool("includeBackground", "Include the background", true),
        ParamSpec::color("matte", "Color below transparent parts (JPEG)", [255, 255, 255]),
        ParamSpec::bool("notes", "Include the notes (PDF)", false),
    ];
    &P
}

pub fn run(session: &mut StudioSession, id: &str, p: Params) -> Option<Result<Value, String>> {
    (id == "file.export.artboards").then(|| export(session, p))
}

/// Makes a text safe for a file name on all common systems.
pub fn safe_name(s: &str) -> String {
    let bad = |c: char| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
    let name: String = s.chars().map(|c| if bad(c) { '_' } else { c }).take(120).collect();
    let name = name.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let stem = name.split('.').next().unwrap_or("").to_uppercase();
    let number = |prefix: &str| stem.strip_prefix(prefix).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
    // Windows does not permit these names, also with an extension.
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || number("COM") || number("LPT");
    match name {
        "" => "artboard".into(),
        n if device => format!("_{n}"),
        n => n.into(),
    }
}

fn read_scales(p: Params) -> Result<Vec<f64>, String> {
    let bad = || format!("`scales` must have 1 to {MAX_SCALES} numbers from 0.01 to 16, for example \"1, 2\"");
    let list: Vec<f64> = match p.get("scales") {
        None | Some(Value::Null) => vec![1.0],
        Some(Value::Number(n)) => vec![n.as_f64().ok_or_else(bad)?],
        Some(Value::Array(a)) => a.iter().map(Value::as_f64).collect::<Option<_>>().ok_or_else(bad)?,
        Some(Value::String(s)) => {
            let part = |t: &str| t.trim().trim_end_matches(['x', 'X']).trim().parse::<f64>().ok();
            s.split(',').map(part).collect::<Option<_>>().ok_or_else(bad)?
        }
        Some(_) => return Err(bad()),
    };
    if list.is_empty() || list.len() > MAX_SCALES || list.iter().any(|s| !(0.01..=16.0).contains(s)) {
        return Err(bad());
    }
    Ok(list)
}

fn file_name(pattern: &str, name: &str, index: usize, a: &Artboard, scale: f64) -> String {
    let s = plain(scale, 3);
    let suffix = if scale == 1.0 { String::new() } else { format!("@{s}x") };
    let size = |v: u32| (v as f64 * scale).round().max(1.0).to_string();
    // The name is the last one, so that text like "{id}" in a layer name stays as it is.
    let text = pattern
        .replace("{index}", &index.to_string())
        .replace("{id}", &a.layer_id.to_string())
        .replace("{width}", &size(a.rect.w))
        .replace("{height}", &size(a.rect.h))
        .replace("{scale}", &s)
        .replace("{suffix}", &suffix)
        .replace("{name}", name);
    safe_name(&text)
}

fn on_matte(image: &mut Surface, matte: [u8; 3]) {
    for px in image.data.chunks_exact_mut(4) {
        let a = px[3] as u32;
        for (c, m) in px.iter_mut().zip(matte) {
            *c = ((*c as u32 * a + m as u32 * (255 - a) + 127) / 255) as u8;
        }
        px[3] = 255;
    }
}

fn export(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let all = live(session, &session.doc);
    if all.is_empty() {
        return Err("The document has no artboard to export".into());
    }
    let ids = opt_ids(p, "ids")?;
    if let Some(id) = ids.iter().flatten().find(|id| !all.iter().any(|a| a.layer_id == **id)) {
        return Err(format!("The document has no artboard with the id {id}"));
    }
    let tree = Tree::new(&session.doc);
    let boards: Vec<(usize, &Artboard)> = all
        .iter()
        .enumerate()
        .filter(|(_, a)| match &ids {
            Some(ids) => ids.contains(&a.layer_id),
            // A hidden artboard is not a part of the visible document.
            None => tree.shown(a.layer_id),
        })
        .collect();
    if boards.is_empty() {
        return Err("All artboards are hidden. Use `ids` to export a hidden artboard.".into());
    }
    let format = FORMATS[choice(p, "format", FORMATS, 0)?];
    let scales = read_scales(p)?;
    let quality = p.u32("quality", 90, 1..=100)? as u8;
    let pattern = p.str("pattern")?.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("{name}{suffix}");
    let background = p.bool("includeBackground", true)?;
    let matte = opt_rgb(p, "matte")?.unwrap_or([255; 3]);
    let with_notes = p.bool("notes", false)?;
    let dir = p.str("dir")?.map(str::trim).filter(|s| !s.is_empty());
    let mut used: HashSet<String> = HashSet::new();
    let mut files: Vec<Value> = Vec::new();
    for (i, a) in boards {
        for &scale in &scales {
            let mut image = render_with(session, a.layer_id, scale, background)?;
            let base = file_name(pattern, &tree.name(a.layer_id), i + 1, a, scale);
            // Some systems do not see a difference between upper and lower case.
            let mut name = format!("{base}.{format}");
            let mut n = 2;
            while !used.insert(name.to_lowercase()) {
                name = format!("{base} {n}.{format}");
                n += 1;
            }
            let bytes = if format == "pdf" {
                let notes = if with_notes { notes::pdf_annotations(&session.v5.layout.content.notes, a.rect, session.doc.ppi) } else { Vec::new() };
                let k = 72.0 / session.doc.ppi.max(1) as f64;
                pdf(&image, (a.rect.w as f64 * k, a.rect.h as f64 * k), &notes)?
            } else {
                if format == "jpg" {
                    on_matte(&mut image, matte);
                }
                encode(session, image, format, quality, p)?
            };
            let path = match dir {
                Some(d) => Path::new(d).join(&name),
                None => session.io.default_output(&name),
            };
            let written: PathBuf = session.io.write(&path, &bytes).map_err(|e| match files.len() {
                0 => e,
                n => format!("{e} ({n} files are complete)"),
            })?;
            let size = |v: u32| (v as f64 * scale).round().max(1.0) as u32;
            files.push(json!({
                "path": written.display().to_string(), "artboard": a.layer_id, "scale": scale, "width": size(a.rect.w),
                "height": size(a.rect.h), "bytes": bytes.len(),
            }));
        }
    }
    Ok(json!({"ok": true, "count": files.len(), "format": format, "files": files}))
}

/// Encodes an image with the encoders of the session, so that all exports have the same options.
fn encode(session: &StudioSession, image: Surface, ext: &str, quality: u8, p: Params) -> Result<Vec<u8>, String> {
    let mut flat = StudioSession::new_blank("artboard", 1, 1, Rgba8::transparent());
    (flat.doc.w, flat.doc.h, flat.doc.ppi) = (image.w, image.h, session.doc.ppi);
    flat.doc.selection = crate::rt_core::raster::Mask8::new(image.w, image.h, 0);
    let layer = flat.doc.layers.first_mut().ok_or("Cannot make the image of the artboard")?;
    layer.pixels = image;
    flat.encode_document(&SaveRequest { ext, quality, scale_pct: 100, params: p.0 })
}

fn deflate(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut e = ZlibEncoder::new(Vec::new(), Compression::default());
    e.write_all(data).and_then(|()| e.finish()).map_err(|e| format!("Cannot compress the image: {e}"))
}

/// A PDF file with one page that shows the image. `size` is the size of the page in points.
fn pdf(image: &Surface, size: (f64, f64), annotations: &[String]) -> Result<Vec<u8>, String> {
    let (w, h) = size;
    // PDF 1.7 permits pages from 3 to 14,400 points.
    if !(3.0..=14_400.0).contains(&w) || !(3.0..=14_400.0).contains(&h) {
        return Err(format!("A PDF page must have 3 to 14400 points, but this artboard has {} x {}", plain(w, 2), plain(h, 2)));
    }
    let transparent = image.data.chunks_exact(4).any(|p| p[3] < 255);
    let rgb: Vec<u8> = image.data.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    let (w, h) = (plain(w, 4), plain(h, 4));
    let content = format!("q {w} 0 0 {h} 0 0 cm /Im0 Do Q");
    let picture = |space: &str, extra: &str, length: usize| {
        format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /{space} /BitsPerComponent 8 /Filter /FlateDecode{extra} /Length {length} >>",
            image.w, image.h
        )
    };
    let rgb = deflate(&rgb)?;
    let mask = if transparent { " /SMask 6 0 R" } else { "" };
    let first_note = if transparent { 7 } else { 6 };
    let refs: Vec<String> = (0..annotations.len()).map(|i| format!("{} 0 R", first_note + i)).collect();
    let annots = if refs.is_empty() { String::new() } else { format!(" /Annots [{}]", refs.join(" ")) };
    let mut objects: Vec<(String, Option<Vec<u8>>)> = vec![
        ("<< /Type /Catalog /Pages 2 0 R >>".into(), None),
        ("<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(), None),
        (format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w} {h}] /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R{annots} >>"), None),
        (format!("<< /Length {} >>", content.len()), Some(content.into_bytes())),
        (picture("DeviceRGB", mask, rgb.len()), Some(rgb)),
    ];
    if transparent {
        let alpha = deflate(&image.data.chunks_exact(4).map(|p| p[3]).collect::<Vec<u8>>())?;
        objects.push((picture("DeviceGray", "", alpha.len()), Some(alpha)));
    }
    objects.extend(annotations.iter().map(|a| (a.clone(), None)));
    // The four bytes above 127 tell other programs that this is a binary file.
    let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut places = Vec::new();
    for (i, (dictionary, stream)) in objects.iter().enumerate() {
        places.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{dictionary}\n", i + 1).as_bytes());
        if let Some(data) = stream {
            out.extend_from_slice(b"stream\n");
            out.extend_from_slice(data);
            out.extend_from_slice(b"\nendstream\n");
        }
        out.extend_from_slice(b"endobj\n");
    }
    let start = out.len();
    let n = objects.len() + 1;
    out.extend_from_slice(format!("xref\n0 {n}\n0000000000 65535 f \n").as_bytes());
    for p in places {
        out.extend_from_slice(format!("{p:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {n} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n").as_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::layout::artboards::render_artboard;
    use crate::studio5::layout::geom::IRect;
    use crate::studio5::layout::testkit::*;

    /// Two artboards with the same name in upper and lower case.
    fn sample() -> (StudioSession, Vec<u32>) {
        let mut s = session(100, 80);
        let mut ids = Vec::new();
        for (name, x, background) in [("Home/Größe", 0, "white"), ("home/größe", 50, "transparent")] {
            let r = run_ok(&mut s, "layer.artboard.new", json!({"name": name, "x": x, "width": 40, "height": 60, "background": background}));
            let id = r["id"].as_u64().unwrap() as u32;
            add_box(&mut s, "box", IRect::new(x + 5, 10, 20, 20), id);
            ids.push(id);
        }
        (s, ids)
    }

    fn folder(name: &str) -> PathBuf {
        // A person can set this folder to look at the files with other programs.
        let base = std::env::var_os("RATTLECRAFT_KEEP").map_or_else(std::env::temp_dir, PathBuf::from);
        base.join(format!("rattlecraft-artboards-{name}-{}", std::process::id()))
    }

    fn finish(dir: &Path) {
        if std::env::var_os("RATTLECRAFT_KEEP").is_none() {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn png_and_webp_files_have_the_same_pixels() {
        let (mut s, ids) = sample();
        let dir = folder("lossless");
        for format in ["png", "webp"] {
            let r = run_ok(&mut s, "file.export.artboards", json!({"dir": dir.to_string_lossy(), "format": format, "scales": "1, 2x"}));
            let names: Vec<String> = r["files"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| Path::new(f["path"].as_str().unwrap()).file_name().unwrap().to_string_lossy().to_string())
                .collect();
            let e = format;
            assert_eq!(names, [format!("Home_Größe.{e}"), format!("Home_Größe@2x.{e}"), format!("home_größe 2.{e}"), format!("home_größe@2x 2.{e}")]);
            for (i, f) in r["files"].as_array().unwrap().iter().enumerate() {
                let image = image::load_from_memory(&std::fs::read(f["path"].as_str().unwrap()).unwrap()).unwrap().to_rgba8();
                let want = render_artboard(&s, ids[i / 2], [1.0, 2.0][i % 2]).unwrap();
                assert_eq!((image.width(), image.height()), (want.w, want.h));
                let same = image.as_raw().chunks_exact(4).zip(want.data.chunks_exact(4)).all(|(a, b)| a == b || (a[3] == 0 && b[3] == 0));
                assert!(same, "{format} {i}");
            }
        }
        finish(&dir);
    }

    #[test]
    fn jpeg_uses_the_matte_and_pdf_has_one_page() {
        let (mut s, ids) = sample();
        let dir = folder("jpeg-pdf");
        let r = run_ok(
            &mut s,
            "file.export.artboards",
            json!({"dir": dir.to_string_lossy(), "format": "jpg", "ids": [ids[1]], "matte": [200, 10, 10], "pattern": "{index}-{width}x{height}"}),
        );
        let path = r["files"][0]["path"].as_str().unwrap().to_string();
        assert!(path.ends_with("2-40x60.jpg"), "{path}");
        let px = image::load_from_memory(&std::fs::read(path).unwrap()).unwrap().to_rgb8().get_pixel(2, 55).0;
        assert!(px[0].abs_diff(200) < 6 && px[1].abs_diff(10) < 6, "{px:?}");
        run_ok(&mut s, "note.add", json!({"x": 60, "y": 20, "text": "Größe – ok", "author": "Ana"}));
        let r = run_ok(&mut s, "file.export.artboards", json!({"dir": dir.to_string_lossy(), "format": "pdf", "notes": true}));
        assert_eq!(r["count"], 2);
        for (i, f) in r["files"].as_array().unwrap().iter().enumerate() {
            let data = std::fs::read(f["path"].as_str().unwrap()).unwrap();
            let text = String::from_utf8_lossy(&data);
            assert!(data.starts_with(b"%PDF-1.7") && data.ends_with(b"%%EOF\n"));
            assert_eq!((text.contains("/SMask"), text.contains("/Subtype /Text")), (i == 1, i == 1));
            // Each place in the table is the start of its object.
            let start: usize = text.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
            let table = String::from_utf8(data[start..].to_vec()).unwrap();
            for (n, line) in table.lines().skip(3).take_while(|l| l.ends_with("n ")).enumerate() {
                let at: usize = line[..10].parse().unwrap();
                assert!(data[at..].starts_with(format!("{} 0 obj", n + 1).as_bytes()));
            }
        }
        finish(&dir);
    }

    #[test]
    fn names_are_safe_and_wrong_values_give_errors() {
        for (name, safe) in [
            ("a/b\\c", "a_b_c"),
            ("..", "artboard"),
            ("", "artboard"),
            ("../../x", "_.._x"),
            ("con", "_con"),
            ("COM1.x", "_COM1.x"),
            ("a\u{0}\n", "a__"),
            ("日本", "日本"),
        ] {
            assert_eq!(safe_name(name), safe);
        }
        assert_eq!(safe_name(&"ü".repeat(500)).chars().count(), 120);
        let mut s = session(50, 50);
        assert!(run_err(&mut s, "file.export.artboards", json!({})).contains("no artboard"));
        let (mut s, ids) = sample();
        for (p, text) in [
            (json!({"format": "gif"}), "format"),
            (json!({"scales": "1, x2"}), "scales"),
            (json!({"scales": [0]}), "scales"),
            (json!({"scales": {}}), "scales"),
            (json!({"ids": [99]}), "id 99"),
            (json!({"quality": 0}), "quality"),
        ] {
            let e = run_err(&mut s, "file.export.artboards", p);
            assert!(e.contains(text), "{e}");
        }
        for id in ids {
            let i = s.doc.find_layer_index(id).unwrap();
            s.doc.layers[i].flags.visible = false;
        }
        assert!(run_err(&mut s, "file.export.artboards", json!({})).contains("hidden"));
    }
}
