//! Rulers with a unit and an origin, the document grid and the pixel grid.
//!
//! The functions in this module give positions for a part of the canvas at a zoom factor, so
//! the UI only draws lines and text.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::args::{choice, neat, number, opt_number, opt_rgb};
use super::units::{LengthUnit, Scale, UNIT_NAMES, opt_length, unit_param};
use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};
use crate::studio5::params::{ParamSpec, Params, Unit};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Rulers {
    pub unit: LengthUnit,
    /// The point of the document with the ruler value 0, in pixels.
    pub origin_x: f64,
    pub origin_y: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GridStyle {
    #[default]
    Lines,
    Dashes,
    Dots,
}

pub const GRID_STYLES: &[&str] = &["lines", "dashes", "dots"];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Grid {
    /// The distance between two main lines in `unit`.
    pub spacing: f64,
    /// The distance for horizontal lines. 0 means the same distance as `spacing`.
    pub spacing_y: f64,
    pub unit: LengthUnit,
    /// The number of parts between two main lines.
    pub subdivisions: u32,
    /// The position of one main line in `unit`.
    pub offset_x: f64,
    pub offset_y: f64,
    pub color: [u8; 3],
    pub style: GridStyle,
}

impl Default for Grid {
    fn default() -> Self {
        // The lines are at multiples of 32 pixels, as in the first version of the editor.
        Self {
            spacing: 128.0,
            spacing_y: 0.0,
            unit: LengthUnit::Px,
            subdivisions: 4,
            offset_x: 0.0,
            offset_y: 0.0,
            color: [128, 128, 128],
            style: GridStyle::Lines,
        }
    }
}

/// The largest and the smallest distance between two grid lines in pixels.
const GRID_MIN: f64 = 0.01;
const GRID_MAX: f64 = 100_000.0;

impl Grid {
    /// The distance between main lines and the offset in pixels. `vertical` selects the
    /// vertical lines, which have positions on the x axis.
    fn metrics(&self, vertical: bool, scale: Scale) -> (f64, f64) {
        let (spacing, offset) = if vertical || self.spacing_y <= 0.0 {
            (self.spacing, if vertical { self.offset_x } else { self.offset_y })
        } else {
            (self.spacing_y, self.offset_y)
        };
        let px = self.unit.to_pixels(spacing, scale).clamp(GRID_MIN, GRID_MAX);
        (px, self.unit.to_pixels(offset, scale))
    }

    /// The grid line that is nearest to `v`. Subdivisions count as lines.
    pub fn nearest(&self, vertical: bool, scale: Scale, v: f64) -> f64 {
        let (major, offset) = self.metrics(vertical, scale);
        let step = major / self.subdivisions.max(1) as f64;
        offset + ((v - offset) / step).round() * step
    }

    pub fn json(&self) -> Value {
        json!({
            "spacing": neat(self.spacing), "spacingY": neat(self.spacing_y), "unit": self.unit.name(),
            "subdivisions": self.subdivisions, "offsetX": neat(self.offset_x), "offsetY": neat(self.offset_y),
            "color": self.color, "style": GRID_STYLES[self.style as usize],
        })
    }
}

/// The grid with one line for each pixel, at a high zoom factor.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PixelGrid {
    pub visible: bool,
    pub color: [u8; 3],
    /// The smallest zoom factor that shows the grid. 1 is 100 %.
    pub min_zoom: f64,
}

impl Default for PixelGrid {
    fn default() -> Self {
        Self { visible: true, color: [160, 160, 160], min_zoom: 5.0 }
    }
}

impl PixelGrid {
    pub fn shown_at(&self, zoom: f64) -> bool {
        self.visible && zoom >= self.min_zoom
    }
}

/// The part of the document that one ruler or one axis of the canvas shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxisView {
    /// The document position at the left or top end, in pixels.
    pub start: f64,
    /// The length on the screen, in screen pixels.
    pub length: f64,
    /// Screen pixels for one document pixel.
    pub zoom: f64,
}

/// The longest ruler, in screen pixels. It limits the number of ticks.
const MAX_LENGTH: f64 = 65_536.0;

