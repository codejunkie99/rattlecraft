//! The tools of the MCP server. The `control` mode of the command-line program has the same
//! tools.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Map, Value, json};

use super::paint::{self, Mode, Stroke};
use super::preview::{self, Background, Region};
use super::protocol::Version;
use super::run::{self, Failure, Outcome};
use super::{catalog, document, formats, schema};
use crate::rt_core::color::Rgba8;
use crate::session::StudioSession;
use crate::studio5::params::parse_color;

/// The largest number of commands in one `run_commands` call.
const MAX_COMMANDS: usize = 500;
const MAX_UNDO_STEPS: usize = 1000;

/// What a tool can use while it runs.
pub struct Context<'a> {
    pub session: &'a mut StudioSession,
    /// The client can cancel a tool. A tool with more than one step stops between two steps.
    pub cancelled: &'a AtomicBool,
    /// Receives the number of completed steps, the number of all steps, and a text.
    pub progress: &'a mut dyn FnMut(usize, usize, &str),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    Png(Vec<u8>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub content: Vec<Content>,
    /// The result as a JSON object.
    pub structured: Value,
}

impl Output {
    /// The text is the same JSON object, for a client that does not read structured results.
    fn json(structured: Value) -> Self {
        Self {
            content: vec![Content::Text(structured.to_string())],
            structured,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// The tool does not change the document or a file.
    Read,
    /// The tool changes the document, and `undo` can restore it.
    Edit,
    /// The tool can write a file or replace a document that is not saved.
    Overwrite,
}

type Run = fn(&mut Context, &Value) -> Result<Output, Failure>;

pub struct Tool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub access: Access,
    /// A second call with the same arguments has no more effect.
    pub idempotent: bool,
    input: fn() -> Value,
    /// `None` if the shape of the result depends on the command.
    output: Option<fn() -> Value>,
    run: Run,
}

impl Tool {
    pub fn input_schema(&self) -> Value {
        (self.input)()
    }

    pub fn output_schema(&self) -> Option<Value> {
        self.output.map(|f| f())
    }

    /// The entry in the tool list. An old protocol version does not have all fields.
    pub fn describe(&self, version: Version) -> Value {
        let mut value = json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.input_schema(),
        });
        if version.has_annotations() {
            let mut hints = json!({
                "title": self.title,
                "readOnlyHint": self.access == Access::Read,
                "openWorldHint": false,
            });
            if self.access != Access::Read {
                hints["destructiveHint"] = json!(self.access == Access::Overwrite);
                hints["idempotentHint"] = json!(self.idempotent);
            }
            value["annotations"] = hints;
        }
        if version.has_structured_content() {
            value["title"] = json!(self.title);
            if let Some(schema) = self.output_schema() {
                value["outputSchema"] = schema;
            }
        }
        value
    }

    /// Checks the arguments. The error text names the wrong argument.
    pub fn check(&self, arguments: &Value) -> Result<(), String> {
        schema::validate(&self.input_schema(), arguments)
    }

    /// Runs the tool. Call [`Tool::check`] first.
    pub fn call(&self, context: &mut Context, arguments: &Value) -> Result<Output, Failure> {
        let Context {
            session,
            cancelled,
            progress,
        } = context;
        run::guarded(session, |session| {
            (self.run)(
                &mut Context {
                    session,
                    cancelled,
                    progress,
                },
                arguments,
            )
        })?
    }
}

pub fn find(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.name == name)
}

/// Checks one step of a chain without a session. A step is a command id or a tool name.
pub fn check_step(name: &str, params: &Value) -> Result<(), Failure> {
    match find(name) {
        Some(tool) if params.is_null() => tool.check(&json!({})).map_err(Failure::new),
        Some(tool) => tool.check(params).map_err(Failure::new),
        None => run::check(name, params).map(|_| ()),
    }
}

/// Runs a command id or a tool name. The command-line program uses this function, so a chain
/// of commands can also select a layer, set the colors or paint a stroke.
pub fn execute(context: &mut Context, name: &str, params: &Value) -> Result<Output, Failure> {
    check_step(name, params)?;
    let empty = json!({});
    let params = if params.is_null() { &empty } else { params };
    match find(name) {
        Some(tool) => tool.call(context, params),
        None => dispatch_command(context, &json!({"id": name, "params": params})),
    }
}

/// The result of `tools/call`.
pub fn result_json(result: &Result<Output, Failure>, version: Version) -> Value {
    match result {
        Ok(output) => {
            let block = |c: &Content| match c {
                Content::Text(text) => json!({"type": "text", "text": text}),
                Content::Png(png) => {
                    json!({"type": "image", "mimeType": "image/png", "data": preview::base64(png)})
                }
            };
            let content: Vec<Value> = output.content.iter().map(block).collect();
            let mut value = json!({"content": content});
            if version.has_structured_content() {
                value["structuredContent"] = output.structured.clone();
            }
            value
        }
        Err(failure) => {
            let mut content = vec![json!({"type": "text", "text": failure.message})];
            if let Some(schema) = &failure.schema {
                let text = format!(
                    "The command accepts these parameters: {}",
                    schema["properties"]
                );
                content.push(json!({"type": "text", "text": text}));
            }
            json!({"isError": true, "content": content})
        }
    }
}

