//! Pen samples: telemetry of the device, missing data, recordings and statistics.
//!
//! Positions are continuous document coordinates: pixel (0, 0) covers the square from 0 to 1,
//! and its centre is (0.5, 0.5). All angles are in degrees. The azimuth and the twist increase
//! clockwise on the screen, as in the W3C Pointer Events standard.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Positions outside this range are not valid.
pub const MAX_COORD: f32 = 1.0e6;
/// The largest number of samples in one recording file.
pub const MAX_SAMPLES: usize = 2_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PointerType {
    #[default]
    Pen,
    Mouse,
    Touch,
}

/// One event of the input device. `None` means that the device does not report the value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct PenSample {
    pub x: f32,
    pub y: f32,
    /// Pressure from 0 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pressure: Option<f32>,
    /// Angle between the vertical and the pen in the plane of the x axis, -90 to 90.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tilt_x: Option<f32>,
    /// Angle between the vertical and the pen in the plane of the y axis, -90 to 90.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tilt_y: Option<f32>,
    /// Direction to which the pen leans, 0 to 360. 0 is the positive x axis.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub azimuth: Option<f32>,
    /// Angle between the pen and the surface: 90 is vertical, 0 is flat.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub altitude: Option<f32>,
    /// Rotation of the pen around its axis, 0 to 360.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twist: Option<f32>,
    /// Wheel or barrel pressure, -1 to 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tangential_pressure: Option<f32>,
    /// Time of the event in the device clock, in milliseconds.
    pub time: f64,
    /// Time at which the application got the event, in the same clock.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received: Option<f64>,
    /// Button bits as in W3C Pointer Events: 1 is contact, 2 is the barrel button.
    #[serde(skip_serializing_if = "is_zero")]
    pub buttons: u32,
    /// The artist uses the eraser end of the pen.
    #[serde(skip_serializing_if = "is_false")]
    pub eraser: bool,
    pub pointer: PointerType,
    /// The pen is near the surface but does not touch it. Such a sample does not paint.
    #[serde(skip_serializing_if = "is_false")]
    pub hover: bool,
    /// The driver marks the contact as a palm. The engine keeps the flag and does not use it.
    #[serde(skip_serializing_if = "is_false")]
    pub palm: bool,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Converts the tilt angles to azimuth and altitude.
///
/// The plane angles give the direction `(tan tilt_x, tan tilt_y, 1)` of the pen. A tilt of 90
/// degrees is a flat pen, for which the other tilt angle does not change the direction.
pub fn tilt_to_angles(tilt_x: f32, tilt_y: f32) -> (f32, f32) {
    let (tx, ty) = (tilt_x.clamp(-90.0, 90.0) as f64, tilt_y.clamp(-90.0, 90.0) as f64);
    let flat = |t: f64| t.abs() > 89.999;
    let (vx, vy) = match (flat(tx), flat(ty)) {
        (true, true) => (tx.signum(), ty.signum()),
        (true, false) => (tx.signum(), 0.0),
        (false, true) => (0.0, ty.signum()),
        (false, false) => (tx.to_radians().tan(), ty.to_radians().tan()),
    };
    if vx == 0.0 && vy == 0.0 {
        return (0.0, 90.0);
    }
    let azimuth = vy.atan2(vx).to_degrees().rem_euclid(360.0);
    let altitude = if flat(tx) || flat(ty) { 0.0 } else { (1.0 / vx.hypot(vy)).atan().to_degrees() };
    // `rem_euclid` can round up to the limit.
    (if azimuth >= 360.0 { 0.0 } else { azimuth } as f32, altitude as f32)
}

/// Converts azimuth and altitude to the tilt angles.
pub fn angles_to_tilt(azimuth: f32, altitude: f32) -> (f32, f32) {
    let (az, alt) = ((azimuth as f64).to_radians(), (altitude.clamp(0.0, 90.0) as f64).to_radians());
    let (s, c) = az.sin_cos();
    // The sine of a multiple of 90 degrees is not exactly 0.
    let clean = |v: f64| if v.abs() < 1e-12 { 0.0 } else { v };
    let (s, c) = (clean(s), clean(c));
    let t = |v: f64| if v == 0.0 { 0.0 } else { (v * alt.cos()).atan2(alt.sin()).to_degrees() as f32 };
    (t(c), t(s))
}

