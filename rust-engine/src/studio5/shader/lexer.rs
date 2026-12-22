//! Splits a shader text into tokens. The editor uses the same tokens for its colors.

use super::diag::{Report, Span};

/// The largest shader text in bytes.
pub const MAX_SOURCE: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tok<'s> {
    /// A name or a keyword.
    Name(&'s str),
    Int(i32),
    Float(f32),
    /// The text between the quotation marks, with its escape sequences.
    Str(&'s str),
    /// `#rrggbb` or `#rrggbbaa`.
    Color([u8; 4]),
    /// An operator or a punctuation mark.
    Sym(&'static str),
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Token<'s> {
    pub tok: Tok<'s>,
    pub span: Span,
}

/// Longer symbols come first, so the first match is the correct one.
const SYMBOLS: &[&str] = &[
    "<<=", ">>=", "==", "!=", "<=", ">=", "&&", "||", "^^", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "<<", ">>", "+", "-", "*",
    "/", "%", "<", ">", "=", "!", "~", "&", "|", "^", "?", ":", ";", ",", ".", "(", ")", "[", "]", "{", "}",
];

pub fn is_name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

pub fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The tokens and the comments of a text. The last token is always `End`.
pub fn tokenize<'s>(src: &'s str, report: &mut Report) -> (Vec<Token<'s>>, Vec<Span>) {
    let mut out = Vec::new();
    let mut comments = Vec::new();
    let mut pos = 0;
    while let Some(c) = src[pos..].chars().next() {
        let start = pos;
        let rest = &src[start..];
        let run = |f: fn(char) -> bool| rest.find(|c| !f(c)).unwrap_or(rest.len());
        if c.is_whitespace() {
            pos += c.len_utf8();
        } else if rest.starts_with("//") {
            pos += rest.find('\n').unwrap_or(rest.len());
            comments.push(Span::new(start, pos));
        } else if rest.starts_with("/*") {
            match rest[2..].find("*/") {
                Some(n) => pos += n + 4,
                None => {
                    report.error("open-comment", Span::new(start, start + 2), "This comment has no end.", "Add `*/`.");
                    pos = src.len();
                }
            }
            comments.push(Span::new(start, pos));
        } else if is_name_start(c) {
            pos += run(is_name_char);
            out.push(Token { tok: Tok::Name(&src[start..pos]), span: Span::new(start, pos) });
        } else if c.is_ascii_digit() || (c == '.' && rest[1..].starts_with(|d: char| d.is_ascii_digit())) {
            let (tok, len) = number(rest, start, report);
            pos += len;
            out.push(Token { tok, span: Span::new(start, pos) });
        } else if c == '"' {
            let mut escaped = false;
            let end = rest[1..].find(|c| {
                let stop = c == '\n' || (c == '"' && !escaped);
                escaped = c == '\\' && !escaped;
                stop
            });
            let len = end.unwrap_or(rest.len() - 1);
            let closed = rest[1 + len..].starts_with('"');
            pos += 1 + len + closed as usize;
            if !closed {
                report.error("open-text", Span::new(start, start + 1), "This text has no end.", "Add a quotation mark.");
            }
            out.push(Token { tok: Tok::Str(&rest[1..1 + len]), span: Span::new(start, pos) });
        } else if c == '#' {
            let len = 1 + rest[1..].find(|c| !is_name_char(c)).unwrap_or(rest.len() - 1);
            pos += len;
            let span = Span::new(start, pos);
            let tok = match color(&rest[1..len]) {
                Some(c) => Tok::Color(c),
                None => {
                    let directive =
                        matches!(&rest[1..len], "version" | "define" | "ifdef" | "ifndef" | "endif" | "extension" | "include" | "if" | "else");
                    if directive {
                        report.error("no-preprocessor", span, "This language has no preprocessor.", "Use `const` for a fixed value.");
                    } else {
                        report.error("bad-color", span, "This is not a color.", "Write a color as `#rrggbb` or `#rrggbbaa`.");
                    }
                    Tok::Color([0, 0, 0, 255])
                }
            };
            out.push(Token { tok, span });
        } else if let Some(sym) = SYMBOLS.iter().find(|s| rest.starts_with(**s)) {
            pos += sym.len();
            out.push(Token { tok: Tok::Sym(sym), span: Span::new(start, pos) });
        } else {
            pos += rest.find(|c: char| c.is_ascii() || c.is_whitespace()).unwrap_or(rest.len()).max(c.len_utf8());
            let span = Span::new(start, pos);
            let text: String = src[start..pos].chars().take(20).collect();
            report.error(
                "bad-character",
                span,
                format!("The language does not use the character `{}`.", text.escape_debug()),
                "A name has only the letters a to z, digits and `_`.",
            );
        }
    }
    out.push(Token { tok: Tok::End, span: Span::new(src.len(), src.len()) });
    (out, comments)
}

/// Reads a number. Returns the token and its length in bytes.
fn number<'s>(rest: &str, start: usize, report: &mut Report) -> (Tok<'s>, usize) {
    let b = rest.as_bytes();
    let digits = |mut i: usize| {
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        i
    };
    let mut error = |len: usize, message: String, hint: &str| report.error("bad-number", Span::new(start, start + len), message, hint);
    if rest.starts_with("0x") || rest.starts_with("0X") {
        let len = 2 + rest[2..].find(|c| !is_name_char(c)).unwrap_or(rest.len() - 2);
        return match u32::from_str_radix(&rest[2..len], 16) {
            Ok(v) => (Tok::Int(v as i32), len),
            Err(_) => {
                error(len, format!("`{}` is not a valid number.", &rest[..len]), "A hexadecimal number has 1 to 8 digits.");
                (Tok::Int(0), len)
            }
        };
    }
    let mut end = digits(0);
    let mut float = false;
    if b.get(end) == Some(&b'.') {
        float = true;
        end = digits(end + 1);
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let sign = matches!(b.get(end + 1), Some(b'+' | b'-')) as usize;
        let stop = digits(end + 1 + sign);
        if stop > end + 1 + sign {
            float = true;
            end = stop;
        }
    }
    let text = &rest[..end];
    if matches!(b.get(end), Some(b'f' | b'F')) {
        float = true;
        end += 1;
    }
    let tail = rest[end..].find(|c| !is_name_char(c)).unwrap_or(rest.len() - end);
    if tail > 0 {
        let len = end + tail;
        error(len, format!("`{}` is not a valid number.", &rest[..len]), "Use `*` to multiply, for example `2.0 * x`.");
        return (if float { Tok::Float(0.0) } else { Tok::Int(0) }, len);
    }
    if float {
        let v = text.parse::<f32>().unwrap_or(f32::INFINITY);
        if v.is_finite() {
            return (Tok::Float(v), end);
        }
        error(end, format!("`{text}` is too large."), "The largest number is 3.4e38.");
        return (Tok::Float(0.0), end);
    }
    match text.parse::<i32>() {
        Ok(v) => (Tok::Int(v), end),
        Err(_) => {
            error(end, format!("`{text}` is too large for an `int`."), "Write a decimal point to get a `float`.");
            (Tok::Int(0), end)
        }
    }
}

