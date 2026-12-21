//! The count tool, the ruler tool, and the measurement log.

use std::f64::consts::PI;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::args::{choice, neat, number, opt_number, opt_rgb};
use super::geom::selection_bounds;
use crate::rt_core::color::luma_u8;
use crate::rt_core::raster::Mask8;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::compositor::composite_doc;
use crate::studio5::params::{ParamSpec, Params, Unit};

/// One mark of the count tool. Its number is its place in the group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mark {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CountGroup {
    pub name: String,
    pub color: [u8; 3],
    pub hidden: bool,
    pub marks: Vec<Mark>,
}

/// The line of the ruler tool. With `arm`, it is a protractor: two lines from `start`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RulerLine {
    pub start: (f64, f64),
    pub end: (f64, f64),
    pub arm: Option<(f64, f64)>,
}

impl RulerLine {
    pub fn map(&mut self, f: impl Fn(f64, f64) -> (f64, f64)) {
        self.start = f(self.start.0, self.start.1);
        self.end = f(self.end.0, self.end.1);
        self.arm = self.arm.map(|a| f(a.0, a.1));
    }

    /// The length of the line in pixels.
    pub fn length(&self) -> f64 {
        (self.end.0 - self.start.0).hypot(self.end.1 - self.start.1)
    }

    pub fn arm_length(&self) -> Option<f64> {
        self.arm.map(|a| (a.0 - self.start.0).hypot(a.1 - self.start.1))
    }

    /// The angle in degrees. For one line, it is the angle to the horizontal axis, from -180
    /// to 180, and up is positive. For a protractor, it is the angle between the two lines.
    pub fn angle(&self) -> f64 {
        let direction = |p: (f64, f64)| (-(p.1 - self.start.1)).atan2(p.0 - self.start.0).to_degrees();
        let first = direction(self.end);
        let Some(arm) = self.arm else {
            // The angle of a line to the left is 180, not -180.
            return if first == -180.0 { 180.0 } else { first + 0.0 };
        };
        let d = (direction(arm) - first).abs();
        if d > 180.0 { 360.0 - d } else { d }
    }
}

/// The relation between pixels and a real length.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MeasureScale {
    pub pixels: f64,
    pub length: f64,
    pub unit: String,
}

impl Default for MeasureScale {
    fn default() -> Self {
        Self { pixels: 1.0, length: 1.0, unit: "px".into() }
    }
}

impl MeasureScale {
    /// The real length of one pixel.
    pub fn factor(&self) -> f64 {
        let f = self.length / self.pixels;
        if f.is_finite() && f > 0.0 { f } else { 1.0 }
    }
}

/// One line of the measurement log. An empty value means "not measured".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Record {
    pub id: u32,
    pub label: String,
    /// The time in UTC.
    pub time: String,
    pub source: String,
    pub unit: String,
    /// The real length of one pixel.
    pub scale: f64,
    pub count: Option<u64>,
    pub length: Option<f64>,
    pub arm_length: Option<f64>,
    pub angle: Option<f64>,
    pub area: Option<f64>,
    pub perimeter: Option<f64>,
    pub circularity: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub gray_min: Option<f64>,
    pub gray_max: Option<f64>,
    pub gray_mean: Option<f64>,
    pub gray_median: Option<f64>,
    pub integrated_density: Option<f64>,
}

const MAX_MARKS: usize = 100_000;
const MAX_RECORDS: usize = 100_000;
const MAX_GROUPS: usize = 1000;
/// A pixel is in the selection when its value is at least one half.
const INSIDE: u8 = 128;

/// The perimeter in pixels of the selected area, with the edges of holes.
///
/// The function follows the border between the pixels. A border that is not horizontal or
/// vertical has many steps, so the sum of the steps is too long. The length here goes through
/// the middle of each step. A corner between two long sides stays a corner, so that a
/// rectangle has its exact perimeter.
pub fn perimeter(m: &Mask8) -> f64 {
    let Some(b) = mask_box(m) else { return 0.0 };
    let (x0, y0, w, h) = b;
    let inside =
        |x: i64, y: i64| x >= 0 && y >= 0 && x < w as i64 && y < h as i64 && m.data[(y0 + y as usize) * m.w as usize + x0 + x as usize] >= INSIDE;
    let mut seen = vec![false; w * h];
    let mut total = 0.0;
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            let i = y as usize * w + x as usize;
            if seen[i] || !inside(x, y) || inside(x, y - 1) {
                continue;
            }
            total += loop_length(&inside, &mut seen, w, (x, y));
        }
    }
    total
}

