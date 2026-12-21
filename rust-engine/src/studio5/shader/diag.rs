//! Errors and warnings of the shader compiler, with the position in the source text.

use serde_json::{Value, json};

/// A range of bytes in the source text. Both ends are on character boundaries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// The smallest range that contains both ranges.
    pub fn to(self, other: Span) -> Span {
        Span { start: self.start.min(other.start), end: self.end.max(other.end) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// One message of the compiler. Lines and columns start at 1. A column counts characters,
/// not bytes, because a text editor shows characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    /// A stable name of the problem, for example `unknown-name`.
    pub code: &'static str,
    pub message: String,
    /// A possible solution. Empty if there is none.
    pub hint: String,
    pub span: Span,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
}

impl Diagnostic {
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }

    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "severity": if self.is_error() { "error" } else { "warning" },
            "code": self.code,
            "message": self.message,
            "line": self.line,
            "column": self.column,
            "endLine": self.end_line,
            "endColumn": self.end_column,
            "start": self.span.start,
            "end": self.span.end,
        });
        if !self.hint.is_empty() {
            v["hint"] = json!(self.hint);
        }
        v
    }
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Line {}, column {}: {}", self.line, self.column, self.message)?;
        if !self.hint.is_empty() {
            write!(f, " {}", self.hint)?;
        }
        Ok(())
    }
}

/// Collects the messages of one compiler run.
pub struct Report<'s> {
    source: &'s str,
    line_starts: Vec<usize>,
    list: Vec<Diagnostic>,
    errors: usize,
}

/// More messages than this do not help the author of a shader.
pub const MAX_DIAGNOSTICS: usize = 100;

impl<'s> Report<'s> {
    pub fn new(source: &'s str) -> Self {
        let line_starts = std::iter::once(0).chain(source.match_indices('\n').map(|(i, _)| i + 1)).collect();
        Self { source, line_starts, list: Vec::new(), errors: 0 }
    }

    pub fn has_errors(&self) -> bool {
        self.errors > 0
    }

    /// The line and the column of a byte position.
    fn locate(&self, at: usize) -> (usize, usize) {
        let line = self.line_starts.partition_point(|&s| s <= at).max(1);
        let start = self.line_starts[line - 1];
        let text = self.source.get(start..at).unwrap_or("");
        (line, text.chars().count() + 1)
    }

    fn add(&mut self, severity: Severity, code: &'static str, span: Span, message: String, hint: String) {
        // The same place can fail two times, for example in a function that is expanded twice.
        if self.list.len() >= MAX_DIAGNOSTICS || self.list.iter().any(|d| d.span == span && d.message == message) {
            return;
        }
        let ((line, column), (end_line, end_column)) = (self.locate(span.start), self.locate(span.end));
        self.list.push(Diagnostic { severity, code, message, hint, span, line, column, end_line, end_column });
    }

    pub fn error(&mut self, code: &'static str, span: Span, message: impl Into<String>, hint: impl Into<String>) {
        self.errors += 1;
        self.add(Severity::Error, code, span, message.into(), hint.into());
    }

    pub fn warn(&mut self, code: &'static str, span: Span, message: impl Into<String>, hint: impl Into<String>) {
        self.add(Severity::Warning, code, span, message.into(), hint.into());
    }

    /// The messages in the order of the source text.
    pub fn finish(mut self) -> Vec<Diagnostic> {
        self.list.sort_by_key(|d| (d.span.start, d.span.end));
        self.list
    }
}

/// Joins the errors to one text for a command that failed.
pub fn error_text(list: &[Diagnostic]) -> String {
    let errors: Vec<&Diagnostic> = list.iter().filter(|d| d.is_error()).collect();
    let mut text: Vec<String> = errors.iter().take(5).map(|d| d.to_string()).collect();
    if errors.len() > 5 {
        text.push(format!("({} more errors)", errors.len() - 5));
    }
    text.join("\n")
}

/// The most similar name in `candidates`, for the hint of an unknown name.
pub fn similar<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let target: Vec<char> = name.chars().take(40).flat_map(char::to_lowercase).collect();
    let limit = match target.len() {
        0..=2 => 1,
        3..=5 => 2,
        _ => 3,
    };
    candidates
        .into_iter()
        .filter(|c| *c != name)
        .map(|c| (distance(&target, &c.chars().flat_map(char::to_lowercase).collect::<Vec<_>>()), c))
        .filter(|(d, c)| *d <= limit && *d < c.chars().count())
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

/// The number of single-character changes from `a` to `b`. An exchange of two neighbours counts
/// as one change, because it is a frequent typing error.
fn distance(a: &[char], b: &[char]) -> usize {
    if a.len().abs_diff(b.len()) > 3 {
        return usize::MAX;
    }
    let mut older = vec![0; b.len() + 1];
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = (a[i - 1] != b[j - 1]) as usize;
            cur[j] = (prev[j - 1] + cost).min(prev[j] + 1).min(cur[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                cur[j] = cur[j].min(older[j - 2] + 1);
            }
        }
        older = std::mem::replace(&mut prev, cur);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_count_lines_and_characters() {
        let src = "abc\nhöhe x\r\n\nz";
        let mut r = Report::new(src);
        let x = src.find('x').unwrap();
        r.error("e", Span::new(x, x + 1), "m", "Do this.");
        let z = src.len() - 1;
        r.warn("w", Span::new(z, z + 1), "w", "");
        r.error("e", Span::new(x, x + 1), "m", "Do this.");
        assert!(r.has_errors());
        let list = r.finish();
        assert_eq!(list.len(), 2, "the same message appears once");
        assert_eq!((list[0].line, list[0].column, list[0].end_column), (2, 6, 7));
        assert_eq!((list[1].line, list[1].column), (4, 1));
        assert_eq!(list[0].to_string(), "Line 2, column 6: m Do this.");
        assert_eq!(list[1].to_json()["severity"], "warning");
        assert!(list[1].to_json().get("hint").is_none());
    }

    #[test]
    fn a_similar_name_is_found_but_a_different_name_is_not() {
        let names = ["length", "smoothstep", "sin", "uv"];
        assert_eq!(similar("lenght", names), Some("length"));
        assert_eq!(similar("SmoothStep", names), Some("smoothstep"));
        assert_eq!(similar("sni", names), Some("sin"));
        assert_eq!(similar("banana", names), None);
        assert_eq!(similar("ü", names), None);
        assert_eq!(similar("", names), None);
    }
}
