//! The values of a document that an expression can read.

use serde_json::{Value, json};

use super::expr::{Expr, Scope, Val, Values};
use crate::rt_core::color::{BitDepth, ColorMode};
use crate::rt_core::doc::{Document, Layer, LayerKind};
use crate::rt_core::raster::Mask8;
use crate::session::StudioSession;

/// The names of the document, the selection and the active layer, with a short help text.
pub const NAMES: &[(&str, &str)] = &[
    ("doc.name", "file name without its extension"),
    ("doc.width", "width in pixels"),
    ("doc.height", "height in pixels"),
    ("doc.ppi", "resolution in pixels per inch"),
    ("doc.megapixels", "number of pixels in millions"),
    ("doc.ratio", "width divided by height"),
    ("doc.orientation", "'landscape', 'portrait' or 'square'"),
    ("doc.mode", "'RGB', 'Gray', 'CMYK', 'Lab', 'Indexed' or 'Bitmap'"),
    ("doc.depth", "bits for each channel: 8, 16 or 32"),
    ("doc.layers", "number of layers"),
    ("doc.saved", "true when the document has no unsaved change"),
    ("doc.hasSelection", "true or false"),
    ("doc.hasAlpha", "true when the document has a saved alpha channel"),
    ("selection.x", "left edge in pixels"),
    ("selection.y", "top edge in pixels"),
    ("selection.width", "width in pixels"),
    ("selection.height", "height in pixels"),
    ("layer.name", "name of the active layer"),
    ("layer.kind", "'pixel', 'group', 'adjustment', 'fill', 'type', 'shape' or 'smartObject'"),
    ("layer.index", "position from the bottom, from 1"),
    ("layer.x", "left edge of the visible pixels"),
    ("layer.y", "top edge of the visible pixels"),
    ("layer.width", "width of the visible pixels"),
    ("layer.height", "height of the visible pixels"),
    ("layer.opacity", "0 to 100"),
    ("layer.fill", "fill opacity, 0 to 100"),
    ("layer.blend", "name of the blend mode"),
    ("layer.visible", "true or false"),
    ("layer.locked", "true when the pixels or the complete layer are locked"),
    ("layer.clipped", "true for a layer in a clipping mask"),
    ("layer.hasMask", "true or false"),
    ("layer.hasVectorMask", "true or false"),
    ("layer.hasEffects", "true when a layer effect is on"),
    ("layer.isBackground", "true for the lowest layer with a locked position or the name Background"),
];

/// The values of the session. `extra` has values of the caller, for example `loop.index`.
pub struct SessionScope<'a> {
    pub session: &'a StudioSession,
    pub extra: Values,
}

impl<'a> SessionScope<'a> {
    pub fn new(session: &'a StudioSession) -> Self {
        Self { session, extra: Values::default() }
    }

    pub fn with(mut self, name: impl Into<String>, v: Val) -> Self {
        self.extra.set(name, v);
        self
    }
}

impl Scope for SessionScope<'_> {
    fn value(&self, name: &str) -> Option<Result<Val, String>> {
        if let Some(v) = self.extra.value(name) {
            return Some(v);
        }
        let s = self.session;
        let layer = s.doc.layers.get(s.active_layer_idx());
        if let Some(key) = name.strip_prefix("doc.") {
            return doc_value(s, key).map(Ok);
        }
        if let Some(key) = name.strip_prefix("layer.") {
            NAMES.iter().find(|n| n.0 == name)?;
            return Some(match layer {
                Some(l) => layer_value(s, l, key).ok_or_else(|| format!("Unknown name `{name}`")),
                None => Err("The document has no layer".into()),
            });
        }
        if let Some(key) = name.strip_prefix("selection.") {
            if !matches!(key, "x" | "y" | "width" | "height") {
                return None;
            }
            if !s.doc.has_selection {
                return Some(Err(format!("`{name}` has no value, because the document has no selection. Use `doc.hasSelection` first.")));
            }
            let (x, y, w, h) = mask_bounds(&s.doc.selection).unwrap_or((0, 0, 0, 0));
            return Some(Ok(Val::num(match key {
                "x" => x,
                "y" => y,
                "width" => w,
                _ => h,
            })));
        }
        None
    }

    fn names(&self) -> Vec<String> {
        NAMES.iter().map(|n| n.0.to_string()).chain(self.extra.names()).collect()
    }
}

