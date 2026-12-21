//! The control channel of the window: `RattleCraft --control --read-root <dir> --write-root <dir>`.
//!
//! One thread reads a JSON request from each line of the standard input. The thread of the window runs it on the active
//! document, with the same code as `rattlecraft-cli control`. The answer is one line on the standard output. There is no
//! network port. The page `docs/studio5/cli.md` describes the format.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{Sender, channel};

use rattlecraft_engine::io_policy::IoPolicy;
use rattlecraft_engine::mcp::control::{self, Request};
use rattlecraft_engine::mcp::lines::{Line, LineReader};
use rattlecraft_engine::mcp::tools::{self, Access};
use rattlecraft_engine::mcp::{ServerOptions, document, window};
use rattlecraft_engine::rt_core::color::Rgba8;
use rattlecraft_engine::session::StudioSession;
use serde_json::{Value, json};

use crate::app::{AppState, DocTab, ToastKind};
use crate::geometry::Fit;
use crate::panels::{Lower, Panel};
use crate::platform::IN_BROWSER;
use crate::tools::{GROUPS, Tool};

/// Reads the arguments of the program. `None`: the program runs without the channel. The policy has the folders that the
/// requests can use. The person at the window can use all files.
pub fn options(arguments: impl IntoIterator<Item = OsString>) -> Option<Result<IoPolicy, String>> {
    let (mut on, mut read, mut write) = (false, None, None);
    let mut arguments = arguments.into_iter();
    while let Some(a) = arguments.next() {
        match a.to_str() {
            Some("--control") => on = true,
            Some("--read-root") => read = arguments.next(),
            Some("--write-root") => write = arguments.next(),
            _ => {}
        }
    }
    if !on || IN_BROWSER {
        return None;
    }
    Some(match (read, write) {
        (Some(read), Some(write)) => IoPolicy::confined(Path::new(&read), Path::new(&write)),
        _ => Err("--control needs --read-root <dir> and --write-root <dir>".into()),
    })
}

/// Starts the thread that reads the standard input.
pub fn connect(handle: rune::AppHandle<AppState>, io: IoPolicy) {
    std::thread::spawn(move || {
        let limit = ServerOptions::default().max_message_bytes;
        let result = serve(io::stdin(), &mut io::stdout(), limit, |line, events| {
            let io = io.clone();
            handle.update(move |st, _| run(st, &io, line.as_deref(), &mut |v| drop(events.send(v))));
        });
        handle.update(move |st, _| end(st, result));
    });
}

/// The other program closed the channel. The window closes too, but not with changes that are not saved.
fn end(st: &mut AppState, result: io::Result<()>) {
    if let Err(e) = result {
        st.error(format!("The control channel stopped. {e}"));
    } else if !st.home && st.docs.iter().any(|d| d.session.dirty) {
        st.info("The control channel ended. The window stays open, because a document has changes.");
    } else {
        std::process::exit(0);
    }
}

/// Reads requests until the input ends. `post` gives a line to the thread of the window. This thread sends the events and
/// then the answer. The line `None` asks for the first event of the channel.
pub fn serve(input: impl Read, output: &mut impl Write, limit: usize, mut post: impl FnMut(Option<Vec<u8>>, Sender<Value>)) -> io::Result<()> {
    let mut ask = |line: Option<Vec<u8>>, output: &mut dyn Write| -> io::Result<()> {
        let (sender, answers) = channel();
        post(line, sender);
        for v in answers {
            output.write_all(format!("{v}\n").as_bytes())?;
            output.flush()?;
        }
        Ok(())
    };
    let mut lines = LineReader::new(input, limit);
    ask(None, output)?;
    loop {
        match lines.next_line()? {
            Line::End => return Ok(()),
            Line::TooLong => control::send(output, &control::too_long(limit))?,
            Line::Text(line) if line.trim_ascii().is_empty() => {}
            Line::Text(line) => ask(Some(line), output)?,
        }
    }
}

