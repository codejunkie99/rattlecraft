//! Smart objects in the project file.
//!
//! The chunk `objects.json` describes the objects and the sources. The chunks `blob/<n>` have
//! the binary data: files, images, masks. Each source is there one time, also when many layers
//! use it. The pixels of a source are only there when the file does not give them back: for a
//! linked file, and for a document that the project format does not keep completely.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::sync::Arc;

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde_json::{Value, json};

use super::filters::{FilterMask, FilterStack, MAX_FILTERS, SecondImage, SmartFilter};
use super::geom::{Point, Quad, WarpMesh, check_quad};
use super::hash::surface_key;
use super::render::Rendered;
use super::resample::{Sampling, SourceImage};
use super::source::{Link, LinkStatus, SmartSource, SourceData};
use super::stack::StackMode;
use super::{SmartObject, State};
use crate::rt_core::color::Rgba8;
use crate::rt_core::geom::MAX_DIM;
use crate::rt_core::raster::{Mask8, Surface};
use crate::studio5::Chunk;
use crate::studio5::blend;

const INDEX: &str = "objects.json";
const VERSION: u64 = 1;
/// Limit for lists in a file.
const MAX_ITEMS: usize = 100_000;

struct Blobs(Vec<Chunk>);

impl Blobs {
    fn add(&mut self, data: Vec<u8>) -> usize {
        let n = self.0.len();
        self.0.push(Chunk::new(format!("blob/{n}"), data));
        n
    }
}

/// Width, height, and the compressed bytes.
fn pack(w: u32, h: u32, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 2 + 16);
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    let mut z = ZlibEncoder::new(out, Compression::fast());
    // A write into a vector does not fail.
    let _ = z.write_all(data);
    z.finish().unwrap_or_default()
}

fn unpack(data: &[u8], bytes_per_pixel: u64) -> Result<(u32, u32, Vec<u8>), String> {
    let bad = || "The smart object data is damaged: an image is not valid".to_string();
    let word = |i: usize| data.get(i..i + 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes);
    let (w, h) = (word(0).ok_or_else(bad)?, word(4).ok_or_else(bad)?);
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM {
        return Err(bad());
    }
    let len = w as u64 * h as u64 * bytes_per_pixel;
    // The vector grows with the data that exists, not with the size that the file claims.
    let mut out = Vec::new();
    ZlibDecoder::new(&data[8..]).take(len + 1).read_to_end(&mut out).map_err(|_| bad())?;
    if out.len() as u64 != len { Err(bad()) } else { Ok((w, h, out)) }
}

pub fn save(state: &State) -> Vec<Chunk> {
    if state.objects.is_empty() {
        return Vec::new();
    }
    let mut blobs = Blobs(Vec::new());
    let mut ids: Vec<u32> = state.objects.keys().copied().collect();
    ids.sort_unstable();
    let used: std::collections::BTreeSet<&str> = state.objects.values().map(|o| o.source.as_str()).collect();
    let sources: Vec<Value> = state.sources.values().filter(|s| used.contains(s.id.as_str())).map(|s| source_json(s, &mut blobs)).collect();
    let objects: Vec<Value> = ids.iter().filter_map(|id| Some(object_json(*id, state.objects.get(id)?, &mut blobs))).collect();
    let index = json!({"version": VERSION, "counter": state.counter, "sources": sources, "objects": objects});
    let mut out = vec![Chunk::new(INDEX, index.to_string().into_bytes())];
    out.extend(blobs.0);
    out
}

fn source_json(s: &SmartSource, blobs: &mut Blobs) -> Value {
    let mut v = json!({
        "id": s.id, "name": s.name, "ext": s.ext, "width": s.w, "height": s.h, "levels": s.levels, "fromPreview": s.from_preview,
    });
    let mut keep_image = s.from_preview;
    match &s.data {
        SourceData::File(b) => v["file"] = json!(blobs.add(b.to_vec())),
        SourceData::Document(d) => match d.project_file(s.image.as_ref().map(|i| i.key)) {
            Ok(e) => {
                v["file"] = json!(blobs.add(e.bytes.to_vec()));
                keep_image |= !e.exact;
            }
            Err(_) => {
                v["fromPreview"] = json!(true);
                keep_image = true;
            }
        },
        SourceData::Linked(l) => {
            v["link"] = json!({"path": l.path, "relative": l.relative, "key": l.key, "length": l.len, "status": l.status.name()});
            keep_image = true;
        }
    }
    if let Some(i) = s.image.as_ref().filter(|_| keep_image) {
        v["image"] = json!(blobs.add(pack(i.w(), i.h(), &i.surface.data)));
    }
    v
}