/// The names `layer.*` for one layer that is not the active one.
pub fn layer_values(s: &StudioSession, index: usize) -> Values {
    let mut out = Values::default();
    let Some(l) = s.doc.layers.get(index) else { return out };
    for (name, _) in NAMES {
        if let Some(v) = name.strip_prefix("layer.").and_then(|key| layer_value(s, l, key)) {
            out.set(*name, v);
        }
    }
    out.set("layer.index", Val::num(index as f64 + 1.0));
    out.set("name", Val::text(String::from_utf8_lossy(&l.name)));
    out
}

fn doc_value(s: &StudioSession, key: &str) -> Option<Val> {
    let d = &s.doc;
    Some(match key {
        "name" => Val::text(stem(&s.title)),
        "width" => Val::num(d.w),
        "height" => Val::num(d.h),
        "ppi" => Val::num(d.ppi),
        "megapixels" => Val::num(d.w as f64 * d.h as f64 / 1.0e6),
        "ratio" => Val::num(d.w as f64 / d.h.max(1) as f64),
        "orientation" => Val::text(orientation(d)),
        "mode" => Val::text(crate::color_modes::color_mode_label(mode_of(s))),
        "depth" => Val::num(match depth_of(s) {
            BitDepth::U8 => 8,
            BitDepth::U16 | BitDepth::F16 => 16,
            BitDepth::F32 => 32,
        }),
        "layers" => Val::num(d.layers.len() as f64),
        "saved" => Val::Bool(!s.dirty),
        "hasSelection" => Val::Bool(d.has_selection),
        "hasAlpha" => Val::Bool(!s.alpha_channels.is_empty()),
        _ => return None,
    })
}

fn layer_value(s: &StudioSession, l: &Layer, key: &str) -> Option<Val> {
    let percent = |v: u8| Val::num((v as f64 * 100.0 / 255.0).round());
    Some(match key {
        "name" => Val::text(String::from_utf8_lossy(&l.name)),
        "kind" => Val::text(kind_name(l.kind)),
        "index" => Val::num(s.active_layer_idx() as f64 + 1.0),
        "x" | "y" | "width" | "height" => {
            let (x, y, w, h) = layer_bounds(&s.doc, l);
            Val::num(match key {
                "x" => x as f64,
                "y" => y as f64,
                "width" => w as f64,
                _ => h as f64,
            })
        }
        "opacity" => percent(l.opacity),
        "fill" => percent(l.fill_opacity),
        "blend" => Val::text(crate::studio5::blend::name(l.blend)),
        "visible" => Val::Bool(l.flags.visible),
        "locked" => Val::Bool(l.flags.locked_all || l.flags.locked_pixels),
        "clipped" => Val::Bool(l.flags.clipped),
        "hasMask" => Val::Bool(l.has_mask),
        "hasVectorMask" => Val::Bool(s.vector_masks.contains_key(&l.id)),
        "hasEffects" => Val::Bool(has_effects(s, l)),
        "isBackground" => Val::Bool(is_background(&s.doc, l)),
        _ => return None,
    })
}

/// The text before the last dot of a file name. A name that starts with a dot stays complete.
pub fn stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i > 0 => &name[..i],
        _ => name,
    }
}

pub fn orientation(d: &Document) -> &'static str {
    match d.w.cmp(&d.h) {
        std::cmp::Ordering::Greater => "landscape",
        std::cmp::Ordering::Less => "portrait",
        std::cmp::Ordering::Equal => "square",
    }
}

/// The color mode. The base keeps it in the session and in the document. A file can set only
/// the document, so the value that is not the default wins.
pub fn mode_of(s: &StudioSession) -> ColorMode {
    if s.color_mode != ColorMode::Rgb { s.color_mode } else { s.doc.mode }
}

pub fn depth_of(s: &StudioSession) -> BitDepth {
    if s.bit_depth != BitDepth::U8 { s.bit_depth } else { s.doc.depth }
}

pub const KINDS: &[&str] = &["pixel", "group", "adjustment", "fill", "type", "shape", "smartObject"];

pub fn kind_name(k: LayerKind) -> &'static str {
    KINDS[k.to_u8() as usize % KINDS.len()]
}

