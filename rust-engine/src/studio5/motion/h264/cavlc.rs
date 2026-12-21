//! CAVLC: the variable length codes for the transform coefficients (part 9.2 of the standard).

use super::bits::BitWriter;

/// Lengths of `coeff_token`: number of coefficients * 4 + trailing ones. One table for each range
/// of the number that the neighbors predict: 0 to 1, 2 to 3, 4 to 7, 8 and more.
const TOKEN_LEN: [[u8; 68]; 4] = [
    [
        1, 0, 0, 0, 6, 2, 0, 0, 8, 6, 3, 0, 9, 8, 7, 5, 10, 9, 8, 6, 11, 10, 9, 7, 13, 11, 10, 8, 13, 13, 11, 9, 13, 13, 13, 10, 14, 14, 13, 11, 14,
        14, 14, 13, 15, 15, 14, 14, 15, 15, 15, 14, 16, 15, 15, 15, 16, 16, 16, 15, 16, 16, 16, 16, 16, 16, 16, 16,
    ],
    [
        2, 0, 0, 0, 6, 2, 0, 0, 6, 5, 3, 0, 7, 6, 6, 4, 8, 6, 6, 4, 8, 7, 7, 5, 9, 8, 8, 6, 11, 9, 9, 6, 11, 11, 11, 7, 12, 11, 11, 9, 12, 12, 12,
        11, 12, 12, 12, 11, 13, 13, 13, 12, 13, 13, 13, 13, 13, 14, 13, 13, 14, 14, 14, 13, 14, 14, 14, 14,
    ],
    [
        4, 0, 0, 0, 6, 4, 0, 0, 6, 5, 4, 0, 6, 5, 5, 4, 7, 5, 5, 4, 7, 5, 5, 4, 7, 6, 6, 4, 7, 6, 6, 4, 8, 7, 7, 5, 8, 8, 7, 6, 9, 8, 8, 7, 9, 9, 8,
        8, 9, 9, 9, 8, 10, 9, 9, 9, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10, 10,
    ],
    [
        6, 0, 0, 0, 6, 6, 0, 0, 6, 6, 6, 0, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6,
        6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6, 6,
    ],
];

const TOKEN_BITS: [[u8; 68]; 4] = [
    [
        1, 0, 0, 0, 5, 1, 0, 0, 7, 4, 1, 0, 7, 6, 5, 3, 7, 6, 5, 3, 7, 6, 5, 4, 15, 6, 5, 4, 11, 14, 5, 4, 8, 10, 13, 4, 15, 14, 9, 4, 11, 10, 13,
        12, 15, 14, 9, 12, 11, 10, 13, 8, 15, 1, 9, 12, 11, 14, 13, 8, 7, 10, 9, 12, 4, 6, 5, 8,
    ],
    [
        3, 0, 0, 0, 11, 2, 0, 0, 7, 7, 3, 0, 7, 10, 9, 5, 7, 6, 5, 4, 4, 6, 5, 6, 7, 6, 5, 8, 15, 6, 5, 4, 11, 14, 13, 4, 15, 10, 9, 4, 11, 14, 13,
        12, 8, 10, 9, 8, 15, 14, 13, 12, 11, 10, 9, 12, 7, 11, 6, 8, 9, 8, 10, 1, 7, 6, 5, 4,
    ],
    [
        15, 0, 0, 0, 15, 14, 0, 0, 11, 15, 13, 0, 8, 12, 14, 12, 15, 10, 11, 11, 11, 8, 9, 10, 9, 14, 13, 9, 8, 10, 9, 8, 15, 14, 13, 13, 11, 14, 10,
        12, 15, 10, 13, 12, 11, 14, 9, 12, 8, 10, 13, 8, 13, 7, 9, 12, 9, 12, 11, 10, 5, 8, 7, 6, 1, 4, 3, 2,
    ],
    [
        3, 0, 0, 0, 0, 1, 0, 0, 4, 5, 6, 0, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34,
        35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63,
    ],
];

/// The same for the four DC coefficients of a chroma plane.
const CHROMA_TOKEN_LEN: [u8; 20] = [2, 0, 0, 0, 6, 1, 0, 0, 6, 6, 3, 0, 6, 7, 7, 6, 6, 8, 8, 7];
const CHROMA_TOKEN_BITS: [u8; 20] = [1, 0, 0, 0, 7, 1, 0, 0, 4, 6, 1, 0, 3, 3, 2, 5, 2, 3, 2, 0];

/// `total_zeros` as (length, bits), for 1 to 15 coefficients.
const ZEROS_LEN: [&[u8]; 15] = [
    &[1, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 9],
    &[3, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 6, 6, 6, 6],
    &[4, 3, 3, 3, 4, 4, 3, 3, 4, 5, 5, 6, 5, 6],
    &[5, 3, 4, 4, 3, 3, 3, 4, 3, 4, 5, 5, 5],
    &[4, 4, 4, 3, 3, 3, 3, 3, 4, 5, 4, 5],
    &[6, 5, 3, 3, 3, 3, 3, 3, 4, 3, 6],
    &[6, 5, 3, 3, 3, 2, 3, 4, 3, 6],
    &[6, 4, 5, 3, 2, 2, 3, 3, 6],
    &[6, 6, 4, 2, 2, 3, 2, 5],
    &[5, 5, 3, 2, 2, 2, 4],
    &[4, 4, 3, 3, 1, 3],
    &[4, 4, 2, 1, 3],
    &[3, 3, 1, 2],
    &[2, 2, 1],
    &[1, 1],
];

