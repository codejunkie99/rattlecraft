//! The control channel: one JSON request on each line, and one JSON answer for each request.
//!
//! `rattlecraft-cli control` and the window (`RattleCraft --control`) use these functions, so
//! both have the same format. The page `docs/studio5/cli.md` describes it.

use std::io::{self, Write};
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use super::preview;
use super::tools::{self, Content, Context};
use crate::session::StudioSession;

/// One request that has the correct form.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub id: Value,
    /// A command id or the name of a tool of the MCP server.
    pub command: String,
    pub params: Value,
}

/// Writes one value on one line.
pub fn send(output: &mut impl Write, value: &Value) -> io::Result<()> {
    output.write_all(format!("{value}\n").as_bytes())?;
    output.flush()
}

/// The document data in the events `ready` and `changed`.
pub fn state(session: &StudioSession) -> Value {
    json!({
        "title": session.title,
        "width": session.doc.w,
        "height": session.doc.h,
        "layers": session.doc.layers.len(),
        "active_layer": session.active_layer_idx(),
        "dirty": session.dirty,
        "can_undo": session.can_undo(),
        "can_redo": session.can_redo(),
    })
}

/// The first line of the channel.
pub fn ready(session: &StudioSession) -> Value {
    json!({"event": "ready", "version": env!("CARGO_PKG_VERSION"), "document": state(session)})
}

/// The event that comes before the answer of a request that changed the document.
pub fn changed(id: &Value, session: &StudioSession) -> Value {
    json!({"event": "changed", "id": id, "document": state(session)})
}

pub fn success(id: &Value, result: Value) -> Value {
    json!({"id": id, "ok": true, "result": result})
}

pub fn failure(id: &Value, code: &str, message: impl Into<String>, schema: Option<Value>) -> Value {
    let mut problem = json!({"code": code, "message": message.into()});
    if let Some(schema) = schema {
        problem["schema"] = schema;
    }
    json!({"id": id, "ok": false, "error": problem})
}

/// The answer to a line that is longer than the limit.
pub fn too_long(limit: usize) -> Value {
    let text = format!("The request is longer than {limit} bytes");
    failure(&Value::Null, "too_long", text, None)
}

/// Reads one line. The error is the answer to send.
pub fn parse(line: &[u8]) -> Result<Request, Value> {
    let request: Value = serde_json::from_slice(line).map_err(|e| {
        let text = format!("The line is not valid JSON: {e}");
        failure(&Value::Null, "invalid_json", text, None)
    })?;
    let id = &request["id"];
    let wrong = |id: &Value, text: &str| Err(failure(id, "invalid_request", text, None));
    let Some(object) = request.as_object() else {
        return wrong(&Value::Null, "The request must be a JSON object");
    };
    if !(id.is_null() || id.is_string() || id.is_number()) {
        return wrong(&Value::Null, "The `id` must be a string or a number");
    }
    if let Some(key) = object
        .keys()
        .find(|k| !["id", "command", "params"].contains(&k.as_str()))
    {
        return wrong(id, &format!("The request has the unknown key `{key}`"));
    }
    let Some(command) = request["command"].as_str() else {
        return wrong(id, "The request has no `command`");
    };
    Ok(Request {
        id: id.clone(),
        command: command.to_string(),
        params: request["params"].clone(),
    })
}

/// Runs a request on a session. `event` receives the progress events before the answer.
pub fn answer(
    session: &mut StudioSession,
    request: &Request,
    event: &mut dyn FnMut(Value),
) -> Value {
    let id = &request.id;
    let cancelled = AtomicBool::new(false);
    let result = tools::execute(
        &mut Context {
            session,
            cancelled: &cancelled,
            progress: &mut |done, total, text| {
                event(
                    json!({"event": "progress", "id": id, "done": done, "total": total, "text": text}),
                );
            },
        },
        &request.command,
        &request.params,
    );
    match result {
        Err(f) => {
            let code = if f.internal { "internal" } else { "failed" };
            failure(id, code, f.message, f.schema)
        }
        Ok(done) => {
            let mut answer = success(id, done.structured);
            for content in &done.content {
                if let Content::Png(bytes) = content {
                    answer["png"] = json!(preview::base64(bytes));
                }
            }
            answer
        }
    }
}
