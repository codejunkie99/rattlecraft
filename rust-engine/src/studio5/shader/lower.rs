//! Converts a checked program to operations on single components.
//!
//! The converter puts the body of each function in the place of its call. A result of an
//! operation is a value that never changes. Only a slot, which holds one component of a
//! variable, can change. While it reads the program, the converter
//! - calculates constant operations,
//! - uses a value again if the same operation is already available,
//! - moves an operation out of a loop, a row or the complete image if its operands allow it.

use std::collections::HashMap;

use super::diag::Span;
use super::hir::*;
use super::ops::{Kind, Op};

/// The largest number of nodes for one pass.
const MAX_NODES: usize = 60_000;
/// The largest number of steps of the converter. Functions that call functions two times can
/// need a very long time also if the result is small.
const MAX_WORK: usize = 3_000_000;
const MAX_NESTING: usize = 128;
const MAX_CALLS: usize = 64;
const MAX_RECURSION: usize = 3000;

pub type V = u32;
pub type Id = u32;
/// Marks an operand that the operation does not use.
pub const NONE: V = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Def {
    Const(u32),
    Input(Input),
    Node(Id),
}

#[derive(Clone, Copy, Debug)]
pub struct Val {
    pub kind: Kind,
    pub def: Def,
    /// 0: one value for the pass. 1: one value for a row. 2: different for each pixel.
    /// 3: not known yet.
    pub level: u8,
    /// The number of the open block that has the definition.
    depth: u32,
}

/// The slots of one variable. Each slot holds one component.
#[derive(Clone, Copy, Debug)]
pub struct Group {
    pub first: Id,
    pub len: u32,
    /// The region that declares the variable.
    pub region: Id,
    /// True if the program uses an index that is not a constant.
    pub dynamic: bool,
}

/// A part of the program that can run for some of the pixels only.
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub parent: Id,
    /// True if `break`, `continue` or `return` can leave this region.
    pub target: bool,
}

pub type Block = Vec<Id>;

#[derive(Clone, Debug)]
pub enum Node {
    Op {
        op: Op,
        d: V,
        args: [V; 3],
    },
    Load {
        d: V,
        slot: Id,
    },
    Set {
        slot: Id,
        v: V,
        region: Id,
    },
    /// Reads slot `offset + stride * index` of a group.
    Get {
        d: V,
        group: Id,
        offset: u32,
        stride: u32,
        index: V,
    },
    Put {
        group: Id,
        offset: u32,
        stride: u32,
        index: V,
        v: V,
        region: Id,
    },
    Sample {
        d: [V; 4],
        image: u16,
        nearest: bool,
        x: V,
        y: V,
    },
    Convolve {
        d: [V; 4],
        kernel: u16,
        axis: Axis,
        image: u16,
        x: V,
        y: V,
    },
    If {
        cond: V,
        then: Block,
        els: Block,
        then_region: Id,
        els_region: Id,
    },
    /// `init` runs once. `head` runs before each test of the condition.
    Loop {
        region: Id,
        init: Block,
        head: Block,
        cond: Option<V>,
        inner: Id,
        body: Block,
        step: Block,
        span: Span,
    },
    /// The body of a function with more than one `return`.
    Scope {
        region: Id,
        body: Block,
    },
    Leave {
        target: Id,
        region: Id,
    },
}

/// The operations of one pass.
#[derive(Default)]
pub struct Lir {
    pub vals: Vec<Val>,
    /// The group of each slot.
    pub slots: Vec<Id>,
    pub groups: Vec<Group>,
    pub regions: Vec<Region>,
    pub nodes: Vec<Node>,
    /// Runs once for the pass.
    pub setup: Block,
    /// Runs once for each row.
    pub row: Block,
    /// Runs for each batch of pixels.
    pub batch: Block,
    pub outputs: Vec<V>,
    pub images: Vec<Image>,
}

#[derive(Debug)]
pub struct LowerError {
    pub code: &'static str,
    pub span: Span,
    pub message: String,
    pub hint: String,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Op(Op, [V; 3]),
    Get(Id, u32, V, u32),
    Sample(u16, bool, V, V),
    Convolve(u16, Axis, u16, V, V),
}

/// A block that the converter has not finished.
struct Open {
    region: Id,
    nodes: Block,
    /// Operations do not move out of a branch, because the branch can be a rare case.
    branch: bool,
    keys: Vec<Key>,
    log: usize,
}

/// The variables of a function that the converter expands at the moment.
struct Frame {
    /// The first slot and the type of each variable.
    vars: Vec<(Id, Ty)>,
    /// The slots for the result and the region that `return` leaves.
    ret: Option<(Id, Id)>,
    /// Targets of `break` and `continue`.
    loops: Vec<(Id, Id)>,
    result: Vec<V>,
}

struct Builder<'a> {
    lib: &'a [Function],
    program: &'a Program,
    pass: usize,
    out: Lir,
    consts: HashMap<(Kind, u32), V>,
    inputs: HashMap<Input, V>,
    values: HashMap<Key, V>,
    open: Vec<Open>,
    /// The value of each slot, if it is known at this point.
    known: Vec<Option<V>>,
    log: Vec<(Id, Option<V>)>,
    /// Changes with each write to a group.
    versions: Vec<u32>,
    tick: u32,
    frames: Vec<Frame>,
    globals: Vec<Vec<V>>,
    tables: HashMap<Vec<u32>, Id>,
    /// The place of the call, while the converter reads a function of the library.
    site: Option<Span>,
    work: usize,
    recursion: usize,
    error: Option<LowerError>,
}

