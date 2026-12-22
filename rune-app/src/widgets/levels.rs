//! The levels editor of one channel: a histogram with three input handles, and a gray strip with two output handles.

use rattlecraft_engine::studio5::adjust::model::LevelsChannel;
use rune::{Color, Drag, El, Phase, Pixels, SurfaceFit, col, el, row};

use super::histogram;
use crate::app::AppState;
use crate::ui::kit::alpha;
use crate::ui::tokens::{rgb, size};
use crate::ui::{Edit, Num, Ui};

const GRAPH_H: f32 = 88.0;
const HANDLE: [f32; 2] = [10.0, 14.0];
const STRIP_H: f32 = 12.0;
/// Half of a handle, so that the handles at the ends stay inside the editor.
const PAD: f32 = 5.0;
/// The height of the complete editor.
pub const H: f32 = GRAPH_H + 18.0 + 8.0 + size::FIELD_H + 10.0 + STRIP_H + 18.0 + 8.0 + size::FIELD_H;

fn level(x: f32, w: f32) -> f32 {
    ((x - PAD) / (w - 2.0 * PAD) * 255.0).clamp(0.0, 255.0)
}

fn position(v: f32, w: f32) -> f32 {
    PAD + v / 255.0 * (w - 2.0 * PAD)
}

/// The places of the five handles in levels: black, middle and white input, black and white output.
fn handles(l: &LevelsChannel) -> [f32; 5] {
    let (b, w) = (l.input_black as f32, l.input_white as f32);
    // The middle handle is at the tone that becomes the middle gray.
    [b, b + (w - b) * 0.5f32.powf(l.gamma), w, l.output_black as f32, l.output_white as f32]
}

/// The channel after a drag of one handle to a level.
pub fn moved(mut l: LevelsChannel, handle: usize, to: f32) -> LevelsChannel {
    let v = to.round() as i32;
    match handle {
        0 => l.input_black = v.clamp(0, (l.input_white - 1).min(253)),
        1 => {
            let (b, w) = (l.input_black as f32, l.input_white as f32);
            let t = ((to - b) / (w - b).max(1.0)).clamp(0.001, 0.999);
            l.gamma = ((t.ln() / 0.5f32.ln()).clamp(0.1, 9.99) * 100.0).round() / 100.0;
        }
        2 => l.input_white = v.clamp((l.input_black + 1).max(2), 255),
        3 => l.output_black = v.clamp(0, 255),
        _ => l.output_white = v.clamp(0, 255),
    }
    l
}

/// The handle of a group that is nearest to a level. At the same place, the direction of the press decides.
fn nearest(l: &LevelsChannel, group: std::ops::Range<usize>, to: f32) -> usize {
    let h = handles(l);
    let first = group.start;
    group.min_by(|a, b| (h[*a] - to).abs().total_cmp(&(h[*b] - to).abs()).then(if to > h[first] { b.cmp(a) } else { a.cmp(b) })).unwrap_or(first)
}

fn handle(ui: &Ui, x: f32, y: f32, fill: Color) -> El {
    el().absolute((x - HANDLE[0] * 0.5).round(), y).size(HANDLE[0], HANDLE[1]).radius(3.0).fill(fill).border(1.0, ui.t.text2)
}

fn strip(w: usize) -> Pixels {
    let mut px = Vec::with_capacity(w * 4);
    for i in 0..w {
        let v = (i * 255 / (w - 1).max(1)) as u8;
        px.extend([v, v, v, 255]);
    }
    Pixels::from_rgba(w as u32, 1, px)
}