fn finite(v: Option<f32>, lo: f32, hi: f32) -> Option<f32> {
    v.filter(|x| x.is_finite()).map(|x| x.clamp(lo, hi))
}

impl PenSample {
    pub fn at(x: f32, y: f32) -> Self {
        Self { x, y, ..Self::default() }
    }

    /// A mouse event. A mouse has no pressure and no tilt.
    pub fn mouse(x: f32, y: f32, time: f64) -> Self {
        Self { x, y, time, pointer: PointerType::Mouse, ..Self::default() }
    }

    pub fn pen(x: f32, y: f32, pressure: f32, time: f64) -> Self {
        Self { x, y, pressure: Some(pressure), time, ..Self::default() }
    }

    /// Removes values that are not finite and limits the others to their range. A sample
    /// without a valid position gives `None`.
    pub fn sanitized(&self) -> Option<Self> {
        if !self.x.is_finite() || !self.y.is_finite() || self.x.abs() > MAX_COORD || self.y.abs() > MAX_COORD {
            return None;
        }
        let turn = |v: Option<f32>| v.filter(|x| x.is_finite()).map(|x| x.rem_euclid(360.0));
        Some(Self {
            pressure: finite(self.pressure, 0.0, 1.0),
            tilt_x: finite(self.tilt_x, -90.0, 90.0),
            tilt_y: finite(self.tilt_y, -90.0, 90.0),
            azimuth: turn(self.azimuth),
            altitude: finite(self.altitude, 0.0, 90.0),
            twist: turn(self.twist),
            tangential_pressure: finite(self.tangential_pressure, -1.0, 1.0),
            time: if self.time.is_finite() { self.time.clamp(-1.0e15, 1.0e15) } else { 0.0 },
            received: self.received.filter(|t| t.is_finite()),
            ..*self
        })
    }

    /// Azimuth and altitude from the values that the device reports, or `None` without tilt data.
    pub fn angles(&self) -> Option<(f32, f32)> {
        match (self.azimuth, self.altitude) {
            (Some(az), Some(alt)) => Some((az, alt)),
            (None, Some(alt)) if self.tilt_x.is_none() && self.tilt_y.is_none() => Some((0.0, alt)),
            _ if self.tilt_x.is_some() || self.tilt_y.is_some() => Some(tilt_to_angles(self.tilt_x.unwrap_or(0.0), self.tilt_y.unwrap_or(0.0))),
            _ => None,
        }
    }

    /// Reads a sample from `[x, y]`, `[x, y, pressure]`, `[x, y, pressure, time]` or an object.
    pub fn from_json(v: &Value) -> Result<Self, String> {
        let s = if let Some(a) = v.as_array() {
            if a.len() < 2 || a.len() > 4 {
                return Err("A point must be [x, y], [x, y, pressure], [x, y, pressure, time] or an object".into());
            }
            let n = |i: usize| a[i].as_f64().ok_or_else(|| "The values of a point must be numbers".to_string());
            PenSample {
                x: n(0)? as f32,
                y: n(1)? as f32,
                pressure: if a.len() > 2 { Some(n(2)? as f32) } else { None },
                time: if a.len() > 3 { n(3)? } else { 0.0 },
                ..Self::default()
            }
        } else if let Some(o) = v.as_object() {
            if !o.contains_key("x") || !o.contains_key("y") {
                return Err("A point needs `x` and `y`".into());
            }
            serde_json::from_value(v.clone()).map_err(|e| format!("Invalid point: {e}"))?
        } else {
            return Err("A point must be an array or an object".into());
        };
        if let Some(p) = s.pressure.filter(|p| !(0.0..=1.0).contains(p)) {
            return Err(format!("The pressure {p} of a point must be between 0 and 1"));
        }
        s.sanitized().ok_or_else(|| "The position of a point is not valid".into())
    }
}

/// Measured properties of a list of samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PenStats {
    pub samples: usize,
    pub duration_ms: f64,
    /// Events for each second.
    pub sample_rate_hz: f64,
    pub interval_ms: f64,
    /// Standard deviation of the time between two events.
    pub interval_jitter_ms: f64,
    pub max_interval_ms: f64,
    pub pressure_min: Option<f32>,
    pub pressure_mean: Option<f32>,
    pub pressure_max: Option<f32>,
    /// Number of different pressure values, a lower limit for the resolution of the device.
    pub pressure_levels: usize,
    pub length_px: f64,
    pub mean_speed_px_s: f64,
    pub max_speed_px_s: f64,
    /// Time between the event and its arrival in the application.
    pub latency_mean_ms: Option<f64>,
    pub latency_max_ms: Option<f64>,
    /// Noise of the position for each axis. The third difference of the positions removes the
    /// movement of the hand and keeps the noise.
    pub position_jitter_px: Option<f64>,
    pub has_tilt: bool,
    pub has_twist: bool,
    pub has_wheel: bool,
}

