//! Programs of version 4: statements `name = expression` with `;` between them. The translation
//! gives a program in the new language, so one compiler and one machine are sufficient.

use super::diag::{Diagnostic, Report, Span, similar};

pub enum Kind {
    /// The text is not a program of version 4.
    New,
    /// The program in the new language.
    Old(String),
    Wrong(Vec<Diagnostic>),
}

const NAMES: [&str; 7] = ["r", "g", "b", "a", "x", "y", "luma"];
/// The functions and the number of their arguments.
const FUNCTIONS: [(&str, usize); 8] =
    [("sin", 1), ("cos", 1), ("abs", 1), ("sqrt", 1), ("min", 2), ("max", 2), ("clamp", 3), ("pow", 2)];
const MAX_DEPTH: usize = 40;

const START: &str = "float divide(float a, float b) { return abs(b) < 1.0e-6 ? 0.0 : a / b; }
vec4 main() {
    vec4 c = src(coord);
    float v0 = c.r;
    float v1 = c.g;
    float v2 = c.b;
    float v3 = c.a;
    float v4 = (coord.x - 0.5) / size.x;
    float v5 = (coord.y - 0.5) / size.y;
    float v6 = 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
";

#[derive(Clone, Copy, PartialEq)]
enum Token<'s> {
    Name(&'s str),
    Number(&'s str),
    Sign(char),
}

struct Parser<'s, 'r> {
    tokens: Vec<(Token<'s>, Span)>,
    at: usize,
    end: Span,
    names: &'r [String],
    report: &'r mut Report<'s>,
}

/// Splits a text into tokens. `None` if it has a character that version 4 does not use.
fn tokens(source: &str) -> Option<Vec<(Token<'_>, Span)>> {
    let mut out = Vec::new();
    let mut chars = source.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        if c.is_whitespace() {
            continue;
        }
        let mut run = |test: fn(char) -> bool| {
            let mut end = start + c.len_utf8();
            while let Some((i, _)) = chars.next_if(|(_, c)| test(*c)) {
                end = i + source[i..].chars().next().map_or(1, char::len_utf8);
            }
            end
        };
        let (token, end) = if c.is_alphabetic() || c == '_' {
            let end = run(|c| c.is_alphanumeric() || c == '_');
            (Token::Name(&source[start..end]), end)
        } else if c.is_ascii_digit() || c == '.' {
            let end = run(|c| c.is_ascii_digit() || c == '.');
            (Token::Number(&source[start..end]), end)
        } else if "+-*/(),=;".contains(c) {
            (Token::Sign(c), start + 1)
        } else {
            return None;
        };
        out.push((token, Span::new(start, end)));
    }
    // `color.rgb`, `2x` and comments belong to the new language.
    let foreign = out.windows(2).any(|w| {
        let touch = w[0].1.end == w[1].1.start;
        match (w[0].0, w[1].0) {
            (Token::Name(_), Token::Number(n)) => touch && n.starts_with('.'),
            (Token::Number(_), Token::Name(_)) => touch,
            (Token::Sign('/'), Token::Sign('/' | '*')) => touch,
            _ => false,
        }
    });
    (!foreign).then_some(out)
}

pub fn translate(source: &str) -> Kind {
    let Some(list) = tokens(source) else { return Kind::New };
    let statements: Vec<&[(Token, Span)]> = list.split(|t| t.0 == Token::Sign(';')).filter(|s| !s.is_empty()).collect();
    if statements.is_empty() {
        return Kind::New;
    }
    // Each statement must be `name = …`, and the program must set a value of version 4.
    let mut assigned = Vec::new();
    for s in &statements {
        match s {
            [(Token::Name(n), _), (Token::Sign('='), _), rest @ ..] if !rest.iter().any(|t| t.0 == Token::Sign('=')) => {
                assigned.push(n.to_lowercase());
            }
            _ => return Kind::New,
        }
    }
    if assigned.iter().any(|n| n == "color") || !assigned.iter().any(|n| NAMES.contains(&n.as_str())) {
        return Kind::New;
    }
    let mut names: Vec<String> = NAMES.iter().map(|n| n.to_string()).collect();
    for n in &assigned {
        if !names.contains(n) {
            names.push(n.clone());
        }
    }
    let mut report = Report::new(source);
    let mut text = String::from(START);
    // A variable of the program has the value 0 until its first assignment.
    for i in NAMES.len()..names.len() {
        text += &format!("    float v{i} = 0.0;\n");
    }
    for (s, name) in statements.iter().zip(&assigned) {
        let end = s.last().map_or(Span::default(), |t| Span::new(t.1.end, t.1.end));
        let mut p = Parser { tokens: s[2..].to_vec(), at: 0, end, names: &names, report: &mut report };
        if let Some(value) = p.sum(0) {
            match p.peek() {
                Some((_, span)) => p.report.error("syntax", span, "An operator is missing here.", "Write `;` between two statements."),
                None => {
                    let i = names.iter().position(|n| n == name).unwrap_or(0);
                    text += &format!("    v{i} = {value};\n");
                }
            }
        }
    }
    if report.has_errors() {
        return Kind::Wrong(report.finish());
    }
    text += "    return vec4(v0, v1, v2, v3);\n}\n";
    Kind::Old(text)
}

impl<'s> Parser<'s, '_> {
    fn peek(&self) -> Option<(Token<'s>, Span)> {
        self.tokens.get(self.at).copied()
    }

    fn sign(&mut self, signs: &str) -> Option<char> {
        match self.peek() {
            Some((Token::Sign(c), _)) if signs.contains(c) => {
                self.at += 1;
                Some(c)
            }
            _ => None,
        }
    }

    fn sum(&mut self, depth: usize) -> Option<String> {
        let mut left = self.product(depth)?;
        while let Some(op) = self.sign("+-") {
            left = format!("({left} {op} {})", self.product(depth)?);
        }
        Some(left)
    }

    fn product(&mut self, depth: usize) -> Option<String> {
        let mut left = self.atom(depth)?;
        while let Some(op) = self.sign("*/") {
            let right = self.atom(depth)?;
            left = if op == '*' { format!("({left} * {right})") } else { format!("divide({left}, {right})") };
        }
        Some(left)
    }

    fn close(&mut self, open: Span) -> Option<()> {
        if self.sign(")").is_some() {
            return Some(());
        }
        let at = self.peek().map_or(self.end, |t| t.1);
        self.report.error("syntax", at.to(open), "The sign `)` is missing.", "Each `(` needs a `)`.");
        None
    }

    fn atom(&mut self, depth: usize) -> Option<String> {
        let Some((token, span)) = self.peek() else {
            self.report.error("syntax", self.end, "A value is missing here.", "Write a number or a name, for example `r = 1 - r`.");
            return None;
        };
        self.at += 1;
        if depth > MAX_DEPTH {
            self.report.error("too-complex", span, "The expression has too many levels.", "Use a variable for a part of it.");
            return None;
        }
        match token {
            Token::Number(n) => match n.parse::<f32>() {
                Ok(v) if v.is_finite() => Some(format!("{v:?}")),
                _ => {
                    self.report.error("number", span, format!("`{n}` is not a number."), "Write a number such as 0.5.");
                    None
                }
            },
            Token::Sign('-') => Some(format!("(0.0 - {})", self.atom(depth + 1)?)),
            Token::Sign('(') => {
                let inner = self.sum(depth + 1)?;
                self.close(span)?;
                Some(inner)
            }
            Token::Sign(c) => {
                self.report.error("syntax", span, format!("The sign `{c}` cannot be here."), "A number or a name is necessary.");
                None
            }
            Token::Name(n) => {
                let name = n.to_lowercase();
                if self.sign("(").is_some() {
                    return self.call(&name, span, depth);
                }
                if let Some(i) = self.names.iter().position(|v| *v == name) {
                    return Some(format!("v{i}"));
                }
                let hint = match similar(&name, self.names.iter().map(String::as_str)) {
                    Some(s) => format!("Did you mean `{s}`?"),
                    None => format!("The names are {}.", NAMES.join(", ")),
                };
                self.report.error("unknown-name", span, format!("The name `{n}` is not known."), hint);
                None
            }
        }
    }

    fn call(&mut self, name: &str, span: Span, depth: usize) -> Option<String> {
        let mut args = Vec::new();
        if self.sign(")").is_none() {
            loop {
                args.push(self.sum(depth + 1)?);
                if self.sign(",").is_none() {
                    break;
                }
            }
            self.close(span)?;
        }
        let Some((f, count)) = FUNCTIONS.iter().find(|f| f.0 == name) else {
            let hint = match similar(name, FUNCTIONS.iter().map(|f| f.0)) {
                Some(s) => format!("Did you mean `{s}`?"),
                None => format!("The functions are {}.", FUNCTIONS.map(|f| f.0).join(", ")),
            };
            self.report.error("unknown-function", span, format!("The function `{name}` is not known."), hint);
            return None;
        };
        // Version 4 uses 0 for an argument that is missing and ignores the others.
        args.resize(*count, "0.0".into());
        if *f == "sqrt" || *f == "pow" {
            args[0] = format!("max({}, 0.0)", args[0]);
        }
        Some(format!("{f}({})", args.join(", ")))
    }
}
