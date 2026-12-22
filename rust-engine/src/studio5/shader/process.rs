//! Runs a plug-in that is another program. The host and the program exchange JSON lines and
//! pixel bytes through pipes. `docs/studio5/shader.md` describes the protocol.

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;

use serde_json::{Value, json};

use super::plugins::API_VERSION;
use crate::io_policy::IoPolicy;
use crate::rt_core::raster::Surface;
use crate::studio5::clock::Instant;

const MAX_LINE: u64 = 64 << 10;
/// The largest side of a result, and the largest number of bytes.
const MAX_SIDE: u64 = 30_000;
const MAX_RESULT: u64 = 1 << 30;
const MAX_ERROR_TEXT: u64 = 4 << 10;

pub struct Job<'a> {
    pub id: &'a str,
    pub command: &'a [String],
    pub files: &'a [(String, Vec<u8>)],
    pub settings: Value,
    pub image: &'a Surface,
    pub limit: Duration,
    pub cancel: Option<&'a AtomicBool>,
    pub progress: Option<&'a dyn Fn(f32)>,
}

pub enum Output {
    Image(Surface),
    File { data: Vec<u8>, extension: String },
}

enum Event {
    Hello,
    Progress(f32),
    Result(Output),
    /// An error text of the plug-in or a violation of the protocol.
    Fail(String),
    End,
}

/// Reads one line. `None` is the end of the output.
fn read_line(input: &mut impl BufRead) -> Result<Option<Value>, String> {
    let mut line = Vec::new();
    input.by_ref().take(MAX_LINE).read_until(b'\n', &mut line).map_err(|e| format!("cannot read its output: {e}"))?;
    if line.is_empty() {
        return Ok(None);
    }
    if line.last() != Some(&b'\n') && line.len() as u64 == MAX_LINE {
        return Err("sent a line that is too long".into());
    }
    let v: Value = serde_json::from_slice(&line).map_err(|_| {
        let start: String = String::from_utf8_lossy(&line).chars().take(60).collect();
        format!("sent a line that is not JSON: {:?}", start.trim_end())
    })?;
    Ok(Some(v))
}

fn read_bytes(input: &mut impl BufRead, count: u64) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    input.by_ref().take(count).read_to_end(&mut data).map_err(|e| format!("cannot read its output: {e}"))?;
    if data.len() as u64 != count {
        return Err(format!("sent {} bytes, but it announced {count} bytes", data.len()));
    }
    Ok(data)
}

fn result(input: &mut impl BufRead, v: &Value) -> Result<Output, String> {
    let count = v["bytes"].as_u64().ok_or("sent a result without `bytes`")?;
    if count > MAX_RESULT {
        return Err(format!("sent a result with {count} bytes, but the limit is {MAX_RESULT} bytes"));
    }
    if v["width"].is_null() && v["height"].is_null() {
        let extension = v["extension"].as_str().unwrap_or("bin").to_string();
        if extension.is_empty() || extension.len() > 10 || !extension.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err("sent a file extension that is not correct".into());
        }
        return Ok(Output::File { data: read_bytes(input, count)?, extension });
    }
    let side = |key: &str| v[key].as_u64().filter(|n| (1..=MAX_SIDE).contains(n)).ok_or_else(|| format!("sent a result with a wrong `{key}`"));
    let (w, h) = (side("width")?, side("height")?);
    if count != w * h * 4 {
        return Err(format!("sent a result of {w} x {h} pixels with {count} bytes, but it needs {} bytes", w * h * 4));
    }
    let data = read_bytes(input, count)?;
    let mut s = Surface::blank(w as u32, h as u32);
    if s.data.len() != data.len() {
        return Err("sent a result with a size that is not possible".into());
    }
    s.data.copy_from_slice(&data);
    Ok(Output::Image(s))
}

/// Reads the messages of the program until its result, an error, or the end.
fn listen(input: impl Read, to: &Sender<Event>) {
    let mut input = BufReader::new(input);
    let mut ready = false;
    loop {
        let event = match read_line(&mut input) {
            Err(e) => Event::Fail(e),
            Ok(None) => Event::End,
            Ok(Some(v)) => match v["type"].as_str() {
                Some("hello") if !ready => match v["api"].as_u64() {
                    Some(API_VERSION) => {
                        ready = true;
                        Event::Hello
                    }
                    _ => Event::Fail(format!("uses another version of the protocol. This program has version {API_VERSION}")),
                },
                Some("error") => Event::Fail(format!(
                    "reports: {}",
                    v["message"].as_str().unwrap_or("an error without a text").chars().take(500).collect::<String>()
                )),
                Some("progress") if ready => Event::Progress(v["value"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32),
                Some("result") if ready => result(&mut input, &v).map_or_else(Event::Fail, Event::Result),
                _ => Event::Fail("sent a message that is not correct at this point".into()),
            },
        };
        let last = matches!(event, Event::Fail(_) | Event::Result(_) | Event::End);
        if to.send(event).is_err() || last {
            return;
        }
    }
}

/// Removes the files of a run, also if the run fails.
struct Files<'a> {
    io: &'a IoPolicy,
    paths: Vec<std::path::PathBuf>,
}