pub static TOOLS: &[Tool] = &[
    Tool {
        name: "list_commands",
        title: "List commands",
        description: "List the ids, labels, menus and shortcuts of all RattleCraft commands. \
            The list is long. Use search_commands to find one command and its parameters.",
        access: Access::Read,
        idempotent: true,
        input: || {
            object(
                &[],
                json!({
                    "menu": {"type": "string", "description": "Only the commands of this menu, for example \"Filter\""},
                    "parameters": {"type": "boolean", "default": false, "description": "Add the JSON Schema of the parameters to each command"},
                }),
            )
        },
        output: Some(|| {
            result_object(json!({"commands": {"type": "array", "items": command_schema(false)}}))
        }),
        run: list_commands,
    },
    Tool {
        name: "search_commands",
        title: "Search commands",
        description: "Find commands by words such as \"gaussian blur\" or by an exact id. The \
            result has the parameters of each command as JSON Schema, best match first. Run a \
            command with dispatch_command.",
        access: Access::Read,
        idempotent: true,
        input: || {
            object(
                &["query"],
                json!({
                    "query": {"type": "string", "maxLength": 200, "description": "Words or a command id. An empty text finds all commands of the menu"},
                    "menu": {"type": "string", "description": "Only the commands of this menu"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 100, "default": 10},
                }),
            )
        },
        output: Some(|| {
            result_object(json!({
                "query": {"type": "string"},
                "total": {"type": "integer", "description": "The number of commands that match"},
                "commands": {"type": "array", "items": command_schema(true)},
            }))
        }),
        run: search_commands,
    },
    Tool {
        name: "dispatch_command",
        title: "Run a command",
        description: "Run one RattleCraft command with JSON parameters. Most commands change the \
            active layer inside the selection. Get the parameters from search_commands. A \
            parameter that is missing has its default value.",
        access: Access::Overwrite,
        idempotent: false,
        input: || {
            object(
                &["id"],
                json!({
                    "id": {"type": "string", "description": "The command id, for example \"filter.blur.gaussianBlur\""},
                    "params": {"type": "object", "description": "The parameters of the command, for example {\"radius\": 4}"},
                }),
            )
        },
        output: None,
        run: dispatch_command,
    },
    Tool {
        name: "run_commands",
        title: "Run a list of commands",
        description: "Run commands in sequence on the current document. By default the tool \
            stops at the first command that fails. The commands before it stay in the document.",
        access: Access::Overwrite,
        idempotent: false,
        input: || {
            object(
                &["commands"],
                json!({
                    "commands": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": MAX_COMMANDS,
                        "items": object(&["id"], json!({"id": {"type": "string"}, "params": {"type": "object"}})),
                    },
                    "stopOnError": {"type": "boolean", "default": true},
                }),
            )
        },
        output: Some(|| {
            result_object(json!({
                "completed": {"type": "integer", "description": "The number of commands that succeeded"},
                "failed": {"type": "integer"},
                "results": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "string"},
                            "ok": {"type": "boolean"},
                            "error": {"type": "string"},
                            "notes": {"type": "array", "items": {"type": "string"}},
                        },
                        "required": ["id", "ok"],
                    },
                },
            }))
        }),
        run: run_commands,
    },
    Tool {
        name: "get_document_info",
        title: "Get document info",
        description: "Get the size, the color mode, the selection, the history, the layers and \
            the histogram of the document.",
        access: Access::Read,
        idempotent: true,
        input: || {
            object(
                &[],
                json!({"histogram": {"type": "boolean", "default": true, "description": "false is faster for a large document"}}),
            )
        },
        output: Some(document_schema),
        run: |c, args| {
            let histogram = args["histogram"].as_bool().unwrap_or(true);
            Ok(Output::json(document::info(c.session, histogram)))
        },
    },
    Tool {
        name: "get_layer_tree",
        title: "Get the layer tree",
        description: "Get the layers with groups, blend modes, locks, masks, effects, positions \
            and text. The first layer is the top layer.",
        access: Access::Read,
        idempotent: true,
        input: || object(&[], json!({})),
        output: Some(|| {
            result_object(json!({
                "width": {"type": "integer"},
                "height": {"type": "integer"},
                "active_layer_id": {"type": ["integer", "null"]},
                "count": {"type": "integer"},
                "layers": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "index": {"type": "integer"},
                            "id": {"type": "integer"},
                            "name": {"type": "string"},
                            "kind": {"type": "string"},
                            "visible": {"type": "boolean"},
                            "children": {"type": "array", "items": {"type": "object"}},
                        },
                        "required": ["index", "id", "name", "kind", "visible"],
                    },
                },
            }))
        }),
        run: |c, _| Ok(Output::json(document::layer_tree(c.session))),
    },
    Tool {
        name: "select_layer",
        title: "Select a layer",
        description: "Make a layer the active layer. Commands and strokes change the active \
            layer. Give exactly one of id, index and name.",
        access: Access::Edit,
        idempotent: true,
        input: || {
            object(
                &[],
                json!({
                    "id": {"type": "integer", "minimum": 0, "description": "The layer id. It stays the same when the layer order changes"},
                    "index": {"type": "integer", "minimum": 0, "description": "0 is the bottom layer"},
                    "name": {"type": "string"},
                }),
            )
        },
        output: Some(|| {
            result_object(
                json!({"index": {"type": "integer"}, "id": {"type": "integer"}, "name": {"type": "string"}}),
            )
        }),
        run: select_layer,
    },
    Tool {
        name: "set_colors",
        title: "Set the colors",
        description: "Set the foreground color, the background color or both. Brushes, fills, \
            text and gradients use these colors.",
        access: Access::Edit,
        idempotent: true,
        input: || {
            object(
                &[],
                json!({"foreground": color_schema(), "background": color_schema()}),
            )
        },
        output: Some(|| {
            result_object(
                json!({"foreground": {"type": "string"}, "background": {"type": "string"}}),
            )
        }),
        run: set_colors,
    },
    Tool {
        name: "new_document",
        title: "Create a document",
        description: "Replace the current document with an empty document. Save the current \
            document first if you need it.",
        access: Access::Overwrite,
        idempotent: true,
        input: || {
            object(
                &["width", "height"],
                json!({
                    "width": {"type": "integer", "minimum": 1, "maximum": 16384},
                    "height": {"type": "integer", "minimum": 1, "maximum": 16384},
                    "background": {
                        "type": ["string", "array"],
                        "default": "transparent",
                        "description": "\"transparent\", \"white\", \"black\", \"#rrggbb\" or [r, g, b]",
                    },
                }),
            )
        },
        output: Some(document_schema),
        run: new_document,
    },
    Tool {
        name: "open_document",
        title: "Open a file",
        description: "Replace the current document with a file from the read root. The resource \
            rattlecraft://formats has the file formats.",
        access: Access::Overwrite,
        idempotent: true,
        input: || {
            object(
                &["path"],
                json!({"path": {"type": "string", "minLength": 1, "description": "An absolute path, or a path relative to the read root"}}),
            )
        },
        output: Some(document_schema),
        run: |c, args| {
            run::run_command(c.session, "file.open", &json!({"path": args["path"]}))?;
            Ok(Output::json(document::info(c.session, false)))
        },
    },
    Tool {
        name: "save_document",
        title: "Save a file",
        description: "Write the document to a file in the write root. The file extension selects \
            the format. rcraft and psd keep the layers. The resource rattlecraft://formats has \
            all formats.",
        access: Access::Overwrite,
        idempotent: true,
        input: || {
            object(
                &[],
                json!({
                    "path": {"type": "string", "minLength": 1, "description": "An absolute path, or a path relative to the write root. Default: the file of the document"},
                    "quality": {"type": "integer", "minimum": 1, "maximum": 100, "default": 92, "description": "For formats with lossy compression"},
                    "scale": {"type": "integer", "minimum": 1, "maximum": 1600, "default": 100, "description": "Output size in percent, for flat formats"},
                    "copy": {"type": "boolean", "default": false, "description": "true writes a copy. The document keeps its path and its unsaved state"},
                }),
            )
        },
        output: Some(|| {
            result_object(
                json!({"path": {"type": "string"}, "format": {"type": "string"}, "bytes": {"type": "integer"}}),
            )
        }),
        run: save_document,
    },
    Tool {
        name: "undo",
        title: "Undo",
        description: "Go back one or more steps in the history.",
        access: Access::Edit,
        idempotent: false,
        input: || object(&[], json!({"steps": steps_schema()})),
        output: Some(history_schema),
        run: |c, args| history(c, args, "edit.undo", StudioSession::can_undo),
    },
    Tool {
        name: "redo",
        title: "Redo",
        description: "Go forward one or more steps in the history.",
        access: Access::Edit,
        idempotent: false,
        input: || object(&[], json!({"steps": steps_schema()})),
        output: Some(history_schema),
        run: |c, args| history(c, args, "edit.redo", StudioSession::can_redo),
    },
    Tool {
        name: "paint_stroke",
        title: "Paint a stroke",
        description: "Paint a brush stroke on the active layer. Give the start x0, y0 and the \
            end x1, y1, or a path in points. The unit is document pixels, with 0, 0 at the top \
            left. The stroke stays inside the selection.",
        access: Access::Edit,
        idempotent: false,
        input: || {
            let percent = |default: u32, text: &str| json!({"type": "integer", "minimum": 0, "maximum": 100, "default": default, "description": text});
            let position = json!({"type": "number", "minimum": -paint::MAX_COORDINATE, "maximum": paint::MAX_COORDINATE});
            object(
                &[],
                json!({
                    "x0": position, "y0": position, "x1": position, "y1": position,
                    "points": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": paint::MAX_POINTS,
                        "description": "The path as [[x, y], ...]. One point paints one dab",
                        "items": {"type": "array", "minItems": 2, "maxItems": 2, "items": position},
                    },
                    "radius": {"type": "integer", "minimum": 1, "maximum": paint::MAX_RADIUS, "default": 10},
                    "color": color_schema(),
                    "mode": {"type": "string", "enum": Mode::NAMES, "default": "brush"},
                    "hardness": percent(75, "Percent. 100 gives a hard edge"),
                    "opacity": percent(100, "The strength of the complete stroke in percent"),
                    "flow": percent(100, "The strength of each dab in percent"),
                    "spacing": {"type": "integer", "minimum": 5, "maximum": 200, "default": 20, "description": "The distance between dabs in percent of the radius"},
                }),
            )
        },
        output: Some(|| {
            result_object(json!({
                "ok": {"type": "boolean"},
                "layer_id": {"type": "integer"},
                "layer": {"type": "string"},
                "dabs": {"type": "integer"},
                "changed_pixels": {"type": "integer", "description": "0 means that the stroke is outside the layer or the selection, or that the color is the same"},
                "bounds": {"type": ["object", "null"], "description": "The changed rectangle"},
            }))
        }),
        run: paint_stroke,
    },
    Tool {
        name: "get_preview",
        title: "Get a preview",
        description: "Get a PNG image of the document or of one region. Use it to check the \
            result of your edits.",
        access: Access::Read,
        idempotent: true,
        input: || {
            object(
                &[],
                json!({
                    "maxSize": {"type": "integer", "minimum": 16, "maximum": preview::MAX_SIZE, "default": preview::DEFAULT_SIZE, "description": "The longest side of the image in pixels. The tool does not enlarge the document"},
                    "region": object(
                        &["x", "y", "width", "height"],
                        json!({
                            "x": {"type": "integer", "minimum": 0},
                            "y": {"type": "integer", "minimum": 0},
                            "width": {"type": "integer", "minimum": 1},
                            "height": {"type": "integer", "minimum": 1},
                        }),
                    ),
                    "background": {"type": "string", "enum": Background::NAMES, "default": "checker", "description": "The color behind transparent pixels"},
                }),
            )
        },
        output: Some(|| {
            result_object(json!({
                "width": {"type": "integer"},
                "height": {"type": "integer"},
                "scale": {"type": "number", "description": "Image pixels for each document pixel"},
                "region": {"type": "object"},
                "document": {"type": "object"},
            }))
        }),
        run: get_preview,
    },
];

