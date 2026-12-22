//! A video encoder: H.264 Constrained Baseline, and the MP4 file for it.
//!
//! The encoder uses only the standard library. Each picture has a maximum of eight slices, and a
//! thread encodes each of them. A picture is a key frame or it uses the picture before it.
//! The filter for the edges of the blocks is off.

pub mod bits;
mod cavlc;
pub mod mp4;
mod predict;
mod slice;
#[cfg(test)]
mod tests;
mod transform;

use bits::{BitWriter, nal};
use predict::Reference;
use slice::Job;

/// A complete video stream.
pub struct Stream {
    /// The size of the picture in the file. It is always even.
    pub width: u32,
    pub height: u32,
    /// Frames per second, as a fraction.
    pub rate: (u32, u32),
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    /// The data of each frame. Each NAL unit starts with its length.
    pub frames: Vec<Vec<u8>>,
    /// The numbers of the key frames, from 0.
    pub keys: Vec<u32>,
}

pub struct Encoder {
    /// The size in full macroblocks.
    w: usize,
    h: usize,
    size: (u32, u32),
    rate: (u32, u32),
    qp: u32,
    last: Option<Reference>,
    since_key: u32,
    frames: Vec<Vec<u8>>,
    keys: Vec<u32>,
}

/// The limits of the levels: level * 10, macroblocks per second, macroblocks, kilobits per second.
const LEVELS: [(u8, u64, u64, u64); 19] = [
    (10, 1_485, 99, 64),
    (11, 3_000, 396, 192),
    (12, 6_000, 396, 384),
    (13, 11_880, 396, 768),
    (20, 11_880, 396, 2_000),
    (21, 19_800, 792, 4_000),
    (22, 20_250, 1_620, 4_000),
    (30, 40_500, 1_620, 10_000),
    (31, 108_000, 3_600, 14_000),
    (32, 216_000, 5_120, 20_000),
    (40, 245_760, 8_192, 20_000),
    (41, 245_760, 8_192, 50_000),
    (42, 522_240, 8_704, 50_000),
    (50, 589_824, 22_080, 135_000),
    (51, 983_040, 36_864, 240_000),
    (52, 2_073_600, 36_864, 240_000),
    (60, 4_177_920, 139_264, 240_000),
    (61, 8_355_840, 139_264, 480_000),
    (62, 16_711_680, 139_264, 800_000),
];

impl Encoder {
    /// `quality` is 1 to 100. `rate` is the number of frames per second as a fraction.
    pub fn new(width: u32, height: u32, rate: (u32, u32), quality: u32) -> Result<Encoder, String> {
        let (w, h) = (width.div_ceil(16) as usize, height.div_ceil(16) as usize);
        if w == 0 || h == 0 || w * h > 139_264 || w.max(h) > 1_055 {
            return Err("H.264 video has a limit of 16880 pixels on one side and 35 megapixels. Use a smaller scale.".into());
        }
        if rate.0 == 0 || rate.1 == 0 {
            return Err("The frame rate is not valid".into());
        }
        let qp = 12 + (100 - quality.clamp(1, 100)) * 39 / 99;
        Ok(Encoder {
            w: w * 16,
            h: h * 16,
            size: (width.next_multiple_of(2), height.next_multiple_of(2)),
            rate,
            qp,
            last: None,
            since_key: 0,
            frames: Vec::new(),
            keys: Vec::new(),
        })
    }

    /// Adds one frame with the size of the video: RGBA with 8 bits. The alpha values are not used.
    pub fn push(&mut self, rgba: &[u8], width: u32) -> Result<(), String> {
        let line = width as usize * 4;
        if line == 0
            || rgba.is_empty()
            || rgba.len() % line != 0
            || width.next_multiple_of(2) != self.size.0
            || (rgba.len() / line).next_multiple_of(2) != self.size.1 as usize
        {
            return Err("A frame has another size than the video".into());
        }
        let source = planes(rgba, line, self.w, self.h);
        // A key frame each five seconds, so that a player can jump.
        let distance = (self.rate.0 as u64 * 5 / self.rate.1 as u64).clamp(1, 250) as u32;
        let key = self.last.is_none() || self.since_key >= distance;
        if key {
            self.since_key = 0;
            self.keys.push(self.frames.len() as u32);
        }
        let mut result = [vec![0u8; self.w * self.h], vec![0u8; self.w * self.h / 4], vec![0u8; self.w * self.h / 4]];
        let rows = (self.h / 16).div_ceil(8).max(4);
        let part = self.w * 16 * rows;
        let units: Vec<Vec<u8>> = std::thread::scope(|scope| {
            let [a, b, c] = &mut result;
            let jobs = a.chunks_mut(part).zip(b.chunks_mut(part / 4)).zip(c.chunks_mut(part / 4)).enumerate().map(|(i, ((a, b), c))| {
                let cut = |p: &'_ [u8], n: usize| -> std::ops::Range<usize> { i * n..((i + 1) * n).min(p.len()) };
                let job = Job {
                    source: [&source[0][cut(&source[0], part)], &source[1][cut(&source[1], part / 4)], &source[2][cut(&source[2], part / 4)]],
                    result: [a, b, c],
                    width: self.w,
                    first_row: i * rows,
                    reference: self.last.as_ref().filter(|_| !key),
                    qp: self.qp,
                    frame_num: self.since_key & 255,
                    key: key.then_some(self.keys.len() as u32 & 1),
                };
                scope.spawn(move || slice::encode(job))
            });
            let threads: Vec<_> = jobs.collect();
            threads.into_iter().map(|t| t.join().map_err(|_| "The video encoder stopped".to_string())).collect::<Result<_, _>>()
        })?;
        self.since_key += 1;
        self.last = Some(Reference::new(&result, self.w));
        self.frames.push(units.iter().flat_map(|u| (u.len() as u32).to_be_bytes().into_iter().chain(u.iter().copied())).collect());
        Ok(())
    }

