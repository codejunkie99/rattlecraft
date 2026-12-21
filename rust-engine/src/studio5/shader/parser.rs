//! Syntax tree and parser of the shader language.
//!
//! The parser never stops at the first error. It skips to the next statement and continues, so
//! one run reports many errors. Two limits protect the recursive functions of the compiler: the
//! nesting depth of the text and the height of an expression tree.

use super::diag::{Report, Span};
use super::lexer::{Tok, Token, tokenize, unescape};

const MAX_DEPTH: usize = 64;
const MAX_HEIGHT: u16 = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Base {
    Float,
    Int,
    Bool,
    Vec2,
    Vec3,
    Vec4,
    Mat3,
}

/// The type names of the language, for the parser and the editor.
pub const TYPES: &[(&str, Base)] = &[
    ("float", Base::Float),
    ("int", Base::Int),
    ("bool", Base::Bool),
    ("vec2", Base::Vec2),
    ("vec3", Base::Vec3),
    ("vec4", Base::Vec4),
    ("mat3", Base::Mat3),
];

pub const KEYWORDS: &[&str] =
    &["param", "texture", "kernel", "pass", "edge", "const", "if", "else", "for", "while", "break", "continue", "return", "true", "false"];

pub fn type_named(name: &str) -> Option<Base> {
    TYPES.iter().find(|t| t.0 == name).map(|t| t.1)
}

#[derive(Clone, Copy, Debug)]
pub struct Name<'s> {
    pub text: &'s str,
    pub span: Span,
}

#[derive(Debug)]
pub struct Expr<'s> {
    pub kind: ExprKind<'s>,
    pub span: Span,
    height: u16,
}

#[derive(Debug)]
pub enum ExprKind<'s> {
    /// A part of the text that has an error. The parser has reported it.
    Bad,
    Int(i32),
    Float(f32),
    Bool(bool),
    Str(&'s str),
    Color([u8; 4]),
    Name(&'s str),
    Unary(&'static str, Box<Expr<'s>>),
    Binary(&'static str, Box<Expr<'s>>, Box<Expr<'s>>),
    Ternary(Box<[Expr<'s>; 3]>),
    Call(Name<'s>, Vec<Expr<'s>>),
    /// `float[3](1.0, 2.0, 3.0)`. The length can be missing.
    ArrayOf(Base, Option<Box<Expr<'s>>>, Vec<Expr<'s>>),
    Index(Box<Expr<'s>>, Box<Expr<'s>>),
    Member(Box<Expr<'s>>, Name<'s>),
    /// `values.length()`.
    Method(Box<Expr<'s>>, Name<'s>),
}

#[derive(Debug)]
pub struct TypeName<'s> {
    pub base: Base,
    /// The array length, or `None` for a type that is not an array.
    pub len: Option<Box<Expr<'s>>>,
}

#[derive(Debug)]
pub struct Variable<'s> {
    pub name: Name<'s>,
    /// The length in `float a[3]`.
    pub len: Option<Expr<'s>>,
    pub value: Option<Expr<'s>>,
}

#[derive(Debug)]
pub struct Stmt<'s> {
    pub kind: StmtKind<'s>,
    pub span: Span,
}

pub type Block<'s> = Vec<Stmt<'s>>;

#[derive(Debug)]
pub enum StmtKind<'s> {
    Declare {
        constant: bool,
        ty: TypeName<'s>,
        vars: Vec<Variable<'s>>,
    },
    /// `op` is empty for a plain assignment, or the operator of `+=`, `*=` and so on.
    Assign {
        target: Expr<'s>,
        op: &'static str,
        value: Expr<'s>,
    },
    If {
        cond: Expr<'s>,
        then: Block<'s>,
        els: Block<'s>,
    },
    For {
        init: Option<Box<Stmt<'s>>>,
        cond: Option<Expr<'s>>,
        step: Vec<Stmt<'s>>,
        body: Block<'s>,
    },
    While {
        cond: Expr<'s>,
        body: Block<'s>,
    },
    Break,
    Continue,
    Return(Option<Expr<'s>>),
    Block(Block<'s>),
}

#[derive(Debug)]
pub struct Param<'s> {
    pub kind: Name<'s>,
    pub name: Name<'s>,
    pub default: Option<Expr<'s>>,
    pub range: Option<(Expr<'s>, Expr<'s>)>,
    pub options: Vec<String>,
    pub unit: Option<Name<'s>>,
    pub label: Option<String>,
}

#[derive(Debug)]
pub struct Texture<'s> {
    pub name: Name<'s>,
    pub edge: Option<Name<'s>>,
    pub label: Option<String>,
}

