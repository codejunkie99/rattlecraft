//! The control channel of the window: `RattleCraft --control --read-root <dir> --write-root <dir>`.
//!
//! One thread reads a JSON request from each line of the standard input. The thread of the window runs it on the active
//! document, with the same code as `rattlecraft-cli control`. The answer is one line on the standard output. There is no
//! network port. The page `docs/studio5/cli.md` describes the format.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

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
        let seen = Arc::new(Mutex::new(None::<Mark>));
        let result = serve(io::stdin(), &mut io::stdout(), limit, |line, events| {
            let (io, seen) = (io.clone(), Arc::clone(&seen));
            handle.update(move |st, _| {
                let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
                run(st, &io, &mut seen, line.as_deref(), &mut |v| drop(events.send(v)));
            });
        });
        let (sender, last) = channel();
        handle.update(move |st, _| end(st, result, &sender));
        // This thread writes the event, because a full pipe must not stop the window.
        for event in last {
            drop(control::send(&mut io::stdout(), &event));
        }
    });
}

/// The other program closed the channel. The window closes too, but not with changes that are not saved. The event `end`
/// tells the other program that it can stop the window: the automatic copies are complete.
fn end(st: &mut AppState, result: io::Result<()>, event: &Sender<Value>) {
    st.commit_typing();
    let changes = !st.home && (st.gesture_active() || st.docs.iter().any(|d| d.session.dirty));
    if result.is_ok() && !changes {
        std::process::exit(0);
    }
    let failed = copy_changes(st);
    match result {
        Err(e) => st.error(format!("The control channel stopped. {e}")),
        Ok(()) => st.info("The control channel ended. The window stays open, because a document has changes."),
    }
    if let Some(e) = failed.first() {
        st.error(format!("Autosave failed. {e}"));
    }
    drop(event.send(json!({"event": "end", "copies_failed": failed.len()})));
}

