//! `control`: a program sends one JSON request on each line and reads one JSON answer for each
//! request. The document stays open between two requests.

use std::io::{self, ErrorKind, Read, Write};
use std::sync::atomic::AtomicBool;

use rattlecraft_engine::io_policy::IoPolicy;
use rattlecraft_engine::mcp::lines::{Line, LineReader};
use rattlecraft_engine::mcp::tools::{self, Content, Context};
use rattlecraft_engine::mcp::{ServerOptions, document, preview};
use rattlecraft_engine::session::StudioSession;
use serde_json::{Value, json};

use super::args::{Args, CliResult, OUTPUT, error, usage};
use super::chain;

pub fn run(args: &Args) -> CliResult {
    let (read, write) = args.required_roots("control")?;
    let io = IoPolicy::confined(&read, &write).map_err(usage)?;
    let limit = args.number("max-message-bytes", 1024, 1 << 30)?;
    let limit = limit.map_or(ServerOptions::default().max_message_bytes, |n| n as usize);
    let mut session = match args.words()[..] {
        [] => chain::new_session(&io),
        [path] => chain::open(&io, path)?,
        [_, extra, ..] => return Err(usage(format!("unexpected argument {extra}"))),
    };
    match serve(&mut session, io::stdin(), &mut io::stdout(), limit) {
        // The other program closed the pipe, so there is no more work.
        Err(e) if e.kind() == ErrorKind::BrokenPipe => Ok(()),
        result => result.map_err(|e| error(OUTPUT, e.to_string())),
    }
}

fn send(output: &mut impl Write, value: &Value) -> io::Result<()> {
    output.write_all(format!("{value}\n").as_bytes())?;
    output.flush()
}

