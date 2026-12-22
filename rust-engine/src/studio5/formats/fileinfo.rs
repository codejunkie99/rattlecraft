//! The File Info command and the connection of the metadata to file open and save.

use std::sync::Arc;

use serde_json::{Value, json};

use super::metadata::{Info, Metadata, file_resolution, orient, with_resolution};
use crate::rt_core::color::Rgba8;
use crate::rt_core::doc::Document;
use crate::rt_core::raster::Surface;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::SaveRequest;
use crate::studio5::deep::DeepBuffer;
use crate::studio5::params::{ParamSpec, Params, Unit};

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "file.fileInfo",
        label: "File Info…",
        menu: "File",
        shortcut: None,
        description: "Show or change title, author, copyright, description, keywords and rating",
    },
    CommandSpec {
        id: "file.metadata.remove",
        label: "Remove Metadata…",
        menu: "File",
        shortcut: None,
        description: "Remove all metadata, or only the position or the camera data",
    },
];

const WHAT: &[&str] = &["all", "gps", "camera"];

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "file.fileInfo" => {
            const {
                &[
                    ParamSpec::text("title", "Title", ""),
                    ParamSpec::text("author", "Author (; between names)", ""),
                    ParamSpec::text("copyright", "Copyright", ""),
                    ParamSpec::text("description", "Description", ""),
                    ParamSpec::text("keywords", "Keywords (, between words)", ""),
                    ParamSpec::int("rating", "Rating", Unit::None, -1, 5, 0),
                ]
            }
        }
        "file.metadata.remove" => const { &[ParamSpec::choice("what", "Remove", WHAT, 0)] },
        _ => &[],
    }
}

/// The metadata of the document as JSON.
fn describe(session: &StudioSession) -> Value {
    let m = &session.v5.formats.metadata;
    let camera: serde_json::Map<String, Value> = m.exif.camera().into_iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
    let mut out = json!(m.info());
    out["ok"] = json!(true);
    out["camera"] = Value::Object(camera);
    out["gps"] = m.exif.position().map_or(Value::Null, |(lat, lon, height)| json!({"latitude": lat, "longitude": lon, "height": height}));
    out["resolution"] = json!(session.doc.ppi);
    out["blocks"] = json!({"exif": !m.exif.is_empty(), "xmp": m.xmp.is_some(), "iptc": !m.iptc.is_empty()});
    out
}

pub fn dispatch(session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
    let p = Params(params);
    match id {
        "file.fileInfo" => {
            let old = session.v5.formats.metadata.info();
            let text = |key: &str, old: &str| -> Result<String, String> { Ok(p.str(key)?.unwrap_or(old).trim().to_string()) };
            let keywords: Vec<String> = match params.get("keywords") {
                None | Some(Value::Null) => old.keywords.clone(),
                Some(Value::String(s)) => s.split(',').map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).collect(),
                Some(Value::Array(a)) => {
                    let words: Option<Vec<String>> = a.iter().map(|k| k.as_str().map(|k| k.trim().to_string())).collect();
                    words.ok_or("The parameter `keywords` must hold only text")?.into_iter().filter(|k| !k.is_empty()).collect()
                }
                Some(_) => return Err("The parameter `keywords` must be text or a list".into()),
            };
            let new = Info {
                title: text("title", &old.title)?,
                author: text("author", &old.author)?,
                copyright: text("copyright", &old.copyright)?,
                description: text("description", &old.description)?,
                keywords,
                rating: p.i32("rating", old.rating, -1..=5)?,
            };
            if new != old {
                let mut m = (*session.v5.formats.metadata).clone();
                m.set_info(&new);
                session.v5.formats.metadata = Arc::new(m);
                session.dirty = true;
            }
            Ok(describe(session))
        }
        "file.metadata.remove" => {
            let what = p.str_or("what", WHAT[0])?;
            let mut m = (*session.v5.formats.metadata).clone();
            match what {
                "all" => m = Metadata::default(),
                "gps" => m.remove_gps(),
                "camera" => {
                    m.exif.photo.clear();
                    m.exif.interop.clear();
                    m.exif.image.retain(|e| !matches!(e.tag, 0x010F | 0x0110 | 0x0131 | 0x0132 | 0x013C));
                }
                _ => return Err(format!("`what` must be one of: {}", WHAT.join(", "))),
            }
            if m != *session.v5.formats.metadata {
                session.v5.formats.metadata = Arc::new(m);
                session.dirty = true;
            }
            Ok(describe(session))
        }
        _ => Err(format!("Unknown command: {id}")),
    }
}