impl AxisView {
    fn valid(&self) -> bool {
        self.start.is_finite()
            && self.start.abs() <= 1e9
            && self.length > 0.0
            && self.length <= MAX_LENGTH
            && self.zoom.is_finite()
            && self.zoom > 1e-6
            && self.zoom <= 1e6
    }

    fn end(&self) -> f64 {
        self.start + self.length / self.zoom
    }

    fn screen(&self, doc: f64) -> f64 {
        (doc - self.start) * self.zoom
    }
}

/// Sizes of the ruler text and the shortest distance between two ticks, in screen pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TickStyle {
    pub min_tick: f64,
    pub char_width: f64,
    /// Free space between two labels, which includes the space between a tick and its label.
    pub label_gap: f64,
}

impl Default for TickStyle {
    fn default() -> Self {
        Self { min_tick: 5.0, char_width: 6.0, label_gap: 8.0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tick {
    /// The position on the ruler in screen pixels. The first main tick can be before the
    /// start of the ruler, because a part of its label can be visible.
    pub screen: f64,
    /// The position in the document in pixels.
    pub doc: f64,
    /// 0 is a main tick with a label. A larger level is a shorter tick.
    pub level: u8,
    pub label: Option<String>,
}

/// One distance between main ticks, the decimals of its labels, and the ways to divide it.
/// Each way is a list of counts in which each count divides the next one.
struct Step {
    size: f64,
    decimals: usize,
    ways: &'static [&'static [u32]],
}

const ONE: &[&[u32]] = &[&[1, 2, 10], &[1, 5], &[1, 2], &[1]];
const TWO: &[&[u32]] = &[&[1, 2, 4, 20], &[1, 2, 10], &[1, 2, 4], &[1, 2], &[1]];
const FIVE: &[&[u32]] = &[&[1, 5, 10], &[1, 5], &[1]];
const HALVES: &[&[u32]] = &[&[1, 2, 4, 8, 16, 32], &[1, 2, 4, 8, 16], &[1, 2, 4, 8], &[1, 2, 4], &[1, 2], &[1]];
const FIVE_INCH: &[&[u32]] = &[&[1, 5, 10, 20, 40], &[1, 5, 10, 20], &[1, 5, 10], &[1, 5], &[1]];

/// Steps of 1, 2 and 5 times a power of ten, from `10^from` to `10^to`.
fn decimal_steps(from: i32, to: i32) -> impl Iterator<Item = Step> {
    (from..=to).flat_map(|k| {
        let decimals = (-k).max(0) as usize;
        // A division by a power of ten is more exact than a multiplication by 0.1.
        let power = move |m: f64| if k < 0 { m / 10f64.powi(-k) } else { m * 10f64.powi(k) };
        [(1.0, ONE), (2.0, TWO), (5.0, FIVE)].into_iter().map(move |(m, ways)| Step { size: power(m), decimals, ways })
    })
}

/// The distances between main ticks for a unit, from small to large.
fn steps(unit: LengthUnit) -> Vec<Step> {
    let fixed = |list: &[(f64, usize, &'static [&'static [u32]])]| -> Vec<Step> {
        list.iter().map(|&(size, decimals, ways)| Step { size, decimals, ways }).collect()
    };
    match unit {
        LengthUnit::Px => decimal_steps(0, 9).collect(),
        LengthUnit::In => {
            // Rulers in inches use halves, quarters and eighths.
            let mut out: Vec<Step> = (0..=6).rev().map(|k| Step { size: 1.0 / (1u32 << k) as f64, decimals: k, ways: HALVES }).collect();
            out.extend(fixed(&[(2.0, 0, HALVES), (5.0, 0, FIVE_INCH)]));
            out.extend(decimal_steps(1, 8));
            out
        }
        LengthUnit::Pc => {
            // One pica has 12 points, so the parts are thirds, quarters and twelfths.
            let mut out: Vec<Step> = decimal_steps(-3, -2).collect();
            out.extend(fixed(&[
                (0.25, 2, &[&[1, 3], &[1]]),
                (0.5, 1, &[&[1, 2, 6], &[1, 2], &[1]]),
                (1.0, 0, &[&[1, 2, 4, 12], &[1, 2, 6], &[1, 2, 4], &[1, 2], &[1]]),
                (2.0, 0, &[&[1, 2, 4, 8, 24], &[1, 2, 4, 8], &[1, 2, 4], &[1, 2], &[1]]),
                (6.0, 0, &[&[1, 2, 6, 12, 24], &[1, 2, 6, 12], &[1, 2, 6], &[1, 2], &[1]]),
                (12.0, 0, &[&[1, 2, 4, 12, 24], &[1, 2, 4, 12], &[1, 2, 4], &[1, 2], &[1]]),
                (30.0, 0, &[&[1, 5, 10, 30], &[1, 5, 10], &[1, 5], &[1]]),
                (60.0, 0, &[&[1, 2, 10, 20], &[1, 2, 10], &[1, 5], &[1, 2], &[1]]),
                (120.0, 0, &[&[1, 2, 4, 20], &[1, 2, 10], &[1, 2, 4], &[1, 2], &[1]]),
            ]));
            for k in 1..=7 {
                let p = 10f64.powi(k);
                out.push(Step { size: 30.0 * p, decimals: 0, ways: FIVE });
                out.push(Step { size: 60.0 * p, decimals: 0, ways: &[&[1, 2, 10], &[1, 2], &[1]] });
                out.push(Step { size: 120.0 * p, decimals: 0, ways: &[&[1, 2, 4, 20], &[1, 2, 4], &[1, 2], &[1]] });
            }
            out
        }
        _ => decimal_steps(-3, 8).collect(),
    }
}

/// The ticks of a ruler. No two labels overlap, and two ticks have at least the distance
/// `style.min_tick`. An invalid view gives no ticks.
pub fn ruler_ticks(unit: LengthUnit, scale: Scale, origin: f64, view: &AxisView, style: &TickStyle) -> Vec<Tick> {
    let unit_px = unit.pixels(scale);
    if !view.valid() || !origin.is_finite() || !unit_px.is_finite() || unit_px <= 0.0 {
        return Vec::new();
    }
    let min_tick = if style.min_tick.is_finite() { style.min_tick.max(1.0) } else { 1.0 };
    let char_width = if style.char_width.is_finite() { style.char_width.clamp(0.0, 1000.0) } else { 6.0 };
    let gap = if style.label_gap.is_finite() { style.label_gap.clamp(0.0, 1000.0) } else { 0.0 };
    let (first, last) = ((view.start - origin) / unit_px, (view.end() - origin) / unit_px);
    let largest = first.abs().max(last.abs());
    let label_width = |s: &Step| {
        // The main tick before the start has a label too, so one more step counts.
        let digits = format!("{:.0}", (largest + s.size).floor()).len();
        let decimals = if s.decimals > 0 { s.decimals + 1 } else { 0 };
        (digits + decimals + usize::from(first - s.size < 0.0)) as f64 * char_width + gap
    };
    let screen_unit = unit_px * view.zoom;
    let table = steps(unit);
    let Some(step) = table.iter().find(|s| s.size * screen_unit >= label_width(s).max(min_tick)) else {
        return Vec::new();
    };
    // Between two pixels there is no position that a ruler in pixels can show.
    let whole = |n: u32| unit != LengthUnit::Px || (step.size / n as f64).fract() == 0.0;
    let fits = |way: &&&[u32]| way.last().is_some_and(|&n| step.size * screen_unit / n as f64 >= min_tick && whole(n));
    let chain = step.ways.iter().find(fits).copied().unwrap_or(&[1]);
    let parts = *chain.last().unwrap_or(&1) as i64;
    let level = |i: i64| {
        let j = i.rem_euclid(parts);
        chain.iter().position(|&c| j % (parts / c as i64) == 0).unwrap_or(0) as u8
    };
    // The tolerance keeps a tick that is exactly at an end of the ruler.
    let small = 1e-6;
    let from = (first / step.size * parts as f64 - small).ceil() as i64;
    let to = (last / step.size * parts as f64 + small).floor() as i64;
    let before = (from - 1).div_euclid(parts) * parts;
    std::iter::once(before)
        .chain(from..=to)
        .map(|i| {
            // One multiplication and one division for each tick: errors do not add up.
            let value = i as f64 * step.size / parts as f64;
            let doc = origin + value * unit_px;
            let level = level(i);
            Tick { screen: view.screen(doc), doc, level, label: (level == 0).then(|| label(value, step.decimals)) }
        })
        .collect()
}

fn label(value: f64, decimals: usize) -> String {
    super::args::plain(value, decimals)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridLine {
    pub screen: f64,
    pub doc: f64,
    /// A main line. The other lines are subdivisions.
    pub main: bool,
}

/// The grid lines in a view. `vertical` selects the vertical lines, with positions on the x
/// axis. Lines with a distance below `min_gap` screen pixels are left out: first the
/// subdivisions, then each second main line.
pub fn grid_lines(grid: &Grid, vertical: bool, scale: Scale, view: &AxisView, min_gap: f64) -> Vec<GridLine> {
    if !view.valid() {
        return Vec::new();
    }
    let min_gap = if min_gap.is_finite() { min_gap.max(1.0) } else { 1.0 };
    let (major, offset) = grid.metrics(vertical, scale);
    if !major.is_finite() || !offset.is_finite() {
        return Vec::new();
    }
    let sub = grid.subdivisions.max(1) as i64;
    let (parts, mut stride) = if major / sub as f64 * view.zoom >= min_gap { (sub, 1i64) } else { (1, 1) };
    while major * stride as f64 * view.zoom < min_gap {
        stride *= 2;
    }
    let step = major * stride as f64 / parts as f64;
    let from = ((view.start - offset) / step - 1e-6).ceil() as i64;
    let to = ((view.end() - offset) / step + 1e-6).floor() as i64;
    (from..=to)
        .map(|i| {
            let doc = offset + i as f64 * (major * stride as f64) / parts as f64;
            GridLine { screen: view.screen(doc), doc, main: i.rem_euclid(parts) == 0 }
        })
        .collect()
}

/// The data that converts lengths on one axis of the canvas.
pub fn axis_scale(doc: &Document, vertical: bool) -> Scale {
    Scale::new(doc.ppi, if vertical { doc.w } else { doc.h } as f64)
}

pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        id: "view.rulerSettings",
        label: "Units & Rulers…",
        menu: "View",
        shortcut: None,
        description: "Set the ruler unit and the point with the ruler value 0",
    },
    CommandSpec {
        id: "view.rulerTicks",
        label: "Ruler Ticks",
        menu: "View",
        shortcut: None,
        description: "Calculate the ticks and labels of a ruler for a zoom and a range",
    },
    CommandSpec {
        id: "view.gridSettings",
        label: "Grid Settings…",
        menu: "View",
        shortcut: None,
        description: "Set the grid spacing, subdivisions, offset, color and line style",
    },
    CommandSpec {
        id: "view.pixelGrid",
        label: "Pixel Grid…",
        menu: "View",
        shortcut: None,
        description: "Show or hide the pixel grid, and set its color and smallest zoom",
    },
];

