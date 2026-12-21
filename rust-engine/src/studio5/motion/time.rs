//! Exact time: ticks, frame rates and timecode.
//!
//! All times are whole ticks. One second has 705 600 000 ticks. This number is a multiple of the
//! usual frame rates (24000/1001 and 30000/1001 too), of the usual sample rates, of 1/1000 s and
//! of 1/100 s. So the times are exact, and a long timeline does not drift.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type Ticks = i64;

pub const SECOND: Ticks = 705_600_000;

/// The limit for all times: 100 hours. Products with frame rates stay far below the range of `i128`.
pub const MAX_TIME: Ticks = 100 * 3600 * SECOND;

/// Converts seconds to the nearest tick.
pub fn from_seconds(s: f64) -> Result<Ticks, String> {
    let t = s * SECOND as f64;
    if !t.is_finite() || t.abs() > MAX_TIME as f64 {
        return Err("A time must be between -100 and 100 hours".into());
    }
    Ok(t.round() as Ticks)
}

pub fn to_seconds(t: Ticks) -> f64 {
    t as f64 / SECOND as f64
}

/// `a * b / c`, rounded to the nearest integer. `c` must be positive.
pub fn scale_round(a: i64, b: i64, c: i64) -> i64 {
    let (n, c) = (a as i128 * b as i128, c as i128);
    (2 * n + c).div_euclid(2 * c) as i64
}

/// `a * b / c`, rounded down. `c` must be positive.
pub fn scale_floor(a: i64, b: i64, c: i64) -> i64 {
    (a as i128 * b as i128).div_euclid(c as i128) as i64
}

pub fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// A frame rate as an exact fraction: 1 to 120 frames in one second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "(u32, u32)", into = "(u32, u32)")]
pub struct FrameRate {
    num: u32,
    den: u32,
}

impl TryFrom<(u32, u32)> for FrameRate {
    type Error = String;
    fn try_from((num, den): (u32, u32)) -> Result<Self, String> {
        Self::new(num, den)
    }
}

impl From<FrameRate> for (u32, u32) {
    fn from(r: FrameRate) -> Self {
        (r.num, r.den)
    }
}

impl Default for FrameRate {
    fn default() -> Self {
        Self { num: 30, den: 1 }
    }
}

impl FrameRate {
    pub const NTSC_FILM: FrameRate = FrameRate { num: 24000, den: 1001 };
    pub const NTSC: FrameRate = FrameRate { num: 30000, den: 1001 };

    pub fn new(num: u32, den: u32) -> Result<Self, String> {
        if den == 0 || num < den || num as u64 > 120 * den as u64 {
            return Err("The frame rate must be between 1 and 120 frames per second".into());
        }
        let g = gcd(num as u64, den as u64) as u32;
        Ok(Self { num: num / g, den: den / g })
    }

    /// Finds the exact fraction for a decimal rate. 23.976, 23.98, 29.97, 47.95, 59.94 and
    /// 119.88 mean the NTSC rates. Other values have a resolution of 1/1000.
    pub fn from_f64(fps: f64) -> Result<Self, String> {
        if !fps.is_finite() || !(0.9995..=120.0005).contains(&fps) {
            return Err("The frame rate must be between 1 and 120 frames per second".into());
        }
        for nominal in [24u32, 30, 48, 60, 120] {
            if (fps - nominal as f64 * 1000.0 / 1001.0).abs() <= 0.005 {
                return Self::new(nominal * 1000, 1001);
            }
        }
        Self::new((fps * 1000.0).round() as u32, 1000)
    }

    /// Reads a rate from JSON: a number, or a text such as `"30000/1001"`.
    pub fn from_json(v: &Value) -> Result<Self, String> {
        let bad = || "`fps` must be a number such as 29.97 or a fraction such as \"30000/1001\"".to_string();
        match v {
            Value::String(s) => match s.split_once('/') {
                Some((n, d)) => Self::new(n.trim().parse().map_err(|_| bad())?, d.trim().parse().map_err(|_| bad())?),
                None => Self::from_f64(s.trim().parse().map_err(|_| bad())?),
            },
            _ => Self::from_f64(v.as_f64().ok_or_else(bad)?),
        }
    }

