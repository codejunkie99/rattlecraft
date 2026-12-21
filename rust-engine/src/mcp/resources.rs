//! The resources of the MCP server: the state of the document and the command catalog.

use serde_json::{Value, json};

use super::preview::{self, Background, Options};
use super::protocol::{INTERNAL_ERROR, RESOURCE_NOT_FOUND, RpcError, Version};
use super::{catalog, document, formats};
use crate::session::{StudioSession, command_catalog};

const JSON: &str = "application/json";
const COMMAND_PREFIX: &str = "rattlecraft://commands/";

struct Resource {
    uri: &'static str,
    name: &'static str,
    title: &'static str,
    description: &'static str,
    mime: &'static str,
    /// True if the content changes when the document changes.
    live: bool,
}

const RESOURCES: &[Resource] = &[
    Resource {
        uri: "rattlecraft://document",
        name: "document",
        title: "Document state",
        description: "The size, the color mode, the selection, the history, the layers and the histogram",
        mime: JSON,
        live: true,
    },
    Resource {
        uri: "rattlecraft://document/layers",
        name: "layers",
        title: "Layer tree",
        description: "The layers and groups in the order of the layer panel",
        mime: JSON,
        live: true,
    },
    Resource {
        uri: "rattlecraft://document/preview",
        name: "preview",
        title: "Document preview",
        description: "The document as a PNG image with a longest side of at most 1024 pixels",
        mime: "image/png",
        live: true,
    },
    Resource {
        uri: "rattlecraft://commands",
        name: "commands",
        title: "Command catalog",
        description: "All commands with the JSON Schema of their parameters",
        mime: JSON,
        live: false,
    },
    Resource {
        uri: "rattlecraft://formats",
        name: "formats",
        title: "File formats",
        description: "The file formats that the engine reads and writes",
        mime: JSON,
        live: false,
    },
];

/// The result of `resources/list`.
pub fn list(version: Version) -> Value {
    let describe = |r: &Resource| {
        let mut value = json!({
            "uri": r.uri,
            "name": r.name,
            "description": r.description,
            "mimeType": r.mime,
        });
        if version.has_structured_content() {
            value["title"] = json!(r.title);
        }
        value
    };
    json!({"resources": RESOURCES.iter().map(describe).collect::<Vec<_>>()})
}

/// The result of `resources/templates/list`.
pub fn templates(version: Version) -> Value {
    let mut template = json!({
        "uriTemplate": format!("{COMMAND_PREFIX}{{id}}"),
        "name": "command",
        "description": "One command with the JSON Schema of its parameters",
        "mimeType": JSON,
    });
    if version.has_structured_content() {
        template["title"] = json!("Command");
    }
    json!({"resourceTemplates": [template]})
}

/// True if a client can subscribe to this address.
pub fn exists(uri: &str) -> bool {
    RESOURCES.iter().any(|r| r.uri == uri) || command(uri).is_some()
}

/// True if the content changes when the document changes.
pub fn is_live(uri: &str) -> bool {
    RESOURCES.iter().any(|r| r.uri == uri && r.live)
}

fn command(uri: &str) -> Option<Value> {
    let spec = catalog::find(uri.strip_prefix(COMMAND_PREFIX)?)?;
    Some(catalog::describe(spec, true))
}

pub fn not_found(uri: &str) -> RpcError {
    RpcError::new(RESOURCE_NOT_FOUND, format!("Resource not found: {uri}"))
        .with_data(json!({"uri": uri}))
}

/// The result of `resources/read`.
pub fn read(session: &StudioSession, uri: &str) -> Result<Value, RpcError> {
    let text = |value: Value| json!({"contents": [{"uri": uri, "mimeType": JSON, "text": value.to_string()}]});
    Ok(match uri {
        "rattlecraft://document" => text(document::info(session, true)),
        "rattlecraft://document/layers" => text(document::layer_tree(session)),
        "rattlecraft://document/preview" => {
            let options = Options {
                max_size: preview::DEFAULT_SIZE,
                region: None,
                background: Background::Transparent,
            };
            let image =
                preview::render(session, &options).map_err(|e| RpcError::new(INTERNAL_ERROR, e))?;
            let blob = preview::base64(&image.png);
            json!({"contents": [{"uri": uri, "mimeType": "image/png", "blob": blob}]})
        }
        "rattlecraft://commands" => {
            let list: Vec<Value> = command_catalog()
                .iter()
                .map(|c| catalog::describe(c, true))
                .collect();
            text(json!({"commands": list}))
        }
        "rattlecraft://formats" => {
            let list: Vec<Value> = formats::list().iter().map(|f| f.describe()).collect();
            text(json!({"formats": list}))
        }
        _ => text(command(uri).ok_or_else(|| not_found(uri))?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    #[test]
    fn every_listed_resource_has_content() {
        let session = StudioSession::new_blank("test", 30, 20, Rgba8::white());
        for r in RESOURCES {
            let content = &read(&session, r.uri).unwrap()["contents"][0];
            assert_eq!(
                (&content["uri"], &content["mimeType"]),
                (&json!(r.uri), &json!(r.mime))
            );
            if r.mime == JSON {
                let value: Value = serde_json::from_str(content["text"].as_str().unwrap()).unwrap();
                assert!(value.is_object(), "{}", r.uri);
            } else {
                assert!(content["blob"].as_str().unwrap().starts_with("iVBORw0KGgo"));
            }
            assert!(exists(r.uri));
        }
        assert_eq!(
            list(Version::LATEST)["resources"].as_array().unwrap().len(),
            RESOURCES.len()
        );
        assert_eq!(
            list(Version::LATEST)["resources"][0]["title"],
            "Document state"
        );
        assert!(
            list(Version::V2025_03_26)["resources"][0]
                .get("title")
                .is_none()
        );
    }

    #[test]
    fn the_template_gives_one_command() {
        let session = StudioSession::new_blank("test", 2, 2, Rgba8::white());
        let template = templates(Version::LATEST)["resourceTemplates"][0]["uriTemplate"].clone();
        let uri = template
            .as_str()
            .unwrap()
            .replace("{id}", "image.adjustments.levels");
        let result = read(&session, &uri).unwrap();
        let value: Value =
            serde_json::from_str(result["contents"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(
            value["inputSchema"]["properties"]["in_black"]["default"],
            10
        );
        assert!(exists(&uri) && !is_live(&uri));
        for unknown in [
            "",
            "rattlecraft://",
            "rattlecraft://commands/",
            "rattlecraft://commands/x",
            "file:///etc/passwd",
        ] {
            assert_eq!(
                read(&session, unknown).unwrap_err().code,
                RESOURCE_NOT_FOUND,
                "{unknown}"
            );
            assert!(!exists(unknown));
        }
    }
}