pub fn has_effects(s: &StudioSession, l: &Layer) -> bool {
    l.effects.has_any() || s.ext_styles.get(&l.id).is_some_and(|e| e.has_any()) || s.v5.compositor.styles.get(&l.id).is_some_and(style_is_on)
}

fn style_is_on(st: &crate::studio5::compositor::style::LayerStyle) -> bool {
    st.enabled
        && (!st.drop_shadows.is_empty()
            || !st.inner_shadows.is_empty()
            || st.outer_glow.is_some()
            || st.inner_glow.is_some()
            || st.bevel.is_some()
            || st.satin.is_some()
            || !st.overlays.is_empty()
            || !st.strokes.is_empty())
}

pub fn is_background(d: &Document, l: &Layer) -> bool {
    d.layers.first().is_some_and(|f| f.id == l.id) && (l.flags.locked_position || l.name.eq_ignore_ascii_case(b"Background"))
}

/// The box around all values above 0: x, y, width, height.
pub fn mask_bounds(m: &Mask8) -> Option<(u32, u32, u32, u32)> {
    let w = m.w.max(1) as usize;
    let (mut x0, mut x1, mut y0, mut y1) = (usize::MAX, 0, usize::MAX, 0);
    for (y, row) in m.data.chunks_exact(w).enumerate() {
        let Some(first) = row.iter().position(|v| *v > 0) else { continue };
        let last = row.iter().rposition(|v| *v > 0).unwrap_or(first);
        x0 = x0.min(first);
        x1 = x1.max(last);
        y0 = y0.min(y);
        y1 = y;
    }
    (y0 != usize::MAX).then(|| (x0 as u32, y0 as u32, (x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32))
}

/// The box around the pixels of a layer that are not transparent, in document coordinates. A
/// layer without pixels has the size of the document. An empty layer has the size 0.
pub fn layer_bounds(d: &Document, l: &Layer) -> (i32, i32, u32, u32) {
    if !l.has_pixels {
        return (0, 0, d.w, d.h);
    }
    let r = l.pixels.opaque_bounds();
    if r.is_empty() {
        (l.offset_x, l.offset_y, 0, 0)
    } else {
        (l.offset_x.saturating_add(r.x as i32), l.offset_y.saturating_add(r.y as i32), r.w, r.h)
    }
}

/// A JSON number. A whole result becomes an integer, because many commands accept only this.
pub fn json_number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9.0e15 { json!(n as i64) } else { json!(n) }
}

/// Replaces `{"expr": "…"}` by the value of the expression, and `{"int": "…"}` by the nearest
/// whole number. The objects can be at any level of the parameters.
pub fn resolve(params: &Value, scope: &dyn Scope) -> Result<Value, String> {
    resolve_at(params, scope, 0)
}