const ZEROS_BITS: [&[u8]; 15] = [
    &[1, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 3, 2, 1],
    &[7, 6, 5, 4, 3, 5, 4, 3, 2, 3, 2, 3, 2, 1, 0],
    &[5, 7, 6, 5, 4, 3, 4, 3, 2, 3, 2, 1, 1, 0],
    &[3, 7, 5, 4, 6, 5, 4, 3, 3, 2, 2, 1, 0],
    &[5, 4, 3, 7, 6, 5, 4, 3, 2, 1, 1, 0],
    &[1, 1, 7, 6, 5, 4, 3, 2, 1, 1, 0],
    &[1, 1, 5, 4, 3, 3, 2, 1, 1, 0],
    &[1, 1, 1, 3, 3, 2, 2, 1, 0],
    &[1, 0, 1, 3, 2, 1, 1, 1],
    &[1, 0, 1, 3, 2, 1, 1],
    &[0, 1, 1, 2, 1, 3],
    &[0, 1, 1, 1, 1],
    &[0, 1, 1, 1],
    &[0, 1, 1],
    &[0, 1],
];

const CHROMA_ZEROS_LEN: [&[u8]; 3] = [&[1, 2, 3, 3], &[1, 2, 2], &[1, 1]];
const CHROMA_ZEROS_BITS: [&[u8]; 3] = [&[1, 1, 1, 0], &[1, 1, 0], &[1, 0]];

/// `run_before`, for 1 to 6 zeros that are left, and for more.
const RUN_LEN: [&[u8]; 7] = [
    &[1, 1],
    &[1, 2, 2],
    &[2, 2, 2, 2],
    &[2, 2, 2, 3, 3],
    &[2, 2, 3, 3, 3, 3],
    &[2, 3, 3, 3, 3, 3, 3],
    &[3, 3, 3, 3, 3, 3, 3, 4, 5, 6, 7, 8, 9, 10, 11],
];
const RUN_BITS: [&[u8]; 7] = [
    &[1, 0],
    &[1, 1, 0],
    &[3, 2, 1, 0],
    &[3, 2, 1, 1, 0],
    &[3, 2, 3, 2, 1, 0],
    &[3, 0, 1, 3, 2, 5, 4],
    &[7, 6, 5, 4, 3, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1],
];

/// The number of coefficients that the code expects: the mean of the left and the top block.
pub enum Near {
    Luma(u32),
    /// The DC coefficients of a chroma plane have their own tables.
    ChromaDc,
}

/// The largest level that the profile can write in all cases.
pub const MAX_LEVEL: i32 = 2063;

/// Writes one block. `c` has the coefficients in the order of the scan. The result is the number
/// of coefficients that are not zero.
pub fn write(w: &mut BitWriter, c: &[i32], near: Near) -> u8 {
    // From the highest frequency to the lowest: the values, and the zeros before each value.
    let (mut levels, mut runs, mut n) = ([0i32; 16], [0usize; 16], 0usize);
    for v in c.iter().rev() {
        if *v != 0 {
            levels[n] = *v;
            n += 1;
        } else if n > 0 {
            runs[n - 1] += 1;
        }
    }
    let ones = levels[..n.min(3)].iter().take_while(|v| v.abs() == 1).count();
    let token = n * 4 + ones;
    match near {
        Near::ChromaDc => w.put(CHROMA_TOKEN_LEN[token] as u32, CHROMA_TOKEN_BITS[token] as u32),
        Near::Luma(k) => {
            let t = match k {
                0..=1 => 0,
                2..=3 => 1,
                4..=7 => 2,
                _ => 3,
            };
            w.put(TOKEN_LEN[t][token] as u32, TOKEN_BITS[t][token] as u32);
        }
    }
    if n == 0 {
        return 0;
    }
    levels[..ones].iter().for_each(|v| w.flag(*v < 0));
    let mut size = u32::from(n > 10 && ones < 3);
    for (i, v) in levels[..n].iter().enumerate().skip(ones) {
        let mut code = v.unsigned_abs() * 2 - if *v > 0 { 2 } else { 1 };
        if i == ones && ones < 3 {
            // After fewer than three trailing ones, this value cannot be 1 or -1.
            code -= 2;
        }
        if size == 0 && code < 14 {
            w.put(code + 1, 1);
        } else if size == 0 && code < 30 {
            w.put(15, 1);
            w.put(4, code - 14);
        } else if size > 0 && code < 15 << size {
            w.put((code >> size) + 1, 1);
            w.put(size, code);
        } else {
            w.put(16, 1);
            w.put(12, code - if size == 0 { 30 } else { 15 << size });
        }
        size = size.max(1);
        if v.unsigned_abs() > 3 << (size - 1) && size < 6 {
            size += 1;
        }
    }
    let mut left: usize = runs[..n].iter().sum();
    if n < c.len() {
        let (len, bits) = match near {
            Near::ChromaDc => (CHROMA_ZEROS_LEN[n - 1], CHROMA_ZEROS_BITS[n - 1]),
            Near::Luma(_) => (ZEROS_LEN[n - 1], ZEROS_BITS[n - 1]),
        };
        w.put(len[left] as u32, bits[left] as u32);
    }
    for run in &runs[..n - 1] {
        if left == 0 {
            break;
        }
        let t = left.min(7) - 1;
        w.put(RUN_LEN[t][*run] as u32, RUN_BITS[t][*run] as u32);
        left -= run;
    }
    n as u8
}
