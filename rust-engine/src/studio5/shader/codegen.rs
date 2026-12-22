//! Makes byte code from the operations of one pass.
//!
//! The virtual machine works on batches of pixels in a row. A value that is equal for all
//! pixels of a batch is *uniform* and needs one register with one number. Other values are
//! *varying*. A condition that is uniform becomes a jump. A condition that is varying becomes a
//! mask: both branches run, and an assignment changes only the pixels in the mask.

use std::cmp::Reverse;
use std::collections::{BTreeSet, BinaryHeap, HashMap};

use super::diag::Span;
use super::hir::{Axis, Image, Input};
use super::lower::{Block, Def, Id, Lir, NONE, Node, V};
use super::ops::Op;

pub const MAX_VARYINGS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arg {
    pub reg: u16,
    pub uniform: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Code {
    /// An operation with a varying result. The bits of `mode` mark uniform operands.
    V(Op),
    /// An operation with a uniform result.
    U(Op),
    /// `a` is the number of an entry in `pixels`.
    Pixels,
    /// `a` is the number of an entry in `elements`.
    Get,
    Put,
    /// `a` is the number of the next instruction.
    Jump,
    /// Jumps if the uniform register `b` is false.
    JumpIfNot,
    /// Jumps if the varying mask `b` has no pixel.
    JumpNone,
    /// Goes to the start of a loop. `b` is the number of an entry in `loops`.
    Back,
}

#[derive(Clone, Copy, Debug)]
pub struct Inst {
    pub code: Code,
    pub mode: u8,
    pub d: u16,
    pub a: u16,
    pub b: u16,
    pub c: u16,
}

#[derive(Clone, Debug)]
pub struct Pixels {
    pub d: [u16; 4],
    pub image: u16,
    pub nearest: bool,
    pub kernel: Option<(u16, Axis)>,
    pub x: Arg,
    pub y: Arg,
}

#[derive(Clone, Debug)]
pub struct Element {
    /// The first register of the array.
    pub base: Arg,
    pub len: u16,
    pub offset: u16,
    pub stride: u16,
    pub index: Arg,
    pub value: Arg,
    pub mask: Option<u16>,
}

#[derive(Debug, Default)]
pub struct PassCode {
    pub setup: Vec<Inst>,
    pub row: Vec<Inst>,
    pub batch: Vec<Inst>,
    pub pixels: Vec<Pixels>,
    pub elements: Vec<Element>,
    /// The number of steps in one round of each loop, and the place in the text.
    pub loops: Vec<(u32, Span)>,
    pub consts: Vec<(u16, u32)>,
    pub inputs: Vec<(u16, Input)>,
    pub coord_x: Option<u16>,
    pub uniforms: usize,
    pub varyings: usize,
    pub outputs: Vec<Arg>,
    pub images: Vec<Image>,
}

/// An instruction before the allocation of registers.
#[derive(Clone, Debug)]
enum Ins {
    Op { op: Op, d: V, args: [V; 3] },
    Pixels { d: [V; 4], image: u16, nearest: bool, kernel: Option<(u16, Axis)>, x: V, y: V },
    Get { d: V, group: Id, offset: u32, stride: u32, index: V },
    Put { group: Id, offset: u32, stride: u32, index: V, v: V, mask: V },
    Label(usize),
    Jump(usize),
    JumpIfNot(V, usize),
    JumpNone(V, usize),
    Back(usize, Span),
}

struct Gen {
    lir: Lir,
    needed: Vec<bool>,
    /// For each register: true if its value is different for the pixels of a batch. The first
    /// registers are the values, the next registers are the slots.
    varying: Vec<bool>,
    narrowing: Vec<bool>,
    /// The region that declares each slot, also for the slots with masks.
    home: HashMap<V, Id>,
    code: Vec<Ins>,
    labels: usize,
    exits: HashMap<Id, usize>,
    alive: HashMap<Id, V>,
    /// The mask of the pixels that run the code, or `None` for all pixels.
    mask: Option<V>,
    /// Start, end and region of each loop, in the order of the ends.
    loops: Vec<(usize, usize, Id)>,
}

pub fn generate(lir: Lir) -> Result<PassCode, String> {
    let needed = find_needed(&lir);
    let (varying, narrowing) = find_varying(&lir, &needed);
    let mut g = Gen {
        lir,
        needed,
        varying,
        narrowing,
        home: HashMap::new(),
        code: Vec::new(),
        labels: 0,
        exits: HashMap::new(),
        alive: HashMap::new(),
        mask: None,
        loops: Vec::new(),
    };
    let batch = std::mem::take(&mut g.lir.batch);
    g.block(&batch);
    g.coalesce();
    g.assemble()
}

/// The register of a slot. All slots of an array with a variable index share the first slot.
fn slot_reg(lir: &Lir, slot: Id) -> V {
    lir.vals.len() as V + slot
}

fn unit(lir: &Lir, slot: Id) -> V {
    let g = &lir.groups[lir.slots[slot as usize] as usize];
    slot_reg(lir, if g.dynamic { g.first } else { slot })
}

/// The regions from `inner` to `outer`, both included.
fn path(lir: &Lir, inner: Id, outer: Id) -> Vec<Id> {
    let mut out = vec![inner];
    let mut at = inner;
    while at != outer && at != 0 {
        at = lir.regions[at as usize].parent;
        out.push(at);
    }
    out
}

/// Finds the nodes that have an effect on the outputs.
fn find_needed(lir: &Lir) -> Vec<bool> {
    let n = lir.nodes.len();
    let mut parent = vec![NONE; n];
    let mut owner: HashMap<Id, Id> = HashMap::new();
    let mut leaves: HashMap<Id, Vec<Id>> = HashMap::new();
    let mut writers: HashMap<V, Vec<Id>> = HashMap::new();
    for (i, node) in lir.nodes.iter().enumerate() {
        let i = i as Id;
        let mut adopt = |list: &Block| list.iter().for_each(|c| parent[*c as usize] = i);
        match node {
            Node::If { then, els, .. } => {
                adopt(then);
                adopt(els);
            }
            Node::Loop { region, inner, init, head, body, step, .. } => {
                [init, head, body, step].into_iter().for_each(&mut adopt);
                owner.insert(*region, i);
                owner.insert(*inner, i);
            }
            Node::Scope { region, body } => {
                adopt(body);
                owner.insert(*region, i);
            }
            Node::Leave { target, .. } => leaves.entry(*target).or_default().push(i),
            Node::Set { slot, .. } => writers.entry(unit(lir, *slot)).or_default().push(i),
            Node::Put { group, .. } => writers.entry(unit(lir, lir.groups[*group as usize].first)).or_default().push(i),
            _ => {}
        }
    }
    let mut needed = vec![false; n];
    let mut slots = BTreeSet::new();
    let mut todo: Vec<Id> = Vec::new();
    let node_of = |v: V| {
        if v == NONE {
            None
        } else if let Def::Node(n) = lir.vals[v as usize].def {
            Some(n)
        } else {
            None
        }
    };
    todo.extend(lir.outputs.iter().filter_map(|v| node_of(*v)));
    while let Some(i) = todo.pop() {
        if std::mem::replace(&mut needed[i as usize], true) {
            continue;
        }
        if parent[i as usize] != NONE {
            todo.push(parent[i as usize]);
        }
        let mut read_slot = |s: V, todo: &mut Vec<Id>| {
            if slots.insert(s) {
                todo.extend(writers.get(&s).into_iter().flatten());
            }
        };
        match &lir.nodes[i as usize] {
            Node::Op { args, .. } => todo.extend(args.iter().filter_map(|v| node_of(*v))),
            Node::Load { slot, .. } => read_slot(unit(lir, *slot), &mut todo),
            Node::Set { v, .. } => todo.extend(node_of(*v)),
            Node::Get { group, index, .. } => {
                read_slot(unit(lir, lir.groups[*group as usize].first), &mut todo);
                todo.extend(node_of(*index));
            }
            Node::Put { index, v, .. } => todo.extend([*index, *v].into_iter().filter_map(node_of)),
            Node::Sample { x, y, .. } | Node::Convolve { x, y, .. } => todo.extend([*x, *y].into_iter().filter_map(node_of)),
            Node::If { cond, .. } => todo.extend(node_of(*cond)),
            Node::Loop { region, inner, cond, .. } => {
                todo.extend(cond.and_then(node_of));
                for r in [region, inner] {
                    todo.extend(leaves.get(r).into_iter().flatten());
                }
            }
            Node::Scope { region, .. } => todo.extend(leaves.get(region).into_iter().flatten()),
            Node::Leave { target, .. } => todo.extend(owner.get(target)),
        }
    }
    needed
}

/// Finds the varying registers, and the regions that some pixels can leave before the others.
fn find_varying(lir: &Lir, needed: &[bool]) -> (Vec<bool>, Vec<bool>) {
    let regs = lir.vals.len() + lir.slots.len();
    let total = regs + lir.regions.len();
    let region = |r: Id| (regs + r as usize) as u32;
    let mut edges: Vec<(u32, u32)> = Vec::new();
    let mut todo: Vec<u32> = Vec::new();
    let home = |slot: Id| lir.groups[lir.slots[slot as usize] as usize].region;
    let writes = |edges: &mut Vec<(u32, u32)>, slot: Id, from: Id| {
        let to = unit(lir, slot);
        for r in path(lir, from, home(slot)) {
            if r != home(slot) {
                edges.push((region(r), to));
            }
        }
    };
    for (i, v) in lir.vals.iter().enumerate() {
        if v.def == Def::Input(Input::CoordX) {
            todo.push(i as u32);
        }
    }
    for (_, node) in lir.nodes.iter().enumerate().filter(|n| needed[n.0]) {
        match node {
            Node::Op { d, args, .. } => edges.extend(args.iter().filter(|a| **a != NONE).map(|a| (*a, *d))),
            Node::Load { d, slot } => edges.push((unit(lir, *slot), *d)),
            Node::Set { slot, v, region } => {
                edges.push((*v, unit(lir, *slot)));
                writes(&mut edges, *slot, *region);
            }
            Node::Get { d, group, index, .. } => {
                edges.extend([(unit(lir, lir.groups[*group as usize].first), *d), (*index, *d)]);
            }
            Node::Put { group, index, v, region, .. } => {
                let first = lir.groups[*group as usize].first;
                edges.extend([(*index, unit(lir, first)), (*v, unit(lir, first))]);
                writes(&mut edges, first, *region);
            }
            Node::Sample { d, .. } | Node::Convolve { d, .. } => todo.extend(d),
            Node::If { cond, then_region, els_region, .. } => edges.extend([(*cond, region(*then_region)), (*cond, region(*els_region))]),
            Node::Loop { region: r, cond: Some(c), .. } => edges.push((*c, region(*r))),
            Node::Leave { target, region: from } => {
                let p = path(lir, *from, *target);
                for x in p.iter().filter(|x| *x != target) {
                    edges.extend(p.iter().filter(|q| lir.regions[**q as usize].target).map(|q| (region(*x), region(*q))));
                }
            }
            _ => {}
        }
    }
    edges.sort_unstable();
    edges.dedup();
    let mut varying = vec![false; total];
    while let Some(x) = todo.pop() {
        if std::mem::replace(&mut varying[x as usize], true) {
            continue;
        }
        let from = edges.partition_point(|e| e.0 < x);
        todo.extend(edges[from..].iter().take_while(|e| e.0 == x).map(|e| e.1));
    }
    // Each slot of an array has the state of the first slot.
    for s in 0..lir.slots.len() as Id {
        varying[slot_reg(lir, s) as usize] = varying[unit(lir, s) as usize];
    }
    let narrowing = varying.split_off(regs);
    (varying, narrowing)
}

impl Gen {
    fn label(&mut self) -> usize {
        self.labels += 1;
        self.labels - 1
    }

    fn is_varying(&self, v: V) -> bool {
        self.varying[v as usize]
    }

    /// A new register for a mask.
    fn mask_reg(&mut self, home: Option<Id>) -> V {
        let v = self.varying.len() as V;
        self.varying.push(true);
        if let Some(r) = home {
            self.home.insert(v, r);
        }
        v
    }

    fn emit(&mut self, op: Op, d: V, args: &[V]) {
        let mut a = [NONE; 3];
        a[..args.len()].copy_from_slice(args);
        self.code.push(Ins::Op { op, d, args: a });
    }

    /// Sets a new register for the mask of a region to the current mask.
    fn open(&mut self, region: Id) {
        if !self.narrowing[region as usize] {
            return;
        }
        let m = self.mask_reg(Some(region));
        match self.mask {
            Some(old) => self.emit(Op::Mov, m, &[old]),
            // A comparison that is always true sets all pixels.
            None => self.emit(Op::EqI, m, &[m, m]),
        }
        self.alive.insert(region, m);
        self.mask = Some(m);
    }

    /// True if some pixels can jump from one of these nodes to a place outside of `within`.
    fn escapes(&self, blocks: &[&Block], within: &[Id]) -> bool {
        blocks.iter().flat_map(|b| b.iter()).any(|i| match &self.lir.nodes[*i as usize] {
            _ if !self.needed[*i as usize] => false,
            Node::Leave { target, region } => {
                !within.contains(target) && path(&self.lir, *region, *target).iter().any(|r| r != target && self.narrowing[*r as usize])
            }
            Node::If { then, els, .. } => self.escapes(&[then, els], within),
            Node::Loop { region, inner, body, .. } => self.escapes(&[body], &[within, &[*region, *inner]].concat()),
            Node::Scope { region, body } => self.escapes(&[body], &[within, &[*region]].concat()),
            _ => false,
        })
    }

    /// Removes the pixels from the mask that have left the region around the current code.
    fn refresh(&mut self, region: Id) {
        let target = path(&self.lir, region, 0).into_iter().find(|r| self.lir.regions[*r as usize].target);
        let Some((target, alive)) = target.and_then(|t| self.alive.get(&t).map(|a| (t, *a))) else { return };
        self.mask = Some(match self.mask {
            Some(m) if m != alive => {
                let d = self.mask_reg(None);
                self.emit(Op::AndB, d, &[m, alive]);
                d
            }
            _ => alive,
        });
        if let (Some(exit), Some(m)) = (self.exits.get(&target), self.mask) {
            // The code between here and the end of the region is only for the other pixels.
            if region == target {
                self.code.push(Ins::JumpNone(m, *exit));
            }
        }
    }

    fn size(&self, block: &Block) -> usize {
        block
            .iter()
            .filter(|i| self.needed[**i as usize])
            .map(|i| match &self.lir.nodes[*i as usize] {
                Node::Op { op, .. } => op.cost() as usize,
                Node::Load { .. } | Node::Set { .. } => 1,
                Node::If { then, els, .. } => 2 + self.size(then) + self.size(els),
                _ => 20,
            })
            .sum()
    }

    fn block(&mut self, block: &Block) {
        for i in block {
            if self.needed[*i as usize] {
                let node = self.lir.nodes[*i as usize].clone();
                self.node(&node);
            }
        }
    }

    fn write_mask(&self, slot: Id, from: Id) -> Option<V> {
        let home = self.lir.groups[self.lir.slots[slot as usize] as usize].region;
        path(&self.lir, from, home).iter().any(|r| *r != home && self.narrowing[*r as usize]).then_some(self.mask).flatten()
    }

    fn node(&mut self, node: &Node) {
        match node {
            Node::Op { op, d, args } => self.code.push(Ins::Op { op: *op, d: *d, args: *args }),
            Node::Load { d, slot } => {
                let s = slot_reg(&self.lir, *slot);
                self.emit(Op::Mov, *d, &[s]);
            }
            Node::Set { slot, v, region } => {
                let s = slot_reg(&self.lir, *slot);
                match self.write_mask(*slot, *region).filter(|_| self.is_varying(s)) {
                    Some(m) => self.emit(Op::Sel, s, &[m, *v, s]),
                    None => self.emit(Op::Mov, s, &[*v]),
                }
            }
            Node::Get { d, group, offset, stride, index } => {
                self.code.push(Ins::Get { d: *d, group: *group, offset: *offset, stride: *stride, index: *index });
            }
            Node::Put { group, offset, stride, index, v, region } => {
                let first = self.lir.groups[*group as usize].first;
                let mask = self.write_mask(first, *region).filter(|_| self.is_varying(slot_reg(&self.lir, first))).unwrap_or(NONE);
                self.code.push(Ins::Put { group: *group, offset: *offset, stride: *stride, index: *index, v: *v, mask });
            }
            Node::Sample { d, image, nearest, x, y } => {
                self.code.push(Ins::Pixels { d: *d, image: *image, nearest: *nearest, kernel: None, x: *x, y: *y });
            }
            Node::Convolve { d, kernel, axis, image, x, y } => {
                self.code.push(Ins::Pixels { d: *d, image: *image, nearest: false, kernel: Some((*kernel, *axis)), x: *x, y: *y });
            }
            Node::If { cond, then, els, then_region, .. } => {
                let around = self.lir.regions[*then_region as usize].parent;
                let has_else = els.iter().any(|i| self.needed[*i as usize]);
                let saved = self.mask;
                if !self.is_varying(*cond) {
                    let (other, end) = (self.label(), self.label());
                    self.code.push(Ins::JumpIfNot(*cond, other));
                    self.block(then);
                    self.mask = saved;
                    if has_else {
                        self.code.push(Ins::Jump(end));
                    }
                    self.code.push(Ins::Label(other));
                    if has_else {
                        self.block(els);
                        self.mask = saved;
                        self.code.push(Ins::Label(end));
                    }
                } else {
                    let m = if has_else || !then.is_empty() { self.masked(*cond, saved, false) } else { *cond };
                    self.branch(m, then);
                    self.mask = saved;
                    if has_else {
                        let m = self.masked(*cond, saved, true);
                        self.branch(m, els);
                        self.mask = saved;
                    }
                }
                if self.escapes(&[then, els], &[]) {
                    self.refresh(around);
                }
            }
            Node::Scope { region, body } => {
                let saved = self.mask;
                let end = self.label();
                self.exits.insert(*region, end);
                self.open(*region);
                self.block(body);
                self.code.push(Ins::Label(end));
                self.mask = saved;
            }
            Node::Loop { region, init, head, cond, inner, body, step, span } => {
                let saved = self.mask;
                self.block(init);
                self.open(*region);
                let (start, next, end) = (self.label(), self.label(), self.label());
                self.exits.insert(*region, end);
                self.exits.insert(*inner, next);
                let from = self.code.len();
                self.code.push(Ins::Label(start));
                self.block(head);
                let alive = self.alive.get(region).copied();
                if let Some(c) = cond {
                    if self.is_varying(*c) {
                        if let Some(a) = alive {
                            self.emit(Op::AndB, a, &[a, *c]);
                        }
                    } else {
                        self.code.push(Ins::JumpIfNot(*c, end));
                    }
                }
                if let Some(a) = alive {
                    self.code.push(Ins::JumpNone(a, end));
                }
                let around = self.mask;
                self.open(*inner);
                self.block(body);
                self.code.push(Ins::Label(next));
                self.mask = around;
                self.block(step);
                self.code.push(Ins::Back(start, *span));
                self.loops.push((from, self.code.len() - 1, *region));
                self.code.push(Ins::Label(end));
                self.mask = saved;
                if self.escapes(&[body], &[*region, *inner]) {
                    let parent = self.lir.regions[*region as usize].parent;
                    self.refresh(parent);
                }
            }
            Node::Leave { target, region } => {
                let p = path(&self.lir, *region, *target);
                let masked = p.iter().any(|r| r != target && self.narrowing[*r as usize]);
                match (masked, self.mask) {
                    (true, Some(m)) => {
                        // The mask can be the mask of the innermost region, so change it last.
                        for r in p.iter().rev() {
                            if let Some(a) = self.alive.get(r).copied().filter(|_| self.lir.regions[*r as usize].target) {
                                self.emit(Op::AndNotB, a, &[a, m]);
                            }
                        }
                    }
                    _ => {
                        if let Some(l) = self.exits.get(target) {
                            self.code.push(Ins::Jump(*l));
                        }
                    }
                }
            }
        }
    }

    fn masked(&mut self, cond: V, saved: Option<V>, invert: bool) -> V {
        if saved.is_none() && !invert {
            return cond;
        }
        let d = self.mask_reg(None);
        match (saved, invert) {
            (Some(m), true) => self.emit(Op::AndNotB, d, &[m, cond]),
            (Some(m), false) => self.emit(Op::AndB, d, &[m, cond]),
            (None, _) => self.emit(Op::NotB, d, &[cond]),
        }
        d
    }

    fn branch(&mut self, mask: V, block: &Block) {
        let size = self.size(block);
        if size == 0 {
            return;
        }
        let end = self.label();
        self.mask = Some(mask);
        // The test costs about as much as a few simple operations.
        if size > 6 {
            self.code.push(Ins::JumpNone(mask, end));
        }
        self.block(block);
        self.code.push(Ins::Label(end));
    }

    // --- Registers ---------------------------------------------------------------------

    /// Calls `f` with each varying register of an instruction, and with true for a write.
    fn visit(&self, ins: &Ins, mut f: impl FnMut(V, bool)) {
        let mut go = |v: V, write: bool| {
            if v != NONE && self.varying[v as usize] {
                f(v, write);
            }
        };
        let array = |g: &Id| slot_reg(&self.lir, self.lir.groups[*g as usize].first);
        match ins {
            Ins::Op { d, args, .. } => {
                args.iter().for_each(|a| go(*a, false));
                go(*d, true);
            }
            Ins::Pixels { d, x, y, .. } => {
                go(*x, false);
                go(*y, false);
                d.iter().for_each(|d| go(*d, true));
            }
            Ins::Get { d, group, index, .. } => {
                go(array(group), false);
                go(*index, false);
                go(*d, true);
            }
            Ins::Put { group, index, v, mask, .. } => {
                [*index, *v, *mask].into_iter().for_each(|a| go(a, false));
                go(array(group), true);
            }
            Ins::JumpNone(m, _) => go(*m, false),
            _ => {}
        }
    }

    fn is_slot(&self, v: V) -> bool {
        v as usize >= self.lir.vals.len()
    }

    fn home_of(&self, v: V) -> Option<Id> {
        if let Some(r) = self.home.get(&v) {
            return Some(*r);
        }
        let slot = (v as usize).checked_sub(self.lir.vals.len())?;
        self.lir.slots.get(slot).map(|g| self.lir.groups[*g as usize].region)
    }

    /// The first and the last instruction that needs each varying register.
    fn lives(&self) -> HashMap<V, (usize, usize)> {
        let mut lives: HashMap<V, (usize, usize)> = HashMap::new();
        for (i, ins) in self.code.iter().enumerate() {
            self.visit(ins, |v, _| {
                let l = lives.entry(v).or_insert((i, i));
                l.1 = i;
            });
        }
        for v in &self.lir.outputs {
            if let Some(l) = lives.get_mut(v) {
                l.1 = self.code.len();
            }
        }
        for (v, l) in &mut lives {
            for (start, end, region) in &self.loops {
                if l.0 > *end || l.1 < *start {
                    continue;
                }
                match self.home_of(*v) {
                    // A variable from outside of the loop keeps its value for the next round.
                    Some(home) => {
                        let inside = home != *region && path(&self.lir, home, 0).contains(region);
                        if !inside {
                            *l = (l.0.min(*start), l.1.max(*end));
                        }
                    }
                    None if l.0 < *start => l.1 = l.1.max(*end),
                    None => {}
                }
            }
        }
        lives
    }

    /// Lets a value and a slot use the same register if a copy between them has no effect.
    fn coalesce(&mut self) {
        let lives = self.lives();
        let mut reads: HashMap<V, BTreeSet<usize>> = HashMap::new();
        let mut writes: HashMap<V, BTreeSet<usize>> = HashMap::new();
        for (i, ins) in self.code.iter().enumerate() {
            self.visit(ins, |v, w| {
                (if w { &mut writes } else { &mut reads }).entry(v).or_default().insert(i);
            });
        }
        // The straight part of the code that contains each instruction.
        let mut part = 0;
        let parts: Vec<usize> = self
            .code
            .iter()
            .map(|i| {
                part += !matches!(i, Ins::Op { .. } | Ins::Pixels { .. } | Ins::Get { .. } | Ins::Put { .. }) as usize;
                part
            })
            .collect();
        let mut alias: HashMap<V, V> = HashMap::new();
        let none = BTreeSet::new();
        for i in 0..self.code.len() {
            let Ins::Op { op: Op::Mov, d, args: [s, ..] } = self.code[i] else { continue };
            if s == NONE || !self.varying[d as usize] || !self.varying[s as usize] || self.lir.outputs.contains(&d) || self.lir.outputs.contains(&s) {
                continue;
            }
            let dynamic = |v: V| {
                (v as usize)
                    .checked_sub(self.lir.vals.len())
                    .and_then(|k| self.lir.slots.get(k))
                    .is_some_and(|g| self.lir.groups[*g as usize].dynamic)
            };
            if dynamic(d) || dynamic(s) {
                continue;
            }
            let (value, slot) = match (self.is_slot(d), self.is_slot(s)) {
                (false, true) => (d, s),
                (true, false) => (s, d),
                _ => continue,
            };
            if alias.contains_key(&value) {
                continue;
            }
            let Some(live) = lives.get(&value).copied() else { continue };
            let slot_writes = writes.get(&slot).unwrap_or(&none);
            let free = if value == d {
                // A read: nothing writes to the slot while the value is in use.
                live.1 > i && slot_writes.range(i + 1..live.1).next().is_none()
            } else {
                // A write: the slot has no use between the calculation of the value and the copy.
                let Some(def) = writes.get(&value).and_then(|w| w.first().copied()) else { continue };
                let from_input = matches!(self.lir.vals.get(value as usize).map(|v| v.def), Some(Def::Input(_)));
                !from_input
                    && parts[def] == parts[i]
                    && slot_writes.range(def..i).next().is_none()
                    && reads.get(&slot).unwrap_or(&none).range(def + 1..=i).next().is_none()
                    && slot_writes.range(i + 1..live.1.max(i + 1)).next().is_none()
            };
            if !free {
                continue;
            }
            alias.insert(value, slot);
            for map in [&mut reads, &mut writes] {
                let moved = map.remove(&value).unwrap_or_default();
                map.entry(slot).or_default().extend(moved.into_iter().filter(|p| *p != i));
            }
            if let Some(w) = writes.get_mut(&slot) {
                w.remove(&i);
            }
        }
        let find = |v: &mut V| {
            if let Some(a) = alias.get(v) {
                *v = *a;
            }
        };
        for ins in &mut self.code {
            match ins {
                Ins::Op { d, args, .. } => {
                    args.iter_mut().for_each(find);
                    find(d);
                }
                Ins::Pixels { d, x, y, .. } => d.iter_mut().chain([x, y]).for_each(find),
                Ins::Get { d, index, .. } => [d, index].into_iter().for_each(find),
                Ins::Put { index, v, mask, .. } => [index, v, mask].into_iter().for_each(find),
                Ins::JumpNone(m, _) => find(m),
                _ => {}
            }
        }
    }

    fn assemble(mut self) -> Result<PassCode, String> {
        let mut out = PassCode { images: std::mem::take(&mut self.lir.images), ..PassCode::default() };
        let mut regs: HashMap<V, u16> = HashMap::new();
        // Varying registers: arrays first, then the others in the order of their first use.
        let mut next = 1;
        for g in self.lir.groups.iter().filter(|g| g.dynamic) {
            let first = slot_reg(&self.lir, g.first);
            if self.varying[first as usize] {
                for k in 0..g.len {
                    regs.insert(first + k, (next + k as usize).min(u16::MAX as usize) as u16);
                }
                next += g.len as usize;
            }
        }
        let mut list: Vec<(usize, usize, V)> = self.lives().into_iter().map(|(v, l)| (l.0, l.1, v)).filter(|l| !regs.contains_key(&l.2)).collect();
        list.sort_unstable();
        let mut free: BinaryHeap<Reverse<u16>> = BinaryHeap::new();
        let mut active: BinaryHeap<Reverse<(usize, u16)>> = BinaryHeap::new();
        for (from, to, v) in list {
            if self.lir.vals.get(v as usize).is_some_and(|v| v.def == Def::Input(Input::CoordX)) {
                regs.insert(v, 0);
                out.coord_x = Some(0);
                continue;
            }
            while let Some(Reverse((end, r))) = active.peek().copied().filter(|a| a.0.0 < from) {
                let _ = end;
                active.pop();
                free.push(Reverse(r));
            }
            let r = match free.pop() {
                Some(Reverse(r)) => r,
                None => {
                    next += 1;
                    (next - 1).min(u16::MAX as usize) as u16
                }
            };
            regs.insert(v, r);
            active.push(Reverse((to, r)));
        }
        if next > MAX_VARYINGS {
            return Err("The program needs too many variables at the same time.".into());
        }
        out.varyings = next;
        // The position is an output of some programs that do not calculate anything.
        for v in &self.lir.outputs {
            if self.lir.vals[*v as usize].def == Def::Input(Input::CoordX) {
                regs.insert(*v, 0);
                out.coord_x = Some(0);
            }
        }
        let mut a = Assembler { regs, uniforms: 0, out, lir: &self.lir, varying: &self.varying };
        let setup: Vec<Ins> = self.lir.setup.iter().chain(&self.lir.row).filter(|i| self.needed[**i as usize]).filter_map(|i| a.plain(*i)).collect();
        let count = self.lir.setup.iter().filter(|i| self.needed[**i as usize]).count();
        let first: Vec<Inst> = setup.iter().map(|i| a.inst(i, &[])).collect();
        a.out.setup = first[..count].to_vec();
        a.out.row = first[count..].to_vec();
        // Labels have no instruction, so count the real instructions first.
        let mut places = vec![0u16; self.labels];
        let mut n = 0usize;
        for i in &self.code {
            match i {
                Ins::Label(l) => places[*l] = n.min(u16::MAX as usize) as u16,
                _ => n += 1,
            }
        }
        if n >= u16::MAX as usize {
            return Err("The program is too large.".into());
        }
        let batch: Vec<Inst> = self.code.iter().filter(|i| !matches!(i, Ins::Label(_))).map(|i| a.inst(i, &places)).collect();
        a.out.batch = batch;
        a.out.outputs = self.lir.outputs.iter().map(|v| a.arg(*v)).collect();
        if a.uniforms > u16::MAX as usize {
            return Err("The program is too large.".into());
        }
        a.out.uniforms = a.uniforms;
        Ok(a.out)
    }
}

struct Assembler<'a> {
    regs: HashMap<V, u16>,
    uniforms: usize,
    out: PassCode,
    lir: &'a Lir,
    varying: &'a [bool],
}