#[derive(Debug)]
pub struct Kernel<'s> {
    pub name: Name<'s>,
    pub normalized: bool,
    pub shape: KernelShape<'s>,
}

#[derive(Debug)]
pub enum KernelShape<'s> {
    Table(Vec<Vec<Expr<'s>>>),
    Formula { x: Name<'s>, y: Option<Name<'s>>, radius: Vec<Expr<'s>>, value: Expr<'s> },
}

#[derive(Debug)]
pub struct Function<'s> {
    pub ret: TypeName<'s>,
    pub name: Name<'s>,
    pub params: Vec<(TypeName<'s>, Name<'s>)>,
    pub body: Block<'s>,
}

#[derive(Debug)]
pub struct Pass<'s> {
    pub name: Name<'s>,
    pub options: Vec<(Name<'s>, Option<Expr<'s>>)>,
    pub body: Block<'s>,
}

#[derive(Debug, Default)]
pub struct Program<'s> {
    pub params: Vec<Param<'s>>,
    pub textures: Vec<Texture<'s>>,
    pub consts: Vec<Stmt<'s>>,
    pub kernels: Vec<Kernel<'s>>,
    pub functions: Vec<Function<'s>>,
    pub passes: Vec<Pass<'s>>,
    pub edge: Option<Name<'s>>,
    /// Statements outside of a function. They are the body of the only pass.
    pub main: Block<'s>,
}

pub fn parse<'s>(src: &'s str, report: &mut Report<'s>) -> Program<'s> {
    let (toks, _) = tokenize(src, report);
    let mut p = Parser { toks, pos: 0, report, depth: 0, quiet: false, before_range: false };
    p.program()
}

struct Parser<'s, 'r> {
    toks: Vec<Token<'s>>,
    pos: usize,
    report: &'r mut Report<'s>,
    depth: usize,
    /// True after an error, until the parser finds the next statement. It prevents messages
    /// that are only a result of the first error.
    quiet: bool,
    /// True in the value of a parameter. There, `[` starts the range and not an index.
    before_range: bool,
}

/// The binding strength of a binary operator. A larger number binds stronger.
fn strength(op: &str) -> Option<u8> {
    Some(match op {
        "||" => 2,
        "^^" => 3,
        "&&" => 4,
        "|" => 5,
        "^" => 6,
        "&" => 7,
        "==" | "!=" => 8,
        "<" | ">" | "<=" | ">=" => 9,
        "<<" | ">>" => 10,
        "+" | "-" => 11,
        "*" | "/" | "%" => 12,
        _ => return None,
    })
}

/// Words of GLSL and similar languages, with the replacement in this language.
fn foreign_word(word: &str) -> Option<&'static str> {
    Some(match word {
        "uniform" => "Declare a setting with `param`, for example `param float amount = 0.5 [0, 1] \"Amount\";`.",
        "varying" | "attribute" | "in" | "out" | "inout" | "layout" => {
            "A shader reads its position from `coord` or `uv`, and a function returns its result."
        }
        "void" => "Each function returns a value. Write statements outside of a function, or write `pass name { … }`.",
        "struct" => "The language has no structures. Use vectors or arrays.",
        "precision" | "highp" | "mediump" | "lowp" => "All numbers have 32 bits. Remove this word.",
        "do" => "Use `while` or `for`.",
        "switch" | "case" => "Use `if` and `else`.",
        "discard" => "Write `return color;` to keep the pixel, or `return vec4(0.0);` for a transparent pixel.",
        "goto" => "Use `for`, `while` or `if`.",
        "half" | "fixed" | "double" => "Use `float`.",
        "half2" | "float2" | "fixed2" | "ivec2" | "bvec2" | "dvec2" => "Use `vec2`.",
        "half3" | "float3" | "fixed3" | "ivec3" | "bvec3" | "dvec3" => "Use `vec3`.",
        "half4" | "float4" | "fixed4" | "ivec4" | "bvec4" | "dvec4" => "Use `vec4`.",
        "mat2" | "mat4" | "float3x3" => "The language has the matrix type `mat3`. The function `rotate(p, angle)` turns a `vec2`.",
        "sampler2D" => "Declare a second image with `texture name \"Label\";`.",
        "let" | "var" | "auto" | "fn" | "def" | "function" => "Start with a type, for example `float x = 1.0;`.",
        _ => return None,
    })
}