pub fn params(id: &str) -> &'static [ParamSpec] {
    match id {
        "view.rulerSettings" => {
            const {
                &[
                    ParamSpec::choice("unit", "Units", UNIT_NAMES, 0),
                    ParamSpec::float("originX", "Origin X", Unit::Pixels, -1_000_000.0, 1_000_000.0, 0.0),
                    ParamSpec::float("originY", "Origin Y", Unit::Pixels, -1_000_000.0, 1_000_000.0, 0.0),
                ]
            }
        }
        "view.rulerTicks" => {
            const {
                &[
                    ParamSpec::choice("axis", "Ruler", AXES, 0),
                    ParamSpec::float("start", "Start", Unit::Pixels, -1_000_000.0, 1_000_000.0, 0.0),
                    ParamSpec::float("length", "Length on screen", Unit::None, 1.0, MAX_LENGTH as f32, 1000.0),
                    ParamSpec::float("zoom", "Zoom", Unit::None, 0.001, 1000.0, 1.0),
                    ParamSpec::float("minTick", "Smallest tick distance", Unit::None, 1.0, 1000.0, 5.0),
                    ParamSpec::float("charWidth", "Character width", Unit::None, 0.0, 1000.0, 6.0),
                ]
            }
        }
        "view.gridSettings" => {
            const {
                &[
                    ParamSpec::float("spacing", "Gridline every", Unit::None, 0.01, 100_000.0, 128.0),
                    ParamSpec::choice("unit", "Units", UNIT_NAMES, 0),
                    ParamSpec::int("subdivisions", "Subdivisions", Unit::None, 1, 100, 4),
                    ParamSpec::float("spacingY", "Horizontal gridline every (0 = same)", Unit::None, 0.0, 100_000.0, 0.0),
                    ParamSpec::float("offsetX", "Offset X", Unit::None, -100_000.0, 100_000.0, 0.0),
                    ParamSpec::float("offsetY", "Offset Y", Unit::None, -100_000.0, 100_000.0, 0.0),
                    ParamSpec::color("color", "Color", [128, 128, 128]),
                    ParamSpec::choice("style", "Style", GRID_STYLES, 0),
                ]
            }
        }
        "view.pixelGrid" => {
            const {
                &[
                    ParamSpec::bool("visible", "Show pixel grid", true),
                    ParamSpec::float("minZoom", "Smallest zoom", Unit::Percent, 100.0, 6400.0, 500.0),
                    ParamSpec::color("color", "Color", [160, 160, 160]),
                ]
            }
        }
        _ => &[],
    }
}

