//! Loops over image rows on several threads.

use rayon::prelude::*;

/// Work below this number of operations runs on one thread, because the division costs more
/// than it saves.
const MIN_PARALLEL_WORK: usize = 100_000;

/// Calls `f(index, line)` for each line of `data`. `work` is the approximate number of
/// operations for one line. Each line belongs to one call, so the result does not depend on
/// the number of threads.
pub fn for_lines(data: &mut [f32], line: usize, work: usize, f: impl Fn(usize, &mut [f32]) + Sync) {
    if line == 0 || data.is_empty() {
        return;
    }
    let lines = data.len() / line;
    if lines < 2 || work.saturating_mul(lines) < MIN_PARALLEL_WORK {
        data.chunks_exact_mut(line).enumerate().for_each(|(i, l)| f(i, l));
    } else {
        // One job has at least the minimum work. This keeps small jobs together.
        let min = (MIN_PARALLEL_WORK / 4 / work.max(1)).clamp(1, lines);
        data.par_chunks_exact_mut(line).with_min_len(min).enumerate().for_each(|(i, l)| f(i, l));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_line_gets_its_index() {
        for (lines, work) in [(1, 1), (7, 1), (1000, 1), (1000, 100_000)] {
            let mut data = vec![0.0; lines * 3];
            for_lines(&mut data, 3, work, |i, l| l.fill(i as f32));
            assert!(data.iter().enumerate().all(|(i, v)| *v == (i / 3) as f32));
        }
        for_lines(&mut [], 3, 1, |_, _| panic!("no line"));
        for_lines(&mut [1.0], 0, 1, |_, _| panic!("no line"));
    }
}
