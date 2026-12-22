//! Smart objects: the blocks `SoLd`, `SoLE` and `PlLd` of a layer, and the files in the blocks
//! `lnk2`, `lnkD`, `lnk3` and `lnkE` of the document. Also the artboard blocks of a group.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;

use super::bytes::{Put, Reader};
use super::model::{Block, Blocks, File, LayerRecord};
use crate::rt_core::doc::Layer;
use crate::session::StudioSession;
use crate::studio5::descriptor::{Descriptor, Item};
use crate::studio5::layout::artboards::{Artboard, Background};
use crate::studio5::layout::geom::IRect;
use crate::studio5::smart::filters::FilterStack;
use crate::studio5::smart::geom::{Quad, WarpMesh, rect_quad};
use crate::studio5::smart::interchange::{PlacedData, PlacedLayer, PlacedSource};
use crate::studio5::smart::source::{SmartSource, SourceData};
use crate::studio5::smart::{SmartObject, State};

const FILES: [&[u8; 4]; 4] = [b"lnk2", b"lnkD", b"lnk3", b"lnkE"];

/// The elements of a block with linked files: the id, the place of the element and its data.
fn elements(data: &[u8]) -> Vec<(String, Range<usize>, &[u8])> {
    let mut r = Reader::new(data);
    let mut out = Vec::new();
    loop {
        let start = r.pos();
        let Some(body) = r.u64().ok().and_then(|n| usize::try_from(n).ok()).and_then(|n| r.take(n).ok()) else { return out };
        // The length does not include the pad bytes.
        let pad = body.len().next_multiple_of(4) - body.len();
        let end = (r.pos() + pad).min(data.len());
        let mut b = Reader::new(body);
        if b.skip(8).is_ok()
            && let Ok(id) = b.pascal(1)
        {
            out.push((String::from_utf8_lossy(id).into_owned(), start..end, body));
        }
        if r.skip(end - r.pos()).is_err() {
            return out;
        }
    }
}

fn read_file(id: &str, body: &[u8]) -> Option<PlacedSource> {
    let mut r = Reader::new(body);
    let kind: [u8; 4] = r.array().ok()?;
    r.skip(4).ok()?;
    r.pascal(1).ok()?;
    let name = r.unicode().ok()?.trim_end_matches('\0').to_string();
    r.skip(8).ok()?;
    let size = usize::try_from(r.u64().ok()?).ok()?;
    if r.u8().ok()? != 0 {
        let (_, n) = Descriptor::parse_versioned(body.get(r.pos()..)?).ok()?;
        r.skip(n).ok()?;
    }
    let data = match &kind {
        b"liFD" => PlacedData::Embedded(Arc::new(r.take(size).ok()?.to_vec())),
        b"liFE" => {
            let (d, _) = Descriptor::parse_versioned(body.get(r.pos()..)?).ok()?;
            let text = |k: &str| d.text(k).map(|t| t.trim_end_matches('\0').to_string()).filter(|t| !t.is_empty());
            let full = text("fullPath").map(|p| p.strip_prefix("file://").unwrap_or(&p).to_string());
            PlacedData::Linked(text("relPath").or(full)?)
        }
        _ => return None,
    };
    let ext = name.rsplit_once('.').map_or(String::new(), |n| n.1.to_ascii_lowercase());
    Some(PlacedSource { id: id.to_string(), name, ext, data, width: 1, height: 1 })
}

fn quad(v: &[f64]) -> Option<Quad> {
    let v: &[f64; 8] = v.try_into().ok()?;
    Some([[v[0], v[1]], [v[2], v[3]], [v[4], v[5]], [v[6], v[7]]])
}

fn doubles(d: &Descriptor, key: &str) -> Vec<f64> {
    let list = d.list(key).unwrap_or_default().iter();
    list.filter_map(|i| if let Item::Double(v) = i { Some(*v) } else { None }).collect()
}

