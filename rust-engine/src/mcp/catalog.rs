//! Descriptions of the commands for clients: parameters as JSON Schema, and a text search.

use serde_json::{Map, Value, json};

use super::base_params;
use crate::session::{CommandSpec, command_catalog};
use crate::studio5::{
    self,
    params::{ParamSpec, Unit},
};

/// Finds a command by its exact id.
pub fn find(id: &str) -> Option<&'static CommandSpec> {
    command_catalog().iter().find(|c| c.id == id)
}

/// True if a Studio v5 area implements the command. The area checks the parameters itself.
pub fn is_area_command(id: &str) -> bool {
    studio5::area_of(id).is_some()
}

/// True if [`input_schema`] has all parameters of the command. An area can have a command
/// without a parameter description.
pub fn has_complete_schema(id: &str) -> bool {
    !is_area_command(id) || !studio5::params(id).is_empty()
}

/// The parameters of a command as a JSON Schema object.
pub fn input_schema(id: &str) -> Value {
    if !is_area_command(id) {
        let mut schema = json!({"type": "object", "properties": {}});
        if let Some(Value::Object(entry)) = base_params::get(id) {
            for (key, value) in entry {
                schema[key] = value.clone();
            }
        }
        return schema;
    }
    describe_params(studio5::params(id))
}

fn describe_params(specs: &[ParamSpec]) -> Value {
    let mut properties = Map::new();
    for spec in specs {
        let mut property = spec.json_schema();
        let unit = match spec.unit {
            Unit::None => None,
            Unit::Pixels => Some("In pixels"),
            Unit::Percent => Some("In percent"),
            Unit::Degrees => Some("In degrees"),
        };
        if let Some(text) = unit
            && property.get("description").is_none()
        {
            property["description"] = json!(text);
        }
        properties.insert(spec.key.into(), property);
    }
    json!({"type": "object", "properties": properties})
}

/// A command as JSON, with or without the schema of its parameters.
pub fn describe(spec: &CommandSpec, with_schema: bool) -> Value {
    let mut value = json!({
        "id": spec.id,
        "label": spec.label,
        "menu": spec.menu,
        "shortcut": spec.shortcut,
        "description": spec.description,
    });
    if with_schema {
        value["inputSchema"] = input_schema(spec.id);
    }
    value
}

/// The commands of one menu, or all commands. The menu name ignores upper and lower case.
pub fn list(menu: Option<&str>) -> Vec<&'static CommandSpec> {
    command_catalog()
        .iter()
        .filter(|c| menu.is_none_or(|m| same_text(c.menu, m)))
        .collect()
}

/// The menu names in catalog order.
pub fn menus() -> Vec<&'static str> {
    let mut out: Vec<&str> = Vec::new();
    for c in command_catalog() {
        if !out.contains(&c.menu) {
            out.push(c.menu);
        }
    }
    out
}

/// Finds the commands that match the words of `query`, best match first. A command that
/// matches more words comes before a command that matches fewer words. An empty query matches
/// all commands of the menu.
pub fn search(query: &str, menu: Option<&str>) -> Vec<&'static CommandSpec> {
    let words = split_words(query);
    if words.is_empty() && query.trim().is_empty() {
        return list(menu);
    }
    let mut found: Vec<(u32, &'static CommandSpec)> = list(menu)
        .into_iter()
        .filter_map(|c| Some((score(c, query.trim(), &words)?, c)))
        .collect();
    // The sort is stable, so equal commands keep the order of the catalog.
    found.sort_by_key(|(points, _)| std::cmp::Reverse(*points));
    found.into_iter().map(|(_, c)| c).collect()
}

/// Ids that are similar to an unknown id, for an error message.
pub fn similar(id: &str) -> Vec<&'static str> {
    let wanted = split_words(id).len();
    let enough = |c: &&CommandSpec| {
        let own = split_words(c.id);
        split_words(id).iter().filter(|w| own.contains(w)).count() * 2 >= wanted
    };
    search(id, None)
        .into_iter()
        .filter(enough)
        .take(3)
        .map(|c| c.id)
        .collect()
}

/// Words that users write for a word in the catalog.
const SYNONYMS: &[(&str, &str)] = &[
    ("colour", "color"),
    ("desaturate", "saturation"),
    ("erase", "clear"),
    ("greyscale", "grayscale"),
    ("grey", "gray"),
    ("mirror", "flip"),
    ("resize", "size"),
    ("text", "type"),
];

fn score(c: &CommandSpec, query: &str, words: &[String]) -> Option<u32> {
    if same_text(c.id, query) {
        return Some(u32::MAX);
    }
    let (id, label) = (split_words(c.id), split_words(c.label));
    let (menu, description) = (split_words(c.menu), split_words(c.description));
    let joined = c.id.to_lowercase();
    let points_of = |word: &str| {
        let equal = |list: &[String]| list.iter().any(|w| w == word);
        let starts = |list: &[String]| word.len() >= 2 && list.iter().any(|w| w.starts_with(word));
        if equal(&label) {
            10
        } else if equal(&id) {
            8
        } else if starts(&label) {
            6
        } else if starts(&id) {
            5
        } else if equal(&menu) {
            4
        } else if equal(&description) {
            3
        } else if starts(&description) {
            2
        } else {
            u32::from(word.len() >= 3 && joined.contains(word))
        }
    };
    let mut total = 0;
    for word in words {
        let direct = points_of(word);
        let other = SYNONYMS
            .iter()
            .filter(|(from, _)| from == word)
            .map(|(_, to)| points_of(to));
        let points = other.fold(direct, u32::max);
        if points > 0 {
            total += 100 + points;
        }
    }
    if total > 0 && same_text(c.label.trim_end_matches('…'), query) {
        total += 50;
    }
    (total > 0).then_some(total)
}

