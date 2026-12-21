//! The message loop of the MCP server.
//!
//! One thread reads the messages. It answers `initialize` and `ping` immediately and it marks
//! cancelled requests, also while a command runs. All other requests go into a queue, and the
//! calling thread runs them in their order. Thus the document needs no lock.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};

use super::lines::{Line, LineReader};
use super::protocol::{
    INTERNAL_ERROR, METHOD_NOT_FOUND, Message, PARSE_ERROR, RpcError, Version, failure,
    is_valid_id, notification, parse_message, success,
};
use super::tools::{self, Access, Context, TOOLS};
use super::window::{self, Remote};
use super::{document, preview, prompts, resources, run};
use crate::session::StudioSession;

/// The largest number of messages in one batch.
const MAX_BATCH: usize = 1000;
/// The largest number of requests that wait. The reader stops reading at this limit.
const MAX_QUEUED_JOBS: usize = 1024;

#[derive(Clone, Copy, Debug)]
pub struct ServerOptions {
    /// The limit for the length of one message. The server discards a longer message and
    /// answers with an error.
    pub max_message_bytes: usize,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            max_message_bytes: 4 * 1024 * 1024,
        }
    }
}

/// One request that waits or runs.
struct Call {
    id: Value,
    method: String,
    params: Value,
    version: Version,
    cancelled: Arc<AtomicBool>,
}

enum Entry {
    /// An answer that the reader made, for its position in the batch answer.
    Ready(Value),
    Call(Call),
}

enum Job {
    Single(Call),
    Batch(Vec<Entry>),
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<(Job, usize)>,
    bytes: usize,
    /// The input ended. No more jobs arrive.
    finished: bool,
}

struct Shared {
    output: Mutex<Box<dyn Write + Send>>,
    /// The client does not read the output any more.
    closed: AtomicBool,
    /// The version of the session, after `initialize`.
    version: Mutex<Option<Version>>,
    queue: Mutex<Queue>,
    signal: Condvar,
    /// The requests without an answer, with the JSON text of the id as the key.
    pending: Mutex<HashMap<String, Arc<AtomicBool>>>,
    read_error: Mutex<Option<String>>,
    instructions: String,
    options: ServerOptions,
}

/// Locks a mutex. A panic in another thread does not make the data of this module invalid.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn send(&self, message: &Value) {
        let mut line = message.to_string();
        line.push('\n');
        let mut output = lock(&self.output);
        if output
            .write_all(line.as_bytes())
            .and_then(|()| output.flush())
            .is_err()
        {
            drop(output);
            self.closed.store(true, Ordering::Relaxed);
            // The lock makes sure that a waiting thread sees the new value.
            let _queue = lock(&self.queue);
            self.signal.notify_all();
        }
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed)
    }

    /// Adds a job. The reader waits here if the queue is full.
    fn push(&self, job: Job, bytes: usize) {
        let limit = self.options.max_message_bytes.saturating_mul(4);
        let mut queue = lock(&self.queue);
        while !self.is_closed()
            && !queue.jobs.is_empty()
            && (queue.jobs.len() >= MAX_QUEUED_JOBS || queue.bytes + bytes > limit)
        {
            queue = self
                .signal
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
        queue.bytes += bytes;
        queue.jobs.push_back((job, bytes));
        self.signal.notify_all();
    }

    /// Waits for the next job. `None` means that the server must stop.
    fn next(&self) -> Option<Job> {
        let mut queue = lock(&self.queue);
        loop {
            if self.is_closed() {
                return None;
            }
            if let Some((job, bytes)) = queue.jobs.pop_front() {
                queue.bytes -= bytes;
                self.signal.notify_all();
                return Some(job);
            }
            if queue.finished {
                return None;
            }
            queue = self
                .signal
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Tells the worker that the input ended, also if the reader thread stops unexpectedly.
struct Finish(Arc<Shared>);

impl Drop for Finish {
    fn drop(&mut self) {
        lock(&self.0.queue).finished = true;
        self.0.signal.notify_all();
    }
}

/// Runs the server until the input ends or the client closes the output. The function
/// completes the requests that wait before it returns.
///
/// Set the file policy in `session.io` first. The function does not change it.
pub fn serve<R, W>(
    session: &mut StudioSession,
    input: R,
    output: W,
    options: ServerOptions,
) -> Result<(), String>
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    serve_with(session, None, input, output, options)
}

/// As [`serve`], but the tools run in an open window. `session` gives only the file policy for
/// the text that describes the server.
pub fn serve_window<R, W>(
    session: &mut StudioSession,
    window: &mut dyn Remote,
    input: R,
    output: W,
    options: ServerOptions,
) -> Result<(), String>
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    serve_with(session, Some(window), input, output, options)
}

fn serve_with<'a, R, W>(
    session: &'a mut StudioSession,
    window: Option<&'a mut dyn Remote>,
    input: R,
    output: W,
    options: ServerOptions,
) -> Result<(), String>
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
{
    let shared = Arc::new(Shared {
        output: Mutex::new(Box::new(output)),
        closed: AtomicBool::new(false),
        version: Mutex::new(None),
        queue: Mutex::default(),
        signal: Condvar::new(),
        pending: Mutex::default(),
        read_error: Mutex::new(None),
        instructions: instructions(session, window.is_some()),
        options,
    });
    // The thread is not joined. It can wait for input after the client closed the output.
    let finish = Finish(Arc::clone(&shared));
    std::thread::Builder::new()
        .name("mcp-reader".into())
        .spawn(move || read_messages(&finish.0, input))
        .map_err(|e| format!("Cannot start the reader thread: {e}"))?;

    let mut worker = Worker {
        session,
        window,
        shared: &shared,
        subscriptions: BTreeSet::new(),
        seen: 0,
    };
    while let Some(job) = shared.next() {
        worker.run(job);
    }
    match lock(&shared.read_error).take() {
        Some(error) => Err(format!("Cannot read the messages of the client: {error}")),
        None => Ok(()),
    }
}