/// A custom warp with one patch. A flat mesh is no warp.
fn mesh(warp: &Descriptor) -> Option<WarpMesh> {
    let Some(Item::ObjectArray(16, points)) = warp.descriptor("customEnvelopeWarp")?.get("meshPoints") else { return None };
    let axis = |k: &str| match points.get(k) {
        Some(Item::UnitList(_, v)) if v.len() == 16 => Some(v.clone()),
        _ => None,
    };
    let (x, y, b) = (axis("Hrzn")?, axis("Vrtc")?, warp.descriptor("bounds")?);
    let side = |k: &str| b.number(k).unwrap_or(0.0);
    let (left, top, w, h) = (side("Left"), side("Top "), side("Rght") - side("Left"), side("Btom") - side("Top "));
    let points: Vec<[f64; 2]> = x.iter().zip(&y).map(|(x, y)| [x - left, y - top]).collect();
    let flat =
        points.iter().enumerate().all(|(i, p)| (p[0] - w * (i % 4) as f64 / 3.0).abs() < 0.01 && (p[1] - h * (i / 4) as f64 / 3.0).abs() < 0.01);
    let ok = points.iter().flatten().all(|v| v.is_finite() && v.abs() < 1e6);
    (!flat && ok).then(|| WarpMesh { x_stops: vec![0.0, 1.0], y_stops: vec![0.0, 1.0], points: Arc::new(points) })
}

/// The smart object data of a record, and the size of its content.
fn read_layer(rec: &LayerRecord, id: u32) -> Option<(PlacedLayer, (f64, f64))> {
    let new = rec.blocks.block(b"SoLd").or(rec.blocks.block(b"SoLE"));
    let (source, corners, warp, size, extra) = if let Some(data) = new {
        let (d, _) = Descriptor::parse_versioned(data.get(8..)?).ok()?;
        let size = d.descriptor("Sz  ").map(|s| (s.number("Wdth").unwrap_or(1.0), s.number("Hght").unwrap_or(1.0)));
        let source = d.text("Idnt")?.trim_end_matches('\0').to_string();
        (source, doubles(&d, "Trnf"), d.descriptor("warp").cloned(), size, data.to_vec())
    } else {
        let data = rec.blocks.block(b"PlLd")?;
        let mut r = Reader::new(data);
        r.skip(8).ok()?;
        let source = String::from_utf8_lossy(r.pascal(1).ok()?).into_owned();
        r.skip(16).ok()?;
        let corners = (0..8).map(|_| r.f64()).collect::<Result<Vec<_>, _>>().ok()?;
        r.skip(4).ok()?;
        let warp = data.get(r.pos()..).and_then(|d| Descriptor::parse_versioned(d).ok()).map(|d| d.0);
        (source, corners, warp, None, data.to_vec())
    };
    let layer = PlacedLayer {
        layer_id: id,
        source,
        quad: quad(&corners)?,
        mesh: warp.as_ref().and_then(mesh),
        filters: FilterStack::default(),
        extra: Some(Arc::new(extra)),
    };
    Some((layer, size.unwrap_or((1.0, 1.0))))
}

/// All smart objects of a file that have their content.
pub fn read(file: &File, records: &HashMap<u32, usize>) -> (Vec<PlacedSource>, Vec<PlacedLayer>) {
    let mut layers: Vec<(PlacedLayer, (f64, f64))> = records.iter().filter_map(|(id, i)| read_layer(file.records().get(*i)?, *id)).collect();
    layers.sort_by_key(|l| l.0.layer_id);
    let mut sources: Vec<PlacedSource> = Vec::new();
    if layers.is_empty() {
        return (sources, Vec::new());
    }
    for data in FILES.iter().filter_map(|k| file.layers.blocks.block(k)) {
        for (id, _, body) in elements(data) {
            if let Some(l) = layers.iter().find(|l| l.0.source == id)
                && let Some(s) = read_file(&id, body)
            {
                sources.push(PlacedSource { width: l.1.0.clamp(1.0, 3e5) as u32, height: l.1.1.clamp(1.0, 3e5) as u32, ..s });
            }
        }
    }
    let layers = layers.into_iter().map(|l| l.0).filter(|l| sources.iter().any(|s| s.id == l.source)).collect();
    (sources, layers)
}

