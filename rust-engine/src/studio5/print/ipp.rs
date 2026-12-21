//! The Internet Printing Protocol: messages (RFC 8010) and the HTTP transport.
//!
//! The decoder limits all counts and sizes, because the bytes come from another program.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::Duration;

pub const PRINT_JOB: u16 = 0x0002;
pub const CANCEL_JOB: u16 = 0x0008;
pub const GET_JOB_ATTRIBUTES: u16 = 0x0009;
pub const GET_JOBS: u16 = 0x000A;
pub const GET_PRINTER_ATTRIBUTES: u16 = 0x000B;
pub const CUPS_GET_DEFAULT: u16 = 0x4001;
pub const CUPS_GET_PRINTERS: u16 = 0x4002;

pub const OPERATION_GROUP: u8 = 0x01;
pub const JOB_GROUP: u8 = 0x02;
pub const PRINTER_GROUP: u8 = 0x04;
const END: u8 = 0x03;

const MAX_ATTRIBUTES: usize = 200_000;
const MAX_DEPTH: usize = 16;
const MAX_REPLY: usize = 16 << 20;
const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const IO_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Integer(i32),
    Boolean(bool),
    Enum(i32),
    /// Text, name, keyword, URI, charset, language or MIME type, with its tag.
    Text(u8, String),
    /// Horizontal and vertical resolution. The unit 3 is dots per inch.
    Resolution(i32, i32, u8),
    Range(i32, i32),
    Collection(Vec<Attribute>),
    /// Any other value, with its tag. The tags from 0x10 have no value.
    Other(u8, Vec<u8>),
}

impl Value {
    pub fn text(s: &str) -> Self {
        Value::Text(0x41, s.into())
    }
    pub fn name(s: &str) -> Self {
        Value::Text(0x42, s.into())
    }
    pub fn keyword(s: &str) -> Self {
        Value::Text(0x44, s.into())
    }
    pub fn uri(s: &str) -> Self {
        Value::Text(0x45, s.into())
    }
    pub fn mime(s: &str) -> Self {
        Value::Text(0x49, s.into())
    }

    fn encode(&self, name: &str, out: &mut Vec<u8>) {
        let mut put = |tag: u8, name: &str, data: &[u8]| {
            // A length has 16 bits. RFC 8011 limits texts to 1023 bytes, so nothing is lost.
            let (name, data) = (&name.as_bytes()[..name.len().min(1023)], &data[..data.len().min(32767)]);
            out.push(tag);
            out.extend_from_slice(&(name.len() as u16).to_be_bytes());
            out.extend_from_slice(name);
            out.extend_from_slice(&(data.len() as u16).to_be_bytes());
            out.extend_from_slice(data);
        };
        match self {
            Value::Integer(v) => put(0x21, name, &v.to_be_bytes()),
            Value::Boolean(v) => put(0x22, name, &[*v as u8]),
            Value::Enum(v) => put(0x23, name, &v.to_be_bytes()),
            Value::Text(tag, s) => {
                let limit = if matches!(tag, 0x42 | 0x44) { 255 } else { 1023 };
                put(*tag, name, shorten(s, limit).as_bytes());
            }
            Value::Resolution(x, y, unit) => put(0x32, name, &[&x.to_be_bytes()[..], &y.to_be_bytes(), &[*unit]].concat()),
            Value::Range(a, b) => put(0x33, name, &[a.to_be_bytes(), b.to_be_bytes()].concat()),
            Value::Other(tag, data) => put(*tag, name, data),
            Value::Collection(members) => {
                put(0x34, name, &[]);
                for m in members {
                    let mut head = Vec::new();
                    Value::Text(0x4A, m.name.clone()).encode("", &mut head);
                    out.extend_from_slice(&head);
                    m.values.iter().for_each(|v| v.encode("", out));
                }
                out.extend_from_slice(&[0x37, 0, 0, 0, 0]);
            }
        }
    }
}

