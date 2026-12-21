//! A small XML reader and writer for OpenRaster, Krita, XMP and SVG data.
//!
//! The reader builds a tree. It does not read external entities and does not expand entities
//! that a document type declares, so a file cannot start network access or an entity
//! expansion attack. Size, depth and node count have limits.

/// Largest input in bytes.
pub const MAX_BYTES: usize = 64 << 20;
/// Largest number of nested elements.
pub const MAX_DEPTH: usize = 200;
/// Largest number of elements and texts.
pub const MAX_NODES: usize = 500_000;
/// Largest number of attributes of one element.
pub const MAX_ATTRS: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Element {
    /// The name with its prefix, for example `dc:title`.
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Element(Element),
    Text(String),
}

impl Element {
    pub fn new(name: &str) -> Self {
        Self { name: name.into(), ..Default::default() }
    }

    pub fn with(mut self, key: &str, value: impl Into<String>) -> Self {
        self.attrs.push((key.into(), value.into()));
        self
    }

    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.children.push(Node::Text(text.into()));
        self
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub fn set_attr(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        match self.attrs.iter_mut().find(|(k, _)| k == key) {
            Some(a) => a.1 = value,
            None => self.attrs.push((key.into(), value)),
        }
    }

    /// The name without its prefix.
    pub fn local(&self) -> &str {
        self.name.rsplit(':').next().unwrap_or(&self.name)
    }

    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|c| match c {
            Node::Element(e) => Some(e),
            Node::Text(_) => None,
        })
    }

    pub fn elements_mut(&mut self) -> impl Iterator<Item = &mut Element> {
        self.children.iter_mut().filter_map(|c| match c {
            Node::Element(e) => Some(e),
            Node::Text(_) => None,
        })
    }

    /// The first child with this local name.
    pub fn child(&self, local: &str) -> Option<&Element> {
        self.elements().find(|e| e.local() == local)
    }

    /// All text inside this element and its children.
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.collect_text(&mut out);
        out
    }

    fn collect_text(&self, out: &mut String) {
        for c in &self.children {
            match c {
                Node::Text(t) => out.push_str(t),
                Node::Element(e) => e.collect_text(out),
            }
        }
    }

    /// Writes the element without an XML declaration. `indent` starts at 0 for a readable
    /// form. `None` adds no white space.
    pub fn write(&self, out: &mut String, indent: Option<usize>) {
        let pad = |out: &mut String, n: usize| (0..n).for_each(|_| out.push(' '));
        if let Some(n) = indent {
            pad(out, n);
        }
        out.push('<');
        out.push_str(&self.name);
        for (k, v) in &self.attrs {
            out.push(' ');
            out.push_str(k);
            out.push_str("=\"");
            out.push_str(&escape_attr(v));
            out.push('"');
        }
        if self.children.is_empty() {
            out.push_str("/>");
        } else {
            out.push('>');
            // White space inside mixed content is part of the text, so do not add any there.
            let nested = indent.filter(|_| self.children.iter().all(|c| matches!(c, Node::Element(_))));
            for c in &self.children {
                match c {
                    Node::Text(t) => out.push_str(&escape_text(t)),
                    Node::Element(e) => {
                        if nested.is_some() {
                            out.push('\n');
                        }
                        e.write(out, nested.map(|n| n + 1));
                    }
                }
            }
            if let Some(n) = nested {
                out.push('\n');
                pad(out, n);
            }
            out.push_str("</");
            out.push_str(&self.name);
            out.push('>');
        }
    }
}

/// True for a character that XML 1.0 allows.
fn allowed(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
}

/// Escapes text for an attribute value in double quotes. A character that XML does not allow
/// becomes U+FFFD.
pub fn escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c if allowed(c) => out.push(c),
            _ => out.push('\u{fffd}'),
        }
    }
    out
}

/// Escapes text for the content of an element.
pub fn escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            c if allowed(c) => out.push(c),
            _ => out.push('\u{fffd}'),
        }
    }
    out
}

