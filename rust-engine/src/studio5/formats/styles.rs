//! Layer styles (ASL) and custom shapes (CSH) of Photoshop.
//!
//! A style uses the effect reader of the PSD area. The shapes go into the shape library of the
//! vector area. The blending options of a style (opacity and blend mode of the layer) are not
//! read, because they would change the layer and not only its effects.

use std::sync::Arc;

use serde_json::{Value, json};

use super::bytes::Reader;
use super::groups;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::compositor::style::LayerStyle;
use crate::studio5::descriptor::Descriptor;
use crate::studio5::params::{ParamSpec, Params, Unit};
use crate::studio5::psd::effects::{self, Light};
use crate::studio5::psd::path::{Operation, PathData};
use crate::studio5::psd::pattern::{self, Patterns};
use crate::studio5::vector::geom::pt;
use crate::studio5::vector::path::{Anchor, AnchorKind, FillRule, Path, PathOp, Subpath};
use crate::studio5::vector::state::NamedPath;

/// The largest number of styles in the library, and of shapes in one file.
const MAX_ITEMS: usize = 5_000;

/// A layer style of the user.
#[derive(Clone)]
pub struct Style {
    pub name: String,
    pub group: String,
    pub style: LayerStyle,
}

macro_rules! command {
    ($id:literal, $label:literal, $text:literal) => {
        CommandSpec { id: $id, label: $label, menu: "Edit", shortcut: None, description: $text }
    };
}

pub const COMMANDS: &[CommandSpec] = &[
    command!("presets.listStyles", "List Imported Layer Styles", "List the layer styles from ASL files"),
    command!("presets.applyStyle", "Apply Imported Layer Style…", "Give a layer the effects of an imported style"),
    command!("presets.deleteStyle", "Delete Imported Layer Style…", "Remove an imported style from the library"),
];

const INDEX: ParamSpec = ParamSpec::int("index", "Index (-1 = Use the Name)", Unit::None, -1, MAX_ITEMS as i32, -1);

pub fn params(id: &str) -> Option<&'static [ParamSpec]> {
    match id {
        "presets.listStyles" => Some(&[]),
        "presets.applyStyle" => Some(
            const { &[ParamSpec::text("name", "Style", ""), INDEX, ParamSpec::int("layer", "Layer Id (0 = Active Layer)", Unit::None, 0, i32::MAX, 0)] },
        ),
        "presets.deleteStyle" => Some(const { &[ParamSpec::text("name", "Style", ""), INDEX] }),
        _ => None,
    }
}

/// The position of the style in `index` or `name`.
fn position(list: &[Style], p: &Params) -> Result<usize, String> {
    if let Ok(i) = usize::try_from(p.i32("index", -1, -1..=MAX_ITEMS as i32)?) {
        return if i < list.len() { Ok(i) } else { Err(format!("There is no imported style with the index {i}")) };
    }
    let name = p.str("name")?.filter(|n| !n.trim().is_empty()).ok_or("The parameter `name` or `index` is missing")?;
    list.iter().position(|s| s.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("There is no imported style \"{name}\""))
}

pub fn dispatch(session: &mut StudioSession, id: &str, params: &Value) -> Option<Result<Value, String>> {
    let p = Params(params);
    match id {
        "presets.listStyles" => {
            let list = &session.v5.formats.styles;
            let items: Vec<Value> = list
                .iter()
                .enumerate()
                .map(|(i, s)| json!({"index": i, "name": s.name, "group": s.group, "effects": effects::names(&s.style)}))
                .collect();
            Some(Ok(json!({"ok": true, "count": items.len(), "styles": items})))
        }
        "presets.applyStyle" => Some(apply(session, &p)),
        "presets.deleteStyle" => Some(position(&session.v5.formats.styles, &p).map(|i| {
            let list = Arc::make_mut(&mut session.v5.formats.styles);
            let name = list.remove(i).name;
            json!({"ok": true, "deleted": name, "count": list.len()})
        })),
        _ => None,
    }
}

fn apply(session: &mut StudioSession, p: &Params) -> Result<Value, String> {
    let i = position(&session.v5.formats.styles, p)?;
    let Style { name, style, .. } = session.v5.formats.styles[i].clone();
    let layer = match p.u32("layer", 0, 0..=i32::MAX as u32)? {
        0 => session.active_layer_idx(),
        id => session.doc.find_layer_index(id).ok_or_else(|| format!("There is no layer with the id {id}"))?,
    };
    let id = session.doc.layers.get(layer).ok_or("The document has no active layer")?.id;
    session.push_history("Layer Style");
    // The base effects are a copy for old readers. The compositor uses the complete style.
    session.doc.layers[layer].effects = effects::to_base(&style);
    let found = effects::names(&style);
    session.v5.compositor.styles.insert(id, style);
    session.dirty = true;
    Ok(json!({"ok": true, "layer": id, "name": name, "effects": found}))
}