/// The text that a client can give to a language model.
fn instructions(session: &StudioSession, window: bool) -> String {
    let mut text = String::from(
        "RattleCraft is a layered image editor. The server has one open document. \
         Find a command with search_commands, run it with dispatch_command, and check the \
         result with get_preview. Commands change the active layer inside the selection. \
         Select a layer with select_layer. Each edit is one undo step.",
    );
    if window {
        text.push_str(
            " The tools work in an open window, on the document of the active tab. A person can \
             see and change this document at the same time. window_list_tabs shows all documents.",
        );
    }
    if let (Some(read), Some(write)) = (session.io.read_root(), session.io.write_root()) {
        text.push_str(&format!(
            " The server reads files only in {} and writes files only in {}. A relative path \
             starts at these folders.",
            read.display(),
            write.display()
        ));
    }
    text
}

fn read_messages(shared: &Shared, input: impl Read) {
    let limit = shared.options.max_message_bytes;
    let mut lines = LineReader::new(input, limit);
    while !shared.is_closed() {
        match lines.next_line() {
            Ok(Line::Text(line)) => receive(shared, &line),
            Ok(Line::TooLong) => {
                let text = format!("The message is longer than {limit} bytes");
                shared.send(&failure(&Value::Null, &RpcError::invalid_request(text)));
            }
            Ok(Line::End) => return,
            Err(e) => {
                *lock(&shared.read_error) = Some(e.to_string());
                return;
            }
        }
    }
}

fn receive(shared: &Shared, line: &[u8]) {
    // Some programs on Windows write a byte order mark before the first line.
    let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
    if line.iter().all(u8::is_ascii_whitespace) {
        return;
    }
    match serde_json::from_slice(line) {
        Err(e) => {
            let error = RpcError::new(PARSE_ERROR, format!("Invalid JSON: {e}"));
            shared.send(&failure(&Value::Null, &error));
        }
        Ok(Value::Array(items)) => receive_batch(shared, items, line.len()),
        Ok(value) => match accept(shared, value, false) {
            Step::Nothing => {}
            Step::Answer(answer) => shared.send(&answer),
            Step::Run(call) => shared.push(Job::Single(call), line.len()),
        },
    }
}