/// Splits text into words in lower case. A change from a small letter to a capital letter
/// starts a new word, so `gaussianBlur` gives `gaussian` and `blur`.
fn split_words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut previous = ' ';
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            let starts =
                !previous.is_alphanumeric() || (ch.is_uppercase() && previous.is_lowercase());
            if starts {
                out.push(String::new());
            }
            if let Some(word) = out.last_mut() {
                word.extend(ch.to_lowercase());
            }
        }
        previous = ch;
    }
    out
}

fn same_text(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::schema;

    fn ids(found: Vec<&CommandSpec>) -> Vec<&str> {
        found.iter().map(|c| c.id).collect()
    }

    #[test]
    fn every_command_has_a_valid_schema() {
        for c in command_catalog() {
            let schema = input_schema(c.id);
            assert_eq!(schema["type"], "object", "{}", c.id);
            let mut unknown = Vec::new();
            schema::unknown_keywords(&schema, &mut unknown);
            assert!(unknown.is_empty(), "{} {unknown:?}", c.id);
            for (key, p) in schema["properties"].as_object().unwrap() {
                if let Some(default) = p.get("default") {
                    assert_eq!(schema::validate(p, default), Ok(()), "{} {key}", c.id);
                }
            }
        }
    }

    #[test]
    fn schemas_come_from_the_base_table_and_from_the_areas() {
        if !is_area_command("image.adjustments.levels") {
            let levels = input_schema("image.adjustments.levels");
            assert_eq!(levels["properties"]["gamma_x100"]["maximum"], 999);
        }
        for c in command_catalog() {
            let schema = input_schema(c.id);
            for p in studio5::params(c.id) {
                assert_eq!(schema["properties"][p.key]["title"], p.label, "{}", c.id);
            }
        }
        let specs = [
            ParamSpec::int("radius", "Radius", Unit::Pixels, 1, 9, 3),
            ParamSpec::float("angle", "Angle", Unit::Degrees, -1.5, 1.5, 0.5),
            ParamSpec::file("path", "File", &["obj"], false),
        ];
        let properties = &describe_params(&specs)["properties"];
        assert_eq!(properties["radius"]["description"], "In pixels");
        assert_eq!(properties["angle"]["description"], "In degrees");
        assert_eq!(properties["path"]["description"], "Input path");
        assert_eq!(
            (
                &properties["radius"]["maximum"],
                &properties["angle"]["default"]
            ),
            (&json!(9), &json!(0.5))
        );
    }

    #[test]
    fn search_puts_the_best_match_first() {
        assert_eq!(
            ids(search("filter.blur.gaussianBlur", None))[0],
            "filter.blur.gaussianBlur"
        );
        assert_eq!(
            ids(search("FILTER.BLUR.GAUSSIANBLUR", None))[0],
            "filter.blur.gaussianBlur"
        );
        assert_eq!(
            ids(search("gaussian blur", None))[0],
            "filter.blur.gaussianBlur"
        );
        assert_eq!(ids(search("gauss", None))[0], "filter.blur.gaussianBlur");
        assert_eq!(ids(search("resize image", None))[0], "image.imageSize");
        assert_eq!(ids(search("levels", None))[0], "image.adjustments.levels");
        assert!(ids(search("blur", None)).len() >= 4);
        assert!(search("zzzz qqqq", None).is_empty());
        assert!(
            search("…", None).is_empty(),
            "a query without a word matches nothing"
        );
    }

    #[test]
    fn a_menu_limits_the_result() {
        let filters = list(Some("filter"));
        assert!(!filters.is_empty() && filters.iter().all(|c| c.menu == "Filter"));
        assert_eq!(search("", Some("Filter")).len(), filters.len());
        assert_eq!(search(" ", None).len(), command_catalog().len());
        assert!(list(Some("no such menu")).is_empty());
        assert!(menus().contains(&"Filter"));
    }

    #[test]
    fn an_unknown_id_gives_similar_ids() {
        assert_eq!(
            similar("filter.gaussianBlur")[0],
            "filter.blur.gaussianBlur"
        );
        assert_eq!(similar("image.levels")[0], "image.adjustments.levels");
        assert!(similar("").len() <= 3);
        assert!(similar("xyzzy").is_empty());
    }

    #[test]
    fn words_split_at_capital_letters_and_signs() {
        assert_eq!(
            split_words("image.imageRotation.90CW"),
            ["image", "image", "rotation", "90cw"]
        );
        assert_eq!(split_words("Über-Größe…"), ["über", "größe"]);
        assert!(split_words("…").is_empty());
    }
}
