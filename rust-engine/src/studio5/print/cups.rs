//! Real printers: CUPS through IPP, or through the programs `lp`, `lpstat` and `cancel`.
//!
//! A confined session cannot use a printer. It opens no connection and starts no program.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value as Json, json};

use super::ipp::{self, Attribute, Endpoint, Group, Message, Value};
use crate::io_policy::IoPolicy;
use crate::studio5::clock::{IN_BROWSER, Instant};

const PROGRAM_TIMEOUT: Duration = Duration::from_secs(10);
/// The attributes that the printer list needs.
const WANTED: &[&str] = &[
    "printer-name",
    "printer-uri-supported",
    "printer-info",
    "printer-location",
    "printer-make-and-model",
    "printer-state",
    "printer-state-reasons",
    "printer-state-message",
    "printer-is-accepting-jobs",
    "color-supported",
    "sides-supported",
    "media-default",
    "media-supported",
    "printer-resolution-default",
    "document-format-supported",
];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Printer {
    pub name: String,
    pub uri: String,
    pub info: String,
    pub location: String,
    pub model: String,
    /// `idle`, `processing`, `stopped` or `unknown`.
    pub state: String,
    pub reasons: Vec<String>,
    pub accepting: bool,
    pub is_default: bool,
    pub color: bool,
    pub duplex: bool,
    pub media_default: String,
    pub media: Vec<String>,
    /// Dots per inch.
    pub resolution: Option<(i32, i32)>,
}

impl Printer {
    pub fn to_json(&self) -> Json {
        json!({
            "name": self.name, "uri": self.uri, "info": self.info, "location": self.location, "model": self.model,
            "state": self.state, "reasons": self.reasons, "accepting": self.accepting, "default": self.is_default,
            "color": self.color, "duplex": self.duplex, "mediaDefault": self.media_default, "media": self.media,
            "resolution": self.resolution.map(|r| [r.0, r.1]),
        })
    }

    fn from_group(g: &Group) -> Option<Self> {
        let name = g.text("printer-name")?.to_string();
        let state = match g.number("printer-state") {
            Some(3) => "idle",
            Some(4) => "processing",
            Some(5) => "stopped",
            _ => "unknown",
        };
        let text = |k: &str| g.text(k).unwrap_or("").to_string();
        let resolution = g.get("printer-resolution-default").iter().find_map(|v| match v {
            Value::Resolution(x, y, 3) => Some((*x, *y)),
            // The unit 4 is dots per centimeter.
            Value::Resolution(x, y, _) => Some(((*x as f64 * 2.54).round() as i32, (*y as f64 * 2.54).round() as i32)),
            _ => None,
        });
        Some(Self {
            uri: text("printer-uri-supported"),
            info: text("printer-info"),
            location: text("printer-location"),
            model: text("printer-make-and-model"),
            state: state.into(),
            reasons: g.texts("printer-state-reasons").into_iter().filter(|r| r != "none").collect(),
            accepting: g.flag("printer-is-accepting-jobs").unwrap_or(true),
            is_default: false,
            color: g.flag("color-supported").unwrap_or(false),
            duplex: g.texts("sides-supported").iter().any(|s| s.starts_with("two-sided")),
            media_default: text("media-default"),
            media: g.texts("media-supported"),
            resolution,
            name,
        })
    }
}

