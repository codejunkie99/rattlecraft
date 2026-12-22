//! The brush of the retouch tools: a round tip with size, hardness, spacing, flow and pressure.
//!
//! [`DabEngine`] is the only connection between the tools and the brush. Another brush engine
//! can replace [`RoundBrush`]: it gets the pointer samples and gives [`Dab`]s back.

use serde_json::Value;

use crate::studio5::params::{ParamSpec, Params, Unit};

use super::canvas::Bounds;

/// The highest number of points in one command.
pub const MAX_POINTS: usize = 100_000;
/// The highest number of brush tip positions in one stroke.
pub const MAX_DABS: u64 = 2_000_000;
/// The largest distance of a point from the origin. It keeps all pixel positions in range.
pub const MAX_COORD: f64 = 100_000.0;

/// One pointer position in document coordinates. Pixel `(i, j)` covers `i..i+1` and `j..j+1`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub x: f64,
    pub y: f64,
    /// Pen pressure from 0 to 1.
    pub pressure: f32,
}

impl Sample {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y, pressure: 1.0 }
    }

    /// Checks a sample that comes from a caller.
    pub fn checked(self) -> Result<Self, String> {
        if !(self.x.abs() <= MAX_COORD && self.y.abs() <= MAX_COORD) {
            return Err(format!("A point must have finite coordinates between -{MAX_COORD} and {MAX_COORD}"));
        }
        if !(0.0..=1.0).contains(&self.pressure) {
            return Err("The pressure of a point must be between 0 and 1".into());
        }
        Ok(self)
    }
}

/// Reads one point: `[x, y]`, `[x, y, pressure]` or `{"x": x, "y": y, "pressure": p}`.
pub fn parse_point(v: &Value) -> Result<Sample, String> {
    let bad = || format!("A point must be [x, y], [x, y, pressure] or {{\"x\": x, \"y\": y}}, not {}", brief(v));
    let (x, y, p) = match v {
        Value::Array(a) if a.len() == 2 || a.len() == 3 => (Some(&a[0]), Some(&a[1]), a.get(2)),
        Value::Object(o) => (o.get("x"), o.get("y"), o.get("pressure")),
        _ => return Err(bad()),
    };
    let num = |v: Option<&Value>| v.and_then(Value::as_f64);
    let pressure = match p {
        None | Some(Value::Null) => 1.0,
        Some(p) => p.as_f64().ok_or_else(bad)? as f32,
    };
    Sample { x: num(x).ok_or_else(bad)?, y: num(y).ok_or_else(bad)?, pressure }.checked()
}

fn brief(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 60 { s.chars().take(60).chain("…".chars()).collect() } else { s }
}

/// Reads the list `key`.
pub fn parse_point_list(params: &Value, key: &str) -> Result<Option<Vec<Sample>>, String> {
    let Some(list) = Params(params).array(key)? else { return Ok(None) };
    if list.len() > MAX_POINTS {
        return Err(format!("`{key}` has {} points. The maximum is {MAX_POINTS}.", list.len()));
    }
    if list.is_empty() {
        return Err(format!("`{key}` is empty"));
    }
    list.iter().map(parse_point).collect::<Result<Vec<_>, _>>().map(Some)
}

/// Reads the points of a stroke from `points`, or one point from `x` and `y`.
pub fn parse_points(params: &Value) -> Result<Vec<Sample>, String> {
    if let Some(list) = parse_point_list(params, "points")? {
        return Ok(list);
    }
    let p = Params(params);
    if p.has("x") && p.has("y") {
        return Ok(vec![parse_point(params)?]);
    }
    Err("Missing `points`: give a list such as [[10, 10], [60, 40]], or `x` and `y`".into())
}

/// One position of the brush tip.
#[derive(Clone, Debug)]
pub struct Dab {
    pub x: f64,
    pub y: f64,
    pub radius: f32,
    pub pressure: f32,
    pub area: Bounds,
    /// The amount of paint for each pixel of `area`, from 0 to 1, row by row. It includes flow.
    pub cover: Vec<f32>,
}