/// Reads the metadata of a file that is open now, and turns the picture upright.
pub fn after_open(session: &mut StudioSession, name: &str, bytes: &[u8]) {
    // The PSD reader takes the metadata and the resolution from the resources of the file. A project file has its own block
    // for them.
    if bytes.starts_with(b"8BPS") || bytes.starts_with(crate::studio5::project::container::BASE_MAGIC) {
        return;
    }
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    // Raw camera files have the structure of a TIFF file, but the raw reader owns them.
    let is_tiff = bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*");
    if is_tiff && ext != "tif" && ext != "tiff" {
        return;
    }
    let mut m = Metadata::read(bytes);
    let ppi = file_resolution(bytes).or_else(|| m.exif.resolution()).filter(|v| (1.0..=30_000.0).contains(v));
    if let Some(v) = ppi {
        session.doc.ppi = v.round() as u32;
    }
    let o = m.exif.orientation();
    if (2..=8).contains(&o) {
        if turn(session, o) {
            m.exif.set_upright();
        } else {
            session.v5.formats.open_notes.push(format!("The picture has the EXIF orientation {o}, which is not applied"));
        }
    }
    session.v5.formats.metadata = Arc::new(m);
}

/// Applies an EXIF orientation to a document with one flat layer.
fn turn(session: &mut StudioSession, o: u16) -> bool {
    let (w, h) = (session.doc.w, session.doc.h);
    let [layer] = session.doc.layers.as_mut_slice() else { return false };
    if (layer.pixels.w, layer.pixels.h) != (w, h) {
        return false;
    }
    let id = layer.id;
    let (data, nw, nh) = orient(&layer.pixels.data, w, h, 4, o);
    layer.pixels = Surface { w: nw, h: nh, fmt: layer.pixels.fmt, data };
    let blank = Document::new(nw, nh, Rgba8::transparent());
    session.doc.selection = blank.selection;
    session.doc.has_selection = false;
    (session.doc.w, session.doc.h) = (nw, nh);
    if let Some(b) = session.v5.deep.layers.get_mut(&id) {
        if (b.w, b.h) == (w, h) {
            let (rgba, bw, bh) = orient(b.rgba.as_slice(), w, h, 4, o);
            *b = DeepBuffer { w: bw, h: bh, rgba: Arc::new(rgba) };
        }
    }
    // These values depend on the size of the document.
    session.web_slices = crate::studio_pro3::default_web_slices(nw, nh);
    session.timeline = crate::studio_pro4::TimelineState::from_doc(&session.doc);
    session.art_history_snap = session.composite_output();
    true
}

/// Adds the metadata to a file. The save parameters `metadata` (`all`, `copyright` or
/// `none`) and `removeGps` select the content.
pub fn after_encode(session: &StudioSession, request: &SaveRequest, bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    if !matches!(request.ext, "jpg" | "jpeg" | "png" | "webp" | "tif" | "tiff") {
        return Ok(bytes);
    }
    let p = Params(request.params);
    let all = &session.v5.formats.metadata;
    let mut m = match p.str_or("metadata", "all")? {
        "all" => (**all).clone(),
        "copyright" => {
            let i = all.info();
            let mut m = Metadata::default();
            m.set_info(&Info { author: i.author, copyright: i.copyright, ..Info::default() });
            m
        }
        "none" => Metadata::default(),
        _ => return Err("`metadata` must be one of: all, copyright, none".into()),
    };
    if p.bool("removeGps", false)? {
        m.remove_gps();
    }
    let doc = &session.doc;
    if m.is_empty() && doc.ppi == 72 {
        return Ok(bytes);
    }
    let size = |v: u32| (v as u64 * request.scale_pct.max(1) as u64 / 100).clamp(1, 1 << 30) as u32;
    m.set_picture(size(doc.w), size(doc.h), doc.ppi);
    m.embed(with_resolution(bytes, doc.ppi))
}

