//! Values that are calculated one time and that all threads share.

use std::sync::OnceLock;

/// Gives the value of a cell, or makes it without a lock. Two threads can make the same value at the same time. The first
/// value stays, so all threads see the same one.
///
/// `OnceLock::get_or_init` holds a lock while it makes the value. A value that needs parallel work must not use it. A thread
/// of the pool that waits for the parts of its work takes other work, and this work can need the same cell. Then the thread
/// waits for itself, and the program stops.
pub fn once<T>(cell: &OnceLock<T>, make: impl FnOnce() -> T) -> &T {
    match cell.get() {
        Some(v) => v,
        None => {
            let v = make();
            cell.get_or_init(|| v)
        }
    }
}

#[cfg(test)]
mod tests {
    use rayon::prelude::*;

    use super::*;

    #[test]
    fn parallel_work_inside_of_parallel_work_does_not_stop() {
        for _ in 0..200 {
            let cell = OnceLock::new();
            let make = || (0..10_000u64).into_par_iter().map(|i| i * i % 7).sum::<u64>();
            let all: Vec<u64> = (0..64).into_par_iter().with_max_len(1).map(|_| *once(&cell, make)).collect();
            assert!(all.iter().all(|v| *v == all[0]));
        }
    }

    #[test]
    fn the_first_value_stays() {
        let cell = OnceLock::new();
        assert_eq!((*once(&cell, || 1), *once(&cell, || 2)), (1, 1));
    }
}