const AXES: &[&str] = &["horizontal", "vertical"];

pub fn run(session: &mut StudioSession, id: &str, p: Params) -> Option<Result<Value, String>> {
    Some(match id {
        "view.rulerSettings" => ruler_settings(session, p),
        "view.rulerTicks" => ruler_ticks_command(session, p),
        "view.gridSettings" => grid_settings(session, p),
        "view.pixelGrid" => pixel_grid(session, p),
        _ => return None,
    })
}

fn ruler_settings(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let mut r = session.v5.layout.view.rulers;
    r.unit = unit_param(p, "unit", r.unit)?;
    if let Some(v) = opt_length(p, "originX", LengthUnit::Px, axis_scale(&session.doc, true))? {
        r.origin_x = v;
    }
    if let Some(v) = opt_length(p, "originY", LengthUnit::Px, axis_scale(&session.doc, false))? {
        r.origin_y = v;
    }
    session.v5.layout.view.rulers = r;
    Ok(json!({"ok": true, "unit": r.unit.name(), "originX": neat(r.origin_x), "originY": neat(r.origin_y)}))
}

fn ruler_ticks_command(session: &StudioSession, p: Params) -> Result<Value, String> {
    let horizontal = choice(p, "axis", AXES, 0)? == 0;
    let r = session.v5.layout.view.rulers;
    let view = AxisView {
        start: number(p, "start", 0.0, -1e6..=1e6)?,
        length: number(p, "length", 1000.0, 1.0..=MAX_LENGTH)?,
        zoom: number(p, "zoom", 1.0, 0.001..=1000.0)?,
    };
    let style = TickStyle {
        min_tick: number(p, "minTick", 5.0, 1.0..=1000.0)?,
        char_width: number(p, "charWidth", 6.0, 0.0..=1000.0)?,
        ..TickStyle::default()
    };
    let origin = if horizontal { r.origin_x } else { r.origin_y };
    let ticks = ruler_ticks(r.unit, axis_scale(&session.doc, horizontal), origin, &view, &style);
    let list: Vec<Value> =
        ticks.iter().map(|t| json!({"screen": neat(t.screen), "position": neat(t.doc), "level": t.level, "label": t.label})).collect();
    Ok(json!({"ok": true, "unit": r.unit.name(), "count": list.len(), "ticks": list}))
}

