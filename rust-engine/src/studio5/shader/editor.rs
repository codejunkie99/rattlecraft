//! Functions for a text editor: colors, completion, and a preview at reduced size.

use super::builtins::{Class, DOCS, doc};
use super::diag::Report;
use super::image::FloatImage;
use super::lexer::{Tok, is_name_char, tokenize};
use super::parser::{KEYWORDS, TYPES, type_named};
use super::render::{Compiled, compile, from_surface, to_surface};
use super::run::{RunRequest, run_shader, target};
use crate::rt_core::raster::Surface;
use crate::session::StudioSession;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenClass {
    Comment,
    Keyword,
    Type,
    Function,
    /// A value from outside or a constant, for example `coord` or `PI`.
    Input,
    Parameter,
    Name,
    Number,
    Text,
    Color,
    Operator,
}

/// A range of bytes in the text with its class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub start: usize,
    pub end: usize,
    pub class: TokenClass,
}

/// The tokens for the syntax colors, in the order of the text. It also works for a text with
/// errors. Text without a token has no class.
pub fn highlight(source: &str) -> Vec<Token> {
    let mut report = Report::new("");
    let (tokens, comments) = tokenize(source, &mut report);
    let params: Vec<&str> = tokens
        .windows(3)
        .filter_map(|w| match (w[0].tok, w[2].tok) {
            (Tok::Name("param"), Tok::Name(n)) => Some(n),
            _ => None,
        })
        .collect();
    let mut out: Vec<Token> = comments.iter().map(|s| Token { start: s.start, end: s.end, class: TokenClass::Comment }).collect();
    for (i, t) in tokens.iter().enumerate() {
        let class = match t.tok {
            Tok::End => continue,
            Tok::Int(_) | Tok::Float(_) => TokenClass::Number,
            Tok::Str(_) => TokenClass::Text,
            Tok::Color(_) => TokenClass::Color,
            Tok::Sym(_) => TokenClass::Operator,
            Tok::Name(n) if KEYWORDS.contains(&n) => TokenClass::Keyword,
            Tok::Name(n) if type_named(n).is_some() => TokenClass::Type,
            Tok::Name(n) if params.contains(&n) => TokenClass::Parameter,
            Tok::Name(_) if matches!(tokens.get(i + 1).map(|t| t.tok), Some(Tok::Sym("("))) => TokenClass::Function,
            Tok::Name(n) => match doc(n).map(|d| &d.class) {
                Some(Class::Function) | None => TokenClass::Name,
                Some(_) => TokenClass::Input,
            },
        };
        out.push(Token { start: t.span.start, end: t.span.end, class });
    }
    out.sort_by_key(|t| t.start);
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub text: String,
    /// The type, or the arguments and the result.
    pub form: String,
    pub help: String,
}

/// The names that can complete the word before the byte position `at`, in alphabetic order.
pub fn completions(source: &str, at: usize) -> Vec<Completion> {
    let mut at = at.min(source.len());
    while !source.is_char_boundary(at) {
        at -= 1;
    }
    let before = &source[..at];
    let start = before.char_indices().rev().take_while(|(_, c)| is_name_char(*c)).last().map_or(at, |(i, _)| i);
    let word = before[start..].to_lowercase();
    // A comment, or the channels after a dot, have no completion.
    let line = before.rfind('\n').map_or(0, |i| i + 1);
    if before[line..].contains("//") || before[..start].ends_with('.') || word.starts_with(|c: char| c.is_ascii_digit()) {
        return Vec::new();
    }
    let mut out: Vec<Completion> = Vec::new();
    let mut add = |text: &str, form: &str, help: &str| {
        if text.to_lowercase().starts_with(&word) && !out.iter().any(|c| c.text == text) {
            out.push(Completion { text: text.into(), form: form.into(), help: help.into() });
        }
    };
    for d in DOCS {
        add(d.name, d.form, d.text);
    }
    KEYWORDS.iter().for_each(|k| add(k, "keyword", ""));
    TYPES.iter().for_each(|t| add(t.0, "type", ""));
    let mut report = Report::new("");
    let (tokens, _) = tokenize(source, &mut report);
    for t in &tokens {
        // The word that the user writes now is not a suggestion.
        if let Tok::Name(n) = t.tok {
            if t.span.end != at {
                add(n, "", "");
            }
        }
    }
    out.sort_by(|a, b| a.text.to_lowercase().cmp(&b.text.to_lowercase()).then_with(|| a.text.cmp(&b.text)));
    out
}

/// The result of the shader on a small copy of the active layer. The document does not change.
/// Parameters in pixels have the same relative size as in the final result.
pub fn preview(session: &StudioSession, c: &Compiled, r: &RunRequest, max_side: u32) -> Result<Surface, String> {
    let t = target(session);
    let (w, h) = (t.surface.w, t.surface.h);
    let scale = (max_side.clamp(1, 8192) as f32 / w.max(h).max(1) as f32).min(1.0);
    let small: FloatImage = if scale < 1.0 {
        let part = |n: u32| ((n as f32 * scale).round() as u32).max(1);
        from_surface(&t.surface.resample_bilinear(part(w), part(h)))
    } else {
        from_surface(&t.surface)
    };
    Ok(to_surface(&run_shader(session, c, &small, t.offset, scale, r)?))
}

/// The preview of a text. The editor keeps the result of [`compile`] to avoid a second run of
/// the compiler for each change of a parameter.
pub fn preview_text(session: &StudioSession, source: &str, r: &RunRequest, max_side: u32) -> Result<Surface, String> {
    preview(session, &compile(source), r, max_side)
}