/// The data of one job for the printer. It has no connection to the session, so another
/// thread can send it.
#[derive(Clone, Debug, PartialEq)]
pub struct Submission {
    pub printer: String,
    pub title: String,
    pub copies: u32,
    /// Paper size in 1/100 mm.
    pub media: (i32, i32),
    /// `one-sided`, `two-sided-long-edge` or `two-sided-short-edge`.
    pub sides: String,
    /// `auto`, `color` or `monochrome`.
    pub color_mode: String,
    pub spool: PathBuf,
    pub data: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteState {
    Printing,
    Held,
    Done,
    Cancelled,
    Failed,
}

/// A way to reach printers.
pub trait Backend {
    fn name(&self) -> String;
    fn printers(&self) -> Result<Vec<Printer>, String>;
    /// Sends a job and returns the job identifier of the print server.
    fn submit(&self, job: &Submission) -> Result<String, String>;
    fn state(&self, printer: &str, job: &str) -> Result<(RemoteState, String), String>;
    fn cancel(&self, printer: &str, job: &str) -> Result<(), String>;
}

/// Finds the print system. `server` replaces the server of the system, for example in tests.
pub fn connect(io: &IoPolicy, server: Option<&Endpoint>) -> Result<Box<dyn Backend>, String> {
    if IN_BROWSER {
        return Err("Printers are not available in the browser. Save a PDF file and print this file".into());
    }
    if !io.allows_external_process() {
        return Err("This session is confined to its folders. It cannot use a printer".into());
    }
    if let Some(e) = server {
        return Ok(Box::new(Cups { server: e.clone() }));
    }
    if cfg!(windows) {
        return Err("Direct printing on Windows is not available. Save a PDF file and print this file".into());
    }
    let mut problem = String::new();
    for e in system_servers() {
        let c = Cups { server: e };
        // The question for the default printer is small. Each answer means that a server is there.
        match c.server.send("/", &Message::request(ipp::CUPS_GET_DEFAULT, 1), &[]) {
            Ok(_) => return Ok(Box::new(c)),
            Err(e) if e.starts_with("The print server refused") => return Ok(Box::new(c)),
            Err(e) => problem = e,
        }
    }
    let programs = Programs;
    match programs.printers() {
        Ok(_) => Ok(Box::new(programs)),
        Err(_) => Err(format!("No print system was found on this computer. {problem}")),
    }
}

/// The places where CUPS listens. The variable `CUPS_SERVER` replaces them, as in CUPS itself.
fn system_servers() -> Vec<Endpoint> {
    if let Some(e) = std::env::var("CUPS_SERVER").ok().and_then(|v| parse_server(&v)) {
        return vec![e];
    }
    let sockets = ["/run/cups/cups.sock", "/var/run/cups/cups.sock", "/private/var/run/cupsd"];
    let found = sockets.iter().map(Path::new).find(|p| p.exists()).map(|p| Endpoint::Unix(p.to_path_buf()));
    found.into_iter().chain([Endpoint::Tcp("localhost".into(), 631)]).collect()
}

/// Reads `host`, `host:port`, `[address]:port` or the path of a socket.
pub fn parse_server(text: &str) -> Option<Endpoint> {
    let text = text.trim().split("/version=").next().unwrap_or("");
    if text.is_empty() {
        return None;
    }
    if text.starts_with('/') {
        return Some(Endpoint::Unix(text.into()));
    }
    if let Some(rest) = text.strip_prefix('[') {
        let (host, port) = rest.split_once(']')?;
        return Some(Endpoint::Tcp(host.into(), if port.is_empty() { 631 } else { port.strip_prefix(':')?.parse().ok()? }));
    }
    match text.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') && !host.is_empty() => Some(Endpoint::Tcp(host.into(), port.parse().ok()?)),
        Some(_) => Some(Endpoint::Tcp(text.into(), 631)),
        None => Some(Endpoint::Tcp(text.into(), 631)),
    }
}

/// CUPS through IPP.
pub struct Cups {
    pub server: Endpoint,
}

impl Cups {
    fn path(printer: &str) -> String {
        format!("/printers/{}", printer.replace('%', "%25").replace('?', "%3F").replace('#', "%23"))
    }

    fn uri(printer: &str) -> Value {
        Value::uri(&format!("ipp://localhost{}", ipp::clean_path(&Self::path(printer))))
    }

    /// The jobs of a printer that are not finished: the number, the name and the state.
    pub fn jobs(&self, printer: &str) -> Result<Vec<(i32, String, RemoteState)>, String> {
        let m = Message::request(ipp::GET_JOBS, 1)
            .with("printer-uri", Self::uri(printer))
            .with("requesting-user-name", Value::name(&user_name()))
            .with("which-jobs", Value::keyword("not-completed"))
            .with_all("requested-attributes", ["job-id", "job-name", "job-state"].map(Value::keyword).to_vec());
        let reply = self.server.send(&Self::path(printer), &m, &[])?;
        let jobs = reply
            .find(ipp::JOB_GROUP)
            .filter_map(|g| Some((g.number("job-id")?, g.text("job-name").unwrap_or("").to_string(), remote_state(g.number("job-state")?))));
        Ok(jobs.collect())
    }
}

fn remote_state(code: i32) -> RemoteState {
    match code {
        4 => RemoteState::Held,
        7 => RemoteState::Cancelled,
        8 => RemoteState::Failed,
        9 => RemoteState::Done,
        _ => RemoteState::Printing,
    }
}

impl Backend for Cups {
    fn name(&self) -> String {
        format!("CUPS at {}", self.server)
    }