fn color(hex: &str) -> Option<[u8; 4]> {
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some(if hex.len() == 6 { ((v << 8) | 0xff).to_be_bytes() } else { v.to_be_bytes() })
}

/// The value of a text token after its escape sequences.
pub fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some(c) => out.push(c),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(src: &str) -> (Vec<Tok<'_>>, usize) {
        let mut r = Report::new(src);
        let (t, _) = tokenize(src, &mut r);
        let mut v: Vec<Tok> = t.into_iter().map(|t| t.tok).collect();
        assert_eq!(v.pop(), Some(Tok::End));
        (v, r.finish().len())
    }

    #[test]
    fn numbers_colors_and_symbols() {
        use Tok::*;
        assert_eq!(
            toks("1 1.5 .5 2. 1e3 1.5e-2f 0xFF 7f").0,
            [Int(1), Float(1.5), Float(0.5), Float(2.0), Float(1000.0), Float(0.015), Int(255), Float(7.0)]
        );
        assert_eq!(toks("#336699 #33669980").0, [Color([0x33, 0x66, 0x99, 255]), Color([0x33, 0x66, 0x99, 0x80])]);
        assert_eq!(toks("a<<=b++ +c&&d").0, [Name("a"), Sym("<<="), Name("b"), Sym("++"), Sym("+"), Name("c"), Sym("&&"), Name("d")]);
        assert_eq!(toks("a.x 1.x").1, 1, "1.x is not a number");
        assert_eq!(toks("0xffffffff").0, [Int(-1)]);
    }

    #[test]
    fn wrong_text_gives_messages_and_the_other_tokens() {
        for (src, n) in [
            ("2x", 1),
            ("99999999999", 1),
            ("1e99", 1),
            ("0x", 1),
            ("0x123456789", 1),
            ("#12", 1),
            ("#version", 1),
            ("ü a é", 2),
            ("\"abc", 1),
            ("/* x", 1),
            ("a // ü\nb /* é */ c", 0),
        ] {
            assert_eq!(toks(src).1, n, "{src}");
        }
        assert_eq!(toks("ü a").0, [Tok::Name("a")]);
        assert_eq!(toks("1ü").0, [Tok::Int(1)]);
    }

    #[test]
    fn texts_have_escape_sequences() {
        assert_eq!(toks(r#""a \"b\" ü" x"#).0, [Tok::Str(r#"a \"b\" ü"#), Tok::Name("x")]);
        assert_eq!(unescape(r#"a \"b\" \\ \n"#), "a \"b\" \\ \n");
        assert_eq!(toks("\"\\\\\" y").0, [Tok::Str("\\\\"), Tok::Name("y")]);
        assert_eq!(toks("\"a\nb").1, 1, "a text ends at the end of the line");
    }
}