/// Runs one line on the window. `event` receives the events and the answer in their order.
pub fn run(st: &mut AppState, io: &IoPolicy, line: Option<&[u8]>, event: &mut dyn FnMut(Value)) {
    let Some(line) = line else { return event(control::ready(st.session())) };
    let request = match control::parse(line) {
        Ok(r) => r,
        Err(answer) => return event(answer),
    };
    let before = mark(st);
    let answer = match window::find(&request.command) {
        Some(tool) => match tool.check(&request.params).and_then(|()| on_window(st, io, &request)) {
            Ok(result) => control::success(&request.id, result),
            Err(e) => control::failure(&request.id, "failed", e, Some(tool.input_schema())),
        },
        None => on_document(st, io, &request, event),
    };
    if mark(st) != before {
        event(control::changed(&request.id, st.session()));
    }
    event(answer);
}

/// Changes when the person or a request shows or changes a document.
fn mark(st: &AppState) -> (bool, usize, usize, u64) {
    (st.home, st.docs.len(), st.active, document::fingerprint(st.session()))
}

/// The requests that belong to the window.
fn on_window(st: &mut AppState, io: &IoPolicy, request: &Request) -> Result<Value, String> {
    let text = |key: &str| request.params[key].as_str().unwrap_or_default();
    match request.command.as_str() {
        "window_list_tabs" => {}
        "window_select_tab" => {
            let index = request.params["index"].as_u64().unwrap_or(u64::MAX) as usize;
            if st.home || index >= st.docs.len() {
                return Err(format!("There is no tab {index}. Read the tabs with window_list_tabs"));
            }
            st.activate(index);
        }
        "window_open_file" => {
            let mut session = StudioSession::new_blank("Untitled", 1, 1, Rgba8::transparent());
            session.io = io.clone();
            session.open_path(Path::new(text("path")))?;
            show(st, session);
        }
        "window_select_tool" => {
            let mut all = GROUPS.iter().flat_map(|(_, t)| t.iter().copied());
            let tool = all.find(|t: &Tool| t.name().eq_ignore_ascii_case(text("tool"))).ok_or_else(|| {
                let names: Vec<&str> = GROUPS.iter().flat_map(|(_, t)| t.iter().map(|t| t.name())).collect();
                format!("There is no tool `{}`. The tools are: {}", text("tool"), names.join(", "))
            })?;
            st.set_tool(tool);
        }
        "window_show_panel" => {
            let is = |name: &str| name.eq_ignore_ascii_case(text("panel"));
            if let Some(p) = Panel::ALL.iter().find(|p| is(p.name())) {
                st.show_panel(*p);
            } else if let Some(l) = Lower::ALL.iter().find(|l| is(l.name())) {
                st.show_lower(*l);
            } else {
                let names: Vec<&str> = Panel::ALL.iter().map(|p| p.name()).chain(Lower::ALL.iter().map(|l| l.name())).collect();
                return Err(format!("There is no panel `{}`. The panels are: {}", text("panel"), names.join(", ")));
            }
        }
        "window_read_messages" => {
            let list: Vec<Value> = st
                .visible_toasts()
                .map(|(_, t)| json!({"text": t.text, "error": t.kind == ToastKind::Error, "seconds": t.created.elapsed().as_secs()}))
                .collect();
            return Ok(json!({"messages": list}));
        }
        "window_state" => {
            return Ok(json!({
                "home": st.home,
                "active": st.active,
                "tool": st.tools.tool.name(),
                "panel": st.panel.map(|p| p.name()),
                "lower_panel": st.lower.name(),
                "timeline": st.timeline_open,
                "zoom_percent": st.doc_view().zoom * 100.0,
                "quick_mask": st.quick_mask,
                "dialog_open": st.dialog.is_some(),
                "person_is_drawing": st.gesture_active(),
            }));
        }
        other => return Err(format!("Unknown request `{other}`")),
    }
    Ok(tabs(st))
}