fn grid_settings(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let mut g = session.v5.layout.view.grid;
    g.unit = unit_param(p, "unit", g.unit)?;
    g.spacing = number(p, "spacing", g.spacing, 0.01..=100_000.0)?;
    g.spacing_y = number(p, "spacingY", g.spacing_y, 0.0..=100_000.0)?;
    g.subdivisions = p.u32("subdivisions", g.subdivisions, 1..=100)?;
    g.offset_x = number(p, "offsetX", g.offset_x, -100_000.0..=100_000.0)?;
    g.offset_y = number(p, "offsetY", g.offset_y, -100_000.0..=100_000.0)?;
    g.color = opt_rgb(p, "color")?.unwrap_or(g.color);
    g.style = [GridStyle::Lines, GridStyle::Dashes, GridStyle::Dots][choice(p, "style", GRID_STYLES, g.style as usize)?];
    for (vertical, name) in [(true, "vertical"), (false, "horizontal")] {
        let spacing = if vertical || g.spacing_y <= 0.0 { g.spacing } else { g.spacing_y };
        let px = g.unit.to_pixels(spacing, axis_scale(&session.doc, vertical));
        if !(GRID_MIN..=GRID_MAX).contains(&px) {
            return Err(format!("The distance of the {name} grid lines must be between {GRID_MIN} and {GRID_MAX} pixels"));
        }
    }
    session.v5.layout.view.grid = g;
    let mut out = g.json();
    out["ok"] = json!(true);
    out["spacingPx"] = json!(neat(g.metrics(true, axis_scale(&session.doc, true)).0));
    out["spacingYPx"] = json!(neat(g.metrics(false, axis_scale(&session.doc, false)).0));
    Ok(out)
}