/// Escapes text for HTML. HTML 4 has no `&apos;`.
pub fn escape_html(s: &str) -> String {
    escape_attr(s).replace("&apos;", "&#39;")
}

/// Decodes the bytes of an XML file. A byte order mark or the declared encoding selects
/// UTF-8, UTF-16 or Latin-1.
fn decode(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_BYTES {
        return Err("The XML data is too large".into());
    }
    let utf16 = |b: &[u8], f: fn([u8; 2]) -> u16| {
        let v: Vec<u16> = b.chunks_exact(2).map(|b| f([b[0], b[1]])).collect();
        String::from_utf16_lossy(&v)
    };
    Ok(match bytes {
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [b'<', 0, ..] => utf16(bytes, u16::from_le_bytes),
        [0, b'<', ..] => utf16(bytes, u16::from_be_bytes),
        _ => {
            let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
            match std::str::from_utf8(bytes) {
                Ok(s) => s.to_string(),
                Err(_) => bytes.iter().map(|&b| b as char).collect(),
            }
        }
    })
}

/// Reads an XML document and returns its root element.
pub fn parse(bytes: &[u8]) -> Result<Element, String> {
    parse_str(&decode(bytes)?)
}

pub fn parse_str(src: &str) -> Result<Element, String> {
    if src.len() > MAX_BYTES * 2 {
        return Err("The XML data is too large".into());
    }
    let mut p = Parser { s: src, pos: 0 };
    let mut stack: Vec<Element> = Vec::new();
    let mut root: Option<Element> = None;
    let mut nodes = 0usize;
    while p.pos < src.len() {
        let rest = p.rest();
        if !rest.starts_with('<') {
            let n = rest.find('<').unwrap_or(rest.len());
            let raw = &rest[..n];
            p.pos += n;
            match stack.last_mut() {
                // White space between elements is not content.
                Some(top) if !raw.trim().is_empty() => {
                    nodes += 1;
                    top.children.push(Node::Text(unescape(raw)?));
                }
                Some(_) => {}
                None if raw.chars().all(|c| c.is_whitespace() || c == '\u{feff}' || c == '\0') => {}
                None => return Err("The XML data has text outside the root element".into()),
            }
        } else if rest.starts_with("<!--") {
            p.pos += rest.find("-->").ok_or("The XML data has a comment without an end")? + 3;
        } else if rest.starts_with("<![CDATA[") {
            let n = rest.find("]]>").ok_or("The XML data has a CDATA section without an end")?;
            let top = stack.last_mut().ok_or("The XML data has text outside the root element")?;
            top.children.push(Node::Text(rest[9..n].to_string()));
            nodes += 1;
            p.pos += n + 3;
        } else if rest.starts_with("<?") {
            p.pos += rest.find("?>").ok_or("The XML data has an instruction without an end")? + 2;
        } else if rest.starts_with("<!") {
            p.skip_doctype()?;
        } else if rest.starts_with("</") {
            let n = rest.find('>').ok_or("The XML data ends inside a tag")?;
            let name = rest[2..n].trim();
            let done = stack.pop().ok_or("The XML data has a closing tag without an opening tag")?;
            if done.name != name {
                return Err(format!("The XML element <{}> ends with </{name}>", done.name));
            }
            p.pos += n + 1;
            close(done, &mut stack, &mut root)?;
        } else {
            nodes += 1;
            let (element, empty) = p.start_tag()?;
            if empty {
                close(element, &mut stack, &mut root)?;
            } else {
                if stack.len() >= MAX_DEPTH {
                    return Err("The XML data is nested too deep".into());
                }
                stack.push(element);
            }
        }
        if nodes > MAX_NODES {
            return Err("The XML data has too many elements".into());
        }
    }
    if let Some(open) = stack.last() {
        return Err(format!("The XML element <{}> has no end", open.name));
    }
    root.ok_or_else(|| "The XML data has no element".into())
}