const BOARDS: [&[u8; 4]; 3] = [b"artb", b"artd", b"abdd"];

/// The artboard data of a group.
pub fn read_board(rec: &LayerRecord, l: &Layer) -> Option<Artboard> {
    let (d, _) = Descriptor::parse_versioned(BOARDS.into_iter().find_map(|k| rec.blocks.block(k))?).ok()?;
    let r = d.descriptor("artboardRect")?;
    let side = |k: &str| r.number(k).filter(|v| v.abs() < 1e6).map(|v| v.round() as i64);
    let rect = IRect::from_edges(side("Left")?, side("Top ")?, side("Rght")?, side("Btom")?).filter(|r| r.area() > 0)?;
    let part = |k: &str| d.descriptor("Clr ").and_then(|c| c.number(k)).unwrap_or(255.0).clamp(0.0, 255.0).round() as u8;
    let background = match d.number("artboardBackgroundType").unwrap_or(1.0) as i32 {
        2 => Background::Black,
        3 => Background::Transparent,
        4 => Background::Custom([part("Rd  "), part("Grn "), part("Bl  "), 255]),
        _ => Background::White,
    };
    let preset = d.text("artboardPresetName").unwrap_or("").trim_end_matches('\0').to_string();
    Some(Artboard { layer_id: l.id, rect, anchor: (l.offset_x, l.offset_y), background, preset })
}

/// The artboard of a layer with its present rectangle.
pub fn board(list: &[Artboard], l: &Layer) -> Option<Artboard> {
    let a = list.iter().find(|a| a.layer_id == l.id)?;
    let rect = a.rect.translate(l.offset_x.saturating_sub(a.anchor.0), l.offset_y.saturating_sub(a.anchor.1));
    Some(Artboard { rect, anchor: (l.offset_x, l.offset_y), ..a.clone() })
}

pub fn write_board(rec: &mut LayerRecord, a: Option<&Artboard>, wide: bool) {
    let Some(a) = a else {
        BOARDS.into_iter().for_each(|k| rec.blocks.remove_block(k));
        return;
    };
    let old = BOARDS.into_iter().find_map(|k| Some((k, Descriptor::parse_versioned(rec.blocks.block(k)?).ok()?.0)));
    let (key, mut d) = old.unwrap_or_else(|| (b"artb", Descriptor::new("artboard").with("guideIndeces", Item::List(Vec::new()))));
    let side = |v: i64| Item::Double(v as f64);
    let r = Descriptor::new("classFloatRect")
        .with("Top ", side(a.rect.top()))
        .with("Left", side(a.rect.left()))
        .with("Btom", side(a.rect.bottom()))
        .with("Rght", side(a.rect.right()));
    let c = a.background.color();
    let color = Descriptor::new("RGBC").with("Rd  ", side(i64::from(c.r))).with("Grn ", side(i64::from(c.g))).with("Bl  ", side(i64::from(c.b)));
    let kind = match a.background {
        Background::White => 1,
        Background::Black => 2,
        Background::Transparent => 3,
        Background::Custom(_) => 4,
    };
    d.set("artboardRect", Item::Descriptor(r));
    d.set("artboardPresetName", Item::Text(a.preset.clone()));
    d.set("Clr ", Item::Descriptor(color));
    d.set("artboardBackgroundType", Item::Int(kind));
    let mut out = Vec::new();
    d.write_versioned(&mut out);
    out.pad(0, 4);
    rec.blocks.set_block(key, out, wide);
}