pub fn statistics(samples: &[PenSample]) -> PenStats {
    let s: Vec<PenSample> = samples.iter().filter(|s| !s.hover).filter_map(PenSample::sanitized).collect();
    let mut st = PenStats { samples: s.len(), ..PenStats::default() };
    if s.is_empty() {
        return st;
    }
    st.has_tilt = s.iter().any(|p| p.angles().is_some());
    st.has_twist = s.iter().any(|p| p.twist.is_some());
    st.has_wheel = s.iter().any(|p| p.tangential_pressure.is_some());
    let mut press: Vec<f32> = s.iter().filter_map(|p| p.pressure).collect();
    if !press.is_empty() {
        press.sort_by(f32::total_cmp);
        st.pressure_min = press.first().copied();
        st.pressure_max = press.last().copied();
        st.pressure_mean = Some((press.iter().map(|p| *p as f64).sum::<f64>() / press.len() as f64) as f32);
        press.dedup();
        st.pressure_levels = press.len();
    }
    let lat: Vec<f64> = s.iter().filter_map(|p| p.received.map(|r| r - p.time)).collect();
    if !lat.is_empty() {
        st.latency_mean_ms = Some(lat.iter().sum::<f64>() / lat.len() as f64);
        st.latency_max_ms = lat.iter().copied().reduce(f64::max);
    }
    if s.len() > 1 {
        let dt: Vec<f64> = s.windows(2).map(|w| w[1].time - w[0].time).collect();
        let n = dt.len() as f64;
        st.duration_ms = s[s.len() - 1].time - s[0].time;
        st.interval_ms = st.duration_ms / n;
        st.interval_jitter_ms = (dt.iter().map(|d| (d - st.interval_ms).powi(2)).sum::<f64>() / n).sqrt();
        st.max_interval_ms = dt.iter().copied().fold(0.0, f64::max);
        for (w, d) in s.windows(2).zip(&dt) {
            let l = ((w[1].x - w[0].x) as f64).hypot((w[1].y - w[0].y) as f64);
            st.length_px += l;
            if *d > 0.0 {
                st.max_speed_px_s = st.max_speed_px_s.max(l / d * 1000.0);
            }
        }
        if st.duration_ms > 0.0 {
            st.sample_rate_hz = n * 1000.0 / st.duration_ms;
            st.mean_speed_px_s = st.length_px * 1000.0 / st.duration_ms;
        }
    }
    if s.len() >= 8 {
        // The variance of x0 - 3 x1 + 3 x2 - x3 is 20 times the variance of the noise.
        let d = |a: f32, b: f32, c: f32, e: f32| (a as f64 - 3.0 * b as f64 + 3.0 * c as f64 - e as f64).powi(2);
        let sum: f64 = s.windows(4).map(|w| d(w[0].x, w[1].x, w[2].x, w[3].x) + d(w[0].y, w[1].y, w[2].y, w[3].y)).sum();
        st.position_jitter_px = Some((sum / (2.0 * 20.0 * (s.len() - 3) as f64)).sqrt());
    }
    st
}

/// One stroke of a recording with the settings that paint it again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecordedStroke {
    /// The parameters of `paint.stroke` without the points.
    pub settings: Value,
    pub samples: Vec<PenSample>,
}

/// Recorded strokes. The file format is JSON lines: one JSON value in each line.
///
/// The first line is a header. A line with `stroke` starts a stroke and has its settings. Each
/// other line is one sample. A file that has only samples is one stroke.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recording {
    /// Size of the document in which the strokes were painted.
    pub width: u32,
    pub height: u32,
    pub strokes: Vec<RecordedStroke>,
}

impl Recording {
    pub fn to_json_lines(&self) -> String {
        let mut out = json!({"rattlecraftPen": 1, "width": self.width, "height": self.height}).to_string();
        out.push('\n');
        for s in &self.strokes {
            out.push_str(&json!({"stroke": s.settings}).to_string());
            out.push('\n');
            for p in &s.samples {
                out.push_str(&serde_json::to_string(p).unwrap_or_default());
                out.push('\n');
            }
        }
        out
    }