    pub fn num(self) -> u32 {
        self.num
    }

    pub fn den(self) -> u32 {
        self.den
    }

    pub fn fps(self) -> f64 {
        self.num as f64 / self.den as f64
    }

    /// The rate that timecode counts with: 30 for 29.97.
    pub fn nominal(self) -> u32 {
        self.num.div_ceil(self.den)
    }

    /// The first tick of frame `n`.
    pub fn frame_start(self, n: i64) -> Ticks {
        let num = self.num as i128;
        (n as i128 * SECOND as i128 * self.den as i128 + num - 1).div_euclid(num) as Ticks
    }

    /// The frame that the time `t` belongs to.
    pub fn frame_at(self, t: Ticks) -> i64 {
        (t as i128 * self.num as i128).div_euclid(SECOND as i128 * self.den as i128) as i64
    }

    /// The frame with the start that is nearest to `t`.
    pub fn nearest_frame(self, t: Ticks) -> i64 {
        let d = SECOND as i128 * self.den as i128;
        (2 * t as i128 * self.num as i128 + d).div_euclid(2 * d) as i64
    }

    /// The number of frames that start before the end of a duration.
    pub fn frame_count(self, duration: Ticks) -> i64 {
        if duration <= 0 { 0 } else { self.frame_at(duration - 1) + 1 }
    }

    /// Drop-frame timecode exists for 29.97, 59.94 and 119.88 frames per second.
    pub fn supports_drop_frame(self) -> bool {
        self.den == 1001 && matches!(self.num, 30000 | 60000 | 120000)
    }

    fn dropped_per_minute(self) -> i64 {
        self.num as i64 / 15000
    }

    /// Formats a frame number as `HH:MM:SS:FF`. Drop-frame timecode has `;` before the frames.
    pub fn timecode(self, frame: i64, drop: bool) -> String {
        let drop = drop && self.supports_drop_frame();
        let fps = self.nominal() as i64;
        let mut n = frame.unsigned_abs().min(i64::MAX as u64 / 4) as i64;
        if drop {
            // The first numbers of each minute do not exist, but each tenth minute has them.
            let d = self.dropped_per_minute();
            let (per_minute, per_ten) = (fps * 60 - d, fps * 600 - 9 * d);
            let (tens, rest) = (n / per_ten, n % per_ten);
            n += 9 * d * tens + if rest > d { d * ((rest - d) / per_minute) } else { 0 };
        }
        let s = n / fps;
        format!(
            "{}{:02}:{:02}:{:02}{}{:02}",
            if frame < 0 { "-" } else { "" },
            s / 3600,
            s / 60 % 60,
            s % 60,
            if drop { ';' } else { ':' },
            n % fps
        )
    }