    fn printers(&self) -> Result<Vec<Printer>, String> {
        let wanted = WANTED.iter().map(|k| Value::keyword(k)).collect();
        let reply = self.server.send("/", &Message::request(ipp::CUPS_GET_PRINTERS, 1).with_all("requested-attributes", wanted), &[]);
        let reply = match reply {
            Ok(r) => r,
            // CUPS uses the status "not found" for an empty list.
            Err(e) if e.contains(&ipp::status_text(0x0406)) => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let default = self.server.send("/", &Message::request(ipp::CUPS_GET_DEFAULT, 2), &[]).ok();
        let default = default.and_then(|r| r.find(ipp::PRINTER_GROUP).find_map(|g| g.text("printer-name").map(str::to_string)));
        let mut list: Vec<Printer> = reply.find(ipp::PRINTER_GROUP).filter_map(Printer::from_group).collect();
        list.iter_mut().for_each(|p| p.is_default = Some(&p.name) == default.as_ref());
        Ok(list)
    }

    fn submit(&self, job: &Submission) -> Result<String, String> {
        let size = Value::Collection(vec![
            Attribute::new("x-dimension", Value::Integer(job.media.0)),
            Attribute::new("y-dimension", Value::Integer(job.media.1)),
        ]);
        let m = Message::request(ipp::PRINT_JOB, 1)
            .with("printer-uri", Self::uri(&job.printer))
            .with("requesting-user-name", Value::name(&user_name()))
            .with("job-name", Value::name(&job.title))
            .with("document-format", Value::mime("application/pdf"))
            .group(ipp::JOB_GROUP)
            .with("copies", Value::Integer(job.copies as i32))
            .with("media-col", Value::Collection(vec![Attribute::new("media-size", size)]))
            .with("sides", Value::keyword(&job.sides))
            .with("print-color-mode", Value::keyword(&job.color_mode))
            // The page has its final size.
            .with("print-scaling", Value::keyword("none"));
        let reply = self.server.send(&Self::path(&job.printer), &m, &job.data)?;
        let id = reply.find(ipp::JOB_GROUP).find_map(|g| g.number("job-id"));
        id.map(|n| n.to_string()).ok_or_else(|| "The print server accepted the job without a job number".into())
    }

    fn state(&self, printer: &str, job: &str) -> Result<(RemoteState, String), String> {
        let id: i32 = job.parse().map_err(|_| "The job number is not valid")?;
        let m = Message::request(ipp::GET_JOB_ATTRIBUTES, 1)
            .with("printer-uri", Self::uri(printer))
            .with("job-id", Value::Integer(id))
            .with("requesting-user-name", Value::name(&user_name()));
        let reply = self.server.send(&Self::path(printer), &m, &[])?;
        let g = reply.find(ipp::JOB_GROUP).next().ok_or("The print server sent no facts about the job")?;
        let state = remote_state(g.number("job-state").ok_or("The print server sent no job state")?);
        let mut why: Vec<String> = g.texts("job-state-message");
        why.extend(g.texts("job-state-reasons").into_iter().filter(|r| r != "none"));
        why.retain(|t| !t.is_empty());
        Ok((state, why.join(", ")))
    }

    fn cancel(&self, printer: &str, job: &str) -> Result<(), String> {
        let id: i32 = job.parse().map_err(|_| "The job number is not valid")?;
        let m = Message::request(ipp::CANCEL_JOB, 1)
            .with("printer-uri", Self::uri(printer))
            .with("job-id", Value::Integer(id))
            .with("requesting-user-name", Value::name(&user_name()));
        self.server.send(&Self::path(printer), &m, &[]).map(|_| ())
    }
}

/// The login name, so a user can cancel their own jobs.
fn user_name() -> String {
    let set = ["USER", "LOGNAME", "USERNAME"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()));
    set.unwrap_or_else(|| "anonymous".into())
}

/// The command line programs of CUPS.
pub struct Programs;

impl Backend for Programs {
    fn name(&self) -> String {
        "lp".into()
    }

    fn printers(&self) -> Result<Vec<Printer>, String> {
        Ok(parse_lpstat(&run("lpstat", &["-p", "-d"])?))
    }

    fn submit(&self, job: &Submission) -> Result<String, String> {
        let out = run("lp", &lp_arguments(job).iter().map(String::as_str).collect::<Vec<_>>())?;
        parse_request_id(&out).ok_or_else(|| format!("The program `lp` gave no job number: {}", out.trim()))
    }

