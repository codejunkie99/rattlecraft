//! The PIZ compression of OpenEXR: a table of used values, a wavelet transform and Huffman
//! codes.

const SIZE: usize = 1 << 16;
/// The number of Huffman symbols: all 16-bit values and one symbol for a run.
const SYMBOLS: usize = SIZE + 1;
/// The largest length of a Huffman code.
const LONGEST: usize = 58;

/// One channel in a block.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub w: usize,
    pub h: usize,
    /// 16-bit words in one value.
    pub words: usize,
    /// The distance between two lines with values.
    pub step: usize,
}

impl Shape {
    fn len(&self) -> usize {
        self.w * self.h * self.words
    }

    /// Columns, the distance between two columns, rows, and the distance between two rows.
    fn grid(&self) -> (usize, usize, usize, usize) {
        (self.w, self.words, self.h, self.w * self.words)
    }
}

struct BitReader<'a> {
    b: &'a [u8],
    at: usize,
    acc: u64,
    have: u32,
}

impl BitReader<'_> {
    fn fill(&mut self) {
        while self.have <= 56 {
            // Zeros after the end. The caller compares the number of used bits.
            let v = self.b.get(self.at).copied().unwrap_or(0);
            self.at += 1;
            self.acc = self.acc << 8 | v as u64;
            self.have += 8;
        }
    }

    fn bits(&mut self, n: u32) -> u64 {
        if self.have < n {
            self.fill();
        }
        self.have -= n;
        self.acc >> self.have & ((1 << n) - 1)
    }

    fn used(&self) -> usize {
        self.at * 8 - self.have as usize
    }
}

#[derive(Default)]
struct BitWriter {
    out: Vec<u8>,
    acc: u64,
    have: u32,
}

impl BitWriter {
    fn put(&mut self, v: u64, n: u32) {
        // A code has at most 58 bits, so the function writes long codes in two steps.
        if n > 32 {
            self.put(v >> 32, n - 32);
            return self.put(v & 0xffff_ffff, 32);
        }
        self.acc = self.acc << n | v;
        self.have += n;
        while self.have >= 8 {
            self.have -= 8;
            self.out.push((self.acc >> self.have) as u8);
        }
        self.acc &= (1 << self.have) - 1;
    }

    fn finish(mut self) -> (Vec<u8>, usize) {
        let bits = self.out.len() * 8 + self.have as usize;
        if self.have > 0 {
            self.put(0, 8 - self.have);
        }
        (self.out, bits)
    }
}

