//! The virtual machine. It runs each instruction for a batch of 64 pixels of a row.

pub use super::codegen::Inst;
use super::codegen::{Arg, Code, Element, PassCode};
use super::image::{KernelData, View};
use super::ops::{Bits, Op};

pub const LANES: usize = 64;

/// The values of one register for a batch.
#[derive(Clone, Copy)]
#[repr(align(64))]
pub struct Lane(pub [u32; LANES]);

pub const ZERO: Lane = Lane([0; LANES]);

/// The registers of one thread.
pub struct Regs {
    pub v: Vec<Lane>,
    pub u: Vec<u32>,
    tmp: [Lane; 3],
    /// Space for the pixels of one image row.
    pub line: Vec<[f32; 4]>,
    /// The number of instructions that this thread ran in loops.
    pub steps: u64,
}

impl Regs {
    pub fn new(code: &PassCode) -> Self {
        // Four more registers take the channels that the program does not use.
        Self { v: vec![ZERO; code.varyings + 4], u: vec![0; code.uniforms.max(1)], tmp: [ZERO; 3], line: Vec::new(), steps: 0 }
    }

    fn float(&self, a: Arg, i: usize) -> f32 {
        f32::from_bits(if a.uniform { self.u[a.reg as usize] } else { self.v[a.reg as usize].0[i] })
    }
}

/// The registers without the result register.
struct Others<'a> {
    lo: &'a [Lane],
    hi: &'a [Lane],
    tmp: &'a [Lane; 3],
}

impl Others<'_> {
    /// Register `r`. The result register is in `tmp[k]`.
    #[inline(always)]
    fn get(&self, r: u16, k: usize) -> &[u32; LANES] {
        let (r, d) = (r as usize, self.lo.len());
        if r < d {
            &self.lo[r].0
        } else if r > d {
            &self.hi[r - d - 1].0
        } else {
            &self.tmp[k].0
        }
    }
}

/// Splits the registers into the result register, the other registers and the uniform registers.
#[inline(always)]
fn split<'a>(regs: &'a mut Regs, i: &Inst, copy: [bool; 3]) -> Option<(&'a mut [u32; LANES], Others<'a>, &'a [u32])> {
    for (k, r) in [i.a, i.b, i.c].into_iter().enumerate() {
        if copy[k] && r == i.d && i.mode & (1 << k) == 0 {
            regs.tmp[k] = regs.v[r as usize];
        }
    }
    let (lo, rest) = regs.v.split_at_mut(i.d as usize);
    let (d, hi) = rest.split_first_mut()?;
    Some((&mut d.0, Others { lo, hi, tmp: &regs.tmp }, &regs.u))
}

macro_rules! each {
    ($d:ident, $i:ident, $e:expr) => {
        for $i in 0..LANES {
            $d[$i] = $e.store();
        }
    };
}

#[inline(never)]
pub fn map1<A: Bits, R: Bits>(regs: &mut Regs, i: &Inst, f: impl Fn(A) -> R) {
    let Some((d, o, u)) = split(regs, i, [true, false, false]) else { return };
    if i.mode & 1 != 0 {
        *d = [f(A::load(u[i.a as usize])).store(); LANES];
    } else {
        let a = o.get(i.a, 0);
        each!(d, k, f(A::load(a[k])));
    }
}

#[inline(never)]
pub fn map2<A: Bits, B: Bits, R: Bits>(regs: &mut Regs, i: &Inst, f: impl Fn(A, B) -> R) {
    let same = i.a == i.d && i.mode & 1 == 0;
    let Some((d, o, u)) = split(regs, i, [i.a == i.b, true, false]) else { return };
    match i.mode & 3 {
        0 if same && i.b != i.d => {
            let b = o.get(i.b, 1);
            each!(d, k, f(A::load(d[k]), B::load(b[k])));
        }
        0 => {
            let (a, b) = (o.get(i.a, 0), o.get(i.b, 1));
            each!(d, k, f(A::load(a[k]), B::load(b[k])));
        }
        1 => {
            let (a, b) = (A::load(u[i.a as usize]), o.get(i.b, 1));
            each!(d, k, f(a, B::load(b[k])));
        }
        2 if same => {
            let b = B::load(u[i.b as usize]);
            each!(d, k, f(A::load(d[k]), b));
        }
        2 => {
            let (a, b) = (o.get(i.a, 0), B::load(u[i.b as usize]));
            each!(d, k, f(A::load(a[k]), b));
        }
        _ => *d = [f(A::load(u[i.a as usize]), B::load(u[i.b as usize])).store(); LANES],
    }
}