/// The start of a text with at most `limit` bytes that ends at a complete character.
fn shorten(s: &str, limit: usize) -> &str {
    let mut end = s.len().min(limit);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attribute {
    pub name: String,
    pub values: Vec<Value>,
}

impl Attribute {
    pub fn new(name: &str, value: Value) -> Self {
        Self { name: name.into(), values: vec![value] }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    pub tag: u8,
    pub attributes: Vec<Attribute>,
}

impl Group {
    pub fn get(&self, name: &str) -> &[Value] {
        self.attributes.iter().find(|a| a.name == name).map_or(&[], |a| &a.values)
    }

    /// The first value as text.
    pub fn text(&self, name: &str) -> Option<&str> {
        self.get(name).iter().find_map(|v| if let Value::Text(_, s) = v { Some(s.as_str()) } else { None })
    }

    pub fn texts(&self, name: &str) -> Vec<String> {
        self.get(name).iter().filter_map(|v| if let Value::Text(_, s) = v { Some(s.clone()) } else { None }).collect()
    }

    pub fn number(&self, name: &str) -> Option<i32> {
        self.get(name).iter().find_map(|v| match v {
            Value::Integer(n) | Value::Enum(n) => Some(*n),
            _ => None,
        })
    }

    pub fn flag(&self, name: &str) -> Option<bool> {
        self.get(name).iter().find_map(|v| if let Value::Boolean(b) = v { Some(*b) } else { None })
    }
}

/// A request or a reply. `code` is the operation of a request or the status of a reply.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub version: (u8, u8),
    pub code: u16,
    pub id: u32,
    pub groups: Vec<Group>,
}

impl Message {
    /// A request with the attributes that must come first.
    pub fn request(operation: u16, id: u32) -> Self {
        let attributes = vec![
            Attribute::new("attributes-charset", Value::Text(0x47, "utf-8".into())),
            Attribute::new("attributes-natural-language", Value::Text(0x48, "en".into())),
        ];
        Self { version: (2, 0), code: operation, id, groups: vec![Group { tag: OPERATION_GROUP, attributes }] }
    }

    /// Adds an attribute to the last group.
    pub fn with(mut self, name: &str, value: Value) -> Self {
        if let Some(g) = self.groups.last_mut() {
            g.attributes.push(Attribute::new(name, value));
        }
        self
    }

    /// Adds an attribute with many values to the last group.
    pub fn with_all(mut self, name: &str, values: Vec<Value>) -> Self {
        if let Some(g) = self.groups.last_mut() {
            g.attributes.push(Attribute { name: name.into(), values });
        }
        self
    }

    pub fn group(mut self, tag: u8) -> Self {
        self.groups.push(Group { tag, attributes: Vec::new() });
        self
    }

    pub fn find(&self, tag: u8) -> impl Iterator<Item = &Group> {
        self.groups.iter().filter(move |g| g.tag == tag)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![self.version.0, self.version.1];
        out.extend_from_slice(&self.code.to_be_bytes());
        out.extend_from_slice(&self.id.to_be_bytes());
        for g in &self.groups {
            out.push(g.tag);
            for a in &g.attributes {
                for (i, v) in a.values.iter().enumerate() {
                    // More values of the same attribute have an empty name.
                    v.encode(if i == 0 { &a.name } else { "" }, &mut out);
                }
            }
        }
        out.push(END);
        out
    }

    /// Reads a message. Also returns the position of the document data.
    pub fn decode(data: &[u8]) -> Result<(Self, usize), String> {
        let mut r = Decoder { data, at: 0, count: 0 };
        let version = (r.byte()?, r.byte()?);
        let code = r.short()?;
        let id = (r.short()? as u32) << 16 | r.short()? as u32;
        let mut groups: Vec<Group> = Vec::new();
        loop {
            let tag = r.byte()?;
            if tag == END {
                return Ok((Self { version, code, id, groups }, r.at));
            }
            if tag < 0x10 {
                groups.push(Group { tag, attributes: Vec::new() });
                continue;
            }
            let (name, value) = r.value(tag, 0)?;
            let group = groups.last_mut().ok_or("The IPP message has an attribute outside of a group")?;
            match group.attributes.last_mut() {
                Some(a) if name.is_empty() => a.values.push(value),
                None if name.is_empty() => return Err("The IPP message has a value without a name".into()),
                _ => group.attributes.push(Attribute { name, values: vec![value] }),
            }
        }
    }
}

struct Decoder<'a> {
    data: &'a [u8],
    at: usize,
    count: usize,
}