#[cfg(test)]
mod tests {
    use super::super::metadata::{Entry, Exif, read_iptc, write_iptc};
    use super::*;

    fn session() -> StudioSession {
        let mut s = StudioSession::new_blank("t", 6, 4, Rgba8::white());
        let i = s.active_layer_idx();
        for y in 0..4 {
            for x in 0..6 {
                s.doc.layers[i].pixels.set_pixel(x, y, Rgba8::new((x * 40) as u8, (y * 60) as u8, 7, 255));
            }
        }
        s
    }

    fn rational(tag: u16, v: &[(u32, u32)]) -> Entry {
        let data = v.iter().flat_map(|(n, d)| [n.to_be_bytes(), d.to_be_bytes()].concat()).collect();
        Entry { tag, kind: 5, count: v.len() as u32, data }
    }

    fn ascii(tag: u16, s: &str) -> Entry {
        let mut data = s.as_bytes().to_vec();
        data.push(0);
        Entry { tag, kind: 2, count: data.len() as u32, data }
    }

    fn camera() -> Exif {
        Exif {
            image: vec![ascii(0x010F, "Maker"), ascii(0x0110, "Model X")],
            photo: vec![rational(0x829A, &[(1, 250)]), Entry { tag: 0x8827, kind: 3, count: 1, data: vec![0, 200] }],
            gps: vec![ascii(1, "S"), rational(2, &[(33, 1), (30, 1), (36, 1)]), ascii(3, "E"), rational(4, &[(151, 1), (0, 1), (0, 1)])],
            interop: Vec::new(),
        }
    }

    #[test]
    fn a_project_file_keeps_the_metadata() {
        let mut s = session();
        s.doc.ppi = 240;
        s.v5.formats.metadata = Arc::new(Metadata { exif: camera(), ..Metadata::default() });
        s.dispatch("file.fileInfo", &json!({"title": "Title", "copyright": "\u{a9} 2026"})).unwrap();
        let bytes = s.encode_document(&SaveRequest { ext: "rcraft", quality: 95, scale_pct: 100, params: &json!({}) }).unwrap();
        let mut t = StudioSession::new_blank("t", 1, 1, Rgba8::white());
        t.open_bytes("a.rcraft", &bytes, None).unwrap();
        assert_eq!(*t.v5.formats.metadata, *s.v5.formats.metadata);
        assert_eq!((t.v5.formats.metadata.info().title, t.doc.ppi), ("Title".to_string(), 240));
    }

