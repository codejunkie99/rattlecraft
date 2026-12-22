//! Tools that read the picture: eyedropper, ruler, count and note.

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::raster::Surface;
use rune::{El, LineCap, Shape};
use serde_json::json;

use super::{StageInput, Tool, handles};
use crate::app::AppState;
use crate::commands;
use crate::geometry::{ViewXform, distance};
use crate::ui::tokens::rgb;
use crate::ui::{Bar, Button, Look, Ui};

const SIZES: [(&str, i32); 7] = [("Point", 1), ("3 × 3", 3), ("5 × 5", 5), ("11 × 11", 11), ("31 × 31", 31), ("51 × 51", 51), ("101 × 101", 101)];

pub struct State {
    size: usize,
    active_layer: bool,
    pub to_background: bool,
    /// Color before the active drag. The ring shows it next to the new color.
    before: Option<Rgba8>,
    pub line: Option<[[f32; 2]; 2]>,
    pub counts: Vec<[f32; 2]>,
}

impl Default for State {
    fn default() -> Self {
        Self { size: 0, active_layer: false, to_background: false, before: None, line: None, counts: Vec::new() }
    }
}

/// The mean color of a square of pixels. Transparent pixels have no weight.
pub fn mean_color(s: &Surface, at: [i32; 2], side: i32) -> Option<Rgba8> {
    let r = side / 2;
    let mut sum = [0u64; 4];
    let mut n = 0u64;
    for y in (at[1] - r).max(0)..=(at[1] + r).min(s.h as i32 - 1) {
        for x in (at[0] - r).max(0)..=(at[0] + r).min(s.w as i32 - 1) {
            let c = s.get_pixel(x as u32, y as u32);
            for (k, v) in [c.r, c.g, c.b].into_iter().enumerate() {
                sum[k] += v as u64 * c.a as u64;
            }
            sum[3] += c.a as u64;
            n += 1;
        }
    }
    if n == 0 || sum[3] == 0 {
        return None;
    }
    let k = |v: u64| ((v + sum[3] / 2) / sum[3]) as u8;
    Some(Rgba8::new(k(sum[0]), k(sum[1]), k(sum[2]), 255))
}

impl AppState {
    /// The color under a document position with the options of the eyedropper.
    pub fn pick_color(&self, at: [i32; 2]) -> Option<Rgba8> {
        let o = &self.tools.sample;
        let side = SIZES[o.size].1;
        if o.active_layer {
            let l = self.active_layer().filter(|l| l.has_pixels)?;
            return mean_color(&l.pixels, [at[0] - l.offset_x, at[1] - l.offset_y], side);
        }
        mean_color(&self.flat(), at, side)
    }
}

/// Takes the color under the pointer during a drag. The painting tools use it with the Alt key.
pub fn pick(st: &mut AppState, e: &StageInput, back: bool) {
    if e.down() {
        st.tools.sample.before = Some(if back { st.session().background } else { st.session().foreground });
    }
    let new = if e.cancelled { st.tools.sample.before } else { st.pick_color(e.pixel()) };
    if let Some(c) = new {
        let s = st.session_mut();
        *(if back { &mut s.background } else { &mut s.foreground }) = c;
    }
    if e.up() {
        st.tools.sample.before = None;
    }
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    match tool {
        // Alt sets the other one of the two colors.
        Tool::Eyedropper => pick(st, e, st.tools.sample.to_background != st.tools.keys.press.alt),
        Tool::Ruler => {
            if e.moved {
                let to = if st.tools.keys.now.shift { handles::snap_angle(e.start, e.doc, 45.0) } else { e.doc };
                st.tools.sample.line = Some([e.start, to]);
            } else if e.up() {
                st.tools.sample.line = None;
            }
        }
        Tool::Count => {
            if e.up() && !e.cancelled {
                st.tools.sample.counts.push(e.doc);
            }
        }
        _ => {
            if e.up() && !e.cancelled {
                let p = e.pixel();
                st.run(commands::NOTE_NEW, json!({"x": p[0], "y": p[1]}));
            }
        }
    }
}

/// Length in pixels and angle in degrees, counterclockwise from the right.
fn measure(line: [[f32; 2]; 2]) -> (f32, f32) {
    let (dx, dy) = (line[1][0] - line[0][0], line[1][1] - line[0][1]);
    (distance(line[0], line[1]), (-dy).atan2(dx).to_degrees())
}

/// The rotation that makes the line horizontal or vertical, the smaller one of the two.
fn level(angle: f32) -> f32 {
    let a = angle.rem_euclid(90.0);
    if a > 45.0 { a - 90.0 } else { a }
}