impl Assembler<'_> {
    /// An instruction for a node that runs before the batches.
    fn plain(&self, node: Id) -> Option<Ins> {
        match &self.lir.nodes[node as usize] {
            Node::Op { op, d, args } => Some(Ins::Op { op: *op, d: *d, args: *args }),
            Node::Set { slot, v, .. } => Some(Ins::Op { op: Op::Mov, d: slot_reg(self.lir, *slot), args: [*v, NONE, NONE] }),
            _ => None,
        }
    }

    fn arg(&mut self, v: V) -> Arg {
        if v == NONE {
            return Arg { reg: 0, uniform: false };
        }
        if self.varying[v as usize] {
            return Arg { reg: self.regs.get(&v).copied().unwrap_or(0), uniform: false };
        }
        if let Some(r) = self.regs.get(&v) {
            return Arg { reg: *r, uniform: true };
        }
        let group = (v as usize)
            .checked_sub(self.lir.vals.len())
            .and_then(|k| self.lir.slots.get(k))
            .map(|g| self.lir.groups[*g as usize])
            .filter(|g| g.dynamic);
        if let Some(g) = group {
            let first = slot_reg(self.lir, g.first);
            for k in 0..g.len {
                self.regs.insert(first + k, (self.uniforms + k as usize).min(u16::MAX as usize) as u16);
            }
            self.uniforms += g.len as usize;
            return Arg { reg: self.regs[&v], uniform: true };
        }
        let r = self.uniforms.min(u16::MAX as usize) as u16;
        self.uniforms += 1;
        self.regs.insert(v, r);
        match self.lir.vals.get(v as usize).map(|v| v.def) {
            Some(Def::Const(bits)) => self.out.consts.push((r, bits)),
            Some(Def::Input(i)) => self.out.inputs.push((r, i)),
            _ => {}
        }
        Arg { reg: r, uniform: true }
    }

    fn inst(&mut self, ins: &Ins, places: &[u16]) -> Inst {
        let simple = |code: Code, a: u16, b: u16| Inst { code, mode: 0, d: 0, a, b, c: 0 };
        match ins {
            Ins::Op { op, d, args } => {
                let a = args.map(|v| self.arg(v));
                let d = self.arg(*d);
                let mode = a.iter().enumerate().map(|(i, a)| (a.uniform as u8) << i).sum();
                let code = if d.uniform { Code::U(*op) } else { Code::V(*op) };
                Inst { code, mode, d: d.reg, a: a[0].reg, b: a[1].reg, c: a[2].reg }
            }
            Ins::Pixels { d, image, nearest, kernel, x, y } => {
                // A channel without use gets a register that no other code reads.
                let spare = self.out.varyings as u16;
                let d = [0, 1, 2, 3].map(|k| self.regs.get(&d[k]).copied().unwrap_or(spare + k as u16));
                let (x, y) = (self.arg(*x), self.arg(*y));
                self.out.pixels.push(Pixels { d, image: *image, nearest: *nearest, kernel: *kernel, x, y });
                simple(Code::Pixels, self.out.pixels.len() as u16 - 1, 0)
            }
            Ins::Get { d, group, offset, stride, index } => self.element(*group, *offset, *stride, *index, *d, NONE, Code::Get),
            Ins::Put { group, offset, stride, index, v, mask } => self.element(*group, *offset, *stride, *index, *v, *mask, Code::Put),
            Ins::Label(_) => simple(Code::Jump, 0, 0),
            Ins::Jump(l) => simple(Code::Jump, places[*l], 0),
            Ins::JumpIfNot(c, l) => {
                let c = self.arg(*c);
                simple(Code::JumpIfNot, places[*l], c.reg)
            }
            Ins::JumpNone(m, l) => {
                let m = self.arg(*m);
                simple(Code::JumpNone, places[*l], m.reg)
            }
            Ins::Back(l, span) => {
                self.out.loops.push((0, *span));
                simple(Code::Back, places[*l], self.out.loops.len() as u16 - 1)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn element(&mut self, group: Id, offset: u32, stride: u32, index: V, value: V, mask: V, code: Code) -> Inst {
        let g = self.lir.groups[group as usize];
        let base = self.arg(slot_reg(self.lir, g.first));
        let (index, value) = (self.arg(index), self.arg(value));
        let mask = (mask != NONE).then(|| self.arg(mask).reg);
        self.out.elements.push(Element { base, len: g.len as u16, offset: offset as u16, stride: stride as u16, index, value, mask });
        Inst { code, mode: 0, d: 0, a: self.out.elements.len() as u16 - 1, b: 0, c: 0 }
    }
}
