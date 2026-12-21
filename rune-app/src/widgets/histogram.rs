//! The picture of a histogram.

use rune::{Color, El, Shape, canvas, el};

/// The height of each column, 0 to 1. Some very frequent tones must not press all other tones to the ground, so the
/// scale comes from a high value that is not the largest one.
pub fn heights<T: Copy + Into<u64>>(counts: &[T], columns: usize) -> Vec<f32> {
    if counts.is_empty() || columns == 0 {
        return vec![0.0; columns];
    }
    let mut sorted: Vec<u64> = counts.iter().map(|c| (*c).into()).collect();
    sorted.sort_unstable();
    let high = sorted[(sorted.len() * 49 / 50).min(sorted.len() - 1)] as f32 * 1.15;
    let top = if high > 0.0 { high } else { *sorted.last().unwrap_or(&0) as f32 };
    (0..columns)
        .map(|c| {
            let (a, b) = (c * counts.len() / columns, ((c + 1) * counts.len()).div_ceil(columns));
            let peak = counts[a..b.clamp(a + 1, counts.len())].iter().map(|v| (*v).into()).max().unwrap_or(0) as f32;
            if top > 0.0 { (peak / top).min(1.0) } else { 0.0 }
        })
        .collect()
}

/// Adds the columns to a shape. `at` is the left lower corner.
pub fn draw(mut shape: Shape, heights: &[f32], at: [f32; 2], h: f32, color: Color) -> Shape {
    for (i, v) in heights.iter().enumerate().filter(|(_, v)| **v > 0.0) {
        let c = (v * h).max(1.0);
        shape = shape.rect([at[0] + i as f32, at[1] - c, 1.0, c], color);
    }
    shape
}

/// A histogram that has its own box.
pub fn view<T: Copy + Into<u64>>(counts: &[T], w: f32, h: f32, color: Color) -> El {
    el().size(w, h).child(canvas(draw(Shape::new(), &heights(counts, w as usize), [0.0, h], h, color)).size(w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_peak_does_not_hide_the_rest() {
        let mut c = vec![100u64; 256];
        c[0] = 1_000_000;
        let h = heights(&c, 128);
        assert_eq!(h.len(), 128);
        assert_eq!(h[0], 1.0);
        assert!(h[60] > 0.8);
        assert!(heights(&[0u64; 256], 64).iter().all(|v| *v == 0.0));
        assert!(heights::<u64>(&[], 3).iter().all(|v| *v == 0.0));
        // More columns than values.
        assert_eq!(heights(&[1u64, 2], 7).len(), 7);
    }
}
