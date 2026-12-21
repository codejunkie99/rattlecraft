//! Parameters of the commands in the base catalog.
//!
//! The Studio v5 areas describe their parameters with `ParamSpec`. The base commands in
//! `session.rs` read their parameters without a description, so this table describes them.
//! An area that overrides a base command replaces the description here.

use std::sync::LazyLock;

use serde_json::{Map, Value};

static TABLE: LazyLock<Map<String, Value>> =
    LazyLock::new(|| serde_json::from_str(include_str!("base_params.json")).unwrap_or_default());

/// The object with `properties` and `required` of a base command. `None` means that the
/// command has no parameters.
pub fn get(id: &str) -> Option<&'static Value> {
    TABLE.get(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::schema;
    use crate::session::COMMAND_CATALOG;

    #[test]
    fn the_table_describes_base_commands_with_valid_defaults() {
        assert!(TABLE.len() > 90);
        for (id, entry) in TABLE.iter() {
            assert!(
                COMMAND_CATALOG.iter().any(|c| c.id == id),
                "{id} is not a base command"
            );
            let properties = entry["properties"].as_object().unwrap();
            assert!(!properties.is_empty(), "{id}");
            let mut unknown = Vec::new();
            for (key, property) in properties {
                assert!(property["title"].is_string(), "{id} {key}");
                schema::unknown_keywords(property, &mut unknown);
                if let Some(default) = property.get("default") {
                    assert_eq!(schema::validate(property, default), Ok(()), "{id} {key}");
                }
            }
            assert!(unknown.is_empty(), "{id} {unknown:?}");
            for key in entry
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                assert!(properties.contains_key(key.as_str().unwrap()), "{id} {key}");
            }
        }
    }
}
