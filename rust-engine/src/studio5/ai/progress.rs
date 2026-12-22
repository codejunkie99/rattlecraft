//! Progress and cancel for long commands.
//!
//! The user interface keeps a clone of [`Progress`], runs the command on a worker thread,
//! reads the fraction and can request a stop. A command that stops returns [`CANCELLED`] and
//! does not change the document.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The error text of a command that the user stopped.
pub const CANCELLED: &str = "Cancelled";

const FULL: f32 = 10_000.0;

#[derive(Debug, Default)]
struct Shared {
    done: AtomicU32,
    running: AtomicBool,
    cancel: AtomicBool,
}

/// A handle to the command that runs now. All clones refer to the same command.
#[derive(Clone, Debug, Default)]
pub struct Progress(Arc<Shared>);

impl Progress {
    /// Marks the start of a command and removes an old stop request.
    pub fn start(&self) {
        self.0.cancel.store(false, Ordering::SeqCst);
        self.0.done.store(0, Ordering::SeqCst);
        self.0.running.store(true, Ordering::SeqCst);
    }

    pub fn finish(&self) {
        self.0.done.store(FULL as u32, Ordering::SeqCst);
        self.0.running.store(false, Ordering::SeqCst);
    }

    pub fn is_running(&self) -> bool {
        self.0.running.load(Ordering::SeqCst)
    }

    /// Requests a stop. The command stops at its next check.
    pub fn cancel(&self) {
        self.0.cancel.store(true, Ordering::SeqCst);
    }

    /// The part of the work that is complete, 0 to 1.
    pub fn fraction(&self) -> f32 {
        self.0.done.load(Ordering::SeqCst) as f32 / FULL
    }

    /// All of the work as one step.
    pub fn whole(&self) -> Step<'_> {
        Step { progress: self, from: 0.0, to: 1.0 }
    }
}

/// A part of the work of a command. `set` maps 0..1 to this part.
#[derive(Clone, Copy, Debug)]
pub struct Step<'a> {
    progress: &'a Progress,
    from: f32,
    to: f32,
}

impl<'a> Step<'a> {
    /// The part from `a` to `b` of this step, both in 0..1.
    pub fn part(&self, a: f32, b: f32) -> Step<'a> {
        let at = |t: f32| self.from + (self.to - self.from) * t.clamp(0.0, 1.0);
        Step { progress: self.progress, from: at(a), to: at(b) }
    }

    /// Part `i` of `n` equal parts.
    pub fn of(&self, i: usize, n: usize) -> Step<'a> {
        let n = n.max(1) as f32;
        self.part(i as f32 / n, (i + 1) as f32 / n)
    }

    /// Reports the fraction of this step that is complete. Fails when the user requested a stop.
    pub fn set(&self, t: f32) -> Result<(), String> {
        let v = self.from + (self.to - self.from) * t.clamp(0.0, 1.0);
        // The displayed fraction never goes back, also when parallel tasks report out of order.
        self.progress.0.done.fetch_max((v * FULL) as u32, Ordering::Relaxed);
        if self.stopped() { Err(CANCELLED.into()) } else { Ok(()) }
    }

    /// True when the user requested a stop. Loops that cannot return an error use it to skip work.
    pub fn stopped(&self) -> bool {
        self.progress.0.cancel.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_map_to_the_complete_range_and_a_stop_request_gives_an_error() {
        let p = Progress::default();
        p.start();
        let second = p.whole().of(1, 2);
        second.set(0.5).unwrap();
        assert!((p.fraction() - 0.75).abs() < 1e-3);
        second.part(0.0, 0.5).set(0.2).unwrap();
        assert!((p.fraction() - 0.75).abs() < 1e-3, "the fraction does not go back");
        p.clone().cancel();
        assert_eq!(second.set(0.9), Err(CANCELLED.to_string()));
        p.start();
        assert!(p.whole().set(0.1).is_ok(), "a new command removes the old request");
        p.finish();
        assert!(!p.is_running() && p.fraction() == 1.0);
    }
}
