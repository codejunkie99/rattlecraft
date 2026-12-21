//! The Navigator panel: a small picture with the visible area, the view, the histogram, the color under the pointer and
//! facts about the document.

use rattlecraft_engine::algo::Histogram;
use rune::{Drag, El, Phase, Shape, SurfaceFit, canvas, col, el, row};

use super::W;
use crate::app::AppState;
use crate::geometry::{Fit, MAX_ZOOM, MIN_ZOOM, Rect};
use crate::scenes::Scene;
use crate::ui::kit::alpha;
use crate::ui::tokens::*;
use crate::ui::{Edit, Look, Num, Ui, icons};
use crate::widgets::histogram;

#[derive(Default)]
pub struct State {
    /// The channel of the histogram: all colors, red, green, blue, or brightness.
    pub channel: usize,
}

const PICTURE_H: f32 = 164.0;
const GRAPH_H: f32 = 72.0;
const CHANNELS: [&str; 5] = ["RGB", "Red", "Green", "Blue", "Luma"];

pub fn header(ui: &Ui) -> Option<El> {
    let fit = ui.icon_btn_sm("navigator-fit", &icons::ZOOM, "Show the complete picture", Look::Idle).on_press(|st: &mut AppState| {
        let v = &mut st.tab_mut().view;
        (v.fit, v.angle, v.flip) = (Fit::Screen, 0.0, false);
    });
    Some(row().child(fit))
}

/// The scale of the small picture and its left upper corner in the panel.
fn frame(doc: [u32; 2]) -> (f32, [f32; 2]) {
    let [w, h] = doc.map(|v| v.max(1) as f32);
    let k = (W / w).min(PICTURE_H / h);
    (k, [((W - w * k) * 0.5).round(), ((PICTURE_H - h * k) * 0.5).round()])
}

/// Moves the view, so that a position of the small picture is in the middle of the stage.
fn center_at(st: &mut AppState, p: [f32; 2]) {
    let (k, at) = frame(st.doc_size());
    st.change_view(|v, stage, doc| {
        v.fit = Fit::Free;
        v.center = [(p[0] - at[0]) / k, (p[1] - at[1]) / k];
        v.keep_visible(stage, doc);
    });
}

fn navigator(ui: &Ui) -> El {
    let doc = ui.s.doc_size();
    let (k, at) = frame(doc);
    let size = doc.map(|v| (v.max(1) as f32 * k).round().max(1.0));
    let mut out = el()
        .key("navigator")
        .role("slider")
        .help("Drag to move the visible area")
        .size(W, PICTURE_H)
        .radius(size::R_FIELD)
        .clip_rounded(size::R_FIELD)
        .fill(ui.t.stage)
        .hit()
        .on_drag(|st: &mut AppState, d: &mut Drag, _: &mut rune::Tx| {
            if d.phase != Phase::Up {
                center_at(st, [d.x, d.y]);
            }
        });
    if let Some(px) = ui.s.navigator_image([W as u32, PICTURE_H as u32]) {
        out = out.child(el().absolute(at[0], at[1]).size(size[0], size[1]).pixels_fit(&px, SurfaceFit::Fill));
    }
    let xf = ui.s.xform();
    let stage = ui.s.stage_size();
    let area = Rect::new(0.0, 0.0, stage[0], stage[1]).corners().map(|p| {
        let q = xf.to_doc(p);
        // A line outside the panel is not visible, so its exact place is not important.
        [(at[0] + q[0] * k).clamp(-W, 2.0 * W), (at[1] + q[1] * k).clamp(-W, 2.0 * W)]
    });
    let lines =
        Shape::new().stroke_with(area.to_vec(), true, 3.0, rune::LineCap::Round, rgba(0, 0, 0, 0.35)).stroke_with(area.to_vec(), true, 1.5, rune::LineCap::Round, ui.t.accent);
    out.child(el().absolute(0.0, 0.0).size(W, PICTURE_H).child(canvas(lines).size(W, PICTURE_H)))
}

