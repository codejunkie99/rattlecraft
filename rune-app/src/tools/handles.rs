//! Lines and handles on the stage. All positions are stage positions.

use rune::{Color, LineCap, Shape};

use crate::geometry::{Rect, ViewXform};
use crate::ui::tokens::rgba;

/// Lines on the picture have a light and a dark part, so that they are visible on each color.
pub const LIGHT: Color = rgba(255, 255, 255, 1.0);
pub const DARK: Color = rgba(0, 0, 0, 0.75);
/// The color of handles, paths and frames.
pub const FRAME: Color = rgba(66, 133, 255, 1.0);
/// Guides, and the lines that a layer sticks to.
pub const GUIDE: Color = rgba(255, 74, 158, 1.0);

/// Half of the side of a handle, and the distance at which the pointer catches it.
pub const HANDLE: f32 = 3.5;
pub const CATCH: f32 = 9.0;

pub fn line(shape: Shape, a: [f32; 2], b: [f32; 2], color: Color) -> Shape {
    shape.line(a, b, 1.0, LineCap::Butt, color)
}

/// A line that is visible on each color.
pub fn clear_line(shape: Shape, points: &[[f32; 2]], closed: bool) -> Shape {
    shape.stroke_with(points.to_vec(), closed, 2.5, LineCap::Butt, rgba(0, 0, 0, 0.35)).stroke_with(
        points.to_vec(),
        closed,
        1.0,
        LineCap::Butt,
        LIGHT,
    )
}

pub fn frame(shape: Shape, points: &[[f32; 2]], closed: bool) -> Shape {
    shape.stroke_with(points.to_vec(), closed, 1.5, LineCap::Butt, FRAME)
}

/// A square handle: white with a colored border, or full color if it is selected.
pub fn handle(shape: Shape, p: [f32; 2], selected: bool) -> Shape {
    let (x, y) = (p[0].round(), p[1].round());
    let r = HANDLE;
    shape
        .rect([x - r - 1.0, y - r - 1.0, 2.0 * r + 2.0, 2.0 * r + 2.0], FRAME)
        .rect([x - r, y - r, 2.0 * r, 2.0 * r], if selected { FRAME } else { LIGHT })
}

/// A round handle for curves and rotation.
pub fn knob(shape: Shape, p: [f32; 2], selected: bool) -> Shape {
    let shape = shape.stroke_with(circle(p, 2.0, 10), true, 5.5, LineCap::Butt, FRAME);
    if selected { shape } else { shape.stroke_with(circle(p, 1.4, 10), true, 3.2, LineCap::Butt, LIGHT) }
}

pub fn circle(c: [f32; 2], r: f32, steps: usize) -> Vec<[f32; 2]> {
    (0..steps)
        .map(|i| {
            let (s, k) = (i as f32 / steps as f32 * std::f32::consts::TAU).sin_cos();
            [c[0] + r * k, c[1] + r * s]
        })
        .collect()
}

/// An ellipse of the document on the stage.
pub fn ellipse(r: Rect, xf: &ViewXform) -> Vec<[f32; 2]> {
    let steps = ((r.w.max(r.h) * xf.zoom).sqrt() * 4.0).clamp(24.0, 160.0) as usize;
    (0..steps)
        .map(|i| {
            let (s, k) = (i as f32 / steps as f32 * std::f32::consts::TAU).sin_cos();
            xf.to_stage([r.x + r.w * 0.5 * (1.0 + k), r.y + r.h * 0.5 * (1.0 + s)])
        })
        .collect()
}

/// A closed or open line with light and dark dashes, for selections.
pub fn dashes(mut shape: Shape, points: &[[f32; 2]], closed: bool) -> Shape {
    const DASH: f32 = 4.0;
    if points.len() < 2 {
        return shape;
    }
    shape = shape.stroke_with(points.to_vec(), closed, 1.0, LineCap::Butt, LIGHT);
    let mut left = DASH;
    let mut dark = true;
    let mut run = vec![points[0]];
    let count = if closed { points.len() } else { points.len() - 1 };
    for i in 0..count {
        let (mut a, b) = (points[i], points[(i + 1) % points.len()]);
        loop {
            let len = crate::geometry::distance(a, b);
            if len < left {
                left -= len;
                run.push(b);
                break;
            }
            let k = if len > 0.0 { left / len } else { 0.0 };
            a = [a[0] + (b[0] - a[0]) * k, a[1] + (b[1] - a[1]) * k];
            run.push(a);
            if dark {
                shape = shape.stroke_with(std::mem::take(&mut run), false, 1.0, LineCap::Butt, DARK);
            }
            run = vec![a];
            dark = !dark;
            left = DASH;
        }
    }
    if dark && run.len() > 1 {
        shape = shape.stroke_with(run, false, 1.0, LineCap::Butt, DARK);
    }
    shape
}