/// A schema for arguments. The server rejects a name that is not in the schema, so a client
/// sees a spelling mistake.
fn object(required: &[&str], properties: Value) -> Value {
    let mut schema =
        json!({"type": "object", "properties": properties, "additionalProperties": false});
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    schema
}

/// A schema for a result. All properties are present, and later versions can add more.
fn result_object(properties: Value) -> Value {
    let keys: Vec<&String> = properties
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, _)| k)
        .collect();
    json!({"type": "object", "required": keys, "properties": properties})
}

fn color_schema() -> Value {
    json!({"type": ["string", "array"], "description": "\"#rrggbb\", \"#rrggbbaa\", [r, g, b] or [r, g, b, a]"})
}

fn steps_schema() -> Value {
    json!({"type": "integer", "minimum": 1, "maximum": MAX_UNDO_STEPS, "default": 1})
}

fn history_schema() -> Value {
    result_object(json!({
        "steps": {"type": "integer", "description": "The number of steps that the tool did"},
        "can_undo": {"type": "boolean"},
        "can_redo": {"type": "boolean"},
    }))
}

fn command_schema(with_parameters: bool) -> Value {
    let mut properties = json!({
        "id": {"type": "string"},
        "label": {"type": "string"},
        "menu": {"type": "string"},
        "shortcut": {"type": ["string", "null"]},
        "description": {"type": "string"},
    });
    if with_parameters {
        properties["inputSchema"] = json!({"type": "object"});
    }
    result_object(properties)
}

