//! The integer transform and the quantization (parts 8.5.9 to 8.5.12 of the standard).

use super::cavlc::MAX_LEVEL;

/// The position in the block for each place in the scan.
pub const SCAN: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];

pub type Block = [i32; 16];

/// The quantization for one value of QP.
pub struct Quant {
    forward: Block,
    back: Block,
    shift: u32,
    qp: u32,
    /// The part of one step that the rounding adds.
    round: i32,
}

impl Quant {
    pub fn new(qp: u32, intra: bool) -> Quant {
        const MF: [[i32; 3]; 6] =
            [[13107, 8066, 5243], [11916, 7490, 4660], [10082, 6554, 4194], [9362, 5825, 3647], [8192, 5243, 3355], [7282, 4559, 2893]];
        const V: [[i32; 3]; 6] = [[10, 13, 16], [11, 14, 18], [13, 16, 20], [14, 18, 23], [16, 20, 25], [18, 23, 29]];
        // The class of a position: both coordinates even, one of them odd, or both odd.
        let class = |i: usize| (i % 4 % 2) + (i / 4 % 2);
        let m = (qp % 6) as usize;
        let shift = 15 + qp / 6;
        Quant {
            forward: std::array::from_fn(|i| MF[m][class(i)]),
            back: std::array::from_fn(|i| V[m][class(i)]),
            shift,
            qp,
            round: (1 << shift) / if intra { 3 } else { 6 },
        }
    }

    fn level(&self, v: i32, factor: i32, extra: u32) -> i32 {
        let l = ((v.abs() * factor + (self.round << extra)) >> (self.shift + extra)).min(MAX_LEVEL);
        if v < 0 { -l } else { l }
    }

    /// Quantizes the coefficients from the place `first` of the block. The result is in the order
    /// of the block.
    pub fn quantize(&self, c: &mut Block, first: usize) {
        for i in first..16 {
            c[i] = self.level(c[i], self.forward[i], 0);
        }
    }

    pub fn restore(&self, c: &mut Block, first: usize) {
        for i in first..16 {
            c[i] = (c[i] * self.back[i]) << (self.qp / 6);
        }
    }

    /// The DC coefficients of the 16 luma blocks: gives the levels, and the values for the blocks.
    pub fn luma_dc(&self, dc: &Block) -> (Block, Block) {
        let t = hadamard(dc);
        let levels: Block = t.map(|v| self.level((v + 1) >> 1, self.forward[0], 1));
        let (scale, step) = (self.back[0] * 16, self.qp / 6);
        let back = hadamard(&levels).map(|f| if step >= 6 { (f * scale) << (step - 6) } else { (f * scale + (1 << (5 - step))) >> (6 - step) });
        (levels, back)
    }

    /// The same for the four DC coefficients of a chroma plane.
    pub fn chroma_dc(&self, dc: [i32; 4]) -> ([i32; 4], [i32; 4]) {
        let turn = |[a, b, c, d]: [i32; 4]| [a + b + c + d, a - b + c - d, a + b - c - d, a - b - c + d];
        let levels = turn(dc).map(|v| self.level(v, self.forward[0], 1));
        let back = turn(levels).map(|f| ((f * self.back[0] * 16) << (self.qp / 6)) >> 5);
        (levels, back)
    }
}

fn hadamard(c: &Block) -> Block {
    let line = |[a, b, c, d]: [i32; 4]| [a + b + c + d, a + b - c - d, a - b - c + d, a - b + c - d];
    both(c, line, line)
}

/// Uses a function on each row and then on each column.
fn both(c: &Block, rows: impl Fn([i32; 4]) -> [i32; 4], columns: impl Fn([i32; 4]) -> [i32; 4]) -> Block {
    let mut t = [0; 16];
    for y in 0..4 {
        t[y * 4..][..4].copy_from_slice(&rows([c[y * 4], c[y * 4 + 1], c[y * 4 + 2], c[y * 4 + 3]]));
    }
    let mut out = [0; 16];
    for x in 0..4 {
        let l = columns([t[x], t[x + 4], t[x + 8], t[x + 12]]);
        (0..4).for_each(|y| out[y * 4 + x] = l[y]);
    }
    out
}

pub fn forward(c: &Block) -> Block {
    let line = |[a, b, c, d]: [i32; 4]| {
        let (s0, s1, d0, d1) = (a + d, b + c, a - d, b - c);
        [s0 + s1, 2 * d0 + d1, s0 - s1, d0 - 2 * d1]
    };
    both(c, line, line)
}

pub fn inverse(c: &Block) -> Block {
    let line = |[a, b, c, d]: [i32; 4]| {
        let (e0, e1, e2, e3) = (a + c, a - c, (b >> 1) - d, b + (d >> 1));
        [e0 + e3, e1 + e2, e1 - e2, e0 - e3]
    };
    both(c, line, line).map(|v| (v + 32) >> 6)
}

/// The sum of the Hadamard coefficients of a difference. It estimates the number of bits better
/// than the sum of the differences.
pub fn cost(c: &Block) -> u32 {
    (hadamard(c).iter().map(|v| v.unsigned_abs()).sum::<u32>() + 1) / 2
}
