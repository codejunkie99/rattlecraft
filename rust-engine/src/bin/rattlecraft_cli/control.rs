//! `control`: a program sends one JSON request on each line and reads one JSON answer for each
//! request. The document stays open between two requests.

use std::io::{self, ErrorKind, Read, Write};

use rattlecraft_engine::io_policy::IoPolicy;
use rattlecraft_engine::mcp::lines::{Line, LineReader};
use rattlecraft_engine::mcp::{ServerOptions, control, document};
use rattlecraft_engine::session::StudioSession;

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

pub fn serve(
    session: &mut StudioSession,
    input: impl Read,
    output: &mut impl Write,
    limit: usize,
) -> io::Result<()> {
    let mut lines = LineReader::new(input, limit);
    control::send(output, &control::ready(session))?;
    let mut before = document::fingerprint(session);
    loop {
        let line = match lines.next_line()? {
            Line::End => return Ok(()),
            Line::TooLong => {
                control::send(output, &control::too_long(limit))?;
                continue;
            }
            Line::Text(line) if line.trim_ascii().is_empty() => continue,
            Line::Text(line) => line,
        };
        let mut problem = None;
        let answer = match control::parse(&line) {
            Err(answer) => answer,
            Ok(request) => control::answer(session, &request, &mut |event| {
                problem = control::send(output, &event).err().or(problem.take());
            }),
        };
        if let Some(e) = problem {
            return Err(e);
        }
        let after = document::fingerprint(session);
        if after != before {
            before = after;
            control::send(output, &control::changed(&answer["id"], session))?;
        }
        control::send(output, &answer)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rattlecraft_engine::rt_core::color::Rgba8;
    use serde_json::{Value, json};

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
