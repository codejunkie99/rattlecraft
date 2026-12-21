//! Readers for the parameters that the commands of this area have in common.

use std::collections::HashSet;
use std::ops::RangeInclusive;

use serde_json::Value;

use crate::session::StudioSession;
use crate::studio5::params::Params;

/// Reads a number in double precision. Positions on a large canvas with fractions need more
/// digits than `f32` has.
pub fn number(p: Params, key: &str, default: f64, range: RangeInclusive<f64>) -> Result<f64, String> {
    Ok(opt_number(p, key, range)?.unwrap_or(default))
}

pub fn opt_number(p: Params, key: &str, range: RangeInclusive<f64>) -> Result<Option<f64>, String> {
    let Some(v) = p.get(key) else { return Ok(None) };
    let n = v.as_f64().ok_or_else(|| format!("`{key}` must be a number"))?;
    if n.is_finite() && range.contains(&n) {
        Ok(Some(n))
    } else {
        Err(format!("`{key}` must be between {} and {}", range.start(), range.end()))
    }
}

/// Reads one of `options` and gives its index. The comparison ignores the case.
pub fn choice(p: Params, key: &str, options: &[&str], default: usize) -> Result<usize, String> {
    let Some(s) = p.str(key)? else { return Ok(default) };
    options
        .iter()
        .position(|o| o.eq_ignore_ascii_case(s.trim()))
        .ok_or_else(|| format!("`{key}` must be one of: {}", options.join(", ")))
}

/// Reads an id. 0 means that the caller gives no id, because a dialog sends 0 by default.
pub fn opt_id(p: Params, key: &str) -> Result<Option<u32>, String> {
    match p.get(key) {
        None => Ok(None),
        Some(v) if v.as_u64() == Some(0) => Ok(None),
        Some(v) => id_value(v).map(Some).ok_or_else(|| format!("`{key}` must be an id (a whole number above 0)")),
    }
}

pub fn required_id(p: Params, key: &str) -> Result<u32, String> {
    opt_id(p, key)?.ok_or_else(|| format!("Missing `{key}`"))
}

fn id_value(v: &Value) -> Option<u32> {
    v.as_u64().filter(|&n| n > 0).and_then(|n| u32::try_from(n).ok())
}

/// Reads a list of ids: `[3, 5]`, or the text `"3, 5"` from a dialog. Empty text means that
/// the caller gives no list. Each id is in the result one time.
pub fn opt_ids(p: Params, key: &str) -> Result<Option<Vec<u32>>, String> {
    let wrong = || format!("`{key}` must be a list of ids such as [3, 5] or \"3, 5\"");
    let ids: Vec<Option<u32>> = match p.get(key) {
        None => return Ok(None),
        Some(Value::String(s)) if s.trim().is_empty() => return Ok(None),
        Some(Value::String(s)) => s
            .split([',', ' ', ';'])
            .filter(|t| !t.is_empty())
            .map(|t| t.parse::<u32>().ok().filter(|&n| n > 0))
            .collect(),
        Some(Value::Array(list)) => list.iter().map(id_value).collect(),
        Some(_) => return Err(wrong()),
    };
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let id = id.ok_or_else(wrong)?;
        if seen.insert(id) {
            out.push(id);
        }
    }
    Ok(Some(out))
}

/// The layers that a command works on: `ids`, `id`, or the active layer.
pub fn layer_ids(session: &StudioSession, p: Params) -> Result<Vec<u32>, String> {
    let ids = match (opt_ids(p, "ids")?, opt_id(p, "id")?) {
        (Some(_), Some(_)) => return Err("Use `ids` or `id`, not both".into()),
        (Some(ids), None) if ids.is_empty() => return Err("`ids` must contain at least one layer id".into()),
        (Some(ids), None) => ids,
        (None, Some(id)) => vec![id],
        (None, None) => match session.doc.layers.get(session.active_layer_idx()) {
            Some(l) => vec![l.id],
            None => return Err("The document has no layer".into()),
        },
    };
    let known: HashSet<u32> = session.doc.layers.iter().map(|l| l.id).collect();
    match ids.iter().find(|id| !known.contains(id)) {
        Some(id) => Err(format!("The document has no layer with the id {id}")),
        None => Ok(ids),
    }
}