/// A number that the file gives back without a change. The JSON reader can change the last bit
/// of a number with 17 digits, so such a number becomes a text. See [`float`].
fn exact(v: f64) -> Value {
    let plain = json!(v);
    let read: Option<Value> = serde_json::from_str(&plain.to_string()).ok();
    if read.and_then(|r| r.as_f64()).is_some_and(|r| r.to_bits() == v.to_bits()) { plain } else { json!(v.to_string()) }
}

fn exact_points(list: &[Point]) -> Value {
    list.iter().map(|p| json!([exact(p[0]), exact(p[1])])).collect()
}

fn exact_list(list: &[f64]) -> Value {
    list.iter().map(|v| exact(*v)).collect()
}

/// The numbers in the settings of a filter that the JSON reader would change: a list of a JSON
/// pointer and a text. `None` when the file gives back all numbers without a change.
fn exact_values(values: &Value) -> Option<Vec<Value>> {
    fn collect(v: &Value, path: &str, out: &mut Vec<Value>) {
        match v {
            Value::Number(n) if n.is_f64() => {
                let text = n.as_f64().map_or(Value::Null, exact);
                if text.is_string() {
                    out.push(json!([path, text]));
                }
            }
            Value::Array(a) => a.iter().enumerate().for_each(|(i, v)| collect(v, &format!("{path}/{i}"), out)),
            Value::Object(o) => o.iter().for_each(|(k, v)| collect(v, &format!("{path}/{}", k.replace('~', "~0").replace('/', "~1")), out)),
            _ => {}
        }
    }
    let read: Option<Value> = serde_json::from_str(&values.to_string()).ok();
    if read.as_ref() == Some(values) {
        return None;
    }
    let mut out = Vec::new();
    collect(values, "", &mut out);
    Some(out)
}

fn color(c: Rgba8) -> Value {
    json!([c.r, c.g, c.b, c.a])
}

fn object_json(layer: u32, o: &SmartObject, blobs: &mut Blobs) -> Value {
    let filters: Vec<Value> = o
        .filters
        .filters
        .iter()
        .map(|f| {
            json!({
                "id": f.id, "label": f.label, "values": f.values, "exact": exact_values(&f.values),
                "enabled": f.enabled, "blend": blend::name(f.blend),
                "opacity": f.opacity, "seed": f.seed, "foreground": color(f.foreground), "background": color(f.background),
                "native": f.native.as_ref().map(|n| blobs.add(n.to_vec())),
                "image": f.image.as_ref().map(|i| json!({
                    "blob": blobs.add(pack(i.pixels.w, i.pixels.h, &i.pixels.data)), "inDocument": i.in_document,
                })),
            })
        })
        .collect();
    json!({
        "layer": layer,
        "source": o.source,
        "quad": exact_points(&o.quad),
        "mesh": o.mesh.as_ref().map(|m| json!({"x": exact_list(&m.x_stops), "y": exact_list(&m.y_stops), "points": exact_points(&m.points)})),
        "sampling": o.sampling.name(),
        "stackMode": o.stack_mode.map(StackMode::name),
        "filters": filters,
        "filtersEnabled": o.filters.enabled,
        "mask": o.filters.mask.as_ref().map(|m| json!({
            "blob": blobs.add(pack(m.mask.w, m.mask.h, &m.mask.data)),
            "x": m.x, "y": m.y, "quad": exact_points(&m.quad), "linked": m.linked, "enabled": m.enabled, "outside": m.outside,
        })),
        "rendered": o.rendered.map(|r| json!([r.key, r.x, r.y, r.w, r.h, r.pixels])),
        "extra": o.extra.as_ref().map(|e| blobs.add(e.to_vec())),
    })
}

/// Reads the chunks. An error leaves the state as it was.
pub fn load(state: &mut State, chunks: &[Chunk]) -> Result<(), String> {
    let Some(index) = chunks.iter().find(|c| c.name == INDEX) else { return Ok(()) };
    let bad = |what: &str| format!("The smart object data is damaged: {what}");
    let v: Value = serde_json::from_slice(&index.data).map_err(|e| bad(&e.to_string()))?;
    match v["version"].as_u64() {
        Some(VERSION) => {}
        Some(n) => return Err(format!("The smart object data has version {n}. This program reads version {VERSION}.")),
        None => return Err(bad("the version is missing")),
    }
    let r = Reader { blobs: chunks.iter().map(|c| (c.name.as_str(), c.data.as_slice())).collect() };
    let list = |key: &str| v[key].as_array().filter(|a| a.len() <= MAX_ITEMS).ok_or_else(|| bad(key));
    let mut next = State { counter: v["counter"].as_u64().unwrap_or(0), ..State::default() };
    for s in list("sources")? {
        let s = r.source(s).ok_or_else(|| bad("a source is not valid"))??;
        next.sources.insert(s.id.clone(), s);
    }
    for o in list("objects")? {
        let (layer, o) = r.object(o).ok_or_else(|| bad("an object is not valid"))??;
        if !next.sources.contains_key(&o.source) {
            return Err(bad("a source is missing"));
        }
        next.objects.insert(layer, o);
    }
    state.objects = next.objects;
    state.sources = next.sources;
    state.counter = state.counter.max(next.counter);
    Ok(())
}

