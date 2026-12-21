//! A small JSON Schema validator for tool arguments, tool results and command parameters.
//!
//! It supports only the keywords in [`KEYWORDS`]. A test makes sure that the schemas of all
//! tools use no other keyword.

use serde_json::{Map, Value};

/// The keywords that [`validate`] checks.
pub const KEYWORDS: &[&str] = &[
    "type",
    "enum",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "minimum",
    "maximum",
    "minItems",
    "maxItems",
    "minLength",
    "maxLength",
];

/// Checks `value` against `schema`. The error names the position of the wrong value.
pub fn validate(schema: &Value, value: &Value) -> Result<(), String> {
    check(schema, value, "")
}

fn check(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    if let Some(expected) = schema.get("type") {
        let types: Vec<&str> = match expected {
            Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
            other => other.as_str().into_iter().collect(),
        };
        if !types.iter().any(|t| has_type(value, t)) {
            let names: Vec<&str> = types.iter().map(|t| type_name(t)).collect();
            return Err(format!("{} must be {}", subject(path), names.join(" or ")));
        }
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array)
        && !options.contains(value)
    {
        let list: Vec<String> = options.iter().map(Value::to_string).collect();
        return Err(format!(
            "{} must be one of {}",
            subject(path),
            list.join(", ")
        ));
    }
    match value {
        Value::Object(object) => check_object(schema, object, path),
        Value::Array(items) => check_array(schema, items, path),
        Value::Number(_) => check_number(schema, value, path),
        Value::String(text) => check_text(schema, text, path),
        _ => Ok(()),
    }
}

fn check_object(schema: &Value, object: &Map<String, Value>, path: &str) -> Result<(), String> {
    let properties = schema.get("properties").and_then(Value::as_object);
    for key in schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let key = key.as_str().unwrap_or_default();
        if !object.contains_key(key) {
            return Err(format!("Missing `{}`", join(path, key)));
        }
    }
    for (key, item) in object {
        let inner = join(path, key);
        match (
            properties.and_then(|p| p.get(key)),
            schema.get("additionalProperties"),
        ) {
            (Some(s), _) => check(s, item, &inner)?,
            (None, Some(Value::Bool(false))) => {
                let known: Vec<&str> = properties
                    .into_iter()
                    .flatten()
                    .map(|(k, _)| k.as_str())
                    .collect();
                let known = if known.is_empty() {
                    "none".into()
                } else {
                    known.join(", ")
                };
                return Err(format!("Unknown key `{inner}`. Valid keys: {known}"));
            }
            (None, Some(s @ Value::Object(_))) => check(s, item, &inner)?,
            (None, _) => {}
        }
    }
    Ok(())
}

fn check_array(schema: &Value, items: &[Value], path: &str) -> Result<(), String> {
    let limit = |key: &str| schema.get(key).and_then(Value::as_u64);
    if let Some(n) = limit("minItems").filter(|n| (items.len() as u64) < *n) {
        return Err(format!("{} must have at least {n} items", subject(path)));
    }
    if let Some(n) = limit("maxItems").filter(|n| items.len() as u64 > *n) {
        return Err(format!("{} must have at most {n} items", subject(path)));
    }
    if let Some(s) = schema.get("items") {
        for (i, item) in items.iter().enumerate() {
            check(s, item, &format!("{path}[{i}]"))?;
        }
    }
    Ok(())
}

fn check_number(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let n = value.as_f64().unwrap_or(f64::NAN);
    let min = schema.get("minimum").and_then(Value::as_f64);
    let max = schema.get("maximum").and_then(Value::as_f64);
    if min.is_none_or(|m| n >= m) && max.is_none_or(|m| n <= m) {
        return Ok(());
    }
    let limits = match (min, max) {
        (Some(a), Some(b)) => format!("between {a} and {b}"),
        (Some(a), None) => format!("at least {a}"),
        (_, b) => format!("at most {}", b.unwrap_or(f64::MAX)),
    };
    Err(format!("{} must be {limits}", subject(path)))
}

fn check_text(schema: &Value, text: &str, path: &str) -> Result<(), String> {
    let length = text.chars().count() as u64;
    let limit = |key: &str| schema.get(key).and_then(Value::as_u64);
    if limit("minLength").is_some_and(|n| length < n) {
        return Err(format!("{} must not be empty", subject(path)));
    }
    if let Some(n) = limit("maxLength").filter(|n| length > *n) {
        return Err(format!(
            "{} must have at most {n} characters",
            subject(path)
        ));
    }
    Ok(())
}