fn same_data(a: Option<&SmartSource>, b: Option<&SmartSource>) -> bool {
    let (Some(a), Some(b)) = (a, b) else { return a.is_none() && b.is_none() };
    match (&a.data, &b.data) {
        (SourceData::File(x), SourceData::File(y)) => Arc::ptr_eq(x, y) || x == y,
        (SourceData::Linked(x), SourceData::Linked(y)) => x.path == y.path,
        (SourceData::Document(_), SourceData::Document(_)) => a.image.as_ref().map(|i| i.key) == b.image.as_ref().map(|i| i.key),
        _ => false,
    }
}

/// True when a layer has another place, another warp or another content.
pub fn changed(a: &State, b: &State, id: u32) -> bool {
    match (a.objects.get(&id), b.objects.get(&id)) {
        (Some(x), Some(y)) => {
            let place = (&x.source, &x.quad, &x.mesh) != (&y.source, &y.quad, &y.mesh);
            place || !same_data(a.sources.get(&x.source), b.sources.get(&y.source))
        }
        (None, None) => false,
        _ => true,
    }
}

/// The object of the file, when the layer has the same content now.
pub fn same_content<'a>(base: &'a State, now: &State, id: u32) -> Option<&'a SmartObject> {
    let (a, b) = (base.objects.get(&id)?, now.objects.get(&id)?);
    let same = a.source == b.source && same_data(base.sources.get(&a.source), now.sources.get(&b.source));
    same.then_some(a)
}

/// True when the original file has this content.
fn known(before: Option<&State>, s: &SmartSource) -> bool {
    before.and_then(|b| b.sources.get(&s.id)).is_some_and(|k| same_data(Some(k), Some(s)))
}

/// False for a linked file that is missing now and that the original file does not have.
pub fn available(s: &StudioSession, before: Option<&State>, source: &SmartSource) -> bool {
    known(before, source) || source.link().is_none() || source.file_bytes(&s.io, s.path.as_deref()).is_ok()
}

/// The corners of the file after a change. For a content that the engine does not have, the
/// object has the rectangle of the pixels. `from` is this rectangle in the file, and `to` is
/// its place now.
fn moved(corners: &Quad, from: &Quad, to: &Quad) -> Option<Quad> {
    let [x0, y0] = from[0];
    let (w, h) = (from[1][0] - x0, from[3][1] - y0);
    if w <= 0.0 || h <= 0.0 || *from != rect_quad(x0, y0, w, h) {
        return None;
    }
    let place = |[x, y]: [f64; 2]| {
        let (u, v) = ((x - x0) / w, (y - y0) / h);
        [0, 1].map(|i| {
            let [a, b, c, d] = to.map(|p| p[i]);
            a + u * (b - a) + v * (d - a) + u * v * (a - b + c - d)
        })
    };
    Some(corners.map(place))
}

fn rect(w: f64, h: f64) -> Descriptor {
    let side = |v: f64| Item::Unit(*b"#Pxl", v);
    Descriptor::new("Rctn").with("Top ", side(0.0)).with("Left", side(0.0)).with("Btom", side(h)).with("Rght", side(w))
}