fn receive_batch(shared: &Shared, items: Vec<Value>, bytes: usize) {
    let problem = match *lock(&shared.version) {
        None => Some("Send `initialize` before a batch".to_string()),
        Some(v) if !v.has_batches() => Some(format!(
            "The protocol version {} has no batches. Send one message on each line",
            v.as_str()
        )),
        _ if items.is_empty() => Some("The batch is empty".into()),
        _ if items.len() > MAX_BATCH => Some(format!("A batch can have {MAX_BATCH} messages")),
        _ => None,
    };
    if let Some(text) = problem {
        shared.send(&failure(&Value::Null, &RpcError::invalid_request(text)));
        return;
    }
    let mut entries = Vec::new();
    for item in items {
        match accept(shared, item, true) {
            Step::Nothing => {}
            Step::Answer(answer) => entries.push(Entry::Ready(answer)),
            Step::Run(call) => entries.push(Entry::Call(call)),
        }
    }
    if !entries.is_empty() {
        shared.push(Job::Batch(entries), bytes);
    }
}

enum Step {
    /// A notification or an answer. The server does not reply.
    Nothing,
    Answer(Value),
    Run(Call),
}

/// Handles a message as far as this is possible without the document.
fn accept(shared: &Shared, value: Value, in_batch: bool) -> Step {
    let (id, method, params) = match parse_message(value) {
        Err((id, error)) => return Step::Answer(failure(&id, &error)),
        Ok(Message::Response) => return Step::Nothing,
        Ok(Message::Notification { method, params }) => {
            if method == "notifications/cancelled"
                && let Some(flag) = lock(&shared.pending).get(&params["requestId"].to_string())
            {
                flag.store(true, Ordering::Relaxed);
            }
            return Step::Nothing;
        }
        Ok(Message::Request { id, method, params }) => (id, method, params),
    };
    let fail = |error: RpcError| Step::Answer(failure(&id, &error));
    if !params.is_object() {
        return fail(RpcError::invalid_params("`params` must be an object"));
    }
    if method == "ping" {
        return Step::Answer(success(&id, json!({})));
    }
    let mut version = lock(&shared.version);
    if method == "initialize" {
        if in_batch {
            return fail(RpcError::invalid_request(
                "`initialize` must not be in a batch",
            ));
        }
        if version.is_some() {
            return fail(RpcError::invalid_request(
                "The session is initialized already",
            ));
        }
        let requested = &params["protocolVersion"];
        if !requested.is_null() && !requested.is_string() {
            return fail(RpcError::invalid_params(
                "`protocolVersion` must be a string",
            ));
        }
        let selected = Version::negotiate(requested.as_str());
        *version = Some(selected);
        return Step::Answer(success(&id, hello(shared, selected)));
    }
    let Some(version) = *version else {
        return fail(RpcError::invalid_request(
            "Send `initialize` before other requests",
        ));
    };
    let cancelled = Arc::new(AtomicBool::new(false));
    let mut pending = lock(&shared.pending);
    if pending.contains_key(&id.to_string()) {
        return fail(RpcError::invalid_request(
            "Another request with this id is not complete",
        ));
    }
    pending.insert(id.to_string(), Arc::clone(&cancelled));
    drop(pending);
    Step::Run(Call {
        id,
        method,
        params,
        version,
        cancelled,
    })
}

/// The result of `initialize`.
fn hello(shared: &Shared, version: Version) -> Value {
    let mut server = json!({"name": "rattlecraft", "version": env!("CARGO_PKG_VERSION")});
    if version.has_structured_content() {
        server["title"] = json!("RattleCraft");
    }
    json!({
        "protocolVersion": version.as_str(),
        "capabilities": {"tools": {}, "resources": {"subscribe": true}, "prompts": {}},
        "serverInfo": server,
        "instructions": shared.instructions,
    })
}

struct Worker<'a, 'w> {
    session: &'a mut StudioSession,
    /// The open window that runs the tools instead of the session.
    window: Option<&'a mut (dyn Remote + 'w)>,
    shared: &'a Arc<Shared>,
    /// The addresses of the resources that the client watches.
    subscriptions: BTreeSet<String>,
    /// The fingerprint of the document at the last update message.
    seen: u64,
}