/// Reads a color without alpha.
pub fn opt_rgb(p: Params, key: &str) -> Result<Option<[u8; 3]>, String> {
    if !p.has(key) {
        return Ok(None);
    }
    let c = p.color(key, crate::rt_core::color::Rgba8::black())?;
    Ok(Some([c.r, c.g, c.b]))
}

/// A number for a message or a label: at most `digits` decimals and no zeros at the end.
pub fn plain(v: f64, digits: usize) -> String {
    let s = format!("{v:.digits$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { &s };
    if s == "-0" { "0".into() } else { s.into() }
}

/// Rounds a result for JSON, so that a caller sees 33.3333 and not 33.333333333333336.
pub fn neat(v: f64) -> f64 {
    let r = (v * 1e4).round() / 1e4;
    if r == 0.0 { 0.0 } else { r }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::layout::testkit::*;
    use serde_json::json;

    #[test]
    fn numbers_ids_and_choices_reject_wrong_input() {
        let v = json!({"n": 0.1, "big": 1e300, "s": "x", "ids": [3, 3, 1], "bad": [1, -2], "zero": 0, "c": " RIGHT "});
        let p = Params(&v);
        assert_eq!(number(p, "n", 0.0, 0.0..=1.0), Ok(0.1));
        assert_eq!(number(p, "none", 7.0, 0.0..=1.0), Ok(7.0));
        assert!(number(p, "big", 0.0, 0.0..=1.0).unwrap_err().contains("between 0 and 1"));
        assert!(number(p, "s", 0.0, 0.0..=1.0).unwrap_err().contains("`s` must be a number"));
        assert_eq!(opt_ids(p, "ids"), Ok(Some(vec![3, 1])));
        assert!(opt_ids(p, "bad").unwrap_err().contains("`bad`"));
        assert_eq!(opt_ids(Params(&json!({"ids": " 7, 5 7 "})), "ids"), Ok(Some(vec![7, 5])));
        assert_eq!(opt_ids(Params(&json!({"ids": ""})), "ids"), Ok(None));
        assert!(opt_ids(Params(&json!({"ids": "7, x"})), "ids").is_err());
        assert!(opt_ids(Params(&json!({"ids": 7})), "ids").is_err());
        assert_eq!(opt_id(p, "zero"), Ok(None));
        assert!(opt_id(p, "n").is_err());
        assert_eq!(choice(p, "c", &["left", "right"], 0), Ok(1));
        assert!(choice(p, "s", &["left", "right"], 0).unwrap_err().contains("left, right"));
    }

    #[test]
    fn layer_ids_default_to_the_active_layer() {
        let mut s = session(10, 10);
        let id = add_box(&mut s, "a", crate::studio5::layout::geom::IRect::new(0, 0, 2, 2), 0);
        assert_eq!(layer_ids(&s, Params(&json!({}))), Ok(vec![id]));
        assert_eq!(layer_ids(&s, Params(&json!({"id": 1}))), Ok(vec![1]));
        assert!(layer_ids(&s, Params(&json!({"ids": [1, 77]}))).unwrap_err().contains("77"));
        assert!(layer_ids(&s, Params(&json!({"ids": []}))).is_err());
        assert!(layer_ids(&s, Params(&json!({"ids": [1], "id": 1}))).is_err());
        s.doc.layers.clear();
        assert!(layer_ids(&s, Params(&json!({}))).is_err());
    }

    #[test]
    fn numbers_have_no_zeros_at_the_end() {
        assert_eq!(plain(2.5, 3), "2.5");
        assert_eq!(plain(2.0, 3), "2");
        assert_eq!(plain(-0.0001, 2), "0");
        assert_eq!(plain(1200.0, 0), "1200");
        assert_eq!(neat(1.0 / 3.0), 0.3333);
        assert!(neat(-0.00001).is_sign_positive());
    }
}
