//! Prediction of a block from the pixels around it, and from the picture before.

fn clip(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// Predicts a square with the side `n`: 16 for luma, 8 for chroma. The modes are 0 vertical,
/// 1 horizontal, 2 mean value, 3 plane. False means that the pixels for the mode do not exist.
pub fn square(rec: &[u8], stride: usize, (x, y): (usize, usize), n: usize, mode: u8, out: &mut [u8]) -> bool {
    let (left, top) = (x > 0, y > 0);
    let above = |i: usize| rec[(y - 1) * stride + x + i] as i32;
    let side = |j: usize| rec[(y + j) * stride + x - 1] as i32;
    match mode {
        0 if top => out.chunks_exact_mut(n).for_each(|r| r.copy_from_slice(&rec[(y - 1) * stride + x..][..n])),
        1 if left => out.chunks_exact_mut(n).enumerate().for_each(|(j, r)| r.fill(side(j) as u8)),
        2 if n == 16 => {
            let a: i32 = if top { (0..16).map(above).sum() } else { 0 };
            let b: i32 = if left { (0..16).map(side).sum() } else { 0 };
            out.fill(match (left, top) {
                (true, true) => (a + b + 16) >> 5,
                (false, false) => 128,
                _ => (a + b + 8) >> 4,
            } as u8);
        }
        2 => {
            for (bx, by) in [(0, 0), (4, 0), (0, 4), (4, 4)] {
                let a = top.then(|| (bx..bx + 4).map(above).sum::<i32>());
                let b = left.then(|| (by..by + 4).map(side).sum::<i32>());
                // The two blocks on the side use only the edge that touches them.
                let (a, b) = match (bx, by) {
                    (4, 0) if a.is_some() => (a, None),
                    (0, 4) if b.is_some() => (None, b),
                    _ => (a, b),
                };
                let v = match (a, b) {
                    (Some(a), Some(b)) => (a + b + 4) >> 3,
                    (Some(s), None) | (None, Some(s)) => (s + 2) >> 2,
                    _ => 128,
                };
                (by..by + 4).for_each(|j| out[j * n + bx..][..4].fill(v as u8));
            }
        }
        3 if left && top => {
            let half = n / 2;
            let corner = rec[(y - 1) * stride + x - 1] as i32;
            let slope = |at: &dyn Fn(usize) -> i32| -> i32 {
                let sum: i32 = (0..half).map(|i| (i as i32 + 1) * (at(half + i) - if i + 2 > half { corner } else { at(half - 2 - i) })).sum();
                if n == 16 { (5 * sum + 32) >> 6 } else { (34 * sum + 32) >> 6 }
            };
            let (b, c) = (slope(&above), slope(&side));
            let a = 16 * (side(n - 1) + above(n - 1));
            let middle = half as i32 - 1;
            for (i, o) in out.iter_mut().enumerate() {
                *o = clip((a + b * ((i % n) as i32 - middle) + c * ((i / n) as i32 - middle) + 16) >> 5);
            }
        }
        _ => return false,
    }
    true
}

/// The 13 pixels around a 4 x 4 block: left from the bottom to the top, the corner, and the top
/// from left to right.
pub type Edge = [i32; 13];

/// Predicts a 4 x 4 block with one of the nine modes of the standard.
pub fn small(e: &Edge, mode: u8, left: bool, top: bool) -> [i32; 16] {
    let two = |i: usize| (e[i] + e[i + 1] + 1) >> 1;
    let three = |i: usize| (e[i - 1] + 2 * e[i] + e[i + 1] + 2) >> 2;
    let at = |f: &dyn Fn(usize, usize) -> i32| -> [i32; 16] { std::array::from_fn(|i| f(i % 4, i / 4)) };
    match mode {
        0 => at(&|x, _| e[5 + x]),
        1 => at(&|_, y| e[3 - y]),
        2 => {
            let (a, b): (i32, i32) = (e[5..9].iter().sum(), e[..4].iter().sum());
            let v = match (left, top) {
                (true, true) => (a + b + 4) >> 3,
                (true, false) => (b + 2) >> 2,
                (false, true) => (a + 2) >> 2,
                _ => 128,
            };
            [v; 16]
        }
        3 => at(&|x, y| if x + y == 6 { (e[11] + 3 * e[12] + 2) >> 2 } else { three(6 + x + y) }),
        4 => at(&|x, y| three(4 + x - y)),
        5 => at(&|x, y| match 2 * x as i32 - y as i32 {
            z if z >= 0 && z % 2 == 0 => two(4 + x - y / 2),
            z if z >= 0 => three(4 + x - y / 2),
            -1 => three(4),
            _ => three(5 - y),
        }),
        6 => at(&|x, y| match 2 * y as i32 - x as i32 {
            z if z >= 0 && z % 2 == 0 => two(3 + x / 2 - y),
            z if z >= 0 => three(4 + x / 2 - y),
            -1 => three(4),
            _ => three(3 + x),
        }),
        7 => at(&|x, y| if y % 2 == 0 { two(5 + x + y / 2) } else { three(6 + x + y / 2) }),
        _ => at(&|x, y| match x + 2 * y {
            z if z > 5 => e[0],
            5 => (e[1] + 3 * e[0] + 2) >> 2,
            z if z % 2 == 0 => two(2 - y - x / 2),
            _ => three(2 - y - x / 2),
        }),
    }
}

/// The pixels around the last picture that a motion vector can use.
pub const PAD: usize = 40;

/// The last picture, with the samples between the pixels.
pub struct Reference {
    /// Full pixels, half steps to the right, half steps down, and half steps in both directions.
    luma: [Vec<u8>; 4],
    chroma: [Vec<u8>; 2],
    stride: usize,
    height: usize,
}

fn padded(p: &[u8], w: usize, pad: usize) -> Vec<u8> {
    let h = p.len() / w;
    let mut out = Vec::with_capacity((w + 2 * pad) * (h + 2 * pad));
    for y in 0..h + 2 * pad {
        let row = &p[y.saturating_sub(pad).min(h - 1) * w..][..w];
        out.resize(out.len() + pad, row[0]);
        out.extend_from_slice(row);
        out.resize(out.len() + pad, row[w - 1]);
    }
    out
}

fn taps(a: i32, b: i32, c: i32, d: i32, e: i32, f: i32) -> i32 {
    a - 5 * b + 20 * c + 20 * d - 5 * e + f
}

/// The two places that give a sample: plane, step to the right, step down.
type Place = (usize, usize, usize);

/// The rule for each quarter position, part 8.4.2.2.1 of the standard.
const QUARTER: [(Place, Option<Place>); 16] = [
    ((0, 0, 0), None),
    ((0, 0, 0), Some((1, 0, 0))),
    ((1, 0, 0), None),
    ((0, 1, 0), Some((1, 0, 0))),
    ((0, 0, 0), Some((2, 0, 0))),
    ((1, 0, 0), Some((2, 0, 0))),
    ((1, 0, 0), Some((3, 0, 0))),
    ((1, 0, 0), Some((2, 1, 0))),
    ((2, 0, 0), None),
    ((2, 0, 0), Some((3, 0, 0))),
    ((3, 0, 0), None),
    ((3, 0, 0), Some((2, 1, 0))),
    ((0, 0, 1), Some((2, 0, 0))),
    ((2, 0, 0), Some((1, 0, 1))),
    ((3, 0, 0), Some((1, 0, 1))),
    ((2, 1, 0), Some((1, 0, 1))),
];

impl Reference {
    pub fn new(rec: &[Vec<u8>; 3], w: usize) -> Reference {
        let full = padded(&rec[0], w, PAD);
        let stride = w + 2 * PAD;
        let height = full.len() / stride;
        let mut planes = [vec![0u8; full.len()], vec![0u8; full.len()], vec![0u8; full.len()]];
        let part = stride * height.div_ceil(8);
        let [a, b, c] = &mut planes;
        std::thread::scope(|scope| {
            for (k, ((a, b), c)) in a.chunks_mut(part).zip(b.chunks_mut(part)).zip(c.chunks_mut(part)).enumerate() {
                let full = &full;
                scope.spawn(move || {
                    let mut line = vec![0i32; stride];
                    for (j, ((a, b), c)) in a.chunks_exact_mut(stride).zip(b.chunks_exact_mut(stride)).zip(c.chunks_exact_mut(stride)).enumerate() {
                        let y = k * (part / stride) + j;
                        if y < 2 || y + 3 >= height {
                            continue;
                        }
                        let row = |d: usize| &full[(y + d - 2) * stride..][..stride];
                        let r: [&[u8]; 6] = std::array::from_fn(row);
                        for x in 0..stride {
                            line[x] = taps(r[0][x] as i32, r[1][x] as i32, r[2][x] as i32, r[3][x] as i32, r[4][x] as i32, r[5][x] as i32);
                            b[x] = clip((line[x] + 16) >> 5);
                        }
                        for (o, p) in a[2..stride - 3].iter_mut().zip(r[2].windows(6)) {
                            *o = clip((taps(p[0] as i32, p[1] as i32, p[2] as i32, p[3] as i32, p[4] as i32, p[5] as i32) + 16) >> 5);
                        }
                        for (o, p) in c[2..stride - 3].iter_mut().zip(line.windows(6)) {
                            *o = clip((taps(p[0], p[1], p[2], p[3], p[4], p[5]) + 512) >> 10);
                        }
                    }
                });
            }
        });
        let [a, b, c] = planes;
        Reference { luma: [full, a, b, c], chroma: [padded(&rec[1], w / 2, PAD / 2), padded(&rec[2], w / 2, PAD / 2)], stride, height }
    }

    /// True when a 16 x 16 block at this place, in quarter pixels, is inside of the known samples.
    pub fn contains(&self, x: i32, y: i32) -> bool {
        let inside = |v: i32, size: usize| (16..size as i32 - 48).contains(&((v >> 2) + PAD as i32));
        inside(x, self.stride) && inside(y, self.height)
    }

    fn places(&self, x: i32, y: i32) -> (&[u8], Option<&[u8]>) {
        let base = ((y >> 2) + PAD as i32) as usize * self.stride + ((x >> 2) + PAD as i32) as usize;
        let at = |p: Place| &self.luma[p.0][base + p.2 * self.stride + p.1..];
        let (a, b) = QUARTER[((y & 3) * 4 + (x & 3)) as usize];
        (at(a), b.map(at))
    }

    /// The sum of the differences to a 16 x 16 block. The place is in quarter pixels.
    pub fn sad(&self, src: &[u8], width: usize, x: i32, y: i32) -> u32 {
        let (a, b) = self.places(x, y);
        let mut sum = 0u32;
        for j in 0..16 {
            let s = &src[j * width..][..16];
            let a = &a[j * self.stride..][..16];
            sum += match b {
                None => s.iter().zip(a).map(|(s, a)| s.abs_diff(*a) as u32).sum::<u32>(),
                Some(b) => s
                    .iter()
                    .zip(a)
                    .zip(&b[j * self.stride..][..16])
                    .map(|((s, a), b)| s.abs_diff(((*a as u16 + *b as u16 + 1) >> 1) as u8) as u32)
                    .sum(),
            };
        }
        sum
    }

    /// The prediction of a macroblock at a place in quarter pixels.
    pub fn block(&self, x: i32, y: i32) -> ([u8; 256], [[u8; 64]; 2]) {
        let (a, b) = self.places(x, y);
        let luma = std::array::from_fn(|i| {
            let k = i / 16 * self.stride + i % 16;
            b.map_or(a[k], |b| ((a[k] as u16 + b[k] as u16 + 1) >> 1) as u8)
        });
        let stride = self.stride / 2;
        let base = ((y >> 3) + PAD as i32 / 2) as usize * stride + ((x >> 3) + PAD as i32 / 2) as usize;
        let (fx, fy) = ((x & 7) as u32, (y & 7) as u32);
        let chroma = std::array::from_fn(|c| {
            let p = &self.chroma[c][base..];
            std::array::from_fn(|i| {
                let k = i / 8 * stride + i % 8;
                let v = |k: usize| p[k] as u32;
                (((8 - fx) * (8 - fy) * v(k) + fx * (8 - fy) * v(k + 1) + (8 - fx) * fy * v(k + stride) + fx * fy * v(k + stride + 1) + 32) >> 6)
                    as u8
            })
        });
        (luma, chroma)
    }
}