/// A brush engine: pointer samples in, brush tip positions out.
pub trait DabEngine: Send {
    /// Handles the next pointer sample. Gives each new dab to `emit`. Dabs that do not touch
    /// `clip` can be left out. The result must depend only on the path, not on the number of
    /// samples on a straight part of it.
    fn feed(&mut self, sample: Sample, clip: Bounds, emit: &mut dyn FnMut(Dab) -> Result<(), String>) -> Result<(), String>;
}

/// What the pen pressure changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PressureUse {
    None,
    Size,
    Flow,
    SizeAndFlow,
}

pub const PRESSURE_NAMES: &[&str] = &["none", "size", "flow", "sizeAndFlow"];

/// The parameters of the round brush for the UI and for JSON.
pub const fn brush_specs(size: f32, hardness: f32, spacing: f32) -> [ParamSpec; 5] {
    [
        ParamSpec::float("size", "Size", Unit::Pixels, 1.0, 5000.0, size),
        ParamSpec::float("hardness", "Hardness", Unit::Percent, 0.0, 100.0, hardness),
        ParamSpec::float("spacing", "Spacing", Unit::Percent, 1.0, 1000.0, spacing),
        ParamSpec::float("flow", "Flow", Unit::Percent, 1.0, 100.0, 100.0),
        ParamSpec::choice("pressureControls", "Pen Pressure Controls", PRESSURE_NAMES, 1),
    ]
}

/// A round brush tip. The distance between two dabs depends on the diameter.
#[derive(Clone, Debug)]
pub struct RoundBrush {
    /// Diameter in pixels.
    pub size: f32,
    /// The part of the radius with full paint, from 0 to 1.
    pub hardness: f32,
    /// The distance between two dabs as a part of the diameter.
    pub spacing: f32,
    /// The amount of paint of one dab, from 0 to 1.
    pub flow: f32,
    pub pressure: PressureUse,
    /// The last sample, and the path length from there to the next dab.
    state: Option<(Sample, f64)>,
    count: u64,
}

impl RoundBrush {
    pub fn new(size: f32, hardness: f32, spacing: f32, flow: f32, pressure: PressureUse) -> Self {
        Self { size, hardness, spacing, flow, pressure, state: None, count: 0 }
    }

    /// Reads the parameters of [`brush_specs`].
    pub fn from_values(v: &crate::studio5::filters::registry::Values) -> Self {
        let pressure = [PressureUse::None, PressureUse::Size, PressureUse::Flow, PressureUse::SizeAndFlow][v.choice("pressureControls").min(3)];
        Self::new(v.float("size"), v.float("hardness") / 100.0, v.float("spacing") / 100.0, v.float("flow") / 100.0, pressure)
    }

    fn diameter(&self, pressure: f32) -> f32 {
        match self.pressure {
            PressureUse::Size | PressureUse::SizeAndFlow => self.size * pressure,
            _ => self.size,
        }
    }

    fn gap(&self, pressure: f32) -> f64 {
        (self.diameter(pressure) as f64 * self.spacing as f64).max(0.5)
    }

    fn dab(&mut self, s: Sample, clip: Bounds, emit: &mut dyn FnMut(Dab) -> Result<(), String>) -> Result<(), String> {
        self.count += 1;
        if self.count > MAX_DABS {
            return Err(format!("The stroke has more than {MAX_DABS} brush tip positions. Use a larger spacing or fewer points."));
        }
        let flow = match self.pressure {
            PressureUse::Flow | PressureUse::SizeAndFlow => self.flow * s.pressure,
            _ => self.flow,
        };
        let dab = round_tip(s, self.diameter(s.pressure) / 2.0, self.hardness, flow, clip);
        if dab.area.is_empty() { Ok(()) } else { emit(dab) }
    }
}