/// The value of an expression without inputs and variables.
pub fn fold(e: &Expr, lib: &super::check::Library) -> Option<Vec<u32>> {
    if let ExprKind::Const(v) = &e.kind {
        return Some(v.clone());
    }
    if !is_constant(e, lib.functions.len()) {
        return None;
    }
    let program = Program::default();
    let mut b = Builder::new(&program, &lib.functions, 0);
    let vals = b.expr(e);
    if b.error.is_some() {
        return None;
    }
    vals.iter().map(|v| b.bits(*v)).collect()
}

fn is_constant(e: &Expr, lib: usize) -> bool {
    match &e.kind {
        ExprKind::Const(_) => true,
        ExprKind::Map(_, a) | ExprKind::Func(_, a) | ExprKind::Pack(a) => a.iter().all(|e| is_constant(e, lib)),
        ExprKind::Call(id, a, _) => (*id as usize) < lib && a.iter().all(|e| is_constant(e, lib)),
        ExprKind::Pick(a, _) => is_constant(a, lib),
        ExprKind::Index(a, b) => is_constant(a, lib) && is_constant(b, lib),
        ExprKind::Select(p) => p.iter().all(|e| is_constant(e, lib)),
        _ => false,
    }
}

/// Converts one pass. The outputs are the 4 channels of the result.
pub fn lower_pass(program: &Program, lib: &[Function], pass: usize) -> Result<Lir, LowerError> {
    let mut b = Builder::new(program, lib, pass);
    let p = &program.passes[pass];
    b.load_globals();
    b.out.outputs = b.body(&p.vars, &p.body, Vec::new(), Ty::VEC4);
    b.finish()
}

/// Converts a list of expressions that depend only on the parameters.
pub fn lower_values(program: &Program, lib: &[Function], list: &[Expr]) -> Result<Lir, LowerError> {
    let mut b = Builder::new(program, lib, 0);
    b.load_globals();
    let mut outputs = Vec::new();
    for e in list {
        outputs.extend(b.expr(e));
    }
    b.out.outputs = outputs;
    b.finish()
}

/// True if the body has one `return`, and it is the last statement.
fn simple(body: &[Stmt]) -> bool {
    fn returns(list: &[Stmt]) -> bool {
        list.iter().any(|s| match s {
            Stmt::Return(_) => true,
            Stmt::Block(b) => returns(b),
            Stmt::If { then, els, .. } => returns(then) || returns(els),
            Stmt::Loop { body, .. } => returns(body),
            _ => false,
        })
    }
    matches!(body.split_last(), Some((Stmt::Return(_), rest)) if !returns(rest))
}

impl<'a> Builder<'a> {
    fn new(program: &'a Program, lib: &'a [Function], pass: usize) -> Self {
        let mut out = Lir::default();
        out.regions.push(Region { parent: 0, target: false });
        Builder {
            lib,
            program,
            pass,
            out,
            consts: HashMap::new(),
            inputs: HashMap::new(),
            values: HashMap::new(),
            open: vec![Open { region: 0, nodes: Vec::new(), branch: false, keys: Vec::new(), log: 0 }],
            known: Vec::new(),
            log: Vec::new(),
            versions: Vec::new(),
            tick: 0,
            frames: Vec::new(),
            globals: Vec::new(),
            tables: HashMap::new(),
            site: None,
            work: 0,
            recursion: 0,
            error: None,
        }
    }

    fn finish(mut self) -> Result<Lir, LowerError> {
        if let Some(e) = self.error {
            return Err(e);
        }
        if let Some(root) = self.open.pop() {
            self.out.batch = root.nodes;
        }
        Ok(self.out)
    }

    fn load_globals(&mut self) {
        let program = self.program;
        for g in &program.globals {
            let v = self.expr(g);
            self.globals.push(v);
        }
    }

    fn fail(&mut self, code: &'static str, span: Span, message: impl Into<String>, hint: impl Into<String>) {
        if self.error.is_none() {
            self.error = Some(LowerError { code, span: self.site.unwrap_or(span), message: message.into(), hint: hint.into() });
        }
    }

    fn too_complex(&mut self) {
        let span = self.program.passes.get(self.pass).map_or(Span::default(), |p| p.span);
        self.site = None;
        self.fail(
            "too-complex",
            span,
            "The program is too large after the compiler has expanded all functions.",
            "Use loops, or split the work into more passes.",
        );
    }

    /// Counts the work and reports false if the converter must stop.
    fn running(&mut self) -> bool {
        self.work += 1;
        if self.error.is_none() && (self.work > MAX_WORK || self.out.nodes.len() > MAX_NODES) {
            self.too_complex();
        }
        self.error.is_none()
    }

    // --- Values ------------------------------------------------------------------------

    fn value(&mut self, kind: Kind, def: Def, level: u8, depth: usize) -> V {
        self.out.vals.push(Val { kind, def, level, depth: depth as u32 });
        self.out.vals.len() as V - 1
    }

    fn constant(&mut self, kind: Kind, bits: u32) -> V {
        if let Some(v) = self.consts.get(&(kind, bits)) {
            return *v;
        }
        let v = self.value(kind, Def::Const(bits), 0, 0);
        self.consts.insert((kind, bits), v);
        v
    }

    fn float(&mut self, x: f32) -> V {
        self.constant(Kind::F, x.to_bits())
    }

    fn int(&mut self, x: i32) -> V {
        self.constant(Kind::I, x as u32)
    }

    fn bits(&self, v: V) -> Option<u32> {
        match self.out.vals.get(v as usize)?.def {
            Def::Const(b) => Some(b),
            _ => None,
        }
    }

