//! One slice: some rows of macroblocks. A slice needs no data of the other slices of its picture.

use super::bits::{BitWriter, nal, se_len};
use super::cavlc::{self, Near};
use super::predict::{Edge, Reference, small, square};
use super::transform::{self, Block, Quant, SCAN};

pub struct Job<'a> {
    /// The rows of this slice: luma, blue difference, red difference.
    pub source: [&'a [u8]; 3],
    /// The picture that the decoder will have.
    pub result: [&'a mut [u8]; 3],
    pub width: usize,
    /// The number of macroblock rows above this slice.
    pub first_row: usize,
    /// None for a picture without motion.
    pub reference: Option<&'a Reference>,
    pub qp: u32,
    pub frame_num: u32,
    /// The number of the key frame, when this is one.
    pub key: Option<u32>,
}

/// The numbers for `coded_block_pattern`: for 4 x 4 prediction, and for motion.
const PATTERN: [[u8; 48]; 2] = [
    [
        47, 31, 15, 0, 23, 27, 29, 30, 7, 11, 13, 14, 39, 43, 45, 46, 16, 3, 5, 10, 12, 19, 21, 26, 28, 35, 37, 42, 44, 1, 2, 4, 8, 17, 18, 20, 24,
        6, 9, 22, 25, 32, 33, 34, 36, 40, 38, 41,
    ],
    [
        0, 16, 1, 2, 4, 8, 32, 3, 5, 10, 12, 15, 47, 7, 11, 13, 14, 6, 9, 31, 35, 37, 42, 44, 33, 34, 36, 40, 39, 43, 45, 46, 17, 18, 20, 24, 19, 21,
        26, 28, 23, 27, 29, 30, 22, 25, 38, 41,
    ],
];

/// The place of the 4 x 4 blocks in the order of the file.
const ORDER: [usize; 16] = [0, 1, 4, 5, 2, 3, 6, 7, 8, 9, 12, 13, 10, 11, 14, 15];

/// The quantization of chroma for each luma QP from 30.
const CHROMA_QP: [u8; 22] = [29, 30, 31, 32, 32, 33, 34, 34, 35, 35, 36, 36, 37, 37, 37, 38, 38, 38, 39, 39, 39, 39];

/// The prediction of 4 x 4 blocks is off. With the compiler option `codegen-units=1`, a decoder
/// did not give the same picture as the encoder. The reason is not known.
const SMALL_BLOCKS: bool = false;

type Vector = [i32; 2];

/// All levels of one macroblock, in the order of the scan.
#[derive(Default)]
struct Levels {
    dc: Block,
    luma: [Block; 16],
    chroma_dc: [[i32; 4]; 2],
    chroma: [[Block; 4]; 2],
}

impl Levels {
    /// The groups of blocks that have data: 4 bits for luma, and 0 to 2 for chroma.
    fn pattern(&self) -> usize {
        let any = |b: &Block| b.iter().any(|v| *v != 0);
        let luma = (0..16).filter(|i| any(&self.luma[*i])).fold(0, |p, i| p | 1 << (i / 8 * 2 + i % 4 / 2));
        let chroma = if self.chroma.iter().flatten().any(any) { 2 } else { usize::from(self.chroma_dc.iter().flatten().any(|v| *v != 0)) };
        luma | chroma << 4
    }
}

struct Slice<'a> {
    job: Job<'a>,
    w: BitWriter,
    columns: usize,
    /// The numbers of coefficients: 16 luma blocks and 4 blocks for each chroma plane.
    counts: Vec<[u8; 24]>,
    /// The modes of the 4 x 4 prediction. Other macroblocks count as mode 2.
    modes: Vec<[u8; 16]>,
    /// The motion of the macroblocks that are ready. None: no motion.
    vectors: Vec<Option<Vector>>,
    skipped: u32,
    /// The price of one bit in the units of [`transform::cost`].
    price: u32,
    intra: [Quant; 2],
    inter: [Quant; 2],
}