impl<'a> Decoder<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|e| *e <= self.data.len()).ok_or("The IPP message is not complete")?;
        let part = &self.data[self.at..end];
        self.at = end;
        Ok(part)
    }

    fn byte(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn short(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn block(&mut self) -> Result<&'a [u8], String> {
        let n = self.short()? as usize;
        self.take(n)
    }

    /// Reads the name and the value after a value tag.
    fn value(&mut self, tag: u8, depth: usize) -> Result<(String, Value), String> {
        self.count += 1;
        if self.count > MAX_ATTRIBUTES || depth > MAX_DEPTH {
            return Err("The IPP message is too large".into());
        }
        let name = String::from_utf8_lossy(self.block()?).into_owned();
        let data = self.block()?;
        let int = |i: usize| data.get(i..i + 4).map(|b| i32::from_be_bytes([b[0], b[1], b[2], b[3]]));
        let other = || Value::Other(tag, data.to_vec());
        let value = match (tag, data.len()) {
            (0x21, 4) => Value::Integer(int(0).unwrap_or(0)),
            (0x22, 1) => Value::Boolean(data[0] != 0),
            (0x23, 4) => Value::Enum(int(0).unwrap_or(0)),
            (0x32, 9) => Value::Resolution(int(0).unwrap_or(0), int(4).unwrap_or(0), data[8]),
            (0x33, 8) => Value::Range(int(0).unwrap_or(0), int(4).unwrap_or(0)),
            (0x34, _) => Value::Collection(self.members(depth + 1)?),
            (0x35 | 0x36, _) => {
                // A text with a language: language length, language, text length, text.
                let mut inner = Decoder { data, at: 0, count: 0 };
                let parts = inner.block().and_then(|_| inner.block());
                parts.map_or_else(|_| other(), |t| Value::Text(tag + 12, String::from_utf8_lossy(t).into_owned()))
            }
            (0x41..=0x49, _) => Value::Text(tag, String::from_utf8_lossy(data).into_owned()),
            _ => other(),
        };
        Ok((name, value))
    }

    fn members(&mut self, depth: usize) -> Result<Vec<Attribute>, String> {
        let mut out: Vec<Attribute> = Vec::new();
        loop {
            let tag = self.byte()?;
            if tag < 0x10 {
                return Err("The IPP message has a collection without an end".into());
            }
            if tag == 0x4A {
                self.block()?;
                out.push(Attribute { name: String::from_utf8_lossy(self.block()?).into_owned(), values: Vec::new() });
                self.count += 1;
                continue;
            }
            let (_, value) = self.value(tag, depth)?;
            if tag == 0x37 {
                return Ok(out);
            }
            out.last_mut().ok_or("The IPP message has a member without a name")?.values.push(value);
        }
    }
}

/// The text for a status code.
pub fn status_text(code: u16) -> String {
    let known = match code {
        0x0400 => "the request is not valid",
        0x0401 => "the server does not allow this operation",
        0x0402 | 0x0403 => "the server asks for a user name and a password",
        0x0404 => "the operation is not possible now",
        0x0406 => "the server does not know this printer or job",
        0x0408 => "the document is too large",
        0x040A => "the printer does not accept PDF files",
        0x040B => "the printer does not support one of the options",
        0x0500 => "the server has an internal error",
        0x0501 => "the server does not support this operation",
        0x0503 => "the server does not support this version of IPP",
        0x0504 => "the printer has an error",
        0x0506 => "the printer does not accept jobs",
        0x0507 => "the server is busy",
        _ => return format!("the server returned the status 0x{code:04X}"),
    };
    known.into()
}

/// The address of a print server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    Tcp(String, u16),
    Unix(PathBuf),
}

trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}