impl Worker<'_, '_> {
    fn run(&mut self, job: Job) {
        match job {
            Job::Single(call) => {
                if let Some(answer) = self.answer(call) {
                    self.shared.send(&answer);
                }
            }
            Job::Batch(entries) => {
                let mut answers = Vec::new();
                for entry in entries {
                    match entry {
                        Entry::Ready(answer) => answers.push(answer),
                        Entry::Call(call) => answers.extend(self.answer(call)),
                    }
                }
                if !answers.is_empty() {
                    self.shared.send(&Value::Array(answers));
                }
            }
        }
    }

    /// Runs one request. A cancelled request gets no answer.
    fn answer(&mut self, call: Call) -> Option<Value> {
        let is_cancelled = || call.cancelled.load(Ordering::Relaxed);
        let result = if is_cancelled() {
            None
        } else {
            Some(self.handle(&call))
        };
        lock(&self.shared.pending).remove(&call.id.to_string());
        let result = result.filter(|_| !is_cancelled())?;
        Some(match result {
            Ok(value) => success(&call.id, value),
            Err(error) => failure(&call.id, &error),
        })
    }

    fn handle(&mut self, call: &Call) -> Result<Value, RpcError> {
        let (params, version) = (&call.params, call.version);
        // Each list has one page, so no cursor is valid.
        let one_page = || match &params["cursor"] {
            Value::Null => Ok(()),
            _ => Err(RpcError::invalid_params(
                "The cursor is not valid. The list has one page",
            )),
        };
        let uri = || {
            params["uri"]
                .as_str()
                .ok_or_else(|| RpcError::invalid_params("Missing `uri`"))
        };
        match call.method.as_str() {
            "tools/list" => {
                one_page()?;
                let mut list: Vec<Value> = TOOLS.iter().map(|t| t.describe(version)).collect();
                if self.window.is_some() {
                    list.extend(window::TOOLS.iter().map(|t| t.describe(version)));
                }
                Ok(json!({"tools": list}))
            }
            "tools/call" => self.call_tool(call),
            "resources/list" => one_page().map(|()| resources::list(version)),
            "resources/templates/list" => one_page().map(|()| resources::templates(version)),
            "resources/read" if self.window.is_some() && resources::is_live(uri()?) => {
                self.read_window(uri()?)
            }
            "resources/read" => {
                let uri = uri()?;
                run::guarded(self.session, |s| resources::read(s, uri))
                    .map_err(|f| RpcError::new(INTERNAL_ERROR, f.message))?
            }
            "resources/subscribe" => {
                let uri = uri()?;
                if !resources::exists(uri) {
                    return Err(resources::not_found(uri));
                }
                self.seen = self.fingerprint();
                self.subscriptions.insert(uri.to_string());
                Ok(json!({}))
            }
            "resources/unsubscribe" => {
                self.subscriptions.remove(uri()?);
                Ok(json!({}))
            }
            "prompts/list" => one_page().map(|()| prompts::list(version)),
            "prompts/get" => prompts::get(params),
            other => Err(RpcError::new(
                METHOD_NOT_FOUND,
                format!("Method not found: {other}"),
            )),
        }
    }

    fn call_tool(&mut self, call: &Call) -> Result<Value, RpcError> {
        let params = &call.params;
        let name = params["name"].as_str();
        let name = name.ok_or_else(|| RpcError::invalid_params("Missing `name`"))?;
        let tool = tools::find(name);
        let own = window::find(name).filter(|_| self.window.is_some());
        if tool.is_none() && own.is_none() {
            return Err(RpcError::invalid_params(format!("Unknown tool: {name}")));
        }
        let arguments = match &params["arguments"] {
            Value::Null => &json!({}),
            value => value,
        };
        let checked = match (tool, own) {
            (Some(tool), _) => tool.check(arguments),
            (None, Some(own)) => own.check(arguments),
            (None, None) => Ok(()),
        };
        checked.map_err(|e| {
            RpcError::invalid_params(format!("Invalid arguments for the tool {name}: {e}"))
        })?;

        let token = &params["_meta"]["progressToken"];
        let mut progress = |done: usize, total: usize, text: &str| {
            if !is_valid_id(token) {
                return;
            }
            let mut value = json!({"progressToken": token, "progress": done, "total": total});
            if call.version.has_annotations() && !text.is_empty() {
                value["message"] = json!(text);
            }
            self.shared
                .send(&notification("notifications/progress", value));
        };
        let result = match (&mut self.window, tool) {
            (Some(window), _) => window.call(name, arguments, &call.cancelled, &mut progress),
            (None, Some(tool)) => {
                let mut context = Context {
                    session: self.session,
                    cancelled: &call.cancelled,
                    progress: &mut progress,
                };
                tool.call(&mut context, arguments)
            }
            (None, None) => Err(run::Failure::new(format!("Unknown tool: {name}"))),
        };
        // A person can change the document of a window, so each call can find a change there.
        if self.window.is_some() || tool.is_some_and(|t| t.access != Access::Read) {
            self.send_updates();
        }
        match &result {
            Err(failure) if failure.internal => {
                Err(RpcError::new(INTERNAL_ERROR, failure.message.clone()))
            }
            _ => Ok(tools::result_json(&result, call.version)),
        }
    }