impl DabEngine for RoundBrush {
    fn feed(&mut self, s: Sample, clip: Bounds, emit: &mut dyn FnMut(Dab) -> Result<(), String>) -> Result<(), String> {
        let s = s.checked()?;
        let Some((last, next)) = self.state else {
            self.dab(s, clip, emit)?;
            self.state = Some((s, self.gap(s.pressure)));
            return Ok(());
        };
        let (dx, dy) = (s.x - last.x, s.y - last.y);
        let len = dx.hypot(dy);
        if len == 0.0 {
            self.state = Some((s, next));
            return Ok(());
        }
        let mut at = next;
        while at <= len + 1e-6 {
            let t = (at / len).min(1.0);
            let pressure = last.pressure + (s.pressure - last.pressure) * t as f32;
            self.dab(Sample { x: last.x + dx * t, y: last.y + dy * t, pressure }, clip, emit)?;
            at += self.gap(pressure);
        }
        self.state = Some((s, at - len));
        Ok(())
    }
}

/// The paint of a round tip at one position, limited to `clip`.
pub fn round_tip(s: Sample, radius: f32, hardness: f32, flow: f32, clip: Bounds) -> Dab {
    // A fixed grid of positions removes the rounding error of the path length, so that a
    // stroke gives the same pixels when the caller splits it.
    let (x, y) = ((s.x * 1024.0).round() / 1024.0, (s.y * 1024.0).round() / 1024.0);
    // A tip below one pixel covers only a part of the pixel.
    let (r, small) = if radius < 0.5 { (0.5, (radius * 2.0).powi(2)) } else { (radius, 1.0) };
    let reach = r as f64 + 0.5;
    let area = Bounds::new((x - reach).floor() as i32, (y - reach).floor() as i32, (x + reach).ceil() as i32, (y + reach).ceil() as i32);
    let area = area.intersect(clip);
    let mut cover = vec![0.0f32; area.area()];
    let w = area.w().max(1);
    let soft = 1.0 - hardness.clamp(0.0, 1.0);
    let edge = r * soft + 1.0;
    let strength = flow.clamp(0.0, 1.0) * small;
    for (j, row) in cover.chunks_exact_mut(w).enumerate() {
        let dy = (area.y0 as f64 + j as f64 + 0.5 - y) as f32;
        for (i, o) in row.iter_mut().enumerate() {
            let dx = (area.x0 as f64 + i as f64 + 0.5 - x) as f32;
            let u = ((r + 0.5 - (dx * dx + dy * dy).sqrt()) / edge).clamp(0.0, 1.0);
            // A soft tip follows a smooth curve. A hard tip keeps the linear edge of one pixel.
            let smooth = u * u * (3.0 - 2.0 * u);
            *o = (u + (smooth - u) * soft) * strength;
        }
    }
    Dab { x, y, radius: r, pressure: s.pressure, area, cover }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CLIP: Bounds = Bounds::new(-1000, -1000, 1000, 1000);

    fn run(brush: &mut RoundBrush, path: &[Sample]) -> Vec<Dab> {
        let mut out = Vec::new();
        for s in path {
            brush
                .feed(*s, CLIP, &mut |d| {
                    out.push(d);
                    Ok(())
                })
                .unwrap();
        }
        out
    }

    fn brush() -> RoundBrush {
        RoundBrush::new(20.0, 0.5, 0.25, 1.0, PressureUse::Size)
    }

    #[test]
    fn dabs_have_equal_distances_along_the_path() {
        let dabs = run(&mut brush(), &[Sample::new(0.0, 0.0), Sample::new(12.0, 0.0), Sample::new(12.0, 13.0)]);
        let at: Vec<(f64, f64)> = dabs.iter().map(|d| (d.x, d.y)).collect();
        assert_eq!(at, [(0.0, 0.0), (5.0, 0.0), (10.0, 0.0), (12.0, 3.0), (12.0, 8.0), (12.0, 13.0)]);
    }

    #[test]
    fn more_points_on_a_straight_line_give_the_same_dabs() {
        let (a, b) = (Sample { x: 3.3, y: -7.1, pressure: 0.2 }, Sample { x: 341.7, y: 122.9, pressure: 0.9 });
        let whole = run(&mut brush(), &[a, b]);
        let path: Vec<Sample> = (0..=97)
            .map(|i| {
                let t = i as f64 / 97.0;
                Sample { x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t, pressure: a.pressure + (b.pressure - a.pressure) * t as f32 }
            })
            .collect();
        let split = run(&mut brush(), &path);
        assert_eq!(whole.len(), split.len());
        assert!(whole.len() > 50);
        for (p, q) in whole.iter().zip(&split) {
            assert!((p.x - q.x).abs() < 0.01 && (p.y - q.y).abs() < 0.01 && (p.radius - q.radius).abs() < 1e-3);
        }
    }

    #[test]
    fn the_tip_has_full_paint_inside_and_none_outside() {
        let hard = round_tip(Sample::new(10.0, 10.0), 5.0, 1.0, 1.0, CLIP);
        let at = |d: &Dab, x: i32, y: i32| d.cover[(y - d.area.y0) as usize * d.area.w() + (x - d.area.x0) as usize];
        assert_eq!(at(&hard, 10, 10), 1.0);
        assert_eq!(at(&hard, 14, 10), at(&hard, 5, 10));
        assert_eq!(at(&hard, 4, 4), 0.0);
        let total: f32 = hard.cover.iter().sum();
        assert!((total - std::f32::consts::PI * 25.0).abs() < 1.0, "{total}");
        let soft = round_tip(Sample::new(10.5, 10.5), 5.0, 0.0, 0.5, CLIP);
        assert!((at(&soft, 10, 10) - 0.5).abs() < 0.01);
        assert!(at(&soft, 13, 10) < at(&soft, 12, 10));
    }

    #[test]
    fn a_tip_of_one_pixel_paints_one_pixel() {
        let d = round_tip(Sample::new(3.5, 4.5), 0.5, 1.0, 1.0, CLIP);
        assert_eq!(d.cover.iter().filter(|c| **c > 0.0).count(), 1);
        assert_eq!(d.cover.iter().sum::<f32>(), 1.0);
        let small = round_tip(Sample::new(3.5, 4.5), 0.25, 1.0, 1.0, CLIP);
        assert_eq!(small.cover.iter().sum::<f32>(), 0.25);
        assert!(round_tip(Sample::new(3.5, 4.5), 0.0, 1.0, 1.0, CLIP).cover.iter().all(|c| *c == 0.0));
    }

    #[test]
    fn points_have_several_forms_and_checks() {
        let p = parse_points(&json!({"points": [[1, 2], [3, 4, 0.5], {"x": 5, "y": 6}]})).unwrap();
        assert_eq!(p[1], Sample { x: 3.0, y: 4.0, pressure: 0.5 });
        assert_eq!(p[2], Sample::new(5.0, 6.0));
        assert_eq!(parse_points(&json!({"x": 5, "y": 6})).unwrap(), [Sample::new(5.0, 6.0)]);
        for bad in [
            json!({}),
            json!({"x": 1}),
            json!({"points": []}),
            json!({"points": [[1]]}),
            json!({"points": [[1, "a"]]}),
            json!({"points": [[1, 2, 3]]}),
            json!({"points": [[1e30, 2]]}),
            json!({"points": "ÄÖ"}),
            json!({"points": [["é".repeat(500), 2]]}),
        ] {
            assert!(parse_points(&bad).is_err(), "{bad}");
        }
        assert!(parse_points(&json!({})).unwrap_err().contains("`points`"));
        let mut b = brush();
        assert!(b.feed(Sample::new(f64::NAN, 0.0), CLIP, &mut |_| Ok(())).is_err());
    }

    #[test]
    fn a_stroke_has_a_limited_number_of_dabs() {
        let mut b = RoundBrush::new(1.0, 1.0, 0.01, 1.0, PressureUse::None);
        let mut result = Ok(());
        for i in 0..20 {
            let x = if i % 2 == 0 { -MAX_COORD } else { MAX_COORD };
            result = b.feed(Sample::new(x, 5000.0), CLIP, &mut |_| Ok(()));
            if result.is_err() {
                break;
            }
        }
        assert!(result.unwrap_err().contains("spacing"));
    }
}