    pub fn from_json_lines(text: &str) -> Result<Self, String> {
        let mut rec = Recording::default();
        let mut count = 0usize;
        for (i, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let at = |e: String| format!("Line {}: {e}", i + 1);
            let v: Value = serde_json::from_str(line).map_err(|e| at(e.to_string()))?;
            if let Some(version) = v.get("rattlecraftPen") {
                if version != &json!(1) {
                    return Err(at(format!("The recording version {version} is not supported")));
                }
                let size = |k: &str| v.get(k).and_then(Value::as_u64).filter(|n| *n <= 1 << 20).unwrap_or(0) as u32;
                (rec.width, rec.height) = (size("width"), size("height"));
            } else if let Some(settings) = v.get("stroke") {
                if !settings.is_object() && !settings.is_null() {
                    return Err(at("`stroke` must be an object".into()));
                }
                rec.strokes.push(RecordedStroke { settings: settings.clone(), samples: Vec::new() });
            } else {
                count += 1;
                if count > MAX_SAMPLES {
                    return Err(format!("The recording has more than {MAX_SAMPLES} samples"));
                }
                let s = PenSample::from_json(&v).map_err(at)?;
                if rec.strokes.is_empty() {
                    rec.strokes.push(RecordedStroke { settings: json!({}), samples: Vec::new() });
                }
                if let Some(stroke) = rec.strokes.last_mut() {
                    stroke.samples.push(s);
                }
            }
        }
        if count == 0 {
            return Err("The recording has no samples".into());
        }
        Ok(rec)
    }
}

/// Predicts samples after the last one, for a preview with low latency. The final stroke must
/// not contain predicted samples.
///
/// The function fits a parabola to the last 60 ms. Newer samples have more weight. It limits
/// the distance, because the acceleration of a short time interval has much noise.
pub fn predict(history: &[PenSample], horizon_ms: f32) -> Vec<PenSample> {
    let Some(last) = history.last() else { return Vec::new() };
    if !(horizon_ms > 0.0) {
        return Vec::new();
    }
    let horizon = (horizon_ms as f64).min(50.0);
    let recent: Vec<&PenSample> = history.iter().rev().take(24).filter(|s| last.time - s.time <= 60.0 && last.time >= s.time).collect();
    if recent.len() < 3 {
        return Vec::new();
    }
    // Weighted least squares with the basis 1, t, t^2, where t = 0 is the last sample.
    let mut m = [0.0f64; 5];
    let (mut bx, mut by) = ([0.0f64; 3], [0.0f64; 3]);
    for s in &recent {
        let t = s.time - last.time;
        let w = (t / 18.0).exp();
        let mut p = w;
        for (i, v) in m.iter_mut().enumerate() {
            *v += p;
            if i < 3 {
                bx[i] += p * (s.x - last.x) as f64;
                by[i] += p * (s.y - last.y) as f64;
            }
            p *= t;
        }
    }
    let Some(cx) = solve3(&m, &bx) else { return Vec::new() };
    let Some(cy) = solve3(&m, &by) else { return Vec::new() };
    let speed = cx[1].hypot(cy[1]);
    let limit = 1.25 * speed * horizon;
    let steps = (horizon / 4.0).ceil().max(1.0) as usize;
    (1..=steps)
        .map(|i| {
            let t = horizon * i as f64 / steps as f64;
            // Half of the measured acceleration has the smallest error for hand movement.
            let (mut dx, mut dy) = (cx[1] * t + 0.5 * cx[2] * t * t, cy[1] * t + 0.5 * cy[2] * t * t);
            let d = dx.hypot(dy);
            if d > limit && d > 0.0 {
                dx *= limit / d;
                dy *= limit / d;
            }
            PenSample { x: last.x + dx as f32, y: last.y + dy as f32, time: last.time + t, received: None, ..*last }
        })
        .collect()
}