/// Writes the block of a smart object. The filters of the file stay in the data. `before` is the
/// object of the file with the same content. Then the size stays, and also a warp that the model
/// cannot have.
pub fn write_layer(rec: &mut LayerRecord, o: &SmartObject, s: &SmartSource, before: Option<&SmartObject>, wide: bool) {
    let in_file = read_layer(rec, 0).map(|l| l.0);
    let old = [b"SoLd", b"SoLE"].into_iter().find_map(|k| Some((k, Descriptor::parse_versioned(rec.blocks.block(k)?.get(8..)?).ok()?.0)));
    let ratio = || {
        let d = Descriptor::new("null").with("numerator", Item::Int(0)).with("denominator", Item::Int(600));
        Item::Descriptor(d)
    };
    let (key, mut d) = old.unwrap_or_else(|| {
        let d = Descriptor::new("null")
            .with("Idnt", Item::Text(String::new()))
            .with("placed", Item::Text(s.id.clone()))
            .with("PgNm", Item::Int(1))
            .with("totalPages", Item::Int(1))
            .with("frameStep", ratio())
            .with("duration", ratio())
            .with("frameCount", Item::Int(1))
            .with("Annt", Item::Int(16))
            .with("Type", Item::Int(2));
        (b"SoLd", d)
    });
    let (w, h) = (s.w as f64, s.h as f64);
    // An object with another id than the file: the file does not have the content, so the engine
    // made a content from the pixels. The id and the place of the file stay valid.
    let (id, place) = match (in_file, before) {
        (Some(f), Some(b)) if f.source != b.source => (f.source, moved(&f.quad, &b.quad, &o.quad)),
        (Some(f), Some(b)) if s.from_preview => (f.source, moved(&f.quad, &b.quad, &o.quad)),
        _ => (o.source.clone(), None),
    };
    let place = place.unwrap_or(o.quad);
    let corners: Vec<Item> = place.iter().flatten().map(|v| Item::Double(*v)).collect();
    // The descriptor adds the zero that ends the text.
    d.set("Idnt", Item::Text(id));
    d.set("Trnf", Item::List(corners.clone()));
    d.set("nonAffineTransform", Item::List(corners));
    let one = o.mesh.as_ref().filter(|m| m.points.len() == 16);
    let mut warp = Descriptor::new("warp")
        .with("warpStyle", Item::Enum("warpStyle".into(), if one.is_some() { "warpCustom" } else { "warpNone" }.into()))
        .with("warpValue", Item::Double(0.0))
        .with("warpPerspective", Item::Double(0.0))
        .with("warpPerspectiveOther", Item::Double(0.0))
        .with("warpRotate", Item::Enum("Ornt".into(), "Hrzn".into()))
        .with("bounds", Item::Descriptor(rect(w, h)))
        .with("uOrder", Item::Int(4))
        .with("vOrder", Item::Int(4));
    if let Some(m) = one {
        let axis = |i: usize| Item::UnitList(*b"#Pxl", m.points.iter().map(|p| p[i]).collect());
        let points = Descriptor::new("rationalPoint").with("Hrzn", axis(0)).with("Vrtc", axis(1));
        warp.set("customEnvelopeWarp", Item::Descriptor(Descriptor::new("customEnvelopeWarp").with("meshPoints", Item::ObjectArray(16, points))));
    }
    let keep = before.is_some_and(|b| b.mesh == o.mesh) && d.get("warp").is_some() && d.get("Sz  ").is_some();
    if !keep {
        d.set("warp", Item::Descriptor(warp));
        let size = Descriptor::new("Pnt ").with("Wdth", Item::Double(w)).with("Hght", Item::Double(h));
        d.set("Sz  ", Item::Descriptor(size));
    }
    let mut out = b"soLD".to_vec();
    Put::u32(&mut out, 4);
    d.write_versioned(&mut out);
    out.pad(0, 4);
    rec.blocks.set_block(key, out, wide);
    // The old form of the same data has the old place.
    rec.blocks.remove_block(b"PlLd");
}