fn pixel_grid(session: &mut StudioSession, p: Params) -> Result<Value, String> {
    let mut g = session.v5.layout.view.pixel_grid;
    let color = opt_rgb(p, "color")?;
    let zoom = opt_number(p, "minZoom", 100.0..=6400.0)?;
    // Without parameters, the menu command changes between on and off.
    let toggled = if color.is_none() && zoom.is_none() { !g.visible } else { g.visible };
    g.visible = p.bool("visible", toggled)?;
    g.color = color.unwrap_or(g.color);
    g.min_zoom = zoom.map_or(g.min_zoom, |z| z / 100.0);
    session.v5.layout.view.pixel_grid = g;
    Ok(json!({"ok": true, "visible": g.visible, "color": g.color, "minZoom": neat(g.min_zoom * 100.0)}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::studio5::layout::testkit::*;

    const UNITS: [LengthUnit; 7] =
        [LengthUnit::Px, LengthUnit::In, LengthUnit::Cm, LengthUnit::Mm, LengthUnit::Pt, LengthUnit::Pc, LengthUnit::Percent];

    fn labels(ticks: &[Tick]) -> Vec<&str> {
        ticks.iter().filter_map(|t| t.label.as_deref()).collect()
    }

    #[test]
    fn steps_increase_and_each_division_is_exact() {
        for unit in UNITS {
            let table = steps(unit);
            for pair in table.windows(2) {
                assert!(pair[0].size < pair[1].size, "{unit:?}: {} {}", pair[0].size, pair[1].size);
            }
            for s in &table {
                assert_eq!(s.ways.last().copied(), Some(&[1u32][..]), "each step has a way without parts");
                for way in s.ways {
                    assert_eq!(way[0], 1);
                    for pair in way.windows(2) {
                        assert_eq!(pair[1] % pair[0], 0, "{unit:?} {} {way:?}", s.size);
                    }
                }
                // The label has enough decimals to show the step.
                let text = format!("{:.*}", s.decimals, s.size);
                assert!((text.parse::<f64>().unwrap() - s.size).abs() < 1e-12, "{unit:?} {}", s.size);
            }
        }
    }

    #[test]
    fn labels_and_ticks_do_not_overlap_at_any_zoom() {
        let style = TickStyle::default();
        let mut views = 0;
        for unit in UNITS {
            for ppi in [1, 72, 96, 300, 1200] {
                let scale = Scale::new(ppi, 1920.0);
                let mut zoom = 0.005;
                while zoom < 130.0 {
                    for start in [-50_000.0, -333.3, 0.0, 7.77, 900.0, 123_456.0] {
                        let view = AxisView { start, length: 1200.0, zoom };
                        let ticks = ruler_ticks(unit, scale, 12.5, &view, &style);
                        assert!(ticks.len() <= 1200 / 5 + 3, "{} ticks", ticks.len());
                        for pair in ticks.windows(2).skip(1) {
                            assert!(pair[1].screen - pair[0].screen >= style.min_tick - 1e-6, "{unit:?} zoom {zoom}");
                        }
                        let main: Vec<_> = ticks.iter().filter(|t| t.level == 0).collect();
                        for pair in main.windows(2) {
                            let width = pair[0].label.as_ref().unwrap().len() as f64 * style.char_width;
                            assert!(pair[0].screen + width < pair[1].screen, "{unit:?} {ppi} zoom {zoom}: {pair:?}");
                            assert_ne!(pair[0].label, pair[1].label, "{unit:?} zoom {zoom}");
                        }
                        assert!(!main.is_empty(), "{unit:?} {ppi} zoom {zoom} start {start}");
                        views += 1;
                    }
                    zoom *= 1.13;
                }
            }
        }
        assert!(views > 10_000);
    }

    #[test]
    fn pixel_rulers_have_known_ticks() {
        let view = AxisView { start: 0.0, length: 400.0, zoom: 1.0 };
        let ticks = ruler_ticks(LengthUnit::Px, Scale::new(72, 400.0), 0.0, &view, &TickStyle::default());
        assert_eq!(labels(&ticks), ["-50", "0", "50", "100", "150", "200", "250", "300", "350", "400"]);
        // Main ticks at 50 have parts of 10 and 5 pixels.
        let near: Vec<(f64, u8)> = ticks.iter().skip(1).take(5).map(|t| (t.screen, t.level)).collect();
        assert_eq!(near, [(0.0, 0), (5.0, 2), (10.0, 1), (15.0, 2), (20.0, 1)]);
        // At a high zoom, a ruler in pixels has no tick between two pixels.
        let view = AxisView { start: 0.0, length: 400.0, zoom: 64.0 };
        let ticks = ruler_ticks(LengthUnit::Px, Scale::new(72, 400.0), 0.0, &view, &TickStyle::default());
        assert_eq!(labels(&ticks), ["-1", "0", "1", "2", "3", "4", "5", "6"]);
        assert!(ticks.iter().all(|t| t.doc.fract() == 0.0));
    }

    #[test]
    fn rulers_use_the_unit_and_the_origin() {
        // 300 pixels are one inch. The value 0 is at pixel 150.
        let view = AxisView { start: 0.0, length: 1200.0, zoom: 0.5 };
        let ticks = ruler_ticks(LengthUnit::In, Scale::new(300, 1.0), 150.0, &view, &TickStyle::default());
        let zero = ticks.iter().find(|t| t.label.as_deref() == Some("0")).unwrap();
        assert_eq!((zero.doc, zero.screen), (150.0, 75.0));
        let one = ticks.iter().find(|t| t.label.as_deref() == Some("1")).unwrap();
        assert_eq!(one.doc, 450.0);
        let half = ticks.iter().find(|t| (t.doc - 300.0).abs() < 1e-9).unwrap();
        let quarter = ticks.iter().find(|t| (t.doc - 225.0).abs() < 1e-9).unwrap();
        assert!(half.level < quarter.level, "a half inch has a longer tick than a quarter inch");
        // 12 points are one pica.
        let view = AxisView { start: 0.0, length: 400.0, zoom: 8.0 };
        let ticks = ruler_ticks(LengthUnit::Pc, Scale::new(72, 1.0), 0.0, &view, &TickStyle::default());
        let one = ticks.iter().find(|t| t.label.as_deref() == Some("1")).unwrap();
        assert_eq!(one.doc, 12.0);
        assert_eq!(ticks.iter().filter(|t| t.doc >= 0.0 && t.doc < 12.0).count() % 6, 0);
    }

    #[test]
    fn invalid_views_give_no_ticks() {
        let s = Scale::new(72, 100.0);
        let style = TickStyle::default();
        for (start, length, zoom) in [
            (f64::NAN, 100.0, 1.0),
            (0.0, f64::INFINITY, 1.0),
            (0.0, -1.0, 1.0),
            (0.0, 100.0, 0.0),
            (0.0, 100.0, f64::NAN),
            (1e300, 100.0, 1.0),
            (0.0, 1e12, 1.0),
        ] {
            let view = AxisView { start, length, zoom };
            assert!(ruler_ticks(LengthUnit::Px, s, 0.0, &view, &style).is_empty());
            assert!(grid_lines(&Grid::default(), true, s, &view, 4.0).is_empty());
        }
        let view = AxisView { start: 0.0, length: 100.0, zoom: 1.0 };
        assert!(ruler_ticks(LengthUnit::Percent, Scale::new(72, 0.0), 0.0, &view, &style).is_empty());
        let odd = TickStyle { min_tick: f64::NAN, char_width: f64::INFINITY, label_gap: -5.0 };
        assert!(ruler_ticks(LengthUnit::Px, s, 0.0, &view, &odd).len() <= 102);
    }

    #[test]
    fn grid_lines_have_subdivisions_and_become_fewer_at_a_low_zoom() {
        let s = Scale::new(72, 1000.0);
        let grid = Grid { spacing: 100.0, subdivisions: 4, offset_x: 10.0, ..Grid::default() };
        let at = |zoom| grid_lines(&grid, true, s, &AxisView { start: 0.0, length: 1000.0 * zoom, zoom }, 5.0);
        let lines = at(1.0);
        assert_eq!(lines[0], GridLine { screen: 10.0, doc: 10.0, main: true });
        assert_eq!(lines[1], GridLine { screen: 35.0, doc: 35.0, main: false });
        assert_eq!(lines.iter().filter(|l| l.main).count(), 10);
        assert_eq!(lines.len(), 40);
        let lines = at(0.1);
        assert!(lines.iter().all(|l| l.main) && lines.len() == 10, "only the main lines are at least 5 pixels apart");
        let lines = at(0.02);
        assert_eq!(lines.iter().map(|l| l.doc).collect::<Vec<_>>(), [10.0, 410.0, 810.0]);
    }

    #[test]
    fn the_nearest_grid_line_includes_subdivisions_and_units() {
        let grid = Grid { spacing: 1.0, unit: LengthUnit::In, subdivisions: 2, offset_y: 0.25, ..Grid::default() };
        let s = Scale::new(100, 1000.0);
        assert_eq!(grid.nearest(true, s, 130.0), 150.0);
        assert_eq!(grid.nearest(true, s, 120.0), 100.0);
        assert_eq!(grid.nearest(false, s, 120.0), 125.0);
        assert_eq!(grid.nearest(true, s, -30.0), -50.0);
    }

    #[test]
    fn settings_keep_values_that_the_caller_does_not_give() {
        let mut s = session(800, 600);
        s.doc.ppi = 254;
        let r = run_ok(&mut s, "view.gridSettings", json!({"spacing": 10, "unit": "mm", "color": "#ff0000"}));
        assert_eq!((r["spacingPx"].as_f64(), r["subdivisions"].as_u64()), (Some(100.0), Some(4)));
        let r = run_ok(&mut s, "view.gridSettings", json!({"subdivisions": 5, "style": "Dots"}));
        assert_eq!((r["spacing"].as_f64(), r["color"].clone(), r["style"].as_str()), (Some(10.0), json!([255, 0, 0]), Some("dots")));
        assert!(run_err(&mut s, "view.gridSettings", json!({"spacing": 0})).contains("spacing"));
        assert!(run_err(&mut s, "view.gridSettings", json!({"unit": "miles"})).contains("unit"));
        assert!(run_err(&mut s, "view.gridSettings", json!({"spacing": 90000, "unit": "in"})).contains("grid lines"));
        assert_eq!(s.v5.layout.view.grid.spacing, 10.0, "an error changes nothing");

        let r = run_ok(&mut s, "view.rulerSettings", json!({"unit": "cm", "originX": "5 cm"}));
        assert_eq!((r["unit"].as_str(), r["originX"].as_f64()), (Some("cm"), Some(500.0)));
        let r = run_ok(&mut s, "view.rulerTicks", json!({"zoom": 0.5, "length": 400}));
        assert_eq!(r["unit"], "cm");
        assert!(r["ticks"].as_array().unwrap().iter().any(|t| t["label"] == "0" && t["position"] == 500.0));

        assert_eq!(run_ok(&mut s, "view.pixelGrid", json!({}))["visible"], false);
        assert_eq!(run_ok(&mut s, "view.pixelGrid", json!({}))["visible"], true);
        let r = run_ok(&mut s, "view.pixelGrid", json!({"minZoom": 800}));
        assert_eq!((r["visible"].as_bool(), r["minZoom"].as_f64()), (Some(true), Some(800.0)));
        assert!(s.v5.layout.view.pixel_grid.shown_at(8.0) && !s.v5.layout.view.pixel_grid.shown_at(7.9));
        assert!(s.past.is_empty(), "settings of the view add no undo step");
    }
}