/// Solves the normal equations of a parabola. `m` has the sums of the powers 0 to 4.
fn solve3(m: &[f64; 5], b: &[f64; 3]) -> Option<[f64; 3]> {
    let a = [[m[0], m[1], m[2]], [m[1], m[2], m[3]], [m[2], m[3], m[4]]];
    let det3 = |a: &[[f64; 3]; 3]| {
        a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
            + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0])
    };
    let d = det3(&a);
    if !d.is_finite() || d.abs() < 1e-9 * m[0] * m[2].max(1e-9) * m[4].max(1e-9) {
        return None;
    }
    let mut r = [0.0; 3];
    for (c, out) in r.iter_mut().enumerate() {
        let mut q = a;
        for (row, v) in q.iter_mut().zip(b) {
            row[c] = *v;
        }
        *out = det3(&q) / d;
    }
    r.iter().all(|v| v.is_finite()).then_some(r)
}

#[cfg(test)]
mod tests {
    use super::super::util::hash01;
    use super::*;

    fn close(a: f32, b: f32, tol: f32) {
        assert!((a - b).abs() <= tol, "{a} is not {b}");
    }

    #[test]
    fn tilt_and_angles_convert_in_both_directions() {
        // Known values: the pen leans to the right, down, left and up.
        for (tx, ty, az, alt) in [
            (0.0, 0.0, 0.0, 90.0),
            (30.0, 0.0, 0.0, 60.0),
            (0.0, 30.0, 90.0, 60.0),
            (-45.0, 0.0, 180.0, 45.0),
            (0.0, -60.0, 270.0, 30.0),
            (90.0, 0.0, 0.0, 0.0),
            (0.0, -90.0, 270.0, 0.0),
        ] {
            let (a, h) = tilt_to_angles(tx, ty);
            close(a, az, 1e-3);
            close(h, alt, 1e-3);
            let (x, y) = angles_to_tilt(az, alt);
            close(x, tx, 1e-3);
            close(y, ty, 1e-3);
        }
        // tan(alt) = 1 / sqrt(tan(45)^2 + tan(45)^2)
        let (a, h) = tilt_to_angles(45.0, 45.0);
        close(a, 45.0, 1e-3);
        close(h, 35.2644, 1e-3);
        for i in 0..2000 {
            let (az, alt) = (359.9 * hash01(1, i, 0), 5.0 + 84.0 * hash01(1, i, 1));
            let (x, y) = angles_to_tilt(az, alt);
            assert!(x.abs() <= 90.0 && y.abs() <= 90.0);
            let (a, h) = tilt_to_angles(x, y);
            close(h, alt, 0.01);
            let d = (a - az).rem_euclid(360.0);
            assert!(d.min(360.0 - d) < 0.05, "{az} {alt}: {a}");
        }
    }

    #[test]
    fn samples_accept_short_and_long_forms_and_reject_mistakes() {
        assert_eq!(PenSample::from_json(&json!([1, 2])).unwrap(), PenSample::at(1.0, 2.0));
        assert_eq!(PenSample::from_json(&json!([1, 2, 0.5, 8])).unwrap(), PenSample::pen(1.0, 2.0, 0.5, 8.0));
        let s = PenSample::from_json(&json!({"x": 3, "y": 4, "tiltX": 10, "twist": 400, "pointer": "mouse"})).unwrap();
        assert_eq!((s.tilt_x, s.twist, s.pointer), (Some(10.0), Some(40.0), PointerType::Mouse));
        for bad in [json!([1]), json!(["a", 2]), json!({"x": 1}), json!([1, 2, 3]), json!(5), json!({"x": 1, "y": 2, "presure": 1}), json!([1e30, 0])]
        {
            assert!(PenSample::from_json(&bad).is_err(), "{bad}");
        }
        let nan = PenSample { pressure: Some(f32::NAN), time: f64::INFINITY, ..PenSample::at(1.0, 1.0) };
        let s = nan.sanitized().unwrap();
        assert_eq!((s.pressure, s.time), (None, 0.0));
        assert!(PenSample::at(f32::NAN, 0.0).sanitized().is_none());
    }