fn state(session: &StudioSession) -> Value {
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

fn failure(id: &Value, code: &str, message: impl Into<String>, schema: Option<Value>) -> Value {
    let mut problem = json!({"code": code, "message": message.into()});
    if let Some(schema) = schema {
        problem["schema"] = schema;
    }
    json!({"id": id, "ok": false, "error": problem})
}

pub fn serve(
    session: &mut StudioSession,
    input: impl Read,
    output: &mut impl Write,
    limit: usize,
) -> io::Result<()> {
    let mut lines = LineReader::new(input, limit);
    let version = env!("CARGO_PKG_VERSION");
    send(
        output,
        &json!({"event": "ready", "version": version, "document": state(session)}),
    )?;
    let mut before = document::fingerprint(session);
    loop {
        let line = match lines.next_line()? {
            Line::End => return Ok(()),
            Line::TooLong => {
                let text = format!("The request is longer than {limit} bytes");
                send(output, &failure(&Value::Null, "too_long", text, None))?;
                continue;
            }
            Line::Text(line) if line.trim_ascii().is_empty() => continue,
            Line::Text(line) => line,
        };
        let answer = match serde_json::from_slice::<Value>(&line) {
            Err(e) => failure(
                &Value::Null,
                "invalid_json",
                format!("The line is not valid JSON: {e}"),
                None,
            ),
            Ok(request) => answer(session, &request, output)?,
        };
        let after = document::fingerprint(session);
        if after != before {
            before = after;
            send(
                output,
                &json!({"event": "changed", "id": answer["id"], "document": state(session)}),
            )?;
        }
        send(output, &answer)?;
    }
}

fn answer(
    session: &mut StudioSession,
    request: &Value,
    output: &mut impl Write,
) -> io::Result<Value> {
    let id = &request["id"];
    let wrong = |text: &str| Ok(failure(id, "invalid_request", text, None));
    let Some(object) = request.as_object() else {
        return wrong("The request must be a JSON object");
    };
    if !(id.is_null() || id.is_string() || id.is_number()) {
        return Ok(failure(
            &Value::Null,
            "invalid_request",
            "The `id` must be a string or a number",
            None,
        ));
    }
    if let Some(key) = object
        .keys()
        .find(|k| !["id", "command", "params"].contains(&k.as_str()))
    {
        return wrong(&format!("The request has the unknown key `{key}`"));
    }
    let Some(name) = request["command"].as_str() else {
        return wrong("The request has no `command`");
    };
    let mut problem = None;
    let cancelled = AtomicBool::new(false);
    let result = tools::execute(
        &mut Context {
            session,
            cancelled: &cancelled,
            progress: &mut |done, total, text| {
                let event = json!({"event": "progress", "id": id, "done": done, "total": total, "text": text});
                problem = send(output, &event).err().or(problem.take());
            },
        },
        name,
        &request["params"],
    );
    if let Some(e) = problem {
        return Err(e);
    }
    Ok(match result {
        Err(f) => failure(
            id,
            if f.internal { "internal" } else { "failed" },
            f.message,
            f.schema,
        ),
        Ok(done) => {
            let mut answer = json!({"id": id, "ok": true, "result": done.structured});
            for content in &done.content {
                if let Content::Png(bytes) = content {
                    answer["png"] = json!(preview::base64(bytes));
                }
            }
            answer
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattlecraft_engine::rt_core::color::Rgba8;

    fn talk(input: &str) -> Vec<Value> {
        let mut session = StudioSession::new_blank("t", 32, 16, Rgba8::white());
        let mut output = Vec::new();
        serve(&mut session, input.as_bytes(), &mut output, 200).unwrap();
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn each_request_gets_one_answer_with_its_id() {
        let out = talk(concat!(
            "{\"id\": 1, \"command\": \"image.adjustments.invert\"}\n",
            "\n",
            "{\"id\": \"b\", \"command\": \"get_document_info\", \"params\": {\"histogram\": false}}\r\n",
            "{\"id\": 3, \"command\": \"undo\"}",
        ));
        assert_eq!(out[0]["event"], "ready");
        assert_eq!(
            (&out[1]["event"], &out[1]["id"]),
            (&json!("changed"), &json!(1))
        );
        assert_eq!((&out[2]["id"], &out[2]["ok"]), (&json!(1), &json!(true)));
        assert_eq!(
            (&out[3]["id"], &out[3]["result"]["width"]),
            (&json!("b"), &json!(32))
        );
        assert_eq!(out[4]["event"], "changed");
        assert_eq!((&out[5]["id"], &out[5]["ok"]), (&json!(3), &json!(true)));
        assert_eq!(out.len(), 6);
    }

    #[test]
    fn a_wrong_request_gets_an_error_and_the_program_continues() {
        let long = format!("{{\"id\": 1, \"command\": \"{}\"}}", "x".repeat(300));
        for (line, code, id) in [
            ("{", "invalid_json", Value::Null),
            ("[]", "invalid_request", Value::Null),
            ("{\"id\": 4}", "invalid_request", json!(4)),
            (
                "{\"id\": {}, \"command\": \"undo\"}",
                "invalid_request",
                Value::Null,
            ),
            (
                "{\"id\": 4, \"command\": \"undo\", \"x\": 1}",
                "invalid_request",
                json!(4),
            ),
            ("{\"id\": 5, \"command\": \"nothing\"}", "failed", json!(5)),
            (
                "{\"id\": 6, \"command\": \"undo\", \"params\": {\"steps\": 0}}",
                "failed",
                json!(6),
            ),
            (long.as_str(), "too_long", Value::Null),
        ] {
            let out = talk(&format!(
                "{line}\n{{\"id\": 9, \"command\": \"get_layer_tree\"}}\n"
            ));
            assert_eq!(out.len(), 3, "{line}: {out:?}");
            assert_eq!(
                (&out[1]["error"]["code"], &out[1]["id"]),
                (&json!(code), &id),
                "{line}"
            );
            assert_eq!(out[2]["ok"], true, "{line}");
        }
    }
}