/// Reads a style or shape file and adds its content to the library. `None`: the file has
/// another format.
pub fn import(session: &mut StudioSession, ext: &str, bytes: &[u8], group: &str) -> Option<Result<Value, String>> {
    if ext == "asl" || bytes.get(2..6) == Some(b"8BSL".as_slice()) {
        return Some(read_asl(bytes).and_then(|(found, skipped)| {
            let list = Arc::make_mut(&mut session.v5.formats.styles);
            if list.len() + found.len() > MAX_ITEMS {
                return Err(format!("The library can hold {MAX_ITEMS} layer styles"));
            }
            let count = found.len();
            list.extend(found.into_iter().map(|(name, style)| Style { name, group: group.to_string(), style }));
            Ok(json!({"ok": true, "kind": "styles", "count": count, "skipped": skipped, "groups": [group]}))
        }));
    }
    if ext == "csh" || bytes.starts_with(b"cush") {
        return Some(read_csh(bytes).map(|(found, skipped)| {
            let own = &mut session.v5.vector.own_shapes;
            let count = found.len();
            for (name, path) in found {
                own.retain(|s| s.name != name);
                own.push(NamedPath { name, path: Arc::new(path) });
            }
            json!({"ok": true, "kind": "shapes", "count": count, "skipped": skipped, "ownShapes": own.len()})
        }));
    }
    None
}

/// Reads the styles of an ASL file, and the number of entries without readable effects.
pub fn read_asl(bytes: &[u8]) -> Result<(Vec<(String, LayerStyle)>, usize), String> {
    let mut r = Reader::new(bytes, "ASL");
    let version = r.u16be()?;
    if r.take(4)? != b"8BSL" {
        return Err("The file is not a layer style file".into());
    }
    if version != 2 {
        return Err(format!("ASL version {version} is not supported"));
    }
    r.skip(2)?; // the version of the patterns
    let n = r.u32be()? as usize;
    let list = pattern::parse(r.take(n)?);
    let patterns = Patterns { known: list.len(), list };
    let count = r.u32be()? as usize;
    r.fits(count, 4)?;
    if count > MAX_ITEMS {
        return Err(format!("The file has {count} styles, but the limit is {MAX_ITEMS}"));
    }
    let (mut out, mut skipped) = (Vec::new(), 0);
    for i in 0..count {
        let n = r.u32be()? as usize;
        let data = r.take(n)?;
        r.skip((n.next_multiple_of(4) - n).min(r.left()))?;
        let parts = Descriptor::parse_versioned(data).and_then(|(head, used)| {
            let (body, _) = Descriptor::parse_versioned(data.get(used..).unwrap_or(&[]))?;
            Ok((head, body))
        });
        let Ok((head, body)) = parts else {
            skipped += 1;
            continue;
        };
        let Some(d) = body.descriptor("Lefx") else {
            skipped += 1;
            continue;
        };
        let name = groups::plain_name(head.text("Nm  ").unwrap_or(""));
        let name = if name.trim().is_empty() { format!("Style {}", i + 1) } else { name };
        out.push((name, effects::from_descriptor(d, Light::default(), &patterns)));
    }
    Ok((out, skipped))
}

/// Reads the shapes of a CSH file, and the number of shapes without an area.
pub fn read_csh(bytes: &[u8]) -> Result<(Vec<(String, Path)>, usize), String> {
    let mut r = Reader::new(bytes, "CSH");
    if r.take(4)? != b"cush" {
        return Err("The file is not a custom shape file".into());
    }
    let version = r.u32be()?;
    if version != 2 {
        return Err(format!("CSH version {version} is not supported"));
    }
    let count = r.u32be()? as usize;
    r.fits(count, 29)?;
    if count > MAX_ITEMS {
        return Err(format!("The file has {count} shapes, but the limit is {MAX_ITEMS}"));
    }
    let (mut out, mut skipped) = (Vec::new(), 0);
    for i in 0..count {
        let units = r.u32be()? as usize;
        let name = groups::plain_name(&r.utf16be(units)?);
        // The length field has 4 bytes, so only an odd number of code units needs padding.
        r.skip(units % 2 * 2)?;
        let version = r.u32be()?;
        if version != 1 {
            return Err(format!("The shape {:?} has the unknown version {version}", name));
        }
        let n = r.u32be()? as usize;
        let mut s = Reader::new(r.take(n)?, "CSH");
        r.skip((n.next_multiple_of(4) - n).min(r.left()))?;
        s.pascal()?; // the unique id
        let (top, left, bottom, right) = (s.i32be()? as f64, s.i32be()? as f64, s.i32be()? as f64, s.i32be()? as f64);
        let data = PathData::parse(s.peek(s.left()));
        let path = to_path(&data, (right - left).max(1.0), (bottom - top).max(1.0));
        if path.check().is_err() || path.bounds().is_none_or(|b| b.w() <= 0.0 || b.h() <= 0.0) {
            skipped += 1;
            continue;
        }
        out.push((if name.trim().is_empty() { format!("Shape {}", i + 1) } else { name }, path));
    }
    Ok((out, skipped))
}

