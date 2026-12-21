//! A small expression language for conditions, numbers and file names.
//!
//! An expression reads named values, for example `doc.width`, and returns a number, a text or
//! a truth value. It cannot change anything and cannot start anything. The parser limits the
//! length, the number of nodes and the depth, so an expression from a file is safe to run.
//!
//! [`Pattern`] is a text with expressions in braces, for example `{name}_{index:03}`. The
//! result is always one file name: a value from a document can never add a path separator.

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// The longest expression or pattern, in characters.
pub const MAX_SOURCE: usize = 4096;
/// The largest number of values and operations in one expression.
pub const MAX_NODES: usize = 512;
/// The deepest nesting of brackets, functions and choices.
pub const MAX_DEPTH: usize = 32;
/// The longest text that an expression can make, in characters.
pub const MAX_TEXT: usize = 8192;
/// The longest file name that a pattern can make, in bytes. File systems allow 255. The rest
/// is for the extension, a number for a conflict and the name of the temporary file.
pub const MAX_NAME: usize = 180;

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Num(f64),
    Text(String),
    Bool(bool),
}

impl Val {
    pub fn text(s: impl Into<String>) -> Self {
        Val::Text(s.into())
    }

    pub fn num(n: impl Into<f64>) -> Self {
        Val::Num(n.into())
    }

    fn kind(&self) -> &'static str {
        match self {
            Val::Num(_) => "a number",
            Val::Text(_) => "a text",
            Val::Bool(_) => "a truth value",
        }
    }

    /// The value as text. A whole number has no decimal point.
    pub fn show(&self) -> String {
        match self {
            Val::Num(n) => show_number(*n),
            Val::Text(t) => t.clone(),
            Val::Bool(b) => b.to_string(),
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Val::Num(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => json!(*n as i64),
            Val::Num(n) => json!(n),
            Val::Text(t) => json!(t),
            Val::Bool(b) => json!(b),
        }
    }
}