pub fn view(
    ui: &Ui,
    key: &str,
    l: LevelsChannel,
    counts: Option<&[u64]>,
    tint: Color,
    w: f32,
    set: impl Fn(&mut AppState, LevelsChannel, Edit) + Clone + 'static,
) -> El {
    let t = ui.t;
    let h = handles(&l);
    let drag = |group: std::ops::Range<usize>, set: _| {
        let set: Box<dyn Fn(&mut AppState, LevelsChannel, Edit)> = set;
        move |st: &mut AppState, d: &mut Drag, _: &mut rune::Tx| {
            let to = level(d.x, w);
            match d.phase {
                Phase::Down => {
                    st.commit_typing();
                    let i = nearest(&l, group.clone(), to);
                    st.panels.properties.handle = Some((i, l));
                    set(st, l, Edit::Begin);
                }
                Phase::Move => {
                    if let Some((i, start)) = st.panels.properties.handle {
                        set(st, moved(start, i, to), Edit::Change);
                    }
                }
                Phase::Up => {
                    let Some((i, start)) = st.panels.properties.handle.take() else {
                        return;
                    };
                    // A press without a move also puts the handle there.
                    set(st, if d.cancelled() { start } else { moved(start, i, to) }, Edit::End);
                }
            }
        }
    };
    let mut graph = el()
        .key(format!("{key}-input-graph"))
        .role("slider")
        .size(w, GRAPH_H + 18.0)
        .hit()
        .on_drag(drag(0..3, Box::new(set.clone())))
        .child(el().absolute(0.0, 0.0).size(w, GRAPH_H).radius(size::R_FIELD).fill(t.control));
    if let Some(c) = counts {
        graph = graph.child(el().absolute(PAD, 4.0).size(w - 2.0 * PAD, GRAPH_H - 4.0).child(histogram::view(
            c,
            w - 2.0 * PAD,
            GRAPH_H - 4.0,
            alpha(tint, 0.8),
        )));
    }
    for (v, fill) in [(h[0], rgb(0, 0, 0)), (h[1], rgb(128, 128, 128)), (h[2], rgb(255, 255, 255))] {
        graph = graph.child(handle(ui, position(v, w), GRAPH_H + 3.0, fill));
    }
    let mut output =
        el().key(format!("{key}-output-strip")).role("slider").size(w, STRIP_H + 18.0).hit().on_drag(drag(3..5, Box::new(set.clone()))).child(
            el().absolute(PAD, 0.0)
                .size(w - 2.0 * PAD, STRIP_H)
                .radius(3.0)
                .clip_rounded(3.0)
                .child(el().w_full().h_full().pixels_fit(&strip(128), SurfaceFit::Stretch)),
        );
    for (v, fill) in [(h[3], rgb(0, 0, 0)), (h[4], rgb(255, 255, 255))] {
        output = output.child(handle(ui, position(v, w), STRIP_H + 2.0, fill));
    }

    // A number changes one value and keeps the order of the input levels.
    let field = |name: &'static str, n: Num, write: fn(&mut LevelsChannel, f32), w: f32| {
        let set = set.clone();
        ui.num_field(&format!("{key}-{name}"), "", n, w, move |st, v, e| {
            let mut c = l;
            write(&mut c, v);
            set(st, c, e);
        })
        .help(match name {
            "black" => "Black input level",
            "gamma" => "Gamma of the middle tones",
            "white" => "White input level",
            "out-black" => "Black output level",
            _ => "White output level",
        })
    };
    let third = ((w - 16.0) / 3.0).floor();
    let numbers = row()
        .w(w)
        .justify_between()
        .child(field("black", Num::new(l.input_black as f32, 0.0, 253.0, ""), |c, v| *c = moved(*c, 0, v), third))
        .child(field("gamma", Num::new(l.gamma, 0.1, 9.99, "").step(0.05, 2), |c, v| c.gamma = v.clamp(0.1, 9.99), third))
        .child(field("white", Num::new(l.input_white as f32, 2.0, 255.0, ""), |c, v| *c = moved(*c, 2, v), third));
    let output_numbers = row()
        .w(w)
        .justify_between()
        .child(field("out-black", Num::new(l.output_black as f32, 0.0, 255.0, ""), |c, v| *c = moved(*c, 3, v), third))
        .child(row().h(size::FIELD_H).items_center().child(ui.hint("Output levels")))
        .child(field("out-white", Num::new(l.output_white as f32, 0.0, 255.0, ""), |c, v| *c = moved(*c, 4, v), third));
    col().w(w).gap(8.0).child(graph).child(numbers).child(ui.gap(2.0)).child(output).child(output_numbers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_handle_and_the_gamma_agree() {
        let l = LevelsChannel { input_black: 20, input_white: 220, ..LevelsChannel::default() };
        assert_eq!(handles(&l)[1], 120.0);
        for gamma in [0.4, 1.0, 1.8] {
            let g = LevelsChannel { gamma, ..l };
            let back = moved(l, 1, handles(&g)[1]);
            assert!((back.gamma - gamma).abs() <= 0.02, "{gamma}: {}", back.gamma);
        }
    }

    #[test]
    fn handles_never_cross() {
        let l = LevelsChannel { input_black: 100, input_white: 120, ..LevelsChannel::default() };
        assert_eq!(moved(l, 0, 250.0).input_black, 119);
        assert_eq!(moved(l, 2, 0.0).input_white, 101);
        assert_eq!(moved(LevelsChannel::default(), 2, 0.0).input_white, 2);
        assert_eq!(moved(LevelsChannel::default(), 0, 255.0).input_black, 253);
        assert!((0.1..=9.99).contains(&moved(l, 1, 0.0).gamma) && (0.1..=9.99).contains(&moved(l, 1, 255.0).gamma));
        // Output levels can cross: this inverts the picture.
        assert_eq!(moved(l, 3, 255.0).output_black, 255);
    }

    #[test]
    fn a_press_takes_the_nearest_handle() {
        let l = LevelsChannel::default();
        assert_eq!([10.0, 120.0, 250.0].map(|v| nearest(&l, 0..3, v)), [0, 1, 2]);
        assert_eq!([10.0, 250.0].map(|v| nearest(&l, 3..5, v)), [3, 4]);
        // Handles at the same place: a press on the right side takes the right one.
        let same = LevelsChannel { output_black: 100, output_white: 100, ..l };
        assert_eq!((nearest(&same, 3..5, 120.0), nearest(&same, 3..5, 80.0)), (4, 3));
    }
}