    pub fn finish(self) -> Result<Stream, String> {
        if self.frames.is_empty() {
            return Err("The video has no frames".into());
        }
        let blocks = (self.w / 16 * (self.h / 16)) as u64;
        let speed = (blocks * self.rate.0 as u64).div_ceil(self.rate.1 as u64);
        // The largest number of bits in one second.
        let second = (self.rate.0.div_ceil(self.rate.1) as usize).max(1);
        let bits = self.frames.chunks(second).map(|f| f.iter().map(|v| v.len() as u64 * 8).sum::<u64>()).max().unwrap_or(0);
        let side = (self.w.max(self.h) / 16) as u64;
        let fits = |l: &&(u8, u64, u64, u64)| speed <= l.1 && blocks <= l.2 && side * side <= l.2 * 8 && bits <= l.3 * 1000;
        let level = LEVELS.iter().find(fits).map_or(62, |l| l.0);
        Ok(Stream {
            width: self.size.0,
            height: self.size.1,
            rate: self.rate,
            sps: self.sps(level),
            pps: pps(),
            frames: self.frames,
            keys: self.keys,
        })
    }

    fn sps(&self, level: u8) -> Vec<u8> {
        let mut w = BitWriter::default();
        // Baseline with the limits of the Main profile: this is Constrained Baseline.
        w.put(24, 66 << 16 | 0xc0 << 8 | level as u32);
        w.ue(0);
        // `frame_num` has 8 bits. The order of the pictures is the order of the file.
        w.ue(4);
        w.ue(2);
        w.ue(1);
        w.flag(false);
        w.ue(self.w as u32 / 16 - 1);
        w.ue(self.h as u32 / 16 - 1);
        w.put(2, 3);
        let (right, bottom) = ((self.w as u32 - self.size.0) / 2, (self.h as u32 - self.size.1) / 2);
        w.flag(right + bottom > 0);
        if right + bottom > 0 {
            [0, right, 0, bottom].into_iter().for_each(|v| w.ue(v));
        }
        // Information for the display: square pixels, BT.709 colors with the range 16 to 235.
        w.flag(true);
        w.flag(true);
        w.put(8, 1);
        w.flag(false);
        w.flag(true);
        w.put(3, 5);
        w.flag(false);
        w.flag(true);
        w.put(24, 0x01_01_01);
        // The chroma samples are in the middle of four pixels.
        w.flag(true);
        w.ue(1);
        w.ue(1);
        let time = self.rate.0.checked_mul(2);
        w.flag(time.is_some());
        if let Some(t) = time {
            w.put(32, self.rate.1);
            w.put(32, t);
            w.flag(true);
        }
        w.put(3, 0);
        // No picture waits for a later one.
        w.flag(true);
        w.flag(true);
        [0, 0, 16, 16, 0, 1].into_iter().for_each(|v| w.ue(v));
        nal(0x67, &w.finish())
    }
}

fn pps() -> Vec<u8> {
    let mut w = BitWriter::default();
    [0, 0].into_iter().for_each(|v| w.ue(v));
    w.put(2, 0);
    [0, 0, 0].into_iter().for_each(|v| w.ue(v));
    w.put(3, 0);
    [0, 0, 0].into_iter().for_each(|v| w.se(v));
    // Each slice says that the filter is off.
    w.put(3, 0b100);
    nal(0x68, &w.finish())
}

/// The picture as BT.709 with half of the chroma resolution. The last row and the last column
/// continue to the size `w` x `h`.
fn planes(rgba: &[u8], line: usize, w: usize, h: usize) -> [Vec<u8>; 3] {
    let rows = rgba.len() / line;
    let mut out = [vec![0u8; w * h], vec![0u8; w * h / 4], vec![0u8; w * h / 4]];
    let part = (h / 2).div_ceil(8);
    let [a, b, c] = &mut out;
    std::thread::scope(|scope| {
        for (k, ((a, b), c)) in a.chunks_mut(part * 2 * w).zip(b.chunks_mut(part * w / 2)).zip(c.chunks_mut(part * w / 2)).enumerate() {
            scope.spawn(move || {
                for (j, ((a, b), c)) in a.chunks_exact_mut(w * 2).zip(b.chunks_exact_mut(w / 2)).zip(c.chunks_exact_mut(w / 2)).enumerate() {
                    let y = (k * part + j) * 2;
                    let row = |y: usize| &rgba[y.min(rows - 1) * line..][..line];
                    let both = [row(y), row(y + 1)];
                    for x in 0..w / 2 {
                        let (mut r, mut g, mut u) = (0i32, 0i32, 0i32);
                        for (d, i) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                            let p = &both[d][(x * 2 + i).min(line / 4 - 1) * 4..][..3];
                            let v = [p[0] as i32, p[1] as i32, p[2] as i32];
                            a[d * w + x * 2 + i] = ((11_966 * v[0] + 40_254 * v[1] + 4_064 * v[2] + (16 << 16) + 32_768) >> 16) as u8;
                            (r, g, u) = (r + v[0], g + v[1], u + v[2]);
                        }
                        b[x] = ((-6_596 * r - 22_189 * g + 28_784 * u + (128 << 18) + 131_072) >> 18) as u8;
                        c[x] = ((28_784 * r - 26_145 * g - 2_639 * u + (128 << 18) + 131_072) >> 18) as u8;
                    }
                }
            });
        }
    });
    out
}