fn close(done: Element, stack: &mut [Element], root: &mut Option<Element>) -> Result<(), String> {
    match stack.last_mut() {
        Some(parent) => parent.children.push(Node::Element(done)),
        None if root.is_none() => *root = Some(done),
        None => return Err("The XML data has more than one root element".into()),
    }
    Ok(())
}

struct Parser<'a> {
    s: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.pos..]
    }

    fn skip_space(&mut self) {
        let r = self.rest();
        self.pos += r.len() - r.trim_start().len();
    }

    fn name(&mut self) -> Result<&'a str, String> {
        let r = self.rest();
        let n = r.find(|c: char| c.is_whitespace() || "=/><\"'&".contains(c)).unwrap_or(r.len());
        if n == 0 {
            return Err("The XML data has a tag without a name".into());
        }
        self.pos += n;
        Ok(&r[..n])
    }

    fn start_tag(&mut self) -> Result<(Element, bool), String> {
        self.pos += 1;
        let mut e = Element::new(self.name()?);
        loop {
            self.skip_space();
            let r = self.rest();
            if r.starts_with("/>") {
                self.pos += 2;
                return Ok((e, true));
            }
            if r.starts_with('>') {
                self.pos += 1;
                return Ok((e, false));
            }
            if r.is_empty() {
                return Err("The XML data ends inside a tag".into());
            }
            let key = self.name()?;
            self.skip_space();
            if !self.rest().starts_with('=') {
                return Err(format!("The XML attribute `{key}` has no value"));
            }
            self.pos += 1;
            self.skip_space();
            let r = self.rest();
            let quote = r.chars().next().filter(|c| *c == '"' || *c == '\'');
            let quote = quote.ok_or_else(|| format!("The XML attribute `{key}` has no quotes"))?;
            let n = r[1..].find(quote).ok_or("The XML data ends inside an attribute")?;
            // The XML standard changes each line break and tab in an attribute to a space.
            let raw = r[1..1 + n].replace(['\t', '\n', '\r'], " ");
            if e.attr(key).is_some() {
                return Err(format!("The XML attribute `{key}` appears two times"));
            }
            if e.attrs.len() >= MAX_ATTRS {
                return Err("The XML data has an element with too many attributes".into());
            }
            e.attrs.push((key.to_string(), unescape(&raw)?));
            self.pos += n + 2;
        }
    }

    /// Skips a document type declaration with its internal subset. No declaration in it has
    /// an effect.
    fn skip_doctype(&mut self) -> Result<(), String> {
        let mut depth = 0i32;
        let mut quote: Option<char> = None;
        for (i, c) in self.rest().char_indices() {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), _) => {}
                (None, '"' | '\'') => quote = Some(c),
                (None, '[' | '<') => depth += 1,
                (None, ']') => depth -= 1,
                (None, '>') => {
                    depth -= 1;
                    if depth == 0 {
                        self.pos += i + 1;
                        return Ok(());
                    }
                }
                _ => {}
            }
        }
        Err("The XML document type has no end".into())
    }
}