fn view_controls(ui: &Ui) -> El {
    let v = ui.s.doc_view();
    let zoom = Num::new(v.zoom * 100.0, MIN_ZOOM * 100.0, MAX_ZOOM * 100.0, "%").step(5.0, 0).curve(3.0);
    // The angle is from 0 to 360 or negative after a rotation with the tool.
    let angle = (v.angle + 180.0).rem_euclid(360.0) - 180.0;
    col()
        .w(W)
        .gap(6.0)
        .child(ui.slider("navigator-zoom", "Zoom", zoom, 100.0, W, |st, z, phase| {
            if phase != Edit::Begin {
                st.change_view(|v, stage, _| v.zoom_at(z / 100.0, [stage[0] * 0.5, stage[1] * 0.5], stage));
            }
        }))
        .child(ui.slider("navigator-angle", "Rotation", Num::new(angle, -180.0, 180.0, "°"), 0.0, W, |st, a, phase| {
            if phase != Edit::Begin {
                st.change_view(|v, _, _| v.angle = a);
            }
        }))
        .child(ui.switch_row("navigator-mirror", "Mirror the view", v.flip, |st, on| st.change_view(|v, _, _| v.flip = on)))
}

// ---- Histogram ----

/// The numbers below the histogram.
#[derive(Debug, PartialEq)]
struct Numbers {
    mean: f32,
    median: usize,
    deviation: f32,
    /// Part of the pixels at the ends of the range, in percent.
    dark: f32,
    light: f32,
}

fn numbers(counts: &[u64]) -> Numbers {
    let total: u64 = counts.iter().sum();
    let n = total.max(1) as f64;
    let mean = counts.iter().enumerate().map(|(i, c)| i as f64 * *c as f64).sum::<f64>() / n;
    let var = counts.iter().enumerate().map(|(i, c)| (i as f64 - mean).powi(2) * *c as f64).sum::<f64>() / n;
    let mut seen = 0u64;
    let median = counts
        .iter()
        .position(|c| {
            seen += c;
            seen * 2 >= total && total > 0
        })
        .unwrap_or(0);
    let part = |c: Option<&u64>| (c.copied().unwrap_or(0) as f64 / n * 100.0) as f32;
    Numbers { mean: mean as f32, median, deviation: var.sqrt() as f32, dark: part(counts.first()), light: part(counts.last()) }
}

fn counts(h: &Histogram, channel: usize) -> Vec<u64> {
    let list = |v: &[u32]| v.iter().map(|c| *c as u64).collect::<Vec<_>>();
    match channel {
        1 => list(&h.r),
        2 => list(&h.g),
        3 => list(&h.b),
        4 => list(&h.luma),
        _ => h.r.iter().zip(&h.g).zip(&h.b).map(|((r, g), b)| *r as u64 + *g as u64 + *b as u64).collect(),
    }
}

fn histogram_view(ui: &Ui) -> El {
    let h = ui.s.histogram();
    let channel = ui.s.panels.info.channel.min(CHANNELS.len() - 1);
    let all = counts(&h, channel);
    let colors = [rgb(224, 86, 86), rgb(82, 180, 104), rgb(88, 134, 236)];
    let columns = W as usize;
    let mut shape = Shape::new();
    if channel == 0 {
        for (list, c) in [&h.r, &h.g, &h.b].into_iter().zip(colors) {
            shape = histogram::draw(shape, &histogram::heights(list, columns), [0.0, GRAPH_H], GRAPH_H - 4.0, alpha(c, 0.55));
        }
    } else {
        let c = colors.get(channel - 1).copied().unwrap_or(ui.t.text2);
        shape = histogram::draw(shape, &histogram::heights(&all, columns), [0.0, GRAPH_H], GRAPH_H - 4.0, alpha(c, 0.85));
    }
    let n = numbers(&all);
    let half = (W - 16.0) * 0.5;
    let value = |name: &str, v: String| row().w(half).h(22.0).items_center().justify_between().child(ui.hint(name)).child(ui.text(v, TY_SMALL_MED, ui.t.text));
    col()
        .w(W)
        .gap(6.0)
        .child(ui.section("Histogram"))
        .child(ui.segmented("histogram-channel", &CHANNELS, channel, W, |st, i| st.panels.info.channel = i))
        .child(el().size(W, GRAPH_H).radius(size::R_FIELD).clip_rounded(size::R_FIELD).fill(ui.t.control).child(canvas(shape).size(W, GRAPH_H)))
        .child(
            col()
                .w(W)
                .child(row().gap(16.0).child(value("Mean", format!("{:.1}", n.mean))).child(value("Median", n.median.to_string())))
                .child(row().gap(16.0).child(value("Deviation", format!("{:.1}", n.deviation))).child(value("Pixels", h.total_pixels.to_string())))
                .child(row().gap(16.0).child(value("Clipped dark", percent(n.dark))).child(value("Clipped light", percent(n.light)))),
        )
}