    fn as_float(&self, v: V) -> Option<f32> {
        self.bits(v).map(f32::from_bits)
    }

    fn input(&mut self, i: Input) -> V {
        if let Some(v) = self.inputs.get(&i) {
            return *v;
        }
        let kind = match i {
            Input::Seed | Input::KernelX | Input::KernelY => Kind::I,
            Input::Param(p, _) => self.program.params.get(p as usize).map_or(Kind::F, |p| p.ty().kind()),
            _ => Kind::F,
        };
        let level = match i {
            Input::CoordX => 2,
            Input::CoordY => 1,
            _ => 0,
        };
        let v = self.value(kind, Def::Input(i), level, 0);
        self.inputs.insert(i, v);
        v
    }

    fn node(&mut self, node: Node) -> Id {
        self.out.nodes.push(node);
        self.out.nodes.len() as Id - 1
    }

    fn add(&mut self, node: Node) {
        let id = self.node(node);
        if let Some(o) = self.open.last_mut() {
            o.nodes.push(id);
        }
    }

    fn take_nodes(&mut self) -> Block {
        self.open.last_mut().map(|o| std::mem::take(&mut o.nodes)).unwrap_or_default()
    }

    fn region(&self) -> Id {
        self.open.last().map_or(0, |o| o.region)
    }

    /// Selects the outermost block that has all operands. Returns the level and the number of
    /// the block.
    fn place(&self, args: &[V], least: u8) -> (u8, usize) {
        let vals = args.iter().filter(|a| **a != NONE).map(|a| &self.out.vals[*a as usize]);
        let (level, depth) = vals.fold((least, 0), |(l, d), v| (l.max(v.level), d.max(v.depth as usize)));
        if level < 2 {
            return (level, 0);
        }
        let mut at = self.open.len() - 1;
        while at > depth && !self.open[at].branch {
            at -= 1;
        }
        (level, at)
    }

    /// Adds a node without side effects, and stores its first result under a key.
    fn pure(&mut self, node: Node, level: u8, block: usize, key: Key, d: V) {
        let id = self.node(node);
        match level {
            0 => self.out.setup.push(id),
            1 => self.out.row.push(id),
            _ => {
                self.open[block].nodes.push(id);
                self.open[block].keys.push(key.clone());
            }
        }
        self.values.insert(key, d);
    }

    fn op_of(&self, v: V) -> Option<(Op, [V; 3])> {
        match self.out.vals[v as usize].def {
            Def::Node(n) => match self.out.nodes.get(n as usize) {
                Some(Node::Op { op, args, .. }) => Some((*op, *args)),
                _ => None,
            },
            _ => None,
        }
    }

    fn op(&mut self, op: Op, args: &[V]) -> V {
        let mut a = [NONE; 3];
        a[..args.len()].copy_from_slice(args);
        let n = op.args().len();
        if !self.running() {
            return self.constant(op.result(), 0);
        }
        // Before the constant case, so `pow(3.0, 2.0)` and `pow(x, 2.0)` use the same rule.
        if op == Op::PowF {
            if let Some(v) = self.power(a[0], a[1]) {
                return v;
            }
        }
        let bits: Vec<Option<u32>> = a[..n].iter().map(|v| self.bits(*v)).collect();
        if let Some(b) = bits.iter().copied().collect::<Option<Vec<u32>>>() {
            let at = |i: usize| b.get(i).copied().unwrap_or(0);
            return self.constant(op.result(), op.eval(at(0), at(1), at(2)));
        }
        if op.commutes() && (bits[0].is_some() || (bits[1].is_none() && a[0] > a[1])) {
            a.swap(0, 1);
        }
        if let Some(v) = self.simplify(op, a) {
            return v;
        }
        let key = Key::Op(op, a);
        if let Some(v) = self.values.get(&key) {
            return *v;
        }
        let (level, block) = self.place(&a[..n], 0);
        let id = self.out.nodes.len() as Id;
        // `Sel` works on all kinds.
        let kind = if op == Op::Sel { self.out.vals[a[1] as usize].kind } else { op.result() };
        let d = self.value(kind, Def::Node(id), level, block);
        self.pure(Node::Op { op, d, args: a }, level, block, key, d);
        d
    }

    /// Small whole exponents need only multiplications.
    fn power(&mut self, x: V, y: V) -> Option<V> {
        let y = self.as_float(y)?;
        Some(if y == 0.0 {
            self.float(1.0)
        } else if y == 1.0 {
            x
        } else if y == 2.0 {
            self.op(Op::MulF, &[x, x])
        } else if y == 3.0 {
            let s = self.op(Op::MulF, &[x, x]);
            self.op(Op::MulF, &[s, x])
        } else if y == 4.0 {
            let s = self.op(Op::MulF, &[x, x]);
            self.op(Op::MulF, &[s, s])
        } else if y == 0.5 {
            self.op(Op::SqrtF, &[x])
        } else {
            return None;
        })
    }