impl Drop for Files<'_> {
    fn drop(&mut self) {
        for p in &self.paths {
            let _ = self.io.remove_file(p);
        }
    }
}

/// Runs the program one time. It is stopped if it needs more time than the limit.
pub fn run(io: &IoPolicy, job: &Job) -> Result<Output, String> {
    if !io.allows_external_process() {
        return Err(io.external_process_error().into());
    }
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let folder = format!("rattlecraft-plugin-{}-{}-{}", job.id, crate::studio5::clock::process_id(), COUNTER.fetch_add(1, Ordering::Relaxed));
    let folder = io.create_dir_all(io.default_output(&folder))?;
    let mut files = Files { io, paths: Vec::new() };
    for (name, data) in job.files {
        files.paths.push(io.write(folder.join(name), data)?);
    }
    let place = folder.display().to_string();
    let argv: Vec<String> = job.command.iter().map(|a| a.replace("{package}", &place)).collect();
    let (program, args) = argv.split_first().ok_or("The plug-in has no command")?;

    // No shell reads the arguments, and the program does not get the variables of the user.
    let mut command = Command::new(program);
    command.args(args).current_dir(&folder).env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    command.env("PATH", if cfg!(windows) { r"C:\Windows\System32;C:\Windows" } else { "/usr/local/bin:/usr/bin:/bin" });
    command.env("LC_ALL", "C.UTF-8").env("PYTHONDONTWRITEBYTECODE", "1").env("RATTLECRAFT_PLUGIN_API", API_VERSION.to_string());
    if cfg!(windows) {
        // Programs on Windows need this variable to load system libraries.
        command.env("SystemRoot", r"C:\Windows");
    }
    let mut child = command.spawn().map_err(|e| format!("Cannot start the program {program:?} of the plug-in: {e}"))?;
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());

    let hello = json!({"type": "hello", "api": API_VERSION, "host": "RattleCraft", "version": env!("CARGO_PKG_VERSION")});
    let mut request = job.settings.clone();
    for (k, v) in [
        ("type", json!("run")),
        ("width", json!(job.image.w)),
        ("height", json!(job.image.h)),
        ("format", json!("rgba8")),
        ("bytes", json!(job.image.data.len())),
    ] {
        request[k] = v;
    }
    // The threads own their data. A program that keeps a pipe open cannot block the host.
    let (to, events) = channel();
    let (go, start) = channel::<()>();
    let pixels = job.image.data.to_vec();
    std::thread::spawn(move || {
        let Some(mut pipe) = stdin else { return };
        // A program that ends early closes the pipe. Its output gives the better error text.
        let _ = pipe.write_all(format!("{hello}\n").as_bytes()).and_then(|()| pipe.flush());
        if start.recv().is_ok() {
            let _ = pipe.write_all(format!("{request}\n").as_bytes()).and_then(|()| pipe.write_all(&pixels)).and_then(|()| pipe.flush());
        }
    });
    std::thread::spawn(move || {
        if let Some(out) = stdout {
            listen(out, &to);
        }
    });
    let (error_to, error_text) = channel();
    std::thread::spawn(move || {
        let Some(mut pipe) = stderr else { return };
        let mut text = Vec::new();
        let _ = pipe.by_ref().take(MAX_ERROR_TEXT).read_to_end(&mut text);
        let _ = error_to.send(String::from_utf8_lossy(&text).trim().to_string());
        // The remaining text goes away, so the program does not wait for a full pipe.
        let _ = std::io::copy(&mut pipe, &mut std::io::sink());
    });

    let end = Instant::now() + job.limit;
    let outcome = loop {
        if job.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break Err("was cancelled".to_string());
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break Err(format!("did not finish in {} ms, so it was stopped", job.limit.as_millis()));
        }
        match events.recv_timeout(left.min(Duration::from_millis(50))) {
            Ok(Event::Hello) => {
                let _ = go.send(());
            }
            Ok(Event::Progress(p)) => {
                if let Some(f) = job.progress {
                    f(p);
                }
            }
            Ok(Event::Result(r)) => break Ok(r),
            Ok(Event::Fail(e)) => break Err(e),
            Err(RecvTimeoutError::Timeout) => {}
            Ok(Event::End) | Err(RecvTimeoutError::Disconnected) => {
                let mut e = "ended without a result".to_string();
                if let Ok(t) = error_text.recv_timeout(Duration::from_millis(300)) {
                    if !t.is_empty() {
                        e += &format!(". Its error text is: {t}");
                    }
                }
                break Err(e);
            }
        }
    };
    // The result is complete at this point, so the program has no more work.
    let _ = child.kill();
    let _ = child.wait();
    outcome.map_err(|e| format!("The plug-in {} {e}", job.id))
}