fn document_schema() -> Value {
    let layer = result_object(json!({
        "index": {"type": "integer"},
        "id": {"type": "integer"},
        "name": {"type": "string"},
        "kind": {"type": "string"},
        "blend": {"type": "string"},
        "opacity": {"type": "integer", "minimum": 0, "maximum": 255},
        "visible": {"type": "boolean"},
        "has_mask": {"type": "boolean"},
    }));
    result_object(json!({
        "title": {"type": "string"},
        "path": {"type": ["string", "null"]},
        "dirty": {"type": "boolean", "description": "The document has changes that are not saved"},
        "width": {"type": "integer"},
        "height": {"type": "integer"},
        "ppi": {"type": "integer"},
        "color_mode": {"type": "string"},
        "bit_depth": {"type": "string"},
        "active_layer": {"type": "integer"},
        "active_layer_id": {"type": ["integer", "null"]},
        "has_selection": {"type": "boolean"},
        "selection_bounds": {"type": ["object", "null"]},
        "foreground": {"type": "string"},
        "background": {"type": "string"},
        "can_undo": {"type": "boolean"},
        "can_redo": {"type": "boolean"},
        "history": {"type": "array", "items": {"type": "string"}},
        "layers": {"type": "array", "items": layer},
    }))
}

fn list_commands(_: &mut Context, args: &Value) -> Result<Output, Failure> {
    let menu = args["menu"].as_str();
    let found = catalog::list(menu);
    if found.is_empty() {
        return Err(unknown_menu(menu));
    }
    let with_schema = args["parameters"] == true;
    let list: Vec<Value> = found
        .iter()
        .map(|c| catalog::describe(c, with_schema))
        .collect();
    // The text is the array and not an object. The first version of this tool had this result.
    let text = Content::Text(Value::Array(list.clone()).to_string());
    Ok(Output {
        content: vec![text],
        structured: json!({"commands": list}),
    })
}

fn search_commands(_: &mut Context, args: &Value) -> Result<Output, Failure> {
    let menu = args["menu"].as_str();
    if menu.is_some() && catalog::list(menu).is_empty() {
        return Err(unknown_menu(menu));
    }
    let query = args["query"].as_str().unwrap_or_default();
    let limit = args["limit"].as_f64().unwrap_or(10.0) as usize;
    let found = catalog::search(query, menu);
    let list: Vec<Value> = found
        .iter()
        .take(limit)
        .map(|c| catalog::describe(c, true))
        .collect();
    Ok(Output::json(
        json!({"query": query, "total": found.len(), "commands": list}),
    ))
}

fn unknown_menu(menu: Option<&str>) -> Failure {
    let name = menu.unwrap_or_default();
    Failure::new(format!(
        "Unknown menu `{name}`. Menus: {}",
        catalog::menus().join(", ")
    ))
}

fn dispatch_command(c: &mut Context, args: &Value) -> Result<Output, Failure> {
    let id = args["id"].as_str().unwrap_or_default();
    let Outcome { result, notes } = run::run_command(c.session, id, &args["params"])?;
    let mut content = vec![Content::Text(result.to_string())];
    content.extend(notes.into_iter().map(Content::Text));
    let structured = if result.is_object() {
        result
    } else {
        json!({"result": result})
    };
    Ok(Output {
        content,
        structured,
    })
}