/// The eight handles of a frame, from the top left corner clockwise.
pub fn frame_handles(q: &[[f32; 2]; 4]) -> [[f32; 2]; 8] {
    let mid = |a: [f32; 2], b: [f32; 2]| [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
    [q[0], mid(q[0], q[1]), q[1], mid(q[1], q[2]), q[2], mid(q[2], q[3]), q[3], mid(q[3], q[0])]
}

/// The index of the handle under the pointer.
pub fn caught(handles: &[[f32; 2]], at: [f32; 2]) -> Option<usize> {
    handles
        .iter()
        .enumerate()
        .map(|(i, h)| (i, crate::geometry::distance(*h, at)))
        .filter(|(_, d)| *d <= CATCH)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// The two corners of a frame that a drag makes. `square` gives equal sides, and `centered` puts the start in the center.
pub fn corners(start: [f32; 2], mut to: [f32; 2], square: bool, centered: bool) -> ([f32; 2], [f32; 2]) {
    if square {
        let side = (to[0] - start[0]).abs().max((to[1] - start[1]).abs());
        to = [start[0] + side.copysign(to[0] - start[0]), start[1] + side.copysign(to[1] - start[1])];
    }
    let from = if centered { [2.0 * start[0] - to[0], 2.0 * start[1] - to[1]] } else { start };
    (from, to)
}

/// The position on the nearest line from `start` whose angle is a multiple of `step` degrees.
pub fn snap_angle(start: [f32; 2], to: [f32; 2], step: f32) -> [f32; 2] {
    let d = [to[0] - start[0], to[1] - start[1]];
    let step = step.to_radians();
    let (sin, cos) = ((d[1].atan2(d[0]) / step).round() * step).sin_cos();
    let len = d[0] * cos + d[1] * sin;
    [start[0] + len * cos, start[1] + len * sin]
}

/// Moves one of the eight handles of a rectangle to a position. `ratio` keeps the proportions w / h.
pub fn drag_rect(r: Rect, handle: usize, to: [f32; 2], ratio: Option<f32>) -> Rect {
    let [x0, y0, x1, y1] = drag_sides(r, handle, to, ratio);
    Rect::from_points([x0, y0], [x1, y1])
}

/// The same, but the result is left, top, right and bottom. A handle that crosses the other side gives a mirrored result.
pub fn drag_sides(r: Rect, handle: usize, to: [f32; 2], ratio: Option<f32>) -> [f32; 4] {
    let (mut x0, mut y0, mut x1, mut y1) = (r.x, r.y, r.right(), r.bottom());
    if matches!(handle, 0 | 6 | 7) {
        x0 = to[0];
    }
    if matches!(handle, 2..=4) {
        x1 = to[0];
    }
    if matches!(handle, 0..=2) {
        y0 = to[1];
    }
    if matches!(handle, 4..=6) {
        y1 = to[1];
    }
    if let Some(k) = ratio.filter(|k| *k > 0.0) {
        let (w, h) = ((x1 - x0).abs(), (y1 - y0).abs());
        // The larger change decides. The opposite side or corner stays in place.
        let by_width = matches!(handle, 3 | 7) || (!matches!(handle, 1 | 5) && w / k >= h);
        if by_width {
            let nh = w / k;
            match handle {
                0..=2 => y0 = y1 - nh * (y1 - y0).signum(),
                4..=6 => y1 = y0 + nh * (y1 - y0).signum(),
                _ => {
                    let c = (y0 + y1) * 0.5;
                    (y0, y1) = (c - nh * 0.5, c + nh * 0.5);
                }
            }
        } else {
            let nw = h * k;
            match handle {
                0 | 6 | 7 => x0 = x1 - nw * (x1 - x0).signum(),
                2..=4 => x1 = x0 + nw * (x1 - x0).signum(),
                _ => {
                    let c = (x0 + x1) * 0.5;
                    (x0, x1) = (c - nw * 0.5, c + nw * 0.5);
                }
            }
        }
    }
    [x0, y0, x1, y1]
}

/// Moves a handle and the opposite side by the same distance, so that the center stays in place.
pub fn drag_centered(r: Rect, handle: usize, to: [f32; 2], ratio: Option<f32>) -> Rect {
    let n = drag_rect(r, handle, to, ratio);
    let (w, h, c) = ((2.0 * n.w - r.w).max(1.0), (2.0 * n.h - r.h).max(1.0), r.center());
    Rect::new(c[0] - w * 0.5, c[1] - h * 0.5, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_changes_only_its_sides() {
        let r = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert_eq!(drag_rect(r, 0, [0.0, 0.0], None), Rect::new(0.0, 0.0, 110.0, 70.0));
        assert_eq!(drag_rect(r, 3, [60.0, 999.0], None), Rect::new(10.0, 20.0, 50.0, 50.0));
        assert_eq!(drag_rect(r, 5, [999.0, 40.0], None), Rect::new(10.0, 20.0, 100.0, 20.0));
        // Past the opposite side, the rectangle turns over.
        assert_eq!(drag_rect(r, 3, [0.0, 0.0], None), Rect::new(0.0, 20.0, 10.0, 50.0));
    }

    #[test]
    fn a_fixed_ratio_keeps_the_proportions_for_each_handle() {
        let r = Rect::new(10.0, 20.0, 100.0, 50.0);
        for h in 0..8 {
            let d = drag_rect(r, h, [230.0, 190.0], Some(2.0));
            assert!((d.w / d.h - 2.0).abs() < 1e-3, "handle {h}: {d:?}");
        }
    }

    #[test]
    fn the_nearest_handle_is_caught() {
        let q = Rect::new(0.0, 0.0, 100.0, 50.0).corners();
        let h = frame_handles(&q);
        assert_eq!(caught(&h, [2.0, -3.0]), Some(0));
        assert_eq!(caught(&h, [99.0, 27.0]), Some(3));
        assert_eq!(caught(&h, [30.0, 25.0]), None);
    }
}
