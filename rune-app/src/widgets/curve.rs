//! The curve editor: points on a graph with a histogram.
//!
//! The line comes from the function of the engine, so it shows exactly what the pixels get.

use rattlecraft_engine::studio5::adjust::curve::{Curve, CurveHit, Interpolation};
use rune::{Color, Drag, El, LineCap, Phase, Shape, canvas, col, el, row};

use super::histogram;
use crate::app::AppState;
use crate::ui::kit::alpha;
use crate::ui::tokens::size;
use crate::ui::{Edit, Look, Num, Ui, icons};

/// The height of the graph.
pub const GRAPH_H: f32 = 200.0;
/// The height of the complete editor.
pub const H: f32 = GRAPH_H + 8.0 + size::FIELD_H;
/// Space at the edges, so that the end points are completely visible.
const PAD: f32 = 6.0;
/// A press nearer than this to a point selects the point.
const NEAR: f32 = 9.0;
/// A point that goes this far out of the graph is deleted.
const OUT: f32 = 18.0;

/// The drag of a point.
#[derive(Clone)]
pub struct CurveDrag {
    /// The curve before the press, and the curve with the point that the press added.
    start: Curve,
    base: Curve,
    index: usize,
    from: [f32; 2],
    moved: bool,
}

/// The size of the graph and the mapping between pixels and levels.
#[derive(Clone, Copy)]
struct Graph {
    w: f32,
}

impl Graph {
    fn level(&self, x: f32, y: f32) -> [f32; 2] {
        [(x - PAD) / (self.w - 2.0 * PAD) * 255.0, (1.0 - (y - PAD) / (GRAPH_H - 2.0 * PAD)) * 255.0]
    }

    fn at(&self, p: [f32; 2]) -> [f32; 2] {
        [PAD + p[0] / 255.0 * (self.w - 2.0 * PAD), PAD + (1.0 - p[1] / 255.0) * (GRAPH_H - 2.0 * PAD)]
    }

    fn outside(&self, x: f32, y: f32) -> bool {
        x < -OUT || y < -OUT || x > self.w + OUT || y > GRAPH_H + OUT
    }

    /// The start of a drag: takes a point, or adds one.
    fn press(&self, curve: &Curve, method: Interpolation, x: f32, y: f32) -> CurveDrag {
        let mut base = curve.clone();
        // A curve from the pencil gets points when a person edits it here.
        base.to_points();
        let near = |p: &[f32; 2]| {
            let q = self.at(*p);
            (q[0] - x).hypot(q[1] - y)
        };
        let nearest = (0..base.points.len()).min_by(|a, b| near(&base.points[*a]).total_cmp(&near(&base.points[*b]))).unwrap_or(0);
        let index = if base.points.get(nearest).is_some_and(|p| near(p) <= NEAR) {
            nearest
        } else {
            let [lx, ly] = self.level(x, y);
            // A press on the line adds the point on the line, so the curve does not jump.
            let ly = match base.hit_test(lx, ly, 10.0, method) {
                Some(CurveHit::Line(p)) => p[1],
                _ => ly,
            };
            base.insert_point(lx, ly).unwrap_or(nearest)
        };
        CurveDrag { start: curve.clone(), base, index, from: [x, y], moved: false }
    }

    /// The curve for a position of the pointer. The second value is the selected point.
    fn drag(&self, d: &CurveDrag, x: f32, y: f32) -> (Curve, Option<usize>) {
        let mut c = d.base.clone();
        if !d.moved {
            return (c, Some(d.index));
        }
        if self.outside(x, y) && c.remove_point(d.index) {
            return (c, None);
        }
        let [lx, ly] = self.level(x, y);
        c.move_point(d.index, lx.round(), ly.round());
        (c, Some(d.index))
    }
}