/// Adds the contents that are new or different to the file.
pub fn write_files(s: &StudioSession, before: Option<&State>, file: &mut File, wide: bool) -> Result<(), String> {
    let state = &s.v5.smart;
    let used: BTreeSet<&String> = s.doc.layers.iter().filter_map(|l| state.objects.get(&l.id)).map(|o| &o.source).collect();
    for id in used {
        let Some(source) = state.sources.get(id) else { continue };
        // The layer of a missing linked file is a pixel layer.
        if known(before, source) || !available(s, before, source) {
            continue;
        }
        let bytes = source.file_bytes(&s.io, s.path.as_deref())?;
        let mut body = b"liFD".to_vec();
        Put::u32(&mut body, 2);
        Put::pascal(&mut body, id.as_bytes(), 1);
        Put::unicode_z(&mut body, &source.name);
        body.put(match source.ext.as_str() {
            "psd" => b"8BPS",
            "psb" => b"8BPB",
            "png" => b"png ",
            "jpg" | "jpeg" => b"JPEG",
            "tif" | "tiff" => b"TIFF",
            _ => b"    ",
        });
        body.put(&[0; 4]);
        Put::u64(&mut body, bytes.len() as u64);
        Put::u8(&mut body, 0);
        body.put(&bytes);
        replace_file(&mut file.layers.blocks, id, &body, wide);
    }
    Ok(())
}

