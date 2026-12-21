//! Helpers for the tests that run the real program.

#![allow(dead_code)] // Each test program uses only a part of this module.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Output, Stdio};

use serde_json::{Value, json};

/// A new folder in the target folder. The end of the test removes it.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new(name: &str) -> Self {
        let path =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }

    /// The path of a file or folder as text for an argument or a JSON value.
    pub fn at(&self, name: &str) -> String {
        name.split('/')
            .fold(self.0.clone(), |p, part| p.join(part))
            .to_str()
            .unwrap()
            .to_string()
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn folder(&self, name: &str) -> String {
        let path = self.at(name);
        fs::create_dir_all(&path).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// All files below a folder with their contents. A folder has no contents.
pub fn tree(folder: &Path, skip: &Path, out: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path == skip {
            continue;
        }
        if path.is_dir() {
            tree(&path, skip, out);
            out.insert(path, None);
        } else {
            out.insert(path.clone(), Some(fs::read(&path).unwrap()));
        }
    }
}

pub fn program() -> Command {
    Command::new(env!("CARGO_BIN_EXE_rattlecraft-cli"))
}

pub fn cli(args: &[impl AsRef<OsStr>]) -> Output {
    program().args(args).stdin(Stdio::null()).output().unwrap()
}

/// Runs the program with a text on stdin.
pub fn cli_with_input(args: &[&str], input: &str) -> Output {
    let mut child = program()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let input = input.to_string();
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let output = child.wait_with_output().unwrap();
    let _ = writer.join().unwrap();
    output
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

/// The stdout of a successful run.
pub fn ok(output: Output) -> String {
    let (out, err) = (text(&output.stdout), text(&output.stderr));
    assert!(output.status.success(), "{:?}\n{out}\n{err}", output.status);
    out
}

/// Checks the exit code and returns the stderr of a run that failed.
pub fn fails(output: Output, code: i32) -> String {
    let err = text(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{err}");
    assert!(err.contains("error: "), "{err}");
    err
}

/// The MCP server in another process.
pub struct Server {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    next: u64,
}

impl Server {
    /// Starts the server with the roots `read` and `write` in the folder. All other folders
    /// that a program can use by default are in the folder too.
    pub fn start(base: &Folder) -> Self {
        let home = base.folder("home");
        let mut command = program();
        command
            .args([
                "mcp",
                "--headless",
                "--automation-read-root",
                &base.folder("read"),
            ])
            .args(["--automation-write-root", &base.folder("write")])
            .current_dir(base.folder("work"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        for name in [
            "HOME",
            "USERPROFILE",
            "TMPDIR",
            "TMP",
            "TEMP",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "APPDATA",
        ] {
            command.env(name, &home);
        }
        let mut child = command.spawn().unwrap();
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            input,
            output,
            next: 0,
        }
    }

    /// Starts the server and completes the handshake.
    pub fn ready(base: &Folder, version: &str) -> Self {
        let mut server = Self::start(base);
        let answer = server.request("initialize", json!({"protocolVersion": version, "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}));
        assert_eq!(answer["result"]["protocolVersion"], version, "{answer}");
        server.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string());
        server
    }

    pub fn send(&mut self, line: &str) {
        let input = self.input.as_mut().unwrap();
        input.write_all(line.as_bytes()).unwrap();
        input.write_all(b"\n").unwrap();
        input.flush().unwrap();
    }

    pub fn receive(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        assert!(line.ends_with('\n'), "the server closed the connection");
        serde_json::from_str(&line).unwrap()
    }

    /// Sends a request and returns the complete answer.
    pub fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = self.next;
        self.send(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string(),
        );
        loop {
            let answer = self.receive();
            // A notification has no id.
            if answer.get("id").is_some() {
                assert_eq!(answer["id"], id, "{answer}");
                return answer;
            }
        }
    }

    /// Calls a tool. The answer can be a tool error, but not a protocol error.
    pub fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let mut answer = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        assert!(answer["error"].is_null(), "{tool}: {answer}");
        answer["result"].take()
    }

    /// Closes stdin and waits for the end of the program.
    pub fn finish(mut self) -> ExitStatus {
        drop(self.input.take());
        self.child.wait().unwrap()
    }
}