/// Replaces the five standard entities and character references. An `&` that starts no
/// reference stays, because some programs write names without escaping.
fn unescape(s: &str) -> Result<String, String> {
    if !s.contains('&') {
        return Ok(s.to_string());
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        // The longest reference is `&#x0010FFFF;`. A name can be longer in a declaration.
        let end = rest.char_indices().take(40).find(|(_, c)| *c == ';').map(|(j, _)| j);
        let Some(j) = end else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..j];
        let c = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => {
                let code = match name.strip_prefix('#') {
                    Some(n) => match n.strip_prefix(['x', 'X']) {
                        Some(h) => u32::from_str_radix(h, 16).ok(),
                        None => n.parse().ok(),
                    },
                    None => None,
                };
                match code.and_then(char::from_u32) {
                    Some(c) => Some(c),
                    None if name.starts_with('#') => return Err(format!("The XML reference &{name}; is not valid")),
                    None if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || "._-:".contains(c)) => {
                        return Err(format!("The XML entity &{name}; is not supported"));
                    }
                    None => None,
                }
            }
        };
        match c {
            Some(c) => {
                out.push(c);
                rest = &rest[j + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_gives_a_tree_and_survives_a_round_trip() {
        let src = "<?xml version='1.0' encoding='UTF-8'?>\n<!DOCTYPE DOC PUBLIC '-//X//DTD a > b//EN' 'http://x/y.dtd' [<!ENTITY z \"zz>\">]>\n\
                   <!-- <not> a tag --><a x=\"1 &lt; 2\" y='\"'>t&#233;<b:c/><![CDATA[<raw & text>]]></a>\n";
        let e = parse(src.as_bytes()).unwrap();
        assert_eq!(e.name, "a");
        assert_eq!(e.attr("x"), Some("1 < 2"));
        assert_eq!(e.attr("y"), Some("\""));
        assert_eq!(e.child("c").unwrap().name, "b:c");
        assert_eq!(e.text(), "té<raw & text>");
        for indent in [None, Some(0)] {
            let mut out = String::new();
            e.write(&mut out, indent);
            assert_eq!(parse_str(&out).unwrap().text(), e.text());
        }
    }

    #[test]
    fn every_name_survives_escaping() {
        let names = ["<>&\"'", "a\nb\tc\rd", "😀 emoji — ünïcode", "&amp;", "&#0;", " spaces ", ""];
        for name in names {
            let mut out = String::new();
            Element::new("l").with("name", name).with_text(name).write(&mut out, Some(0));
            let back = parse_str(&out).unwrap();
            assert_eq!(back.attr("name"), Some(name), "{out}");
            if !name.trim().is_empty() {
                assert_eq!(back.text(), name, "{out}");
            }
        }
        assert_eq!(escape_attr("a\u{0}b\u{1b}"), "a\u{fffd}b\u{fffd}");
        assert_eq!(escape_html("'"), "&#39;");
    }

    #[test]
    fn entities_and_references_are_safe() {
        let bomb = "<!DOCTYPE a [<!ENTITY x \"yyyyyyyy\"><!ENTITY y \"&x;&x;\">]><a>&y;</a>";
        assert!(parse_str(bomb).is_err(), "a declared entity is not expanded");
        assert!(parse_str("<!DOCTYPE a [<!ENTITY x SYSTEM \"file:///etc/passwd\">]><a>&x;</a>").is_err());
        assert!(parse_str("<a>&#xD800;</a>").is_err());
        assert_eq!(parse_str("<a n=\"R&D & more\"/>").unwrap().attr("n"), Some("R&D & more"));
    }

    #[test]
    fn damaged_and_extreme_documents_give_errors() {
        let src = "<image w=\"1\"><stack><layer name=\"é\" src='a'/></stack><!-- c --></image>";
        for n in 0..src.len() {
            if src.is_char_boundary(n) {
                assert!(parse_str(&src[..n]).is_err(), "prefix of {n} bytes");
            }
            let mut b = src.as_bytes().to_vec();
            b[n] ^= 0x15;
            let _ = parse(&b);
        }
        for bad in ["", "text", "<a></b>", "<a><b></a></b>", "<a/><b/>", "</a>", "<a b/>", "<a b=c/>", "<a b='1' b='2'/>", "< a/>"] {
            assert!(parse_str(bad).is_err(), "{bad}");
        }
        assert!(parse_str(&"<a>".repeat(100_000)).is_err());
        let wide = format!("<a>{}</a>", "<b/>".repeat(MAX_NODES + 1));
        assert!(parse_str(&wide).is_err());
        let utf16: Vec<u8> = [0xff, 0xfe].into_iter().chain("<a b='ü'/>".encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
        assert_eq!(parse(&utf16).unwrap().attr("b"), Some("ü"));
    }
}
