//! A description of the laid out elements as JSON, for tools and for the layout report.

use serde_json::{Map, Value, json};

use crate::color::Color;
use crate::el::Kind;
use crate::layout::{Item, Rect, Tree};

/// `#rrggbb`, or `#rrggbbaa` for a color that is not opaque.
pub(crate) fn hex(color: Color) -> String {
    let c = color.encoded().map(|v| (v * 255.0).round() as u8);
    let rgb = format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    if c[3] == 255 { rgb } else { format!("{rgb}{:02x}", c[3]) }
}

/// Two digits are enough for logical pixels and keep the files short.
pub(crate) fn round(v: f32) -> f64 {
    (v as f64 * 100.0).round() / 100.0
}

pub(crate) fn rect(r: &Rect) -> Value {
    json!([round(r.x), round(r.y), round(r.w), round(r.h)])
}

fn kind(item: &Item) -> &'static str {
    match item.kind {
        Kind::Box => "box",
        Kind::Text(_) => "text",
        Kind::Icon(..) => "icon",
        Kind::Canvas(_) => "canvas",
    }
}

/// All known facts about one element. Properties without a value are left out.
pub(crate) fn element(tree: &Tree, index: usize) -> Value {
    let item = &tree.items[index];
    let mut out = Map::new();
    let mut put = |name: &str, value: Value| {
        out.insert(name.to_string(), value);
    };
    put("id", json!(item.id));
    if let Some(key) = &item.key {
        put("key", json!(key));
    }
    put("kind", json!(kind(item)));
    put("rect", rect(&item.rect));
    match &item.kind {
        Kind::Text(content) => {
            put("text", json!(content));
            put("font", json!([item.font.size, item.font.weight, if item.font.mono { "mono" } else { "sans" }]));
            put("color", json!(hex(item.color)));
            if let Some(layout) = &item.text {
                put("lines", json!(layout.lines.len()));
            }
        }
        Kind::Icon(icon, _) => {
            put("icon", json!(icon.name));
            put("color", json!(hex(item.color)));
        }
        Kind::Box | Kind::Canvas(_) => {}
    }
    if let Some(fill) = item.style.fill {
        put("fill", json!(hex(fill)));
    }
    if let Some(role) = &item.role {
        put("role", json!(role));
    }
    if let Some(help) = &item.help {
        put("help", json!(help));
    }
    let h = &item.handlers;
    let events: Vec<&str> = [
        ("press", h.press.is_some()),
        ("drag", h.drag.is_some()),
        ("wheel", h.wheel.is_some()),
        ("move", h.pointer_move.is_some()),
        ("edit", h.edit.is_some()),
    ]
    .into_iter()
    .filter_map(|(name, set)| set.then_some(name))
    .collect();
    if !events.is_empty() {
        put("events", json!(events));
    }
    if item.max_scroll() > 0.0 {
        put("scroll", json!([round(item.scroll), round(item.max_scroll())]));
    }
    Value::Object(out)
}