struct Reader<'a> {
    blobs: BTreeMap<&'a str, &'a [u8]>,
}

fn small(v: &Value) -> Option<u32> {
    u32::try_from(v.as_u64()?).ok()
}

fn signed(v: &Value) -> Option<i32> {
    i32::try_from(v.as_i64()?).ok()
}

/// Reads a number of [`exact`].
fn float(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok()).filter(|v| v.is_finite())
}

/// Reads the settings of a filter with the list of [`exact_values`].
fn filter_values(v: &Value, exact: &Value) -> Option<Value> {
    let mut values = Value::Object(v.as_object()?.clone());
    for e in exact.as_array().into_iter().flatten() {
        let number = values.pointer_mut(e[0].as_str()?).filter(|n| n.is_number())?;
        *number = json!(float(&e[1])?);
    }
    Some(values)
}

fn points(v: &Value) -> Option<Vec<Point>> {
    let point = |p: &Value| match p.as_array()?.as_slice() {
        [x, y] => Some([float(x)?, float(y)?]),
        _ => None,
    };
    v.as_array()?.iter().map(point).collect()
}

fn quad(v: &Value) -> Option<Quad> {
    let q: Quad = points(v)?.try_into().ok()?;
    check_quad(&q).ok()?;
    Some(q)
}

fn numbers(v: &Value) -> Option<Vec<f64>> {
    v.as_array()?.iter().map(float).collect()
}

fn rgba(v: &Value) -> Option<Rgba8> {
    let [r, g, b, a]: [u8; 4] = serde_json::from_value(v.clone()).ok()?;
    Some(Rgba8::new(r, g, b, a))
}

/// `None` is a damaged structure. `Some(Err)` has a message.
type Read1<T> = Option<Result<T, String>>;

