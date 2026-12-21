//! A small XML reader for SVG files. It has limits, and it never reads external entities.

const MAX_BYTES: usize = 64 << 20;
const MAX_NODES: usize = 300_000;
const MAX_DEPTH: usize = 200;

#[derive(Debug, Default)]
pub struct Node {
    /// The name without a namespace prefix. Text nodes have an empty name.
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<usize>,
    pub text: String,
}

impl Node {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|a| a.0 == name).map(|a| a.1.as_str())
    }
}

/// Node 0 is the root of the document. Its children are the top elements.
pub fn parse(bytes: &[u8]) -> Result<Vec<Node>, String> {
    if bytes.len() > MAX_BYTES {
        return Err("The SVG file is larger than 64 MB".into());
    }
    let text = match bytes {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>()),
        [0xFE, 0xFF, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect::<Vec<_>>()),
        _ => String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)).into_owned(),
    };
    let mut nodes = vec![Node::default()];
    let mut stack = vec![0usize];
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let Some(start) = rest.find('<') else {
            add_text(&mut nodes, &stack, &decode(rest));
            break;
        };
        if start > 0 {
            add_text(&mut nodes, &stack, &decode(&rest[..start]));
        }
        rest = &rest[start..];
        let skip = |r: &str, end: &str| r.find(end).map(|i| i + end.len()).ok_or_else(|| "The SVG file ends inside a tag".to_string());
        if rest.starts_with("<!--") {
            rest = &rest[skip(&rest[4..], "-->")? + 4..];
        } else if let Some(r) = rest.strip_prefix("<![CDATA[") {
            let end = r.find("]]>").ok_or("The SVG file ends inside a text block")?;
            add_text(&mut nodes, &stack, &r[..end]);
            rest = &r[end + 3..];
        } else if rest.starts_with("<?") {
            rest = &rest[skip(rest, "?>")?..];
        } else if rest.starts_with("<!") {
            // A document type can have an internal part in brackets. Entities in it are ignored.
            let close = rest.find('>').ok_or("The SVG file ends inside a tag")?;
            rest = match rest.find('[').filter(|&b| b < close) {
                Some(_) => &rest[skip(rest, "]>").or_else(|_| skip(rest, "]").and_then(|a| skip(&rest[a..], ">").map(|b| a + b)))?..],
                None => &rest[close + 1..],
            };
        } else if let Some(r) = rest.strip_prefix("</") {
            let end = r.find('>').ok_or("The SVG file ends inside a tag")?;
            let name = local(r[..end].trim());
            if stack.len() < 2 || nodes[*stack.last().unwrap_or(&0)].name != name {
                return Err(format!("The SVG file closes `{}` at the wrong place", name.chars().take(40).collect::<String>()));
            }
            stack.pop();
            rest = &r[end + 1..];
        } else {
            let (node, open, used) = element(&rest[1..])?;
            rest = &rest[1 + used..];
            if nodes.len() >= MAX_NODES {
                return Err(format!("The SVG file has more than {MAX_NODES} elements"));
            }
            let id = nodes.len();
            nodes.push(node);
            if let Some(&p) = stack.last() {
                nodes[p].children.push(id);
            }
            if open {
                stack.push(id);
                if stack.len() > MAX_DEPTH {
                    return Err(format!("The SVG file has more than {MAX_DEPTH} levels"));
                }
            }
        }
    }
    if stack.len() != 1 {
        return Err("The SVG file ends before its last element is closed".into());
    }
    Ok(nodes)
}