    fn state(&self, printer: &str, job: &str) -> Result<(RemoteState, String), String> {
        let has = |which: &str| -> Result<bool, String> {
            Ok(run("lpstat", &["-W", which, "-o", printer])?.lines().any(|l| l.split_whitespace().next() == Some(job)))
        };
        if has("not-completed")? {
            Ok((RemoteState::Printing, String::new()))
        } else if has("completed")? {
            // The program shows no difference between a printed and a cancelled job.
            Ok((RemoteState::Done, String::new()))
        } else {
            Err("The print system does not know the job".into())
        }
    }

    fn cancel(&self, _printer: &str, job: &str) -> Result<(), String> {
        run("cancel", &[job]).map(|_| ())
    }
}

/// The arguments for `lp`. Values with a leading minus sign cannot become options, because
/// each value follows its own option and the file is an absolute path.
fn lp_arguments(job: &Submission) -> Vec<String> {
    let media = format!("media=Custom.{:.2}x{:.2}mm", job.media.0 as f64 / 100.0, job.media.1 as f64 / 100.0);
    let options = [media, format!("sides={}", job.sides), format!("print-color-mode={}", job.color_mode), "print-scaling=none".into()];
    let mut a: Vec<String> = ["-d", &job.printer, "-n", &job.copies.to_string(), "-t", &job.title].map(str::to_string).to_vec();
    options.into_iter().for_each(|o| a.extend(["-o".to_string(), o]));
    a.push("--".into());
    a.push(job.spool.display().to_string());
    a
}

/// Reads the output of `lpstat -p -d`.
fn parse_lpstat(text: &str) -> Vec<Printer> {
    let default = text.lines().find_map(|l| l.strip_prefix("system default destination: ")).map(str::trim);
    text.lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("printer ")?;
            let name = rest.split_whitespace().next()?.to_string();
            let state = if rest.contains(" disabled ") {
                "stopped"
            } else if rest.contains(" now printing ") {
                "processing"
            } else {
                "idle"
            };
            let is_default = default == Some(name.as_str());
            Some(Printer { name, state: state.into(), accepting: true, is_default, ..Printer::default() })
        })
        .collect()
}

/// Finds the identifier in `request id is Office-42 (1 file(s))`.
fn parse_request_id(text: &str) -> Option<String> {
    let word = text.split("request id is ").nth(1)?.split_whitespace().next()?;
    let (name, number) = word.rsplit_once('-')?;
    (!name.is_empty() && number.chars().all(|c| c.is_ascii_digit()) && !number.is_empty()).then(|| word.to_string())
}

