//! The inner loops of all convolutions.
//!
//! A tap is one kernel weight with the place of its input value. Each output row is the sum of
//! `weight * input row` for all taps. The functions here add up to nine taps in one pass, so the
//! sum stays in a register. The compiler makes vector code from these loops, because the slices
//! have the same length and the parameters cannot overlap.
//!
//! The order of the additions is always the order of the taps. The result does not depend on
//! the size of a pass, the position in the image or the division into tiles.

/// `sum + a * b`. A build for a processor with fused multiply-add uses that instruction. Without
/// the processor feature, `mul_add` calls a slow library function.
#[inline(always)]
pub fn multiply_add(sum: f32, a: f32, b: f32) -> f32 {
    if cfg!(target_feature = "fma") { a.mul_add(b, sum) } else { sum + a * b }
}

macro_rules! tap_kernel {
    ($name:ident, $n:literal, $($s:ident $w:ident),+) => {
        // A call keeps the information that the slices do not overlap. Without it the compiler
        // must compare all addresses at run time.
        #[inline(never)]
        #[allow(clippy::too_many_arguments)]
        fn $name(out: &mut [f32], $($s: &[f32],)+ w: &[f32; $n]) {
            let len = out.len();
            let [$($w),+] = *w;
            $(let $s = &$s[..len];)+
            for i in 0..len {
                let mut v = out[i];
                $(v = multiply_add(v, $s[i], $w);)+
                out[i] = v;
            }
        }
    };
}

tap_kernel!(taps1, 1, a w0);
tap_kernel!(taps2, 2, a w0, b w1);
tap_kernel!(taps3, 3, a w0, b w1, c w2);
tap_kernel!(taps4, 4, a w0, b w1, c w2, d w3);
tap_kernel!(taps5, 5, a w0, b w1, c w2, d w3, e w4);
tap_kernel!(taps6, 6, a w0, b w1, c w2, d w3, e w4, f w5);
tap_kernel!(taps7, 7, a w0, b w1, c w2, d w3, e w4, f w5, g w6);
tap_kernel!(taps8, 8, a w0, b w1, c w2, d w3, e w4, f w5, g w6, h w7);
tap_kernel!(taps9, 9, a w0, b w1, c w2, d w3, e w4, f w5, g w6, h w7, k w8);

/// Adds `weights[t] * src[offsets[t]..]` for all taps to `out`.
pub fn add_taps(out: &mut [f32], src: &[f32], offsets: &[usize], weights: &[f32]) {
    let len = out.len();
    let s = |o: usize| &src[o..o + len];
    let (o9, o_rest) = offsets.as_chunks::<9>();
    let (w9, w_rest) = weights.as_chunks::<9>();
    for (o, w) in o9.iter().zip(w9) {
        taps9(out, s(o[0]), s(o[1]), s(o[2]), s(o[3]), s(o[4]), s(o[5]), s(o[6]), s(o[7]), s(o[8]), w);
    }
    match (o_rest, w_rest) {
        (&[a], &[w0]) => taps1(out, s(a), &[w0]),
        (&[a, b], &[w0, w1]) => taps2(out, s(a), s(b), &[w0, w1]),
        (&[a, b, c], &[w0, w1, w2]) => taps3(out, s(a), s(b), s(c), &[w0, w1, w2]),
        (&[a, b, c, d], &[w0, w1, w2, w3]) => taps4(out, s(a), s(b), s(c), s(d), &[w0, w1, w2, w3]),
        (&[a, b, c, d, e], &[w0, w1, w2, w3, w4]) => taps5(out, s(a), s(b), s(c), s(d), s(e), &[w0, w1, w2, w3, w4]),
        (&[a, b, c, d, e, f], &[w0, w1, w2, w3, w4, w5]) => {
            taps6(out, s(a), s(b), s(c), s(d), s(e), s(f), &[w0, w1, w2, w3, w4, w5]);
        }
        (&[a, b, c, d, e, f, g], &[w0, w1, w2, w3, w4, w5, w6]) => {
            taps7(out, s(a), s(b), s(c), s(d), s(e), s(f), s(g), &[w0, w1, w2, w3, w4, w5, w6]);
        }
        (&[a, b, c, d, e, f, g, h], &[w0, w1, w2, w3, w4, w5, w6, w7]) => {
            taps8(out, s(a), s(b), s(c), s(d), s(e), s(f), s(g), s(h), &[w0, w1, w2, w3, w4, w5, w6, w7]);
        }
        _ => debug_assert!(o_rest.is_empty() && w_rest.is_empty(), "each tap has one offset and one weight"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_tap_counts_give_the_same_bits_as_a_simple_loop() {
        let src: Vec<f32> = (0..200).map(|i| ((i * 37 % 101) as f32 - 50.0) / 7.0).collect();
        for taps in 0..=31 {
            let offsets: Vec<usize> = (0..taps).map(|t| t * 5 % 150).collect();
            let weights: Vec<f32> = (0..taps).map(|t| (t as f32 - 9.0) / 11.0).collect();
            for len in [0, 1, 3, 4, 17, 50] {
                let mut out = vec![0.25; len];
                add_taps(&mut out, &src, &offsets, &weights);
                for (x, v) in out.iter().enumerate() {
                    let mut e = 0.25f32;
                    for (o, w) in offsets.iter().zip(&weights) {
                        e = multiply_add(e, src[o + x], *w);
                    }
                    assert_eq!(v.to_bits(), e.to_bits(), "{taps} taps, column {x} of {len}");
                }
            }
        }
    }
}