fn show_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 9.0e15 {
        format!("{}", n as i64)
    } else {
        // Six decimals are enough for a name or a message, without a tail such as 0.30000000000000004.
        let s = format!("{n:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// The names that an expression can read.
pub trait Scope {
    /// The value of a name. `None` means that the name does not exist. `Some(Err)` means that
    /// the name exists but has no value now, for example the selection of a document without one.
    fn value(&self, name: &str) -> Option<Result<Val, String>>;

    /// All names, for the message about an unknown name.
    fn names(&self) -> Vec<String>;
}

/// A scope with fixed values.
#[derive(Clone, Debug, Default)]
pub struct Values(pub BTreeMap<String, Val>);

impl Values {
    pub fn with(mut self, name: impl Into<String>, value: Val) -> Self {
        self.set(name, value);
        self
    }

    pub fn set(&mut self, name: impl Into<String>, value: Val) {
        self.0.insert(name.into(), value);
    }
}

impl Scope for Values {
    fn value(&self, name: &str) -> Option<Result<Val, String>> {
        self.0.get(name).cloned().map(Ok)
    }

    fn names(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Value(Val),
    Name(String),
    Not(Box<Node>),
    Negate(Box<Node>),
    /// A list keeps `a + b + c` flat, so the depth of the tree is the depth of the brackets.
    Chain(Box<Node>, Vec<(Op, Node)>),
    Compare(Op, Box<Node>, Box<Node>),
    Any(Vec<Node>),
    All(Vec<Node>),
    Choose(Box<Node>, Box<Node>, Box<Node>),
    Call(Function, Vec<Node>),
}

macro_rules! functions {
    ($($variant:ident $name:literal $min:literal $max:literal $help:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum Function { $($variant),+ }

        impl Function {
            fn find(name: &str) -> Option<Self> {
                match name { $($name => Some(Self::$variant),)+ _ => None }
            }

            fn name(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }

            /// The smallest and the largest number of values.
            fn arity(self) -> (usize, usize) {
                match self { $(Self::$variant => ($min, $max)),+ }
            }
        }

        /// Name and use of each function, for a help text.
        pub const FUNCTIONS: &[(&str, &str)] = &[$(($name, $help)),+];
    };
}

functions! {
    Min "min" 1 32 "min(a, b, …): the smallest number",
    Max "max" 1 32 "max(a, b, …): the largest number",
    Abs "abs" 1 1 "abs(a): the number without its sign",
    Round "round" 1 2 "round(a) or round(a, digits): the nearest number",
    Floor "floor" 1 1 "floor(a): the next lower whole number",
    Ceil "ceil" 1 1 "ceil(a): the next higher whole number",
    Sqrt "sqrt" 1 1 "sqrt(a): the square root",
    Pow "pow" 2 2 "pow(a, b): a to the power of b",
    Clamp "clamp" 3 3 "clamp(a, low, high): a inside the limits",
    If "if" 3 3 "if(test, a, b): a when the test is true, else b",
    Lower "lower" 1 1 "lower(text): small letters",
    Upper "upper" 1 1 "upper(text): capital letters",
    Trim "trim" 1 1 "trim(text): no spaces at the start and the end",
    Len "len" 1 1 "len(text): the number of characters",
    Part "part" 3 3 "part(text, start, count): characters from position start (first = 1)",
    Replace "replace" 3 3 "replace(text, old, new): all occurrences",
    Contains "contains" 2 2 "contains(text, part): true or false, ignores the letter case",
    StartsWith "startsWith" 2 2 "startsWith(text, part): true or false, ignores the letter case",
    EndsWith "endsWith" 2 2 "endsWith(text, part): true or false, ignores the letter case",
    Pad "pad" 2 2 "pad(number, digits): zeros before the number",
    Number "number" 1 1 "number(text): the text as a number",
    Text "text" 1 1 "text(value): the value as text",
    HasCommand "hasCommand" 1 1 "hasCommand(id): true when the program has this command",
}

/// An expression that is ready to run.
#[derive(Clone, Debug, PartialEq)]
pub struct Expr {
    root: Node,
}

impl Expr {
    pub fn parse(source: &str) -> Result<Self, String> {
        let mut p = Parser::new(source)?;
        let root = p.choice()?;
        match p.token {
            Token::End => Ok(Self { root }),
            _ => Err(p.unexpected("the end of the expression")),
        }
    }

    pub fn eval(&self, scope: &dyn Scope) -> Result<Val, String> {
        eval(&self.root, scope)
    }

    /// Runs the expression as a condition.
    pub fn test(&self, scope: &dyn Scope) -> Result<bool, String> {
        match self.eval(scope)? {
            Val::Bool(b) => Ok(b),
            other => Err(format!("The condition must give true or false, but it gives {}", other.kind())),
        }
    }

    pub fn number(&self, scope: &dyn Scope) -> Result<f64, String> {
        match self.eval(scope)? {
            Val::Num(n) => Ok(n),
            other => Err(format!("The expression must give a number, but it gives {}", other.kind())),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Num(f64),
    Text(String),
    Name(String),
    Sign(&'static str),
    End,
}

/// Two characters come first, so that `<=` is not `<` and `=`.
const SIGNS: &[&str] = &[
    "||", "&&", "==", "!=", "<>", "<=", ">=", "<", ">", "=", "!", "+", "-", "*", "/", "%", "(", ")", ",", "?", ":", "{", "}",
];

struct Parser<'a> {
    chars: Vec<char>,
    /// The first character after `token`.
    pos: usize,
    /// The first character of `token`.
    start: usize,
    token: Token,
    nodes: usize,
    depth: usize,
    source: &'a str,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str) -> Result<Self, String> {
        let mut p = Self::at(source, 0)?;
        p.advance()?;
        Ok(p)
    }

    fn at(source: &'a str, pos: usize) -> Result<Self, String> {
        let chars: Vec<char> = source.chars().take(MAX_SOURCE + 1).collect();
        if chars.len() > MAX_SOURCE {
            return Err(format!("The expression is longer than {MAX_SOURCE} characters"));
        }
        Ok(Self { chars, pos, start: pos, token: Token::End, nodes: 0, depth: 0, source })
    }

    fn error(&self, message: &str) -> String {
        let shown: String = self.source.chars().take(80).collect();
        format!("{message} at character {} of `{shown}`", self.start + 1)
    }

    fn unexpected(&self, expected: &str) -> String {
        let found = match &self.token {
            Token::End => "the end".to_string(),
            Token::Num(n) => format!("the number {}", show_number(*n)),
            Token::Text(t) => format!("the text '{}'", t.chars().take(20).collect::<String>()),
            Token::Name(n) => format!("`{}`", n.chars().take(40).collect::<String>()),
            Token::Sign(s) => format!("`{s}`"),
        };
        self.error(&format!("Expected {expected}, but found {found}"))
    }

    fn advance(&mut self) -> Result<(), String> {
        while self.chars.get(self.pos).is_some_and(|c| c.is_whitespace()) {
            self.pos += 1;
        }
        self.start = self.pos;
        let Some(&c) = self.chars.get(self.pos) else {
            self.token = Token::End;
            return Ok(());
        };
        if c.is_ascii_digit() || (c == '.' && self.chars.get(self.pos + 1).is_some_and(|d| d.is_ascii_digit())) {
            return self.read_number();
        }
        if c == '\'' || c == '"' {
            return self.read_text(c);
        }
        if c.is_alphabetic() || c == '_' {
            let mut end = self.pos;
            while self.chars.get(end).is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '.') {
                end += 1;
            }
            self.token = Token::Name(self.chars[self.pos..end].iter().collect());
            self.pos = end;
            return Ok(());
        }
        for sign in SIGNS {
            if sign.chars().enumerate().all(|(i, s)| self.chars.get(self.pos + i) == Some(&s)) {
                self.pos += sign.len();
                self.token = Token::Sign(sign);
                return Ok(());
            }
        }
        Err(self.error(&format!("The character `{}` has no meaning here", c.escape_default())))
    }

    fn read_number(&mut self) -> Result<(), String> {
        let mut end = self.pos;
        let mut dot = false;
        while let Some(c) = self.chars.get(end) {
            match c {
                '0'..='9' => {}
                '.' if !dot => dot = true,
                _ => break,
            }
            end += 1;
        }
        let text: String = self.chars[self.pos..end].iter().collect();
        let n: f64 = text.parse().map_err(|_| self.error("This is not a number"))?;
        if !n.is_finite() {
            return Err(self.error("The number is too large"));
        }
        if self.chars.get(end).is_some_and(|c| c.is_alphanumeric() || *c == '_' || *c == '.') {
            return Err(self.error("A name cannot start with a digit"));
        }
        self.token = Token::Num(n);
        self.pos = end;
        Ok(())
    }

    fn read_text(&mut self, quote: char) -> Result<(), String> {
        let mut out = String::new();
        let mut i = self.pos + 1;
        loop {
            match self.chars.get(i) {
                None => return Err(self.error("The text has no closing quote")),
                Some(c) if *c == quote => break,
                Some('\\') => {
                    i += 1;
                    match self.chars.get(i) {
                        Some('n') => out.push('\n'),
                        Some('t') => out.push('\t'),
                        Some(c) if matches!(c, '\\' | '\'' | '"' | '{' | '}') => out.push(*c),
                        _ => return Err(self.error("Unknown escape sequence in the text")),
                    }
                }
                Some(c) => out.push(*c),
            }
            i += 1;
        }
        self.pos = i + 1;
        self.token = Token::Text(out);
        Ok(())
    }

    fn sign(&mut self, wanted: &[&str]) -> Result<Option<&'static str>, String> {
        if let Token::Sign(s) = self.token {
            if wanted.contains(&s) {
                self.advance()?;
                return Ok(Some(s));
            }
        }
        Ok(None)
    }

    fn word(&mut self, wanted: &str) -> Result<bool, String> {
        if matches!(&self.token, Token::Name(n) if n == wanted) {
            self.advance()?;
            return Ok(true);
        }
        Ok(false)
    }

    fn expect(&mut self, sign: &'static str) -> Result<(), String> {
        if self.sign(&[sign])?.is_some() { Ok(()) } else { Err(self.unexpected(&format!("`{sign}`"))) }
    }

    fn node(&mut self, n: Node) -> Result<Node, String> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(format!("The expression has more than {MAX_NODES} parts"));
        }
        Ok(n)
    }

    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(format!("The expression has more than {MAX_DEPTH} levels of nesting"));
        }
        Ok(())
    }

    /// `test ? a : b`
    fn choice(&mut self) -> Result<Node, String> {
        self.enter()?;
        let test = self.any()?;
        let out = if self.sign(&["?"])?.is_some() {
            let a = self.choice()?;
            self.expect(":")?;
            let b = self.choice()?;
            self.node(Node::Choose(Box::new(test), Box::new(a), Box::new(b)))?
        } else {
            test
        };
        self.depth -= 1;
        Ok(out)
    }

    fn any(&mut self) -> Result<Node, String> {
        let first = self.all()?;
        let mut list = vec![first];
        while self.sign(&["||"])?.is_some() || self.word("or")? {
            list.push(self.all()?);
        }
        if list.len() == 1 { Ok(list.remove(0)) } else { self.node(Node::Any(list)) }
    }

    fn all(&mut self) -> Result<Node, String> {
        let first = self.not()?;
        let mut list = vec![first];
        while self.sign(&["&&"])?.is_some() || self.word("and")? {
            list.push(self.not()?);
        }
        if list.len() == 1 { Ok(list.remove(0)) } else { self.node(Node::All(list)) }
    }

    /// `not` binds weaker than a comparison: `not a = b` is `not (a = b)`.
    fn not(&mut self) -> Result<Node, String> {
        if self.word("not")? {
            self.enter()?;
            let inner = self.not()?;
            self.depth -= 1;
            return self.node(Node::Not(Box::new(inner)));
        }
        self.compare()
    }

    fn compare(&mut self) -> Result<Node, String> {
        let a = self.sum()?;
        const OPS: &[&str] = &["==", "=", "!=", "<>", "<", "<=", ">", ">="];
        let Some(sign) = self.sign(OPS)? else { return Ok(a) };
        let op = match sign {
            "==" | "=" => Op::Eq,
            "!=" | "<>" => Op::Ne,
            "<" => Op::Lt,
            "<=" => Op::Le,
            ">" => Op::Gt,
            _ => Op::Ge,
        };
        let b = self.sum()?;
        if matches!(self.token, Token::Sign(s) if OPS.contains(&s)) {
            return Err(self.error("Use `and` between two comparisons"));
        }
        self.node(Node::Compare(op, Box::new(a), Box::new(b)))
    }

    fn sum(&mut self) -> Result<Node, String> {
        let first = self.product()?;
        let mut rest = Vec::new();
        while let Some(sign) = self.sign(&["+", "-"])? {
            let term = self.product()?;
            rest.push((if sign == "+" { Op::Add } else { Op::Sub }, term));
        }
        Ok(if rest.is_empty() { first } else { Node::Chain(Box::new(first), rest) })
    }

    fn product(&mut self) -> Result<Node, String> {
        let first = self.unary()?;
        let mut rest = Vec::new();
        while let Some(sign) = self.sign(&["*", "/", "%"])? {
            let op = match sign {
                "*" => Op::Mul,
                "/" => Op::Div,
                _ => Op::Rem,
            };
            let factor = self.unary()?;
            rest.push((op, factor));
        }
        Ok(if rest.is_empty() { first } else { Node::Chain(Box::new(first), rest) })
    }

    fn unary(&mut self) -> Result<Node, String> {
        if let Some(sign) = self.sign(&["-", "!"])? {
            self.enter()?;
            let inner = self.unary()?;
            self.depth -= 1;
            let inner = Box::new(inner);
            return self.node(if sign == "-" { Node::Negate(inner) } else { Node::Not(inner) });
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Node, String> {
        match self.token.clone() {
            Token::Num(n) => {
                self.advance()?;
                self.node(Node::Value(Val::Num(n)))
            }
            Token::Text(t) => {
                self.advance()?;
                self.node(Node::Value(Val::Text(t)))
            }
            Token::Name(name) => {
                let at = self.error("");
                self.advance()?;
                if self.sign(&["("])?.is_some() {
                    let Some(f) = Function::find(&name) else {
                        let known: Vec<&str> = FUNCTIONS.iter().map(|f| f.0).collect();
                        return Err(format!("Unknown function `{name}`{at}. Known functions: {}", known.join(", ")));
                    };
                    return self.call(f);
                }
                match name.as_str() {
                    "true" => self.node(Node::Value(Val::Bool(true))),
                    "false" => self.node(Node::Value(Val::Bool(false))),
                    "and" | "or" | "not" => Err(format!("`{name}` needs a value{at}")),
                    _ => self.node(Node::Name(name)),
                }
            }
            Token::Sign("(") => {
                self.advance()?;
                let inner = self.choice()?;
                self.expect(")")?;
                Ok(inner)
            }
            _ => Err(self.unexpected("a value")),
        }
    }

    fn call(&mut self, f: Function) -> Result<Node, String> {
        let (min, max) = f.arity();
        let mut args = Vec::new();
        if self.sign(&[")"])?.is_none() {
            loop {
                args.push(self.choice()?);
                if self.sign(&[","])?.is_none() {
                    break;
                }
            }
            self.expect(")")?;
        }
        if args.len() < min || args.len() > max {
            let wanted = if min == max { format!("{min}") } else { format!("{min} to {max}") };
            return Err(format!("`{}` needs {wanted} values, but it has {}", f.name(), args.len()));
        }
        self.node(Node::Call(f, args))
    }
}

fn finite(n: f64) -> Result<Val, String> {
    if n.is_finite() { Ok(Val::Num(n)) } else { Err("The result is not a finite number".into()) }
}

fn limited(s: String) -> Result<Val, String> {
    // The byte length is never smaller than the number of characters, so this test is cheap.
    if s.len() > MAX_TEXT && s.chars().count() > MAX_TEXT {
        return Err(format!("The text is longer than {MAX_TEXT} characters"));
    }
    Ok(Val::Text(s))
}

fn eval(node: &Node, scope: &dyn Scope) -> Result<Val, String> {
    match node {
        Node::Value(v) => Ok(v.clone()),
        Node::Name(name) => match scope.value(name) {
            Some(Ok(Val::Num(n))) => finite(n).map_err(|_| format!("`{name}` is not a finite number")),
            Some(v) => v,
            None => {
                let mut names = scope.names();
                names.sort_unstable();
                Err(format!("Unknown name `{}`. Known names: {}", name.chars().take(60).collect::<String>(), names.join(", ")))
            }
        },
        Node::Not(a) => truth(a, scope).map(|b| Val::Bool(!b)),
        Node::Negate(a) => finite(-number(a, scope)?),
        Node::Any(list) => {
            for n in list {
                if truth(n, scope)? {
                    return Ok(Val::Bool(true));
                }
            }
            Ok(Val::Bool(false))
        }
        Node::All(list) => {
            for n in list {
                if !truth(n, scope)? {
                    return Ok(Val::Bool(false));
                }
            }
            Ok(Val::Bool(true))
        }
        Node::Choose(test, a, b) => eval(if truth(test, scope)? { a } else { b }, scope),
        Node::Chain(first, rest) => {
            let mut acc = eval(first, scope)?;
            for (op, n) in rest {
                acc = combine(*op, acc, eval(n, scope)?)?;
            }
            Ok(acc)
        }
        Node::Compare(op, a, b) => compare(*op, &eval(a, scope)?, &eval(b, scope)?).map(Val::Bool),
        Node::Call(f, args) => call(*f, args, scope),
    }
}

fn truth(node: &Node, scope: &dyn Scope) -> Result<bool, String> {
    match eval(node, scope)? {
        Val::Bool(b) => Ok(b),
        v => Err(format!("`and`, `or`, `not` and a choice need true or false, not {}", v.kind())),
    }
}

fn number(node: &Node, scope: &dyn Scope) -> Result<f64, String> {
    match eval(node, scope)? {
        Val::Num(n) => Ok(n),
        v => Err(format!("A calculation needs a number, not {}", v.kind())),
    }
}

fn string(node: &Node, scope: &dyn Scope) -> Result<String, String> {
    match eval(node, scope)? {
        Val::Bool(_) => Err("Expected a text, not a truth value".into()),
        v => Ok(v.show()),
    }
}

fn combine(op: Op, a: Val, b: Val) -> Result<Val, String> {
    match (op, a, b) {
        (_, Val::Bool(_), _) | (_, _, Val::Bool(_)) => Err("A calculation needs a number, not a truth value".into()),
        (Op::Add, Val::Num(x), Val::Num(y)) => finite(x + y),
        (Op::Add, a, b) => limited(a.show() + &b.show()),
        (Op::Sub, Val::Num(x), Val::Num(y)) => finite(x - y),
        (Op::Mul, Val::Num(x), Val::Num(y)) => finite(x * y),
        (Op::Div | Op::Rem, Val::Num(_), Val::Num(0.0)) => Err("Division by zero".into()),
        (Op::Div, Val::Num(x), Val::Num(y)) => finite(x / y),
        (Op::Rem, Val::Num(x), Val::Num(y)) => finite(x.rem_euclid(y)),
        _ => Err("A calculation needs a number, not a text".into()),
    }
}

fn compare(op: Op, a: &Val, b: &Val) -> Result<bool, String> {
    use std::cmp::Ordering;
    let order = match (a, b) {
        (Val::Num(x), Val::Num(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        // A name in a document can have any letter case, so a comparison ignores it.
        (Val::Text(x), Val::Text(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
        (Val::Bool(x), Val::Bool(y)) if matches!(op, Op::Eq | Op::Ne) => x.cmp(y),
        _ => return Err(format!("Cannot compare {} with {}", a.kind(), b.kind())),
    };
    Ok(match op {
        Op::Eq => order == Ordering::Equal,
        Op::Ne => order != Ordering::Equal,
        Op::Lt => order == Ordering::Less,
        Op::Le => order != Ordering::Greater,
        Op::Gt => order == Ordering::Greater,
        _ => order != Ordering::Less,
    })
}

fn call(f: Function, args: &[Node], scope: &dyn Scope) -> Result<Val, String> {
    let num = |i: usize| number(&args[i], scope);
    let txt = |i: usize| string(&args[i], scope);
    match f {
        Function::Min | Function::Max => {
            let mut best = num(0)?;
            for i in 1..args.len() {
                let n = num(i)?;
                best = if f == Function::Min { best.min(n) } else { best.max(n) };
            }
            finite(best)
        }
        Function::Abs => finite(num(0)?.abs()),
        Function::Round => {
            let digits = if args.len() == 2 { num(1)? } else { 0.0 };
            if digits.fract() != 0.0 || !(0.0..=9.0).contains(&digits) {
                return Err("`round` needs 0 to 9 digits".into());
            }
            let scale = 10f64.powi(digits as i32);
            finite((num(0)? * scale).round() / scale)
        }
        Function::Floor => finite(num(0)?.floor()),
        Function::Ceil => finite(num(0)?.ceil()),
        Function::Sqrt => finite(num(0)?.sqrt()),
        Function::Pow => finite(num(0)?.powf(num(1)?)),
        Function::Clamp => {
            let (v, lo, hi) = (num(0)?, num(1)?, num(2)?);
            if lo > hi {
                return Err("`clamp` needs a low limit that is not above the high limit".into());
            }
            finite(v.clamp(lo, hi))
        }
        Function::If => eval(if truth(&args[0], scope)? { &args[1] } else { &args[2] }, scope),
        Function::Lower => limited(txt(0)?.to_lowercase()),
        Function::Upper => limited(txt(0)?.to_uppercase()),
        Function::Trim => limited(txt(0)?.trim().to_string()),
        Function::Len => finite(txt(0)?.chars().count() as f64),
        Function::Part => {
            let (start, count) = (num(1)?, num(2)?);
            if start < 1.0 || count < 0.0 {
                return Err("`part` needs a start of 1 or more and a count of 0 or more".into());
            }
            limited(txt(0)?.chars().skip(start as usize - 1).take(count as usize).collect())
        }
        Function::Replace => {
            let (text, old, new) = (txt(0)?, txt(1)?, txt(2)?);
            if old.is_empty() {
                return limited(text);
            }
            // The size of the result is known before the copy.
            let grown = text.matches(old.as_str()).count().saturating_mul(new.len()).saturating_add(text.len());
            if grown > MAX_TEXT * 8 {
                return Err(format!("The text is longer than {MAX_TEXT} characters"));
            }
            limited(text.replace(&old, &new))
        }
        Function::Contains => Ok(Val::Bool(txt(0)?.to_lowercase().contains(&txt(1)?.to_lowercase()))),
        Function::StartsWith => Ok(Val::Bool(txt(0)?.to_lowercase().starts_with(&txt(1)?.to_lowercase()))),
        Function::EndsWith => Ok(Val::Bool(txt(0)?.to_lowercase().ends_with(&txt(1)?.to_lowercase()))),
        Function::Pad => {
            let digits = num(1)?;
            if digits.fract() != 0.0 || !(1.0..=20.0).contains(&digits) {
                return Err("`pad` needs 1 to 20 digits".into());
            }
            Ok(Val::Text(pad(num(0)?, digits as usize)))
        }
        Function::Number => {
            let t = txt(0)?;
            let t = t.trim();
            match t.parse::<f64>() {
                Ok(n) if n.is_finite() => Ok(Val::Num(n)),
                _ => Err(format!("`{}` is not a number", t.chars().take(40).collect::<String>())),
            }
        }
        Function::Text => limited(eval(&args[0], scope)?.show()),
        Function::HasCommand => {
            let id = txt(0)?;
            Ok(Val::Bool(command_exists(&id)))
        }
    }
}

/// Returns true when the complete catalog has the command `id`.
pub fn command_exists(id: &str) -> bool {
    crate::session::command_catalog().iter().any(|c| c.id == id)
}

fn pad(n: f64, digits: usize) -> String {
    let s = show_number(n.abs());
    let whole = s.split('.').next().unwrap_or("").len();
    let zeros = "0".repeat(digits.saturating_sub(whole));
    format!("{}{zeros}{s}", if n < 0.0 { "-" } else { "" })
}

/// `1` gives `a`, `26` gives `z` and `27` gives `aa`.
fn letters(n: f64) -> Result<String, String> {
    if n < 1.0 || n.fract() != 0.0 || n > 1.0e9 {
        return Err("A letter format needs a whole number from 1".into());
    }
    let mut n = n as u64;
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(b'a' + (n % 26) as u8);
        n /= 26;
    }
    out.reverse();
    Ok(String::from_utf8_lossy(&out).into_owned())
}

#[derive(Clone, Debug, PartialEq)]
enum Format {
    Plain,
    /// Zeros up to this number of digits.
    Digits(usize),
    Decimals(usize),
    Upper,
    Lower,
    /// Letters, digits, `-` and `_`. All other characters become `_`.
    Slug,
    /// a, b, … z, aa.
    LettersLower,
    LettersUpper,
}

impl Format {
    fn parse(s: &str) -> Result<Self, String> {
        let bad = || {
            format!("Unknown format `{}`. Use 03 (digits), .2 (decimals), upper, lower, slug, a or A", s.chars().take(20).collect::<String>())
        };
        Ok(match s {
            "" => Self::Plain,
            "upper" => Self::Upper,
            "lower" => Self::Lower,
            "slug" => Self::Slug,
            "a" => Self::LettersLower,
            "A" => Self::LettersUpper,
            _ => {
                if let Some(d) = s.strip_prefix('.') {
                    match d.parse::<usize>() {
                        Ok(n) if n <= 9 => Self::Decimals(n),
                        _ => return Err(bad()),
                    }
                } else if s.bytes().all(|b| b.is_ascii_digit()) {
                    match s.parse::<usize>() {
                        Ok(n) if (1..=20).contains(&n) => Self::Digits(n),
                        _ => return Err(bad()),
                    }
                } else {
                    return Err(bad());
                }
            }
        })
    }

    fn apply(&self, v: &Val) -> Result<String, String> {
        let num = || match v {
            Val::Num(n) => Ok(*n),
            Val::Text(t) => t.trim().parse::<f64>().ok().filter(|n| n.is_finite()).ok_or("This format needs a number".to_string()),
            Val::Bool(_) => Err("This format needs a number".to_string()),
        };
        Ok(match self {
            Self::Plain => v.show(),
            Self::Digits(n) => pad(num()?, *n),
            Self::Decimals(n) => format!("{:.*}", n, num()?),
            Self::Upper => v.show().to_uppercase(),
            Self::Lower => v.show().to_lowercase(),
            Self::Slug => slug(&v.show()),
            Self::LettersLower => letters(num()?)?,
            Self::LettersUpper => letters(num()?)?.to_uppercase(),
        })
    }
}

/// Keeps letters, digits, `-` and `_`. Each other character becomes `_`.
pub fn slug(s: &str) -> String {
    s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Fixed(String),
    Insert(Expr, Format),
}

/// A text with expressions in braces.
#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    pieces: Vec<Piece>,
}

impl Pattern {
    /// Parses a pattern for text, for example a caption or a watermark.
    pub fn parse(source: &str) -> Result<Self, String> {
        let chars: Vec<char> = source.chars().take(MAX_SOURCE + 1).collect();
        if chars.len() > MAX_SOURCE {
            return Err(format!("The pattern is longer than {MAX_SOURCE} characters"));
        }
        let mut pieces = Vec::new();
        let mut fixed = String::new();
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                '{' if chars.get(i + 1) == Some(&'{') => {
                    fixed.push('{');
                    i += 2;
                }
                '}' if chars.get(i + 1) == Some(&'}') => {
                    fixed.push('}');
                    i += 2;
                }
                '}' => return Err(format!("The pattern has a `}}` without `{{` at character {}. Use `}}}}` for one brace.", i + 1)),
                '{' => {
                    let mut p = Parser::at(source, i + 1)?;
                    p.advance()?;
                    let root = p.choice()?;
                    let mut format = String::new();
                    let end = match p.token {
                        Token::Sign("}") => p.pos,
                        Token::Sign(":") => {
                            let mut end = p.pos;
                            while chars.get(end).is_some_and(|c| *c != '}') {
                                format.push(chars[end]);
                                end += 1;
                            }
                            if end >= chars.len() {
                                return Err(p.error("The pattern has a `{` without `}`"));
                            }
                            end + 1
                        }
                        _ => return Err(p.unexpected("`}` or `:`")),
                    };
                    if !fixed.is_empty() {
                        pieces.push(Piece::Fixed(std::mem::take(&mut fixed)));
                    }
                    pieces.push(Piece::Insert(Expr { root }, Format::parse(format.trim())?));
                    if pieces.len() > MAX_NODES {
                        return Err(format!("The pattern has more than {MAX_NODES} parts"));
                    }
                    i = end;
                }
                c => {
                    fixed.push(c);
                    i += 1;
                }
            }
        }
        if !fixed.is_empty() {
            pieces.push(Piece::Fixed(fixed));
        }
        Ok(Self { pieces })
    }

    /// Parses a pattern for a file name. The fixed text must not have a path separator.
    pub fn parse_name(source: &str) -> Result<Self, String> {
        let p = Self::parse(source)?;
        for piece in &p.pieces {
            if let Piece::Fixed(t) = piece {
                if let Some(c) = t.chars().find(|c| matches!(c, '/' | '\\') || c.is_control()) {
                    return Err(format!("A name pattern must not contain `{}`. Use the folder parameter for a folder.", c.escape_default()));
                }
            }
        }
        if p.pieces.is_empty() {
            return Err("The name pattern is empty".into());
        }
        Ok(p)
    }

    /// The text with all values. The text can have more than one line.
    pub fn text(&self, scope: &dyn Scope) -> Result<String, String> {
        let mut out = String::new();
        for p in &self.pieces {
            match p {
                Piece::Fixed(t) => out.push_str(t),
                Piece::Insert(e, f) => out.push_str(&f.apply(&e.eval(scope)?)?),
            }
            if out.len() > MAX_TEXT * 4 {
                return Err(format!("The text is longer than {MAX_TEXT} characters"));
            }
        }
        Ok(out)
    }

    /// The text as one file name without a folder.
    pub fn file_name(&self, scope: &dyn Scope) -> Result<String, String> {
        Ok(safe_name(&self.text(scope)?))
    }
}

/// Invisible characters that change the order or the look of a text. In a file name they can
/// hide the real extension.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}')
}