    /// Finds a simpler form with the same result. A constant operand of a commutative operation
    /// is in second place.
    fn simplify(&mut self, op: Op, [a, b, c]: [V; 3]) -> Option<V> {
        use Op::*;
        let f = |s: &Self, v: V| s.as_float(v);
        let i = |s: &Self, v: V| s.bits(v).map(|b| b as i32);
        match op {
            Mov => Some(a),
            Sel => {
                if let Some(m) = self.bits(a) {
                    return Some(if m != 0 { b } else { c });
                }
                (b == c).then_some(b)
            }
            AddF => {
                if f(self, b) == Some(0.0) {
                    return Some(a);
                }
                for (m, other) in [(a, b), (b, a)] {
                    if let Some((MulF, [x, y, _])) = self.op_of(m) {
                        return Some(self.op(MadF, &[x, y, other]));
                    }
                }
                None
            }
            SubF => {
                if a == b {
                    return Some(self.float(0.0));
                }
                if let Some(k) = f(self, b) {
                    let k = self.float(-k);
                    return Some(self.op(AddF, &[a, k]));
                }
                if f(self, a) == Some(0.0) {
                    return Some(self.op(NegF, &[b]));
                }
                None
            }
            MulF => match f(self, b) {
                Some(1.0) => Some(a),
                Some(0.0) => Some(b),
                Some(-1.0) => Some(self.op(NegF, &[a])),
                _ => None,
            },
            DivF => {
                let k = f(self, b)?;
                let inverse = 1.0 / k;
                // The inverse of a power of two is exact.
                if k.to_bits() & 0x7f_ffff == 0 && k.is_normal() && inverse.is_normal() {
                    let inverse = self.float(inverse);
                    return Some(self.op(MulF, &[a, inverse]));
                }
                None
            }
            MadF => {
                if f(self, c) == Some(0.0) {
                    return Some(self.op(MulF, &[a, b]));
                }
                match f(self, b) {
                    Some(1.0) => Some(self.op(AddF, &[a, c])),
                    Some(0.0) => Some(c),
                    _ => None,
                }
            }
            MixF => match f(self, c) {
                Some(0.0) => Some(a),
                Some(1.0) => Some(b),
                _ => None,
            },
            ClampF if f(self, b) == Some(0.0) && f(self, c) == Some(1.0) => Some(self.op(SatF, &[a])),
            MinF | MaxF | MinI | MaxI | AndB | OrB | AndI | OrI if a == b => Some(a),
            NegF | NotB | NegI | NotI => {
                let (inner, [x, _, _]) = self.op_of(a)?;
                (op == inner).then_some(x)
            }
            AndB => self.bits(b).map(|m| if m != 0 { a } else { b }),
            OrB => self.bits(b).map(|m| if m != 0 { b } else { a }),
            LtF | NeF | LtI | NeI if a == b => Some(self.constant(Kind::B, 0)),
            LeF | EqF | LeI | EqI if a == b => Some(self.constant(Kind::B, u32::MAX)),
            AddI | OrI | XorI | SubI | ShlI | ShrI if i(self, b) == Some(0) => Some(a),
            MulI | DivI if i(self, b) == Some(1) => Some(a),
            MulI | AndI if i(self, b) == Some(0) => Some(b),
            _ => None,
        }
    }

    // --- Variables ---------------------------------------------------------------------

    /// Creates the slots of a variable in the current region.
    fn storage(&mut self, ty: Ty) -> Id {
        let first = self.out.slots.len() as Id;
        let region = self.region();
        if ty.is_array() {
            self.group(first, ty.size() as u32, region);
        } else {
            for k in 0..ty.size() as u32 {
                self.group(first + k, 1, region);
            }
        }
        first
    }

    fn group(&mut self, first: Id, len: u32, region: Id) -> Id {
        let id = self.out.groups.len() as Id;
        self.out.groups.push(Group { first, len, region, dynamic: false });
        self.versions.push(0);
        for _ in 0..len {
            self.out.slots.push(id);
            self.known.push(None);
        }
        id
    }

    fn learn(&mut self, slot: Id, v: Option<V>) {
        let old = std::mem::replace(&mut self.known[slot as usize], v);
        self.log.push((slot, old));
    }

    fn changed(&mut self, group: Id) {
        self.tick += 1;
        self.versions[group as usize] = self.tick;
    }

    fn load(&mut self, slot: Id) -> V {
        if let Some(v) = self.known[slot as usize] {
            return v;
        }
        let id = self.out.nodes.len() as Id;
        let depth = self.open.len() - 1;
        let d = self.value(Kind::F, Def::Node(id), 3, depth);
        self.add(Node::Load { d, slot });
        self.learn(slot, Some(d));
        d
    }

    fn set(&mut self, slot: Id, v: V) {
        if self.known[slot as usize] == Some(v) {
            return;
        }
        let region = self.region();
        self.add(Node::Set { slot, v, region });
        self.learn(slot, Some(v));
        self.changed(self.out.slots[slot as usize]);
    }

    /// The value of a slot is not known after a part that possibly ran.
    fn forget(&mut self, vars: &[u16]) {
        for v in vars {
            if let Some((first, ty)) = self.frames.last().map(|f| f.vars[*v as usize]) {
                self.forget_slots(first, ty.size());
            }
        }
    }

    fn forget_slots(&mut self, first: Id, n: usize) {
        for slot in first..first + n as Id {
            self.learn(slot, None);
            self.changed(self.out.slots[slot as usize]);
        }
    }

    fn get(&mut self, group: Id, offset: u32, stride: u32, index: V) -> V {
        self.out.groups[group as usize].dynamic = true;
        let key = Key::Get(group, offset, index, self.versions[group as usize]);
        if let Some(v) = self.values.get(&key) {
            return *v;
        }
        let id = self.out.nodes.len() as Id;
        let depth = self.open.len() - 1;
        let d = self.value(Kind::F, Def::Node(id), 3, depth);
        self.add(Node::Get { d, group, offset, stride, index });
        self.remember(key, d);
        d
    }

