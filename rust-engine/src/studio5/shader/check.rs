//! Resolves the names and checks the types of a shader program.
//!
//! The result is a [`Program`] in which each expression has a type. If the text has errors, the
//! report has messages, and the caller must not run the program. The parameters of the program
//! are correct also if another part has an error, so the editor can always show them.

use std::collections::{HashMap, HashSet};

use super::builtins::{self, Class};
use super::diag::{Report, Span, similar};
use super::hir::*;
use super::lower::fold;
use super::ops::{Kind, Op};
use super::parser::{self as ast, Base, TYPES, type_named};
use crate::studio5::blend::BLEND_MODES;
use crate::studio5::params::Unit;

pub const MAX_PASSES: usize = 32;
pub const MAX_PARAMS: usize = 64;
pub const MAX_TEXTURES: usize = 8;
/// The largest number of components in one variable.
const MAX_COMPONENTS: usize = 4096;

/// Functions that are part of the language and that are written in the language.
#[derive(Default)]
pub struct Library {
    pub functions: Vec<Function>,
    pub names: HashMap<String, Vec<u16>>,
}

pub fn check<'s>(ast: &ast::Program<'s>, lib: &Library, report: &mut Report<'s>) -> Program {
    let mut c = Checker {
        lib,
        report,
        out: Program::default(),
        symbols: HashMap::new(),
        functions: HashMap::new(),
        used: HashSet::new(),
        context: Context::Constant,
        axes: Vec::new(),
        body: Body::default(),
        calls: Vec::new(),
        current: None,
    };
    c.program(ast);
    c.out
}

#[derive(Clone)]
enum Symbol {
    Param(u16),
    /// A global constant. The value is present if it is known now.
    Global(u16, Ty, Option<Vec<u32>>),
    Image(Image),
    Kernel(u16),
}

/// The part of the program that the checker reads. It decides which names are possible.
#[derive(Clone, Copy, PartialEq)]
enum Context {
    Constant,
    Kernel,
    Function,
    Pass,
}

struct Var<'s> {
    name: &'s str,
    span: Span,
    ty: Ty,
    constant: bool,
    value: Option<Vec<u32>>,
    read: bool,
}

/// The state while the checker reads one function or pass.
#[derive(Default)]
struct Body<'s> {
    vars: Vec<Var<'s>>,
    scopes: Vec<HashMap<&'s str, u16>>,
    /// The variables that each open block has changed.
    writes: Vec<Vec<u16>>,
    /// One entry for each open loop. It is true if the loop has a `break`.
    loops: Vec<bool>,
    returns: usize,
    ret: Option<Ty>,
}

struct Checker<'a, 's, 'r> {
    lib: &'a Library,
    report: &'r mut Report<'s>,
    out: Program,
    symbols: HashMap<&'s str, Symbol>,
    functions: HashMap<&'s str, Vec<u16>>,
    used: HashSet<&'s str>,
    context: Context,
    axes: Vec<(&'s str, Input)>,
    body: Body<'s>,
    /// The functions that each function calls, with the place of the call.
    calls: Vec<Vec<(u16, Span)>>,
    current: Option<usize>,
}

const NO_HINT: &str = "";