    #[test]
    fn metadata_survives_save_and_open_in_each_format() {
        let mut s = session();
        s.doc.ppi = 300;
        s.v5.formats.metadata = Arc::new(Metadata { exif: camera(), ..Metadata::default() });
        let q = json!({"title": "A <b> & \"c\" \u{1F4F7}", "author": "Ann; Bo", "copyright": "\u{a9} 2026", "description": "Line", "keywords": "sea, <sun>", "rating": 4});
        let info = s.dispatch("file.fileInfo", &q).unwrap();
        assert_eq!(info["keywords"], json!(["sea", "<sun>"]));
        assert_eq!(info["camera"]["exposureTime"], "1/250 s");
        assert!((info["gps"]["latitude"].as_f64().unwrap() + 33.51).abs() < 1e-9);
        let want = s.v5.formats.metadata.info();
        for ext in ["jpg", "png", "webp", "tiff"] {
            let save = |params: &Value| s.encode_document(&SaveRequest { ext, quality: 95, scale_pct: 100, params }).unwrap();
            let bytes = save(&json!({}));
            let img = image::load_from_memory(&bytes).unwrap();
            assert_eq!((img.width(), img.height()), (6, 4), "{ext}");
            let m = Metadata::read(&bytes);
            assert_eq!(m.info(), want, "{ext}");
            assert!(m.exif.position().is_some(), "{ext}");
            let mut t = StudioSession::new_blank("t", 1, 1, Rgba8::white());
            t.open_bytes(&format!("a.{ext}"), &bytes, None).unwrap();
            assert_eq!((t.v5.formats.metadata.info(), t.doc.ppi), (want.clone(), 300), "{ext}");
            assert!(Metadata::read(&save(&json!({"removeGps": true}))).exif.position().is_none());
            let only = Metadata::read(&save(&json!({"metadata": "copyright"})));
            assert_eq!((only.info().copyright, only.info().title), (want.copyright.clone(), String::new()));
            assert!(only.exif.camera().is_empty());
            assert!(Metadata::read(&save(&json!({"metadata": "none"}))).is_empty());
            for n in 0..bytes.len() {
                let _ = Metadata::read(&bytes[..n]);
            }
        }
        s.dispatch("file.metadata.remove", &json!({"what": "gps"})).unwrap();
        assert!(s.v5.formats.metadata.exif.position().is_none() && !s.v5.formats.metadata.exif.camera().is_empty());
        s.dispatch("file.metadata.remove", &json!({})).unwrap();
        assert!(s.v5.formats.metadata.is_empty());
        assert!(s.dispatch("file.metadata.remove", &json!({"what": "x"})).is_err());
        assert!(s.dispatch("file.fileInfo", &json!({"rating": 9})).is_err());
    }

    #[test]
    fn the_orientation_makes_the_picture_upright() {
        let s = session();
        let plain = s.encode_document(&SaveRequest { ext: "png", quality: 90, scale_pct: 100, params: &json!({}) }).unwrap();
        let old = s.doc.layers[s.active_layer_idx()].pixels.clone();
        // For each orientation: the size, and the source pixel of the upper left corner.
        for (o, size, corner) in [
            (1u8, (6, 4), (0, 0)),
            (2, (6, 4), (5, 0)),
            (3, (6, 4), (5, 3)),
            (4, (6, 4), (0, 3)),
            (5, (4, 6), (0, 0)),
            (6, (4, 6), (0, 3)),
            (7, (4, 6), (5, 3)),
            (8, (4, 6), (5, 0)),
        ] {
            let exif = Exif { image: vec![ascii(0x010F, "Maker"), Entry { tag: 0x0112, kind: 3, count: 1, data: vec![0, o] }], ..Exif::default() };
            let bytes = Metadata { exif, ..Metadata::default() }.embed(plain.clone()).unwrap();
            let mut t = StudioSession::new_blank("t", 1, 1, Rgba8::white());
            t.open_bytes("a.png", &bytes, None).unwrap();
            assert_eq!((t.doc.w, t.doc.h), size, "{o}");
            assert_eq!(t.doc.layers[0].pixels.get_pixel(0, 0), old.get_pixel(corner.0, corner.1), "{o}");
            assert_eq!(t.v5.formats.metadata.exif.orientation(), 1);
        }
    }

    #[test]
    fn damaged_blocks_do_not_stop_the_reader() {
        let exif = camera().to_bytes();
        assert_eq!(Exif::parse(&exif).unwrap(), camera());
        for n in 0..exif.len() {
            let _ = Exif::parse(&exif[..n]);
        }
        for i in 0..exif.len() {
            for v in [0u8, 0x7F, 0xFF] {
                let mut b = exif.clone();
                b[i] = v;
                if let Some(e) = Exif::parse(&b) {
                    let _ = (e.position(), e.camera(), e.resolution(), e.orientation());
                }
            }
        }
        let sets = vec![(2u8, 5u8, b"t".to_vec()), (2, 120, vec![b'x'; 40_000])];
        let bytes = write_iptc(&sets);
        assert_eq!(read_iptc(&bytes), sets);
        assert_eq!(read_iptc(&[0x1C, 2, 5, 0xFF, 0xFF, 1]), Vec::new());
    }
}