    fn remember(&mut self, key: Key, d: V) {
        if let Some(o) = self.open.last_mut() {
            o.keys.push(key.clone());
        }
        self.values.insert(key, d);
    }

    fn put(&mut self, group: Id, offset: u32, stride: u32, index: V, v: V) {
        let g = &mut self.out.groups[group as usize];
        g.dynamic = true;
        let (first, len) = (g.first, g.len);
        let region = self.region();
        self.add(Node::Put { group, offset, stride, index, v, region });
        self.forget_slots(first, len as usize);
        let key = Key::Get(group, offset, index, self.versions[group as usize]);
        self.remember(key, v);
    }

    /// A group with constants, for an index that is not a constant.
    fn table(&mut self, bits: &[u32], kind: Kind) -> Id {
        if let Some(g) = self.tables.get(bits) {
            return *g;
        }
        let first = self.out.slots.len() as Id;
        let group = self.group(first, bits.len() as u32, 0);
        for (i, b) in bits.iter().enumerate() {
            let v = self.constant(kind, *b);
            let id = self.node(Node::Set { slot: first + i as Id, v, region: 0 });
            self.out.setup.push(id);
        }
        self.tables.insert(bits.to_vec(), group);
        group
    }

    fn clamped(&mut self, index: V, count: usize) -> V {
        let (lo, hi) = (self.int(0), self.int(count as i32 - 1));
        self.op(Op::ClampI, &[index, lo, hi])
    }

    // --- Blocks ------------------------------------------------------------------------

    fn enter(&mut self, target: bool, branch: bool) -> Id {
        let parent = self.region();
        let region = self.out.regions.len() as Id;
        self.out.regions.push(Region { parent, target });
        self.open.push(Open { region, nodes: Vec::new(), branch, keys: Vec::new(), log: self.log.len() });
        if self.open.len() > MAX_NESTING {
            self.too_complex();
        }
        region
    }

    /// Closes the current block. Values from this block are not available after it.
    fn leave(&mut self) -> Block {
        let Some(o) = self.open.pop() else { return Vec::new() };
        for k in o.keys {
            self.values.remove(&k);
        }
        while self.log.len() > o.log {
            if let Some((slot, old)) = self.log.pop() {
                self.known[slot as usize] = old;
            }
        }
        o.nodes
    }

    // --- Statements --------------------------------------------------------------------

    /// Converts a function body and returns the components of its result.
    fn body(&mut self, vars: &[Ty], body: &'a [Stmt], args: Vec<Vec<V>>, ret: Ty) -> Vec<V> {
        if self.frames.len() >= MAX_CALLS {
            self.too_complex();
            let zero = self.constant(ret.kind(), 0);
            return vec![zero; ret.size()];
        }
        let simple = simple(body);
        let mut frame = Frame { vars: Vec::new(), ret: None, loops: Vec::new(), result: Vec::new() };
        let result = if simple { 0 } else { self.storage(ret) };
        if !simple {
            let region = self.enter(true, false);
            frame.ret = Some((result, region));
        }
        for ty in vars {
            let first = self.storage(*ty);
            frame.vars.push((first, *ty));
        }
        for (a, v) in args.into_iter().zip(frame.vars.clone()) {
            for (k, x) in a.into_iter().enumerate() {
                self.set(v.0 + k as Id, x);
            }
        }
        self.frames.push(frame);
        self.stmts(body, true);
        let frame = self.frames.pop();
        if simple {
            let mut r = frame.map(|f| f.result).unwrap_or_default();
            if r.len() != ret.size() {
                let zero = self.constant(ret.kind(), 0);
                r = vec![zero; ret.size()];
            }
            return r;
        }
        let region = self.region();
        let nodes = self.leave();
        self.add(Node::Scope { region, body: nodes });
        self.forget_slots(result, ret.size());
        (0..ret.size() as Id).map(|k| self.load(result + k)).collect()
    }

    /// Converts statements. Returns false if the program cannot reach the end of the list.
    /// `last` is true if nothing in the function follows this list.
    fn stmts(&mut self, list: &'a [Stmt], last: bool) -> bool {
        for (i, s) in list.iter().enumerate() {
            if !self.running() || !self.stmt(s, last && i + 1 == list.len()) {
                return false;
            }
        }
        true
    }

    fn storage_of(&self, var: u16) -> (Id, Ty) {
        self.frames.last().map_or((0, Ty::FLOAT), |f| f.vars[var as usize])
    }

