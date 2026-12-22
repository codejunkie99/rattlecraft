//! Shape layers.

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::doc::ShapeKind;
use rattlecraft_engine::studio5::vector::simple::Direction;
use rune::{El, Shape};

use super::{StageInput, Tool, handles};
use crate::app::AppState;
use crate::dialogs::color_picker::{self, Target};
use crate::geometry::{Rect, ViewXform};
use crate::ui::tokens::rgb;
use crate::ui::{Bar, Num, Ui};

pub struct State {
    pub stroke: Rgba8,
    pub stroke_width: f32,
    pub radius: f32,
    pub sides: f32,
    /// The width of a line. A line has the foreground color.
    pub line: f32,
    /// The same width and height.
    square: bool,
    frame: Option<([f32; 2], [f32; 2])>,
}

impl Default for State {
    fn default() -> Self {
        Self { stroke: Rgba8::white(), stroke_width: 0.0, radius: 0.0, sides: 6.0, line: 4.0, square: false, frame: None }
    }
}

fn kind(tool: Tool, radius: f32) -> ShapeKind {
    match tool {
        Tool::Ellipse => ShapeKind::Ellipse,
        Tool::Triangle => ShapeKind::Triangle,
        Tool::Polygon => ShapeKind::Polygon,
        Tool::Star => ShapeKind::Star,
        Tool::Line => ShapeKind::Line,
        _ if radius > 0.0 => ShapeKind::RoundedRect,
        _ => ShapeKind::Rect,
    }
}

/// The box of a line and its direction. A horizontal or vertical line has a box with the width of the line.
fn line_box(a: [f32; 2], b: [f32; 2], width: f32) -> (Rect, Direction) {
    let r = Rect::from_points(a, b);
    let side = |v: f32| (v - width * 0.5).round();
    match Direction::to((b[0] - a[0]) as f64, (b[1] - a[1]) as f64) {
        Direction::Horizontal => (Rect::new(r.x, side(r.y), r.w, width), Direction::Horizontal),
        Direction::Vertical => (Rect::new(side(r.x), r.y, width, r.h), Direction::Vertical),
        d => (r, d),
    }
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    // Shift gives equal sides, or a line with steps of 45 degrees. Alt starts at the center.
    let k = st.tools.keys.now;
    let (start, mut to) = (e.start.map(f32::round), e.doc.map(f32::round));
    if tool == Tool::Line && k.shift {
        to = handles::snap_angle(start, to, 45.0).map(f32::round);
    }
    let (a, b) = handles::corners(start, to, tool != Tool::Line && (k.shift || st.tools.shape.square), k.alt);
    st.tools.shape.frame = (!e.up()).then_some((a, b));
    if !e.up() || e.cancelled {
        return;
    }
    // A press without a drag makes a shape of a usual size.
    let mut r = if e.moved { Rect::from_points(a, b) } else { Rect::new(a[0] - 60.0, a[1] - 60.0, 120.0, 120.0) };
    let color = st.session().foreground;
    let o = &st.tools.shape;
    let (mut stroke, mut width, radius, mut sides) = (o.stroke, o.stroke_width.round() as u16, o.radius.round() as u16, o.sides.round() as u8);
    let k = kind(tool, o.radius);
    if tool == Tool::Line {
        let (from, to) = if e.moved { (a, b) } else { ([a[0] - 60.0, a[1]], [a[0] + 60.0, a[1]]) };
        let weight = o.line.round().max(1.0);
        let (area, direction) = line_box(from, to, weight);
        (r, stroke, width, sides) = (area, color, weight as u16, direction as u8);
    }
    let s = st.session_mut();
    s.add_shape_layer(k, r.x as i32, r.y as i32, r.w.max(1.0) as u32, r.h.max(1.0) as u32, radius);
    let i = s.active_layer_idx();
    if let Some(l) = s.doc.layers.get_mut(i) {
        (l.shape.stroke, l.shape.stroke_width, l.shape.sides) = (stroke, width, sides);
        l.name = format!("{} {}", tool.name(), l.id).into_bytes();
    }
    st.touch();
}

pub fn options(ui: &Ui, tool: Tool, bar: Bar) -> El {
    let o = &ui.s.tools.shape;
    let fill = ui.s.session().foreground;
    if tool == Tool::Line {
        return bar
            .note("Color")
            .color("shape-fill", "Line color", rgb(fill.r, fill.g, fill.b), |st| color_picker::open(st, Target::Foreground))
            .num("shape-line", "Width", Num::new(o.line, 1.0, 500.0, "px"), "500 px", |st, v, _| st.tools.shape.line = v)
            .finish();
    }
    let mut bar = bar
        .note("Fill")
        .color("shape-fill", "Fill color", rgb(fill.r, fill.g, fill.b), |st| color_picker::open(st, Target::Foreground))
        .note("Stroke")
        .color("shape-stroke", "Stroke color", rgb(o.stroke.r, o.stroke.g, o.stroke.b), |st| color_picker::open(st, Target::ShapeStroke))
        .num("shape-width", "Width", Num::new(o.stroke_width, 0.0, 200.0, "px"), "200 px", |st, v, _| st.tools.shape.stroke_width = v);
    if tool == Tool::Rectangle {
        bar = bar.num("shape-radius", "Radius", Num::new(o.radius, 0.0, 500.0, "px"), "500 px", |st, v, _| st.tools.shape.radius = v);
    }
    if matches!(tool, Tool::Polygon | Tool::Star) {
        bar = bar.num("shape-sides", "Sides", Num::new(o.sides, 3.0, 64.0, ""), "64", |st, v, _| st.tools.shape.sides = v);
    }
    bar.check("shape-square", "Same width and height", o.square, |st, on| st.tools.shape.square = on).finish()
}

pub fn overlay(ui: &Ui, tool: Tool, xf: &ViewXform, shape: Shape) -> Shape {
    let Some((a, b)) = ui.s.tools.shape.frame else { return shape };
    let r = Rect::from_points(a, b);
    let at = |x: f32, y: f32| xf.to_stage([r.x + r.w * x, r.y + r.h * y]);
    let around = |n: usize, inner: f32| -> Vec<[f32; 2]> {
        (0..n)
            .map(|i| {
                let (s, c) = (i as f32 / n as f32 * std::f32::consts::TAU).sin_cos();
                let k = if inner < 1.0 && i % 2 == 1 { inner } else { 1.0 };
                at(0.5 + 0.5 * s * k, 0.5 - 0.5 * c * k)
            })
            .collect()
    };
    match tool {
        Tool::Ellipse => handles::frame(shape, &handles::ellipse(r, xf), true),
        Tool::Line => handles::frame(shape, &[xf.to_stage(a), xf.to_stage(b)], false),
        Tool::Triangle => handles::frame(shape, &[at(0.5, 0.0), at(1.0, 1.0), at(0.0, 1.0)], true),
        Tool::Polygon => handles::frame(shape, &around(ui.s.tools.shape.sides as usize, 1.0), true),
        Tool::Star => handles::frame(shape, &around(ui.s.tools.shape.sides as usize * 2, 0.5), true),
        _ => handles::frame(shape, &xf.quad(r), true),
    }
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    st.tools.shape.frame.take().is_some()
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}