fn run_commands(c: &mut Context, args: &Value) -> Result<Output, Failure> {
    let commands = args["commands"].as_array().map_or(&[][..], Vec::as_slice);
    let stop = args["stopOnError"].as_bool().unwrap_or(true);
    let mut results = Vec::new();
    let mut failed = 0;
    for (i, command) in commands.iter().enumerate() {
        if c.cancelled.load(Ordering::Relaxed) {
            return Err(Failure::new(format!(
                "Cancelled after {i} of {} commands",
                commands.len()
            )));
        }
        let id = command["id"].as_str().unwrap_or_default();
        (c.progress)(i, commands.len(), id);
        match run::run_command(c.session, id, &command["params"]) {
            Ok(Outcome { result, notes }) => {
                let mut entry = json!({"id": id, "ok": true, "result": result});
                if !notes.is_empty() {
                    entry["notes"] = json!(notes);
                }
                results.push(entry);
            }
            Err(failure) if failure.internal => return Err(failure),
            Err(failure) => {
                failed += 1;
                results.push(json!({"id": id, "ok": false, "error": failure.message}));
                if stop {
                    break;
                }
            }
        }
    }
    (c.progress)(results.len(), commands.len(), "");
    let completed = results.len() - failed;
    let report = json!({"completed": completed, "failed": failed, "results": results});
    if failed > 0 && stop {
        return Err(Failure::new(report.to_string()));
    }
    Ok(Output::json(report))
}

fn select_layer(c: &mut Context, args: &Value) -> Result<Output, Failure> {
    let given: Vec<&str> = ["id", "index", "name"]
        .into_iter()
        .filter(|k| !args[*k].is_null())
        .collect();
    let [key] = given[..] else {
        return Err(Failure::new("Give exactly one of `id`, `index` and `name`"));
    };
    let layers = &c.session.doc.layers;
    let name = |i: usize| String::from_utf8_lossy(&layers[i].name).into_owned();
    let matches: Vec<usize> = (0..layers.len())
        .filter(|i| match key {
            "id" => args["id"].as_f64() == Some(f64::from(layers[*i].id)),
            "index" => args["index"].as_f64() == Some(*i as f64),
            _ => args["name"].as_str() == Some(&name(*i)),
        })
        .collect();
    let index = match matches[..] {
        [index] => index,
        [] => {
            return Err(Failure::new(format!(
                "No layer has the {key} {}",
                args[key]
            )));
        }
        _ => {
            let ids: Vec<String> = matches.iter().map(|i| layers[*i].id.to_string()).collect();
            return Err(Failure::new(format!(
                "{} layers have this name. Use one of the ids {}",
                matches.len(),
                ids.join(", ")
            )));
        }
    };
    let result = json!({"index": index, "id": layers[index].id, "name": name(index)});
    c.session.doc.active_layer = index;
    Ok(Output::json(result))
}

fn color(args: &Value, key: &str) -> Result<Option<Rgba8>, Failure> {
    match &args[key] {
        Value::Null => Ok(None),
        value => parse_color(value).map(Some).ok_or_else(|| {
            Failure::new(format!(
                "`{key}` must be a color such as \"#336699\" or [51, 102, 153]"
            ))
        }),
    }
}

fn set_colors(c: &mut Context, args: &Value) -> Result<Output, Failure> {
    let (foreground, background) = (color(args, "foreground")?, color(args, "background")?);
    if foreground.is_none() && background.is_none() {
        return Err(Failure::new("Give `foreground`, `background` or both"));
    }
    c.session.foreground = foreground.unwrap_or(c.session.foreground);
    c.session.background = background.unwrap_or(c.session.background);
    Ok(Output::json(json!({
        "foreground": document::hex(c.session.foreground),
        "background": document::hex(c.session.background),
    })))
}

fn new_document(c: &mut Context, args: &Value) -> Result<Output, Failure> {
    let name = args["background"].as_str().unwrap_or("transparent");
    let named = !args["background"].is_array() && ["transparent", "white", "black"].contains(&name);
    let fill = if named {
        None
    } else {
        color(args, "background")?
    };
    let base = if fill.is_some() { "transparent" } else { name };
    let params = json!({"width": args["width"], "height": args["height"], "bg": base});
    run::run_command(c.session, "file.new", &params)?;
    if let (Some(color), Some(layer)) = (fill, c.session.doc.layers.first_mut()) {
        layer.pixels.fill_all(color);
    }
    Ok(Output::json(document::info(c.session, false)))
}