    fn stmt(&mut self, s: &'a Stmt, last: bool) -> bool {
        match s {
            Stmt::Declare(var, value) => {
                let (first, ty) = self.storage_of(*var);
                // The life of the variable starts here, so its slots belong to this region.
                let region = self.region();
                for k in 0..ty.size() as Id {
                    let g = self.out.slots[(first + k) as usize];
                    self.out.groups[g as usize].region = region;
                }
                let v = match value {
                    Some(e) => self.expr(e),
                    None => vec![self.constant(ty.kind(), 0); ty.size()],
                };
                for (k, v) in v.into_iter().enumerate() {
                    self.set(first + k as Id, v);
                }
                true
            }
            Stmt::Assign(place, e) => {
                let v = self.expr(e);
                self.assign(place, v);
                true
            }
            Stmt::Block(list) => self.stmts(list, last),
            Stmt::If { cond, then, els, writes } => {
                let c = self.expr(cond)[0];
                if let Some(b) = self.bits(c) {
                    return self.stmts(if b != 0 { then } else { els }, last);
                }
                let then_region = self.enter(false, true);
                let a = self.stmts(then, last);
                let then = self.leave();
                let els_region = self.enter(false, true);
                let b = self.stmts(els, last);
                let els = self.leave();
                self.add(Node::If { cond: c, then, els, then_region, els_region });
                self.forget(writes);
                a || b
            }
            Stmt::Loop { init, cond, step, body, writes, span } => {
                let region = self.enter(true, false);
                self.stmts(init, false);
                let init = self.take_nodes();
                self.forget(writes);
                let cond = cond.as_ref().map(|c| self.expr(c)[0]);
                let never = cond.is_some_and(|c| self.bits(c) == Some(0));
                let cond = cond.filter(|c| self.bits(*c).is_none());
                let inner = self.enter(true, false);
                if let Some(f) = self.frames.last_mut() {
                    f.loops.push((region, inner));
                }
                if !never {
                    self.stmts(body, false);
                }
                if let Some(f) = self.frames.last_mut() {
                    f.loops.pop();
                }
                let mut body = self.leave();
                self.forget(writes);
                if never {
                    // One round that ends at once keeps the structure of the program simple.
                    let id = self.node(Node::Leave { target: region, region: inner });
                    body = vec![id];
                }
                // Operations that moved out of the body are also in this list.
                let head = self.take_nodes();
                if !never {
                    self.stmts(step, false);
                }
                let step = self.leave();
                let span = self.site.unwrap_or(*span);
                self.add(Node::Loop { region, init, head, cond, inner, body, step, span });
                self.forget(writes);
                true
            }
            Stmt::Break | Stmt::Continue => {
                let Some((region, inner)) = self.frames.last().and_then(|f| f.loops.last().copied()) else { return false };
                let target = if matches!(s, Stmt::Break) { region } else { inner };
                self.jump(target);
                false
            }
            Stmt::Return(e) => {
                let v = self.expr(e);
                match self.frames.last().and_then(|f| f.ret) {
                    None => {
                        if let Some(f) = self.frames.last_mut() {
                            f.result = v;
                        }
                    }
                    Some((first, region)) => {
                        for (k, v) in v.into_iter().enumerate() {
                            self.set(first + k as Id, v);
                        }
                        if !last {
                            self.jump(region);
                        }
                    }
                }
                false
            }
        }
    }

    fn jump(&mut self, target: Id) {
        let region = self.region();
        self.add(Node::Leave { target, region });
    }

    fn assign(&mut self, place: &'a Place, value: Vec<V>) {
        let (first, ty) = self.storage_of(place.var);
        let element = place.element.as_ref().map(|e| {
            let i = self.expr(e)[0];
            self.clamped(i, ty.len as usize)
        });
        let group = self.out.slots[first as usize];
        let stride = ty.width() as u32;
        let (n, w) = (place.comps.len(), value.len().max(1));
        let part = place.part.as_ref().map(|e| {
            let i = self.expr(e)[0];
            self.clamped(i, n / w)
        });
        // The new value for each component, before the first component changes.
        let mut writes = Vec::with_capacity(n);
        for (k, c) in place.comps.iter().enumerate() {
            let mut v = value[k % w];
            if let Some(p) = part {
                let old = match element {
                    Some(i) => self.get(group, *c as u32, stride, i),
                    None => self.load(first + *c as Id),
                };
                let here = self.int((k / w) as i32);
                let hit = self.op(Op::EqI, &[p, here]);
                v = self.op(Op::Sel, &[hit, v, old]);
            }
            writes.push((*c as u32, v));
        }
        for (c, v) in writes {
            match element {
                Some(i) => self.put(group, c, stride, i, v),
                None => self.set(first + c, v),
            }
        }
    }

    // --- Expressions -------------------------------------------------------------------

    fn expr(&mut self, e: &'a Expr) -> Vec<V> {
        let all: Vec<u16> = (0..e.ty.size() as u16).collect();
        self.comps(e, &all)
    }

    /// Calculates only the components in `want`.
    fn comps(&mut self, e: &'a Expr, want: &[u16]) -> Vec<V> {
        if self.recursion > MAX_RECURSION {
            self.too_complex();
        }
        if !self.running() {
            let zero = self.constant(e.ty.kind(), 0);
            return vec![zero; want.len()];
        }
        self.recursion += 1;
        let out = self.comps_inner(e, want);
        self.recursion -= 1;
        out
    }