fn percent(v: f32) -> String {
    if v > 0.0 && v < 0.1 { "<0.1%".into() } else { format!("{v:.1}%") }
}

// ---- Color under the pointer ----

fn hsb([r, g, b]: [u8; 3]) -> [f32; 3] {
    let c = [r, g, b].map(|v| v as f32 / 255.0);
    let (hi, lo) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let d = hi - lo;
    let h = if d == 0.0 {
        0.0
    } else if hi == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0)
    } else if hi == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    [h * 60.0, if hi == 0.0 { 0.0 } else { d / hi * 100.0 }, hi * 100.0]
}

/// The simple conversion without a color profile.
fn cmyk([r, g, b]: [u8; 3]) -> [f32; 4] {
    let c = [r, g, b].map(|v| 1.0 - v as f32 / 255.0);
    let k = c[0].min(c[1]).min(c[2]);
    let part = |v: f32| {
        if k >= 1.0 { 0.0 } else { (v - k) / (1.0 - k) * 100.0 }
    };
    [part(c[0]), part(c[1]), part(c[2]), k * 100.0]
}

/// Position and color of the pixel under the pointer.
fn pixel(st: &AppState) -> Option<([u32; 2], [u8; 4])> {
    let p = st.xform().to_doc(st.hover?);
    let [w, h] = st.doc_size();
    if p[0] < 0.0 || p[1] < 0.0 || p[0] >= w as f32 || p[1] >= h as f32 {
        return None;
    }
    let (x, y) = (p[0] as u32, p[1] as u32);
    let flat = st.flat();
    let i = (y as usize * flat.w as usize + x as usize) * 4;
    let c = flat.data.get(i..i + 4)?;
    Some(([x, y], [c[0], c[1], c[2], c[3]]))
}

fn pointer(ui: &Ui) -> El {
    let now = pixel(ui.s);
    let line = |name: &str, v: String| row().w(W).h(22.0).items_center().justify_between().child(ui.hint(name)).child(ui.text(v, TY_SMALL_MED, ui.t.text));
    let none = || "–".to_string();
    let texts = now.map(|(at, [r, g, b, a])| {
        let (q, c) = (hsb([r, g, b]), cmyk([r, g, b]));
        [
            format!("{r}, {g}, {b}"),
            format!("{:.0}°, {:.0}%, {:.0}%", q[0], q[1], q[2]),
            format!("{:.0}, {:.0}, {:.0}, {:.0}%", c[0], c[1], c[2], c[3]),
            format!("{:.0}%", a as f32 / 2.55),
            format!("{}, {} px", at[0], at[1]),
        ]
    });
    let get = |i: usize| texts.as_ref().map_or_else(none, |t| t[i].clone());
    let swatch = match now {
        Some((_, [r, g, b, a])) if a > 0 => ui.swatch("pointer-color", rgb(r, g, b), 16.0),
        _ => el().size(16.0, 16.0).radius(4.0).border(1.0, ui.t.line),
    };
    col()
        .w(W)
        .child(row().w(W).h(28.0).items_center().justify_between().child(ui.text("Under the pointer", TY_MED, ui.t.text)).child(swatch))
        .child(line("RGB", get(0)))
        .child(line("HSB", get(1)))
        .child(line("CMYK", get(2)))
        .child(line("Opacity", get(3)))
        .child(line("Position", get(4)))
}

