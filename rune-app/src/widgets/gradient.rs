//! The gradient editor: a bar with color stops.

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::studio5::adjust::gradient::{Gradient, GradientHit, GradientMethod};
use rune::{Drag, El, Phase, Pixels, SurfaceFit, col, el, row};

use super::params::color_of;
use crate::app::AppState;
use crate::dialogs::color_picker;
use crate::ui::tokens::size;
use crate::ui::{Edit, Look, Num, Ui, icons};

const BAR_H: f32 = 20.0;
const STOP: [f32; 2] = [12.0, 16.0];
const PAD: f32 = 6.0;
/// A stop that goes this far away from the bar is deleted.
const OUT: f32 = 24.0;
/// The height of the complete editor.
pub const H: f32 = BAR_H + 20.0 + 8.0 + size::FIELD_H;

/// The drag of a stop.
#[derive(Clone)]
pub struct StopDrag {
    start: Gradient,
    base: Gradient,
    index: usize,
    from: [f32; 2],
    moved: bool,
}

fn pos(x: f32, w: f32) -> f32 {
    ((x - PAD) / (w - 2.0 * PAD)).clamp(0.0, 1.0)
}

fn press(g: &Gradient, method: GradientMethod, x: f32, y: f32, w: f32) -> StopDrag {
    let mut base = g.clone();
    let at = pos(x, w);
    let index = match base.hit_color(at, 7.0 / (w - 2.0 * PAD)) {
        Some(GradientHit::Stop(i)) => i,
        _ => base.insert_color(at, method).unwrap_or(0),
    };
    StopDrag { start: g.clone(), base, index, from: [x, y], moved: false }
}

fn drag(d: &StopDrag, x: f32, y: f32, w: f32) -> (Gradient, Option<usize>) {
    let mut g = d.base.clone();
    if !d.moved {
        return (g, Some(d.index));
    }
    if (y < -OUT || y > BAR_H + 20.0 + OUT) && g.remove_color(d.index) {
        return (g, None);
    }
    let i = g.move_color(d.index, pos(x, w));
    (g, i.or(Some(d.index)))
}

pub fn view(ui: &Ui, key: &str, g: &Gradient, method: GradientMethod, w: f32, set: impl Fn(&mut AppState, Gradient, Edit) + Clone + 'static) -> El {
    let t = ui.t;
    let px: Vec<u8> = g.bar(128, method, false).into_iter().flat_map(|c| [c[0], c[1], c[2], 255]).collect();
    let (start, drag_set) = (g.clone(), set.clone());
    let mut bar = el()
        .key(format!("{key}-bar"))
        .role("slider")
        .size(w, BAR_H + 20.0)
        .hit()
        .on_drag(move |st: &mut AppState, d: &mut Drag, _| match d.phase {
            Phase::Down => {
                st.commit_typing();
                let p = press(&start, method, d.x, d.y, w);
                let (base, added) = (p.base.clone(), p.base != start);
                st.panels.properties.point = Some(p.index);
                st.panels.properties.stop_drag = Some(p);
                drag_set(st, start.clone(), Edit::Begin);
                if added {
                    drag_set(st, base, Edit::Change);
                }
            }
            Phase::Move | Phase::Up => {
                let Some(mut p) = st.panels.properties.stop_drag.take() else {
                    return;
                };
                p.moved |= (d.x - p.from[0]).hypot(d.y - p.from[1]) > 2.0;
                if d.cancelled() {
                    st.panels.properties.point = None;
                    drag_set(st, p.start, Edit::End);
                    return;
                }
                let (next, point) = drag(&p, d.x, d.y, w);
                st.panels.properties.point = point;
                if d.phase == Phase::Up {
                    drag_set(st, next, Edit::End);
                } else {
                    st.panels.properties.stop_drag = Some(p);
                    drag_set(st, next, Edit::Change);
                }
            }
        })
        .child(
            el().absolute(PAD, 0.0)
                .size(w - 2.0 * PAD, BAR_H)
                .radius(3.0)
                .clip_rounded(3.0)
                .border(1.0, t.line_strong)
                .child(el().w_full().h_full().pixels_fit(&Pixels::from_rgba(128, 1, px), SurfaceFit::Stretch)),
        );
    let selected = ui.s.panels.properties.point.filter(|i| *i < g.colors.len());
    for (i, s) in g.colors.iter().enumerate() {
        let x = PAD + s.pos * (w - 2.0 * PAD) - STOP[0] * 0.5;
        let on = selected == Some(i);
        let c = Rgba8::new(s.color[0], s.color[1], s.color[2], 255);
        bar = bar.child(
            el().absolute(x.round(), BAR_H + 2.0)
                .size(STOP[0], STOP[1])
                .radius(3.0)
                .fill(color_of(c))
                .border(if on { 2.0 } else { 1.0 }, if on { t.accent } else { t.text2 }),
        );
    }
    let mut line = row().w(w).h(size::FIELD_H).gap(8.0).items_center();
    match selected {
        Some(i) => {
            let s = g.colors[i];
            let c = Rgba8::new(s.color[0], s.color[1], s.color[2], 255);
            let (a, b, d) = (g.clone(), g.clone(), g.clone());
            let (set_color, set_pos, set_delete) = (set.clone(), set.clone(), set);
            line = line
                .child(ui.swatch(format!("{key}-color"), color_of(c), 24.0).role("button").help("Change the color of the stop").hit().on_press(
                    move |st: &mut AppState| {
                        let (g, set) = (a.clone(), set_color.clone());
                        color_picker::pick(st, "Color of the stop", c, move |st, c, e| {
                            let mut g = g.clone();
                            if let Some(s) = g.colors.get_mut(i) {
                                s.color = [c.r, c.g, c.b];
                            }
                            set(st, g, e);
                        });
                    },
                ))
                .child(ui.num_field(&format!("{key}-pos"), "Position", Num::percent((s.pos * 100.0).round()), 120.0, move |st, v, e| {
                    let mut g = b.clone();
                    st.panels.properties.point = g.move_color(i, v / 100.0).or(Some(i));
                    set_pos(st, g, e);
                }))
                .child(ui.spacer())
                .child(ui.icon_btn_sm(format!("{key}-delete"), &icons::TRASH, "Delete the stop", Look::enabled(g.colors.len() > 2)).on_press(
                    move |st: &mut AppState| {
                        let mut g = d.clone();
                        if g.remove_color(i) {
                            st.panels.properties.point = None;
                            for e in [Edit::Begin, Edit::Change, Edit::End] {
                                set_delete(st, g.clone(), e);
                            }
                        }
                    },
                ));
        }
        None => line = line.child(ui.hint("Press a stop to change its color, or the bar to add one.")),
    }
    col().w(w).gap(8.0).child(bar).child(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_can_be_added_moved_and_deleted() {
        let g = Gradient::two([0; 3], [255; 3]);
        let mut d = press(&g, GradientMethod::Classic, 131.5, 10.0, 263.0);
        assert_eq!((d.base.colors.len(), d.index), (3, 1));
        assert_eq!(drag(&d, 131.5, 10.0, 263.0).0, d.base);
        d.moved = true;
        let (moved, i) = drag(&d, 60.0, 10.0, 263.0);
        assert!((moved.colors[i.unwrap()].pos - pos(60.0, 263.0)).abs() < 1e-4);
        let (gone, i) = drag(&d, 60.0, 90.0, 263.0);
        assert_eq!((gone.colors.len(), i), (2, None));
        // A press on a stop does not add one.
        assert_eq!(press(&g, GradientMethod::Classic, 7.0, 30.0, 263.0).base, g);
    }
}