/// Follows one border, clockwise around the selected pixels, from the top side of a pixel.
fn loop_length(inside: &dyn Fn(i64, i64) -> bool, seen: &mut [bool], w: usize, start: (i64, i64)) -> f64 {
    // The directions are right, down, left, up.
    const STEP: [(i64, i64); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
    let (mut p, mut d) = (start, 0usize);
    // Each run has its start point, its direction and its length.
    let mut runs: Vec<((i64, i64), usize, i64)> = Vec::new();
    loop {
        if d == 0 {
            seen[p.1 as usize * w + p.0 as usize] = true;
        }
        match runs.last_mut() {
            Some(r) if r.1 == d => r.2 += 1,
            _ => runs.push((p, d, 1)),
        }
        p = (p.0 + STEP[d].0, p.1 + STEP[d].1);
        // The two pixels in front of the point `p`, on the left and on the right side.
        let (left, right) = match d {
            0 => ((p.0, p.1 - 1), (p.0, p.1)),
            1 => ((p.0, p.1), (p.0 - 1, p.1)),
            2 => ((p.0 - 1, p.1), (p.0 - 1, p.1 - 1)),
            _ => ((p.0 - 1, p.1 - 1), (p.0, p.1 - 1)),
        };
        if inside(left.0, left.1) {
            d = (d + 3) % 4;
        } else if !inside(right.0, right.1) {
            d = (d + 1) % 4;
        }
        if p == start && d == 0 {
            break;
        }
    }
    // The start can be in the middle of a run.
    if runs.len() > 1 && runs[0].1 == runs[runs.len() - 1].1 {
        let last = runs.pop().unwrap_or(((0, 0), 0, 0));
        runs[0] = (last.0, last.1, runs[0].2 + last.2);
    }
    let mut points: Vec<(f64, f64)> = Vec::with_capacity(runs.len() * 2);
    for (i, &(from, d, n)) in runs.iter().enumerate() {
        let before = runs[(i + runs.len() - 1) % runs.len()].2;
        if n >= 3 && before >= 3 {
            points.push((from.0 as f64, from.1 as f64));
        }
        let half = n as f64 / 2.0;
        points.push((from.0 as f64 + STEP[d].0 as f64 * half, from.1 as f64 + STEP[d].1 as f64 * half));
    }
    (0..points.len())
        .map(|i| {
            let (a, b) = (points[i], points[(i + 1) % points.len()]);
            (a.0 - b.0).hypot(a.1 - b.1)
        })
        .sum()
}

fn mask_box(m: &Mask8) -> Option<(usize, usize, usize, usize)> {
    let w = m.w as usize;
    let mut found: Option<(usize, usize, usize, usize)> = None;
    for (y, row) in m.data.chunks_exact(w.max(1)).enumerate() {
        let Some(first) = row.iter().position(|v| *v >= INSIDE) else { continue };
        let last = row.iter().rposition(|v| *v >= INSIDE).unwrap_or(first);
        found = Some(found.map_or((first, y, last, y), |f| (f.0.min(first), f.1, f.2.max(last), y)));
    }
    found.map(|(x0, y0, x1, y1)| (x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

/// 1 for a circle, and smaller for all other shapes.
pub fn circularity(area: f64, perimeter: f64) -> f64 {
    if perimeter <= 0.0 { 0.0 } else { (4.0 * PI * area / (perimeter * perimeter)).min(1.0) }
}

/// Measures the selection. The gray values are from the visible image on white.
fn measure_selection(session: &StudioSession) -> Result<Record, String> {
    let doc = &session.doc;
    if selection_bounds(doc).is_none() {
        return Err("There is no selection to measure".into());
    }
    let mask = &doc.selection;
    let Some((_, _, w, h)) = mask_box(mask) else {
        return Err("No pixel is selected by 50 % or more".into());
    };
    let image = composite_doc(session, doc);
    if (image.w, image.h) != (mask.w, mask.h) {
        return Err("The selection does not have the size of the document".into());
    }
    let mut histogram = [0u64; 256];
    for (px, m) in image.data.chunks_exact(4).zip(&mask.data) {
        if *m >= INSIDE {
            let a = px[3] as u32;
            let on_white = |c: u8| ((c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
            histogram[luma_u8(on_white(px[0]), on_white(px[1]), on_white(px[2])) as usize] += 1;
        }
    }
    let n: u64 = histogram.iter().sum();
    let sum: u64 = histogram.iter().enumerate().map(|(v, c)| v as u64 * c).sum();
    let value = |v: Option<usize>| v.map(|v| v as f64);
    // The median is the mean of the two middle values when the number of pixels is even.
    let nth = |k: u64| {
        let mut left = k;
        histogram.iter().position(|c| {
            let hit = left < *c;
            left = left.saturating_sub(*c);
            hit
        })
    };
    let median = nth((n - 1) / 2).zip(nth(n / 2)).map(|(a, b)| (a + b) as f64 / 2.0);
    let f = session.v5.layout.content.measure_scale.factor();
    let border = perimeter(mask);
    Ok(Record {
        source: "Selection".into(),
        count: Some(1),
        area: Some(n as f64 * f * f),
        perimeter: Some(border * f),
        circularity: Some(circularity(n as f64, border)),
        width: Some(w as f64 * f),
        height: Some(h as f64 * f),
        gray_min: value(histogram.iter().position(|c| *c > 0)),
        gray_max: value(histogram.iter().rposition(|c| *c > 0)),
        gray_mean: Some(sum as f64 / n as f64),
        gray_median: median,
        integrated_density: Some(sum as f64),
        ..Record::default()
    })
}

fn measure_ruler(session: &StudioSession) -> Result<Record, String> {
    let layout = &session.v5.layout;
    let r = layout.content.ruler.ok_or("There is no ruler line to measure")?;
    let f = layout.content.measure_scale.factor();
    Ok(Record {
        source: "Ruler".into(),
        length: Some(r.length() * f),
        arm_length: r.arm_length().map(|l| l * f),
        angle: Some(r.angle()),
        width: Some((r.end.0 - r.start.0).abs() * f),
        height: Some((r.end.1 - r.start.1).abs() * f),
        ..Record::default()
    })
}

fn measure_count(session: &StudioSession) -> Result<Record, String> {
    let content = &session.v5.layout.content;
    let g = content.counts.get(content.active_count).ok_or("There is no count to measure")?;
    Ok(Record { source: "Count".into(), label: g.name.clone(), count: Some(g.marks.len() as u64), ..Record::default() })
}

const SOURCES: &[&str] = &["auto", "selection", "ruler", "count"];

fn measure(session: &StudioSession, p: Params) -> Result<Record, String> {
    let layout = &session.v5.layout;
    let mut r = match choice(p, "source", SOURCES, 0)? {
        1 => measure_selection(session)?,
        2 => measure_ruler(session)?,
        3 => measure_count(session)?,
        _ if selection_bounds(&session.doc).is_some() => measure_selection(session)?,
        _ if layout.content.ruler.is_some() => measure_ruler(session)?,
        _ if !layout.content.counts.is_empty() => measure_count(session)?,
        _ => return Err("There is nothing to measure. Make a selection, a ruler line or a count first.".into()),
    };
    r.unit = layout.content.measure_scale.unit.clone();
    r.scale = layout.content.measure_scale.factor();
    if let Some(label) = p.str("label")?.map(str::trim).filter(|l| !l.is_empty()) {
        r.label = label.to_string();
    }
    Ok(r)
}

/// The date and time in UTC for a number of seconds after the start of 1970.
fn utc(seconds: u64) -> String {
    let (days, rest) = ((seconds / 86_400) as i64, seconds % 86_400);
    // The calendar repeats after 400 years, which have 146,097 days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let m = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest / 60 % 60, rest % 60)
}

/// One field of a CSV file by RFC 4180.
pub fn csv_field(s: &str) -> String {
    let special = s.contains([',', '"', '\r', '\n', ';', '\t']) || s.starts_with(' ') || s.ends_with(' ');
    if special { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

const COLUMNS: [&str; 20] = [
    "Record",
    "Label",
    "Time",
    "Source",
    "Unit",
    "Scale",
    "Count",
    "Length",
    "Length 2",
    "Angle",
    "Area",
    "Perimeter",
    "Circularity",
    "Width",
    "Height",
    "Gray Min",
    "Gray Max",
    "Gray Mean",
    "Gray Median",
    "Integrated Density",
];

/// The measurement log as a CSV file with a header, commas and CRLF line ends.
pub fn log_csv(log: &[Record]) -> String {
    let mut out = COLUMNS.join(",");
    out.push_str("\r\n");
    let n = |v: Option<f64>| v.filter(|v| v.is_finite()).map(|v| neat(v).to_string()).unwrap_or_default();
    for r in log {
        let fields = [
            r.id.to_string(),
            csv_field(&r.label),
            csv_field(&r.time),
            csv_field(&r.source),
            csv_field(&r.unit),
            r.scale.to_string(),
            r.count.map(|c| c.to_string()).unwrap_or_default(),
            n(r.length),
            n(r.arm_length),
            n(r.angle),
            n(r.area),
            n(r.perimeter),
            n(r.circularity),
            n(r.width),
            n(r.height),
            n(r.gray_min),
            n(r.gray_max),
            n(r.gray_mean),
            n(r.gray_median),
            n(r.integrated_density),
        ];
        out.push_str(&fields.join(","));
        out.push_str("\r\n");
    }
    out
}

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "image.analysis.countAdd",
        label: "Add Count Marks…",
        menu: "Image",
        shortcut: None,
        description: "Add numbered marks to a count group",
    },
    CommandSpec {
        id: "image.analysis.countMove",
        label: "Move Count Mark…",
        menu: "Image",
        shortcut: None,
        description: "Move one mark of a count group",
    },
    CommandSpec {
        id: "image.analysis.countRemove",
        label: "Remove Count Mark",
        menu: "Image",
        shortcut: None,
        description: "Remove one mark. The marks after it get new numbers.",
    },
    CommandSpec {
        id: "image.analysis.countClear",
        label: "Clear Count",
        menu: "Image",
        shortcut: None,
        description: "Remove all marks of one group, or all groups",
    },
    CommandSpec {
        id: "image.analysis.countGroup",
        label: "Count Group…",
        menu: "Image",
        shortcut: None,
        description: "Add a count group, or change its name, color and visibility",
    },
    CommandSpec {
        id: "image.analysis.countList",
        label: "List Counts",
        menu: "Image",
        shortcut: None,
        description: "Show all count groups with their marks",
    },
    CommandSpec {
        id: "image.analysis.ruler",
        label: "Ruler Line…",
        menu: "Image",
        shortcut: None,
        description: "Measure a line, or the angle between two lines with a third point. No parameters show the present line.",
    },
    CommandSpec { id: "image.analysis.clearRuler", label: "Clear Ruler Line", menu: "Image", shortcut: None, description: "Remove the ruler line" },
    CommandSpec {
        id: "image.analysis.scale",
        label: "Set Measurement Scale…",
        menu: "Image",
        shortcut: None,
        description: "Set how many pixels a real length has",
    },
    CommandSpec {
        id: "image.analysis.measure",
        label: "Measure",
        menu: "Image",
        shortcut: None,
        description: "Measure the selection, the ruler line or the count, without the log",
    },
    CommandSpec {
        id: "image.analysis.record",
        label: "Record Measurements",
        menu: "Image",
        shortcut: None,
        description: "Measure and add the result to the measurement log",
    },
    CommandSpec { id: "image.analysis.log", label: "Measurement Log", menu: "Image", shortcut: None, description: "Show the measurement log" },
    CommandSpec {
        id: "image.analysis.clearLog",
        label: "Clear Measurement Log",
        menu: "Image",
        shortcut: None,
        description: "Delete one record, or all records",
    },
    CommandSpec {
        id: "image.analysis.exportCsv",
        label: "Export Measurements…",
        menu: "Image",
        shortcut: None,
        description: "Write the measurement log to a CSV file",
    },
];

const GROUP: ParamSpec = ParamSpec::int("group", "Count group (0 = active group)", Unit::None, 0, MAX_GROUPS as i32, 0);
const SOURCE: ParamSpec = ParamSpec::choice("source", "Source", SOURCES, 0);
const LABEL: ParamSpec = ParamSpec::text("label", "Label", "");

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "image.analysis.countAdd" => {
            static P: [ParamSpec; 3] = [
                ParamSpec::float("x", "X (0 = left edge)", Unit::Pixels, -1e6, 1e6, 0.0),
                ParamSpec::float("y", "Y (0 = top edge)", Unit::Pixels, -1e6, 1e6, 0.0),
                GROUP,
            ];
            &P
        }
        "image.analysis.countMove" => {
            static P: [ParamSpec; 4] = [
                GROUP,
                ParamSpec::int("mark", "Number of the mark", Unit::None, 1, MAX_MARKS as i32, 1),
                ParamSpec::float("x", "X", Unit::Pixels, -1e6, 1e6, 0.0),
                ParamSpec::float("y", "Y", Unit::Pixels, -1e6, 1e6, 0.0),
            ];
            &P
        }
        "image.analysis.countRemove" => {
            static P: [ParamSpec; 2] = [GROUP, ParamSpec::int("mark", "Number of the mark (0 = last)", Unit::None, 0, MAX_MARKS as i32, 0)];
            &P
        }
        "image.analysis.countClear" => {
            static P: [ParamSpec; 2] = [GROUP, ParamSpec::bool("all", "Remove all groups", false)];
            &P
        }
        "image.analysis.countGroup" => {
            static P: [ParamSpec; 5] = [
                ParamSpec::int("group", "Count group (0 = new group)", Unit::None, 0, MAX_GROUPS as i32, 0),
                ParamSpec::text("name", "Name", ""),
                ParamSpec::color("color", "Color", [0, 255, 255]),
                ParamSpec::bool("hidden", "Hidden", false),
                ParamSpec::bool("delete", "Delete the group", false),
            ];
            &P
        }
        "image.analysis.ruler" => {
            static P: [ParamSpec; 6] = [
                ParamSpec::float("x1", "X of the start", Unit::Pixels, -1e6, 1e6, 0.0),
                ParamSpec::float("y1", "Y of the start", Unit::Pixels, -1e6, 1e6, 0.0),
                ParamSpec::float("x2", "X of the end", Unit::Pixels, -1e6, 1e6, 100.0),
                ParamSpec::float("y2", "Y of the end", Unit::Pixels, -1e6, 1e6, 0.0),
                ParamSpec::text("x3", "X of the second line (empty = none)", ""),
                ParamSpec::text("y3", "Y of the second line (empty = none)", ""),
            ];
            &P
        }
        "image.analysis.scale" => {
            static P: [ParamSpec; 3] = [
                ParamSpec::float("pixels", "Length in pixels", Unit::Pixels, 0.001, 1e6, 1.0),
                ParamSpec::float("length", "Real length", Unit::None, 0.000_001, 1e9, 1.0),
                ParamSpec::text("unit", "Unit", "px"),
            ];
            &P
        }
        "image.analysis.measure" | "image.analysis.record" => {
            static P: [ParamSpec; 2] = [SOURCE, LABEL];
            &P
        }
        "image.analysis.clearLog" => {
            static P: [ParamSpec; 1] = [ParamSpec::int("id", "Record (0 = all)", Unit::None, 0, i32::MAX, 0)];
            &P
        }
        "image.analysis.exportCsv" => {
            static P: [ParamSpec; 1] = [ParamSpec::file("path", "File", &["csv"], true)];
            &P
        }
        _ => &[],
    }
}

pub fn run(session: &mut StudioSession, id: &str, p: Params) -> Option<Result<Value, String>> {
    Some(match id {
        "image.analysis.countAdd" => count_add(session, p),
        "image.analysis.countMove" => count_move(session, p),
        "image.analysis.countRemove" => count_remove(session, p),
        "image.analysis.countClear" => count_clear(session, p),
        "image.analysis.countGroup" => count_group(session, p),
        "image.analysis.countList" => Ok(count_json(session)),
        "image.analysis.ruler" => ruler(session, p),
        "image.analysis.clearRuler" => {
            let had = session.v5.layout.content.ruler.is_some();
            if had {
                session.push_history("Clear Ruler Line");
                session.v5.layout.content.ruler = None;
            }
            Ok(json!({"ok": true, "removed": had}))
        }
        "image.analysis.scale" => scale(session, p),
        "image.analysis.measure" => measure(session, p).map(|r| json!({"ok": true, "measurement": r})),
        "image.analysis.record" => record(session, p),
        "image.analysis.log" => {
            let log = &session.v5.layout.content.log;
            Ok(json!({"ok": true, "count": log.len(), "records": log}))
        }
        "image.analysis.clearLog" => clear_log(session, p),
        "image.analysis.exportCsv" => export_csv(session, p),
        _ => return None,
    })
}

/// The index of the group in the parameters. 0 or no value is the active group.
fn group_index(session: &StudioSession, p: Params) -> Result<usize, String> {
    let content = &session.v5.layout.content;
    let n = content.counts.len();
    match p.u32("group", 0, 0..=MAX_GROUPS as u32)? as usize {
        0 if n == 0 => Err("There is no count group".into()),
        0 => Ok(content.active_count.min(n - 1)),
        g if g <= n => Ok(g - 1),
        g => Err(format!("There is no count group with the number {g}. The document has {n}.")),
    }
}

fn count_json(session: &StudioSession) -> Value {
    let content = &session.v5.layout.content;
    let groups: Vec<Value> = content
        .counts
        .iter()
        .enumerate()
        .map(|(i, g)| {
            json!({"group": i + 1, "name": g.name, "color": g.color, "hidden": g.hidden, "count": g.marks.len(),
                "active": i == content.active_count, "marks": g.marks})
        })
        .collect();
    let total: usize = content.counts.iter().map(|g| g.marks.len()).sum();
    json!({"ok": true, "total": total, "groups": groups})
}

const GROUP_COLORS: [[u8; 3]; 6] = [[0, 255, 255], [255, 80, 80], [80, 220, 80], [255, 200, 0], [200, 120, 255], [255, 130, 0]];

fn new_group(session: &mut StudioSession, name: Option<String>, color: Option<[u8; 3]>) {
    let content = &mut session.v5.layout.content;
    let n = content.counts.len();
    content.counts.push(CountGroup {
        name: name.unwrap_or_else(|| format!("Count Group {}", n + 1)),
        color: color.unwrap_or(GROUP_COLORS[n % GROUP_COLORS.len()]),
        ..CountGroup::default()
    });
    content.active_count = n;
}

fn point(v: &Value) -> Option<Mark> {
    let get = |i: usize, key: &str| v.get(i).or_else(|| v.get(key)).and_then(Value::as_f64).filter(|v| v.abs() <= 1e6);
    Some(Mark { x: get(0, "x")?, y: get(1, "y")? })
}

fn count_add(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let marks: Vec<Mark> = match p.array("points")? {
        Some(list) => list
            .iter()
            .map(|v| point(v).ok_or("`points` must be a list of [x, y] with numbers from -1000000 to 1000000"))
            .collect::<Result<_, _>>()?,
        None => {
            let x = opt_number(p, "x", -1e6..=1e6)?.ok_or("Missing `x`")?;
            let y = opt_number(p, "y", -1e6..=1e6)?.ok_or("Missing `y`")?;
            vec![Mark { x, y }]
        }
    };
    if marks.is_empty() {
        return Err("`points` has no point".into());
    }
    let group = if session.v5.layout.content.counts.is_empty() && p.u32("group", 0, 0..=MAX_GROUPS as u32)? == 0 {
        None
    } else {
        Some(group_index(session, p)?)
    };
    let old = group.map_or(0, |g| session.v5.layout.content.counts[g].marks.len());
    if old + marks.len() > MAX_MARKS {
        return Err(format!("A count group can have at most {MAX_MARKS} marks"));
    }
    session.push_history("Count");
    if group.is_none() {
        new_group(session, None, None);
    }
    let added = marks.len();
    let content = &mut session.v5.layout.content;
    let g = group.unwrap_or(0);
    content.active_count = g;
    content.counts[g].marks.extend(marks);
    Ok(json!({"ok": true, "group": g + 1, "name": content.counts[g].name, "added": added, "count": old + added}))
}

fn mark_index(session: &StudioSession, p: Params, g: usize, last: bool) -> Result<usize, String> {
    let n = session.v5.layout.content.counts[g].marks.len();
    match p.u32("mark", 0, 0..=MAX_MARKS as u32)? as usize {
        0 if last && n > 0 => Ok(n - 1),
        0 if last => Err("The count group has no mark".into()),
        0 => Err("Missing `mark`: the number of the mark".into()),
        m if m <= n => Ok(m - 1),
        m => Err(format!("The count group has no mark with the number {m}. It has {n}.")),
    }
}

fn count_move(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let g = group_index(session, p)?;
    let i = mark_index(session, p, g, false)?;
    let old = session.v5.layout.content.counts[g].marks[i];
    let new = Mark { x: number(p, "x", old.x, -1e6..=1e6)?, y: number(p, "y", old.y, -1e6..=1e6)? };
    if new != old {
        session.push_history("Move Count Mark");
        session.v5.layout.content.counts[g].marks[i] = new;
    }
    Ok(json!({"ok": true, "group": g + 1, "mark": i + 1, "x": new.x, "y": new.y}))
}

fn count_remove(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let g = group_index(session, p)?;
    let i = mark_index(session, p, g, true)?;
    session.push_history("Remove Count Mark");
    let marks = &mut session.v5.layout.content.counts[g].marks;
    marks.remove(i);
    Ok(json!({"ok": true, "group": g + 1, "removed": i + 1, "count": marks.len()}))
}

fn count_clear(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let all = p.bool("all", false)?;
    let removed = if all {
        let n: usize = session.v5.layout.content.counts.iter().map(|g| g.marks.len()).sum();
        if !session.v5.layout.content.counts.is_empty() {
            session.push_history("Clear Count");
            session.v5.layout.content.counts.clear();
            session.v5.layout.content.active_count = 0;
        }
        n
    } else {
        let g = group_index(session, p)?;
        let n = session.v5.layout.content.counts[g].marks.len();
        if n > 0 {
            session.push_history("Clear Count");
            session.v5.layout.content.counts[g].marks.clear();
        }
        n
    };
    Ok(json!({"ok": true, "removed": removed, "groups": session.v5.layout.content.counts.len()}))
}

fn count_group(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let name = p.str("name")?.map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
    if name.as_ref().is_some_and(|n| n.chars().count() > 255) {
        return Err("`name` must have at most 255 characters".into());
    }
    let color = opt_rgb(p, "color")?;
    let n = session.v5.layout.content.counts.len();
    let hidden = p.bool("hidden", false)?;
    let delete = p.bool("delete", false)?;
    let asked = p.u32("group", 0, 0..=MAX_GROUPS as u32)? as usize;
    if asked > n || (delete && asked == 0) {
        return Err(format!("There is no count group with the number {asked}. The document has {n}."));
    }
    if asked == 0 && n >= MAX_GROUPS {
        return Err(format!("A document can have at most {MAX_GROUPS} count groups"));
    }
    session.push_history("Count Group");
    if asked == 0 {
        new_group(session, name, color);
        session.v5.layout.content.counts[n].hidden = hidden;
    } else {
        let content = &mut session.v5.layout.content;
        if delete {
            content.counts.remove(asked - 1);
            content.active_count = content.active_count.min(content.counts.len().saturating_sub(1));
        } else {
            let g = &mut content.counts[asked - 1];
            g.name = name.unwrap_or_else(|| g.name.clone());
            g.color = color.unwrap_or(g.color);
            g.hidden = if p.has("hidden") { hidden } else { g.hidden };
            content.active_count = asked - 1;
        }
    }
    Ok(count_json(session))
}

fn ruler(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let keys = ["x1", "y1", "x2", "y2", "x3", "y3"];
    if keys.iter().any(|k| p.has(k)) {
        let mut v = [None; 6];
        for (slot, key) in v.iter_mut().zip(keys) {
            // An empty text means "no value" for the optional second line.
            let empty = p.str(key).ok().flatten().is_some_and(|s| s.trim().is_empty());
            *slot = if empty { None } else { opt_number(p, key, -1e6..=1e6)? };
        }
        let [Some(x1), Some(y1), Some(x2), Some(y2), x3, y3] = v else {
            return Err("A ruler line needs `x1`, `y1`, `x2` and `y2`".into());
        };
        let arm = match (x3, y3) {
            (Some(x), Some(y)) => Some((x, y)),
            (None, None) => None,
            _ => return Err("Use `x3` and `y3` together".into()),
        };
        let line = RulerLine { start: (x1, y1), end: (x2, y2), arm };
        if session.v5.layout.content.ruler != Some(line) {
            session.push_history("Ruler Line");
            session.v5.layout.content.ruler = Some(line);
        }
    }
    let r = session.v5.layout.content.ruler.ok_or("There is no ruler line. Use `x1`, `y1`, `x2` and `y2`.")?;
    let s = &session.v5.layout.content.measure_scale;
    let f = s.factor();
    Ok(json!({
        "ok": true, "x": r.start.0, "y": r.start.1, "width": neat((r.end.0 - r.start.0) * f),
        "height": neat((r.end.1 - r.start.1) * f), "angle": neat(r.angle()), "length": neat(r.length() * f),
        "length2": r.arm_length().map(|l| neat(l * f)), "pixels": neat(r.length()), "unit": s.unit,
        "protractor": r.arm.is_some(),
    }))
}

fn scale(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let old = session.v5.layout.content.measure_scale.clone();
    let unit = match p.str("unit")?.map(str::trim) {
        Some(u) if u.is_empty() || u.chars().count() > 32 => return Err("`unit` must have 1 to 32 characters".into()),
        Some(u) => u.to_string(),
        None => old.unit,
    };
    let new = MeasureScale { pixels: number(p, "pixels", old.pixels, 0.001..=1e6)?, length: number(p, "length", old.length, 1e-6..=1e9)?, unit };
    if new != session.v5.layout.content.measure_scale {
        session.push_history("Measurement Scale");
        session.v5.layout.content.measure_scale = new.clone();
    }
    Ok(json!({"ok": true, "pixels": new.pixels, "length": new.length, "unit": new.unit, "unitsPerPixel": new.factor()}))
}

fn record(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    if session.v5.layout.content.log.len() >= MAX_RECORDS {
        return Err(format!("The measurement log can have at most {MAX_RECORDS} records"));
    }
    let mut r = measure(session, p)?;
    session.push_history("Record Measurements");
    let log = &mut session.v5.layout.content.log;
    r.id = log.iter().map(|r| r.id).max().unwrap_or(0).saturating_add(1);
    r.time = utc(crate::studio5::clock::unix_seconds());
    if r.label.is_empty() {
        r.label = format!("Measurement {}", r.id);
    }
    log.push(r.clone());
    let count = log.len();
    Ok(json!({"ok": true, "record": r, "count": count}))
}

fn clear_log(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let id = p.u32("id", 0, 0..=i32::MAX as u32)?;
    let log = &session.v5.layout.content.log;
    let before = log.len();
    if id != 0 && !log.iter().any(|r| r.id == id) {
        return Err(format!("The measurement log has no record {id}"));
    }
    if before > 0 {
        session.push_history("Clear Measurement Log");
    }
    let log = &mut session.v5.layout.content.log;
    log.retain(|r| id != 0 && r.id != id);
    let count = log.len();
    Ok(json!({"ok": true, "removed": before - count, "count": count}))
}

fn export_csv(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let log = &session.v5.layout.content.log;
    if log.is_empty() {
        return Err("The measurement log is empty. Record a measurement first.".into());
    }
    let path = match p.str("path")?.map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => std::path::PathBuf::from(p),
        None => session.io.default_output("measurements.csv"),
    };
    let text = log_csv(log);
    let records = log.len();
    let written = session.io.write(&path, text.as_bytes())?;
    Ok(json!({"ok": true, "path": written.display().to_string(), "records": records, "bytes": text.len()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;
    use crate::rt_core::doc::Layer;
    use crate::studio5::layout::geom::IRect;
    use crate::studio5::layout::testkit::*;

    fn disc(size: u32, r: f64) -> Mask8 {
        let mut m = Mask8::new(size, size, 0);
        let c = size as f64 / 2.0;
        for y in 0..size {
            for x in 0..size {
                if (x as f64 + 0.5 - c).hypot(y as f64 + 0.5 - c) <= r {
                    m.data[(y * size + x) as usize] = 255;
                }
            }
        }
        m
    }

    #[test]
    fn the_perimeter_of_rectangles_is_exact_and_circles_are_near() {
        for (w, h) in [(3, 3), (10, 4), (37, 21), (40, 40)] {
            let m = rect_mask(40, 40, IRect::new(0, 0, w, h));
            assert_eq!(perimeter(&m), 2.0 * (w + h) as f64, "{w} x {h}");
        }
        for r in [10.0, 25.0, 60.0, 200.0] {
            let m = disc(2 * r as u32 + 6, r);
            let p = perimeter(&m);
            assert!((p / (2.0 * PI * r) - 1.0).abs() < 0.015, "r = {r}: {p}");
            let area = m.data.iter().filter(|v| **v > 0).count() as f64;
            assert!(circularity(area, p) > 0.97, "{}", circularity(area, p));
        }
        // A square has the circularity pi / 4.
        assert!((circularity(1600.0, 160.0) - PI / 4.0).abs() < 1e-12);
        // A hole has an edge too: 2 (20 + 20) + 2 (6 + 8).
        let mut m = rect_mask(40, 40, IRect::new(5, 5, 20, 20));
        for y in 10..18 {
            for x in 10..16 {
                m.data[y * 40 + x] = 0;
            }
        }
        assert_eq!(perimeter(&m), 80.0 + 28.0);
        assert_eq!(perimeter(&Mask8::new(5, 5, 0)), 0.0);
        assert!(perimeter(&rect_mask(5, 5, IRect::new(2, 2, 1, 1))) > 2.0);
        // Two pixels that touch at a corner are one border.
        let mut m = Mask8::new(4, 4, 0);
        (m.data[0], m.data[5]) = (255, 255);
        assert!(perimeter(&m).is_finite());
    }

    #[test]
    fn the_selection_has_known_gray_values() {
        let mut s = session(20, 10);
        // The left half is 100, the right half is 201.
        for (x, v) in [(0, 100u8), (10, 201)] {
            let mut l = Layer::new_raster(0, b"g", 10, 10, Rgba8::new(v, v, v, 255));
            l.offset_x = x;
            add_layer(&mut s, l, 0);
        }
        assert!(run_err(&mut s, "image.analysis.measure", json!({})).contains("nothing to measure"));
        assert!(run_err(&mut s, "image.analysis.measure", json!({"source": "selection"})).contains("no selection"));
        s.doc.has_selection = true;
        s.doc.selection = rect_mask(20, 10, IRect::new(6, 2, 8, 5));
        let r = run_ok(&mut s, "image.analysis.measure", json!({}))["measurement"].clone();
        for (key, v) in [
            ("area", 40.0),
            ("perimeter", 26.0),
            ("width", 8.0),
            ("height", 5.0),
            ("grayMin", 100.0),
            ("grayMax", 201.0),
            ("grayMean", 150.5),
            ("grayMedian", 150.5),
            ("integratedDensity", 6020.0),
        ] {
            assert_eq!(r[key].as_f64(), Some(v), "{key}");
        }
        // 4 pixels are 2 mm, so one pixel is 0.5 mm.
        run_ok(&mut s, "image.analysis.scale", json!({"pixels": 4, "length": 2, "unit": "mm"}));
        let r = run_ok(&mut s, "image.analysis.measure", json!({}))["measurement"].clone();
        assert_eq!((r["area"].as_f64(), r["perimeter"].as_f64(), r["unit"].as_str()), (Some(10.0), Some(13.0), Some("mm")));
        assert_eq!(r["integratedDensity"], 6020.0, "the density does not use the scale");
    }

    #[test]
    fn ruler_lengths_and_angles() {
        let mut s = session(100, 100);
        assert!(run_err(&mut s, "image.analysis.ruler", json!({})).contains("no ruler line"));
        let mut angle = |x1: i32, y1: i32, x2: i32, y2: i32| {
            run_ok(&mut s, "image.analysis.ruler", json!({"x1": x1, "y1": y1, "x2": x2, "y2": y2}))["angle"].as_f64().unwrap()
        };
        assert_eq!((angle(0, 0, 10, 0), angle(0, 0, 0, -10), angle(0, 0, -5, 0), angle(0, 0, 10, 10)), (0.0, 90.0, 180.0, -45.0));
        let r = run_ok(&mut s, "image.analysis.ruler", json!({"x1": 10, "y1": 10, "x2": 40, "y2": 50}));
        assert_eq!((r["length"].as_f64(), r["width"].as_f64(), r["height"].as_f64()), (Some(50.0), Some(30.0), Some(40.0)));
        let r = run_ok(&mut s, "image.analysis.ruler", json!({"x1": 0, "y1": 0, "x2": 10, "y2": 0, "x3": 0, "y3": -20}));
        assert_eq!((r["angle"].as_f64(), r["length2"].as_f64(), r["protractor"].as_bool()), (Some(90.0), Some(20.0), Some(true)));
        // The angle between -170 and 170 degrees is 20 degrees, not 340.
        let (sin, cos) = 170f64.to_radians().sin_cos();
        let line = RulerLine { start: (0.0, 0.0), end: (cos, sin), arm: Some((cos, -sin)) };
        assert!((line.angle() - 20.0).abs() < 1e-9);
        assert!(run_err(&mut s, "image.analysis.ruler", json!({"x1": 5})).contains("needs"));
        assert!(run_err(&mut s, "image.analysis.ruler", json!({"x1": 0, "y1": 0, "x2": 1, "y2": 1, "x3": 2})).contains("together"));
        run_ok(&mut s, "image.analysis.clearRuler", json!({}));
        assert!(s.v5.layout.content.ruler.is_none());
        undo(&mut s);
        assert!(s.v5.layout.content.ruler.is_some());
    }

    #[test]
    fn marks_keep_their_numbers_in_order() {
        let mut s = session(100, 100);
        let r = run_ok(&mut s, "image.analysis.countAdd", json!({"points": [[1, 2], [3, 4], {"x": 5, "y": 6}]}));
        assert_eq!((r["count"].as_u64(), r["name"].as_str()), (Some(3), Some("Count Group 1")));
        run_ok(&mut s, "image.analysis.countRemove", json!({"mark": 1}));
        run_ok(&mut s, "image.analysis.countMove", json!({"mark": 1, "x": 30}));
        assert_eq!(s.v5.layout.content.counts[0].marks, [Mark { x: 30.0, y: 4.0 }, Mark { x: 5.0, y: 6.0 }]);
        run_ok(&mut s, "image.analysis.countGroup", json!({"name": "Zähler", "color": [1, 2, 3]}));
        run_ok(&mut s, "image.analysis.countAdd", json!({"x": 9, "y": 9}));
        let r = run_ok(&mut s, "image.analysis.countList", json!({}));
        assert_eq!((r["total"].as_u64(), r["groups"][1]["name"].as_str()), (Some(3), Some("Zähler")));
        assert_eq!(run_ok(&mut s, "image.analysis.measure", json!({}))["measurement"]["count"], 1);
        run_ok(&mut s, "image.analysis.countGroup", json!({"group": 2, "delete": true}));
        assert_eq!(run_ok(&mut s, "image.analysis.countClear", json!({}))["removed"], 2);
        undo(&mut s);
        assert_eq!(s.v5.layout.content.counts[0].marks.len(), 2);
        for (id, p, text) in [
            ("countAdd", json!({}), "Missing `x`"),
            ("countAdd", json!({"points": [[1]]}), "points"),
            ("countAdd", json!({"points": []}), "no point"),
            ("countAdd", json!({"x": 1, "y": 1, "group": 9}), "number 9"),
            ("countMove", json!({"x": 1}), "Missing `mark`"),
            ("countRemove", json!({"mark": 3}), "number 3"),
            ("countGroup", json!({"delete": true}), "no count group"),
        ] {
            let e = run_err(&mut s, &format!("image.analysis.{id}"), p);
            assert!(e.contains(text), "{e}");
        }
    }

    #[test]
    fn the_log_and_the_csv_file() {
        assert_eq!(utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc(951_827_696), "2000-02-29T12:34:56Z");
        assert_eq!(utc(4_107_542_400), "2100-03-01T00:00:00Z");
        for (text, field) in [("a", "a"), ("a,b", "\"a,b\""), ("a\"b", "\"a\"\"b\""), ("a\nb", "\"a\nb\""), (" x", "\" x\""), ("ü", "ü"), ("", "")]
        {
            assert_eq!(csv_field(text), field);
        }
        let mut s = session(100, 100);
        assert!(run_err(&mut s, "image.analysis.exportCsv", json!({})).contains("empty"));
        run_ok(&mut s, "image.analysis.ruler", json!({"x1": 0, "y1": 0, "x2": 3, "y2": 4}));
        run_ok(&mut s, "image.analysis.scale", json!({"unit": "µm", "pixels": 1, "length": 0.25}));
        let r = run_ok(&mut s, "image.analysis.record", json!({"label": "a \"b\", c\nd"}));
        assert_eq!((r["record"]["id"].as_u64(), r["record"]["length"].as_f64()), (Some(1), Some(1.25)));
        run_ok(&mut s, "image.analysis.record", json!({}));
        let csv = log_csv(&s.v5.layout.content.log);
        assert!(csv.starts_with("Record,Label,Time,"));
        assert!(csv.contains("\r\n1,\"a \"\"b\"\", c\nd\","), "{csv}");
        assert!(csv.ends_with("\r\n") && csv.contains(",µm,0.25,,1.25,,"));
        // The log belongs to the document, so undo removes the last record.
        undo(&mut s);
        assert_eq!(run_ok(&mut s, "image.analysis.log", json!({}))["count"], 1);
        let steps = s.past.len();
        assert_eq!(run_ok(&mut s, "image.analysis.record", json!({}))["record"]["id"], 2);
        assert!(run_err(&mut s, "image.analysis.clearLog", json!({"id": 7})).contains("no record 7"));
        assert_eq!(run_ok(&mut s, "image.analysis.clearLog", json!({"id": 1}))["count"], 1);
        assert_eq!(run_ok(&mut s, "image.analysis.clearLog", json!({}))["count"], 0);
        assert_eq!(s.past.len(), steps + 3, "each change of the log is one undo step");
        assert_eq!(run_ok(&mut s, "image.analysis.clearLog", json!({}))["removed"], 0);
        run_ok(&mut s, "image.analysis.scale", json!({"unit": "µm"}));
        assert_eq!(s.past.len(), steps + 3, "a command without a change adds no undo step");
        undo(&mut s);
        assert_eq!(run_ok(&mut s, "image.analysis.log", json!({}))["records"][0]["id"], 2);
    }
}
