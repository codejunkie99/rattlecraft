//! Progress and cancel for long runs.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The message of a run that the user stopped.
pub const CANCELLED: &str = "The operation was cancelled";

/// One thread runs a network. Another thread reads the progress and can stop the run.
#[derive(Debug, Default)]
pub struct Control {
    done: AtomicU64,
    total: AtomicU64,
    cancelled: AtomicBool,
}

impl Control {
    /// Starts a run with this quantity of work and removes an old cancel request.
    pub fn start(&self, total: u64) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        self.cancelled.store(false, Ordering::Relaxed);
    }

    pub fn advance(&self, work: u64) {
        self.done.fetch_add(work, Ordering::Relaxed);
    }

    /// Ends a run. The progress is then 1 until the next start.
    pub fn finish(&self) {
        self.done.store(self.total.load(Ordering::Relaxed), Ordering::Relaxed);
    }

    /// The finished part of the run, from 0 to 1.
    pub fn progress(&self) -> f32 {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            return 0.0;
        }
        (self.done.load(Ordering::Relaxed) as f64 / total as f64).min(1.0) as f32
    }

    /// Asks the running network to stop. The network stops after the current layer.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn check(&self) -> Result<(), String> {
        if self.is_cancelled() { Err(CANCELLED.into()) } else { Ok(()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_and_cancel_start_again_with_each_run() {
        let c = Control::default();
        assert_eq!(c.progress(), 0.0);
        c.start(200);
        c.advance(50);
        assert_eq!(c.progress(), 0.25);
        c.cancel();
        assert_eq!(c.check(), Err(CANCELLED.to_string()));
        c.start(10);
        assert!(c.check().is_ok());
        c.advance(100);
        assert_eq!(c.progress(), 1.0);
    }
}
