//! The bit writer of the video encoder, with the number codes of the H.264 standard.

#[derive(Default)]
pub struct BitWriter {
    bytes: Vec<u8>,
    store: u64,
    count: u32,
}

impl BitWriter {
    /// Writes the lowest `n` bits of `value`, the highest bit first. `n` is 32 or less.
    pub fn put(&mut self, n: u32, value: u32) {
        self.store = self.store << n | value as u64 & ((1u64 << n) - 1);
        self.count += n;
        while self.count >= 8 {
            self.count -= 8;
            self.bytes.push((self.store >> self.count) as u8);
        }
    }

    pub fn flag(&mut self, v: bool) {
        self.put(1, v as u32);
    }

    /// An unsigned number with an Exp-Golomb code.
    pub fn ue(&mut self, v: u32) {
        let n = ue_len(v) / 2;
        self.put(n, 0);
        self.put(n + 1, v + 1);
    }

    /// A signed number with an Exp-Golomb code.
    pub fn se(&mut self, v: i32) {
        self.ue(se_code(v));
    }

    /// Adds the stop bit and fills the last byte.
    pub fn finish(mut self) -> Vec<u8> {
        self.put(1, 1);
        self.put((8 - self.count) % 8, 0);
        self.bytes
    }
}

fn se_code(v: i32) -> u32 {
    if v > 0 { v as u32 * 2 - 1 } else { v.unsigned_abs() * 2 }
}

/// The number of bits that [`BitWriter::ue`] writes.
pub fn ue_len(v: u32) -> u32 {
    63 - 2 * (v + 1).leading_zeros()
}

/// The number of bits that [`BitWriter::se`] writes.
pub fn se_len(v: i32) -> u32 {
    ue_len(se_code(v))
}

/// A NAL unit: the header and the data. After two zero bytes, a byte 3 goes before each byte
/// below 4, so the data never looks like a start code.
pub fn nal(header: u8, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 64 + 8);
    out.push(header);
    let mut zeros = 0;
    for &b in data {
        if zeros >= 2 && b <= 3 {
            out.push(3);
            zeros = 0;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}