/// The graph and the numbers of the selected point.
#[allow(clippy::too_many_arguments)]
pub fn view(
    ui: &Ui,
    key: &str,
    curve: &Curve,
    method: Interpolation,
    counts: Option<&[u64]>,
    tint: Color,
    w: f32,
    set: impl Fn(&mut AppState, Curve, Edit) + Clone + 'static,
) -> El {
    let t = ui.t;
    let g = Graph { w };
    let inner = [w - 2.0 * PAD, GRAPH_H - 2.0 * PAD];
    let mut shape = Shape::new();
    if let Some(c) = counts {
        shape = histogram::draw(shape, &histogram::heights(c, inner[0] as usize), [PAD, GRAPH_H - PAD], inner[1], alpha(tint, 0.16));
    }
    for i in 0..=4 {
        let k = i as f32 / 4.0;
        let (x, y) = ((PAD + inner[0] * k).round() + 0.5, (PAD + inner[1] * k).round() + 0.5);
        shape = shape.line([x, PAD], [x, GRAPH_H - PAD], 1.0, LineCap::Butt, t.line).line([PAD, y], [w - PAD, y], 1.0, LineCap::Butt, t.line);
    }
    shape = shape.line(g.at([0.0, 0.0]), g.at([255.0, 255.0]), 1.0, LineCap::Butt, t.line_strong);
    let line: Vec<[f32; 2]> = curve.sample(method).iter().enumerate().map(|(i, y)| g.at([i as f32, y.clamp(0.0, 255.0)])).collect();
    shape = shape.stroke_with(line, false, 1.5, LineCap::Round, tint);

    let selected = ui.s.panels.properties.point.filter(|i| *i < curve.points.len() && curve.pencil.is_none());
    let (start, drag_set) = (curve.clone(), set.clone());
    let mut graph = el()
        .key(format!("{key}-graph"))
        .role("application")
        .size(w, GRAPH_H)
        .radius(size::R_FIELD)
        .fill(t.control)
        .hit()
        .on_drag(move |st: &mut AppState, d: &mut Drag, _| match d.phase {
            Phase::Down => {
                st.commit_typing();
                let drag = g.press(&start, method, d.x, d.y);
                let (base, added) = (drag.base.clone(), drag.base != start);
                st.panels.properties.point = Some(drag.index);
                st.panels.properties.curve_drag = Some(drag);
                drag_set(st, start.clone(), Edit::Begin);
                if added {
                    drag_set(st, base, Edit::Change);
                }
            }
            Phase::Move | Phase::Up => {
                let Some(mut drag) = st.panels.properties.curve_drag.take() else {
                    return;
                };
                drag.moved |= (d.x - drag.from[0]).hypot(d.y - drag.from[1]) > 2.0;
                if d.cancelled() {
                    st.panels.properties.point = None;
                    drag_set(st, drag.start, Edit::End);
                    return;
                }
                let (next, point) = g.drag(&drag, d.x, d.y);
                st.panels.properties.point = point;
                if d.phase == Phase::Up {
                    drag_set(st, next, Edit::End);
                } else {
                    st.panels.properties.curve_drag = Some(drag);
                    drag_set(st, next, Edit::Change);
                }
            }
        })
        .child(canvas(shape).size(w, GRAPH_H));
    if curve.pencil.is_none() {
        for (i, p) in curve.points.iter().enumerate() {
            let [x, y] = g.at(*p);
            let on = selected == Some(i);
            let side = if on { 9.0 } else { 7.0 };
            graph = graph.child(
                el().absolute((x - side * 0.5).round(), (y - side * 0.5).round())
                    .size(side, side)
                    .radius(side * 0.5)
                    .fill(if on { t.accent } else { t.knob })
                    .border(1.0, t.panel),
            );
        }
    }

    let mut numbers = row().w(w).h(size::FIELD_H).gap(8.0).items_center();
    match selected {
        Some(i) => {
            let p = curve.points[i];
            let (a, b, c) = (curve.clone(), curve.clone(), curve.clone());
            let (set_x, set_y, set_delete) = (set.clone(), set.clone(), set);
            let field_w = 92.0;
            numbers = numbers
                .child(ui.num_field(&format!("{key}-input"), "Input", Num::new(p[0].round(), 0.0, 255.0, ""), field_w, move |st, v, e| {
                    let mut c = a.clone();
                    c.move_point(i, v, p[1]);
                    set_x(st, c, e);
                }))
                .child(ui.num_field(&format!("{key}-output"), "Output", Num::new(p[1].round(), 0.0, 255.0, ""), field_w, move |st, v, e| {
                    let mut c = b.clone();
                    c.move_point(i, p[0], v);
                    set_y(st, c, e);
                }))
                .child(ui.spacer())
                .child(ui.icon_btn_sm(format!("{key}-delete"), &icons::TRASH, "Delete the point", Look::enabled(curve.points.len() > 2)).on_press(
                    move |st: &mut AppState| {
                        let mut next = c.clone();
                        if next.remove_point(i) {
                            st.panels.properties.point = None;
                            for e in [Edit::Begin, Edit::Change, Edit::End] {
                                set_delete(st, next.clone(), e);
                            }
                        }
                    },
                ));
        }
        None => numbers = numbers.child(ui.hint("Press the line to add a point. Drag a point out to delete it.")),
    }
    col().w(w).gap(8.0).child(graph).child(numbers)
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: Graph = Graph { w: 263.0 };

    #[test]
    fn positions_and_levels_agree() {
        for p in [[0.0, 0.0], [255.0, 255.0], [64.0, 200.0]] {
            let q = G.at(p);
            let r = G.level(q[0], q[1]);
            assert!((r[0] - p[0]).abs() < 0.01 && (r[1] - p[1]).abs() < 0.01);
        }
    }

    #[test]
    fn a_press_adds_a_point_a_drag_moves_it_and_a_drag_out_deletes_it() {
        let c = Curve::default();
        let [x, y] = G.at([128.0, 128.0]);
        let mut d = G.press(&c, Interpolation::Natural, x, y);
        assert_eq!((d.index, d.base.points.len()), (1, 3));
        assert!((d.base.points[1][1] - 128.0).abs() < 1.0, "the new point is on the line");
        d.moved = true;
        let [x, y] = G.at([140.0, 190.0]);
        let (moved, point) = G.drag(&d, x, y);
        assert_eq!((moved.points[1], point), ([140.0, 190.0], Some(1)));
        // The end points stop the point.
        assert_eq!(G.drag(&d, 262.0, 20.0).0.points[1][0], 254.0);
        let (gone, point) = G.drag(&d, 120.0, -40.0);
        assert_eq!((gone.points.len(), point), (2, None));
        // The last two points stay.
        let d = CurveDrag { start: c.clone(), base: c.clone(), index: 0, from: [0.0; 2], moved: true };
        assert_eq!(G.drag(&d, -90.0, 400.0).0.points.len(), 2);
    }

    #[test]
    fn a_press_on_a_point_selects_it_and_changes_nothing() {
        let c = Curve::from_points(&[(0.0, 0.0), (100.0, 150.0), (255.0, 255.0)]);
        let [x, y] = G.at([100.0, 150.0]);
        let d = G.press(&c, Interpolation::Natural, x + 5.0, y - 4.0);
        assert_eq!((d.index, &d.base), (1, &c));
        assert_eq!(G.drag(&d, x + 6.0, y - 4.0).0, c);
    }
}