    #[test]
    fn statistics_find_the_rate_the_noise_and_the_latency() {
        let n = 1000;
        let sigma = 0.35;
        let s: Vec<PenSample> = (0..n)
            .map(|i| {
                let t = i as f64 * 5.0;
                let gauss = |c: u32| (0..12).map(|k| hash01(9, i, c + k)).sum::<f32>() - 6.0;
                let a = i as f32 * 0.02;
                PenSample {
                    received: Some(t + 7.0 + (i % 2) as f64 * 2.0),
                    tangential_pressure: None,
                    ..PenSample::pen(
                        300.0 + 200.0 * a.cos() + sigma * gauss(0),
                        300.0 + 200.0 * a.sin() + sigma * gauss(20),
                        0.2 + 0.6 * (i % 64) as f32 / 63.0,
                        t,
                    )
                }
            })
            .collect();
        let st = statistics(&s);
        assert_eq!(st.samples, 1000);
        assert!((st.sample_rate_hz - 200.0).abs() < 1e-6 && st.interval_jitter_ms < 1e-9);
        assert_eq!((st.pressure_min, st.pressure_levels), (Some(0.2), 64));
        assert!((st.latency_mean_ms.unwrap() - 8.0).abs() < 1e-9 && st.latency_max_ms == Some(9.0));
        let j = st.position_jitter_px.unwrap();
        assert!((j - sigma as f64).abs() < 0.03, "{j}");
        assert!(!st.has_tilt && !st.has_wheel);
        assert_eq!(statistics(&[]), PenStats::default());
        assert_eq!(statistics(&s[..1]).samples, 1);
    }

    #[test]
    fn a_recording_survives_json_lines() {
        let rec = Recording {
            width: 640,
            height: 480,
            strokes: vec![
                RecordedStroke {
                    settings: json!({"brush": "Tusche ☂", "seed": 4}),
                    samples: vec![
                        PenSample::pen(1.5, 2.25, 0.123, 0.0),
                        PenSample { tilt_x: Some(12.5), eraser: true, buttons: 3, ..PenSample::pen(4.0, 5.0, 1.0, 8.125) },
                    ],
                },
                RecordedStroke { settings: json!({}), samples: vec![PenSample::mouse(7.0, 8.0, 20.0)] },
            ],
        };
        let text = rec.to_json_lines();
        assert_eq!(text.lines().count(), 6);
        assert_eq!(Recording::from_json_lines(&text).unwrap(), rec);
        // Only samples, without a header.
        let plain = Recording::from_json_lines("[1,2]\n\n[3,4,0.5]\n").unwrap();
        assert_eq!((plain.strokes.len(), plain.strokes[0].samples.len()), (1, 2));
        for bad in ["", "{\"rattlecraftPen\":9}\n[1,2]", "[1,2]\n{oops", "{\"stroke\":5}\n[1,2]", "{\"rattlecraftPen\":1}"] {
            assert!(Recording::from_json_lines(bad).is_err(), "{bad}");
        }
        assert!(Recording::from_json_lines("[1,2]\n[1]").unwrap_err().contains("Line 2"));
        for i in 0..text.len() {
            if text.is_char_boundary(i) {
                let _ = Recording::from_json_lines(&text[..i]);
            }
        }
    }

    #[test]
    fn the_prediction_is_exact_for_straight_movement_and_better_than_nothing_on_a_curve() {
        let line: Vec<PenSample> = (0..12).map(|i| PenSample::pen(10.0 + 3.0 * i as f32, 20.0 - 2.0 * i as f32, 0.5, 5.0 * i as f64)).collect();
        let p = predict(&line, 20.0);
        let e = p.last().unwrap();
        close(e.x, 10.0 + 3.0 * 15.0, 0.05);
        close(e.y, 20.0 - 2.0 * 15.0, 0.05);
        // A circle with a radius of 60 px at 1200 px/s, measured 16 ms after the last sample.
        let at = |t: f64| {
            let a = t * 0.02;
            (200.0 + 60.0 * a.cos() as f32, 200.0 + 60.0 * a.sin() as f32)
        };
        let (mut err, mut lag) = (0.0f32, 0.0f32);
        for k in 12..80 {
            let h: Vec<PenSample> = (k - 12..k)
                .map(|i| {
                    let q = at(i as f64 * 5.0);
                    PenSample::pen(q.0, q.1, 0.5, i as f64 * 5.0)
                })
                .collect();
            let last = h.last().unwrap();
            let truth = at(last.time + 16.0);
            let q = *predict(&h, 16.0).last().unwrap();
            err += (q.x - truth.0).hypot(q.y - truth.1);
            lag += (last.x - truth.0).hypot(last.y - truth.1);
        }
        assert!(err < lag * 0.2, "error {err}, without prediction {lag}");
        assert!(predict(&line[..2], 16.0).is_empty() && predict(&[], 16.0).is_empty() && predict(&line, f32::NAN).is_empty());
        let still = vec![PenSample::pen(5.0, 5.0, 0.5, 1.0); 10];
        assert!(predict(&still, 16.0).iter().all(|s| s.x.is_finite()));
    }
}