/// The first code of each length. Longer codes have smaller numbers.
fn first_codes(lengths: &[u8]) -> [u64; LONGEST + 1] {
    let mut n = [0u64; LONGEST + 1];
    lengths.iter().for_each(|l| n[*l as usize] += 1);
    let mut c = 0;
    for i in (1..=LONGEST).rev() {
        let next = (c + n[i]) >> 1;
        n[i] = c;
        c = next;
    }
    n
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn huffman_decode(b: &[u8], need: usize) -> Option<Vec<u16>> {
    if need == 0 {
        return Some(Vec::new());
    }
    let (low, high) = (u32_at(b, 0)? as usize, u32_at(b, 4)? as usize);
    let bits = u32_at(b, 12)? as usize;
    if low >= SYMBOLS || high >= SYMBOLS || low > high {
        return None;
    }
    // The lengths of the codes: 6 bits each, with short forms for runs of zeros.
    let mut r = BitReader { b: b.get(20..)?, at: 0, acc: 0, have: 0 };
    let mut lengths = vec![0u8; SYMBOLS];
    let mut i = low;
    while i <= high {
        if r.used() > r.b.len() * 8 {
            return None;
        }
        let l = r.bits(6) as usize;
        let zeros = match l {
            63 => r.bits(8) as usize + 6,
            59..=62 => l - 59 + 2,
            _ => {
                lengths[i] = l as u8;
                i += 1;
                continue;
            }
        };
        i += zeros;
        if i > high + 1 {
            return None;
        }
    }
    let data = r.b.get(r.used().div_ceil(8)..)?;
    if bits > data.len() * 8 {
        return None;
    }
    // Symbols in the order of their codes for each length.
    let first = first_codes(&lengths);
    let mut symbols: Vec<Vec<u32>> = vec![Vec::new(); LONGEST + 1];
    for (s, l) in lengths.iter().enumerate().skip(low).filter(|(_, l)| **l > 0) {
        symbols[*l as usize].push(s as u32);
    }
    const FAST: u32 = 12;
    let mut table = vec![(0u8, 0u32); 1 << FAST];
    for (l, list) in symbols.iter().enumerate().take(FAST as usize + 1) {
        for (k, s) in list.iter().enumerate() {
            let shift = FAST as usize - l;
            let start = ((first[l] + k as u64) << shift) as usize;
            table.get_mut(start..start + (1 << shift))?.fill((l as u8, *s));
        }
    }
    let mut r = BitReader { b: data, at: 0, acc: 0, have: 0 };
    let mut out: Vec<u16> = Vec::with_capacity(need);
    while r.used() < bits {
        if r.have < LONGEST as u32 {
            r.fill();
            // `fill` keeps at least 57 bits. The longest codes need one more step.
        }
        let (l, s) = table[(r.acc >> (r.have - FAST)) as usize & ((1 << FAST) - 1)];
        let symbol = if l > 0 {
            r.have -= l as u32;
            s
        } else {
            let mut found = None;
            for l in FAST as usize + 1..=LONGEST.min(r.have as usize) {
                let code = r.acc >> (r.have - l as u32) & ((1 << l) - 1);
                if let Some(s) = code.checked_sub(first[l]).and_then(|k| symbols[l].get(k as usize)) {
                    found = Some((l as u32, *s));
                    break;
                }
            }
            let (l, s) = found?;
            r.have -= l;
            s
        };
        if symbol as usize == high {
            let n = r.bits(8) as usize;
            let v = *out.last()?;
            if out.len() + n > need {
                return None;
            }
            out.resize(out.len() + n, v);
        } else {
            if out.len() >= need {
                return None;
            }
            out.push(symbol as u16);
        }
    }
    (out.len() == need && r.used() == bits).then_some(out)
}

fn huffman_encode(v: &[u16]) -> Vec<u8> {
    let mut count = vec![0u64; SYMBOLS];
    v.iter().for_each(|v| count[*v as usize] += 1);
    let Some(low) = count.iter().position(|c| *c > 0) else { return Vec::new() };
    // The symbol after the last value means a run.
    let high = count.iter().rposition(|c| *c > 0).unwrap_or(low) + 1;
    count[high] = 1;
    let lengths = code_lengths(&count);
    let mut next = first_codes(&lengths);
    let mut codes = vec![0u64; SYMBOLS];
    for (c, l) in codes.iter_mut().zip(&lengths).filter(|(_, l)| **l > 0) {
        *c = next[*l as usize];
        next[*l as usize] += 1;
    }
    let mut table = BitWriter::default();
    let mut i = low;
    while i <= high {
        let zeros = lengths[i..=high].iter().take(261).take_while(|l| **l == 0).count();
        if zeros >= 6 {
            table.put(63, 6);
            table.put(zeros as u64 - 6, 8);
            i += zeros;
        } else if zeros >= 2 {
            table.put(59 + zeros as u64 - 2, 6);
            i += zeros;
        } else {
            table.put(lengths[i] as u64, 6);
            i += 1;
        }
    }
    let table = table.finish().0;
    let mut w = BitWriter::default();
    let mut at = 0;
    while at < v.len() {
        let s = v[at] as usize;
        let run = v[at + 1..].iter().take(255).take_while(|x| **x as usize == s).count();
        let (l, r) = (lengths[s] as u32, lengths[high] as u32);
        w.put(codes[s], l);
        if l as usize * run > (r + 8) as usize {
            w.put(codes[high], r);
            w.put(run as u64, 8);
        } else {
            (0..run).for_each(|_| w.put(codes[s], l));
        }
        at += run + 1;
    }
    let (data, bits) = w.finish();
    let mut out = Vec::new();
    [low as u32, high as u32, table.len() as u32, bits as u32, 0].iter().for_each(|v| out.extend(v.to_le_bytes()));
    out.extend(table);
    out.extend(data);
    out
}

/// The code length of each symbol from its count.
fn code_lengths(count: &[u64]) -> Vec<u8> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let mut heap: BinaryHeap<Reverse<(u64, usize)>> = count.iter().enumerate().filter(|(_, c)| **c > 0).map(|(i, c)| Reverse((*c, i))).collect();
    let mut parent = vec![usize::MAX; count.len() * 2];
    let mut next = count.len();
    while heap.len() > 1 {
        let (Some(Reverse(a)), Some(Reverse(b))) = (heap.pop(), heap.pop()) else { break };
        (parent[a.1], parent[b.1]) = (next, next);
        heap.push(Reverse((a.0 + b.0, next)));
        next += 1;
    }
    let mut depth = vec![0u8; next];
    for i in (0..next).rev() {
        if parent[i] != usize::MAX {
            depth[i] = depth[parent[i]].saturating_add(1);
        }
    }
    depth.truncate(count.len());
    depth
}

