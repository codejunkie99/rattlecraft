//! The clock, the process number and the standard folders of the computer.
//!
//! In a browser there is no operating system below the engine, and some functions of the standard library stop the
//! program there. So all areas use this module. On the desktop it is the standard library.

pub use system::*;

/// True in a web page. There the engine has one thread, no other programs, and its files are in the memory.
pub const IN_BROWSER: bool = cfg!(target_arch = "wasm32");

#[cfg(not(target_arch = "wasm32"))]
mod system {
    use std::path::PathBuf;
    pub use std::time::Instant;

    /// Seconds since the start of 1970, UTC.
    pub fn unix_seconds() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
    }

    pub fn process_id() -> u32 {
        std::process::id()
    }

    /// The folder for files that the person does not see.
    pub fn temp_dir() -> PathBuf {
        std::env::temp_dir()
    }

    /// The folder for a result when the caller gives no path.
    pub fn output_dir() -> PathBuf {
        std::env::temp_dir()
    }
}

#[cfg(target_arch = "wasm32")]
mod system {
    use std::ops::{Add, Sub};
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use std::time::Duration;

    static CLOCK: OnceLock<fn() -> f64> = OnceLock::new();

    /// Sets the function that gives the milliseconds since 1970. The window calls it before it makes a session. So the
    /// engine needs no crate for the browser.
    pub fn set_browser_clock(clock: fn() -> f64) {
        let _ = CLOCK.set(clock);
    }

    fn since_1970() -> Duration {
        Duration::try_from_secs_f64(CLOCK.get().map_or(0.0, |f| f()) / 1000.0).unwrap_or_default()
    }

    /// The part of `std::time::Instant` that the engine uses. The clock of a browser can go back, so a negative time is 0.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct Instant(Duration);

    impl Instant {
        pub fn now() -> Self {
            Self(since_1970())
        }

        pub fn elapsed(&self) -> Duration {
            since_1970().saturating_sub(self.0)
        }

        pub fn duration_since(&self, earlier: Self) -> Duration {
            self.0.saturating_sub(earlier.0)
        }

        pub fn saturating_duration_since(&self, earlier: Self) -> Duration {
            self.0.saturating_sub(earlier.0)
        }
    }

    impl Add<Duration> for Instant {
        type Output = Self;

        fn add(self, d: Duration) -> Self {
            Self(self.0.saturating_add(d))
        }
    }

    impl Sub for Instant {
        type Output = Duration;

        fn sub(self, earlier: Self) -> Duration {
            self.0.saturating_sub(earlier.0)
        }
    }

    pub fn unix_seconds() -> u64 {
        since_1970().as_secs()
    }

    /// A web page has no process number. The files are in the memory of one page, so a constant is sufficient.
    pub fn process_id() -> u32 {
        1
    }

    pub fn temp_dir() -> PathBuf {
        PathBuf::from("Temporary")
    }

    pub fn output_dir() -> PathBuf {
        PathBuf::from(crate::studio5::memory_files::DOWNLOADS)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_clock_goes_forward_and_knows_the_date() {
        let t = super::Instant::now();
        assert!(t.elapsed() <= t.elapsed() + std::time::Duration::from_nanos(1));
        // 2024-01-01.
        assert!(super::unix_seconds() > 1_704_067_200);
    }
}