impl Endpoint {
    fn connect(&self) -> Result<Box<dyn Stream>, String> {
        let failed = |e: std::io::Error| format!("Cannot connect to the print server at {self}: {e}");
        match self {
            Endpoint::Tcp(host, port) => {
                let mut last = std::io::Error::other("the host has no address");
                for address in (host.as_str(), *port).to_socket_addrs().map_err(failed)?.take(4) {
                    match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
                        Ok(s) => {
                            s.set_read_timeout(Some(IO_TIMEOUT)).map_err(failed)?;
                            s.set_write_timeout(Some(IO_TIMEOUT)).map_err(failed)?;
                            return Ok(Box::new(s));
                        }
                        Err(e) => last = e,
                    }
                }
                Err(failed(last))
            }
            #[cfg(unix)]
            Endpoint::Unix(path) => {
                let s = std::os::unix::net::UnixStream::connect(path).map_err(failed)?;
                s.set_read_timeout(Some(IO_TIMEOUT)).map_err(failed)?;
                s.set_write_timeout(Some(IO_TIMEOUT)).map_err(failed)?;
                Ok(Box::new(s))
            }
            #[cfg(not(unix))]
            Endpoint::Unix(_) => Err("This system has no Unix sockets".into()),
        }
    }

    /// Sends a message and a document, and reads the reply. A server that only knows IPP 1.1
    /// gets the request again with this version.
    pub fn send(&self, path: &str, message: &Message, document: &[u8]) -> Result<Message, String> {
        let reply = self.send_once(path, message, document)?;
        let reply = if reply.code == 0x0503 && message.version != (1, 1) {
            self.send_once(path, &Message { version: (1, 1), ..message.clone() }, document)?
        } else {
            reply
        };
        if reply.id != message.id {
            return Err("The print server answered another request".into());
        }
        if reply.code >= 0x0100 {
            let detail = reply.groups.first().and_then(|g| g.text("status-message")).filter(|t| !t.is_empty());
            let detail = detail.map_or(String::new(), |t| format!(" ({t})"));
            return Err(format!("The print server refused the request: {}{detail}", status_text(reply.code)));
        }
        Ok(reply)
    }

    fn send_once(&self, path: &str, message: &Message, document: &[u8]) -> Result<Message, String> {
        let head = message.encode();
        let host = match self {
            Endpoint::Tcp(h, port) if h.contains(':') => format!("[{h}]:{port}"),
            Endpoint::Tcp(h, port) => format!("{h}:{port}"),
            Endpoint::Unix(_) => "localhost".into(),
        };
        let request = format!(
            "POST {} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/ipp\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            clean_path(path),
            head.len() + document.len()
        );
        let mut s = self.connect()?;
        let sent = [request.as_bytes(), &head, document].iter().try_for_each(|part| s.write_all(part)).and_then(|()| s.flush());
        // A server can refuse a request before it has read all bytes. Its reply says why.
        let body = match (read_reply(&mut *s), sent) {
            (Ok(b), _) => b,
            (Err(_), Err(e)) => return Err(format!("Cannot send the request to the print server: {e}")),
            (Err(e), Ok(())) => return Err(e),
        };
        Ok(Message::decode(&body)?.0)
    }
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Endpoint::Tcp(h, p) => write!(f, "{h}:{p}"),
            Endpoint::Unix(p) => write!(f, "{}", p.display()),
        }
    }
}

/// A path for the request line. Bytes that are not allowed there become percent codes, so a
/// printer name cannot add lines to the request.
pub fn clean_path(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~%:@!$&'()*+,;=".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    if out.starts_with('/') { out } else { format!("/{out}") }
}