/// The sum and the difference of two values, and the inverse function. The small form is for
/// values below 2^14.
fn join(small: bool, l: u16, h: u16) -> (u16, u16) {
    if small {
        let (l, h) = (l as i16 as i32, h as i16 as i32);
        let a = l + (h & 1) + (h >> 1);
        (a as u16, (a - h) as u16)
    } else {
        let b = l.wrapping_sub(h >> 1);
        (h.wrapping_add(b).wrapping_sub(0x8000), b)
    }
}

fn split(small: bool, a: u16, b: u16) -> (u16, u16) {
    if small {
        let (a, b) = (a as i16 as i32, b as i16 as i32);
        (((a + b) >> 1) as u16, (a - b) as u16)
    } else {
        let a = a.wrapping_add(0x8000);
        let (mut m, d) = ((a as i32 + b as i32) >> 1, a as i32 - b as i32);
        if d < 0 {
            m = (m + 0x8000) & 0xffff;
        }
        (m as u16, d as u16)
    }
}

/// Runs one level of the transform. `f` gets the positions of two values.
fn level(shape: (usize, usize, usize, usize), p: usize, inverse: bool, mut f: impl FnMut(usize, usize)) {
    let (nx, ox, ny, oy) = shape;
    let p2 = p * 2;
    let mut y = 0;
    while y + p2 <= ny {
        let row = y * oy;
        let mut x = 0;
        while x + p2 <= nx {
            let at = row + x * ox;
            let (right, down) = (at + p * ox, at + p * oy);
            let both = down + p * ox;
            if inverse {
                f(at, down);
                f(right, both);
                f(at, right);
                f(down, both);
            } else {
                f(at, right);
                f(down, both);
                f(at, down);
                f(right, both);
            }
            x += p2;
        }
        if nx & p != 0 {
            let at = row + x * ox;
            f(at, at + p * oy);
        }
        y += p2;
    }
    if ny & p != 0 {
        let row = y * oy;
        let mut x = 0;
        while x + p2 <= nx {
            let at = row + x * ox;
            f(at, at + p * ox);
            x += p2;
        }
    }
}

fn wavelet(v: &mut [u16], shape: (usize, usize, usize, usize), max: u16, inverse: bool) {
    let small = max < 1 << 14;
    let n = shape.0.min(shape.2);
    let mut steps = Vec::new();
    let mut p = 1;
    while p * 2 <= n {
        steps.push(p);
        p *= 2;
    }
    if inverse {
        steps.reverse();
    }
    for p in steps {
        level(shape, p, inverse, |a, b| {
            (v[a], v[b]) = if inverse { join(small, v[a], v[b]) } else { split(small, v[a], v[b]) };
        });
    }
}