/// JSON Schema counts a number without a fraction as an integer, also when it is written as 2.0.
fn has_type(value: &Value, name: &str) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "number" => value.is_number(),
        "integer" => {
            value.is_i64() || value.is_u64() || value.as_f64().is_some_and(|f| f.fract() == 0.0)
        }
        _ => false,
    }
}

fn type_name(name: &str) -> &str {
    match name {
        "object" => "an object",
        "array" => "an array",
        "string" => "a string",
        "boolean" => "true or false",
        "null" => "null",
        "number" => "a number",
        "integer" => "a whole number",
        other => other,
    }
}

fn subject(path: &str) -> String {
    if path.is_empty() {
        "The value".into()
    } else {
        format!("`{path}`")
    }
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.into()
    } else {
        format!("{path}.{key}")
    }
}

/// Adds each keyword of `schema` that [`validate`] does not know to `out`. Descriptive keywords
/// are not included.
#[cfg(test)]
pub fn unknown_keywords(schema: &Value, out: &mut Vec<String>) {
    let Some(object) = schema.as_object() else {
        return;
    };
    for (key, value) in object {
        match key.as_str() {
            "properties" => {
                value
                    .as_object()
                    .unwrap()
                    .values()
                    .for_each(|s| unknown_keywords(s, out));
            }
            "items" | "additionalProperties" => unknown_keywords(value, out),
            "title" | "description" | "default" => {}
            k if KEYWORDS.contains(&k) => {}
            k => out.push(k.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn correct_values_pass_and_errors_name_the_position() {
        let schema = json!({
            "type": "object",
            "properties": {
                "n": {"type": "integer", "minimum": 1, "maximum": 9},
                "f": {"type": "number", "minimum": 0.5},
                "mode": {"type": "string", "enum": ["a", "b"]},
                "name": {"type": "string", "minLength": 1, "maxLength": 3},
                "color": {"type": ["string", "array"]},
                "points": {
                    "type": "array", "minItems": 1, "maxItems": 2,
                    "items": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}
                }
            },
            "required": ["n"],
            "additionalProperties": false
        });
        for good in [
            json!({"n": 1}),
            json!({"n": 9.0, "f": 0.5, "mode": "b", "name": "äöü", "color": [1, 2, 3]}),
            json!({"n": 1, "points": [[1, 2.5], [3, 4]], "color": "#fff"}),
        ] {
            assert_eq!(validate(&schema, &good), Ok(()), "{good}");
        }
        for (bad, text) in [
            (json!([]), "The value must be an object"),
            (json!({}), "Missing `n`"),
            (json!({"n": "1"}), "`n` must be a whole number"),
            (json!({"n": 1.5}), "`n` must be a whole number"),
            (json!({"n": 0}), "`n` must be between 1 and 9"),
            (json!({"n": 1, "f": 0}), "`f` must be at least 0.5"),
            (
                json!({"n": 1, "mode": "c"}),
                "`mode` must be one of \"a\", \"b\"",
            ),
            (json!({"n": 1, "name": ""}), "`name` must not be empty"),
            (
                json!({"n": 1, "name": "abcd"}),
                "`name` must have at most 3 characters",
            ),
            (
                json!({"n": 1, "color": 5}),
                "`color` must be a string or an array",
            ),
            (
                json!({"n": 1, "points": []}),
                "`points` must have at least 1 items",
            ),
            (
                json!({"n": 1, "points": [[1, 2], [1, "x"]]}),
                "`points[1][1]` must be a number",
            ),
            (
                json!({"n": 1, "points": [[1, 2], [1]]}),
                "`points[1]` must have at least 2 items",
            ),
            (
                json!({"n": 1, "x": 5}),
                "Unknown key `x`. Valid keys: color, f, mode, n, name, points",
            ),
        ] {
            assert_eq!(validate(&schema, &bad), Err(text.to_string()), "{bad}");
        }
    }

    #[test]
    fn other_properties_are_free_or_have_a_schema() {
        assert_eq!(
            validate(&json!({"type": "object"}), &json!({"x": 1})),
            Ok(())
        );
        let typed = json!({"type": "object", "additionalProperties": {"type": "integer"}});
        assert_eq!(validate(&typed, &json!({"x": 1})), Ok(()));
        assert_eq!(
            validate(&typed, &json!({"x": "1"})),
            Err("`x` must be a whole number".into())
        );
        let empty = json!({"type": "object", "properties": {}, "additionalProperties": false});
        assert_eq!(
            validate(&empty, &json!({"x": 1})),
            Err("Unknown key `x`. Valid keys: none".into())
        );
    }
}