#[inline(never)]
pub fn map3<A: Bits, B: Bits, C: Bits, R: Bits>(regs: &mut Regs, i: &Inst, f: impl Fn(A, B, C) -> R) {
    let same = i.c == i.d && i.mode & 4 == 0;
    let Some((d, o, u)) = split(regs, i, [true, true, !same]) else { return };
    let (ua, ub, uc) = (i.mode & 1 != 0, i.mode & 2 != 0, i.mode & 4 != 0);
    let scalar = |on: bool, r: u16| if on { u[r as usize] } else { 0 };
    let (xa, xb, xc) = (A::load(scalar(ua, i.a)), B::load(scalar(ub, i.b)), C::load(scalar(uc, i.c)));
    let lane = |on: bool, r: u16, k: usize| if on { &o.tmp[k].0 } else { o.get(r, k) };
    let (a, b) = (lane(ua, i.a, 0), lane(ub, i.b, 1));
    if same {
        match i.mode & 3 {
            0 => each!(d, k, f(A::load(a[k]), B::load(b[k]), C::load(d[k]))),
            1 => each!(d, k, f(xa, B::load(b[k]), C::load(d[k]))),
            2 => each!(d, k, f(A::load(a[k]), xb, C::load(d[k]))),
            _ => each!(d, k, f(xa, xb, C::load(d[k]))),
        }
        return;
    }
    let c = lane(uc, i.c, 2);
    match i.mode & 7 {
        0 => each!(d, k, f(A::load(a[k]), B::load(b[k]), C::load(c[k]))),
        1 => each!(d, k, f(xa, B::load(b[k]), C::load(c[k]))),
        2 => each!(d, k, f(A::load(a[k]), xb, C::load(c[k]))),
        3 => each!(d, k, f(xa, xb, C::load(c[k]))),
        4 => each!(d, k, f(A::load(a[k]), B::load(b[k]), xc)),
        5 => each!(d, k, f(xa, B::load(b[k]), xc)),
        6 => each!(d, k, f(A::load(a[k]), xb, xc)),
        _ => *d = [f(xa, xb, xc).store(); LANES],
    }
}

/// What a program needs besides its registers.
pub struct Env<'a> {
    pub code: &'a PassCode,
    pub views: &'a [View<'a>],
    pub kernels: &'a [KernelData],
    /// The largest number of steps for one batch.
    pub limit: u64,
}

/// The program ran too long. The number is the position in the list of loops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooLong(pub usize);

/// Runs instructions for a batch with `n` pixels. The registers after pixel `n` have the values
/// of the last pixel, so they never need more steps than the real pixels.
pub fn run(list: &[Inst], regs: &mut Regs, env: &Env, n: usize) -> Result<(), TooLong> {
    let mut at = 0;
    let limit = regs.steps + env.limit;
    while let Some(i) = list.get(at) {
        at += 1;
        match i.code {
            Code::V(op) => op.run(regs, i),
            Code::U(op) => {
                let get = |k: u8, r: u16| if i.mode & (1 << k) != 0 { regs.u[r as usize] } else { 0 };
                regs.u[i.d as usize] = op.eval(get(0, i.a), get(1, i.b), get(2, i.c));
            }
            Code::Pixels => {
                let p = &env.code.pixels[i.a as usize];
                let y_same = p.y.uniform;
                let x: [f32; LANES] = std::array::from_fn(|k| regs.float(p.x, k));
                let y: [f32; LANES] = if y_same { [regs.float(p.y, 0); LANES] } else { std::array::from_fn(|k| regs.float(p.y, k)) };
                let mut line = std::mem::take(&mut regs.line);
                if let Ok([r, g, b, a]) = regs.v.get_disjoint_mut(p.d.map(|d| d as usize)) {
                    let view = &env.views[p.image as usize];
                    let kernel = p.kernel.map(|(k, axis)| (&env.kernels[k as usize], axis));
                    view.read(&x, &y, y_same, n, p.nearest, kernel, &mut line, [&mut r.0, &mut g.0, &mut b.0, &mut a.0]);
                }
                regs.line = line;
            }
            Code::Get => get(regs, &env.code.elements[i.a as usize]),
            Code::Put => put(regs, &env.code.elements[i.a as usize]),
            Code::Jump => at = i.a as usize,
            Code::JumpIfNot => {
                if regs.u[i.b as usize] == 0 {
                    at = i.a as usize;
                }
            }
            Code::JumpNone => {
                if regs.v[i.b as usize].0.iter().fold(0, |m, v| m | v) == 0 {
                    at = i.a as usize;
                }
            }
            Code::Back => {
                regs.steps += (at - i.a as usize) as u64;
                if regs.steps > limit {
                    return Err(TooLong(i.b as usize));
                }
                at = i.a as usize;
            }
        }
    }
    Ok(())
}

/// The register of an element for pixel `k`. The compiler has limited the index.
fn element(regs: &Regs, e: &Element, k: usize) -> usize {
    let i = if e.index.uniform { regs.u[e.index.reg as usize] } else { regs.v[e.index.reg as usize].0[k] } as usize;
    e.base.reg as usize + (e.offset as usize + i.saturating_mul(e.stride as usize)).min(e.len as usize - 1)
}

fn get(regs: &mut Regs, e: &Element) {
    let d = e.value.reg as usize;
    if e.value.uniform {
        regs.u[d] = regs.u[element(regs, e, 0)];
    } else if e.index.uniform {
        let r = element(regs, e, 0);
        regs.v[d] = if e.base.uniform { Lane([regs.u[r]; LANES]) } else { regs.v[r] };
    } else {
        let out: [u32; LANES] = std::array::from_fn(|k| {
            let r = element(regs, e, k);
            if e.base.uniform { regs.u[r] } else { regs.v[r].0[k] }
        });
        regs.v[d].0 = out;
    }
}

fn put(regs: &mut Regs, e: &Element) {
    if e.base.uniform {
        let r = element(regs, e, 0);
        regs.u[r] = regs.u[e.value.reg as usize];
        return;
    }
    for k in 0..LANES {
        if e.mask.is_none_or(|m| regs.v[m as usize].0[k] != 0) {
            let r = element(regs, e, k);
            regs.v[r].0[k] = if e.value.uniform { regs.u[e.value.reg as usize] } else { regs.v[e.value.reg as usize].0[k] };
        }
    }
}

/// Used by the constant folder in tests to compare single operations.
#[cfg(test)]
pub fn run_op(op: Op, regs: &mut Regs, i: &Inst) {
    op.run(regs, i);
}
