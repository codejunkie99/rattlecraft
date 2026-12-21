//! `mcp --window`: the server sends the tool calls to an open window. The window is a child
//! process with the control channel on its standard input and output.

use std::ffi::OsStr;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use rattlecraft_engine::mcp::control;
use rattlecraft_engine::mcp::lines::{Line, LineReader};
use rattlecraft_engine::mcp::preview;
use rattlecraft_engine::mcp::run::Failure;
use rattlecraft_engine::mcp::tools::{Content, Output};
use rattlecraft_engine::mcp::window::Remote;
use serde_json::{Value, json};

/// The longest answer. An answer can contain a picture.
const MAX_ANSWER: usize = 256 << 20;
/// The longest time for the start of the window, and for the automatic copies at its end.
const START: Duration = Duration::from_secs(30);
const END: Duration = Duration::from_secs(30);

pub struct Window {
    child: Child,
    /// The requests for the thread that writes them. `None` after the end of the connection.
    input: Option<Sender<Value>>,
    answers: Receiver<Value>,
    last_id: u64,
    changes: u64,
    limit: Duration,
}

impl Window {
    /// Starts the program and waits for the first event of its channel.
    pub fn start(program: &str, read: &Path, write: &Path, limit: Duration) -> Result<Self, String> {
        let roots = [OsStr::new("--read-root"), read.as_os_str(), OsStr::new("--write-root"), write.as_os_str()];
        let mut child = Command::new(program)
            .arg("--control")
            .args(roots)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Cannot start {program}: {e}"))?;
        let (input, output) = (child.stdin.take(), child.stdout.take());
        let (requests, waiting) = channel::<Value>();
        if let Some(mut input) = input {
            // The window does not read while it runs a command. Then the pipe can be full, and only
            // this thread waits. The time limit of the call and its cancellation continue to work.
            std::thread::spawn(move || {
                for request in waiting {
                    if control::send(&mut input, &request).is_err() {
                        return;
                    }
                }
            });
        }
        let (sender, answers) = channel();
        if let Some(output) = output {
            // The thread ends with the output of the window.
            std::thread::spawn(move || {
                let mut lines = LineReader::new(output, MAX_ANSWER);
                loop {
                    let line = match lines.next_line() {
                        Ok(Line::Text(line)) => line,
                        Ok(Line::TooLong) => continue,
                        Ok(Line::End) | Err(_) => return,
                    };
                    // The framework can write other text.
                    if let Ok(value) = serde_json::from_slice::<Value>(&line)
                        && sender.send(value).is_err()
                    {
                        return;
                    }
                }
            });
        }
        let mut window = Self { child, input: Some(requests), answers, last_id: 0, changes: 0, limit };
        let end = Instant::now() + START;
        loop {
            match window.answers.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(value) if value["event"] == "ready" => return Ok(window),
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    // The program has no document, so it does not get the time for its copies.
                    let _ = window.child.kill();
                    return Err(format!("{program} did not start its control channel"));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(format!("{program} ended at its start"));
                }
            }
        }
    }
}

impl Remote for Window {
    fn call(&mut self, name: &str, params: &Value, cancelled: &AtomicBool, progress: &mut dyn FnMut(usize, usize, &str)) -> Result<Output, Failure> {
        self.last_id += 1;
        let id = self.last_id;
        let request = json!({"id": id, "command": name, "params": params});
        if !self.input.as_ref().is_some_and(|i| i.send(request).is_ok()) {
            self.input = None;
            return Err(Failure::new("The window is closed"));
        }
        let mut end = Instant::now() + self.limit;
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Err(Failure::new("The client cancelled the request"));
            }
            // A short time, because the client can cancel the request.
            let rest = end.saturating_duration_since(Instant::now());
            let value = match self.answers.recv_timeout(rest.min(Duration::from_millis(100))) {
                Ok(value) => value,
                Err(RecvTimeoutError::Timeout) if !rest.is_zero() => continue,
                Err(RecvTimeoutError::Timeout) => {
                    let text = format!("The window gave no answer in {} seconds", self.limit.as_secs());
                    return Err(Failure::new(text));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.input = None;
                    return Err(Failure::new("The window is closed"));
                }
            };
            if value["event"] == "changed" {
                self.changes += 1;
            }
            // An answer with another id comes after its time limit.
            if value["id"] != id {
                continue;
            }
            if value["event"] == "progress" {
                let number = |key: &str| value[key].as_u64().unwrap_or(0) as usize;
                progress(number("done"), number("total"), value["text"].as_str().unwrap_or_default());
                end = Instant::now() + self.limit;
            } else if value["event"].is_null() {
                return read_answer(&value);
            }
        }
    }

    fn changes(&self) -> u64 {
        self.changes
    }
}

fn read_answer(value: &Value) -> Result<Output, Failure> {
    if value["ok"] != true {
        let problem = &value["error"];
        let message = problem["message"].as_str().unwrap_or("The window gave an error without a text");
        return Err(Failure { message: message.to_string(), schema: problem.get("schema").cloned(), internal: problem["code"] == "internal" });
    }
    let structured = value["result"].clone();
    let mut content = Vec::new();
    if let Some(png) = value["png"].as_str() {
        let bytes = preview::from_base64(png).ok_or_else(|| Failure::new("The picture of the window is not valid"))?;
        content.push(Content::Png(bytes));
    }
    content.push(Content::Text(structured.to_string()));
    Ok(Output { content, structured })
}

/// The window ends with the server.
impl Drop for Window {
    fn drop(&mut self) {
        // The window closes after the end of its input. A window with changes stays open. It writes
        // the automatic copies and then sends the event `end`. Before that, a stop loses changes.
        self.input = None;
        let end = Instant::now() + END;
        while Instant::now() < end && matches!(self.child.try_wait(), Ok(None)) {
            match self.answers.recv_timeout(Duration::from_millis(20)) {
                Ok(value) if value["event"] == "end" => break,
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