pub fn options(ui: &Ui, tool: Tool, bar: Bar) -> El {
    let o = &ui.s.tools.sample;
    match tool {
        Tool::Eyedropper => bar
            .choice("eye-size", "Sample", &SIZES.map(|s| s.0), o.size, |st, i| st.tools.sample.size = i)
            .choice("eye-layer", "From", &["All layers", "Active layer"], o.active_layer as usize, |st, i| st.tools.sample.active_layer = i == 1)
            .choice("eye-to", "To", &["Foreground", "Background"], o.to_background as usize, |st, i| st.tools.sample.to_background = i == 1)
            .finish(),
        Tool::Ruler => match o.line {
            None => bar.note("Drag to measure.").finish(),
            Some(l) => {
                let (len, angle) = measure(l);
                let (w, h) = ((l[1][0] - l[0][0]).abs(), (l[1][1] - l[0][1]).abs());
                bar.note(&format!("Length {len:.1} px"))
                    .note(&format!("Angle {angle:.1}°"))
                    .note(&format!("W {w:.0} px"))
                    .note(&format!("H {h:.0} px"))
                    .sep()
                    .button("ruler-level", "Straighten", Button::Secondary, Look::Idle, move |st| {
                        st.set_tool(Tool::Crop);
                        st.tools.crop.straighten = (level(angle) * 10.0).round() / 10.0;
                        st.tools.sample.line = None;
                    })
                    .button("ruler-clear", "Clear", Button::Quiet, Look::Idle, |st| st.tools.sample.line = None)
                    .finish()
            }
        },
        Tool::Count => bar
            .note(&format!("Count {}", o.counts.len()))
            .button("count-clear", "Clear", Button::Quiet, Look::enabled(!o.counts.is_empty()), |st| st.tools.sample.counts.clear())
            .finish(),
        _ => bar.note("Press the picture to add a note.").finish(),
    }
}

pub fn overlay(ui: &Ui, tool: Tool, xf: &ViewXform, mut shape: Shape) -> Shape {
    let o = &ui.s.tools.sample;
    match tool {
        Tool::Eyedropper => {
            let (Some(before), Some(at)) = (o.before, ui.s.hover) else { return shape };
            let now = if o.to_background { ui.s.session().background } else { ui.s.session().foreground };
            let half = |from: usize| handles::circle(at, 34.0, 48)[from..=from + 24.min(47 - from)].to_vec();
            shape = shape.stroke_with(handles::circle(at, 34.0, 48), true, 16.0, LineCap::Butt, rgb(128, 128, 128));
            shape = shape.stroke_with(half(0), false, 12.0, LineCap::Butt, rgb(before.r, before.g, before.b));
            shape.stroke_with(half(23), false, 12.0, LineCap::Butt, rgb(now.r, now.g, now.b))
        }
        Tool::Ruler => {
            let Some(l) = o.line else { return shape };
            let p = l.map(|p| xf.to_stage(p));
            shape = handles::clear_line(shape, &p, false);
            p.into_iter().fold(shape, |s, p| handles::knob(s, p, false))
        }
        Tool::Count => o.counts.iter().fold(shape, |s, p| handles::knob(s, xf.to_stage(*p), true)),
        _ => shape,
    }
}

pub fn cancel(st: &mut AppState, tool: Tool) -> bool {
    match tool {
        Tool::Ruler => st.tools.sample.line.take().is_some(),
        _ => false,
    }
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_pixels_do_not_change_the_mean_color() {
        let mut s = Surface::blank(3, 3);
        assert_eq!(mean_color(&s, [1, 1], 3), None);
        s.set_pixel(0, 0, Rgba8::new(100, 0, 0, 255));
        s.set_pixel(1, 1, Rgba8::new(200, 0, 0, 255));
        assert_eq!(mean_color(&s, [1, 1], 3), Some(Rgba8::new(150, 0, 0, 255)));
        assert_eq!(mean_color(&s, [1, 1], 1), Some(Rgba8::new(200, 0, 0, 255)));
        assert_eq!(mean_color(&s, [50, 50], 3), None);
    }

    #[test]
    fn a_line_shows_how_much_the_picture_is_rotated() {
        assert_eq!(level(3.0), 3.0);
        assert_eq!(level(-3.0), -3.0);
        assert_eq!(level(88.0), -2.0);
        assert_eq!(level(177.0), -3.0);
        let (len, a) = measure([[0.0, 0.0], [30.0, -40.0]]);
        assert_eq!(len, 50.0);
        assert!((a - 53.13).abs() < 0.01);
    }
}