    fn fingerprint(&self) -> u64 {
        match &self.window {
            Some(window) => window.changes(),
            None => document::fingerprint(self.session),
        }
    }

    /// The content of a live resource from the open window.
    fn read_window(&mut self, uri: &str) -> Result<Value, RpcError> {
        let (tool, mime) = match uri {
            "rattlecraft://document" => ("get_document_info", "application/json"),
            "rattlecraft://document/layers" => ("get_layer_tree", "application/json"),
            "rattlecraft://document/preview" => ("get_preview", "image/png"),
            _ => return Err(resources::not_found(uri)),
        };
        let window = self
            .window
            .as_mut()
            .ok_or_else(|| resources::not_found(uri))?;
        let never = AtomicBool::new(false);
        let output = window
            .call(tool, &json!({}), &never, &mut |_, _, _| {})
            .map_err(|f| RpcError::new(INTERNAL_ERROR, f.message))?;
        let mut content = json!({"uri": uri, "mimeType": mime});
        let picture = output.content.iter().find_map(|c| match c {
            tools::Content::Png(png) => Some(preview::base64(png)),
            tools::Content::Text(_) => None,
        });
        match picture {
            Some(blob) if mime == "image/png" => content["blob"] = json!(blob),
            _ => content["text"] = json!(output.structured.to_string()),
        }
        Ok(json!({"contents": [content]}))
    }