    fn comps_inner(&mut self, e: &'a Expr, want: &[u16]) -> Vec<V> {
        let choose = |all: Vec<V>| want.iter().map(|i| all[*i as usize]).collect::<Vec<V>>();
        match &e.kind {
            ExprKind::Const(bits) => want.iter().map(|i| self.constant(e.ty.kind(), bits[*i as usize])).collect(),
            ExprKind::Input(list) => want.iter().map(|i| self.input(list[*i as usize])).collect(),
            ExprKind::Global(g) => match self.globals.get(*g as usize) {
                Some(v) => want.iter().map(|i| v[*i as usize]).collect(),
                None => vec![self.constant(e.ty.kind(), 0); want.len()],
            },
            ExprKind::Var(id) => {
                let first = self.storage_of(*id).0;
                want.iter().map(|i| self.load(first + *i as Id)).collect()
            }
            ExprKind::Map(op, args) => {
                let mut parts: Vec<Vec<V>> = Vec::with_capacity(args.len());
                for a in args {
                    parts.push(if a.ty.size() == 1 { vec![self.comps(a, &[0])[0]; want.len()] } else { self.comps(a, want) });
                }
                (0..want.len()).map(|k| self.op(*op, &parts.iter().map(|p| p[k]).collect::<Vec<V>>())).collect()
            }
            ExprKind::Pick(inner, list) => {
                let want: Vec<u16> = want.iter().map(|i| list[*i as usize]).collect();
                self.comps(inner, &want)
            }
            ExprKind::Pack(parts) => {
                let mut out = vec![NONE; want.len()];
                let mut start = 0;
                for p in parts {
                    let n = p.ty.size();
                    let hits: Vec<usize> = (0..want.len()).filter(|k| (start..start + n).contains(&(want[*k] as usize))).collect();
                    if !hits.is_empty() {
                        let inner: Vec<u16> = hits.iter().map(|k| want[*k] - start as u16).collect();
                        for (k, v) in hits.iter().zip(self.comps(p, &inner)) {
                            out[*k] = v;
                        }
                    }
                    start += n;
                }
                out
            }
            ExprKind::Select(parts) => {
                let c = self.comps(&parts[0], &[0])[0];
                if let Some(b) = self.bits(c) {
                    return self.comps(&parts[if b != 0 { 1 } else { 2 }], want);
                }
                let (a, b) = (self.comps(&parts[1], want), self.comps(&parts[2], want));
                a.into_iter().zip(b).map(|(a, b)| self.op(Op::Sel, &[c, a, b])).collect()
            }
            ExprKind::Index(base, index) => self.index(base, index, e.ty.size(), want),
            ExprKind::Func(f, args) => {
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    values.push(self.expr(a));
                }
                choose(self.func(*f, &values, e.ty.size()))
            }
            ExprKind::Call(id, args, span) => {
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    values.push(self.expr(a));
                }
                let (lib, program) = (self.lib, self.program);
                let id = *id as usize;
                let library = id < lib.len();
                let Some(f) = (if library { lib.get(id) } else { program.functions.get(id - lib.len()) }) else {
                    return vec![self.constant(e.ty.kind(), 0); want.len()];
                };
                let site = self.site;
                if library && site.is_none() {
                    self.site = Some(*span);
                }
                let r = self.body(&f.vars, &f.body, values, f.ret);
                self.site = site;
                choose(r)
            }
            ExprKind::Sample { image, nearest, pos, span } => {
                let p = self.expr(pos);
                let image = self.image(*image, *span);
                let (nearest, x, y) = (*nearest, p[0], p[1]);
                self.pixels(&p, Key::Sample(image, nearest, x, y), want, |d| Node::Sample { d, image, nearest, x, y })
            }
            ExprKind::Convolve { kernel, axis, image, pos, span } => {
                let p = self.expr(pos);
                let image = self.image(*image, *span);
                let (kernel, axis, x, y) = (*kernel, *axis, p[0], p[1]);
                self.pixels(&p, Key::Convolve(kernel, axis, image, x, y), want, |d| Node::Convolve { d, kernel, axis, image, x, y })
            }
            ExprKind::ImageSize(image, span) => {
                let ix = self.image(*image, *span);
                let image = self.out.images.get(ix as usize).copied().unwrap_or(Image::Original);
                want.iter().map(|k| self.input(if *k == 0 { Input::ImageW(image) } else { Input::ImageH(image) })).collect()
            }
        }
    }

    /// Adds a node with the four channels of a pixel as its results. The numbers of the four
    /// values follow each other.
    fn pixels(&mut self, args: &[V], key: Key, want: &[u16], node: impl Fn([V; 4]) -> Node) -> Vec<V> {
        let first = match self.values.get(&key) {
            Some(v) => *v,
            None => {
                let id = self.out.nodes.len() as Id;
                let (_, block) = self.place(args, 2);
                let d = [0; 4].map(|_| self.value(Kind::F, Def::Node(id), 2, block));
                self.pure(node(d), 2, block, key, d[0]);
                d[0]
            }
        };
        want.iter().map(|k| first + *k as V).collect()
    }

    /// The number of an image in the list of the pass.
    fn image(&mut self, image: Image, span: Span) -> u16 {
        let image = match image {
            Image::Source if self.pass == 0 => Image::Original,
            Image::Source => Image::Pass(self.pass as u16 - 1),
            Image::Pass(p) if p as usize >= self.pass => {
                let program = self.program;
                let name = |i: usize| program.passes.get(i).map_or("", |p| p.name.as_str());
                let (this, other) = (name(self.pass), name(p as usize));
                let message = if this == other {
                    format!("The pass `{this}` cannot read its own result.")
                } else {
                    format!("The pass `{this}` cannot read the pass `{other}`, because `{other}` runs later.")
                };
                self.fail("pass-order", span, message, "A pass can read `src`, `original`, the textures and the passes before it.");
                Image::Original
            }
            other => other,
        };
        if let Some(i) = self.out.images.iter().position(|i| *i == image) {
            return i as u16;
        }
        self.out.images.push(image);
        self.out.images.len() as u16 - 1
    }

    fn index(&mut self, base: &'a Expr, index: &'a Expr, w: usize, want: &[u16]) -> Vec<V> {
        let count = base.ty.size() / w;
        let i = self.expr(index)[0];
        if let Some(b) = self.bits(i) {
            let at = (b as i32).clamp(0, count as i32 - 1) as usize * w;
            let want: Vec<u16> = want.iter().map(|k| at as u16 + *k).collect();
            return self.comps(base, &want);
        }
        let group = match &base.kind {
            ExprKind::Var(id) if base.ty.is_array() => Some(self.out.slots[self.storage_of(*id).0 as usize]),
            ExprKind::Const(bits) if base.ty.is_array() => Some(self.table(bits, base.ty.kind())),
            _ => None,
        };
        if let Some(group) = group {
            let i = self.clamped(i, count);
            return want.iter().map(|k| self.get(group, *k as u32, w as u32, i)).collect();
        }
        // A comparison with each possible index. It also limits the index to the range.
        let all = self.expr(base);
        let mut out: Vec<V> = want.iter().map(|k| all[*k as usize]).collect();
        for part in 1..count {
            let n = self.int(part as i32);
            let hit = self.op(Op::LeI, &[n, i]);
            for (o, k) in out.iter_mut().zip(want) {
                *o = self.op(Op::Sel, &[hit, all[part * w + *k as usize], *o]);
            }
        }
        out
    }

    fn dot(&mut self, a: &[V], b: &[V]) -> V {
        let mut sum = self.op(Op::MulF, &[a[0], b[0]]);
        for (x, y) in a.iter().zip(b).skip(1) {
            sum = self.op(Op::MadF, &[*x, *y, sum]);
        }
        sum
    }

    fn cross(&mut self, a: &[V], b: &[V]) -> Vec<V> {
        let mut out = Vec::with_capacity(3);
        for (i, j) in [(1, 2), (2, 0), (0, 1)] {
            let (x, y) = (self.op(Op::MulF, &[a[i], b[j]]), self.op(Op::MulF, &[a[j], b[i]]));
            out.push(self.op(Op::SubF, &[x, y]));
        }
        out
    }

    fn mat_vec(&mut self, m: &[V], v: &[V]) -> Vec<V> {
        (0..3).map(|i| self.dot(&[m[i], m[3 + i], m[6 + i]], v)).collect()
    }

    fn func(&mut self, f: Func, args: &[Vec<V>], n: usize) -> Vec<V> {
        let a = &args[0];
        match f {
            Func::Dot => vec![self.dot(a, &args[1])],
            Func::Length => {
                let d = self.dot(a, a);
                vec![self.op(Op::SqrtF, &[d])]
            }
            Func::Distance => {
                let d: Vec<V> = a.iter().zip(&args[1]).map(|(x, y)| self.op(Op::SubF, &[*x, *y])).collect();
                self.func(Func::Length, &[d], 1)
            }
            Func::Cross => self.cross(a, &args[1]),
            Func::Normalize => {
                let d = self.dot(a, a);
                let r = self.op(Op::RsqrtF, &[d]);
                // The limit has an effect only if the square of the length is not a normal number.
                let limit = self.float(1.0e19);
                let r = self.op(Op::MinF, &[r, limit]);
                a.iter().map(|x| self.op(Op::MulF, &[*x, r])).collect()
            }
            Func::Reflect => {
                let d = self.dot(a, &args[1]);
                let two = self.float(-2.0);
                let k = self.op(Op::MulF, &[d, two]);
                a.iter().zip(&args[1]).map(|(x, y)| self.op(Op::MadF, &[*y, k, *x])).collect()
            }
            Func::Rotate => {
                let (c, s) = (self.op(Op::CosF, &[args[1][0]]), self.op(Op::SinF, &[args[1][0]]));
                let minus = self.op(Op::NegF, &[s]);
                let (xc, xs) = (self.op(Op::MulF, &[a[0], c]), self.op(Op::MulF, &[a[0], s]));
                vec![self.op(Op::MadF, &[a[1], minus, xc]), self.op(Op::MadF, &[a[1], c, xs])]
            }
            Func::MatVec => self.mat_vec(a, &args[1]),
            Func::VecMat => args[1].chunks(3).map(|col| self.dot(a, col)).collect(),
            Func::MatMat => args[1].chunks(3).flat_map(|col| self.mat_vec(a, col)).collect(),
            Func::Transpose => (0..9).map(|i| a[i % 3 * 3 + i / 3]).collect(),
            Func::Determinant => {
                let c = self.cross(&a[3..6], &a[6..9]);
                vec![self.dot(&a[..3], &c)]
            }
            Func::Inverse => {
                let rows = [self.cross(&a[3..6], &a[6..9]), self.cross(&a[6..9], &a[..3]), self.cross(&a[..3], &a[3..6])];
                let det = self.dot(&a[..3], &rows[0]);
                let (zero, one) = (self.float(0.0), self.float(1.0));
                let inverse = self.op(Op::DivF, &[one, det]);
                // A matrix without an inverse gives the zero matrix.
                let none = self.op(Op::EqF, &[det, zero]);
                let k = self.op(Op::Sel, &[none, zero, inverse]);
                (0..9).map(|i| self.op(Op::MulF, &[rows[i % 3][i / 3], k])).collect()
            }
            Func::Equal => {
                let mut all = self.constant(Kind::B, u32::MAX);
                for (x, y) in a.iter().zip(&args[1]) {
                    let same = self.op(Op::EqF, &[*x, *y]);
                    all = self.op(Op::AndB, &[same, all]);
                }
                vec![all]
            }
            Func::Hash => {
                let mut h = self.int(0x2545_f491);
                for x in a {
                    h = self.op(Op::HashMix, &[h, *x]);
                }
                if n == 1 {
                    return vec![self.op(Op::HashF, &[h])];
                }
                let mut out = Vec::with_capacity(n);
                for k in 1..=n {
                    let k = self.float(k as f32);
                    let h = self.op(Op::HashMix, &[h, k]);
                    out.push(self.op(Op::HashF, &[h]));
                }
                out
            }
            Func::Noise => {
                let op = [Op::Noise1, Op::Noise2, Op::Noise3][a.len().clamp(1, 3) - 1];
                vec![self.op(op, a)]
            }
        }
    }
}