    /// Reads a timecode. Short forms such as `SS:FF` are valid.
    pub fn parse_timecode(self, text: &str, drop: bool) -> Result<i64, String> {
        let drop = drop && self.supports_drop_frame();
        let bad = || format!("`{text}` is not a timecode such as 00:01:30:12");
        let (negative, body) = match text.trim().strip_prefix('-') {
            Some(b) => (true, b),
            None => (false, text.trim()),
        };
        let fields: Vec<i64> = body
            .split([':', ';'])
            .map(|f| if !f.is_empty() && f.len() <= 6 && f.bytes().all(|b| b.is_ascii_digit()) { f.parse().ok() } else { None })
            .collect::<Option<_>>()
            .ok_or_else(bad)?;
        if fields.len() < 2 || fields.len() > 4 {
            return Err(bad());
        }
        let field = |from_end: usize| fields.len().checked_sub(from_end).map_or(0, |i| fields[i]);
        let (h, m, s, f) = (field(4), field(3), field(2), field(1));
        let fps = self.nominal() as i64;
        if f >= fps || s >= 60 || (fields.len() == 4 && m >= 60) {
            return Err(format!("`{text}` is not valid at {:.3} frames per second", self.fps()));
        }
        let minutes = h * 60 + m;
        let mut n = (minutes * 60 + s) * fps + f;
        if drop {
            let d = self.dropped_per_minute();
            if s == 0 && f < d && minutes % 10 != 0 {
                return Err(format!("`{text}` does not exist in drop-frame timecode"));
            }
            n -= d * (minutes - minutes / 10);
        }
        Ok(if negative { -n } else { n })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tick_is_a_divisor_of_the_usual_rates() {
        for r in [8000, 11025, 16000, 22050, 24000, 32000, 44100, 48000, 88200, 96000, 192000, 100, 1000] {
            assert_eq!(SECOND % r, 0, "{r}");
        }
        for (n, d) in [(24, 1), (25, 1), (30, 1), (50, 1), (60, 1), (100, 1), (120, 1), (24000, 1001), (30000, 1001), (60000, 1001), (120000, 1001)] {
            assert_eq!(SECOND * d % n, 0, "{n}/{d}");
        }
    }

    #[test]
    fn decimal_rates_become_exact_fractions() {
        let f = |v: f64| FrameRate::from_f64(v).map(|r| (r.num, r.den));
        assert_eq!(f(23.976), Ok((24000, 1001)));
        assert_eq!(f(23.98), Ok((24000, 1001)));
        assert_eq!(f(29.97), Ok((30000, 1001)));
        assert_eq!(f(29.97f32 as f64), Ok((30000, 1001)));
        assert_eq!(f(59.94), Ok((60000, 1001)));
        assert_eq!(f(119.88), Ok((120000, 1001)));
        assert_eq!(f(24.0), Ok((24, 1)));
        assert_eq!(f(12.5), Ok((25, 2)));
        assert_eq!(f(1.0), Ok((1, 1)));
        assert_eq!(f(120.0), Ok((120, 1)));
        for bad in [0.0, 0.5, -3.0, 121.0, f64::NAN, f64::INFINITY] {
            assert!(f(bad).is_err(), "{bad}");
        }
        assert_eq!(FrameRate::from_json(&json!("30000/1001")), Ok(FrameRate::NTSC));
        assert_eq!(FrameRate::from_json(&json!("25")).unwrap().num(), 25);
        for bad in [json!("x"), json!("30/0"), json!("1/0"), json!([30]), json!(true), json!("4000000000/1")] {
            assert!(FrameRate::from_json(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn frame_numbers_survive_the_conversion_to_ticks_at_every_rate() {
        for fps in 1..=120u32 {
            for den in [1, 1001] {
                let Ok(r) = FrameRate::new(if den == 1 { fps } else { fps * 1000 }, den) else { continue };
                for n in [0, 1, 2, 3, 59, 60, 61, 1799, 1800, 107_892, 107_893, 10_000_019, -1, -7, -1801] {
                    let t = r.frame_start(n);
                    assert_eq!(r.frame_at(t), n, "{r:?} {n}");
                    assert_eq!(r.frame_at(t - 1), n - 1, "{r:?} {n}");
                    assert_eq!(r.nearest_frame(t), n);
                    if n > 0 {
                        assert_eq!(r.frame_count(t), n);
                        assert_eq!(r.frame_count(t + 1), n + 1);
                    }
                }
            }
        }
        assert_eq!(FrameRate::default().frame_count(0), 0);
        assert_eq!(FrameRate::default().frame_count(-5), 0);
    }

    #[test]
    fn one_hour_at_29_97_has_no_drift() {
        // 107 892 frames are 3599.9964 s. The next frames are at 3600.0297 s and so on.
        let r = FrameRate::NTSC;
        let exact = |n: i64| n as i128 * SECOND as i128 * 1001 / 30000;
        for n in [107_892i64, 1_078_920, 9_000_000] {
            assert_eq!(r.frame_start(n) as i128, exact(n), "a tick count is exact at this rate");
        }
        assert_eq!(r.frame_count(3600 * SECOND), 107_893);
        // The sum of the frame durations equals the start of the last frame.
        let mut sum = 0;
        for n in 0..107_892 {
            sum += r.frame_start(n + 1) - r.frame_start(n);
        }
        assert_eq!(sum, r.frame_start(107_892));
        // Drop-frame timecode shows the time of day: after one hour it is exactly 01:00:00;00.
        assert_eq!(r.timecode(107_892, true), "01:00:00;00");
        assert_eq!(r.timecode(107_892, false), "00:59:56:12");
        assert_eq!(r.timecode(24 * 107_892, true), "24:00:00;00");
    }

    #[test]
    fn drop_frame_skips_two_numbers_each_minute_but_not_each_tenth() {
        let r = FrameRate::NTSC;
        assert_eq!(r.timecode(0, true), "00:00:00;00");
        assert_eq!(r.timecode(1799, true), "00:00:59;29");
        assert_eq!(r.timecode(1800, true), "00:01:00;02");
        assert_eq!(r.timecode(3597, true), "00:01:59;29");
        assert_eq!(r.timecode(3598, true), "00:02:00;02");
        assert_eq!(r.timecode(17_981, true), "00:09:59;29");
        assert_eq!(r.timecode(17_982, true), "00:10:00;00");
        assert_eq!(r.timecode(17_983, true), "00:10:00;01");
        assert_eq!(r.timecode(-1800, true), "-00:01:00;02");
        let r60 = FrameRate::new(60000, 1001).unwrap();
        assert_eq!(r60.timecode(3600, true), "00:01:00;04");
        assert_eq!(r60.timecode(215_784, true), "01:00:00;00");
        assert_eq!(FrameRate::NTSC_FILM.timecode(1440, true), "00:01:00:00", "23.976 has no drop-frame form");
    }

    #[test]
    fn timecode_text_and_frame_numbers_are_inverse() {
        for r in [FrameRate::NTSC, FrameRate::new(60000, 1001).unwrap(), FrameRate::new(25, 1).unwrap(), FrameRate::NTSC_FILM] {
            for drop in [false, true] {
                for n in (0..200_000).step_by(37).chain([1799, 1800, 1801, 17_981, 17_982, 107_891, 107_892, 2_589_407]) {
                    let text = r.timecode(n, drop);
                    assert_eq!(r.parse_timecode(&text, drop), Ok(n), "{text}");
                }
            }
        }
        let r = FrameRate::NTSC;
        assert_eq!(r.parse_timecode("02:15", false), Ok(75));
        assert_eq!(r.parse_timecode("90:00:00", false), Ok(90 * 1800), "a short form can have more than 59 minutes");
        assert!(r.parse_timecode("00:01:00;00", true).unwrap_err().contains("does not exist"));
        for bad in ["", ":", "1", "00:00:00:30", "00:00:60:00", "00:60:00:00", "a:b", "1:2:3:4:5", "9999999:00", "00:00:é0:00", "+1:00"] {
            assert!(r.parse_timecode(bad, false).is_err(), "{bad}");
        }
    }

    #[test]
    fn seconds_convert_with_a_range_check() {
        assert_eq!(from_seconds(1.0), Ok(SECOND));
        assert_eq!(from_seconds(-0.01), Ok(-SECOND / 100));
        assert_eq!(to_seconds(from_seconds(3599.99).unwrap()), 3599.99);
        for bad in [f64::NAN, f64::INFINITY, 1e9, -1e300] {
            assert!(from_seconds(bad).is_err());
        }
        assert_eq!((scale_round(7, 1, 2), scale_round(-7, 1, 2), scale_floor(-7, 1, 2)), (4, -3, -4));
    }
}