fn add_text(nodes: &mut Vec<Node>, stack: &[usize], text: &str) {
    if let Some(&p) = stack.last() {
        if p != 0 && !text.is_empty() && nodes.len() < MAX_NODES {
            nodes.push(Node { text: text.into(), ..Default::default() });
            let id = nodes.len() - 1;
            nodes[p].children.push(id);
        }
    }
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// Reads a start tag. Returns the node, whether it is open, and the length of the text.
fn element(s: &str) -> Result<(Node, bool, usize), String> {
    let ends = "The SVG file ends inside a tag";
    let name_end = s.find(|c: char| c.is_whitespace() || c == '>' || c == '/').ok_or(ends)?;
    if name_end == 0 {
        return Err("The SVG file has a tag without a name".into());
    }
    let mut node = Node { name: local(&s[..name_end]).to_string(), ..Default::default() };
    let mut i = name_end;
    loop {
        i += s[i..].len() - s[i..].trim_start().len();
        let r = &s[i..];
        if r.starts_with('>') {
            return Ok((node, true, i + 1));
        }
        if r.starts_with("/>") {
            return Ok((node, false, i + 2));
        }
        let eq = r.find('=').ok_or(ends)?;
        let name = r[..eq].trim();
        if name.is_empty() || name.contains(|c: char| c.is_whitespace() || "<>\"'/".contains(c)) {
            return Err("The SVG file has an attribute that is not valid".into());
        }
        let v = r[eq + 1..].trim_start();
        let quote = v.chars().next().filter(|c| *c == '"' || *c == '\'').ok_or("The SVG file has an attribute without quotes")?;
        let end = v[1..].find(quote).ok_or(ends)?;
        let name = if name.starts_with("xmlns") { name } else { local(name) };
        if node.attrs.iter().all(|a| a.0 != name) {
            node.attrs.push((name.into(), decode(&v[1..1 + end])));
        }
        i = s.len() - v.len() + end + 2;
    }
}

/// Replaces the five standard entities and character numbers.
fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.into();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        let c = end.and_then(|e| match &rest[1..e] {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            n => {
                let n = n.strip_prefix('#')?;
                let v = match n.strip_prefix(['x', 'X']) {
                    Some(h) => u32::from_str_radix(h, 16).ok()?,
                    None => n.parse().ok()?,
                };
                char::from_u32(v)
            }
        });
        match (c, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Text that is valid in an attribute and in an element. Characters that XML does not allow
/// disappear.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\t' | '\n' | '\r' => out.push(' '),
            c if (c as u32) < 32 || matches!(c as u32, 0xFFFE | 0xFFFF) => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_elements_text_and_entities() {
        let t = "<?xml version='1.0'?><!DOCTYPE svg [<!ENTITY x SYSTEM 'file:///etc/passwd'>]><!-- c --><s:svg a='1' xlink:href=\"#&lt;&#65;&#x42;&x;\"><t>é &amp; <![CDATA[<b>]]></t><u/></s:svg>";
        let n = parse(text(t)).unwrap();
        let svg = &n[n[0].children[0]];
        assert_eq!((svg.name.as_str(), svg.attr("a"), svg.attr("href")), ("svg", Some("1"), Some("#<AB&x;")));
        assert_eq!(svg.children.len(), 2);
        let words: String = n[svg.children[0]].children.iter().map(|&i| n[i].text.as_str()).collect();
        assert_eq!(words, "é & <b>");
    }

    fn text(s: &str) -> &[u8] {
        s.as_bytes()
    }

    #[test]
    fn damaged_files_give_errors_and_no_panic() {
        let t = "<?xml version='1.0'?><!DOCTYPE svg [<!ENTITY a 'b'>]><svg a='é'><!-- x --><g><path d=\"M0 0\"/>t&amp;<![CDATA[q]]></g></svg>";
        for i in 0..t.len() {
            let _ = parse(&t.as_bytes()[..i]);
            let mut b = t.as_bytes().to_vec();
            b[i] ^= 0x15;
            let _ = parse(&b);
        }
        for bad in ["<svg>", "<svg></g>", "<svg a=1/>", "<svg a='", "< >", "</a>", "<svg a='1' b></svg>"] {
            assert!(parse(bad.as_bytes()).is_err(), "{bad}");
        }
        let deep = "<g>".repeat(5000);
        assert!(parse(deep.as_bytes()).unwrap_err().contains("levels"));
        assert_eq!(escape("a<b>&\"'\u{1}é"), "a&lt;b&gt;&amp;&quot;&#39;é");
    }
}