fn save_document(c: &mut Context, args: &Value) -> Result<Output, Failure> {
    let path = match (args["path"].as_str(), &c.session.path) {
        (Some(path), _) => path.to_string(),
        (None, Some(path)) => path.display().to_string(),
        (None, None) => return Err(Failure::new("The document has no file. Give `path`")),
    };
    formats::check_output(Path::new(&path))?;
    let mut params = Map::new();
    params.insert("path".into(), json!(path));
    for key in ["quality", "scale"] {
        if let Some(value) = args[key].as_f64() {
            params.insert(key.into(), json!(value as u64));
        }
    }
    let id = if args["copy"] == true {
        "file.export.exportAs"
    } else {
        "file.save"
    };
    let done = run::run_command(c.session, id, &Value::Object(params))?.result;
    let format = Path::new(&path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    Ok(Output::json(json!({
        "path": done["path"],
        "format": format.to_lowercase(),
        "bytes": done["bytes"],
    })))
}

fn history(
    c: &mut Context,
    args: &Value,
    command: &str,
    possible: fn(&StudioSession) -> bool,
) -> Result<Output, Failure> {
    let wanted = args["steps"].as_f64().unwrap_or(1.0) as usize;
    let mut done = 0;
    while done < wanted && possible(c.session) {
        run::run_command(c.session, command, &json!({}))?;
        done += 1;
    }
    let (can_undo, can_redo) = (c.session.can_undo(), c.session.can_redo());
    Ok(Output::json(
        json!({"steps": done, "can_undo": can_undo, "can_redo": can_redo}),
    ))
}

fn paint_stroke(c: &mut Context, args: &Value) -> Result<Output, Failure> {
    let ends = ["x0", "y0", "x1", "y1"].map(|k| args[k].as_f64());
    let points = match (args["points"].as_array(), ends) {
        (Some(list), [None, None, None, None]) => {
            let number = |v: &Value| v.as_f64().unwrap_or(f64::NAN);
            list.iter()
                .map(|p| (number(&p[0]), number(&p[1])))
                .collect()
        }
        (None, [Some(x0), Some(y0), Some(x1), Some(y1)]) => vec![(x0, y0), (x1, y1)],
        _ => {
            return Err(Failure::new(
                "Give `x0`, `y0`, `x1` and `y1`, or give `points`",
            ));
        }
    };
    let number = |key: &str, default: u32| args[key].as_f64().map_or(default, |n| n as u32);
    let stroke = Stroke {
        points,
        mode: Mode::from_name(args["mode"].as_str().unwrap_or("brush"))?,
        radius: number("radius", 10),
        hardness: number("hardness", 75) as u8,
        opacity: number("opacity", 100) as u8,
        flow: number("flow", 100) as u8,
        spacing: number("spacing", 20) as u8,
        color: color(args, "color")?,
    };
    Ok(Output::json(paint::paint(c.session, &stroke, c.cancelled)?))
}

fn get_preview(c: &mut Context, args: &Value) -> Result<Output, Failure> {
    let number = |v: &Value| v.as_f64().map(|n| n.min(f64::from(u32::MAX)) as u32);
    let region = args["region"].is_object().then(|| {
        let side = |key: &str| number(&args["region"][key]).unwrap_or(0);
        Region {
            x: side("x"),
            y: side("y"),
            width: side("width"),
            height: side("height"),
        }
    });
    let options = preview::Options {
        max_size: number(&args["maxSize"]).unwrap_or(preview::DEFAULT_SIZE),
        region,
        background: Background::from_name(args["background"].as_str().unwrap_or("checker"))?,
    };
    let image = preview::render(c.session, &options)?;
    let structured = image.describe(c.session);
    let text = Content::Text(structured.to_string());
    Ok(Output {
        content: vec![Content::Png(image.png), text],
        structured,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io_policy::IoPolicy;
    use crate::rt_core::doc::Layer;
    use crate::session::command_catalog;

    fn session() -> StudioSession {
        StudioSession::new_blank("test", 64, 48, Rgba8::new(200, 100, 50, 255))
    }

    fn call(session: &mut StudioSession, name: &str, args: Value) -> Result<Output, Failure> {
        let tool = find(name).unwrap();
        tool.check(&args).map_err(Failure::new)?;
        let cancelled = AtomicBool::new(false);
        let mut context = Context {
            session,
            cancelled: &cancelled,
            progress: &mut |_, _, _| {},
        };
        let result = tool.call(&mut context, &args);
        if let (Ok(output), Some(schema)) = (&result, tool.output_schema()) {
            assert_eq!(
                schema::validate(&schema, &output.structured),
                Ok(()),
                "{name}"
            );
        }
        result
    }

    fn ok(session: &mut StudioSession, name: &str, args: Value) -> Value {
        call(session, name, args).unwrap().structured
    }

    fn error(session: &mut StudioSession, name: &str, args: Value) -> String {
        call(session, name, args).unwrap_err().message
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rc_tools_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(dir).unwrap()
    }

    #[test]
    fn the_schemas_use_only_keywords_that_the_validator_knows() {
        for tool in TOOLS {
            let mut unknown = Vec::new();
            let input = tool.input_schema();
            schema::unknown_keywords(&input, &mut unknown);
            tool.output_schema()
                .iter()
                .for_each(|s| schema::unknown_keywords(s, &mut unknown));
            assert!(unknown.is_empty(), "{} {unknown:?}", tool.name);
            assert_eq!(input["additionalProperties"], false, "{}", tool.name);
            assert_eq!(TOOLS.iter().filter(|t| t.name == tool.name).count(), 1);
            for (key, p) in input["properties"].as_object().unwrap() {
                if let Some(default) = p.get("default") {
                    assert_eq!(schema::validate(p, default), Ok(()), "{} {key}", tool.name);
                }
            }
        }
    }

    #[test]
    fn the_tools_and_arguments_of_the_first_server_version_still_exist() {
        let mut s = session();
        let list = call(&mut s, "list_commands", json!({})).unwrap();
        let Content::Text(text) = &list.content[0] else {
            panic!("no text")
        };
        let list: Vec<Value> = serde_json::from_str(text).unwrap();
        assert_eq!(list.len(), command_catalog().len());
        for key in ["id", "label", "menu", "shortcut", "description"] {
            assert!(list[0].get(key).is_some(), "{key}");
        }
        let info = ok(&mut s, "get_document_info", json!({}));
        for key in [
            "title",
            "width",
            "height",
            "ppi",
            "active_layer",
            "has_selection",
            "layers",
        ] {
            assert!(!info[key].is_null(), "{key}");
        }
        assert_eq!(info["histogram"]["total_pixels"], 64 * 48);
        let line = json!({"x0": 5, "y0": 5, "x1": 40, "y1": 30, "radius": 4, "color": [0, 0, 255]});
        assert_eq!(ok(&mut s, "paint_stroke", line)["ok"], true);
        assert_eq!(
            s.doc.layers[0].pixels.get_pixel(5, 5),
            Rgba8::new(0, 0, 255, 255)
        );
        let blur = json!({"id": "filter.blur.gaussianBlur", "params": {"radius": 2}});
        assert_eq!(ok(&mut s, "dispatch_command", blur)["ok"], true);
        assert_eq!(
            ok(&mut s, "dispatch_command", json!({"id": "edit.undo"}))["ok"],
            true
        );
    }

    #[test]
    fn commands_can_be_listed_and_found() {
        let mut s = session();
        let filters = ok(
            &mut s,
            "list_commands",
            json!({"menu": "filter", "parameters": true}),
        );
        let blur = filters["commands"].as_array().unwrap().iter();
        let blur = blur
            .clone()
            .find(|c| c["id"] == "filter.blur.gaussianBlur")
            .unwrap();
        assert!(blur["inputSchema"]["properties"]["radius"].is_object());
        let found = ok(
            &mut s,
            "search_commands",
            json!({"query": "gaussian blur", "limit": 2}),
        );
        assert_eq!(found["commands"].as_array().unwrap().len(), 2);
        assert_eq!(found["commands"][0]["id"], "filter.blur.gaussianBlur");
        assert!(found["total"].as_u64().unwrap() > 2);
        assert_eq!(
            ok(&mut s, "search_commands", json!({"query": "zzzz"}))["total"],
            0
        );
        for tool in ["list_commands", "search_commands"] {
            let e = error(&mut s, tool, json!({"menu": "Fliter", "query": "x"}));
            assert!(e.contains("Fliter") || e.contains("Unknown key"), "{e}");
        }
        assert!(error(&mut s, "list_commands", json!({"menu": "Fliter"})).contains("Filter"));
    }

    #[test]
    fn a_failed_command_shows_its_parameters() {
        let mut s = session();
        let wrong = json!({"id": "image.canvasSize", "params": {"width": "wide"}});
        let result = call(&mut s, "dispatch_command", wrong);
        let value = result_json(&result, Version::LATEST);
        assert_eq!(value["isError"], true);
        assert!(value.get("structuredContent").is_none());
        let shown = value["content"][1]["text"].as_str().unwrap();
        assert!(shown.contains("\"width\""), "{shown}");
        let dialog = call(
            &mut s,
            "dispatch_command",
            json!({"id": "edit.colorPicker"}),
        )
        .unwrap();
        assert_eq!(
            dialog.content.len(),
            2,
            "the second text explains the result"
        );
    }

    #[test]
    fn a_list_of_commands_stops_at_the_first_error() {
        let mut s = session();
        let commands = json!([
            {"id": "image.imageSize", "params": {"width": 32, "height": 24}},
            {"id": "no.such.command"},
            {"id": "image.imageSize", "params": {"width": 8, "height": 6}},
        ]);
        let report: Value = serde_json::from_str(&error(
            &mut s,
            "run_commands",
            json!({"commands": commands}),
        ))
        .unwrap();
        assert_eq!(
            (&report["completed"], &report["failed"]),
            (&json!(1), &json!(1))
        );
        assert_eq!((s.doc.w, s.doc.h), (32, 24));
        let all = ok(
            &mut s,
            "run_commands",
            json!({"commands": commands, "stopOnError": false}),
        );
        assert_eq!((&all["completed"], &all["failed"]), (&json!(2), &json!(1)));
        assert_eq!(all["results"][2]["result"]["width"], 8);
        assert!(error(&mut s, "run_commands", json!({"commands": []})).contains("at least 1"));
        assert!(
            error(
                &mut s,
                "run_commands",
                json!({"commands": [{"params": {}}]})
            )
            .contains("`commands[0].id`")
        );
    }

    #[test]
    fn a_layer_can_be_selected_by_id_index_or_name() {
        let mut s = session();
        for name in ["Größe", "Twin", "Twin"] {
            let id = s.doc.next_layer_id;
            s.doc
                .add_layer(Layer::new_raster(id, name.as_bytes(), 4, 4, Rgba8::white()));
        }
        assert_eq!(
            ok(&mut s, "select_layer", json!({"index": 0}))["name"],
            "Background"
        );
        assert_eq!(s.doc.active_layer, 0);
        assert_eq!(
            ok(&mut s, "select_layer", json!({"name": "Größe"}))["index"],
            1
        );
        let id = s.doc.layers[3].id;
        assert_eq!(ok(&mut s, "select_layer", json!({"id": id}))["index"], 3);
        for wrong in [
            json!({}),
            json!({"id": 1, "index": 0}),
            json!({"index": 4}),
            json!({"id": 99}),
            json!({"name": "twin"}),
        ] {
            error(&mut s, "select_layer", wrong);
        }
        assert!(error(&mut s, "select_layer", json!({"name": "Twin"})).contains("2 layers"));
        assert_eq!(s.doc.active_layer, 3);
    }

    #[test]
    fn colors_have_different_notations() {
        let mut s = session();
        let r = ok(
            &mut s,
            "set_colors",
            json!({"foreground": "#336699", "background": [1, 2, 3, 4]}),
        );
        assert_eq!(
            r,
            json!({"foreground": "#336699", "background": "#01020304"})
        );
        for wrong in [
            json!({}),
            json!({"foreground": "red"}),
            json!({"foreground": [1, 2]}),
        ] {
            error(&mut s, "set_colors", wrong);
        }
        error(
            &mut s,
            "set_colors",
            json!({"foreground": "#ffffff", "background": "x"}),
        );
        assert_eq!(
            document::hex(s.foreground),
            "#336699",
            "a wrong call changes nothing"
        );
    }

    #[test]
    fn a_new_document_has_a_size_and_a_background() {
        let mut s = session();
        for (background, pixel) in [
            (json!("white"), Rgba8::white()),
            (json!("transparent"), Rgba8::transparent()),
            (json!("#10203040"), Rgba8::new(16, 32, 48, 64)),
            (json!([7, 8, 9]), Rgba8::new(7, 8, 9, 255)),
        ] {
            let args = json!({"width": 20, "height": 10, "background": background});
            let info = ok(&mut s, "new_document", args);
            assert_eq!((&info["width"], &info["height"]), (&json!(20), &json!(10)));
            assert_eq!(s.doc.layers[0].pixels.get_pixel(19, 9), pixel);
        }
        for wrong in [
            json!({"width": 20}),
            json!({"width": 0, "height": 5}),
            json!({"width": 16385, "height": 5}),
            json!({"width": 5, "height": 5, "background": "blue"}),
        ] {
            error(&mut s, "new_document", wrong);
        }
        assert_eq!((s.doc.w, s.doc.h), (20, 10));
    }

    #[test]
    fn files_are_written_and_read_inside_the_roots() {
        let base = folder("files");
        let (read, write) = (base.join("read"), base.join("write"));
        std::fs::create_dir_all(&read).unwrap();
        std::fs::create_dir_all(&write).unwrap();
        let mut s = session();
        s.io = IoPolicy::confined(&read, &write).unwrap();
        assert!(error(&mut s, "save_document", json!({})).contains("no file"));
        let copy = ok(
            &mut s,
            "save_document",
            json!({"path": "sub/größe.PNG", "copy": true, "scale": 50}),
        );
        assert_eq!((&copy["format"], s.path.is_none()), (&json!("png"), true));
        let path = copy["path"].as_str().unwrap();
        assert!(path.to_lowercase().ends_with("größe.png"), "{path}");
        let written = std::fs::read(path).unwrap();
        assert_eq!(copy["bytes"], written.len());
        let png = image::load_from_memory(&written).unwrap();
        assert_eq!((png.width(), png.height()), (32, 24));
        ok(
            &mut s,
            "save_document",
            json!({"path": write.join("a.rcraft")}),
        );
        assert_eq!(
            (s.path.clone(), s.dirty),
            (Some(write.join("a.rcraft")), false)
        );
        ok(&mut s, "save_document", json!({}));
        assert!(error(&mut s, "save_document", json!({"path": "a.xyz"})).contains("`xyz`"));
        for path in [base.join("x.png"), "../x.png".into(), read.join("x.png")] {
            assert!(
                error(&mut s, "save_document", json!({"path": path})).contains("Access denied")
            );
        }
        assert!(
            error(
                &mut s,
                "open_document",
                json!({"path": write.join("a.rcraft")})
            )
            .contains("Access denied")
        );
        std::fs::rename(write.join("a.rcraft"), read.join("a.rcraft")).unwrap();
        let info = ok(&mut s, "open_document", json!({"path": "a.rcraft"}));
        assert_eq!(
            (&info["title"], &info["dirty"]),
            (&json!("a.rcraft"), &json!(false))
        );
        assert!(
            error(&mut s, "open_document", json!({"path": "missing.png"})).contains("Cannot read")
        );
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn undo_and_redo_do_more_than_one_step() {
        let mut s = session();
        for _ in 0..3 {
            ok(
                &mut s,
                "dispatch_command",
                json!({"id": "image.adjustments.invert"}),
            );
        }
        let r = ok(&mut s, "undo", json!({"steps": 2}));
        assert_eq!(r, json!({"steps": 2, "can_undo": true, "can_redo": true}));
        assert_eq!(ok(&mut s, "undo", json!({"steps": 50}))["steps"], 1);
        assert_eq!(ok(&mut s, "undo", json!({}))["steps"], 0);
        assert_eq!(ok(&mut s, "redo", json!({"steps": 3}))["can_redo"], false);
    }

    #[test]
    fn a_stroke_needs_a_start_and_an_end_or_a_path() {
        let mut s = session();
        let path =
            json!({"points": [[5, 5], [20.5, 30], [40, 5]], "mode": "pencil", "color": "#00ff00"});
        assert!(ok(&mut s, "paint_stroke", path)["changed_pixels"].as_u64() > Some(100));
        assert_eq!(
            s.doc.layers[0].pixels.get_pixel(40, 5),
            Rgba8::new(0, 255, 0, 255)
        );
        for wrong in [
            json!({}),
            json!({"x0": 1, "y0": 1, "x1": 1}),
            json!({"x0": 1, "points": [[1, 1]]}),
            json!({"points": []}),
            json!({"points": [[1]]}),
            json!({"points": [[1, 1]], "color": "x"}),
            json!({"points": [[1, 1]], "mode": "Brush"}),
            json!({"points": [[1, 1]], "radius": 251}),
        ] {
            error(&mut s, "paint_stroke", wrong);
        }
        assert_eq!(s.history_labels.len(), 2, "a wrong call adds no undo step");
    }

    #[test]
    fn the_preview_is_a_png_image() {
        let mut s = session();
        let args = json!({"maxSize": 32, "region": {"x": 10, "y": 0, "width": 9999, "height": 10}});
        let output = call(&mut s, "get_preview", args).unwrap();
        let Content::Png(png) = &output.content[0] else {
            panic!("no image")
        };
        let image = image::load_from_memory(png).unwrap();
        assert_eq!((image.width(), image.height()), (32, 6));
        assert_eq!(
            output.structured["region"],
            json!({"x": 10, "y": 0, "width": 54, "height": 10})
        );
        let value = result_json(&Ok(output), Version::V2024_11_05);
        assert_eq!(
            (
                &value["content"][0]["type"],
                &value["content"][0]["mimeType"]
            ),
            (&json!("image"), &json!("image/png"))
        );
        assert!(value.get("structuredContent").is_none());
        assert!(
            error(
                &mut s,
                "get_preview",
                json!({"region": {"x": 64, "y": 0, "width": 1, "height": 1}})
            )
            .contains("outside")
        );
    }

    #[test]
    fn no_command_changes_the_file_policy() {
        let root = folder("policy");
        let mut s = session();
        s.io = IoPolicy::confined(&root, &root).unwrap();
        let policy = s.io.clone();
        for c in command_catalog() {
            let _ = run::run_command(&mut s, c.id, &json!({}));
            assert_eq!(s.io, policy, "{}", c.id);
            if s.doc.w > 256 || s.doc.layers.len() > 8 {
                run::run_command(&mut s, "file.new", &json!({"width": 64, "height": 48})).unwrap();
            }
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