/// Encodes one slice and gives its NAL unit.
pub fn encode(job: Job) -> Vec<u8> {
    let columns = job.width / 16;
    let rows = job.source[0].len() / (job.width * 16);
    let mut w = BitWriter::default();
    w.ue((job.first_row * columns) as u32);
    w.ue(if job.reference.is_some() { 5 } else { 7 });
    w.ue(0);
    w.put(8, job.frame_num);
    if let Some(k) = job.key {
        w.ue(k);
    }
    if job.reference.is_some() {
        w.put(2, 0);
    }
    w.put(if job.key.is_some() { 2 } else { 1 }, 0);
    w.se(job.qp as i32 - 26);
    // The filter for the edges of the blocks is off.
    w.ue(1);
    let chroma_qp = if job.qp < 30 { job.qp } else { CHROMA_QP[job.qp as usize - 30] as u32 };
    let header = if job.key.is_some() { 0x65 } else { 0x61 };
    let mut s = Slice {
        w,
        columns,
        counts: Vec::with_capacity(rows * columns),
        modes: Vec::with_capacity(rows * columns),
        vectors: Vec::with_capacity(rows * columns),
        skipped: 0,
        price: (0.9 * 2f32.powf((job.qp as f32 - 12.0) / 6.0)).round().max(1.0) as u32,
        intra: [Quant::new(job.qp, true), Quant::new(chroma_qp, true)],
        inter: [Quant::new(job.qp, false), Quant::new(chroma_qp, false)],
        job,
    };
    for i in 0..rows * columns {
        s.macroblock(i % columns, i / columns);
    }
    if s.skipped > 0 {
        s.w.ue(s.skipped);
    }
    nal(header, &s.w.finish())
}

fn median(a: i32, b: i32, c: i32) -> i32 {
    a.max(b).min(a.min(b).max(c))
}