impl Reader<'_> {
    fn blob(&self, v: &Value) -> Option<&[u8]> {
        self.blobs.get(format!("blob/{}", v.as_u64()?).as_str()).copied()
    }

    fn source(&self, v: &Value) -> Read1<SmartSource> {
        let text = |k: &str| v[k].as_str().map(String::from);
        let from_preview = v["fromPreview"].as_bool()?;
        let data = if v["link"].is_object() {
            let l = &v["link"];
            SourceData::Linked(Link {
                path: l["path"].as_str()?.into(),
                relative: l["relative"].as_str().map(String::from),
                key: l["key"].as_u64()?,
                len: l["length"].as_u64()?,
                status: match l["status"].as_str()? {
                    "modified" => LinkStatus::Modified,
                    "missing" => LinkStatus::Missing,
                    _ => LinkStatus::Ok,
                },
            })
        } else if v["file"].is_null() && from_preview {
            SourceData::File(Arc::default())
        } else {
            SourceData::File(Arc::new(self.blob(&v["file"])?.to_vec()))
        };
        let image = if v["image"].is_null() {
            None
        } else {
            match unpack(self.blob(&v["image"])?, 4) {
                Ok((w, h, data)) => {
                    let mut s = Surface::blank(1, 1);
                    (s.w, s.h, s.data) = (w, h, data);
                    Some(Arc::new(SourceImage::new(s)))
                }
                Err(e) => return Some(Err(e)),
            }
        };
        let (w, h) = (small(&v["width"])?, small(&v["height"])?);
        if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM || (from_preview && image.is_none()) {
            return None;
        }
        if image.as_ref().is_some_and(|i| (i.w(), i.h()) != (w, h)) {
            return None;
        }
        let levels = small(&v["levels"])?;
        Some(Ok(SmartSource { id: text("id")?, name: text("name")?, ext: text("ext")?, data, w, h, levels, image, from_preview }))
    }

    fn object(&self, v: &Value) -> Read1<(u32, SmartObject)> {
        let mut o = SmartObject::new(v["source"].as_str()?.into(), quad(&v["quad"])?);
        if v["mesh"].is_object() {
            let m = &v["mesh"];
            match WarpMesh::new(numbers(&m["x"])?, numbers(&m["y"])?, points(&m["points"])?) {
                Ok(m) => o.mesh = Some(m),
                Err(e) => return Some(Err(e)),
            }
        }
        o.sampling = Sampling::from_name(v["sampling"].as_str()?)?;
        if let Some(name) = v["stackMode"].as_str() {
            o.stack_mode = StackMode::from_name(name).ok()?;
        }
        let list = v["filters"].as_array().filter(|a| a.len() <= MAX_FILTERS)?;
        let mut filters = Vec::with_capacity(list.len());
        for f in list {
            let mut image = None;
            if f["image"].is_object() {
                match unpack(self.blob(&f["image"]["blob"])?, 4) {
                    Ok((w, h, data)) => {
                        let mut s = Surface::blank(1, 1);
                        (s.w, s.h, s.data) = (w, h, data);
                        image = Some(SecondImage { key: surface_key(&s), pixels: Arc::new(s), in_document: f["image"]["inDocument"].as_bool()? });
                    }
                    Err(e) => return Some(Err(e)),
                }
            }
            filters.push(SmartFilter {
                id: f["id"].as_str()?.into(),
                label: f["label"].as_str()?.into(),
                values: filter_values(&f["values"], &f["exact"])?,
                enabled: f["enabled"].as_bool()?,
                blend: blend::from_name(f["blend"].as_str()?)?,
                opacity: f["opacity"].as_f64().filter(|v| (0.0..=100.0).contains(v))? as f32,
                seed: small(&f["seed"])?,
                foreground: rgba(&f["foreground"])?,
                background: rgba(&f["background"])?,
                native: if f["native"].is_null() { None } else { Some(Arc::new(self.blob(&f["native"])?.to_vec())) },
                image,
            });
        }
        let mut mask = None;
        if v["mask"].is_object() {
            let m = &v["mask"];
            let pixels = match unpack(self.blob(&m["blob"])?, 1) {
                Ok((w, h, data)) => {
                    let mut p = Mask8::new(1, 1, 0);
                    (p.w, p.h, p.data) = (w, h, data);
                    p
                }
                Err(e) => return Some(Err(e)),
            };
            mask = Some(FilterMask {
                mask: Arc::new(pixels),
                x: signed(&m["x"])?,
                y: signed(&m["y"])?,
                quad: quad(&m["quad"])?,
                linked: m["linked"].as_bool()?,
                enabled: m["enabled"].as_bool()?,
                outside: u8::try_from(m["outside"].as_u64()?).ok()?,
            });
        }
        o.filters = FilterStack { filters, enabled: v["filtersEnabled"].as_bool()?, mask };
        if let Some(r) = v["rendered"].as_array() {
            let [key, x, y, w, h, pixels] = r.as_slice() else { return None };
            o.rendered = Some(Rendered { key: key.as_u64()?, x: signed(x)?, y: signed(y)?, w: small(w)?, h: small(h)?, pixels: pixels.as_u64()? });
        }
        if !v["extra"].is_null() {
            o.extra = Some(Arc::new(self.blob(&v["extra"])?.to_vec()));
        }
        Some(Ok((small(&v["layer"])?, o)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_keeps_each_bit_of_a_number() {
        let mut v = 0.1f64;
        for i in 0..20_000 {
            v = (v * 1.618_033_988_749_895 + i as f64 * 0.577).rem_euclid(9000.0) - 4000.0;
            let text = exact(v).to_string();
            let read: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(float(&read).map(f64::to_bits), Some(v.to_bits()), "{text}");
        }
        assert_eq!(float(&json!(3)), Some(3.0));
        assert!(float(&json!("NaN")).is_none() && float(&json!("x")).is_none() && float(&Value::Null).is_none());
    }

    #[test]
    fn the_file_keeps_the_settings_of_a_filter() {
        assert_eq!(exact_values(&json!({"radius": 2.5, "name": "1", "list": [1, 0.1]})), None);
        let v = json!({"a/b": {"~": [1, 30.254986445275254, "30.254986445275254"]}, "size": 30.254986445275254});
        let list = json!(exact_values(&v));
        assert_eq!(list.as_array().map(Vec::len), Some(2));
        let read: Value = serde_json::from_str(&v.to_string()).unwrap();
        assert_eq!(filter_values(&read, &list), Some(v.clone()));
        // Damaged data must not replace the object or a text.
        for path in ["", "/a~1b", "/a~1b/~0/2", "/none"] {
            assert_eq!(filter_values(&read, &json!([[path, "1"]])), None, "{path}");
        }
        assert_eq!(filter_values(&read, &json!([3])), None);
        assert_eq!(filter_values(&json!(3), &Value::Null), None);
    }
}