/// Converts a name such as `blurRadius` or `blur_radius` to a label.
fn label_of(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c == '_' {
            out.push(' ');
        } else if out.is_empty() {
            out.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out.trim().into()
}

/// The operation on constant operands gives a constant.
fn map(ty: Ty, op: Op, args: Vec<Expr>) -> Expr {
    let consts: Option<Vec<&Vec<u32>>> = args.iter().map(|a| if let ExprKind::Const(v) = &a.kind { Some(v) } else { None }).collect();
    if let Some(v) = consts {
        let at = |k: usize, i: usize| v.get(k).map_or(0, |v| if v.len() == 1 { v[0] } else { v[i] });
        let bits = (0..ty.size()).map(|i| op.eval(at(0, i), at(1, i), at(2, i))).collect();
        return Expr::new(ty, ExprKind::Const(bits));
    }
    Expr::map(ty, op, args)
}

/// Some components of a value.
fn pick(e: Expr, ty: Ty, list: Vec<u16>) -> Expr {
    match e.kind {
        ExprKind::Const(v) => Expr::new(ty, ExprKind::Const(list.iter().map(|i| v[*i as usize]).collect())),
        ExprKind::Pick(inner, old) => Expr::new(ty, ExprKind::Pick(inner, list.iter().map(|i| old[*i as usize]).collect())),
        _ => e.pick(ty, list),
    }
}

fn pack(ty: Ty, parts: Vec<Expr>) -> Expr {
    if parts.iter().all(|p| matches!(p.kind, ExprKind::Const(_))) {
        let bits = parts.into_iter().flat_map(|p| if let ExprKind::Const(v) = p.kind { v } else { Vec::new() }).collect();
        return Expr::new(ty, ExprKind::Const(bits));
    }
    Expr::new(ty, ExprKind::Pack(parts))
}

/// Converts `int` and `bool` components to `float`.
fn to_float(e: Expr) -> Expr {
    let ty = Ty { base: Base::Float, len: e.ty.len };
    match e.ty.kind() {
        Kind::F => e,
        Kind::I => map(ty, Op::IntToF, vec![e]),
        Kind::B => map(ty, Op::BoolToF, vec![e]),
    }
}

fn is_literal(e: &Expr) -> Option<i32> {
    match &e.kind {
        ExprKind::Const(v) if e.ty == Ty::INT => Some(v[0] as i32),
        _ => None,
    }
}

/// The components of a swizzle such as `xy` or `bgr`.
fn swizzle(text: &str, width: usize) -> Result<Vec<u16>, String> {
    let set = ["xyzw", "rgba"].into_iter().find(|s| text.chars().next().is_some_and(|c| s.contains(c)));
    let list: Option<Vec<u16>> = set.and_then(|s| text.chars().map(|c| s.find(c).map(|i| i as u16)).collect());
    match list {
        Some(l) if l.len() > 4 => Err(format!("`.{text}` has more than 4 components.")),
        Some(l) => match l.iter().position(|i| *i as usize >= width) {
            Some(k) => Err(format!("A `vec{width}` has no component `{}`.", text.chars().nth(k).unwrap_or('?'))),
            None => Ok(l),
        },
        None => Err(format!("`.{text}` is not a component.")),
    }
}

const SWIZZLE_HINT: &str = "Use the letters x, y, z, w or the letters r, g, b, a.";

impl<'s> Checker<'_, 's, '_> {
    fn err(&mut self, code: &'static str, span: Span, message: impl Into<String>, hint: impl Into<String>) {
        self.report.error(code, span, message, hint);
    }

    // --- Program -----------------------------------------------------------------------

    fn program(&mut self, ast: &ast::Program<'s>) {
        for p in &ast.params {
            self.param(p);
        }
        for t in &ast.textures {
            let edge = t.edge.map(|e| self.edge(&e)).unwrap_or_default();
            let id = self.out.textures.len();
            if id == MAX_TEXTURES {
                self.err("too-many", t.name.span, format!("A program can have {MAX_TEXTURES} textures."), NO_HINT);
                break;
            }
            self.define(&t.name, Symbol::Image(Image::Texture(id as u16)));
            let label = t.label.clone().unwrap_or_else(|| label_of(t.name.text));
            self.out.textures.push(Texture { name: t.name.text.into(), label, edge });
        }
        if let Some(e) = &ast.edge {
            self.out.edge = self.edge(e);
        }
        for s in &ast.consts {
            self.global(s);
        }
        for (i, p) in ast.passes.iter().enumerate() {
            if i == MAX_PASSES {
                self.err("too-many", p.name.span, format!("A program can have {MAX_PASSES} passes."), NO_HINT);
                break;
            }
            // `main` is the usual name of a single pass, and no code reads its result by name.
            self.define(&p.name, Symbol::Image(Image::Pass(i as u16)));
        }
        for k in &ast.kernels {
            self.kernel(k);
        }
        for f in &ast.functions {
            self.signature(f);
        }
        for (i, f) in ast.functions.iter().enumerate() {
            if i < self.out.functions.len() {
                self.function(i, f);
            }
        }
        self.recursion();
        self.passes(ast);
        for p in &ast.params {
            if !self.used.contains(p.name.text) && !self.report.has_errors() {
                self.report.warn("unused", p.name.span, format!("The program does not use the parameter `{}`.", p.name.text), NO_HINT);
            }
        }
        for t in &ast.textures {
            if !self.used.contains(t.name.text) && !self.report.has_errors() {
                self.report.warn("unused", t.name.span, format!("The program does not use the texture `{}`.", t.name.text), NO_HINT);
            }
        }
    }

    fn define(&mut self, name: &ast::Name<'s>, symbol: Symbol) {
        if name.text.is_empty() {
            return;
        }
        if matches!(name.text, "color" | "coord" | "src" | "original") {
            self.err("reserved-name", name.span, format!("`{}` has a fixed meaning in a shader.", name.text), "Use another name.");
        } else if self.symbols.contains_key(name.text) {
            self.err("duplicate-name", name.span, format!("The program already has the name `{}`.", name.text), "Use another name.");
        } else {
            self.symbols.insert(name.text, symbol);
        }
    }

    fn edge(&mut self, name: &ast::Name<'s>) -> Edge {
        if let Some(e) = EDGES.iter().find(|e| e.0 == name.text) {
            return e.1;
        }
        self.err("unknown-edge", name.span, format!("The edge mode `{}` does not exist.", name.text), "Use clamp, wrap, mirror or transparent.");
        Edge::Clamp
    }

    fn param(&mut self, p: &ast::Param<'s>) {
        let kind = match p.kind.text {
            "float" => ParamType::Float,
            "int" => ParamType::Int,
            "bool" => ParamType::Bool,
            "color" => ParamType::Color,
            "choice" => ParamType::Choice,
            other => {
                let hint = match other {
                    "vec3" | "vec4" => "Use `color` for a color.",
                    "vec2" => "Use two `float` parameters.",
                    _ => "The parameter types are float, int, bool, color and choice.",
                };
                return self.err("bad-parameter", p.kind.span, format!("A parameter cannot have the type `{other}`."), hint);
            }
        };
        if self.out.params.len() == MAX_PARAMS {
            return self.err("too-many", p.name.span, format!("A program can have {MAX_PARAMS} parameters."), NO_HINT);
        }
        self.context = Context::Constant;
        let mut out = Param {
            name: p.name.text.into(),
            label: p.label.clone().unwrap_or_else(|| label_of(p.name.text)),
            kind,
            unit: Unit::None,
            min: 0.0,
            max: 1.0,
            default: [0.0; 4],
            options: Vec::new(),
            span: p.name.span,
        };
        let number = matches!(kind, ParamType::Float | ParamType::Int);
        if let Some(u) = &p.unit {
            out.unit = match u.text {
                "px" | "pixels" => Unit::Pixels,
                "percent" => Unit::Percent,
                "deg" | "degrees" => Unit::Degrees,
                _ => {
                    self.err("bad-parameter", u.span, format!("The unit `{}` does not exist.", u.text), "Use px, % or deg.");
                    Unit::None
                }
            };
            if !number {
                self.err("bad-parameter", u.span, "Only a number has a unit.", NO_HINT);
            }
        }
        if kind == ParamType::Choice {
            out.options = p.options.clone();
            if out.options.len() < 2 {
                self.err(
                    "bad-parameter",
                    p.name.span,
                    "A choice needs at least 2 options.",
                    "Write for example `param choice mode = \"Soft\" [\"Soft\", \"Hard\"];`.",
                );
            }
            let mut seen = HashSet::new();
            if let Some(o) = p.options.iter().find(|o| !seen.insert(o.to_lowercase())) {
                self.err("bad-parameter", p.name.span, format!("The option \"{o}\" is there two times."), NO_HINT);
            }
            out.max = out.options.len().saturating_sub(1) as f32;
        } else if !p.options.is_empty() {
            self.err("bad-parameter", p.name.span, "Only the type `choice` has options.", NO_HINT);
        }
        let constant = |c: &mut Self, e: &ast::Expr<'s>, want: Ty| -> Option<Vec<u32>> {
            let v = c.expr(e)?;
            let v = c.coerce(v, want, e.span)?;
            let bits = fold(&v, c.lib);
            if bits.is_none() {
                c.err("not-constant", e.span, "The value must be a constant.", NO_HINT);
            }
            bits
        };
        let as_f32 = |bits: u32| if kind == ParamType::Int { bits as i32 as f32 } else { f32::from_bits(bits) };
        let ty = out.ty();
        let mut default = None;
        match (&p.default, kind) {
            (None, _) => {}
            (Some(e), ParamType::Choice) => {
                if let ast::ExprKind::Str(s) = e.kind {
                    let s = super::lexer::unescape(s);
                    match out.options.iter().position(|o| *o == s) {
                        Some(i) => out.default[0] = i as f32,
                        None => self.err("bad-parameter", e.span, format!("\"{s}\" is not one of the options."), NO_HINT),
                    }
                } else if let Some(v) = constant(self, e, Ty::INT) {
                    if v[0] as usize >= out.options.len() {
                        self.err("bad-parameter", e.span, "The options have no entry with this number.", "The first option has the number 0.");
                    } else {
                        out.default[0] = v[0] as f32;
                    }
                }
            }
            (Some(e), ParamType::Bool) => {
                if let Some(v) = constant(self, e, ty) {
                    out.default[0] = (v[0] != 0) as i32 as f32;
                }
            }
            (Some(e), ParamType::Color) => {
                let Some(v) = self.expr(e) else { return };
                let v = if v.ty == Ty::VEC3 { pack(Ty::VEC4, vec![v, Expr::float(1.0)]) } else { v };
                if let Some(v) = self.coerce(v, Ty::VEC4, e.span) {
                    match fold(&v, self.lib) {
                        Some(bits) => out.default = [0, 1, 2, 3].map(|i| f32::from_bits(bits[i]).clamp(0.0, 1.0)),
                        None => self.err("not-constant", e.span, "The value must be a constant.", "Write a color as `#rrggbb`."),
                    }
                }
            }
            (Some(e), _) => {
                if let Some(v) = constant(self, e, ty) {
                    default = Some((as_f32(v[0]), e.span));
                }
            }
        }
        if kind == ParamType::Color && p.default.is_none() {
            out.default = [1.0; 4];
        }
        match &p.range {
            Some((a, b)) if number => {
                let (lo, hi) = (constant(self, a, ty), constant(self, b, ty));
                if let (Some(lo), Some(hi)) = (lo, hi) {
                    (out.min, out.max) = (as_f32(lo[0]), as_f32(hi[0]));
                    if out.min >= out.max {
                        self.err("bad-parameter", a.span.to(b.span), "The first value of the range must be smaller than the second value.", NO_HINT);
                        out.max = out.min;
                    }
                }
            }
            Some((a, b)) => self.err("bad-parameter", a.span.to(b.span), "Only `float` and `int` have a range.", NO_HINT),
            None if kind == ParamType::Int || default.is_some_and(|d| !(0.0..=1.0).contains(&d.0)) => {
                self.err(
                    "bad-parameter",
                    p.name.span,
                    format!("The parameter `{}` needs a range.", p.name.text),
                    "Write the smallest and the largest value, for example `[0, 100]`.",
                );
            }
            None => {}
        }
        if number {
            if default.is_some_and(|d| d.0 < out.min || d.0 > out.max) && p.range.is_some() {
                self.err("bad-parameter", default.map_or(p.name.span, |d| d.1), "The default value is outside of the range.", NO_HINT);
            }
            out.default[0] = default.map_or(0.0, |d| d.0).max(out.min).min(out.max);
        }
        let id = self.out.params.len() as u16;
        self.define(&p.name, Symbol::Param(id));
        self.out.params.push(out);
    }

    fn global(&mut self, s: &ast::Stmt<'s>) {
        let ast::StmtKind::Declare { ty, vars, .. } = &s.kind else { return };
        self.context = Context::Constant;
        for v in vars {
            let ty = self.resolve(ty, v.len.as_ref());
            let Some(e) = &v.value else {
                self.err("missing-value", v.name.span, format!("The constant `{}` has no value.", v.name.text), NO_HINT);
                continue;
            };
            let (Some(value), Some(ty)) = (self.expr(e), ty) else { continue };
            let Some(value) = self.coerce(value, ty, e.span) else { continue };
            let bits = fold(&value, self.lib);
            let id = self.out.globals.len();
            if id > u16::MAX as usize {
                return;
            }
            self.define(&v.name, Symbol::Global(id as u16, ty, bits));
            self.out.globals.push(value);
        }
    }

    fn kernel(&mut self, k: &ast::Kernel<'s>) {
        self.context = Context::Kernel;
        let shape = match &k.shape {
            ast::KernelShape::Table(rows) => {
                let (w, h) = (rows[0].len(), rows.len());
                if rows.iter().any(|r| r.len() != w) {
                    return self.err("bad-kernel", k.name.span, "All rows of a kernel must have the same length.", "A `;` starts a new row.");
                }
                if w % 2 == 0 || h % 2 == 0 {
                    return self.err(
                        "bad-kernel",
                        k.name.span,
                        format!("The kernel has {w} columns and {h} rows, but both numbers must be odd."),
                        "A kernel has a weight in its center.",
                    );
                }
                let weights: Vec<Expr> = rows.iter().flatten().filter_map(|e| self.typed(e, Ty::FLOAT)).collect();
                if weights.len() != w * h {
                    return;
                }
                KernelShape::Table { w, h, weights }
            }
            ast::KernelShape::Formula { x, y, radius, value } => {
                if y.is_none() && radius.len() > 1 {
                    return self.err("bad-kernel", k.name.span, "A kernel with one axis has one radius.", NO_HINT);
                }
                let radius: Vec<Expr> = radius
                    .iter()
                    .filter_map(|r| {
                        let e = self.expr(r)?;
                        if e.ty == Ty::FLOAT {
                            return Some(map(Ty::INT, Op::FToInt, vec![map(Ty::FLOAT, Op::CeilF, vec![e])]));
                        }
                        self.coerce(e, Ty::INT, r.span)
                    })
                    .collect();
                self.axes = vec![(x.text, Input::KernelX)];
                self.axes.extend(y.map(|y| (y.text, Input::KernelY)));
                let weight = self.typed(value, Ty::FLOAT);
                self.axes.clear();
                let (Some(weight), false) = (weight, radius.is_empty()) else { return };
                let radius = if y.is_some() && radius.len() == 1 { vec![radius[0].clone(), radius[0].clone()] } else { radius };
                KernelShape::Formula { radius, weight }
            }
        };
        let id = self.out.kernels.len();
        if id == 64 {
            return self.err("too-many", k.name.span, "A program can have 64 kernels.", NO_HINT);
        }
        self.define(&k.name, Symbol::Kernel(id as u16));
        self.out.kernels.push(Kernel { name: k.name.text.into(), normalized: k.normalized, shape, span: k.name.span });
    }

    // --- Functions and passes ----------------------------------------------------------

    fn signature(&mut self, f: &ast::Function<'s>) {
        self.context = Context::Constant;
        let bad = Ty::FLOAT;
        let ret = self.resolve(&f.ret, None).unwrap_or(bad);
        let vars: Vec<Ty> = f.params.iter().map(|(t, _)| self.resolve(t, None).unwrap_or(bad)).collect();
        let id = self.lib.functions.len() + self.out.functions.len();
        if id >= u16::MAX as usize {
            return;
        }
        if type_named(f.name.text).is_none() && self.symbols.contains_key(f.name.text) {
            self.err("duplicate-name", f.name.span, format!("The program already has the name `{}`.", f.name.text), "Use another name.");
        }
        let list = self.functions.entry(f.name.text).or_default();
        let first = self.lib.functions.len();
        let twice = list.iter().any(|i| self.out.functions[*i as usize - first].vars == vars);
        list.push(id as u16);
        if twice {
            self.err("duplicate-name", f.name.span, format!("The program already has a function `{}` with these arguments.", f.name.text), NO_HINT);
        }
        self.out.functions.push(Function { name: f.name.text.into(), span: f.name.span, ret, args: vars.len(), vars, body: Vec::new() });
        self.calls.push(Vec::new());
    }

    fn function(&mut self, index: usize, f: &ast::Function<'s>) {
        self.context = Context::Function;
        self.current = Some(index);
        let ret = self.out.functions[index].ret;
        let types = self.out.functions[index].vars.clone();
        self.body = Body { ret: Some(ret), scopes: vec![HashMap::new()], ..Body::default() };
        for ((_, name), ty) in f.params.iter().zip(types) {
            self.declare(name, ty, false, None);
        }
        for v in &mut self.body.vars {
            v.read = true;
        }
        let mut body = Vec::new();
        let completes = self.statements(&f.body, &mut body);
        if completes && !self.report.has_errors() {
            self.err("missing-return", f.name.span, format!("The function `{}` can end without a result.", f.name.text), "Add `return` at the end.");
        }
        let vars = self.end_body();
        let out = &mut self.out.functions[index];
        (out.vars, out.body) = (vars, body);
        self.current = None;
    }

    /// Warns about variables without use, and returns the types of all variables.
    fn end_body(&mut self) -> Vec<Ty> {
        let vars = std::mem::take(&mut self.body).vars;
        for v in &vars {
            if !v.read && !v.name.starts_with('_') && !v.name.is_empty() && !self.report.has_errors() {
                self.report.warn("unused", v.span, format!("The program does not read the variable `{}`.", v.name), NO_HINT);
            }
        }
        vars.iter().map(|v| v.ty).collect()
    }

    /// Reports each function that can call itself. Such a function has no size limit, because
    /// the compiler puts the code of a function in the place of each call.
    fn recursion(&mut self) {
        let n = self.calls.len();
        let mut state = vec![0u8; n];
        for start in 0..n {
            if state[start] != 0 {
                continue;
            }
            let mut stack = vec![(start, 0usize)];
            state[start] = 1;
            while let Some((f, next)) = stack.pop() {
                let Some(&(to, span)) = self.calls[f].get(next) else {
                    state[f] = 2;
                    continue;
                };
                stack.push((f, next + 1));
                let to = to as usize;
                match state[to] {
                    0 => {
                        state[to] = 1;
                        stack.push((to, 0));
                    }
                    1 => {
                        let from = stack.iter().position(|s| s.0 == to).unwrap_or(0);
                        let names: Vec<&str> = stack[from..].iter().map(|s| s.0).chain([to]).map(|i| self.out.functions[i].name.as_str()).collect();
                        let chain = names.join(" → ");
                        self.err("recursion", span, format!("A function cannot call itself ({chain})."), "Use a loop.");
                    }
                    _ => {}
                }
            }
        }
    }

    fn passes(&mut self, ast: &ast::Program<'s>) {
        for (index, p) in ast.passes.iter().enumerate().take(MAX_PASSES) {
            let mut pass =
                Pass { name: p.name.text.into(), edge: None, data: false, scale: 1.0, vars: Vec::new(), body: Vec::new(), span: p.name.span };
            for (key, value) in &p.options {
                self.pass_option(&mut pass, key, value.as_ref());
            }
            if index + 1 == ast.passes.len() && pass.scale != 1.0 {
                self.err("bad-option", p.name.span, "The last pass must have the full size.", "Remove `scale`, or add a pass.");
            }
            (pass.vars, pass.body) = self.pass_body(&p.body);
            self.out.passes.push(pass);
        }
        if let (Some(first), false) = (ast.main.first(), ast.passes.is_empty()) {
            self.err("wrong-place", first.span, "This statement is outside of the passes.", "Move it into a pass or a function.");
            return;
        }
        if !ast.passes.is_empty() {
            return;
        }
        let mut pass = Pass { name: "main".into(), edge: None, data: false, scale: 1.0, vars: Vec::new(), body: Vec::new(), span: Span::default() };
        if !ast.main.is_empty() {
            (pass.vars, pass.body) = self.pass_body(&ast.main);
        } else if let Some(f) = ast.functions.iter().find(|f| f.name.text == "main") {
            let Some(index) = ast.functions.iter().position(|g| g.name.span == f.name.span).filter(|i| *i < self.out.functions.len()) else { return };
            let function = &self.out.functions[index];
            let args = match &function.vars[..function.args] {
                [] => Vec::new(),
                [Ty::VEC2] => vec![Expr::coord()],
                _ => return self.err("bad-main", f.name.span, "The function `main` has no argument, or one `vec2` for the position.", NO_HINT),
            };
            let ret = function.ret;
            if ret != Ty::VEC4 && ret != Ty::VEC3 {
                return self.err("bad-main", f.name.span, "The function `main` must return a `vec4` or a `vec3`.", NO_HINT);
            }
            let call = Expr::new(ret, ExprKind::Call((self.lib.functions.len() + index) as u16, args, f.name.span));
            pass.vars = vec![Ty::VEC4];
            pass.body = vec![self.start_color(), Stmt::Return(Self::with_alpha(call))];
        } else if !self.report.has_errors() {
            self.err("empty", Span::default(), "The shader has no statement.", "Write for example `color.rgb = 1.0 - color.rgb;`.");
            return;
        }
        self.out.passes.push(pass);
    }

    fn pass_option(&mut self, pass: &mut Pass, key: &ast::Name<'s>, value: Option<&ast::Expr<'s>>) {
        self.context = Context::Constant;
        match (key.text, value) {
            ("data", None) => pass.data = true,
            ("edge", Some(ast::Expr { kind: ast::ExprKind::Name(text), span, .. })) => pass.edge = Some(self.edge(&ast::Name { text, span: *span })),
            ("scale", Some(v)) => {
                let Some(e) = self.typed(v, Ty::FLOAT) else { return };
                match fold(&e, self.lib).map(|b| f32::from_bits(b[0])) {
                    Some(s) if (1.0 / 64.0..=1.0).contains(&s) => pass.scale = s,
                    _ => self.err("bad-option", v.span, "The scale must be a constant from 1.0 / 64.0 to 1.0.", NO_HINT),
                }
            }
            _ => self.err(
                "bad-option",
                key.span,
                format!("The pass option `{}` is not correct.", key.text),
                "Use `edge = wrap`, `data` or `scale = 0.5`.",
            ),
        }
    }

    fn start_color(&self) -> Stmt {
        let pos = Box::new(Expr::coord());
        let sample = ExprKind::Sample { image: Image::Source, nearest: false, pos, span: Span::default() };
        Stmt::Declare(0, Some(Expr::new(Ty::VEC4, sample)))
    }

    /// A color without alpha gets the alpha of the pass.
    fn with_alpha(e: Expr) -> Expr {
        if e.ty == Ty::VEC3 {
            let alpha = Expr::var(Ty::VEC4, 0).pick(Ty::FLOAT, vec![3]);
            return Expr::new(Ty::VEC4, ExprKind::Pack(vec![e, alpha]));
        }
        e
    }

    fn pass_body(&mut self, stmts: &[ast::Stmt<'s>]) -> (Vec<Ty>, Vec<Stmt>) {
        self.context = Context::Pass;
        self.body = Body { scopes: vec![HashMap::new()], ..Body::default() };
        self.declare(&ast::Name { text: "color", span: Span::default() }, Ty::VEC4, false, None);
        self.body.vars[0].read = true;
        let mut body = vec![self.start_color()];
        if self.statements(stmts, &mut body) {
            body.push(Stmt::Return(Expr::var(Ty::VEC4, 0)));
        }
        (self.end_body(), body)
    }

    // --- Statements --------------------------------------------------------------------

    fn declare(&mut self, name: &ast::Name<'s>, ty: Ty, constant: bool, value: Option<Vec<u32>>) -> u16 {
        let id = self.body.vars.len().min(u16::MAX as usize) as u16;
        if let Some(scope) = self.body.scopes.last_mut() {
            if scope.insert(name.text, id).is_some() && !name.text.is_empty() {
                let hint = if name.text == "color" {
                    "`color` is the result of the pass. Assign a value to it, or use another name."
                } else {
                    "Use another name."
                };
                self.err("duplicate-name", name.span, format!("This block already has a variable `{}`.", name.text), hint);
            }
        }
        if id < u16::MAX {
            self.body.vars.push(Var { name: name.text, span: name.span, ty, constant, value, read: false });
        }
        id
    }

    /// Checks a list of statements. Returns false if the end of the list cannot be reached.
    fn statements(&mut self, list: &[ast::Stmt<'s>], out: &mut Vec<Stmt>) -> bool {
        let mut completes = true;
        for s in list {
            if completes {
                completes = self.statement(s, out);
            } else {
                self.report.warn("unreachable", s.span, "The program never runs this code.", NO_HINT);
                break;
            }
        }
        completes
    }

    fn block(&mut self, list: &[ast::Stmt<'s>]) -> (Vec<Stmt>, bool) {
        let mut out = Vec::new();
        self.body.scopes.push(HashMap::new());
        let completes = self.statements(list, &mut out);
        self.body.scopes.pop();
        (out, completes)
    }

    fn end_writes(&mut self) -> Vec<u16> {
        let mut w = self.body.writes.pop().unwrap_or_default();
        w.sort_unstable();
        w.dedup();
        if let Some(outer) = self.body.writes.last_mut() {
            outer.extend(&w);
        }
        w
    }

    fn condition(&mut self, e: &ast::Expr<'s>) -> Option<Expr> {
        let v = self.expr(e)?;
        if v.ty == Ty::BOOL {
            return Some(v);
        }
        self.err("type", e.span, format!("A condition must be a `bool`, but this is a `{}`.", v.ty), "Compare the value, for example `x > 0.0`.");
        None
    }

    fn statement(&mut self, s: &ast::Stmt<'s>, out: &mut Vec<Stmt>) -> bool {
        match &s.kind {
            ast::StmtKind::Declare { constant, ty, vars } => {
                for v in vars {
                    let ty = self.resolve(ty, v.len.as_ref());
                    let value = v.value.as_ref().map(|e| (self.expr(e), e.span));
                    if value.is_none() && *constant {
                        self.err("missing-value", v.name.span, format!("The constant `{}` has no value.", v.name.text), NO_HINT);
                    }
                    // A wrong type does not hide the name, because later messages would be useless.
                    let ty = ty.or(value.as_ref().and_then(|v| v.0.as_ref()).map(|v| v.ty)).unwrap_or(Ty::FLOAT);
                    let value = match value {
                        Some((Some(e), span)) => self.coerce(e, ty, span),
                        _ => None,
                    };
                    let bits = value.as_ref().filter(|_| *constant).and_then(|v| fold(v, self.lib));
                    let id = self.declare(&v.name, ty, *constant, bits);
                    out.push(Stmt::Declare(id, value));
                }
                true
            }
            ast::StmtKind::Assign { target, op, value } => {
                self.assign(target, op, value, s.span, out);
                true
            }
            ast::StmtKind::Block(list) => {
                let (body, completes) = self.block(list);
                out.push(Stmt::Block(body));
                completes
            }
            ast::StmtKind::If { cond, then, els } => {
                let cond = self.condition(cond);
                self.body.writes.push(Vec::new());
                let (then, a) = self.block(then);
                let (els, b) = self.block(els);
                let writes = self.end_writes();
                if let Some(cond) = cond {
                    out.push(Stmt::If { cond, then, els, writes });
                }
                a || b
            }
            ast::StmtKind::For { init, cond, step, body } => {
                self.body.scopes.push(HashMap::new());
                self.body.writes.push(Vec::new());
                let mut first = Vec::new();
                if let Some(s) = init {
                    self.statement(s, &mut first);
                }
                let completes = self.repeat(first, cond.as_ref(), step, body, s.span, out);
                self.body.scopes.pop();
                completes
            }
            ast::StmtKind::While { cond, body } => {
                self.body.writes.push(Vec::new());
                self.repeat(Vec::new(), Some(cond), &[], body, s.span, out)
            }
            ast::StmtKind::Break | ast::StmtKind::Continue => {
                let is_break = matches!(s.kind, ast::StmtKind::Break);
                match self.body.loops.last_mut() {
                    Some(l) => *l |= is_break,
                    None => self.err("wrong-place", s.span, "This statement is only possible in a loop.", NO_HINT),
                }
                out.push(if is_break { Stmt::Break } else { Stmt::Continue });
                false
            }
            ast::StmtKind::Return(value) => {
                self.body.returns += 1;
                let result = match (value, self.body.ret) {
                    (Some(e), Some(want)) => self.typed(e, want),
                    (Some(e), None) => self.expr(e).and_then(|v| {
                        let v = if v.ty == Ty::VEC3 { Self::with_alpha(v) } else { v };
                        self.coerce(v, Ty::VEC4, e.span)
                    }),
                    (None, None) => Some(Expr::var(Ty::VEC4, 0)),
                    (None, Some(want)) => {
                        self.err("type", s.span, format!("The function must return a `{want}`."), NO_HINT);
                        None
                    }
                };
                out.extend(result.map(Stmt::Return));
                false
            }
        }
    }

    fn repeat(
        &mut self,
        init: Vec<Stmt>,
        cond: Option<&ast::Expr<'s>>,
        step: &[ast::Stmt<'s>],
        body: &[ast::Stmt<'s>],
        span: Span,
        out: &mut Vec<Stmt>,
    ) -> bool {
        let endless = cond.is_none_or(|c| matches!(c.kind, ast::ExprKind::Bool(true)));
        let cond = cond.map(|c| (self.condition(c), c));
        let returns = self.body.returns;
        self.body.loops.push(false);
        let (body, _) = self.block(body);
        let has_break = self.body.loops.pop().unwrap_or(false);
        let mut after = Vec::new();
        for s in step {
            self.statement(s, &mut after);
        }
        let writes = self.end_writes();
        if endless && !has_break && self.body.returns == returns {
            self.report.warn("endless-loop", span, "This loop has no end.", "Add a condition or `break`.");
        }
        let ok = !matches!(cond, Some((None, _)));
        if ok {
            let cond = cond.and_then(|c| c.0);
            out.push(Stmt::Loop { init, cond, step: after, body, writes, span: Span::new(span.start, span.start + 1) });
        }
        !endless || has_break
    }

    fn assign(&mut self, target: &ast::Expr<'s>, op: &'static str, value: &ast::Expr<'s>, span: Span, out: &mut Vec<Stmt>) {
        let place = self.place(target);
        let mut value = self.expr(value).map(|v| (v, value.span));
        let Some((place, ty)) = place else { return };
        if !op.is_empty() {
            let old = self.expr(target);
            value = match (old, value) {
                (Some(old), Some((v, _))) => self.binary(op, old, v, span).map(|v| (v, span)),
                _ => None,
            };
        }
        let Some((v, at)) = value else { return };
        if let Some(v) = self.coerce(v, ty, at) {
            if let Some(w) = self.body.writes.last_mut() {
                w.push(place.var);
            }
            out.push(Stmt::Assign(place, v));
        }
    }

    /// Resolves the target of an assignment.
    fn place(&mut self, e: &ast::Expr<'s>) -> Option<(Place, Ty)> {
        match &e.kind {
            ast::ExprKind::Name(name) => {
                let Some(id) = self.local(name) else {
                    let known = self.symbols.contains_key(name)
                        || self.functions.contains_key(name)
                        || builtins::doc(name).is_some_and(|d| d.name != "color");
                    if known {
                        self.err(
                            "read-only",
                            e.span,
                            format!("The program cannot change `{name}`."),
                            "Copy the value to a variable, and change the variable.",
                        );
                    } else {
                        self.unknown_name(name, e.span);
                    }
                    return None;
                };
                let var = &self.body.vars[id as usize];
                if var.constant {
                    self.err("read-only", e.span, format!("`{name}` is a constant."), "Remove `const` to change the value.");
                    return None;
                }
                let ty = var.ty;
                Some((Place { var: id, element: None, comps: (0..ty.size() as u16).collect(), part: None }, ty))
            }
            ast::ExprKind::Member(inner, member) => {
                let (mut place, ty) = self.place(inner)?;
                let list = self.components(ty, member)?;
                if (1..list.len()).any(|i| list[..i].contains(&list[i])) {
                    self.err("bad-swizzle", member.span, format!("`.{}` names a component two times.", member.text), NO_HINT);
                    return None;
                }
                let w = ty.width();
                place.comps = place.comps.chunks(w).flat_map(|group| list.iter().map(|i| group[*i as usize])).collect();
                Some((place, Ty::floats(list.len())))
            }
            ast::ExprKind::Index(inner, index) => {
                let (mut place, ty) = self.place(inner)?;
                let index_value = self.expr(index)?;
                let (count, part) = self.parts(ty, inner.span)?;
                let index_value = self.index(index_value, count, index.span)?;
                let w = part.size();
                if let Some(i) = is_literal(&index_value) {
                    let i = i as usize;
                    place.comps = place.comps.chunks(count * w).flat_map(|g| g[i * w..(i + 1) * w].to_vec()).collect();
                } else if ty.is_array() {
                    place.element = Some(index_value);
                    place.comps.truncate(w);
                } else if place.part.is_some() {
                    self.err(
                        "too-complex",
                        e.span,
                        "Two indexes in one assignment must not both be variables.",
                        "Copy the column to a variable first.",
                    );
                    return None;
                } else {
                    place.part = Some(index_value);
                }
                Some((place, part))
            }
            ast::ExprKind::Bad => None,
            _ => {
                self.err("not-a-variable", e.span, "The left side of an assignment must be a variable.", NO_HINT);
                None
            }
        }
    }

    // --- Types -------------------------------------------------------------------------

    fn resolve(&mut self, t: &ast::TypeName<'s>, len: Option<&ast::Expr<'s>>) -> Option<Ty> {
        let len = match (&t.len, len) {
            (Some(_), Some(b)) => {
                self.err("type", b.span, "An array has one dimension.", "Use one array with `width * height` elements.");
                return None;
            }
            (Some(a), None) => Some(&**a),
            (None, b) => b,
        };
        let Some(e) = len else { return Some(Ty::of(t.base)) };
        let v = self.typed(e, Ty::INT)?;
        let max = MAX_COMPONENTS / Ty::of(t.base).width();
        match fold(&v, self.lib).map(|b| b[0] as i32) {
            Some(n) if n >= 1 && n as usize <= max => Some(Ty { base: t.base, len: n as u16 }),
            Some(n) => {
                self.err("array-length", e.span, format!("An array cannot have {n} elements."), format!("The length must be from 1 to {max}."));
                None
            }
            None => {
                self.err(
                    "not-constant",
                    e.span,
                    "The length of an array must be a constant.",
                    "Use the largest possible length, for example `float w[64];`.",
                );
                None
            }
        }
    }

    fn typed(&mut self, e: &ast::Expr<'s>, want: Ty) -> Option<Expr> {
        let v = self.expr(e)?;
        self.coerce(v, want, e.span)
    }

    /// Converts a value to the type that a statement needs. Only `int` to `float` is automatic.
    fn coerce(&mut self, e: Expr, want: Ty, span: Span) -> Option<Expr> {
        if e.ty == want {
            return Some(e);
        }
        if e.ty.base == Base::Int && want.base == Base::Float && e.ty.len == want.len {
            return Some(to_float(e));
        }
        let hint = match (want, e.ty) {
            (Ty::INT, Ty::FLOAT | Ty::BOOL) => "Write `int(…)`.".into(),
            (Ty::FLOAT, Ty::BOOL) => "Write `float(…)`.".into(),
            (Ty::BOOL, _) => "Compare the value, for example `x > 0.0`.".into(),
            (Ty::VEC4, Ty::VEC3) => "Add the alpha channel, for example `vec4(rgb, 1.0)`.".into(),
            (Ty::VEC3, Ty::VEC4) => "Add `.rgb`.".into(),
            (Ty::VEC2, Ty::VEC3 | Ty::VEC4) => "Add `.xy`.".into(),
            (Ty::FLOAT, t) if t.is_vector() => "Select one component, for example `.x`, or use `luma(rgb)` or `length(v)`.".into(),
            (w, Ty::FLOAT | Ty::INT) if w.is_vector() => format!("Write `{w}(…)`."),
            _ => String::new(),
        };
        self.err("type", span, format!("This is a `{}`, but the program needs a `{want}` here.", e.ty), hint);
        None
    }

    fn components(&mut self, ty: Ty, member: &ast::Name<'s>) -> Option<Vec<u16>> {
        if !ty.is_vector() {
            let hint = if ty == Ty::MAT3 { "Use an index, for example `m[0]` for the first column." } else { NO_HINT };
            self.err("bad-swizzle", member.span, format!("A `{ty}` has no component `.{}`.", member.text), hint);
            return None;
        }
        match swizzle(member.text, ty.width()) {
            Ok(list) => Some(list),
            Err(message) => {
                self.err("bad-swizzle", member.span, message, SWIZZLE_HINT);
                None
            }
        }
    }

    /// The number and the type of the parts that an index selects.
    fn parts(&mut self, ty: Ty, span: Span) -> Option<(usize, Ty)> {
        if ty.is_array() {
            return Some((ty.len as usize, ty.element()));
        }
        if ty == Ty::MAT3 {
            return Some((3, Ty::VEC3));
        }
        if ty.is_vector() {
            return Some((ty.width(), Ty::FLOAT));
        }
        self.err("type", span, format!("A `{ty}` has no elements."), "Only arrays, vectors and matrices have an index.");
        None
    }

    fn index(&mut self, e: Expr, count: usize, span: Span) -> Option<Expr> {
        let e = self.coerce(e, Ty::INT, span)?;
        if let Some(bits) = fold(&e, self.lib) {
            let i = bits[0] as i32;
            if i < 0 || i as usize >= count {
                self.err("index-range", span, format!("The index {i} is outside of the range 0 to {}.", count - 1), NO_HINT);
                return None;
            }
            return Some(Expr::int(i));
        }
        Some(e)
    }

    // --- Names -------------------------------------------------------------------------

    fn local(&self, name: &str) -> Option<u16> {
        self.body.scopes.iter().rev().find_map(|s| s.get(name).copied())
    }

    fn unknown_name(&mut self, name: &str, span: Span) {
        let hint = if name == "color" {
            "`color` exists only in a pass. Give the color to the function as an argument.".to_string()
        } else if let Some(h) = builtins::foreign_name(name) {
            h.to_string()
        } else {
            let mut names: Vec<&str> = self.body.scopes.iter().flat_map(|s| s.keys().copied()).collect();
            names.extend(self.symbols.keys().copied());
            names.sort_unstable();
            names.extend(builtins::DOCS.iter().filter(|d| d.class != Class::Function).map(|d| d.name));
            similar(name, names).map(|n| format!("Did you mean `{n}`?")).unwrap_or_default()
        };
        let short: String = name.chars().take(60).collect();
        self.err("unknown-name", span, format!("The name `{short}` is not defined."), hint);
    }

    fn name(&mut self, name: &'s str, span: Span) -> Option<Expr> {
        if let Some(id) = self.local(name) {
            let v = &mut self.body.vars[id as usize];
            v.read = true;
            let ty = v.ty;
            return Some(match &v.value {
                Some(bits) => Expr::new(ty, ExprKind::Const(bits.clone())),
                None => Expr::var(ty, id),
            });
        }
        if let Some(a) = self.axes.iter().find(|a| a.0 == name) {
            return Some(Expr::new(Ty::INT, ExprKind::Input(vec![a.1])));
        }
        if let Some(symbol) = self.symbols.get(name) {
            self.used.insert(name);
            return match symbol.clone() {
                Symbol::Param(i) => {
                    let ty = self.out.params[i as usize].ty();
                    Some(Expr::new(ty, ExprKind::Input((0..ty.size() as u8).map(|c| Input::Param(i, c)).collect())))
                }
                Symbol::Global(_, ty, Some(bits)) => Some(Expr::new(ty, ExprKind::Const(bits))),
                Symbol::Global(i, ty, None) => Some(Expr::new(ty, ExprKind::Global(i))),
                Symbol::Image(_) => {
                    self.err("type", span, format!("`{name}` is an image."), format!("Write `{name}(coord)` to read a pixel."));
                    None
                }
                Symbol::Kernel(_) => {
                    self.err("type", span, format!("`{name}` is a kernel."), format!("Write `convolve({name})`."));
                    None
                }
            };
        }
        let input = |ty: Ty, list: &[Input]| Some(Expr::new(ty, ExprKind::Input(list.to_vec())));
        let varying = matches!(name, "coord" | "uv");
        if varying && matches!(self.context, Context::Constant | Context::Kernel) {
            self.err("not-constant", span, format!("`{name}` is different for each pixel, so it is not possible here."), NO_HINT);
            return None;
        }
        match name {
            "coord" => Some(Expr::coord()),
            "uv" => {
                let size = Expr::new(Ty::VEC2, ExprKind::Input(vec![Input::SizeX, Input::SizeY]));
                // The compiler moves the division out of the pixel loop.
                let inverse = Expr::map(Ty::VEC2, Op::DivF, vec![Expr::float(1.0), size]);
                Some(Expr::map(Ty::VEC2, Op::MulF, vec![Expr::coord(), inverse]))
            }
            "size" => input(Ty::VEC2, &[Input::SizeX, Input::SizeY]),
            "time" => input(Ty::FLOAT, &[Input::Time]),
            "seed" => input(Ty::INT, &[Input::Seed]),
            "foreground" => input(Ty::VEC4, &[0, 1, 2, 3].map(Input::Foreground)),
            "background" => input(Ty::VEC4, &[0, 1, 2, 3].map(Input::Background)),
            "origin" => input(Ty::VEC2, &[Input::OriginX, Input::OriginY]),
            "pixelScale" => input(Ty::FLOAT, &[Input::PixelScale]),
            "PI" => Some(Expr::float(std::f32::consts::PI)),
            "TAU" => Some(Expr::float(std::f32::consts::TAU)),
            "E" => Some(Expr::float(std::f32::consts::E)),
            _ if self.functions.contains_key(name) || builtins::doc(name).is_some_and(|d| d.class == Class::Function) => {
                self.err("type", span, format!("`{name}` is a function."), "Add the arguments in parentheses.");
                None
            }
            _ => {
                self.unknown_name(name, span);
                None
            }
        }
    }

    /// The image with this name, or `None` if the name is not an image.
    fn image_named(&mut self, name: &'s str) -> Option<Image> {
        match name {
            "src" => Some(Image::Source),
            "original" => Some(Image::Original),
            _ => match self.symbols.get(name) {
                Some(Symbol::Image(i)) => {
                    self.used.insert(name);
                    Some(*i)
                }
                _ => None,
            },
        }
    }

    fn image(&mut self, e: Option<&ast::Expr<'s>>, span: Span) -> Option<Image> {
        if let Some(ast::Expr { kind: ast::ExprKind::Name(name), .. }) = e {
            if let Some(i) = self.image_named(name) {
                return Some(i);
            }
        }
        let mut names: Vec<&str> = self.symbols.iter().filter(|s| matches!(s.1, Symbol::Image(_))).map(|s| *s.0).collect();
        names.sort_unstable();
        let list = ["src", "original"].into_iter().chain(names).map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ");
        self.err(
            "unknown-image",
            e.map_or(span, |e| e.span),
            "This is not the name of an image.",
            format!("The images are {list}. Declare another image with `texture name;`."),
        );
        None
    }

    // --- Expressions -------------------------------------------------------------------

    fn expr(&mut self, e: &ast::Expr<'s>) -> Option<Expr> {
        match &e.kind {
            ast::ExprKind::Bad => None,
            ast::ExprKind::Int(v) => Some(Expr::int(*v)),
            ast::ExprKind::Float(v) => Some(Expr::float(*v)),
            ast::ExprKind::Bool(v) => Some(Expr::bool(*v)),
            ast::ExprKind::Color(c) => Some(Expr::new(Ty::VEC4, ExprKind::Const(c.map(|v| (v as f32 / 255.0).to_bits()).to_vec()))),
            ast::ExprKind::Str(_) => {
                self.err("type", e.span, "A text is not a value.", "A text is only possible as the mode of `blend`.");
                None
            }
            ast::ExprKind::Name(name) => self.name(name, e.span),
            ast::ExprKind::Unary(op, a) => {
                let v = self.expr(a)?;
                let ty = v.ty;
                let op = match (*op, ty.kind()) {
                    _ if ty.is_array() => None,
                    ("+", Kind::F | Kind::I) => return Some(v),
                    ("-", Kind::F) => Some(Op::NegF),
                    ("-", Kind::I) => Some(Op::NegI),
                    ("~", Kind::I) => Some(Op::NotI),
                    ("!", Kind::B) => Some(Op::NotB),
                    _ => None,
                };
                match op {
                    Some(op) => Some(map(ty, op, vec![v])),
                    None => {
                        let symbol = if let ast::ExprKind::Unary(s, _) = &e.kind { s } else { "" };
                        self.err("type", e.span, format!("The operator `{symbol}` does not work on a `{ty}`."), NO_HINT);
                        None
                    }
                }
            }
            ast::ExprKind::Binary(op, a, b) => {
                let (x, y) = (self.expr(a), self.expr(b));
                if let (ast::ExprKind::Int(n), ast::ExprKind::Int(d), "/") = (&a.kind, &b.kind, *op) {
                    if *d != 0 && n % d != 0 {
                        self.report.warn(
                            "whole-division",
                            e.span,
                            format!("The result of `{n} / {d}` is the whole number {}.", n / d),
                            format!("Write `{n}.0 / {d}.0`."),
                        );
                    }
                }
                self.binary(op, x?, y?, e.span)
            }
            ast::ExprKind::Ternary(parts) => {
                let cond = self.condition(&parts[0]);
                let (a, b) = (self.expr(&parts[1]), self.expr(&parts[2]));
                let (cond, mut a, mut b) = (cond?, a?, b?);
                if a.ty == Ty::FLOAT && b.ty == Ty::INT {
                    b = to_float(b);
                } else if a.ty == Ty::INT && b.ty == Ty::FLOAT {
                    a = to_float(a);
                }
                if a.ty != b.ty {
                    self.err("type", e.span, format!("The two values have different types: `{}` and `{}`.", a.ty, b.ty), NO_HINT);
                    return None;
                }
                if let ExprKind::Const(c) = &cond.kind {
                    return Some(if c[0] != 0 { a } else { b });
                }
                Some(Expr::new(a.ty, ExprKind::Select(Box::new([cond, a, b]))))
            }
            ast::ExprKind::Member(a, member) => {
                let v = self.expr(a)?;
                let list = self.components(v.ty, member)?;
                Some(pick(v, Ty::floats(list.len()), list))
            }
            ast::ExprKind::Method(a, method) => {
                let v = self.expr(a)?;
                if method.text == "length" && v.ty.is_array() {
                    return Some(Expr::int(v.ty.len as i32));
                }
                let hint =
                    if method.text == "length" { "Write `length(v)` for the length of a vector." } else { "An array has the function `.length()`." };
                self.err("unknown-function", method.span, format!("A `{}` has no function `{}`.", v.ty, method.text), hint);
                None
            }
            ast::ExprKind::Index(a, i) => {
                let (v, i_value) = (self.expr(a), self.expr(i));
                let (v, i_value) = (v?, i_value?);
                let (count, part) = self.parts(v.ty, a.span)?;
                let index = self.index(i_value, count, i.span)?;
                if let Some(i) = is_literal(&index) {
                    let w = part.size() as u16;
                    return Some(pick(v, part, (i as u16 * w..(i as u16 + 1) * w).collect()));
                }
                Some(Expr::new(part, ExprKind::Index(Box::new(v), Box::new(index))))
            }
            ast::ExprKind::ArrayOf(base, len, args) => {
                let values: Vec<Option<Expr>> = args.iter().map(|a| self.typed(a, Ty::of(*base))).collect();
                let values: Vec<Expr> = values.into_iter().collect::<Option<_>>()?;
                let n = values.len();
                if n == 0 || n * Ty::of(*base).width() > MAX_COMPONENTS {
                    self.err("array-length", e.span, format!("An array cannot have {n} elements."), NO_HINT);
                    return None;
                }
                if let Some(len) = len {
                    let v = self.typed(len, Ty::INT)?;
                    if fold(&v, self.lib).is_none_or(|b| b[0] as usize != n) {
                        self.err("array-length", len.span, format!("The array has {n} values."), "Use this number as the length, or write `[]`.");
                        return None;
                    }
                }
                Some(pack(Ty { base: *base, len: n as u16 }, values))
            }
            ast::ExprKind::Call(name, args) => self.call(name, args, e.span),
        }
    }

    fn binary(&mut self, op: &'static str, a: Expr, b: Expr, span: Span) -> Option<Expr> {
        let (ta, tb) = (a.ty, b.ty);
        let fail = |c: &mut Self, hint: &str| {
            c.err("type", span, format!("The operator `{op}` does not work on `{ta}` and `{tb}`."), hint);
            None
        };
        if ta.is_array() || tb.is_array() {
            return fail(self, "Work on each element, for example `a[i]`.");
        }
        let ints = ta == Ty::INT && tb == Ty::INT;
        let bools = ta == Ty::BOOL && tb == Ty::BOOL;
        let any_bool = ta == Ty::BOOL || tb == Ty::BOOL;
        match op {
            "&&" | "||" | "^^" => {
                if !bools {
                    return fail(self, "Both sides must be a `bool`, for example `x > 0.0 && y > 0.0`.");
                }
                let op = if op == "&&" {
                    Op::AndB
                } else if op == "||" {
                    Op::OrB
                } else {
                    Op::XorB
                };
                Some(map(Ty::BOOL, op, vec![a, b]))
            }
            "&" | "|" | "^" | "<<" | ">>" => {
                if !ints {
                    return fail(self, if bools { "Use `&&`, `||` or `^^`." } else { "Both sides must be an `int`." });
                }
                let op = match op {
                    "&" => Op::AndI,
                    "|" => Op::OrI,
                    "^" => Op::XorI,
                    "<<" => Op::ShlI,
                    _ => Op::ShrI,
                };
                Some(map(Ty::INT, op, vec![a, b]))
            }
            "<" | ">" | "<=" | ">=" => {
                if any_bool || !ta.is_scalar() || !tb.is_scalar() {
                    return fail(self, "Compare two numbers, for example one component `.x`.");
                }
                let (a, b) = if matches!(op, ">" | ">=") { (b, a) } else { (a, b) };
                let strict = matches!(op, "<" | ">");
                if ints {
                    return Some(map(Ty::BOOL, if strict { Op::LtI } else { Op::LeI }, vec![a, b]));
                }
                Some(map(Ty::BOOL, if strict { Op::LtF } else { Op::LeF }, vec![to_float(a), to_float(b)]))
            }
            "==" | "!=" => {
                let equal = op == "==";
                if bools || ints {
                    // The two `bool` values have the same bits only if they are equal.
                    return Some(map(Ty::BOOL, if equal { Op::EqI } else { Op::NeI }, vec![a, b]));
                }
                if any_bool || ta.size() != tb.size() {
                    return fail(self, "Both sides must have the same type.");
                }
                let (a, b) = (to_float(a), to_float(b));
                if ta.size() == 1 {
                    return Some(map(Ty::BOOL, if equal { Op::EqF } else { Op::NeF }, vec![a, b]));
                }
                let same = Expr::new(Ty::BOOL, ExprKind::Func(Func::Equal, vec![a, b]));
                Some(if equal { same } else { map(Ty::BOOL, Op::NotB, vec![same]) })
            }
            _ => {
                if any_bool {
                    return fail(self, "Convert the `bool` with `float(…)`.");
                }
                if ints {
                    let op = match op {
                        "+" => Op::AddI,
                        "-" => Op::SubI,
                        "*" => Op::MulI,
                        "/" => Op::DivI,
                        _ => Op::RemI,
                    };
                    return Some(map(Ty::INT, op, vec![a, b]));
                }
                let (a, b) = (to_float(a), to_float(b));
                let (na, nb) = (ta.size(), tb.size());
                let f = match op {
                    "+" => Op::AddF,
                    "-" => Op::SubF,
                    "*" => Op::MulF,
                    "/" => Op::DivF,
                    _ => return fail(self, "Use `mod(a, b)` for numbers with a fraction."),
                };
                let func = match (ta, tb) {
                    (Ty::MAT3, Ty::MAT3) if op == "*" => Some((Func::MatMat, Ty::MAT3)),
                    (Ty::MAT3, Ty::VEC3) if op == "*" => Some((Func::MatVec, Ty::VEC3)),
                    (Ty::VEC3, Ty::MAT3) if op == "*" => Some((Func::VecMat, Ty::VEC3)),
                    _ => None,
                };
                if let Some((func, ty)) = func {
                    return Some(Expr::new(ty, ExprKind::Func(func, vec![a, b])));
                }
                if na != nb && na != 1 && nb != 1 {
                    return fail(self, "Both sides must have the same number of components.");
                }
                Some(map(Ty::floats(na.max(nb)), f, vec![a, b]))
            }
        }
    }

    // --- Calls -------------------------------------------------------------------------

    fn position(&mut self, args: &[ast::Expr<'s>], span: Span) -> Option<Expr> {
        match args {
            [] => Some(Expr::coord()),
            [p] => self.typed(p, Ty::VEC2),
            [x, y] => {
                let (x, y) = (self.typed(x, Ty::FLOAT), self.typed(y, Ty::FLOAT));
                Some(pack(Ty::VEC2, vec![x?, y?]))
            }
            _ => {
                self.err("arguments", span, "A position is one `vec2`.", "Write for example `src(coord + vec2(1.0, 0.0))`.");
                None
            }
        }
    }

    fn sample(&mut self, image: Image, nearest: bool, pos: Expr, span: Span) -> Option<Expr> {
        if matches!(self.context, Context::Constant | Context::Kernel) {
            self.err("not-constant", span, "A constant or a kernel cannot read an image.", NO_HINT);
            return None;
        }
        Some(Expr::new(Ty::VEC4, ExprKind::Sample { image, nearest, pos: Box::new(pos), span }))
    }

    /// Functions whose arguments are names or texts. Returns `None` for other functions.
    fn special(&mut self, name: &ast::Name<'s>, args: &[ast::Expr<'s>], span: Span) -> Option<Option<Expr>> {
        if let Some(image) = self.image_named(name.text) {
            let pos = self.position(args, span);
            return Some(pos.and_then(|p| self.sample(image, false, p, span)));
        }
        let rest = args.get(1..).unwrap_or(&[]);
        Some(match name.text {
            "srcNearest" => {
                let pos = self.position(args, span);
                pos.and_then(|p| self.sample(Image::Source, true, p, span))
            }
            "tex" | "texNearest" => {
                let (image, pos) = (self.image(args.first(), span), self.position(rest, span));
                (|| self.sample(image?, name.text == "texNearest", pos?, span))()
            }
            "fetch" => {
                let image = self.image(args.first(), span);
                let [x, y] = rest else {
                    self.err("arguments", span, "`fetch` needs an image, a column and a row.", "Write for example `fetch(src, 0, 0)`.");
                    return Some(None);
                };
                let center = |c: &mut Self, e| Some(map(Ty::FLOAT, Op::AddF, vec![to_float(c.typed(e, Ty::INT)?), Expr::float(0.5)]));
                let (x, y) = (center(self, x), center(self, y));
                (|| self.sample(image?, true, pack(Ty::VEC2, vec![x?, y?]), span))()
            }
            "texSize" => self.image(args.first(), span).map(|i| Expr::new(Ty::VEC2, ExprKind::ImageSize(i, span))),
            "convolve" | "convolveX" | "convolveY" => self.convolve(name.text, args, span),
            "blend" => self.blend(args, span),
            _ => return None,
        })
    }

    fn convolve(&mut self, function: &str, args: &[ast::Expr<'s>], span: Span) -> Option<Expr> {
        let kernel = match args.first() {
            Some(ast::Expr { kind: ast::ExprKind::Name(n), .. }) => match self.symbols.get(n) {
                Some(Symbol::Kernel(k)) => Some(*k),
                _ => None,
            },
            _ => None,
        };
        let Some(kernel) = kernel else {
            let at = args.first().map_or(span, |a| a.span);
            self.err(
                "unknown-kernel",
                at,
                format!("The first argument of `{function}` must be the name of a kernel."),
                "Declare a kernel, for example `kernel soft normalized = { 1, 2, 1 };`.",
            );
            return None;
        };
        let mut rest = &args[1..];
        let mut image = Image::Source;
        if let Some(ast::Expr { kind: ast::ExprKind::Name(n), .. }) = rest.first() {
            if self.local(n).is_none() {
                if let Some(i) = self.image_named(n) {
                    image = i;
                    rest = &rest[1..];
                }
            }
        }
        let pos = self.position(rest, span)?;
        let flat = match &self.out.kernels[kernel as usize].shape {
            KernelShape::Table { w, h, .. } => (*w == 1 || *h == 1).then_some(if *h == 1 { Axis::X } else { Axis::Y }),
            KernelShape::Formula { radius, .. } => (radius.len() == 1).then_some(Axis::X),
        };
        let axis = match (function, flat) {
            ("convolveX", Some(_)) => Axis::X,
            ("convolveY", Some(_)) => Axis::Y,
            ("convolve", Some(a)) => a,
            ("convolve", None) => Axis::Both,
            _ => {
                self.err(
                    "bad-kernel",
                    args[0].span,
                    format!("`{function}` needs a kernel with one row."),
                    "Use `convolve` for a kernel with rows and columns.",
                );
                return None;
            }
        };
        if matches!(self.context, Context::Constant | Context::Kernel) {
            self.err("not-constant", span, "A constant or a kernel cannot read an image.", NO_HINT);
            return None;
        }
        Some(Expr::new(Ty::VEC4, ExprKind::Convolve { kernel, axis, image, pos: Box::new(pos), span }))
    }

    fn blend(&mut self, args: &[ast::Expr<'s>], span: Span) -> Option<Expr> {
        let [mode, base, top] = args else {
            self.err("arguments", span, "`blend` needs a mode and two colors.", "Write for example `blend(\"multiply\", base, top)`.");
            return None;
        };
        let (base_value, top_value) = (self.expr(base), self.expr(top));
        let ast::ExprKind::Str(text) = mode.kind else {
            self.err("type", mode.span, "The blend mode must be a text.", "Write for example `\"multiply\"`.");
            return None;
        };
        let names = || BLEND_MODES.iter().map(|m| m.1).filter(|n| *n != "passThrough" && *n != "dissolve");
        let Some(found) = names().find(|n| n.eq_ignore_ascii_case(text)) else {
            let hint =
                similar(text, names()).map_or("Use a mode of the layers, for example \"overlay\".".into(), |n| format!("Did you mean \"{n}\"?"));
            self.err("unknown-mode", mode.span, format!("The blend mode \"{}\" does not exist.", text.chars().take(40).collect::<String>()), hint);
            return None;
        };
        let (a, b) = (base_value?, top_value?);
        if a.ty != b.ty || !matches!(a.ty, Ty::VEC3 | Ty::VEC4) {
            self.err("type", span, format!("`blend` needs two `vec4` or two `vec3`, but this call has `{}` and `{}`.", a.ty, b.ty), NO_HINT);
            return None;
        }
        let rgb = |e: &Expr| if e.ty == Ty::VEC4 { pick(e.clone(), Ty::VEC3, vec![0, 1, 2]) } else { e.clone() };
        let function = format!("blend_{found}");
        let mixed = self.apply(&function, vec![rgb(&a), rgb(&b)], span)?;
        if a.ty == Ty::VEC3 {
            return Some(mixed);
        }
        self.apply("blend_over", vec![a, b, mixed], span)
    }

    /// Calls a function of the library.
    fn apply(&mut self, name: &str, args: Vec<Expr>, span: Span) -> Option<Expr> {
        let ids = self.lib.names.get(name).cloned().unwrap_or_default();
        self.overload(&ids, args, span).ok()
    }

    fn function_at(&self, id: u16) -> &Function {
        let first = self.lib.functions.len();
        if (id as usize) < first { &self.lib.functions[id as usize] } else { &self.out.functions[id as usize - first] }
    }

    /// Selects the function with the fewest conversions. Gives the arguments back if no function
    /// accepts them.
    fn overload(&mut self, ids: &[u16], args: Vec<Expr>, span: Span) -> Result<Expr, Vec<Expr>> {
        let cost = |id: u16| -> Option<usize> {
            let f = self.function_at(id);
            if f.args != args.len() {
                return None;
            }
            f.vars.iter().zip(&args).map(|(want, a)| if a.ty == *want { Some(0) } else { (a.ty == Ty::INT && *want == Ty::FLOAT).then_some(1) }).sum()
        };
        let best = ids.iter().filter_map(|id| cost(*id).map(|c| (c, *id))).min();
        let Some((_, id)) = best else { return Err(args) };
        let f = self.function_at(id);
        let ret = f.ret;
        let wants: Vec<Ty> = f.vars[..f.args].to_vec();
        let args = args.into_iter().zip(wants).map(|(a, want)| if a.ty == want { a } else { to_float(a) }).collect();
        let first = self.lib.functions.len();
        if let (Some(current), true) = (self.current, id as usize >= first) {
            self.calls[current].push((id - first as u16, span));
        }
        Ok(Expr::new(ret, ExprKind::Call(id, args, span)))
    }

    fn call(&mut self, name: &ast::Name<'s>, args: &[ast::Expr<'s>], span: Span) -> Option<Expr> {
        if let Some(base) = type_named(name.text) {
            return self.construct(Ty::of(base), args, span);
        }
        if self.local(name.text).is_some() {
            self.err("type", name.span, format!("`{}` is a variable, not a function.", name.text), NO_HINT);
            return None;
        }
        let own = self.functions.get(name.text).cloned().unwrap_or_default();
        if own.is_empty() {
            if let Some(result) = self.special(name, args, span) {
                return result;
            }
        }
        let values: Vec<Option<Expr>> = args.iter().map(|a| self.expr(a)).collect();
        let mut values: Vec<Expr> = values.into_iter().collect::<Option<_>>()?;
        if !own.is_empty() {
            if matches!(self.context, Context::Constant | Context::Kernel) {
                self.err("not-constant", span, "A global constant or a kernel cannot call a function of the program.", NO_HINT);
                return None;
            }
            match self.overload(&own, values, span) {
                Ok(e) => return Some(e),
                Err(v) => values = v,
            }
        }
        if !name.text.starts_with("blend_") || self.lib.functions.is_empty() {
            let ids = self.lib.names.get(name.text).cloned().unwrap_or_default();
            match self.overload(&ids, values, span) {
                Ok(e) => return Some(e),
                Err(v) => values = v,
            }
        }
        let types = values.iter().map(|v| v.ty.to_string()).collect::<Vec<_>>().join(", ");
        if let Some(e) = self.builtin(name.text, values) {
            return Some(e);
        }
        let wrong = format!("`{}` does not accept the arguments ({types}).", name.text);
        if !own.is_empty() {
            let forms: Vec<String> = own
                .iter()
                .map(|id| {
                    let f = self.function_at(*id);
                    format!("`{}({})`", f.name, f.vars[..f.args].iter().map(Ty::to_string).collect::<Vec<_>>().join(", "))
                })
                .collect();
            self.err("arguments", span, wrong, format!("The program has {}.", forms.join(" and ")));
        } else if let Some(d) = builtins::doc(name.text).filter(|d| d.class == Class::Function) {
            let t = if d.form.contains("T ") { " `T` is a float, vec2, vec3 or vec4." } else { "" };
            self.err("arguments", span, wrong, format!("The function is `{}`.{t}", d.form));
        } else if self.symbols.contains_key(name.text) || builtins::doc(name.text).is_some() {
            self.err("type", name.span, format!("`{}` is not a function.", name.text), NO_HINT);
        } else {
            let hint = builtins::foreign_function(name.text).map(String::from).or_else(|| {
                let mut names: Vec<&str> = self.functions.keys().copied().chain(TYPES.iter().map(|t| t.0)).collect();
                names.sort_unstable();
                names.extend(builtins::DOCS.iter().filter(|d| d.class == Class::Function).map(|d| d.name));
                similar(name.text, names).map(|n| format!("Did you mean `{n}`?"))
            });
            let short: String = name.text.chars().take(60).collect();
            self.err("unknown-function", name.span, format!("The function `{short}` does not exist."), hint.unwrap_or_default());
        }
        None
    }

    /// Functions that the compiler expands itself. Returns `None` if the arguments are wrong.
    fn builtin(&mut self, name: &str, mut args: Vec<Expr>) -> Option<Expr> {
        let numbers = args.iter().all(|a| !a.ty.is_array() && a.ty.base != Base::Bool && a.ty != Ty::MAT3);
        if let Some(m) = builtins::MAPS.iter().find(|m| m.name == name && m.args == args.len()) {
            if !numbers {
                return None;
            }
            if let (Some(op), true) = (m.int, args.iter().all(|a| a.ty == Ty::INT)) {
                return Some(map(Ty::INT, op, args));
            }
            let n = args.iter().map(|a| a.ty.size()).max().unwrap_or(1);
            if args.iter().any(|a| a.ty.size() != 1 && a.ty.size() != n) {
                return None;
            }
            return Some(map(Ty::floats(n), m.float, args.into_iter().map(to_float).collect()));
        }
        let func = |ty: Ty, f: Func, args: Vec<Expr>| Some(Expr::new(ty, ExprKind::Func(f, args)));
        if let (1, Some(Ty::MAT3)) = (args.len(), args.first().map(|a| a.ty)) {
            return match name {
                "transpose" => func(Ty::MAT3, Func::Transpose, args),
                "determinant" => func(Ty::FLOAT, Func::Determinant, args),
                "inverse" => func(Ty::MAT3, Func::Inverse, args),
                _ => None,
            };
        }
        if !numbers || args.is_empty() {
            return None;
        }
        args = args.into_iter().map(to_float).collect();
        let ty = args[0].ty;
        let same = args.iter().all(|a| a.ty == ty);
        match (name, args.len()) {
            ("radians", 1) => Some(map(ty, Op::MulF, vec![args.remove(0), Expr::float(std::f32::consts::PI / 180.0)])),
            ("degrees", 1) => Some(map(ty, Op::MulF, vec![args.remove(0), Expr::float(180.0 / std::f32::consts::PI)])),
            ("length", 1) => func(Ty::FLOAT, Func::Length, args),
            ("normalize", 1) => func(ty, Func::Normalize, args),
            ("distance", 2) if same => func(Ty::FLOAT, Func::Distance, args),
            ("dot", 2) if same => func(Ty::FLOAT, Func::Dot, args),
            ("reflect", 2) if same => func(ty, Func::Reflect, args),
            ("cross", 2) if same && ty == Ty::VEC3 => func(ty, Func::Cross, args),
            ("rotate", 2) if ty == Ty::VEC2 && args[1].ty == Ty::FLOAT => func(ty, Func::Rotate, args),
            ("hash", 1) => func(Ty::FLOAT, Func::Hash, args),
            ("hash2", 1) => func(Ty::VEC2, Func::Hash, args),
            ("hash3", 1) => func(Ty::VEC3, Func::Hash, args),
            ("hash4", 1) => func(Ty::VEC4, Func::Hash, args),
            ("snoise", 1) if ty != Ty::VEC4 => func(Ty::FLOAT, Func::Noise, args),
            ("noise", 1) if ty != Ty::VEC4 => {
                let n = Expr::new(Ty::FLOAT, ExprKind::Func(Func::Noise, args));
                Some(map(Ty::FLOAT, Op::MadF, vec![n, Expr::float(0.5), Expr::float(0.5)]))
            }
            _ => None,
        }
    }

    /// Conversions and constructors such as `float(x)`, `vec3(rg, 0.5)` and `mat3(1.0)`.
    fn construct(&mut self, ty: Ty, args: &[ast::Expr<'s>], span: Span) -> Option<Expr> {
        let values: Vec<Option<Expr>> = args.iter().map(|a| self.expr(a)).collect();
        let mut values: Vec<Expr> = values.into_iter().collect::<Option<_>>()?;
        if let Some(i) = values.iter().position(|v| v.ty.is_array() || (v.ty == Ty::MAT3 && ty != Ty::MAT3)) {
            let from = values[i].ty;
            self.err("type", args[i].span, format!("The program cannot convert a `{from}` to a `{ty}`."), NO_HINT);
            return None;
        }
        if ty.is_scalar() {
            let [_] = values[..] else {
                self.err("arguments", span, format!("`{ty}(…)` needs one value."), NO_HINT);
                return None;
            };
            let v = values.remove(0);
            if !v.ty.is_scalar() {
                self.err("type", span, format!("The program cannot convert a `{}` to a `{ty}`.", v.ty), "Select one component, for example `.x`.");
                return None;
            }
            let op = match (v.ty.kind(), ty.kind()) {
                (Kind::I, Kind::F) => Op::IntToF,
                (Kind::B, Kind::F) => Op::BoolToF,
                (Kind::F, Kind::I) => Op::FToInt,
                (Kind::B, Kind::I) => Op::BoolToInt,
                (Kind::F, Kind::B) => return Some(map(ty, Op::NeF, vec![v, Expr::float(0.0)])),
                (Kind::I, Kind::B) => return Some(map(ty, Op::NeI, vec![v, Expr::int(0)])),
                _ => return Some(v),
            };
            return Some(map(ty, op, vec![v]));
        }
        let values: Vec<Expr> = values.into_iter().map(to_float).collect();
        let n = ty.size();
        let total: usize = values.iter().map(|v| v.ty.size()).sum();
        match &values[..] {
            [one] if one.ty == ty => return values.into_iter().next(),
            [one] if one.ty == Ty::FLOAT && ty == Ty::MAT3 => {
                let zero = Expr::float(0.0);
                return Some(pack(ty, (0..9).map(|i| if i % 4 == 0 { one.clone() } else { zero.clone() }).collect()));
            }
            [one] if one.ty == Ty::FLOAT => return Some(pack(ty, vec![one.clone(); n])),
            [one] if one.ty.is_vector() && one.ty.size() > n => return Some(pick(one.clone(), ty, (0..n as u16).collect())),
            _ => {}
        }
        if total != n {
            self.err(
                "arguments",
                span,
                format!("`{ty}(…)` needs {n} components, but the arguments have {total}."),
                format!("One value sets all components, for example `{ty}(1.0)`."),
            );
            return None;
        }
        Some(pack(ty, values))
    }
}