/// Runs a program in the C locale and returns its output. It stops after a time limit.
fn run(program: &str, arguments: &[&str]) -> Result<String, String> {
    let mut child = Command::new(program)
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Cannot start the program `{program}`: {e}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < PROGRAM_TIMEOUT => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("The program `{program}` did not finish in time"));
            }
        }
    }
    let out = child.wait_with_output().map_err(|e| format!("Cannot read the output of `{program}`: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("The program `{program}` failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    pub struct Seen {
        /// The printer path, the request and the document of each job.
        pub jobs: Vec<(String, Message, Vec<u8>)>,
        pub cancelled: Vec<i32>,
        /// The state that the server tells for each job.
        pub state: i32,
        pub refuse: Option<u16>,
        pub only_version_1: bool,
    }

    fn answer(seen: &Mutex<Seen>, path: &str, body: &[u8]) -> Vec<u8> {
        let (m, at) = Message::decode(body).unwrap();
        let mut seen = seen.lock().unwrap();
        let mut out = Message::request(0, m.id);
        out.version = m.version;
        if seen.only_version_1 && m.version != (1, 1) {
            out.code = 0x0503;
            return out.encode();
        }
        if let Some(code) = seen.refuse {
            out.code = code;
            return out.with("status-message", Value::text("no paper")).encode();
        }
        let printer = |m: Message, name: &str, state: i32| {
            m.group(ipp::PRINTER_GROUP)
                .with("printer-name", Value::name(name))
                .with("printer-info", Value::text("Zimmer 2 – Büro"))
                .with("printer-state", Value::Enum(state))
                .with("printer-state-reasons", Value::keyword("none"))
                .with("printer-is-accepting-jobs", Value::Boolean(true))
                .with("color-supported", Value::Boolean(name == "Color"))
                .with_all("sides-supported", vec![Value::keyword("one-sided"), Value::keyword("two-sided-long-edge")])
                .with_all("media-supported", vec![Value::keyword("iso_a4_210x297mm")])
                .with("printer-resolution-default", Value::Resolution(600, 600, 3))
        };
        let job = |m: Message, id: i32, state: i32| {
            m.group(ipp::JOB_GROUP)
                .with("job-id", Value::Integer(id))
                .with("job-state", Value::Enum(state))
                .with("job-state-reasons", Value::keyword("job-printing"))
        };
        let number = m.groups[0].number("job-id").unwrap_or(0);
        match m.code {
            ipp::CUPS_GET_PRINTERS => printer(printer(out, "Color", 3), "Laser", 5),
            ipp::CUPS_GET_DEFAULT => printer(out, "Laser", 5),
            ipp::PRINT_JOB => {
                seen.jobs.push((path.to_string(), m, body[at..].to_vec()));
                job(out, 40 + seen.jobs.len() as i32, 5)
            }
            ipp::GET_JOB_ATTRIBUTES => job(out, number, seen.state),
            ipp::GET_JOBS => job(job(out, 41, 5), 42, 4),
            ipp::CANCEL_JOB => {
                seen.cancelled.push(number);
                out
            }
            _ => Message { code: 0x0501, ..out },
        }
        .encode()
    }

    fn serve(stream: impl Read + Write, seen: &Mutex<Seen>) {
        let mut r = BufReader::new(stream);
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        assert!(line.starts_with("POST /") && line.ends_with(" HTTP/1.1\r\n"), "{line}");
        let path = line.split(' ').nth(1).unwrap().to_string();
        let mut length = 0;
        loop {
            let mut l = String::new();
            r.read_line(&mut l).unwrap();
            if l == "\r\n" {
                break;
            }
            if let Some(n) = l.strip_prefix("Content-Length: ") {
                length = n.trim().parse().unwrap();
            }
        }
        let mut body = vec![0; length];
        r.read_exact(&mut body).unwrap();
        let out = answer(seen, &path, &body);
        let head = format!("HTTP/1.1 200 OK\r\nContent-Type: application/ipp\r\nContent-Length: {}\r\n\r\n", out.len());
        let s = r.get_mut();
        let _ = s.write_all(head.as_bytes()).and_then(|()| s.write_all(&out)).and_then(|()| s.flush());
    }

    /// Starts a small print server on a free port.
    pub fn tcp_server() -> (Endpoint, Arc<Mutex<Seen>>) {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Seen { state: 5, ..Seen::default() }));
        let shared = seen.clone();
        std::thread::spawn(move || l.incoming().flatten().for_each(|s| serve(s, &shared)));
        (Endpoint::Tcp("127.0.0.1".into(), port), seen)
    }

    pub fn submission() -> Submission {
        Submission {
            printer: "Color".into(),
            title: "Plakat ä".into(),
            copies: 3,
            media: (21000, 29700),
            sides: "two-sided-long-edge".into(),
            color_mode: "monochrome".into(),
            spool: "/spool/job-000001.pdf".into(),
            data: vec![7; 300_000],
        }
    }

    fn check(server: Endpoint, seen: &Mutex<Seen>) {
        let b = connect(&IoPolicy::unrestricted(), Some(&server)).unwrap();
        let list = b.printers().unwrap();
        assert_eq!(
            list.iter().map(|p| (p.name.as_str(), p.is_default, p.color, p.state.as_str())).collect::<Vec<_>>(),
            [("Color", false, true, "idle"), ("Laser", true, false, "stopped")]
        );
        assert_eq!((list[0].info.as_str(), list[0].duplex, list[0].resolution), ("Zimmer 2 – Büro", true, Some((600, 600))));
        assert_eq!(b.submit(&submission()).unwrap(), "41");
        {
            let s = seen.lock().unwrap();
            let (path, m, data) = &s.jobs[0];
            assert_eq!((path.as_str(), data.len()), ("/printers/Color", 300_000));
            assert_eq!(m.groups[0].text("printer-uri"), Some("ipp://localhost/printers/Color"));
            assert_eq!(m.groups[0].text("job-name"), Some("Plakat ä"));
            assert_eq!(m.groups[0].text("document-format"), Some("application/pdf"));
            let j = &m.groups[1];
            assert_eq!((j.number("copies"), j.text("sides"), j.text("print-color-mode")), (Some(3), Some("two-sided-long-edge"), Some("monochrome")));
            let Value::Collection(col) = &j.get("media-col")[0] else { panic!("no media") };
            let Value::Collection(size) = &col[0].values[0] else { panic!("no size") };
            assert_eq!((&size[0].values[0], &size[1].values[0]), (&Value::Integer(21000), &Value::Integer(29700)));
        }
        assert_eq!(b.state("Color", "41").unwrap(), (RemoteState::Printing, "job-printing".into()));
        b.cancel("Color", "41").unwrap();
        assert_eq!(seen.lock().unwrap().cancelled, [41]);
        assert!(b.cancel("Color", "x").is_err());
        let jobs = Cups { server }.jobs("Color").unwrap();
        assert_eq!(jobs, [(41, String::new(), RemoteState::Printing), (42, String::new(), RemoteState::Held)]);
    }

    #[test]
    fn a_print_server_on_a_tcp_port_works() {
        let (server, seen) = tcp_server();
        check(server.clone(), &seen);
        // The status text of the server is in the error.
        seen.lock().unwrap().refuse = Some(0x0506);
        let e = Cups { server: server.clone() }.submit(&submission()).unwrap_err();
        assert!(e.contains("does not accept jobs") && e.contains("no paper"), "{e}");
        // An empty list of printers has the status "not found".
        seen.lock().unwrap().refuse = Some(0x0406);
        assert_eq!(Cups { server: server.clone() }.printers(), Ok(Vec::new()));
        // An old server gets IPP 1.1.
        seen.lock().unwrap().refuse = None;
        seen.lock().unwrap().only_version_1 = true;
        assert_eq!(Cups { server }.printers().unwrap().len(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn a_print_server_on_a_unix_socket_works() {
        let dir = std::env::temp_dir().join(format!("rc_cups_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cups.sock");
        let _ = std::fs::remove_file(&path);
        let l = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let seen = Arc::new(Mutex::new(Seen { state: 5, ..Seen::default() }));
        let shared = seen.clone();
        std::thread::spawn(move || l.incoming().flatten().for_each(|s| serve(s, &shared)));
        check(Endpoint::Unix(path), &seen);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_confined_session_does_not_connect() {
        let dir = std::env::temp_dir();
        let io = IoPolicy::confined(&dir, &dir).unwrap();
        let (server, seen) = tcp_server();
        assert!(connect(&io, Some(&server)).err().unwrap().contains("confined"));
        assert!(seen.lock().unwrap().jobs.is_empty());
    }

    #[test]
    fn a_missing_server_gives_an_error_fast() {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let start = Instant::now();
        let e = Cups { server: Endpoint::Tcp("127.0.0.1".into(), port) }.printers().unwrap_err();
        assert!(e.contains("Cannot connect") && start.elapsed() < Duration::from_secs(3), "{e}");
    }

    #[test]
    fn server_names_have_the_forms_of_cups() {
        let tcp = |h: &str, p| Some(Endpoint::Tcp(h.into(), p));
        assert_eq!(parse_server("print.example.com"), tcp("print.example.com", 631));
        assert_eq!(parse_server("host:8631/version=1.1"), tcp("host", 8631));
        assert_eq!(parse_server("[::1]:700"), tcp("::1", 700));
        assert_eq!(parse_server("::1"), tcp("::1", 631));
        assert_eq!(parse_server("/run/x.sock"), Some(Endpoint::Unix("/run/x.sock".into())));
        assert_eq!(parse_server(" "), None);
        assert_eq!(parse_server("host:99999"), None);
    }

    #[test]
    fn the_program_output_is_read_correctly() {
        let text = "printer Office_2 is idle.  enabled since Mon 01 Jan\nprinter Lab now printing Lab-7.  enabled since x\nprinter Old disabled since Mon -\n\treason unknown\nsystem default destination: Lab\n";
        let list = parse_lpstat(text);
        let short: Vec<_> = list.iter().map(|p| (p.name.as_str(), p.state.as_str(), p.is_default)).collect();
        assert_eq!(short, [("Office_2", "idle", false), ("Lab", "processing", true), ("Old", "stopped", false)]);
        assert_eq!(parse_request_id("request id is Office-2-42 (1 file(s))\n").as_deref(), Some("Office-2-42"));
        assert_eq!(parse_request_id("request id is Office"), None);
        let a = lp_arguments(&Submission { title: "-d other".into(), ..submission() });
        assert_eq!(a[..6], ["-d", "Color", "-n", "3", "-t", "-d other"]);
        assert!(a.contains(&"media=Custom.210.00x297.00mm".to_string()));
        assert_eq!(a[a.len() - 2..], ["--", "/spool/job-000001.pdf"]);
        assert!(run("a-program-that-does-not-exist", &[]).unwrap_err().contains("Cannot start"));
    }
}
