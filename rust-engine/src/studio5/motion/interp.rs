//! Interpolation between keyframes: hold, linear, eases, cubic Bezier and spring.

use serde_json::{Value, json};

use crate::studio5::params::Params;

/// How a value moves from one keyframe to the next one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Interp {
    /// The value stays until the next keyframe.
    Hold,
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    /// A timing curve from (0, 0) to (1, 1) with the handles (x1, y1) and (x2, y2). The x values
    /// are between 0 and 1. The y values are free, so the value can go past its target.
    Bezier([f64; 4]),
    /// The response of a mass on a spring. The time is in seconds, so a long segment comes to rest.
    Spring {
        stiffness: f64,
        damping: f64,
        mass: f64,
    },
}

pub const INTERP_NAMES: &[&str] = &["hold", "linear", "easeIn", "easeOut", "easeInOut", "bezier", "spring"];

const EASE_IN: [f64; 4] = [0.42, 0.0, 1.0, 1.0];
const EASE_OUT: [f64; 4] = [0.0, 0.0, 0.58, 1.0];
const EASE_IN_OUT: [f64; 4] = [0.42, 0.0, 0.58, 1.0];

impl Interp {
    pub fn name(&self) -> &'static str {
        match self {
            Interp::Hold => "hold",
            Interp::Linear => "linear",
            Interp::EaseIn => "easeIn",
            Interp::EaseOut => "easeOut",
            Interp::EaseInOut => "easeInOut",
            Interp::Bezier(_) => "bezier",
            Interp::Spring { .. } => "spring",
        }
    }

    /// The fraction of the way to the next value. `u` is the fraction of the time, 0 to 1, and
    /// `seconds` is the length of the segment. The result is 0 for `u` = 0 and 1 for `u` = 1.
    pub fn progress(&self, u: f64, seconds: f64) -> f64 {
        if u <= 0.0 {
            return 0.0;
        }
        if u >= 1.0 {
            return 1.0;
        }
        match *self {
            Interp::Hold => 0.0,
            Interp::Linear => u,
            Interp::EaseIn => bezier(EASE_IN, u),
            Interp::EaseOut => bezier(EASE_OUT, u),
            Interp::EaseInOut => bezier(EASE_IN_OUT, u),
            Interp::Bezier(p) => bezier(p, u),
            Interp::Spring { stiffness, damping, mass } => {
                // A short segment ends before the spring is at rest. The second term spreads the
                // remaining distance over the segment, so the value arrives at the keyframe.
                let end = spring(stiffness, damping, mass, seconds);
                spring(stiffness, damping, mass, seconds * u) + u * (1.0 - end)
            }
        }
    }

    pub fn to_json(self) -> Value {
        match self {
            Interp::Bezier(p) => json!({"type": "bezier", "handles": p}),
            Interp::Spring { stiffness, damping, mass } => {
                json!({"type": "spring", "stiffness": stiffness, "damping": damping, "mass": mass})
            }
            other => json!({"type": other.name()}),
        }
    }

    /// Reads `interp`, `handles`, `stiffness`, `damping` and `mass` from command parameters.
    /// `None` means that the caller gives no interpolation.
    pub fn from_params(p: Params) -> Result<Option<Interp>, String> {
        let name = match p.str("interp")? {
            Some(n) => n,
            None if p.has("handles") => "bezier",
            None => return Ok(None),
        };
        let number = |key: &str, default: f64, min: f64, max: f64| -> Result<f64, String> {
            match p.get(key) {
                None => Ok(default),
                Some(v) => v.as_f64().filter(|n| (min..=max).contains(n)).ok_or_else(|| format!("`{key}` must be a number between {min} and {max}")),
            }
        };
        let found = INTERP_NAMES.iter().find(|n| n.eq_ignore_ascii_case(name));
        Ok(Some(match found.copied() {
            Some("hold") => Interp::Hold,
            Some("linear") => Interp::Linear,
            Some("easeIn") => Interp::EaseIn,
            Some("easeOut") => Interp::EaseOut,
            Some("easeInOut") => Interp::EaseInOut,
            Some("bezier") => Interp::Bezier(match p.array("handles")? {
                None => EASE_IN_OUT,
                Some(a) => handles(a).ok_or("`handles` must be [x1, y1, x2, y2] with x1 and x2 between 0 and 1 and y1 and y2 between -10 and 10")?,
            }),
            Some("spring") => Interp::Spring {
                stiffness: number("stiffness", 170.0, 0.1, 10_000.0)?,
                damping: number("damping", 26.0, 0.0, 1_000.0)?,
                mass: number("mass", 1.0, 0.01, 1_000.0)?,
            },
            _ => return Err(format!("`interp` must be one of: {}", INTERP_NAMES.join(", "))),
        }))
    }

    /// True when all numbers are in the range that [`Interp::from_params`] accepts.
    pub fn is_valid(&self) -> bool {
        match *self {
            Interp::Bezier([x1, y1, x2, y2]) => {
                (0.0..=1.0).contains(&x1) && (0.0..=1.0).contains(&x2) && (-10.0..=10.0).contains(&y1) && (-10.0..=10.0).contains(&y2)
            }
            Interp::Spring { stiffness, damping, mass } => {
                (0.1..=10_000.0).contains(&stiffness) && (0.0..=1_000.0).contains(&damping) && (0.01..=1_000.0).contains(&mass)
            }
            _ => true,
        }
    }
}