fn tabs(st: &AppState) -> Value {
    // The start page has no document.
    let docs: &[DocTab] = if st.home { &[] } else { &st.docs };
    let list: Vec<Value> = docs
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let mut v = control::state(&d.session);
            v["index"] = json!(i);
            v["path"] = json!(d.session.path.as_ref().map(|p| p.display().to_string()));
            v
        })
        .collect();
    json!({"home": st.home, "active": st.active, "tabs": list, "tool": st.tools.tool.name()})
}

/// Shows a new session in a tab. The person at the window can use all files.
fn show(st: &mut AppState, mut session: StudioSession) {
    session.io = st.session().io.clone();
    st.add_doc(session);
}

/// The commands and the tools of the MCP server on the active document.
fn on_document(st: &mut AppState, io: &IoPolicy, request: &Request, event: &mut dyn FnMut(Value)) -> Value {
    let refuse = |text: &str| control::failure(&request.id, "failed", text, None);
    // A new document gets its own tab. It does not replace the work of the person.
    if matches!(request.command.as_str(), "new_document" | "open_document") {
        let mut session = StudioSession::new_blank("Untitled", 1, 1, Rgba8::transparent());
        session.io = io.clone();
        let answer = control::answer(&mut session, request, event);
        if answer["ok"] == true {
            show(st, session);
        }
        return answer;
    }
    let only_reads = tools::find(&request.command).is_some_and(|t| t.access == Access::Read);
    if !only_reads {
        if st.home {
            return refuse("No document is open. Use new_document or window_open_file");
        }
        if st.dialog.is_some() {
            return refuse("A dialog is open in the window. Wait until the person closes it");
        }
        if st.gesture_active() {
            return refuse("The person draws or moves something now. Send the request again");
        }
        st.commit_typing();
    }
    let size = st.doc_size();
    // The limits for files are only for the request.
    let own = std::mem::replace(&mut st.session_mut().io, io.clone());
    let answer = control::answer(st.session_mut(), request, event);
    st.session_mut().io = own;
    if !only_reads {
        st.touch();
        if st.doc_size() != size {
            st.tab_mut().view.fit = Fit::Open;
        }
        st.autosave_if_due();
    }
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder for one test with the folders `read` and `write`.
    fn folder(name: &str) -> (std::path::PathBuf, IoPolicy) {
        let base = std::env::temp_dir().join(format!("rc_control_{name}_{}", std::process::id()));
        std::fs::create_dir_all(base.join("read")).unwrap();
        std::fs::create_dir_all(base.join("write")).unwrap();
        let io = IoPolicy::confined(&base.join("read"), &base.join("write")).unwrap();
        (base, io)
    }

    /// Sends the lines to a window and returns all lines of the output.
    fn talk(st: &mut AppState, io: &IoPolicy, lines: &[Value]) -> Vec<Value> {
        let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output, 4096, |line, sender| run(st, io, line.as_deref(), &mut |v| sender.send(v).unwrap())).unwrap();
        String::from_utf8(output).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    fn answers(lines: &[Value]) -> Vec<&Value> {
        lines.iter().filter(|l| l.get("ok").is_some()).collect()
    }

    fn arguments(list: &[&str]) -> Option<Result<IoPolicy, String>> {
        options(list.iter().map(OsString::from))
    }

    #[test]
    fn the_channel_needs_both_folders() {
        let (base, io) = folder("arguments");
        let (read, write) = (base.join("read"), base.join("write"));
        let (read, write) = (read.to_str().unwrap(), write.to_str().unwrap());
        assert_eq!(arguments(&["picture.png", "--read-root", read]), None);
        assert!(arguments(&["--control"]).unwrap().is_err());
        assert!(arguments(&["--control", "--read-root", read]).unwrap().is_err());
        assert!(arguments(&["--control", "--read-root", read, "--write-root", "relative"]).unwrap().is_err());
        assert_eq!(arguments(&["--control", "--read-root", read, "--write-root", write]), Some(Ok(io)));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_request_changes_the_active_document() {
        let (base, io) = folder("active");
        let mut st = AppState::new(true);
        st.add_doc(StudioSession::new_blank("test", 32, 16, Rgba8::white()));
        let (before, steps) = (st.session().composite_rgba().data, st.session().past.len());
        let out = talk(
            &mut st,
            &io,
            &[json!({"id": 1, "command": "image.adjustments.invert"}), json!({"id": 2, "command": "nothing"}), json!([])],
        );
        assert_eq!(out[0]["event"], "ready");
        assert_eq!((&out[1]["event"], &out[1]["id"]), (&json!("changed"), &json!(1)));
        let ok: Vec<&Value> = answers(&out).iter().map(|a| &a["ok"]).collect();
        assert_eq!(ok, [&json!(true), &json!(false), &json!(false)]);
        assert_ne!(st.session().composite_rgba().data, before);
        assert_eq!(st.session().past.len(), steps + 1);
        // The person can still use all files.
        assert_eq!(st.session().io, IoPolicy::unrestricted());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn the_files_of_a_request_stay_in_the_folders() {
        let (base, io) = folder("files");
        let mut st = AppState::new(true);
        let (inside, outside) = (base.join("write/a.png"), base.join("a.png"));
        let out = talk(
            &mut st,
            &io,
            &[
                json!({"id": 1, "command": "save_document", "params": {"path": outside, "copy": true}}),
                json!({"id": 2, "command": "save_document", "params": {"path": inside, "copy": true}}),
                json!({"id": 3, "command": "window_open_file", "params": {"path": inside}}),
            ],
        );
        let ok: Vec<bool> = answers(&out).iter().filter_map(|a| a["ok"].as_bool()).collect();
        assert_eq!(ok, [false, true, false]);
        assert!(!outside.exists() && inside.exists());
        std::fs::rename(&inside, base.join("read/a.png")).unwrap();
        let tabs = st.docs.len();
        let out = talk(&mut st, &io, &[json!({"id": 4, "command": "window_open_file", "params": {"path": "a.png"}})]);
        assert_eq!(answers(&out)[0]["result"]["tabs"].as_array().unwrap().len(), tabs + 1);
        assert_eq!((st.docs.len(), st.active), (tabs + 1, tabs));
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn the_requests_for_the_window_work() {
        let (base, io) = folder("window");
        let mut st = AppState::new(true);
        st.error("A message");
        let out = talk(
            &mut st,
            &io,
            &[
                json!({"id": 1, "command": "new_document", "params": {"width": 20, "height": 10}}),
                json!({"id": 2, "command": "window_select_tab", "params": {"index": 0}}),
                json!({"id": 3, "command": "window_select_tab", "params": {"index": 7}}),
                json!({"id": 4, "command": "window_select_tool", "params": {"tool": "eraser"}}),
                json!({"id": 5, "command": "window_show_panel", "params": {"panel": "History"}}),
                json!({"id": 6, "command": "window_show_panel", "params": {"panel": "Nothing"}}),
                json!({"id": 7, "command": "window_read_messages"}),
                json!({"id": 8, "command": "window_state"}),
            ],
        );
        let all = answers(&out);
        let ok: Vec<bool> = all.iter().filter_map(|a| a["ok"].as_bool()).collect();
        assert_eq!(ok, [true, true, false, true, true, false, true, true]);
        assert_eq!((st.docs.len(), st.active, st.panel), (2, 0, Some(Panel::History)));
        assert_eq!(st.tools.tool, Tool::Eraser);
        assert_eq!(all[1]["result"]["tabs"][1]["width"], 20);
        assert_eq!(all[6]["result"]["messages"][0]["text"], "A message");
        assert_eq!((&all[7]["result"]["tool"], &all[7]["result"]["panel"]), (&json!("Eraser"), &json!("History")));
        std::fs::remove_dir_all(base).unwrap();
    }
}