impl<'s> Parser<'s, '_> {
    fn peek(&self) -> Tok<'s> {
        self.toks[self.pos].tok
    }

    fn peek_at(&self, n: usize) -> Tok<'s> {
        self.toks[(self.pos + n).min(self.toks.len() - 1)].tok
    }

    fn span(&self) -> Span {
        self.toks[self.pos].span
    }

    /// The end of the token before the current token.
    fn last_end(&self) -> usize {
        if self.pos == 0 { 0 } else { self.toks[self.pos - 1].span.end }
    }

    fn since(&self, start: Span) -> Span {
        Span::new(start.start, self.last_end().max(start.end))
    }

    fn next(&mut self) {
        self.pos = (self.pos + 1).min(self.toks.len() - 1);
    }

    fn is(&self, sym: &str) -> bool {
        matches!(self.peek(), Tok::Sym(s) if s == sym)
    }

    fn is_word(&self, word: &str) -> bool {
        self.peek() == Tok::Name(word)
    }

    fn eat(&mut self, sym: &str) -> bool {
        let yes = self.is(sym);
        if yes {
            self.next();
        }
        yes
    }

    fn eat_word(&mut self, word: &str) -> bool {
        let yes = self.is_word(word);
        if yes {
            self.next();
        }
        yes
    }

    fn fail(&mut self, code: &'static str, span: Span, message: impl Into<String>, hint: impl Into<String>) {
        if !self.quiet {
            self.report.error(code, span, message, hint);
            self.quiet = true;
        }
    }

    fn describe(&self) -> String {
        match self.peek() {
            Tok::End => "the end of the text".into(),
            Tok::Sym(s) => format!("`{s}`"),
            Tok::Name(n) => format!("`{}`", n.chars().take(40).collect::<String>()),
            Tok::Str(_) => "a text".into(),
            Tok::Color(_) => "a color".into(),
            Tok::Int(_) | Tok::Float(_) => "a number".into(),
        }
    }

    fn expect(&mut self, sym: &str, after: &str) {
        // After an error, `recover` needs the `;` of this statement to find the next one.
        if self.quiet || self.eat(sym) {
            return;
        }
        // A missing symbol is visible at the end of the previous token, not at the next one.
        let end = self.last_end();
        let span = if matches!(sym, ";" | ")" | "]") { Span::new(end, end) } else { self.span() };
        let found = self.describe();
        self.fail("expected", span, format!("Expected `{sym}` after {after}, but found {found}."), "");
    }

    fn name(&mut self, what: &str) -> Name<'s> {
        let span = self.span();
        if let Tok::Name(text) = self.peek() {
            if KEYWORDS.contains(&text) || type_named(text).is_some() {
                self.fail(
                    "reserved-name",
                    span,
                    format!("`{text}` is a word of the language, so it cannot be the name of {what}."),
                    "Use another name.",
                );
            }
            self.next();
            return Name { text, span };
        }
        let found = self.describe();
        self.fail("expected", span, format!("Expected the name of {what}, but found {found}."), "");
        Name { text: "", span }
    }

    /// Runs `f` one level deeper. If the text is nested too deeply, parsing stops.
    fn deeper<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.stop(format!("The code is nested more than {MAX_DEPTH} levels deep."));
        }
        let r = f(self);
        self.depth -= 1;
        r
    }

    /// Reports an error that prevents further parsing.
    fn stop(&mut self, message: String) {
        let span = self.span();
        self.fail("too-complex", span, message, "Split the code into functions or shorter statements.");
        self.pos = self.toks.len() - 1;
    }

    /// Continues after a statement with an error.
    fn recover(&mut self) {
        self.skip_statement();
        // At the end of the text, a message about a missing `}` is only a result of the error.
        self.quiet = self.peek() == Tok::End;
    }

    fn skip_statement(&mut self) {
        let mut level = 0;
        loop {
            match self.peek() {
                Tok::End => return,
                Tok::Sym("{") => level += 1,
                Tok::Sym("}") => {
                    if level == 0 {
                        return;
                    }
                    level -= 1;
                    if level == 0 {
                        self.next();
                        return;
                    }
                }
                Tok::Sym(";") if level == 0 => {
                    self.next();
                    return;
                }
                Tok::Name("pass" | "param" | "kernel" | "texture" | "if" | "for" | "while" | "return") if level == 0 => return,
                _ => {}
            }
            self.next();
        }
    }

    // --- Items -------------------------------------------------------------------------

    fn program(&mut self) -> Program<'s> {
        let mut out = Program::default();
        while self.peek() != Tok::End {
            let before = self.pos;
            if self.is("}") {
                let span = self.span();
                self.report.error("expected", span, "This `}` has no matching `{`.", "");
                self.next();
                continue;
            }
            self.item(&mut out);
            if self.quiet {
                self.recover();
            }
            if self.pos == before {
                self.next();
            }
        }
        out
    }

    fn item(&mut self, out: &mut Program<'s>) {
        let start = self.span();
        let Tok::Name(word) = self.peek() else {
            return self.statement(&mut out.main);
        };
        match word {
            "param" => {
                self.next();
                let p = self.param();
                out.params.push(p);
            }
            "texture" => {
                self.next();
                let name = self.name("the texture");
                let mut t = Texture { name, edge: None, label: None };
                while !self.is(";") && !self.quiet {
                    let span = self.span();
                    match self.peek() {
                        Tok::Str(s) => t.label = Some(unescape(s)),
                        Tok::Name(text) => t.edge = Some(Name { text, span }),
                        _ => self.expect(";", "the texture"),
                    }
                    self.next();
                }
                self.expect(";", "the texture");
                out.textures.push(t);
            }
            "kernel" => {
                self.next();
                let k = self.kernel();
                out.kernels.push(k);
            }
            "pass" => {
                self.next();
                let name = self.name("the pass");
                let mut options = Vec::new();
                if self.eat("(") {
                    while !self.is(")") && !self.quiet {
                        // `edge` is a word of the language, but it is also the name of an option.
                        let span = self.span();
                        let key = if self.eat_word("edge") { Name { text: "edge", span } } else { self.name("an option") };
                        let value = if self.eat("=") { Some(self.expr()) } else { None };
                        options.push((key, value));
                        if !self.eat(",") {
                            break;
                        }
                    }
                    self.expect(")", "the options");
                }
                let body = self.block("the pass name");
                out.passes.push(Pass { name, options, body });
            }
            "edge" => {
                self.next();
                out.edge = Some(self.name("the edge mode"));
                self.expect(";", "the edge mode");
            }
            "const" => {
                if let Some(s) = self.declaration(true) {
                    out.consts.push(s);
                }
            }
            _ => {
                if let (Some(_), Tok::Name(_), Tok::Sym("(")) = (type_named(word), self.peek_at(1), self.peek_at(2)) {
                    let Some(ret) = self.type_name() else { return };
                    if let Some(f) = self.function(ret) {
                        out.functions.push(f);
                    }
                } else if matches!((type_named(word), self.peek_at(1)), (Some(_), Tok::Sym("["))) && self.array_function() {
                    let Some(ret) = self.type_name() else { return };
                    if let Some(f) = self.function(ret) {
                        out.functions.push(f);
                    }
                } else if let (Some(hint), true) = (foreign_word(word), matches!(self.peek_at(1), Tok::Name(_))) {
                    self.fail("unknown-word", start, format!("The language has no `{word}`."), hint);
                } else {
                    self.statement(&mut out.main);
                }
            }
        }
    }

    /// True if the text has the form `type [ … ] name (`.
    fn array_function(&self) -> bool {
        let close = (2..20).find(|&n| matches!(self.peek_at(n), Tok::Sym("]")));
        close.is_some_and(|n| matches!((self.peek_at(n + 1), self.peek_at(n + 2)), (Tok::Name(_), Tok::Sym("("))))
    }

    fn param(&mut self) -> Param<'s> {
        let span = self.span();
        let kind = match self.peek() {
            Tok::Name(text) => {
                self.next();
                Name { text, span }
            }
            _ => self.name("a parameter type"),
        };
        let name = self.name("the parameter");
        let mut p = Param { kind, name, default: None, range: None, options: Vec::new(), unit: None, label: None };
        if self.eat("=") {
            self.before_range = true;
            p.default = Some(self.expr());
            self.before_range = false;
        }
        while !self.is(";") && !self.quiet {
            let span = self.span();
            match self.peek() {
                Tok::Str(s) => {
                    self.next();
                    p.label = Some(unescape(s));
                }
                Tok::Name(text) => {
                    self.next();
                    p.unit = Some(Name { text, span });
                }
                Tok::Sym("%") => {
                    self.next();
                    p.unit = Some(Name { text: "percent", span });
                }
                Tok::Sym("[") => {
                    self.next();
                    if let Tok::Str(_) = self.peek() {
                        while let Tok::Str(s) = self.peek() {
                            self.next();
                            p.options.push(unescape(s));
                            if !self.eat(",") {
                                break;
                            }
                        }
                    } else {
                        let min = self.expr();
                        self.expect(",", "the smallest value");
                        let max = self.expr();
                        p.range = Some((min, max));
                    }
                    self.expect("]", "the range");
                }
                _ => self.expect(";", "the parameter"),
            }
        }
        self.expect(";", "the parameter");
        p
    }

    fn kernel(&mut self) -> Kernel<'s> {
        let name = self.name("the kernel");
        let mut formula = None;
        if self.eat("(") {
            let axis = |p: &mut Self| {
                if !p.eat_word("int") {
                    let span = p.span();
                    p.fail("expected", span, "The position in a kernel has the type `int`.", "Write `kernel name(int x)[radius] = …;`.");
                }
                p.name("the position")
            };
            let x = axis(self);
            let y = if self.eat(",") { Some(axis(self)) } else { None };
            self.expect(")", "the position");
            let mut radius = Vec::new();
            if self.eat("[") {
                radius.push(self.expr());
                if self.eat(",") {
                    radius.push(self.expr());
                }
                self.expect("]", "the radius");
            } else {
                let span = self.span();
                self.fail("expected", span, "A kernel with a formula needs a radius.", "Write `kernel name(int x)[radius] = …;`.");
            }
            formula = Some((x, y, radius));
        }
        let normalized = self.eat_word("normalized");
        self.expect("=", "the kernel name");
        let shape = match formula {
            Some((x, y, radius)) => KernelShape::Formula { x, y, radius, value: self.expr() },
            None => {
                self.expect("{", "`=`");
                let mut rows = vec![Vec::new()];
                while !self.is("}") && !self.quiet {
                    let e = self.expr();
                    if let Some(row) = rows.last_mut() {
                        row.push(e);
                    }
                    if self.eat(";") {
                        rows.push(Vec::new());
                    } else if !self.eat(",") {
                        break;
                    }
                }
                self.expect("}", "the weights");
                if rows.len() > 1 && rows.last().is_some_and(Vec::is_empty) {
                    rows.pop();
                }
                KernelShape::Table(rows)
            }
        };
        self.expect(";", "the kernel");
        Kernel { name, normalized, shape }
    }

    fn function(&mut self, ret: TypeName<'s>) -> Option<Function<'s>> {
        let name = self.name("the function");
        self.expect("(", "the function name");
        let mut params = Vec::new();
        while !self.is(")") && !self.quiet {
            // GLSL code often marks an input. The word has no effect here.
            self.eat_word("in");
            let ty = self.type_name()?;
            params.push((ty, self.name("the argument")));
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")", "the arguments");
        let body = self.block("the arguments");
        Some(Function { ret, name, params, body })
    }

    fn type_name(&mut self) -> Option<TypeName<'s>> {
        let start = self.span();
        let Tok::Name(word) = self.peek() else {
            let found = self.describe();
            self.fail(
                "expected",
                start,
                format!("Expected a type, but found {found}."),
                "The types are float, int, bool, vec2, vec3, vec4 and mat3.",
            );
            return None;
        };
        let Some(base) = type_named(word) else {
            let hint = foreign_word(word).unwrap_or("The types are float, int, bool, vec2, vec3, vec4 and mat3.");
            self.fail("unknown-type", start, format!("The type `{word}` does not exist."), hint);
            return None;
        };
        self.next();
        let len = if self.eat("[") {
            let e = self.expr();
            self.expect("]", "the array length");
            Some(Box::new(e))
        } else {
            None
        };
        Some(TypeName { base, len })
    }

    // --- Statements --------------------------------------------------------------------

    fn block(&mut self, after: &str) -> Block<'s> {
        self.expect("{", after);
        let mut out = Vec::new();
        if self.quiet {
            return out;
        }
        self.deeper(|p| {
            while !p.is("}") && p.peek() != Tok::End {
                let before = p.pos;
                p.statement(&mut out);
                if p.quiet {
                    p.recover();
                }
                if p.pos == before {
                    p.next();
                }
            }
        });
        self.expect("}", "the block");
        out
    }

    /// The body of `if`, `for` or `while`: a block or one statement.
    fn body(&mut self, after: &str) -> Block<'s> {
        if self.is("{") {
            return self.block(after);
        }
        let mut out = Vec::new();
        self.deeper(|p| p.statement(&mut out));
        out
    }

    fn statement(&mut self, out: &mut Block<'s>) {
        let start = self.span();
        let kind = match self.peek() {
            Tok::Sym(";") => return self.next(),
            Tok::Sym("{") => StmtKind::Block(self.block("")),
            Tok::Name(word) => match word {
                "if" => return self.if_statement(out),
                "for" => {
                    self.next();
                    self.expect("(", "`for`");
                    let mut init = Vec::new();
                    if !self.eat(";") {
                        self.statement(&mut init);
                    }
                    let cond = if self.is(";") { None } else { Some(self.expr()) };
                    self.expect(";", "the condition");
                    let mut step = Vec::new();
                    while !self.is(")") && !self.quiet {
                        if let Some(s) = self.assignment() {
                            step.push(s);
                        }
                        if !self.eat(",") {
                            break;
                        }
                    }
                    self.expect(")", "the step");
                    StmtKind::For { init: init.pop().map(Box::new), cond, step, body: self.body("`for (…)`") }
                }
                "while" => {
                    self.next();
                    let cond = self.condition("`while`");
                    StmtKind::While { cond, body: self.body("`while (…)`") }
                }
                "break" | "continue" => {
                    self.next();
                    self.expect(";", &format!("`{word}`"));
                    if word == "break" { StmtKind::Break } else { StmtKind::Continue }
                }
                "return" => {
                    self.next();
                    let value = if self.is(";") { None } else { Some(self.expr()) };
                    self.expect(";", "the value");
                    StmtKind::Return(value)
                }
                "else" => return self.fail("expected", start, "This `else` has no `if`.", ""),
                "param" | "texture" | "kernel" | "pass" | "edge" => {
                    return self.fail("wrong-place", start, format!("`{word}` cannot be inside a block."), "Write it at the start of the program.");
                }
                "const" => {
                    out.extend(self.declaration(true));
                    return;
                }
                _ if type_named(word).is_some() && !matches!(self.peek_at(1), Tok::Sym("(")) => {
                    out.extend(self.declaration(false));
                    return;
                }
                _ => {
                    if let (Some(hint), Tok::Name(_) | Tok::Sym(";" | "{")) = (foreign_word(word), self.peek_at(1)) {
                        return self.fail("unknown-word", start, format!("The language has no `{word}`."), hint);
                    }
                    if let Tok::Name(_) = self.peek_at(1) {
                        self.type_name();
                        return;
                    }
                    out.extend(self.assignment());
                    self.expect(";", "the statement");
                    return;
                }
            },
            _ => {
                out.extend(self.assignment());
                self.expect(";", "the statement");
                return;
            }
        };
        out.push(Stmt { kind, span: self.since(start) });
    }

    fn condition(&mut self, after: &str) -> Expr<'s> {
        self.expect("(", after);
        let e = self.expr();
        if self.is("=") {
            let span = self.span();
            self.fail("expected", span, "`=` assigns a value.", "Use `==` to compare two values.");
        }
        self.expect(")", "the condition");
        e
    }

    /// Parses a chain of `if … else if … else …`. Each `else if` is one level deeper.
    fn if_statement(&mut self, out: &mut Block<'s>) {
        let start = self.span();
        self.next();
        let cond = self.condition("`if`");
        let then = self.body("`if (…)`");
        let mut els = Vec::new();
        if self.eat_word("else") {
            if self.is_word("if") {
                self.deeper(|p| p.if_statement(&mut els));
            } else {
                els = self.body("`else`");
            }
        }
        out.push(Stmt { kind: StmtKind::If { cond, then, els }, span: self.since(start) });
    }

    fn declaration(&mut self, constant: bool) -> Option<Stmt<'s>> {
        let start = self.span();
        if constant {
            self.next();
        }
        let ty = self.type_name()?;
        let mut vars = Vec::new();
        loop {
            let name = self.name("the variable");
            if self.is("(") {
                let span = name.span;
                self.fail("wrong-place", span, "A function cannot be inside a block.", "Move the function out of the pass or function.");
            }
            let len = if self.eat("[") {
                let e = self.expr();
                self.expect("]", "the array length");
                Some(e)
            } else {
                None
            };
            let value = if self.eat("=") { Some(self.expr()) } else { None };
            vars.push(Variable { name, len, value });
            if !self.eat(",") {
                break;
            }
        }
        self.expect(";", "the declaration");
        Some(Stmt { kind: StmtKind::Declare { constant, ty, vars }, span: self.since(start) })
    }

    /// An assignment without the semicolon: `a = b`, `a += b`, `a++`, `--a`.
    fn assignment(&mut self) -> Option<Stmt<'s>> {
        let start = self.span();
        let one = |span| Expr { kind: ExprKind::Int(1), span, height: 1 };
        if let Tok::Sym(op @ ("++" | "--")) = self.peek() {
            self.next();
            let target = self.unary();
            let kind = StmtKind::Assign { target, op: &op[1..], value: one(start) };
            return Some(Stmt { kind, span: self.since(start) });
        }
        let target = self.expr();
        let op_span = self.span();
        let op = match self.peek() {
            Tok::Sym(op @ ("++" | "--")) => {
                self.next();
                let kind = StmtKind::Assign { target, op: &op[1..], value: one(op_span) };
                return Some(Stmt { kind, span: self.since(start) });
            }
            Tok::Sym("=") => "",
            Tok::Sym(op @ ("+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=")) => &op[..op.len() - 1],
            Tok::Sym(";") => {
                self.fail("no-effect", target.span, "This statement has no effect.", "Assign the value to a variable, for example `color = …;`.");
                return None;
            }
            _ => {
                let found = self.describe();
                self.fail("expected", op_span, format!("Expected `=` or `;`, but found {found}."), "");
                return None;
            }
        };
        self.next();
        let value = self.expr();
        Some(Stmt { kind: StmtKind::Assign { target, op, value }, span: self.since(start) })
    }

    // --- Expressions -------------------------------------------------------------------

    fn node(&mut self, kind: ExprKind<'s>, span: Span) -> Expr<'s> {
        let height = 1 + match &kind {
            ExprKind::Unary(_, a) | ExprKind::Member(a, _) | ExprKind::Method(a, _) => a.height,
            ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => a.height.max(b.height),
            ExprKind::Ternary(p) => p.iter().map(|e| e.height).max().unwrap_or(0),
            ExprKind::Call(_, v) | ExprKind::ArrayOf(_, _, v) => v.iter().map(|e| e.height).max().unwrap_or(0),
            _ => 0,
        };
        if height > MAX_HEIGHT {
            self.stop("This expression is too long.".into());
            return Expr { kind: ExprKind::Bad, span, height: 1 };
        }
        Expr { kind, span, height }
    }

    fn expr(&mut self) -> Expr<'s> {
        self.deeper(|p| {
            let start = p.span();
            let cond = p.binary(0);
            if !p.eat("?") {
                return cond;
            }
            let a = p.expr();
            p.expect(":", "the first value");
            let b = p.expr();
            let span = p.since(start);
            p.node(ExprKind::Ternary(Box::new([cond, a, b])), span)
        })
    }

    fn binary(&mut self, min: u8) -> Expr<'s> {
        let start = self.span();
        let mut left = self.unary();
        while let Tok::Sym(op) = self.peek() {
            let Some(s) = strength(op).filter(|s| *s > min) else { break };
            self.next();
            let right = self.binary(s);
            let span = self.since(start);
            left = self.node(ExprKind::Binary(op, Box::new(left), Box::new(right)), span);
        }
        left
    }

    fn unary(&mut self) -> Expr<'s> {
        let start = self.span();
        if let Tok::Sym(op @ ("-" | "+" | "!" | "~")) = self.peek() {
            self.next();
            let e = self.deeper(Self::unary);
            let span = self.since(start);
            return self.node(ExprKind::Unary(op, Box::new(e)), span);
        }
        let mut e = self.atom();
        loop {
            if !self.before_range && self.eat("[") {
                let i = self.expr();
                self.expect("]", "the index");
                let span = self.since(start);
                e = self.node(ExprKind::Index(Box::new(e), Box::new(i)), span);
            } else if self.eat(".") {
                let span = self.span();
                let Tok::Name(text) = self.peek() else {
                    let found = self.describe();
                    self.fail(
                        "expected",
                        span,
                        format!("Expected a component after `.`, but found {found}."),
                        "Use for example `.x`, `.rgb` or `.xy`.",
                    );
                    return e;
                };
                self.next();
                let member = Name { text, span };
                let all = self.since(start);
                if self.eat("(") {
                    self.expect(")", "`(`");
                    let all = self.since(start);
                    e = self.node(ExprKind::Method(Box::new(e), member), all);
                } else {
                    e = self.node(ExprKind::Member(Box::new(e), member), all);
                }
            } else {
                return e;
            }
        }
    }

    fn arguments(&mut self) -> Vec<Expr<'s>> {
        let mut args = Vec::new();
        let before_range = std::mem::take(&mut self.before_range);
        self.expect("(", "the name");
        while !self.is(")") && !self.quiet {
            args.push(self.expr());
            if !self.eat(",") {
                break;
            }
        }
        self.expect(")", "the arguments");
        self.before_range = before_range;
        args
    }

    fn atom(&mut self) -> Expr<'s> {
        let start = self.span();
        let kind = match self.peek() {
            Tok::Int(v) => ExprKind::Int(v),
            Tok::Float(v) => ExprKind::Float(v),
            Tok::Str(s) => ExprKind::Str(s),
            Tok::Color(c) => ExprKind::Color(c),
            Tok::Name("true") => ExprKind::Bool(true),
            Tok::Name("false") => ExprKind::Bool(false),
            Tok::Sym("(") => {
                self.next();
                let before_range = std::mem::take(&mut self.before_range);
                let e = self.expr();
                self.expect(")", "the expression");
                self.before_range = before_range;
                return e;
            }
            Tok::Name(text) if !KEYWORDS.contains(&text) => {
                self.next();
                let name = Name { text, span: start };
                if let (Some(base), true) = (type_named(text), self.is("[")) {
                    self.next();
                    let len = if self.is("]") { None } else { Some(Box::new(self.expr())) };
                    self.expect("]", "the array length");
                    let args = self.arguments();
                    let span = self.since(start);
                    return self.node(ExprKind::ArrayOf(base, len, args), span);
                }
                if self.is("(") {
                    let args = self.arguments();
                    let span = self.since(start);
                    return self.node(ExprKind::Call(name, args), span);
                }
                if type_named(text).is_some() {
                    self.fail("expected", start, format!("`{text}` is a type, not a value."), format!("Write for example `{text}(1.0)`."));
                }
                return self.node(ExprKind::Name(text), start);
            }
            _ => {
                let found = self.describe();
                self.fail("expected", start, format!("Expected a value, but found {found}."), "");
                return Expr { kind: ExprKind::Bad, span: start, height: 1 };
            }
        };
        self.next();
        self.node(kind, start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::shader::diag::Diagnostic;

    fn check(src: &str) -> (usize, usize, usize, Vec<Diagnostic>) {
        let mut r = Report::new(src);
        let p = parse(src, &mut r);
        (p.main.len(), p.functions.len(), p.passes.len(), r.finish())
    }

    #[test]
    fn all_items_and_statements_parse() {
        let src = r##"
            // A comment
            param float radius = 4.0 [0, 100] px "Radius";
            param color tint = #ff8800 "Tint";
            param choice mode = 1 ["Soft", "Hard"] "Mode";
            texture paper wrap "Paper";
            edge mirror;
            const int N = 3;
            kernel sharp = { 0, -1, 0; -1, 5, -1; 0, -1, 0 };
            kernel gauss(int x)[ceil(radius)] normalized = exp(-float(x * x));
            float f(float a, vec2 b) { return a * b.x; }
            float[3] g(in float a) { return float[3](a, a, a); }
            pass one(edge = wrap, data) {
                float w[N];
                for (int i = 0; i < N; i++) { w[i] = float(i); }
                for (int i = 0, j = 1; i < 3; i++, j += 2) continue;
                while (w[0] < 1.0) { w[0] += 0.5; if (w[1] > 2.0) break; else if (true) { } else w[2] = 1.0; }
                color.rgb = -w[0] * vec3(1.0, 2.0, 3.0) + (1.0 - uv.x) * (w[1] < 0.5 ? 1.0 : 0.0);
                return color;
            }
            pass two { color = convolve(gauss); --color.r; }
        "##;
        let (main, functions, passes, d) = check(src);
        assert!(d.is_empty(), "{d:?}");
        assert_eq!((main, functions, passes), (0, 2, 2));
    }

    #[test]
    fn one_run_reports_errors_in_different_statements() {
        let src = "float a = ;\ncolor.r = 1.0\ncolor.g = 2.0;\nif (a = 1.0) { }\nvec5 q = 1.0;\na + 1.0;\ncolor = (1.0;\n}\ncolor.b = 1.0;";
        let (_, _, _, d) = check(src);
        let lines: Vec<usize> = d.iter().map(|d| d.line).collect();
        assert_eq!(lines, [1, 2, 4, 5, 6, 7, 8], "{d:#?}");
        assert_eq!(d[1].column, 14, "a missing semicolon is at the end of its line");
        assert!(d[2].hint.contains("=="));
    }

    #[test]
    fn words_of_other_languages_get_a_hint() {
        for (src, hint) in [
            ("uniform float x;", "param"),
            ("void main() { }", "pass"),
            ("float2 p = coord;", "vec2"),
            ("discard;", "transparent"),
            ("struct A { float x; };", "arrays"),
            ("let x = 1.0;", "type"),
        ] {
            let (_, _, _, d) = check(src);
            assert!(d.first().is_some_and(|d| d.hint.contains(hint)), "{src}: {d:?}");
        }
    }

    #[test]
    fn deep_and_long_code_gives_an_error_and_no_crash() {
        let n = 100_000;
        for src in [
            "(".repeat(n),
            format!("color.r = {}1.0{};", "(".repeat(n), ")".repeat(n)),
            // Without the space, the text has the operator `--`.
            format!("color.r = {}1.0;", "- ".repeat(n)),
            format!("color.r = 1.0{};", " + 1.0".repeat(n)),
            format!("color.r = a{};", ".x".repeat(n)),
            format!("color.r = a{};", "[0]".repeat(n)),
            format!("color.r = {}1.0;", "true ? 1.0 : ".repeat(n)),
            "{".repeat(n),
            "if (true) ".repeat(n),
            format!("if (true) {{ }} {}", "else if (true) { } ".repeat(n)),
            "for (;;) ".repeat(n),
        ] {
            let (_, _, _, d) = check(&src);
            assert_eq!(d.len(), 1, "{}", &src[..40]);
            assert_eq!(d[0].code, "too-complex", "{}: {:?}", &src[..40], d[0]);
        }
    }
}