fn handles(a: &[Value]) -> Option<[f64; 4]> {
    let v: Vec<f64> = a.iter().map(Value::as_f64).collect::<Option<_>>()?;
    let p: [f64; 4] = v.try_into().ok()?;
    Interp::Bezier(p).is_valid().then_some(p)
}

/// The y value of the timing curve at the time `u`.
fn bezier([x1, y1, x2, y2]: [f64; 4], u: f64) -> f64 {
    let curve = |a: f64, b: f64, s: f64| {
        let r = 1.0 - s;
        3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s
    };
    // Newton steps inside an interval that always contains the solution. x(s) never decreases,
    // because both handles have x between 0 and 1.
    let (mut lo, mut hi, mut s) = (0.0f64, 1.0f64, u);
    for _ in 0..80 {
        let e = curve(x1, x2, s) - u;
        if e.abs() < 1e-15 {
            break;
        }
        if e > 0.0 {
            hi = s
        } else {
            lo = s
        }
        let r = 1.0 - s;
        let slope = 3.0 * r * r * x1 + 6.0 * r * s * (x2 - x1) + 3.0 * s * s * (1.0 - x2);
        let next = s - e / slope;
        s = if slope > 1e-9 && next > lo && next < hi { next } else { (lo + hi) / 2.0 };
    }
    curve(y1, y2, s)
}