/// Reads an HTTP/1.1 reply and returns its body.
fn read_reply(s: &mut dyn Stream) -> Result<Vec<u8>, String> {
    let failed = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => "The print server did not answer in time".to_string(),
        _ => format!("Cannot read the reply of the print server: {e}"),
    };
    let mut buf: Vec<u8> = Vec::new();
    let mut fill = |buf: &mut Vec<u8>| -> Result<usize, String> {
        let mut part = [0u8; 16384];
        let n = s.read(&mut part).map_err(failed)?;
        buf.extend_from_slice(&part[..n]);
        if buf.len() > MAX_REPLY { Err("The reply of the print server is too large".into()) } else { Ok(n) }
    };
    loop {
        let end = loop {
            if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break p;
            }
            if buf.len() > 65536 || fill(&mut buf)? == 0 {
                return Err("The print server did not send a valid HTTP reply".into());
            }
        };
        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
        buf.drain(..end + 4);
        let mut lines = head.split("\r\n");
        let first = lines.next().unwrap_or("");
        let status: u16 = first.strip_prefix("HTTP/1.").and_then(|l| l.get(2..5)).and_then(|c| c.parse().ok()).unwrap_or(0);
        if (100..200).contains(&status) {
            continue;
        }
        match status {
            200 => {}
            401 | 403 => return Err("The print server asks for a user name and a password. This program cannot send them".into()),
            404 => return Err("The print server does not know this printer".into()),
            0 => return Err("The print server did not send a valid HTTP reply".into()),
            _ => return Err(format!("The print server returned the HTTP status {status}")),
        }
        let header = |name: &str| {
            let head = head.split("\r\n").skip(1).filter_map(|l| l.split_once(':'));
            head.filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string()).next()
        };
        if header("Transfer-Encoding").is_some_and(|t| t.to_ascii_lowercase().contains("chunked")) {
            let mut body = Vec::new();
            loop {
                let line = loop {
                    if let Some(p) = buf.windows(2).position(|w| w == b"\r\n") {
                        break p;
                    }
                    if fill(&mut buf)? == 0 {
                        return Err("The reply of the print server is not complete".into());
                    }
                };
                let size = String::from_utf8_lossy(&buf[..line]).split(';').next().unwrap_or("").trim().to_string();
                let size = usize::from_str_radix(&size, 16).ok().filter(|n| *n <= MAX_REPLY).ok_or("The reply has a wrong chunk size")?;
                buf.drain(..line + 2);
                while buf.len() < size + 2 {
                    if fill(&mut buf)? == 0 {
                        return Err("The reply of the print server is not complete".into());
                    }
                }
                if size == 0 {
                    return Ok(body);
                }
                body.extend_from_slice(&buf[..size]);
                buf.drain(..size + 2);
                if body.len() > MAX_REPLY {
                    return Err("The reply of the print server is too large".into());
                }
            }
        }
        if let Some(n) = header("Content-Length") {
            let n: usize = n.parse().ok().filter(|n| *n <= MAX_REPLY).ok_or("The reply has a wrong length")?;
            while buf.len() < n {
                if fill(&mut buf)? == 0 {
                    return Err("The reply of the print server is not complete".into());
                }
            }
            buf.truncate(n);
            return Ok(buf);
        }
        while fill(&mut buf)? > 0 {}
        return Ok(buf);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The Print-Job example of RFC 8010, appendix A.1.
    fn example() -> (Message, Vec<u8>) {
        let mut m = Message::request(PRINT_JOB, 1);
        m.version = (1, 1);
        m.groups[0].attributes[1].values = vec![Value::Text(0x48, "en-us".into())];
        let m = m
            .with("printer-uri", Value::uri("ipp://printer.example.com/ipp/print/pinetree"))
            .with("job-name", Value::name("foobar"))
            .with("ipp-attribute-fidelity", Value::Boolean(true))
            .group(JOB_GROUP)
            .with("copies", Value::Integer(20))
            .with("sides", Value::keyword("two-sided-long-edge"));
        let bytes = [
            &b"\x01\x01\x00\x02\x00\x00\x00\x01\x01"[..],
            b"\x47\x00\x12attributes-charset\x00\x05utf-8",
            b"\x48\x00\x1battributes-natural-language\x00\x05en-us",
            b"\x45\x00\x0bprinter-uri\x00\x2cipp://printer.example.com/ipp/print/pinetree",
            b"\x42\x00\x08job-name\x00\x06foobar",
            b"\x22\x00\x16ipp-attribute-fidelity\x00\x01\x01",
            b"\x02",
            b"\x21\x00\x06copies\x00\x04\x00\x00\x00\x14",
            b"\x44\x00\x05sides\x00\x13two-sided-long-edge",
            b"\x03",
        ]
        .concat();
        (m, bytes)
    }

    fn nested() -> Message {
        let size =
            Value::Collection(vec![Attribute::new("x-dimension", Value::Integer(21590)), Attribute::new("y-dimension", Value::Integer(27940))]);
        Message::request(GET_PRINTER_ATTRIBUTES, 7)
            .group(PRINTER_GROUP)
            .with(
                "media-col-default",
                Value::Collection(vec![Attribute::new("media-size", size), Attribute::new("media-type", Value::keyword("stationery"))]),
            )
            .with_all("media-supported", vec![Value::keyword("iso_a4_210x297mm"), Value::keyword("na_letter_8.5x11in")])
            .with("printer-resolution-default", Value::Resolution(600, 1200, 3))
            .with("copies-supported", Value::Range(1, 99))
            .with("printer-info", Value::text("Büro 東京"))
            .with("printer-geo-location", Value::Other(0x12, Vec::new()))
    }

    #[test]
    fn a_request_has_the_bytes_of_the_standard() {
        let (m, bytes) = example();
        assert_eq!(m.encode(), bytes);
        let mut with_data = bytes.clone();
        with_data.extend_from_slice(b"%PDF-1.7");
        assert_eq!(Message::decode(&with_data), Ok((m, bytes.len())));
    }

    #[test]
    fn a_collection_has_the_bytes_of_the_standard() {
        let c = Value::Collection(vec![Attribute::new("x-dimension", Value::Integer(21590))]);
        let mut out = Vec::new();
        c.encode("media-size", &mut out);
        assert_eq!(out, b"\x34\x00\x0amedia-size\x00\x00\x4a\x00\x00\x00\x0bx-dimension\x21\x00\x00\x00\x04\x00\x00\x54\x56\x37\x00\x00\x00\x00");
        let m = nested();
        let back = Message::decode(&m.encode()).unwrap().0;
        assert_eq!(back, m);
        assert_eq!(back.groups[1].texts("media-supported").len(), 2);
        assert_eq!(back.groups[1].text("printer-info"), Some("Büro 東京"));
    }

    #[test]
    fn a_text_with_a_language_gives_the_text() {
        let data = b"\x02\x00\x00\x00\x00\x00\x00\x01\x04\x36\x00\x01n\x00\x0b\x00\x02de\x00\x05Name1\x03";
        let m = Message::decode(data).unwrap().0;
        assert_eq!(m.groups[0].get("n"), [Value::Text(0x42, "Name1".into())]);
    }

    #[test]
    fn damaged_messages_give_errors_and_no_panic() {
        for m in [example().0, nested()] {
            let good = m.encode();
            for n in 0..good.len() {
                assert!(Message::decode(&good[..n]).is_err(), "{n}");
            }
            for i in 0..good.len() {
                for bit in 0..8 {
                    let mut bad = good.clone();
                    bad[i] ^= 1 << bit;
                    let _ = Message::decode(&bad);
                }
            }
        }
        // Collections inside collections without an end.
        let mut deep = b"\x02\x00\x00\x00\x00\x00\x00\x01\x04".to_vec();
        for _ in 0..100_000 {
            deep.extend_from_slice(b"\x4a\x00\x00\x00\x01a\x34\x00\x00\x00\x00");
        }
        assert!(Message::decode(&deep).is_err());
        let mut deep = b"\x02\x00\x00\x00\x00\x00\x00\x01\x04\x34\x00\x01a\x00\x00".to_vec();
        for _ in 0..100_000 {
            deep.extend_from_slice(b"\x4a\x00\x00\x00\x01a\x34\x00\x00\x00\x00");
        }
        assert!(Message::decode(&deep).is_err());
    }

    #[test]
    fn long_and_strange_names_stay_valid() {
        let long = "ü".repeat(2000);
        let m = Message::request(PRINT_JOB, 1).with("job-name", Value::name(&long));
        let back = Message::decode(&m.encode()).unwrap().0;
        assert_eq!(back.groups[0].text("job-name").unwrap(), "ü".repeat(127));
        assert_eq!(clean_path("/printers/A B\r\nX: 1"), "/printers/A%20B%0D%0AX:%201");
        assert_eq!(clean_path("x"), "/x");
    }

    struct Canned(std::io::Cursor<Vec<u8>>);
    impl Read for Canned {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            // Small parts, as on a slow connection.
            let n = buf.len().min(3);
            self.0.read(&mut buf[..n])
        }
    }
    impl Write for Canned {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn reply(text: &str) -> Result<Vec<u8>, String> {
        read_reply(&mut Canned(std::io::Cursor::new(text.as_bytes().to_vec())))
    }

    #[test]
    fn http_replies_have_three_forms() {
        assert_eq!(reply("HTTP/1.1 200 OK\r\ncontent-length: 5\r\n\r\nhello more"), Ok(b"hello".to_vec()));
        assert_eq!(reply("HTTP/1.0 200 OK\r\n\r\nuntil the end"), Ok(b"until the end".to_vec()));
        let chunked =
            "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3;x=1\r\nabc\r\nA\r\n0123456789\r\n0\r\n\r\n";
        assert_eq!(reply(chunked), Ok(b"abc0123456789".to_vec()));
        for n in 0..chunked.len() - 1 {
            assert!(reply(&chunked[..n]).is_err(), "{n}");
        }
        assert!(reply("HTTP/1.1 401 Unauthorized\r\n\r\n").unwrap_err().contains("password"));
        assert!(reply("HTTP/1.1 200 OK\r\nContent-Length: 99999999999\r\n\r\n").is_err());
        assert!(reply("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nFFFFFFFFFFFFFFFF\r\n").is_err());
        assert!(reply("SSH-2.0-x\r\n\r\n").is_err());
    }
}