    /// Tells the client which of its resources changed.
    fn send_updates(&mut self) {
        let live: Vec<&String> = self
            .subscriptions
            .iter()
            .filter(|uri| resources::is_live(uri))
            .collect();
        if live.is_empty() {
            return;
        }
        let now = self.fingerprint();
        if now != self.seen {
            self.seen = now;
            for uri in live {
                let update = notification("notifications/resources/updated", json!({"uri": uri}));
                self.shared.send(&update);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Cursor};
    use std::time::{Duration, Instant};

    use super::*;
    use crate::rt_core::color::Rgba8;

    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);

    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Buffer {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
        fn messages(&self) -> Vec<Value> {
            self.text()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect()
        }
    }

    fn session() -> StudioSession {
        StudioSession::new_blank("test", 40, 30, Rgba8::white())
    }

    fn talk_raw(input: &[u8], options: ServerOptions) -> Vec<Value> {
        let output = Buffer::default();
        let input = Cursor::new(input.to_vec());
        serve(&mut session(), input, output.clone(), options).unwrap();
        output.messages()
    }

    fn talk(messages: &[Value]) -> Vec<Value> {
        let lines: Vec<String> = messages.iter().map(Value::to_string).collect();
        talk_raw(lines.join("\n").as_bytes(), ServerOptions::default())
    }

    fn initialize(version: &str) -> Value {
        request(
            0,
            "initialize",
            json!({"protocolVersion": version, "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}),
        )
    }

    fn request(id: i64, method: &str, params: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    }

    fn call(id: i64, tool: &str, arguments: Value) -> Value {
        request(
            id,
            "tools/call",
            json!({"name": tool, "arguments": arguments}),
        )
    }

    fn by_id(messages: &[Value], id: i64) -> &Value {
        messages
            .iter()
            .find(|m| m["id"] == id)
            .unwrap_or_else(|| panic!("no answer for {id}"))
    }

    fn code(message: &Value) -> i64 {
        message["error"]["code"].as_i64().unwrap_or(0)
    }

    const NOTE: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;

    #[test]
    fn the_session_uses_the_version_of_the_client() {
        for (asked, given) in [
            ("2024-11-05", "2024-11-05"),
            ("2025-03-26", "2025-03-26"),
            ("2025-06-18", "2025-06-18"),
            ("1999-01-01", "2025-06-18"),
        ] {
            let out = talk(&[initialize(asked), request(1, "tools/list", json!({}))]);
            assert_eq!(out[0]["result"]["protocolVersion"], given);
            assert_eq!(out[0]["result"]["serverInfo"]["name"], "rattlecraft");
            let tool = &out[1]["result"]["tools"][0];
            assert_eq!(
                tool.get("annotations").is_some(),
                given >= "2025-03-26",
                "{given}"
            );
            assert_eq!(
                tool.get("outputSchema").is_some(),
                given >= "2025-06-18",
                "{given}"
            );
        }
        let old = talk(&[request(0, "initialize", json!({}))]);
        assert_eq!(old[0]["result"]["protocolVersion"], "2024-11-05");
    }

    #[test]
    fn requests_need_an_initialized_session() {
        let out = talk(&[
            request(1, "ping", json!({})),
            request(2, "tools/list", json!({})),
            request(3, "initialize", json!({"protocolVersion": 5})),
            initialize("2025-06-18"),
            initialize("2025-06-18"),
            request(4, "tools/list", json!({})),
        ]);
        assert_eq!(by_id(&out, 1)["result"], json!({}));
        assert_eq!(code(by_id(&out, 2)), -32600);
        assert_eq!(code(by_id(&out, 3)), -32602);
        let twice: Vec<&Value> = out.iter().filter(|m| m["id"] == 0).collect();
        assert_eq!((code(twice[0]), code(twice[1])), (0, -32600));
        assert!(by_id(&out, 4)["result"]["tools"].is_array());
    }

    #[test]
    fn notifications_and_answers_get_no_reply() {
        let out = talk(&[
            initialize("2025-06-18"),
            serde_json::from_str(NOTE).unwrap(),
            json!({"jsonrpc": "2.0", "method": "notifications/unknown", "params": {"a": 1}}),
            json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 77}}),
            json!({"jsonrpc": "2.0", "method": "notifications/cancelled"}),
            json!({"jsonrpc": "2.0", "method": "tools/call", "params": {"name": "undo"}}),
            json!({"jsonrpc": "2.0", "id": 9, "result": {}}),
        ]);
        assert_eq!(out.len(), 1, "{out:?}");
    }

    #[test]
    fn errors_have_the_codes_of_json_rpc() {
        let input = format!(
            "{}\n{NOTE}\nnot json\n\n  \r\n[1,2\n\"text\"\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n\u{feff}{}",
            initialize("2025-06-18"),
            json!({"id": 1, "method": "ping"}),
            json!({"jsonrpc": "2.0", "id": null, "method": "ping"}),
            request(2, "no/such/method", json!({})),
            call(3, "no_such_tool", json!({})),
            call(4, "undo", json!({"steps": 0})),
            call(5, "undo", json!([1])),
            request(6, "tools/list", json!({"cursor": "x"})),
            request(7, "resources/read", json!({"uri": "rattlecraft://x"})),
            json!({"jsonrpc": "2.0", "id": 8, "method": "tools/list", "params": [1]}),
        );
        let out = talk_raw(input.as_bytes(), ServerOptions::default());
        let without_id: Vec<i64> = out.iter().filter(|m| m["id"].is_null()).map(code).collect();
        assert_eq!(without_id, [-32700, -32700, -32600, -32600]);
        let codes = [
            (1, -32600),
            (2, -32601),
            (3, -32602),
            (4, -32602),
            (5, -32602),
            (6, -32602),
            (7, -32002),
            (8, -32602),
        ];
        for (id, expected) in codes {
            assert_eq!(code(by_id(&out, id)), expected, "{id}");
        }
        assert!(
            by_id(&out, 4)["error"]["message"]
                .as_str()
                .unwrap()
                .contains("`steps`")
        );
    }