/// The position of a mass that starts at 0 at rest, on a spring with the rest position 1.
fn spring(stiffness: f64, damping: f64, mass: f64, t: f64) -> f64 {
    let w = (stiffness / mass).sqrt();
    let z = damping / (2.0 * (stiffness * mass).sqrt());
    if (z - 1.0).abs() < 1e-6 {
        1.0 - (-w * t).exp() * (1.0 + w * t)
    } else if z < 1.0 {
        let d = w * (1.0 - z * z).sqrt();
        1.0 - (-z * w * t).exp() * ((d * t).cos() + z * w / d * (d * t).sin())
    } else {
        let q = (z * z - 1.0).sqrt();
        let (r1, r2) = (-w * (z - q), -w * (z + q));
        1.0 - (r1 * (r2 * t).exp() - r2 * (r1 * t).exp()) / (r1 - r2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<Interp> {
        vec![
            Interp::Hold,
            Interp::Linear,
            Interp::EaseIn,
            Interp::EaseOut,
            Interp::EaseInOut,
            Interp::Bezier([0.1, 1.8, 0.9, -0.8]),
            Interp::Bezier([1.0, 0.0, 0.0, 1.0]),
            Interp::Bezier([0.0, 0.0, 0.0, 0.0]),
            Interp::Spring { stiffness: 170.0, damping: 26.0, mass: 1.0 },
            Interp::Spring { stiffness: 100.0, damping: 20.0, mass: 1.0 },
            Interp::Spring { stiffness: 100.0, damping: 90.0, mass: 1.0 },
            Interp::Spring { stiffness: 300.0, damping: 0.0, mass: 2.0 },
        ]
    }

    #[test]
    fn every_curve_starts_at_zero_and_ends_at_one() {
        for i in all() {
            for seconds in [0.01, 1.0, 30.0] {
                assert_eq!(i.progress(0.0, seconds), 0.0, "{i:?}");
                assert_eq!(i.progress(1.0, seconds), 1.0, "{i:?}");
                if i != Interp::Hold {
                    let near = i.progress(1.0 - 1e-9, seconds);
                    assert!((near - 1.0).abs() < 1e-4, "{i:?} has a jump at the end: {near}");
                }
                for k in 0..=100 {
                    assert!(i.progress(k as f64 / 100.0, seconds).is_finite());
                }
            }
        }
    }

    #[test]
    fn the_eases_have_the_known_css_values() {
        // Reference values of cubic-bezier(0.42, 0, 1, 1), (0, 0, 0.58, 1) and (0.42, 0, 0.58, 1).
        let near = |a: f64, b: f64| assert!((a - b).abs() < 5e-5, "{a} {b}");
        near(Interp::EaseIn.progress(0.5, 1.0), 0.31536);
        near(Interp::EaseOut.progress(0.5, 1.0), 0.68464);
        near(Interp::EaseInOut.progress(0.5, 1.0), 0.5);
        near(Interp::EaseInOut.progress(0.25, 1.0), 0.12916);
        // A curve with the handles on the diagonal is linear.
        for k in 1..10 {
            let u = k as f64 / 10.0;
            assert!((Interp::Bezier([1.0 / 3.0, 1.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0]).progress(u, 1.0) - u).abs() < 1e-12);
        }
        // The two eases are point symmetric.
        for k in 0..=20 {
            let u = k as f64 / 20.0;
            near(Interp::EaseIn.progress(u, 1.0), 1.0 - Interp::EaseOut.progress(1.0 - u, 1.0));
        }
    }

    #[test]
    fn free_handles_go_past_the_target() {
        let p = Interp::Bezier([0.3, 0.0, 0.3, 1.8]);
        let top = (0..=100).map(|k| p.progress(k as f64 / 100.0, 1.0)).fold(0.0, f64::max);
        assert!(top > 1.05, "{top}");
    }

    #[test]
    fn a_spring_follows_the_equation_of_motion() {
        // The numeric solution of m x'' + c x' + k (x - 1) = 0 is the reference.
        for (k, c, m) in [(170.0, 26.0, 1.0), (100.0, 5.0, 1.0), (100.0, 60.0, 2.0), (100.0, 20.0, 1.0)] {
            let (mut x, mut v, h) = (0.0f64, 0.0f64, 1e-5);
            for step in 0..100_000 {
                if step % 10_000 == 0 {
                    let t = step as f64 * h;
                    assert!((spring(k, c, m, t) - x).abs() < 2e-3, "k {k} c {c} m {m} t {t}");
                }
                v += h * (k * (1.0 - x) - c * v) / m;
                x += h * v;
            }
        }
        let bouncy = Interp::Spring { stiffness: 170.0, damping: 6.0, mass: 1.0 };
        assert!((0..100).any(|k| bouncy.progress(k as f64 / 100.0, 2.0) > 1.2));
    }

    #[test]
    fn parameters_have_ranges() {
        let read = |v: Value| Interp::from_params(Params(&v));
        assert_eq!(read(json!({})), Ok(None));
        assert_eq!(read(json!({"interp": "EASEIN"})), Ok(Some(Interp::EaseIn)));
        assert_eq!(read(json!({"handles": [0.2, -1, 0.8, 2]})), Ok(Some(Interp::Bezier([0.2, -1.0, 0.8, 2.0]))));
        assert_eq!(read(json!({"interp": "spring", "damping": 3})), Ok(Some(Interp::Spring { stiffness: 170.0, damping: 3.0, mass: 1.0 })));
        for bad in [
            json!({"interp": "cubic"}),
            json!({"interp": 3}),
            json!({"handles": [1.1, 0, 0, 0]}),
            json!({"handles": [0, 0, 0]}),
            json!({"handles": "x"}),
            json!({"interp": "spring", "mass": 0}),
            json!({"interp": "spring", "stiffness": "x"}),
        ] {
            assert!(read(bad.clone()).is_err(), "{bad}");
        }
        for i in all().into_iter().filter(|i| i.is_valid()) {
            let mut v = i.to_json();
            v["interp"] = v["type"].take();
            assert_eq!(read(v), Ok(Some(i)));
        }
    }
}
