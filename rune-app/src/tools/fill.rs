//! Gradient and paint bucket.

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::paint::GradientKind;
use rune::{El, Shape};

use super::{StageInput, Tool, handles, paint};
use crate::app::AppState;
use crate::geometry::ViewXform;
use crate::ui::tokens::rgb;
use crate::ui::{Bar, Num, Ui, icons};

const KINDS: [(GradientKind, &str); 4] =
    [(GradientKind::Linear, "Linear"), (GradientKind::Radial, "Radial"), (GradientKind::Reflected, "Reflected"), (GradientKind::Diamond, "Diamond")];

pub struct State {
    kind: usize,
    reverse: bool,
    tolerance: f32,
    contiguous: bool,
    pattern: bool,
    line: Option<[[f32; 2]; 2]>,
}

impl Default for State {
    fn default() -> Self {
        Self { kind: 0, reverse: false, tolerance: 32.0, contiguous: true, pattern: false, line: None }
    }
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    if st.tools.keys.press.alt {
        return super::sample::pick(st, e, false);
    }
    if e.down()
        && let Some(why) = paint::blocked(st.active_layer())
    {
        st.error(why);
        st.tools.gesture = None;
        return;
    }
    if tool == Tool::Bucket {
        let (p, size) = (e.pixel(), st.doc_size());
        if e.up() && !e.cancelled && p[0] >= 0 && p[1] >= 0 && (p[0] as u32) < size[0] && (p[1] as u32) < size[1] {
            if st.tools.fill.pattern {
                st.run("presets.fillPattern", serde_json::json!({"index": st.panels.library.pattern}));
                return;
            }
            let (t, c) = (st.tools.fill.tolerance.round() as u8, st.tools.fill.contiguous);
            let s = st.session_mut();
            s.flood_fill(p[0] as u32, p[1] as u32, s.foreground, t, c);
            st.touch();
        }
        return;
    }
    // Shift gives steps of 45 degrees.
    let to = if st.tools.keys.now.shift { handles::snap_angle(e.start, e.doc, 45.0) } else { e.doc };
    st.tools.fill.line = (!e.up()).then_some([e.start, to]);
    if e.up() && !e.cancelled && e.moved {
        let (a, b) = if st.tools.fill.reverse { (to, e.start) } else { (e.start, to) };
        let kind = KINDS[st.tools.fill.kind].0;
        let i = |v: f32| v.round() as i32;
        st.session_mut().apply_gradient(kind, i(a[0]), i(a[1]), i(b[0]), i(b[1]));
        st.touch();
    }
}

fn color(c: Rgba8) -> rune::Color {
    rgb(c.r, c.g, c.b)
}

pub fn options(ui: &Ui, tool: Tool, bar: Bar) -> El {
    let o = &ui.s.tools.fill;
    let s = ui.s.session();
    if tool == Tool::Bucket {
        return bar
            .choice("fill-source", "Fill with", &["Foreground", "Pattern"], o.pattern as usize, |st, i| st.tools.fill.pattern = i == 1)
            .num("fill-tolerance", "Tolerance", Num::new(o.tolerance, 0.0, 255.0, ""), "255", |st, v, _| st.tools.fill.tolerance = v)
            .check("fill-contiguous", "Contiguous", o.contiguous, |st, on| st.tools.fill.contiguous = on)
            .finish();
    }
    bar.color("grad-start", "Start color", color(s.foreground), |st| crate::dialogs::color_picker::open(st, crate::dialogs::color_picker::Target::Foreground))
        .color("grad-end", "End color", color(s.background), |st| crate::dialogs::color_picker::open(st, crate::dialogs::color_picker::Target::Background))
        .choice("grad-kind", "Type", &KINDS.map(|k| k.1), o.kind, |st, i| st.tools.fill.kind = i)
        .toggle("grad-reverse", &icons::SWAP, "Reverse the colors", o.reverse, |st, on| st.tools.fill.reverse = on)
        .finish()
}

pub fn overlay(ui: &Ui, _tool: Tool, xf: &ViewXform, shape: Shape) -> Shape {
    let Some(l) = ui.s.tools.fill.line else { return shape };
    let p = l.map(|p| xf.to_stage(p));
    let shape = handles::clear_line(shape, &p, false);
    p.into_iter().fold(shape, |s, p| handles::knob(s, p, false))
}

pub fn cancel(st: &mut AppState, _tool: Tool) -> bool {
    st.tools.fill.line.take().is_some()
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}