    #[test]
    fn a_message_has_a_length_limit() {
        let long = request(5, "ping", json!({"text": "x".repeat(2000)}));
        let input = format!("{long}\n{}\n", request(6, "ping", json!({})));
        let out = talk_raw(
            input.as_bytes(),
            ServerOptions {
                max_message_bytes: 1000,
            },
        );
        assert_eq!((code(&out[0]), &out[0]["id"]), (-32600, &Value::Null));
        assert_eq!(out[1]["id"], 6);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn a_very_deep_message_is_a_parse_error() {
        let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
        let out = talk_raw(deep.as_bytes(), ServerOptions::default());
        assert_eq!(code(&out[0]), -32700);
    }

    #[test]
    fn only_one_protocol_version_has_batches() {
        let batch = json!([
            request(1, "ping", json!({})),
            request(2, "tools/list", json!({}))
        ]);
        for version in ["2024-11-05", "2025-06-18"] {
            let out = talk(&[initialize(version), batch.clone()]);
            assert_eq!((code(&out[1]), out.len()), (-32600, 2), "{version}");
        }
        assert_eq!(code(&talk(&[batch.clone()])[0]), -32600);
        let note: Value = serde_json::from_str(NOTE).unwrap();
        let out = talk(&[
            initialize("2025-03-26"),
            batch,
            json!([]),
            json!([note, note]),
            json!([
                1,
                request(3, "initialize", json!({})),
                request(4, "nothing", json!({}))
            ]),
        ]);
        assert_eq!(out.len(), 4, "{out:?}");
        let answers = out.iter().filter(|m| m.is_array()).collect::<Vec<_>>();
        assert_eq!(
            (&answers[0][0]["id"], &answers[0][1]["id"]),
            (&json!(1), &json!(2))
        );
        let codes: Vec<i64> = answers[1].as_array().unwrap().iter().map(code).collect();
        assert_eq!(codes, [-32600, -32600, -32601]);
        assert_eq!(
            out.iter().filter(|m| code(m) == -32600).count(),
            1,
            "the empty batch"
        );
    }

    #[test]
    fn a_cancelled_request_gets_no_answer_and_does_not_run() {
        let cancel = |id: i64| json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": id}});
        let new = |id, w| call(id, "new_document", json!({"width": w, "height": 5}));
        // The reader handles a complete batch before the first request of the batch runs.
        let out = talk(&[
            initialize("2025-03-26"),
            json!([
                new(1, 7),
                cancel(1),
                call(2, "get_document_info", json!({}))
            ]),
            json!([new(3, 9), cancel(3)]),
            call(4, "get_document_info", json!({})),
        ]);
        assert_eq!(out.len(), 3, "{out:?}");
        assert_eq!(out[1].as_array().unwrap().len(), 1);
        for answer in [&out[1][0], &out[2]] {
            let text = answer["result"]["content"][0]["text"].as_str().unwrap();
            let info: Value = serde_json::from_str(text).unwrap();
            assert_eq!(info["width"], 40, "a cancelled request does not run");
        }
    }

    /// Gives each message after the output contains a text.
    struct Script {
        steps: VecDeque<(&'static str, String)>,
        output: Buffer,
        rest: Cursor<Vec<u8>>,
    }

    impl Read for Script {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let n = self.rest.read(out)?;
            if n > 0 {
                return Ok(n);
            }
            let Some((wanted, message)) = self.steps.pop_front() else {
                return Ok(0);
            };
            let start = Instant::now();
            while !self.output.text().contains(wanted) {
                if start.elapsed() > Duration::from_secs(60) {
                    return Err(io::Error::other(format!("no output with {wanted}")));
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            self.rest = Cursor::new(format!("{message}\n").into_bytes());
            self.rest.read(out)
        }
    }

    fn talk_in_steps(steps: Vec<(&'static str, String)>) -> Vec<Value> {
        let output = Buffer::default();
        let input = Script {
            steps: steps.into(),
            output: output.clone(),
            rest: Cursor::default(),
        };
        serve(
            &mut session(),
            input,
            output.clone(),
            ServerOptions::default(),
        )
        .unwrap();
        output.messages()
    }

    #[test]
    fn a_running_tool_answers_ping_and_stops_after_a_cancellation() {
        let commands = vec![json!({"id": "image.adjustments.invert"}); 500];
        let mut slow = call(
            1,
            "run_commands",
            json!({"commands": commands, "stopOnError": false}),
        );
        slow["params"]["_meta"] = json!({"progressToken": "p"});
        let cancel = r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1,"reason":"test"}}"#;
        let out = talk_in_steps(vec![
            ("", initialize("2025-06-18").to_string()),
            ("\"id\":0", slow.to_string()),
            ("\"progress\":3,", request(2, "ping", json!({})).to_string()),
            ("\"id\":2", cancel.to_string()),
            ("", call(3, "get_document_info", json!({})).to_string()),
        ]);
        assert!(
            !out.iter().any(|m| m["id"] == 1),
            "a cancelled request has no answer"
        );
        let progress: Vec<u64> = out
            .iter()
            .filter(|m| m["method"] == "notifications/progress")
            .map(|m| m["params"]["progress"].as_u64().unwrap())
            .collect();
        assert!(
            progress.len() < 500 && progress.is_sorted_by(|a, b| a < b),
            "{progress:?}"
        );
        let position = |id: i64| out.iter().position(|m| m["id"] == id).unwrap();
        assert!(position(2) < position(3));
        assert!(by_id(&out, 3)["result"]["isError"].is_null());
    }

    #[test]
    fn a_subscription_reports_changes_of_the_document() {
        let subscribe = |id, method: &str, uri: &str| request(id, method, json!({"uri": uri}));
        let updates = |out: &[Value], after: i64| {
            let start = out.iter().position(|m| m["id"] == after).unwrap();
            let end = out.iter().position(|m| m["id"] == after + 1).unwrap();
            out[start..end]
                .iter()
                .filter(|m| m["method"] == "notifications/resources/updated")
                .count()
        };
        let color = |id, c: &str| call(id, "set_colors", json!({"foreground": c}));
        let out = talk(&[
            initialize("2025-06-18"),
            subscribe(1, "resources/subscribe", "rattlecraft://document"),
            subscribe(2, "resources/subscribe", "rattlecraft://commands"),
            subscribe(3, "resources/subscribe", "rattlecraft://nothing"),
            color(4, "#123456"),
            color(5, "#123456"),
            call(6, "get_document_info", json!({})),
            subscribe(7, "resources/unsubscribe", "rattlecraft://document"),
            color(8, "#654321"),
        ]);
        assert_eq!(code(by_id(&out, 3)), -32002);
        assert_eq!(
            [updates(&out, 3), updates(&out, 4), updates(&out, 7)],
            [1, 0, 0]
        );
    }

    #[test]
    fn an_id_is_in_use_until_its_answer() {
        let out = talk(&[
            initialize("2025-03-26"),
            json!([
                call(1, "undo", json!({})),
                call(1, "undo", json!({})),
                request(1, "ping", json!({}))
            ]),
            json!({"jsonrpc": "2.0", "id": "1", "method": "tools/list"}),
        ]);
        let codes: Vec<i64> = out[1].as_array().unwrap().iter().map(code).collect();
        assert_eq!(codes, [0, -32600, 0]);
        assert_eq!(out[2]["id"], "1", "a text id is not the same as a number");
    }

    #[test]
    fn a_closed_output_stops_the_server() {
        struct Closed;
        impl Write for Closed {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        /// An input that never ends.
        struct Endless;
        impl Read for Endless {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                let line = b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n";
                out[..line.len()].copy_from_slice(line);
                Ok(line.len())
            }
        }
        assert_eq!(
            serve(&mut session(), Endless, Closed, ServerOptions::default()),
            Ok(())
        );
    }

    #[test]
    fn a_read_error_stops_the_server_with_an_error() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("device lost"))
            }
        }
        let result = serve(
            &mut session(),
            Broken,
            Buffer::default(),
            ServerOptions::default(),
        );
        assert!(result.unwrap_err().contains("device lost"));
    }
}