impl Slice<'_> {
    /// The data of the left, top and top right neighbors. The top left one replaces the last.
    fn near(&self, x: usize, y: usize) -> [Option<Option<Vector>>; 3] {
        let i = y * self.columns + x;
        let get = |ok: bool, back: usize| ok.then(|| self.vectors[i - back]);
        let corner = if x + 1 < self.columns { get(y > 0, self.columns.saturating_sub(1)) } else { get(y > 0 && x > 0, self.columns + 1) };
        [get(x > 0, 1), get(y > 0, self.columns), corner]
    }

    fn predicted(&self, x: usize, y: usize) -> Vector {
        let [a, b, c] = self.near(x, y);
        if let (Some(a), None, None) = (a, b, c) {
            return a.unwrap_or_default();
        }
        let list = [a.flatten(), b.flatten(), c.flatten()];
        let known: Vec<Vector> = list.iter().flatten().copied().collect();
        if let [one] = known[..] {
            return one;
        }
        let [a, b, c] = list.map(Option::unwrap_or_default);
        [median(a[0], b[0], c[0]), median(a[1], b[1], c[1])]
    }

    /// The motion of a macroblock that the file skips.
    fn skip_vector(&self, x: usize, y: usize) -> Vector {
        let [a, b, _] = self.near(x, y);
        let still = |v: Option<Option<Vector>>| v.is_none_or(|v| v == Some([0, 0]));
        if still(a) || still(b) { [0, 0] } else { self.predicted(x, y) }
    }

    fn source_block(&self, x: usize, y: usize) -> &[u8] {
        &self.job.source[0][y * 16 * self.job.width + x * 16..]
    }

    /// Searches the motion: large steps first, then single pixels, then parts of a pixel.
    fn search(&self, r: &Reference, x: usize, y: usize, base: Vector) -> Option<Vector> {
        let src = self.source_block(x, y);
        let (px, py) = (x as i32 * 64, (y + self.job.first_row) as i32 * 64);
        let price = self.price;
        let test = |v: Vector| {
            let ok = v[1].abs() <= 60 * 4 && v[0].abs() <= 500 * 4 && r.contains(px + v[0], py + v[1]);
            ok.then(|| r.sad(src, self.job.width, px + v[0], py + v[1]) + price * (se_len(v[0] - base[0]) + se_len(v[1] - base[1])))
        };
        let full = |v: Vector| v.map(|c| (c + 2) >> 2 << 2);
        let mut best: Option<(u32, Vector)> = None;
        for v in self.near(x, y).into_iter().flatten().flatten().map(full).chain([full(base), [0, 0]]) {
            if let Some(c) = test(v).filter(|c| best.is_none_or(|b| *c < b.0)) {
                best = Some((c, v));
            }
        }
        let (mut cost, mut v) = best?;
        const CROSS: &[Vector] = &[[1, 0], [-1, 0], [0, 1], [0, -1]];
        const RING: &[Vector] = &[[1, 0], [-1, 0], [0, 1], [0, -1], [1, 1], [-1, 1], [1, -1], [-1, -1]];
        for (step, places, turns) in [(32, RING, 6), (16, CROSS, 6), (8, CROSS, 8), (4, CROSS, 16), (2, RING, 1), (1, RING, 1)] {
            if step > 4 && cost < 512 {
                continue;
            }
            for _ in 0..turns {
                let center = v;
                for d in places {
                    let n = [center[0] + d[0] * step, center[1] + d[1] * step];
                    if let Some(c) = test(n).filter(|c| *c < cost) {
                        (cost, v) = (c, n);
                    }
                }
                if v == center {
                    break;
                }
            }
        }
        Some(v)
    }

    /// The difference between the source and a prediction, for one 4 x 4 block.
    fn difference(&self, plane: usize, stride: usize, x: usize, y: usize, p: impl Fn(usize) -> i32) -> Block {
        let src = &self.job.source[plane][y * stride + x..];
        std::array::from_fn(|i| src[i / 4 * stride + i % 4] as i32 - p(i))
    }

    fn store(&mut self, plane: usize, stride: usize, x: usize, y: usize, p: impl Fn(usize) -> i32, c: &Block) {
        let d = transform::inverse(c);
        let out = &mut self.job.result[plane][y * stride + x..];
        (0..16).for_each(|i| out[i / 4 * stride + i % 4] = (p(i) + d[i]).clamp(0, 255) as u8);
    }

    /// Writes the levels of the luma blocks and the picture that they give.
    fn luma(&mut self, x: usize, y: usize, p: &[u8; 256], intra: bool, out: &mut Levels) {
        let stride = self.job.width;
        let at = |b: usize| (b % 4 * 4, b / 4 * 4);
        let pixel = |b: usize| move |i: usize| p[(b / 4 * 4 + i / 4) * 16 + b % 4 * 4 + i % 4] as i32;
        let mut blocks: [Block; 16] =
            std::array::from_fn(|b| transform::forward(&self.difference(0, stride, x * 16 + at(b).0, y * 16 + at(b).1, pixel(b))));
        let q = if intra { &self.intra[0] } else { &self.inter[0] };
        let first = usize::from(intra);
        let mut back = [0; 16];
        if intra {
            let (levels, values) = q.luma_dc(&std::array::from_fn(|b| blocks[b][0]));
            (out.dc, back) = (SCAN.map(|i| levels[i]), values);
        }
        for (b, c) in blocks.iter_mut().enumerate() {
            q.quantize(c, first);
            if intra {
                c[0] = 0;
            }
            out.luma[b] = SCAN.map(|i| c[i]);
            q.restore(c, first);
            if intra {
                c[0] = back[b];
            }
        }
        for (b, c) in blocks.iter().enumerate() {
            self.store(0, stride, x * 16 + at(b).0, y * 16 + at(b).1, pixel(b), c);
        }
    }

    fn chroma(&mut self, x: usize, y: usize, p: &[[u8; 64]; 2], intra: bool, out: &mut Levels) {
        let stride = self.job.width / 2;
        for plane in 0..2 {
            let at = |b: usize| (x * 8 + b % 2 * 4, y * 8 + b / 2 * 4);
            let pixel = |b: usize| move |i: usize| p[plane][(b / 2 * 4 + i / 4) * 8 + b % 2 * 4 + i % 4] as i32;
            let mut blocks: [Block; 4] = std::array::from_fn(|b| transform::forward(&self.difference(plane + 1, stride, at(b).0, at(b).1, pixel(b))));
            let q = if intra { &self.intra[1] } else { &self.inter[1] };
            let (levels, back) = q.chroma_dc(std::array::from_fn(|b| blocks[b][0]));
            out.chroma_dc[plane] = levels;
            for (b, c) in blocks.iter_mut().enumerate() {
                q.quantize(c, 1);
                c[0] = 0;
                out.chroma[plane][b] = SCAN.map(|i| c[i]);
                q.restore(c, 1);
                c[0] = back[b];
            }
            for (b, c) in blocks.iter().enumerate() {
                self.store(plane + 1, stride, at(b).0, at(b).1, pixel(b), c);
            }
        }
    }

    fn cost(&self, x: usize, y: usize, p: &[u8; 256]) -> u32 {
        (0..16)
            .map(|b| {
                let d = self.difference(0, self.job.width, x * 16 + b % 4 * 4, y * 16 + b / 4 * 4, |i| {
                    p[(b / 4 * 4 + i / 4) * 16 + b % 4 * 4 + i % 4] as i32
                });
                transform::cost(&d)
            })
            .sum()
    }

    /// The pixels around a 4 x 4 block, and which of them exist: left, top.
    fn edge(&self, x: usize, y: usize, b: usize) -> (Edge, bool, bool) {
        let (bx, by) = (b % 4, b / 4);
        let (px, py, stride, r) = (x * 16 + bx * 4, y * 16 + by * 4, self.job.width, &self.job.result[0]);
        let (left, top) = (px > 0, py > 0);
        // The block at the top right must come before this block in the file.
        let right = top && if by == 0 { bx < 3 || x + 1 < self.columns } else { bx < 3 && !matches!(b, 5 | 13) };
        let mut e = [128; 13];
        if left {
            (0..4).for_each(|j| e[3 - j] = r[(py + j) * stride + px - 1] as i32);
        }
        if top {
            let row = &r[(py - 1) * stride..];
            (0..8).for_each(|i| e[5 + i] = row[px + if right { i } else { i.min(3) }] as i32);
            if left {
                e[4] = row[px - 1] as i32;
            }
        }
        (e, left, top)
    }

    /// The mode that the neighbors predict for a 4 x 4 block.
    fn expected(&self, x: usize, y: usize, b: usize, now: &[u8; 16]) -> u8 {
        let i = y * self.columns + x;
        let left = if b % 4 > 0 { Some(now[b - 1]) } else { (x > 0).then(|| self.modes[i - 1][b + 3]) };
        let top = if b >= 4 { Some(now[b - 4]) } else { (y > 0).then(|| self.modes[i - self.columns][b + 12]) };
        left.zip(top).map_or(2, |(a, b)| a.min(b))
    }

    /// Predicts each 4 x 4 block from its neighbors. Gives the modes, or None when the cost is
    /// above the limit.
    fn small_blocks(&mut self, x: usize, y: usize, limit: u32, out: &mut Levels) -> Option<[u8; 16]> {
        if !SMALL_BLOCKS {
            return None;
        }
        let mut modes = [2u8; 16];
        let mut total = self.price * 4;
        for b in ORDER {
            let (e, left, top) = self.edge(x, y, b);
            let expected = self.expected(x, y, b, &modes);
            let (px, py, stride) = (x * 16 + b % 4 * 4, y * 16 + b / 4 * 4, self.job.width);
            let mut best = (u32::MAX, 2, [0; 16]);
            for mode in 0..9u8 {
                let exists = match mode {
                    0 | 3 | 7 => top,
                    1 | 8 => left,
                    2 => true,
                    _ => left && top,
                };
                if !exists {
                    continue;
                }
                let p = small(&e, mode, left, top);
                let c = transform::cost(&self.difference(0, stride, px, py, |i| p[i])) + self.price * if mode == expected { 1 } else { 4 };
                if c < best.0 {
                    best = (c, mode, p);
                }
            }
            total += best.0;
            if total >= limit {
                return None;
            }
            modes[b] = best.1;
            let p = best.2;
            let mut c = transform::forward(&self.difference(0, stride, px, py, |i| p[i]));
            self.intra[0].quantize(&mut c, 0);
            out.luma[b] = SCAN.map(|i| c[i]);
            self.intra[0].restore(&mut c, 0);
            self.store(0, stride, px, py, |i| p[i], &c);
        }
        Some(modes)
    }

    fn macroblock(&mut self, x: usize, y: usize) {
        let mut limit = u32::MAX;
        let mut motion = None;
        if let Some(r) = self.job.reference {
            let (px, py) = (x as i32 * 64, (y + self.job.first_row) as i32 * 64);
            let skip = self.skip_vector(x, y);
            if r.contains(px + skip[0], py + skip[1]) {
                let (luma, chroma) = r.block(px + skip[0], py + skip[1]);
                let mut l = Levels::default();
                self.luma(x, y, &luma, false, &mut l);
                self.chroma(x, y, &chroma, false, &mut l);
                if l.pattern() == 0 {
                    self.skipped += 1;
                    self.counts.push([0; 24]);
                    self.modes.push([2; 16]);
                    self.vectors.push(Some(skip));
                    return;
                }
            }
            let base = self.predicted(x, y);
            if let Some(v) = self.search(r, x, y, base) {
                let p = r.block(px + v[0], py + v[1]);
                limit = self.cost(x, y, &p.0) + self.price * (2 + se_len(v[0] - base[0]) + se_len(v[1] - base[1]));
                motion = Some((v, base, p));
            }
        }
        // The prediction from the same picture is slow, so it needs a reason.
        if let Some((v, base, p)) = motion.as_ref().filter(|_| limit < 256 + 24 * self.price) {
            return self.write_motion(x, y, *v, *base, p);
        }
        let mut p = [0u8; 256];
        let mut large = None;
        for mode in 0..4u8 {
            let mut t = [0u8; 256];
            if square(self.job.result[0], self.job.width, (x * 16, y * 16), 16, mode, &mut t) {
                let c = self.cost(x, y, &t) + self.price * 6;
                if c < limit {
                    (limit, large, p) = (c, Some(mode), t);
                }
            }
        }
        let mut l = Levels::default();
        let modes = self.small_blocks(x, y, limit, &mut l);
        if modes.is_none() {
            l = Levels::default();
            match (large, &motion) {
                (Some(_), _) => self.luma(x, y, &p, true, &mut l),
                (None, Some((v, base, p))) => return self.write_motion(x, y, *v, *base, p),
                (None, None) => {}
            }
        }
        // The chroma modes have other numbers: mean value, horizontal, vertical, plane.
        let mut best = (u32::MAX, 0, [[0u8; 64]; 2]);
        for (number, mode) in [2u8, 1, 0, 3].into_iter().enumerate() {
            let mut t = [[0u8; 64]; 2];
            let stride = self.job.width / 2;
            if (0..2).all(|k| square(self.job.result[k + 1], stride, (x * 8, y * 8), 8, mode, &mut t[k])) {
                let c: u32 = (0..8)
                    .map(|b| {
                        let (k, b) = (b / 4, b % 4);
                        let d = self.difference(k + 1, stride, x * 8 + b % 2 * 4, y * 8 + b / 2 * 4, |i| {
                            t[k][(b / 2 * 4 + i / 4) * 8 + b % 2 * 4 + i % 4] as i32
                        });
                        transform::cost(&d)
                    })
                    .sum();
                if c < best.0 {
                    best = (c, number as u32, t);
                }
            }
        }
        self.chroma(x, y, &best.2, true, &mut l);
        let pattern = l.pattern();
        // In a picture with motion, the numbers of these types start after the five motion types.
        let offset = if self.job.reference.is_some() {
            self.w.ue(self.skipped);
            self.skipped = 0;
            5
        } else {
            0
        };
        match modes {
            Some(m) => {
                self.w.ue(offset);
                for b in ORDER {
                    let e = self.expected(x, y, b, &m);
                    self.w.flag(m[b] == e);
                    if m[b] != e {
                        self.w.put(3, (m[b] - u8::from(m[b] > e)) as u32);
                    }
                }
                self.w.ue(best.1);
                self.pattern(0, pattern);
                self.blocks(x, y, &l, pattern, false);
            }
            None => {
                let all = pattern & 15 != 0;
                self.w.ue(offset + 1 + large.unwrap_or(2) as u32 + 4 * (pattern as u32 >> 4) + if all { 12 } else { 0 });
                self.w.ue(best.1);
                self.w.se(0);
                self.blocks(x, y, &l, if all { pattern | 15 } else { pattern }, true);
            }
        }
        self.modes.push(modes.unwrap_or([2; 16]));
        self.vectors.push(None);
    }

    fn write_motion(&mut self, x: usize, y: usize, v: Vector, base: Vector, p: &([u8; 256], [[u8; 64]; 2])) {
        let mut l = Levels::default();
        self.luma(x, y, &p.0, false, &mut l);
        self.chroma(x, y, &p.1, false, &mut l);
        let pattern = l.pattern();
        self.w.ue(self.skipped);
        self.skipped = 0;
        self.w.ue(0);
        self.w.se(v[0] - base[0]);
        self.w.se(v[1] - base[1]);
        self.pattern(1, pattern);
        self.blocks(x, y, &l, pattern, false);
        self.modes.push([2; 16]);
        self.vectors.push(Some(v));
    }

    fn pattern(&mut self, table: usize, pattern: usize) {
        let code = PATTERN[table].iter().position(|p| *p as usize == pattern).unwrap_or(0);
        self.w.ue(code as u32);
        if pattern != 0 {
            // The quantization is the same in the complete slice.
            self.w.se(0);
        }
    }

    /// The mean number of coefficients in the left and the top block. `first` and `n` select the
    /// plane: its first number and the blocks in one row.
    fn expected_count(&self, x: usize, y: usize, now: &[u8; 24], first: usize, n: usize, b: usize) -> u32 {
        let i = y * self.columns + x;
        let left = if b % n > 0 { Some(now[first + b - 1]) } else { (x > 0).then(|| self.counts[i - 1][first + b + n - 1]) };
        let top = if b >= n { Some(now[first + b - n]) } else { (y > 0).then(|| self.counts[i - self.columns][first + b + n * (n - 1)]) };
        match (left, top) {
            (Some(a), Some(b)) => (a as u32 + b as u32 + 1) >> 1,
            (Some(a), None) | (None, Some(a)) => a as u32,
            _ => 0,
        }
    }

    fn blocks(&mut self, x: usize, y: usize, l: &Levels, pattern: usize, large: bool) {
        let mut now = [0u8; 24];
        if large {
            let k = self.expected_count(x, y, &now, 0, 4, 0);
            cavlc::write(&mut self.w, &l.dc, Near::Luma(k));
        }
        for b in ORDER {
            if pattern >> (b / 8 * 2 + b % 4 / 2) & 1 == 1 {
                let k = self.expected_count(x, y, &now, 0, 4, b);
                now[b] = cavlc::write(&mut self.w, &l.luma[b][usize::from(large)..], Near::Luma(k));
            }
        }
        if pattern >> 4 > 0 {
            l.chroma_dc.iter().for_each(|c| {
                cavlc::write(&mut self.w, c, Near::ChromaDc);
            });
        }
        if pattern >> 4 == 2 {
            for (first, planes) in [(16, &l.chroma[0]), (20, &l.chroma[1])] {
                for (b, c) in planes.iter().enumerate() {
                    let k = self.expected_count(x, y, &now, first, 2, b);
                    now[first + b] = cavlc::write(&mut self.w, &c[1..], Near::Luma(k));
                }
            }
        }
        self.counts.push(now);
    }
}