/// Puts an element into the block `lnk2`. The elements with the same id go away in all blocks.
/// All other bytes stay, also those that are not a valid element.
fn replace_file(blocks: &mut Vec<Block>, id: &str, body: &[u8], wide: bool) {
    for key in FILES {
        let Some(old) = blocks.block(key).cloned() else { continue };
        let (mut rest, mut at) = (Vec::<u8>::new(), 0);
        for (_, place, _) in elements(&old).into_iter().filter(|e| e.0 == id) {
            rest.put(&old[at..place.start]);
            at = place.end;
        }
        if at == 0 {
            continue;
        }
        rest.put(&old[at..]);
        if rest.is_empty() {
            blocks.remove_block(key);
        } else {
            blocks.set_block(key, rest, wide);
        }
    }
    // The new element is the first one, because damaged data at the end can hide it.
    let mut out = Vec::new();
    Put::u64(&mut out, body.len() as u64);
    out.put(body);
    out.pad(0, 4);
    out.put(blocks.block(b"lnk2").map_or(&[][..], |d| &d[..]));
    blocks.set_block(b"lnk2", out, wide);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_smart_object_survives_write_and_read() {
        let points = (0..16).map(|i| [(i % 4) as f64 * 10.0 + (i / 4) as f64, (i / 4) as f64 * 8.0]).collect();
        let mesh = WarpMesh { x_stops: vec![0.0, 1.0], y_stops: vec![0.0, 1.0], points: Arc::new(points) };
        let quad = [[1.0, 2.0], [31.5, 3.0], [30.0, 27.0], [0.0, 26.0]];
        let mut o = SmartObject::new("5a96c404-ab9c-1177-97ef-96ca454b82b7".into(), quad);
        o.mesh = Some(mesh);
        let source = SmartSource {
            id: o.source.clone(),
            name: "a.png".into(),
            ext: "png".into(),
            data: SourceData::File(Arc::new(vec![1, 2, 3])),
            w: 30,
            h: 24,
            levels: 1,
            image: None,
            from_preview: false,
        };
        let file = super::super::tests::file("layers.psd");
        let file = File::parse(&super::super::bytes::Blob::from(file)).unwrap();
        let mut rec = file.records()[0].clone();
        write_layer(&mut rec, &o, &source, None, false);
        let (back, size) = read_layer(&rec, 7).unwrap();
        assert_eq!((&back.source, back.quad, &back.mesh, size), (&o.source, o.quad, &o.mesh, (30.0, 24.0)));
        // Photoshop finds the content only by the exact id: 36 characters and one zero.
        let data = rec.blocks.block(b"SoLd").unwrap().to_vec();
        let at = data.windows(8).position(|w| w == b"IdntTEXT").unwrap() + 8;
        assert_eq!(data[at..at + 4], [0, 0, 0, 37]);

        // A new place keeps a warp that the model cannot have.
        let mut d = Descriptor::parse_versioned(&data[8..]).unwrap().0;
        let arc = Item::Enum("warpStyle".into(), "warpArc".into());
        d.set("warp", Item::Descriptor(Descriptor::new("warp").with("warpStyle", arc.clone()).with("bounds", Item::Descriptor(rect(30.0, 24.0)))));
        let mut out = data[..8].to_vec();
        d.write_versioned(&mut out);
        rec.blocks.set_block(b"SoLd", out, false);
        o.mesh = None;
        let before = SmartObject::new(o.source.clone(), rect_quad(0.0, 0.0, 40.0, 40.0));
        o.quad = rect_quad(100.0, 50.0, 80.0, 40.0);
        // The engine cannot decode the content, so its quad is the rectangle of the pixels.
        let preview = SmartSource { from_preview: true, w: 40, h: 40, ..source };
        write_layer(&mut rec, &o, &preview, Some(&before), false);
        let (back, size) = read_layer(&rec, 7).unwrap();
        assert_eq!((back.quad, size), ([[102.0, 52.0], [163.0, 53.0], [160.0, 77.0], [100.0, 76.0]], (30.0, 24.0)));
        let d = Descriptor::parse_versioned(&rec.blocks.block(b"SoLd").unwrap()[8..]).unwrap().0;
        assert_eq!(d.descriptor("warp").unwrap().get("warpStyle"), Some(&arc));

        // The file does not have the content, so the engine has a new id. The id of the file stays.
        let before = SmartObject::new("new".into(), o.quad);
        let after = SmartObject::new("new".into(), rect_quad(101.0, 52.0, 80.0, 40.0));
        write_layer(&mut rec, &after, &SmartSource { from_preview: false, ..preview }, Some(&before), false);
        let (back, _) = read_layer(&rec, 7).unwrap();
        assert_eq!((back.source, back.quad), (o.source, [[103.0, 54.0], [164.0, 55.0], [161.0, 79.0], [101.0, 78.0]]));
    }

    #[test]
    fn a_new_content_replaces_only_its_old_elements() {
        let body = |id: &str, n: usize| {
            let mut b = b"liFD\0\0\0\x02".to_vec();
            b.pascal(id.as_bytes(), 1);
            b.extend(vec![7; n]);
            b
        };
        let element = |id: &str, n: usize| {
            let mut v = Vec::new();
            Put::u64(&mut v, body(id, n).len() as u64);
            v.extend(body(id, n));
            v.pad(0, 4);
            v
        };
        let damaged = [0xff; 8];
        let mut blocks: Vec<Block> = Vec::new();
        blocks.set_block(b"lnk2", [&element("a", 3)[..], &element("b", 4), &damaged].concat(), false);
        blocks.set_block(b"lnkD", [element("b", 5), element("c", 6)].concat(), false);
        blocks.set_block(b"lnkE", element("b", 7), false);
        replace_file(&mut blocks, "b", &body("b", 8), false);
        assert_eq!(blocks.block(b"lnk2").unwrap()[..], [&element("b", 8)[..], &element("a", 3), &damaged].concat());
        assert_eq!(blocks.block(b"lnkD").unwrap()[..], element("c", 6));
        assert!(blocks.block(b"lnkE").is_none());
    }

    #[test]
    fn an_artboard_survives_write_and_read() {
        let file = File::parse(&super::super::bytes::Blob::from(super::super::tests::file("layers.psd"))).unwrap();
        let mut rec = file.records()[0].clone();
        let l = Layer::new_raster(5, b"Board", 1, 1, crate::rt_core::color::Rgba8::transparent());
        let rect = IRect { x: -10, y: 20, w: 300, h: 200 };
        let background = Background::Custom([10, 20, 30, 255]);
        let a = Artboard { layer_id: 5, rect, anchor: (l.offset_x, l.offset_y), background, preset: "iPhone".into() };
        write_board(&mut rec, Some(&a), false);
        assert_eq!(read_board(&rec, &l), Some(a));
        write_board(&mut rec, None, false);
        assert_eq!(read_board(&rec, &l), None);
    }
}