/// Decodes a block. The result has the same order as a block without compression: lines, then
/// channels.
pub fn decode(b: &[u8], shapes: &[Shape], top: i64, lines: usize) -> Result<Vec<u8>, String> {
    let bad = || "The PIZ data of the EXR file is damaged".to_string();
    let u16_at = |at: usize| Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?));
    let (low, high) = (u16_at(0).ok_or_else(bad)? as usize, u16_at(2).ok_or_else(bad)? as usize);
    // One bit for each value in the block. Zero is always in the table.
    let mut used = vec![0u8; SIZE / 8];
    let mut at = 4;
    if low <= high {
        used.get_mut(low..=high).ok_or_else(bad)?.copy_from_slice(b.get(4..4 + high - low + 1).ok_or_else(bad)?);
        at += high - low + 1;
    }
    let table: Vec<u16> = (0..SIZE).filter(|i| *i == 0 || used[i / 8] >> (i % 8) & 1 == 1).map(|i| i as u16).collect();
    let max = (table.len() - 1) as u16;
    let len = u32_at(b, at).ok_or_else(bad)? as usize;
    let data = b.get(at + 4..).and_then(|d| d.get(..len)).ok_or_else(bad)?;
    let total: usize = shapes.iter().map(Shape::len).sum();
    let mut v = huffman_decode(data, total).ok_or_else(bad)?;
    let mut start = 0;
    let mut starts = Vec::with_capacity(shapes.len());
    for s in shapes {
        for j in 0..if s.len() > 0 { s.words } else { 0 } {
            wavelet(&mut v[start + j..], s.grid(), max, true);
        }
        starts.push(start);
        start += s.len();
    }
    let mut out = Vec::with_capacity(total * 2);
    for y in 0..lines {
        for (s, start) in shapes.iter().zip(&mut starts) {
            if (top + y as i64).rem_euclid(s.step as i64) != 0 {
                continue;
            }
            let row = v.get(*start..*start + s.w * s.words).ok_or_else(bad)?;
            row.iter().for_each(|v| out.extend(table.get(*v as usize).copied().unwrap_or(0).to_le_bytes()));
            *start += s.w * s.words;
        }
    }
    Ok(out)
}

/// Encodes a block without subsampled channels.
pub fn encode(raw: &[u8], shapes: &[Shape], lines: usize) -> Vec<u8> {
    let words: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    // The channels follow each other: all lines of the first channel, then the next channel.
    let mut starts: Vec<usize> = shapes.iter().scan(0, |at, s| Some(std::mem::replace(at, *at + s.len()))).collect();
    let mut v = vec![0u16; words.len()];
    let mut at = 0;
    for _ in 0..lines {
        for (s, start) in shapes.iter().zip(&mut starts) {
            let n = s.w * s.words;
            v[*start..*start + n].copy_from_slice(&words[at..at + n]);
            *start += n;
            at += n;
        }
    }
    let mut used = vec![0u8; SIZE / 8];
    v.iter().filter(|v| **v != 0).for_each(|v| used[*v as usize / 8] |= 1 << (*v % 8));
    let low = used.iter().position(|b| *b != 0).unwrap_or(SIZE / 8 - 1);
    let high = used.iter().rposition(|b| *b != 0).unwrap_or(0);
    let mut place = vec![0u16; SIZE];
    let mut count = 0u16;
    for i in 1..SIZE {
        if used[i / 8] >> (i % 8) & 1 == 1 {
            count += 1;
            place[i] = count;
        }
    }
    v.iter_mut().for_each(|v| *v = place[*v as usize]);
    let mut start = 0;
    for s in shapes {
        for j in 0..if s.len() > 0 { s.words } else { 0 } {
            wavelet(&mut v[start + j..], s.grid(), count, false);
        }
        start += s.len();
    }
    let mut out = Vec::new();
    out.extend((low as u16).to_le_bytes());
    out.extend((high as u16).to_le_bytes());
    if low <= high {
        out.extend(&used[low..=high]);
    }
    let data = huffman_encode(&v);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    out
}