fn document(ui: &Ui) -> El {
    let d = &ui.s.session().doc;
    let ppi = d.ppi.max(1) as f32;
    let cm = |px: u32| px as f32 / ppi * 2.54;
    let line = |name: &str, v: String| row().w(W).h(22.0).items_center().justify_between().child(ui.hint(name)).child(ui.text(v, TY_SMALL_MED, ui.t.text));
    let bytes = d.w as f64 * d.h as f64 * 4.0 / (1024.0 * 1024.0);
    col()
        .w(W)
        .child(ui.section("Document"))
        .child(line("Size", format!("{} × {} px", d.w, d.h)))
        .child(line("Print size", format!("{:.1} × {:.1} cm at {ppi:.0} ppi", cm(d.w), cm(d.h))))
        .child(line("Layers", d.layers.len().to_string()))
        .child(line("Size without layers", format!("{bytes:.1} MB")))
}

pub fn view(ui: &Ui) -> El {
    let space = || ui.gap(4.0);
    col()
        .w(W)
        .gap(6.0)
        .child(navigator(ui))
        .child(space())
        .child(view_controls(ui))
        .child(space())
        .child(histogram_view(ui))
        .child(space())
        .child(pointer(ui))
        .child(space())
        .child(document(ui))
}

pub fn scenes() -> Vec<Scene> {
    vec![("navigator", |s| {
        s.show_panel(super::Panel::Info);
        s.change_view(|v, stage, _| v.zoom_at(2.0, [stage[0] * 0.4, stage[1] * 0.4], stage));
        s.hover = Some([320.0, 240.0]);
    })]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_of_a_histogram() {
        let mut c = vec![0u64; 256];
        (c[0], c[100], c[255]) = (1, 2, 1);
        let n = numbers(&c);
        assert_eq!((n.median, n.dark, n.light), (100, 25.0, 25.0));
        assert!((n.mean - 113.75).abs() < 0.01);
        assert!((n.deviation - 91.54).abs() < 0.1, "{}", n.deviation);
        assert_eq!(numbers(&[0; 256]), Numbers { mean: 0.0, median: 0, deviation: 0.0, dark: 0.0, light: 0.0 });
    }

    #[test]
    fn colors_in_other_models() {
        assert_eq!(hsb([255, 0, 0]), [0.0, 100.0, 100.0]);
        assert_eq!(hsb([0, 0, 255])[0], 240.0);
        assert_eq!(hsb([0, 0, 0]), [0.0, 0.0, 0.0]);
        assert_eq!(cmyk([0, 0, 0]), [0.0, 0.0, 0.0, 100.0]);
        assert_eq!(cmyk([255, 0, 0]), [0.0, 100.0, 100.0, 0.0]);
    }

    #[test]
    fn a_drag_in_the_small_picture_moves_the_view() {
        let mut st = AppState::new(true);
        st.change_view(|v, stage, _| v.zoom_at(8.0, [0.0, 0.0], stage));
        let (k, at) = frame(st.doc_size());
        let [w, h] = st.doc_size().map(|v| v as f32 * 0.5);
        center_at(&mut st, [at[0] + w * k, at[1] + h * k]);
        let v = st.doc_view();
        assert!((v.center[0] - w).abs() < 1.0 && (v.center[1] - h).abs() < 1.0, "{:?}", v.center);
        assert_eq!(v.fit, Fit::Free);
    }

    #[test]
    fn the_pixel_under_the_pointer() {
        let mut st = AppState::new(true);
        assert!(pixel(&st).is_none());
        let p = st.xform().to_stage([10.5, 20.5]);
        st.hover = Some(p);
        assert_eq!(pixel(&st).map(|v| v.0), Some([10, 20]));
        st.hover = Some([-5000.0, 0.0]);
        assert!(pixel(&st).is_none());
    }
}