fn resolve_at(v: &Value, scope: &dyn Scope, depth: usize) -> Result<Value, String> {
    if depth > 64 {
        return Err("The parameters have more than 64 levels".into());
    }
    Ok(match v {
        Value::Object(o) => {
            if o.len() == 1 {
                if let Some(Value::String(e)) = o.get("expr") {
                    return Ok(match Expr::parse(e)?.eval(scope)? {
                        Val::Num(n) => json_number(n),
                        other => other.to_json(),
                    });
                }
                if let Some(Value::String(e)) = o.get("int") {
                    return Ok(json_number(Expr::parse(e)?.number(scope)?.round()));
                }
            }
            let mut out = serde_json::Map::new();
            for (k, v) in o {
                out.insert(k.clone(), resolve_at(v, scope, depth + 1).map_err(|e| format!("`{k}`: {e}"))?);
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(|v| resolve_at(v, scope, depth + 1)).collect::<Result<_, _>>()?),
        other => other.clone(),
    })
}

/// Returns true when the parameters have an expression.
pub fn has_expression(v: &Value) -> bool {
    match v {
        Value::Object(o) => (o.len() == 1 && (o.get("expr").or(o.get("int"))).is_some_and(|v| v.is_string())) || o.values().any(has_expression),
        Value::Array(a) => a.iter().any(has_expression),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::geom::Rect;

    fn session() -> StudioSession {
        let mut s = StudioSession::new_blank("Holiday.2024.png", 200, 100, Rgba8::white());
        let mut l = Layer::new_raster(0, "Fleur é".as_bytes(), 50, 40, Rgba8::transparent());
        l.pixels.fill_rect(Rect::new(10, 5, 20, 30), Rgba8::black());
        l.offset_x = -4;
        l.offset_y = 7;
        l.opacity = 128;
        l.has_mask = true;
        s.doc.add_layer(l);
        s
    }

    fn ev(s: &StudioSession, e: &str) -> Result<Val, String> {
        Expr::parse(e)?.eval(&SessionScope::new(s))
    }

    #[test]
    fn document_and_layer_values() {
        let mut s = session();
        for (e, want) in [
            ("doc.name", Val::text("Holiday.2024")),
            ("doc.width * 1000 + doc.height", Val::Num(200100.0)),
            ("doc.orientation", Val::text("landscape")),
            ("doc.mode", Val::text("RGB")),
            ("doc.depth", Val::Num(8.0)),
            ("doc.layers", Val::Num(2.0)),
            ("doc.ratio", Val::Num(2.0)),
            ("doc.megapixels", Val::Num(0.02)),
            ("doc.hasSelection", Val::Bool(false)),
            ("layer.name", Val::text("Fleur é")),
            ("layer.kind", Val::text("pixel")),
            ("layer.index", Val::Num(2.0)),
            ("layer.x", Val::Num(6.0)),
            ("layer.y", Val::Num(12.0)),
            ("layer.width", Val::Num(20.0)),
            ("layer.height", Val::Num(30.0)),
            ("layer.opacity", Val::Num(50.0)),
            ("layer.hasMask and not layer.locked", Val::Bool(true)),
            ("layer.blend = 'normal'", Val::Bool(true)),
            ("layer.isBackground", Val::Bool(false)),
        ] {
            assert_eq!(ev(&s, e), Ok(want), "{e}");
        }
        assert!(ev(&s, "selection.width").unwrap_err().contains("no selection"));
        s.dispatch("select.rect", &json!({"x": 20, "y": 10, "w": 30, "h": 40})).unwrap();
        assert_eq!(ev(&s, "selection.x * 1000000 + selection.y * 10000 + selection.width * 100 + selection.height"), Ok(Val::Num(20103040.0)));
        assert_eq!(ev(&s, "doc.hasSelection"), Ok(Val::Bool(true)));
        assert!(ev(&s, "layer.size").unwrap_err().contains("layer.width"));
        assert!(ev(&s, "doc.nothing").unwrap_err().contains("doc.width"));
        // Each name in the list has a value.
        for (name, _) in NAMES {
            ev(&s, name).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        s.doc.layers.clear();
        assert!(ev(&s, "layer.name").unwrap_err().contains("no layer"));
    }

    #[test]
    fn parameters_can_have_expressions_at_any_level() {
        let s = session();
        let p = json!({"w": {"expr": "doc.width / 2"}, "r": {"expr": "doc.width / 3"}, "i": {"int": "doc.width / 3"}, "list": [1, {"int": "2.6"}, {"a": {"expr": "doc.mode"}}], "keep": {"expr": "x", "other": 1}});
        let out = resolve(&p, &SessionScope::new(&s)).unwrap();
        assert_eq!(out["w"], json!(100));
        assert!(out["w"].is_i64() || out["w"].is_u64());
        assert!((out["r"].as_f64().unwrap() - 66.6667).abs() < 0.001);
        assert_eq!(out["i"], json!(67));
        assert_eq!(out["list"], json!([1, 3, {"a": "RGB"}]));
        assert_eq!(out["keep"], json!({"expr": "x", "other": 1}));
        assert!(has_expression(&p) && !has_expression(&out));
        assert!(resolve(&json!({"w": {"expr": "nope"}}), &SessionScope::new(&s)).unwrap_err().starts_with("`w`: Unknown name"));
        assert!(resolve(&json!({"w": {"int": "'a'"}}), &SessionScope::new(&s)).is_err());
    }

    #[test]
    fn mask_bounds_are_exact() {
        let mut m = Mask8::new(9, 7, 0);
        assert_eq!(mask_bounds(&m), None);
        m.set(8, 6, 1);
        assert_eq!(mask_bounds(&m), Some((8, 6, 1, 1)));
        m.set(2, 3, 255);
        assert_eq!(mask_bounds(&m), Some((2, 3, 7, 4)));
    }
}