/// The points of the file are parts of the width and the height of the shape.
fn to_path(data: &PathData, w: f64, h: f64) -> Path {
    let at = |p: (f64, f64)| pt(p.0 * w, p.1 * h);
    let subpaths = data
        .subpaths
        .iter()
        .filter(|s| !s.knots.is_empty())
        .map(|s| Subpath {
            anchors: s
                .knots
                .iter()
                .map(|k| Anchor {
                    p: at(k.anchor),
                    h_in: at(k.before),
                    h_out: at(k.after),
                    kind: if k.linked { AnchorKind::Smooth } else { AnchorKind::Corner },
                })
                .collect(),
            closed: s.closed,
            op: match s.operation {
                Operation::Same => None,
                Operation::Exclude => Some(PathOp::Exclude),
                Operation::Combine => Some(PathOp::Combine),
                Operation::Subtract => Some(PathOp::Subtract),
                Operation::Intersect => Some(PathOp::Intersect),
            },
        })
        .collect();
    let rule = if data.subpaths.iter().any(|s| s.non_zero) { FillRule::NonZero } else { FillRule::EvenOdd };
    Path { subpaths, rule }
}

#[cfg(test)]
mod tests {
    use super::super::bytes::Put;
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::studio5::descriptor::Item;
    use crate::studio5::psd::path::{Knot, Subpath as FilePath};

    fn asl() -> Vec<u8> {
        let shadow = Descriptor::new("DrSh").with("enab", Item::Bool(true)).with("Dstn", Item::Double(12.0));
        let mut body = Vec::new();
        Descriptor::new("null").with("Nm  ", Item::Text("Deep".into())).write_versioned(&mut body);
        Descriptor::new("Styl")
            .with("Lefx", Item::Descriptor(Descriptor::new("Lefx").with("DrSh", Item::Descriptor(shadow))))
            .write_versioned(&mut body);
        let mut f = vec![0, 2];
        f.extend(b"8BSL");
        f.extend([0, 3]);
        f.u32be(0);
        f.u32be(2);
        for data in [body.as_slice(), &[1, 2, 3, 4]] {
            f.u32be(data.len() as u32);
            f.extend(data);
            f.resize(f.len().next_multiple_of(4), 0);
        }
        f
    }

    fn csh() -> Vec<u8> {
        let k = |x: f64, y: f64| Knot { before: (x, y), anchor: (x, y), after: (x, y), linked: false };
        let shape = PathData {
            subpaths: vec![FilePath { closed: true, knots: vec![k(0.0, 0.0), k(1.0, 0.0), k(0.5, 1.0)], ..Default::default() }],
            initial_fill: false,
        };
        let mut body = vec![2, b'i', b'd'];
        [0, 0, 50, 200].into_iter().for_each(|v| body.u32be(v));
        body.extend(shape.write());
        let mut f = b"cush".to_vec();
        [2, 1, 4].into_iter().for_each(|v| f.u32be(v));
        "Tri\0".encode_utf16().for_each(|u| f.extend(u.to_be_bytes()));
        f.u32be(1);
        f.u32be(body.len() as u32);
        f.extend(&body);
        f.resize(f.len().next_multiple_of(4), 0);
        f
    }

    #[test]
    fn styles_have_their_name_and_effects() {
        let (list, skipped) = read_asl(&asl()).unwrap();
        assert_eq!((list.len(), skipped, list[0].0.as_str()), (1, 1, "Deep"));
        assert_eq!(list[0].1.drop_shadows[0].distance, 12.0);
        let mut s = StudioSession::new_blank("t", 4, 4, Rgba8::white());
        import(&mut s, "asl", &asl(), "Mine").unwrap().unwrap();
        dispatch(&mut s, "presets.applyStyle", &json!({"name": "deep"})).unwrap().unwrap();
        let id = s.doc.layers[0].id;
        assert_eq!(s.v5.compositor.styles[&id].drop_shadows.len(), 1);
        assert!(dispatch(&mut s, "presets.applyStyle", &json!({"index": 9})).unwrap().is_err());
        dispatch(&mut s, "presets.deleteStyle", &json!({"index": 0})).unwrap().unwrap();
        assert!(s.v5.formats.styles.is_empty());
    }

    #[test]
    fn shapes_have_their_size() {
        let (list, skipped) = read_csh(&csh()).unwrap();
        assert_eq!((list.len(), skipped, list[0].0.as_str()), (1, 0, "Tri"));
        let b = list[0].1.bounds().unwrap();
        assert!((b.w() - 200.0).abs() < 0.01 && (b.h() - 50.0).abs() < 0.01);
    }

    #[test]
    fn cut_files_give_errors() {
        for (file, read) in [(asl(), 0), (csh(), 1)] {
            for n in 0..file.len() - 4 {
                let bad = if read == 0 { read_asl(&file[..n]).is_err() } else { read_csh(&file[..n]).is_err() };
                assert!(bad, "file {read} with {n} bytes");
            }
        }
    }
}