/// Writes the automatic copy of each document with changes now. The result has the errors.
fn copy_changes(st: &mut AppState) -> Vec<String> {
    if st.home {
        return Vec::new();
    }
    // The engine writes no copy while a preview is open. The preview is not a part of the document.
    if st.preview_active() {
        while st.cancel_dialog() {}
        st.preview_cancel();
    }
    st.docs.iter_mut().filter(|d| d.session.dirty).filter_map(|d| d.session.autosave().err()).collect()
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

/// Runs one line on the window. `event` receives the events and the answer in their order. `seen` keeps the state after the
/// last request, so the event `changed` also comes after a change by the person.
pub fn run(st: &mut AppState, io: &IoPolicy, seen: &mut Option<Mark>, line: Option<&[u8]>, event: &mut dyn FnMut(Value)) {
    let Some(line) = line else {
        *seen = Some(mark(st));
        return event(control::ready(st.session()));
    };
    let request = match control::parse(line) {
        Ok(r) => r,
        Err(answer) => return event(answer),
    };
    let before = seen.take().unwrap_or_else(|| mark(st));
    let answer = match window::find(&request.command) {
        Some(tool) => {
            let allowed = tool.check(&request.params).and_then(|()| if tool.read_only { Ok(()) } else { free(st) });
            match allowed.and_then(|()| on_window(st, io, &request)) {
                Ok(result) => control::success(&request.id, result),
                Err(e) => control::failure(&request.id, "failed", e, Some(tool.input_schema())),
            }
        }
        None => on_document(st, io, &request, event),
    };
    let after = mark(st);
    if after != before {
        event(control::changed(&request.id, st.session()));
    }
    *seen = Some(after);
    event(answer);
}

/// Changes when the person or a request shows or changes a document.
type Mark = (bool, usize, usize, u64);

fn mark(st: &AppState) -> Mark {
    (st.home, st.docs.len(), st.active, document::fingerprint(st.session()))
}

/// Gives an error while a dialog is open or while the person draws. Another tab or tool cancels a dialog and a drag.
fn free(st: &AppState) -> Result<(), String> {
    if st.dialog.is_some() {
        return Err("A dialog is open in the window. Wait until the person closes it".into());
    }
    if st.gesture_active() {
        return Err("The person draws or moves something now. Send the request again".into());
    }
    Ok(())
}

/// The commands and the tools that a request runs, with their parameters.
fn steps(request: &Request) -> Vec<(&str, &Value)> {
    fn step(v: &Value) -> (&str, &Value) {
        (v["id"].as_str().unwrap_or_default(), &v["params"])
    }
    match request.command.as_str() {
        "dispatch_command" => vec![step(&request.params)],
        "run_commands" => request.params["commands"].as_array().into_iter().flatten().map(step).collect(),
        own => vec![(own, &request.params)],
    }
}

/// True for a step that makes a new document without the open document. The engine puts it in the place of the open document,
/// and undo cannot bring the old document back.
fn makes_document((id, params): &(&str, &Value)) -> bool {
    let has = |key: &str| !params[key].is_null();
    match *id {
        "new_document" | "open_document" | "file.new" | "file.open" | "file.openRaw" | "file.recovery.restore" => true,
        "file.import.animation" | "file.import.imageSequence" | "file.scripts.loadFilesIntoStack" => true,
        "file.scripts.contactSheet" => !has("outputDir"),
        "file.scripts.picturePackage" => has("path"),
        "file.scripts.statistics" => has("files") || has("input"),
        "image.hdrMerge" | "image.focusStack" | "image.panoramaStitch" => has("paths"),
        _ => false,
    }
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
            let mut session = blank(st);
            session.with_file_limits(io, |s| s.open_path(Path::new(text("path"))))?;
            st.add_doc(session);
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

/// A session for a new tab. The person at the window can use all files.
fn blank(st: &AppState) -> StudioSession {
    let mut session = StudioSession::new_blank("Untitled", 1, 1, Rgba8::transparent());
    session.io = st.session().io.clone();
    session
}

/// The commands and the tools of the MCP server on the active document.
fn on_document(st: &mut AppState, io: &IoPolicy, request: &Request, event: &mut dyn FnMut(Value)) -> Value {
    let refuse = |text: &str| control::failure(&request.id, "failed", text, None);
    let only_reads = tools::find(&request.command).is_some_and(|t| t.access == Access::Read);
    if !only_reads && let Err(e) = free(st) {
        return refuse(&e);
    }
    let steps = steps(request);
    // A new document gets its own tab. It does not replace the work of the person.
    if steps.first().is_some_and(makes_document) {
        let mut session = blank(st);
        let start = document::fingerprint(&session);
        let answer = session.with_file_limits(io, |s| control::answer(s, request, event));
        // A list of commands can fail after its first command. The document then stays, as in the engine.
        if answer["ok"] == true || document::fingerprint(&session) != start {
            st.add_doc(session);
        }
        return answer;
    }
    // These two commands need the open document and then replace it.
    let of_open = ["history.newDocumentFromState", "file.scripts.picturePackage"];
    if let Some((id, _)) = steps.iter().find(|s| makes_document(s) || of_open.contains(&s.0)) {
        return refuse(&format!("`{id}` replaces the document of the person. Make a new document with the first command of a request"));
    }
    if !only_reads {
        if st.home {
            return refuse("No document is open. Use new_document or window_open_file");
        }
        st.commit_typing();
    }
    let size = st.doc_size();
    // The limits for files are only for the request.
    let answer = st.session_mut().with_file_limits(io, |s| control::answer(s, request, event));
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
        let (mut output, mut seen) = (Vec::new(), None);
        serve(input.as_bytes(), &mut output, 4096, |line, sender| {
            run(st, io, &mut seen, line.as_deref(), &mut |v| sender.send(v).unwrap());
        })
        .unwrap();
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
        let out = talk(&mut st, &io, &[json!({"id": 1, "command": "image.adjustments.invert"}), json!({"id": 2, "command": "nothing"}), json!([])]);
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
    fn a_new_document_does_not_replace_the_work_of_the_person() {
        let (base, io) = folder("replace");
        let mut st = AppState::new(true);
        st.add_doc(StudioSession::new_blank("work", 32, 16, Rgba8::white()));
        let new = json!({"id": "file.new", "params": {"width": 8, "height": 4}});
        let invert = json!({"id": "image.adjustments.invert"});
        let out = talk(
            &mut st,
            &io,
            &[
                json!({"id": 1, "command": "image.adjustments.invert"}),
                json!({"id": 2, "command": "file.new", "params": {"width": 8, "height": 4}}),
                json!({"id": 3, "command": "dispatch_command", "params": new}),
                json!({"id": 4, "command": "run_commands", "params": {"commands": [new, invert]}}),
                json!({"id": 5, "command": "window_select_tab", "params": {"index": 1}}),
                json!({"id": 6, "command": "run_commands", "params": {"commands": [invert, new]}}),
                json!({"id": 7, "command": "history.newDocumentFromState"}),
            ],
        );
        let ok: Vec<bool> = answers(&out).iter().filter_map(|a| a["ok"].as_bool()).collect();
        assert_eq!(ok, [true, true, true, true, true, false, false]);
        assert_eq!((st.docs.len(), st.active, st.doc_size()), (5, 1, [32, 16]));
        assert!(st.session().dirty && st.session().can_undo());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn the_channel_reports_a_change_by_the_person() {
        let (base, io) = folder("person");
        let mut st = AppState::new(true);
        st.add_doc(StudioSession::new_blank("work", 32, 16, Rgba8::white()));
        let (mut seen, mut out) = (None, Vec::new());
        run(&mut st, &io, &mut seen, None, &mut |v| out.push(v));
        assert!(st.cmd("image.adjustments.invert"));
        for id in [1, 2] {
            let line = json!({"id": id, "command": "window_state"}).to_string();
            run(&mut st, &io, &mut seen, Some(line.as_bytes()), &mut |v| out.push(v));
        }
        let events: Vec<&Value> = out.iter().map(|v| &v["event"]).collect();
        assert_eq!(events, [&json!("ready"), &json!("changed"), &Value::Null, &Value::Null]);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_request_does_not_cancel_a_drag() {
        let (base, io) = folder("drag");
        let mut st = AppState::new(true);
        st.add_doc(StudioSession::new_blank("work", 32, 16, Rgba8::white()));
        let (tool, at) = (st.tools.tool, [4.0, 4.0]);
        st.tools.gesture = Some(crate::tools::Gesture { tool, start: at, start_at: at, last: at, moved: true });
        let out = talk(
            &mut st,
            &io,
            &[
                json!({"id": 1, "command": "window_select_tab", "params": {"index": 0}}),
                json!({"id": 2, "command": "window_select_tool", "params": {"tool": "eraser"}}),
                json!({"id": 3, "command": "new_document", "params": {"width": 20, "height": 10}}),
                json!({"id": 4, "command": "window_state"}),
            ],
        );
        let ok: Vec<bool> = answers(&out).iter().filter_map(|a| a["ok"].as_bool()).collect();
        assert_eq!(ok, [false, false, false, true]);
        assert_eq!((st.docs.len(), st.active, st.tools.tool), (2, 1, tool));
        assert!(st.gesture_active());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn the_end_of_the_channel_writes_the_automatic_copies() {
        let (base, _) = folder("end");
        let mut st = AppState::new(true);
        st.add_doc(StudioSession::new_blank("work", 32, 16, Rgba8::white()));
        st.session_mut().dirty = true;
        st.session_mut().autosave_path = base.join("autosave.rcraft").display().to_string();
        let (sender, last) = channel();
        end(&mut st, Ok(()), &sender);
        assert_eq!(last.try_recv(), Ok(json!({"event": "end", "copies_failed": 0})));
        let copies = st.session().recovery_files();
        assert_eq!((copies.len(), copies[0].title.as_str(), copies[0].own), (1, "work", true));
        assert!(st.session().dirty);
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
