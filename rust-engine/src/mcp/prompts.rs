//! Prompt templates of the MCP server. A client can offer them to the user as shortcuts.

use serde_json::{Value, json};

use super::protocol::{RpcError, Version};

struct Argument {
    name: &'static str,
    description: &'static str,
    required: bool,
}

struct Prompt {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    arguments: &'static [Argument],
    /// `{name}` is replaced by the argument. A line with an argument that is missing is
    /// removed.
    text: &'static str,
}

const PROMPTS: &[Prompt] = &[
    Prompt {
        name: "edit_image",
        title: "Edit an image",
        description: "Open an image, make a change and check the result",
        arguments: &[
            Argument { name: "request", description: "The change to make", required: true },
            Argument { name: "path", description: "The file to open", required: false },
            Argument { name: "output", description: "The file to write", required: false },
        ],
        text: "Edit an image with RattleCraft.
Change: {request}

Open the file {path} with open_document.
Look at the image with get_preview and at the layers with get_layer_tree.
Find the commands with search_commands and read their parameters before you use them.
Run the commands with dispatch_command or run_commands. Prefer adjustment layers and new layers, because they keep the original pixels.
Look at the result with get_preview. Use undo if the result is wrong.
Write the result to {output} with save_document.",
    },
    Prompt {
        name: "export_for_web",
        title: "Export for the web",
        description: "Write a small copy of the document for a web page",
        arguments: &[
            Argument { name: "output", description: "The file to write, for example photo.webp or photo.jpg", required: true },
            Argument { name: "width", description: "The maximum width in pixels", required: false },
        ],
        text: "Export the current document of RattleCraft for a web page.
Read the document size with get_document_info.
Use the scale argument of save_document, so that the output is at most {width} pixels wide. Do not enlarge the image.
Write the file {output} with save_document, copy = true and quality = 82.
Report the size of the file in bytes.",
    },
];

/// The result of `prompts/list`.
pub fn list(version: Version) -> Value {
    let describe = |p: &Prompt| {
        let arguments: Vec<Value> = p
            .arguments
            .iter()
            .map(|a| json!({"name": a.name, "description": a.description, "required": a.required}))
            .collect();
        let mut value =
            json!({"name": p.name, "description": p.description, "arguments": arguments});
        if version.has_structured_content() {
            value["title"] = json!(p.title);
        }
        value
    };
    json!({"prompts": PROMPTS.iter().map(describe).collect::<Vec<_>>()})
}

/// The result of `prompts/get`.
pub fn get(params: &Value) -> Result<Value, RpcError> {
    let name = params["name"]
        .as_str()
        .ok_or_else(|| RpcError::invalid_params("Missing `name`"))?;
    let prompt = PROMPTS
        .iter()
        .find(|p| p.name == name)
        .ok_or_else(|| RpcError::invalid_params(format!("Unknown prompt: {name}")))?;
    let given = match &params["arguments"] {
        Value::Null => serde_json::Map::new(),
        Value::Object(map) if map.values().all(Value::is_string) => map.clone(),
        _ => {
            return Err(RpcError::invalid_params(
                "Each prompt argument must be a string",
            ));
        }
    };
    if let Some(key) = given
        .keys()
        .find(|k| !prompt.arguments.iter().any(|a| a.name == *k))
    {
        return Err(RpcError::invalid_params(format!(
            "The prompt has no argument `{key}`"
        )));
    }
    let value = |a: &Argument| {
        given
            .get(a.name)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
    };
    if let Some(a) = prompt
        .arguments
        .iter()
        .find(|a| a.required && value(a).is_empty())
    {
        return Err(RpcError::invalid_params(format!(
            "Missing prompt argument `{}`",
            a.name
        )));
    }
    let mut lines = Vec::new();
    for line in prompt.text.lines() {
        // A line has one argument at most. An argument text with braces stays as it is.
        match prompt
            .arguments
            .iter()
            .find(|a| line.contains(&format!("{{{}}}", a.name)))
        {
            None => lines.push(line.to_string()),
            Some(a) if value(a).is_empty() => {}
            Some(a) => lines.push(line.replace(&format!("{{{}}}", a.name), value(a))),
        }
    }
    Ok(json!({
        "description": prompt.description,
        "messages": [{"role": "user", "content": {"type": "text", "text": lines.join("\n")}}],
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::tools;

    fn text(name: &str, arguments: Value) -> String {
        let result = get(&json!({"name": name, "arguments": arguments})).unwrap();
        result["messages"][0]["content"]["text"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn a_prompt_contains_its_arguments() {
        let full = text(
            "edit_image",
            json!({"request": "Add {path} text", "path": "a.png", "output": "b.png"}),
        );
        assert!(full.contains("Change: Add {path} text"));
        assert!(full.contains("Open the file a.png with") && full.contains("result to b.png with"));
        let short = text("edit_image", json!({"request": "Blur"}));
        assert!(!short.contains("open_document") && !short.contains("save_document"));
        assert!(!short.contains('{'));
    }

    #[test]
    fn prompts_name_only_tools_that_exist() {
        for p in PROMPTS {
            let names = p
                .text
                .split(|c: char| !(c.is_ascii_lowercase() || c == '_'));
            for name in names.filter(|w| w.contains('_')) {
                assert!(
                    tools::find(name).is_some(),
                    "{} names the tool {name}",
                    p.name
                );
            }
            for a in p.arguments {
                assert!(
                    p.text.contains(&format!("{{{}}}", a.name)),
                    "{} {}",
                    p.name,
                    a.name
                );
            }
        }
    }

    #[test]
    fn wrong_arguments_give_an_error() {
        for wrong in [
            json!({}),
            json!({"name": 5}),
            json!({"name": "no_such_prompt"}),
            json!({"name": "edit_image"}),
            json!({"name": "edit_image", "arguments": {"request": " "}}),
            json!({"name": "edit_image", "arguments": {"request": 5}}),
            json!({"name": "edit_image", "arguments": ["x"]}),
            json!({"name": "edit_image", "arguments": {"request": "x", "other": "y"}}),
        ] {
            assert_eq!(
                get(&wrong).unwrap_err().code,
                super::super::protocol::INVALID_PARAMS,
                "{wrong}"
            );
        }
        assert_eq!(
            list(Version::LATEST)["prompts"].as_array().unwrap().len(),
            PROMPTS.len()
        );
    }
}