/// Changes a text into one file name that all common file systems accept. The result has no
/// path separator, no reserved character, no leading or trailing dot, and it is never empty.
pub fn safe_name(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(MAX_NAME));
    for c in text.chars() {
        if is_invisible(c) {
            continue;
        }
        let c = if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\u{2028}' | '\u{2029}') { '_' } else { c };
        if out.len() + c.len_utf8() > MAX_NAME {
            break;
        }
        out.push(c);
    }
    let trimmed = out.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() {
        return "untitled".into();
    }
    // Windows reserves these names, also with an extension.
    let stem = trimmed.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|d| d.len() == 1 && d != "0" && d.bytes().all(|b| b.is_ascii_digit()));
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT") {
        return format!("_{trimmed}");
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Values {
        Values::default()
            .with("doc.width", Val::Num(1920.0))
            .with("doc.height", Val::Num(1080.0))
            .with("doc.mode", Val::text("RGB"))
            .with("doc.hasSelection", Val::Bool(false))
            .with("name", Val::text("Été/../sunset"))
            .with("index", Val::Num(7.0))
            .with("big", Val::Num(f64::INFINITY))
    }

    fn ev(s: &str) -> Result<Val, String> {
        Expr::parse(s)?.eval(&scope())
    }

    #[test]
    fn numbers_follow_the_usual_order_of_operations() {
        for (src, want) in [
            ("1 + 2 * 3", 7.0),
            ("(1 + 2) * 3", 9.0),
            ("10 - 4 - 3", 3.0),
            ("100 / 10 / 5", 2.0),
            ("-2 * -3", 6.0),
            ("- -5", 5.0),
            ("7 % 4", 3.0),
            ("-7 % 4", 1.0),
            (".5 + 1.25", 1.75),
            ("doc.width / doc.height * 9", 16.0),
            ("min(3, 1, 2) + max(4, 9)", 10.0),
            ("round(2.5) + floor(1.9) + ceil(1.1)", 6.0),
            ("round(3.14159, 2)", 3.14),
            ("clamp(300, 0, 255)", 255.0),
            ("pow(2, 10) + sqrt(81) + abs(-1)", 1034.0),
            ("len('áé日')", 3.0),
            ("number(' 12.5 ') * 2", 25.0),
            ("doc.width > doc.height ? 1 : 2", 1.0),
            ("false ? 1 : true ? 2 : 3", 2.0),
            ("if(doc.mode = 'rgb', 5, 1/0)", 5.0),
        ] {
            let got = match ev(src) {
                Ok(Val::Num(n)) => n,
                other => panic!("{src} gives {other:?}"),
            };
            assert!((got - want).abs() < 1e-9, "{src} gives {got}, expected {want}");
        }
    }

    #[test]
    fn conditions_and_texts() {
        for (src, want) in [
            ("doc.mode == 'rgb' and doc.width >= 1920", true),
            ("doc.mode != 'RGB' || doc.hasSelection", false),
            ("not doc.hasSelection", true),
            ("not doc.width = 5", true),
            ("!doc.hasSelection && true", true),
            ("doc.width <> 1920", false),
            ("'a' < 'b'", true),
            ("contains('Sky Layer', 'sky') and startsWith('Sky', 's') and endsWith('Sky', 'KY')", true),
            ("hasCommand('filter.blur.gaussianBlur')", true),
            ("hasCommand('filter.does.notExist')", false),
            // The second part is an error, but the first part already gives the result.
            ("false and 1/0 > 2", false),
            ("true or missing.name", true),
        ] {
            assert_eq!(ev(src), Ok(Val::Bool(want)), "{src}");
        }
        assert_eq!(ev("'a' + 1 + 2"), Ok(Val::text("a12")));
        assert_eq!(ev("upper('ä') + lower('Ü') + trim('  x ')"), Ok(Val::text("Äüx")));
        assert_eq!(ev("replace('a-b-c', '-', '')"), Ok(Val::text("abc")));
        assert_eq!(ev("part('日本語テキスト', 2, 3)"), Ok(Val::text("本語テ")));
        assert_eq!(ev("pad(7, 3) + pad(-7, 3) + pad(1234, 3)"), Ok(Val::text("007-0071234")));
        assert_eq!(ev("'it\\'s'"), Ok(Val::text("it's")));
    }

    #[test]
    fn mistakes_give_clear_messages() {
        for (src, part) in [
            ("", "a value"),
            ("1 +", "a value"),
            ("(1", "`)`"),
            ("1 2", "the end of the expression"),
            ("1 < 2 < 3", "Use `and`"),
            ("1 / 0", "Division by zero"),
            ("5 % (3 - 3)", "Division by zero"),
            ("'a' * 2", "needs a number"),
            ("true + 1", "truth value"),
            ("1 = 'a'", "Cannot compare"),
            ("true < false", "Cannot compare"),
            ("1 and true", "true or false"),
            ("sqrt(-1)", "finite"),
            ("pow(10, 400)", "finite"),
            ("big", "finite"),
            ("doc.widht", "doc.width"),
            ("exec('rm')", "Unknown function"),
            ("min()", "needs 1 to 32"),
            ("abs(1, 2)", "needs 1 values"),
            ("'open", "closing quote"),
            ("'\\q'", "escape"),
            ("3x", "digit"),
            ("a # b", "no meaning"),
            ("and", "needs a value"),
            ("clamp(1, 5, 2)", "low limit"),
        ] {
            let e = ev(src).expect_err(src);
            assert!(e.contains(part), "`{src}` gives `{e}`, expected `{part}`");
        }
        assert!(Expr::parse("1").unwrap().test(&scope()).unwrap_err().contains("true or false"));
        assert!(Expr::parse("'x'").unwrap().number(&scope()).unwrap_err().contains("number"));
    }

    #[test]
    fn size_and_depth_have_limits() {
        assert!(Expr::parse(&"(".repeat(4000)).unwrap_err().contains("nesting"));
        assert!(Expr::parse(&"-".repeat(4000)).unwrap_err().contains("nesting"));
        assert!(Expr::parse(&"not ".repeat(1000)).unwrap_err().contains("nesting"));
        assert!(Expr::parse(&"true ? ".repeat(500)).unwrap_err().contains("nesting"));
        assert!(Expr::parse(&"1+".repeat(5000)).unwrap_err().contains("longer"));
        assert!(Expr::parse(&format!("{}1", "1+".repeat(1000))).unwrap_err().contains("parts"));
        assert!(Expr::parse(&format!("{}1", "1+".repeat(400))).is_ok(), "a flat sum is not deep");
        // Each `replace` makes the text four times longer.
        let mut e = "'xxxxxxxx'".to_string();
        for _ in 0..12 {
            e = format!("replace({e}, 'x', 'xxxx')");
        }
        assert!(ev(&e).unwrap_err().contains("longer"));
    }

    #[test]
    fn random_characters_never_cause_a_panic() {
        let alphabet: Vec<char> = "01.+-*/%()'\"\\{}:?!<>=&|, andortruefalsex_é日\u{202e}\0".chars().collect();
        let mut seed = 12345u64;
        for _ in 0..4000 {
            let mut s = String::new();
            for _ in 0..(seed % 24) {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                s.push(alphabet[(seed >> 33) as usize % alphabet.len()]);
            }
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let _ = ev(&s);
            if let Ok(p) = Pattern::parse_name(&s) {
                if let Ok(n) = p.file_name(&scope()) {
                    assert!(!n.contains(['/', '\\', '\0', '\u{202e}']) && !n.is_empty() && !n.starts_with('.'), "{n:?}");
                }
            }
        }
    }

    #[test]
    fn a_pattern_formats_numbers_and_text() {
        let name = |p: &str| Pattern::parse_name(p).and_then(|p| p.file_name(&scope()));
        assert_eq!(name("{index:03}_{doc.width}x{doc.height}").unwrap(), "007_1920x1080");
        assert_eq!(name("{doc.width / 7:.2}").unwrap(), "274.29");
        assert_eq!(name("{doc.mode:lower}-{'web':upper}-{'a b/c':slug}").unwrap(), "rgb-WEB-a_b_c");
        assert_eq!(name("{index:a}{index:A}{27:a}{703:A}").unwrap(), "gGaaAAA");
        assert_eq!(name("{{x}}").unwrap(), "{x}");
        assert_eq!(name("{doc.width > 100 ? 'big' : 'small'}").unwrap(), "big");
        assert_eq!(name("{doc.width > 100 ? 5 : 6:04}").unwrap(), "0005");
        for (p, part) in [
            ("{index", "`}`"),
            ("{index:03", "without"),
            ("index}", "without"),
            ("{}", "a value"),
            ("{index:zz}", "Unknown format"),
            ("{index:99}", "Unknown format"),
            ("{name:03}", "needs a number"),
            ("{0:a}", "from 1"),
            ("", "empty"),
            ("out/{name}", "must not contain"),
            ("..\\{name}", "must not contain"),
        ] {
            let e = name(p).expect_err(p);
            assert!(e.contains(part), "`{p}` gives `{e}`");
        }
    }

    #[test]
    fn data_cannot_change_the_folder_of_a_file_name() {
        let make = |v: &str| {
            let s = Values::default().with("name", Val::text(v));
            Pattern::parse_name("{name}").unwrap().file_name(&s).unwrap()
        };
        assert_eq!(make("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(make("..\\..\\windows"), "_.._windows");
        assert_eq!(make("C:\\x"), "C__x");
        assert_eq!(make(".."), "untitled");
        assert_eq!(make("  . "), "untitled");
        assert_eq!(make(".hidden"), "hidden");
        assert_eq!(make("con"), "_con");
        assert_eq!(make("LPT1.txt"), "_LPT1.txt");
        assert_eq!(make("console"), "console");
        assert_eq!(make("photo\u{202e}gpj.exe"), "photogpj.exe");
        assert_eq!(make("a\0b\nc"), "a_b_c");
        assert_eq!(make("Ünï日本"), "Ünï日本");
        let long = make(&"日".repeat(500));
        assert!(long.len() <= MAX_NAME && long.chars().all(|c| c == '日'));
        assert_eq!(make("end. . ."), "end");
    }
}
