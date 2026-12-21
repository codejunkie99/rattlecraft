//! The tools for an open window, and the connection from the server to it.
//!
//! The server knows only the trait [`Remote`]. `rattlecraft-cli mcp --window` starts the window
//! as a child process and gives an object with this trait to the server. The window itself uses
//! [`TOOLS`] for the names and the parameters of its own requests.

use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use super::protocol::Version;
use super::run::Failure;
use super::schema;
use super::tools::Output;

/// An open window that runs the tools instead of the document of the server.
pub trait Remote {
    /// Runs a tool of the server or of [`TOOLS`].
    fn call(
        &mut self,
        name: &str,
        params: &Value,
        cancelled: &AtomicBool,
        progress: &mut dyn FnMut(usize, usize, &str),
    ) -> Result<Output, Failure>;

    /// A number that changes when the active document changes.
    fn changes(&self) -> u64;
}

/// A tool that only an open window has.
pub struct WindowTool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    /// The tool does not change the window.
    pub read_only: bool,
    input: fn() -> Value,
}

impl WindowTool {
    pub fn input_schema(&self) -> Value {
        (self.input)()
    }

    pub fn check(&self, params: &Value) -> Result<(), String> {
        let empty = json!({});
        let params = if params.is_null() { &empty } else { params };
        schema::validate(&self.input_schema(), params)
    }

    /// The entry in the tool list of the server.
    pub fn describe(&self, version: Version) -> Value {
        let mut value = json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.input_schema(),
        });
        if version.has_annotations() {
            value["annotations"] = json!({
                "title": self.title,
                "readOnlyHint": self.read_only,
                "openWorldHint": false,
            });
        }
        if version.has_structured_content() {
            value["title"] = json!(self.title);
        }
        value
    }
}

fn nothing() -> Value {
    json!({"type": "object", "properties": {}, "additionalProperties": false})
}

fn one(key: &str, property: Value) -> Value {
    let mut schema = json!({"type": "object", "properties": {}, "required": [key], "additionalProperties": false});
    schema["properties"][key] = property;
    schema
}

pub const TOOLS: &[WindowTool] = &[
    WindowTool {
        name: "window_state",
        title: "State of the window",
        description: "The active tab, the tool, the panels, the zoom and the open dialog of the window",
        read_only: true,
        input: nothing,
    },
    WindowTool {
        name: "window_list_tabs",
        title: "List the tabs",
        description: "The open documents of the window. All other tools use the active tab.",
        read_only: true,
        input: nothing,
    },
    WindowTool {
        name: "window_select_tab",
        title: "Select a tab",
        description: "Show another open document",
        read_only: false,
        input: || {
            one(
                "index",
                json!({"type": "integer", "minimum": 0, "description": "From window_list_tabs"}),
            )
        },
    },
    WindowTool {
        name: "window_open_file",
        title: "Open a file in a tab",
        description: "Open a file from the read root in a new tab. The other tabs stay open.",
        read_only: false,
        input: || one("path", json!({"type": "string"})),
    },
    WindowTool {
        name: "window_select_tool",
        title: "Select a tool",
        description: "Select a tool of the tool bar by its name, for example Brush",
        read_only: false,
        input: || one("tool", json!({"type": "string"})),
    },
    WindowTool {
        name: "window_show_panel",
        title: "Show a panel",
        description: "Show a panel by its name, for example Layers or History",
        read_only: false,
        input: || one("panel", json!({"type": "string"})),
    },
    WindowTool {
        name: "window_read_messages",
        title: "Read the messages",
        description: "The messages that the window shows to the person now",
        read_only: true,
        input: nothing,
    },
];

pub fn find(name: &str) -> Option<&'static WindowTool> {
    TOOLS.iter().find(|t| t.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_window_tool_has_an_own_name_and_checks_its_parameters() {
        for tool in TOOLS {
            assert!(
                super::super::tools::find(tool.name).is_none(),
                "{}",
                tool.name
            );
            assert!(tool.name.starts_with("window_"));
            assert!(tool.check(&json!({"unknown": 1})).is_err(), "{}", tool.name);
            assert_eq!(tool.describe(Version::LATEST)["title"], tool.title);
        }
        let select = find("window_select_tab").unwrap();
        assert_eq!(select.check(&json!({"index": 1})), Ok(()));
        assert!(select.check(&Value::Null).is_err());
        assert!(select.check(&json!({"index": -1})).is_err());
        assert_eq!(
            find("window_list_tabs").unwrap().check(&Value::Null),
            Ok(())
        );
    }
}
