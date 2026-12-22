//! Moves and zooms the view. These tools never change the document, so they also work while a dialog is open.

use rattlecraft_engine::doc::Guide;
use rune::{Drag, El, Mods, Phase, Shape};

use super::{StageInput, Tool, command, handles};
use crate::app::AppState;
use crate::geometry::{DocView, Fit, ViewXform};
use crate::ui::tokens::size;
use crate::ui::{Bar, Button, Look, Num, Ui, icons};

#[derive(Default)]
pub struct State {
    zoom_out: bool,
    /// Stage position of the previous event.
    last: Option<[f32; 2]>,
    /// The guide that a person drags from a ruler now: true for a vertical line, and its position in the document.
    guide: Option<(bool, f32)>,
}

/// The drag handler of the rulers. The left ruler makes vertical guides and the top ruler makes horizontal guides. A
/// release on the ruler or outside of the document makes no guide.
pub fn ruler_drag(st: &mut AppState, vertical: bool, d: &Drag) {
    // The position is relative to the ruler. The stage starts at its other edge.
    let at = if vertical { [d.x - size::RULER, d.y] } else { [d.x, d.y - size::RULER] };
    guide_to(st, vertical, at, d.phase, d.cancelled());
}

fn guide_to(st: &mut AppState, vertical: bool, at: [f32; 2], phase: Phase, cancelled: bool) {
    let i = !vertical as usize;
    let pos = st.xform().to_doc(at)[i].round();
    let limit = st.doc_size()[i] as f32;
    let valid = !cancelled && at[i] >= 0.0 && (0.0..=limit).contains(&pos);
    st.tools.navigate.guide = valid.then_some((vertical, pos));
    if phase == Phase::Up
        && let Some((_, pos)) = st.tools.navigate.guide.take()
    {
        st.view.guides = true;
        st.edit_once("New Guide", move |s| s.doc.guides.push(Guide { horizontal: !vertical, pos_px: pos as i32 }));
    }
    st.touch();
}

/// The line of the guide that a person drags from a ruler now.
pub fn guide_overlay(ui: &Ui, xf: &ViewXform, shape: Shape) -> Shape {
    let Some((vertical, p)) = ui.s.tools.navigate.guide else { return shape };
    let far = 1e5;
    let (a, b) = if vertical { ([p, -far], [p, far]) } else { ([-far, p], [far, p]) };
    handles::line(shape, xf.to_stage(a), xf.to_stage(b), handles::GUIDE)
}

/// A turn of the wheel, or two fingers on a touchpad. `d` is the movement of the content: a turn away from the person is
/// positive. The wheel zooms at the pointer, and two fingers move the view. If the settings say so, the wheel also moves the
/// view, with Shift to the side. With Cmd, Ctrl or Alt, both zoom.
pub fn wheel(st: &mut AppState, d: [f32; 2], touchpad: bool, m: Mods) {
    let zooms = command(m) || m.alt;
    if !zooms && (touchpad || st.settings.wheel_moves || d[1] == 0.0) {
        // Some systems change the direction themselves while Shift is down.
        let d = if m.shift && d[0] == 0.0 { [d[1], 0.0] } else { d };
        return st.change_view(|v, stage, doc| v.pan_by(d, stage, doc));
    }
    // Some systems send a turn with Alt or Shift as a movement to the side.
    let dy = if d[1] == 0.0 { d[0] } else { d[1] };
    if dy == 0.0 {
        return;
    }
    // A touchpad sends many small movements, and a wheel sends few large steps.
    let f = if touchpad {
        (dy.abs() * 0.01).exp()
    } else if dy.abs() < 4.0 {
        1.04
    } else {
        1.1
    };
    let stage = st.stage_size();
    let at = st.hover.unwrap_or([stage[0] * 0.5, stage[1] * 0.5]);
    pinch(st, if dy > 0.0 { f } else { 1.0 / f }, at);
}

/// Makes the picture `k` times as large at a position of the stage. Two fingers that move apart on a touchpad do this.
/// One event changes the size by at most a quarter: in a browser, one step of the wheel with Ctrl is a pinch by half.
pub fn pinch(st: &mut AppState, k: f32, at: [f32; 2]) {
    st.change_view(|v, stage, _| v.zoom_at(v.zoom * k.clamp(0.8, 1.25), at, stage));
}

pub fn input(st: &mut AppState, tool: Tool, e: &StageInput) {
    let last = st.tools.navigate.last.replace(e.at).filter(|_| !e.down()).unwrap_or(e.at);
    if e.up() {
        st.tools.navigate.last = None;
    }
    if tool == Tool::Hand {
        if e.down() && st.tools.keys.double() {
            st.cmd("view.fitOnScreen");
            return;
        }
        let d = [e.at[0] - last[0], e.at[1] - last[1]];
        if d != [0.0, 0.0] {
            st.change_view(|v, stage, doc| v.pan_by(d, stage, doc));
        }
        return;
    }
    if e.moved {
        // A drag to the right makes the picture larger, around the place where the drag started.
        let k = ((e.at[0] - last[0]) * 0.01).exp();
        st.change_view(|v, stage, _| v.zoom_at(v.zoom * k, e.start_at, stage));
    } else if e.up() && !e.cancelled {
        // Alt changes the direction.
        let larger = st.tools.navigate.zoom_out == st.tools.keys.now.alt;
        st.change_view(|v, stage, _| v.zoom_at(DocView::next_step(v.zoom, larger), e.at, stage));
    }
}

pub fn options(ui: &Ui, tool: Tool, mut bar: Bar) -> El {
    let v = ui.s.doc_view();
    if tool == Tool::Zoom {
        let out = ui.s.tools.navigate.zoom_out;
        bar = bar.icons("zoom-mode", &[(&icons::PLUS, "Zoom in"), (&icons::MINUS, "Zoom out")], out as usize, |st, i| st.tools.navigate.zoom_out = i == 1);
    }
    let zoom = Num { decimals: 1, ..Num::new(v.zoom * 100.0, 1.0, 6400.0, "%").curve(3.0) };
    bar.num("view-zoom", "Zoom", zoom, "6400.0%", |st, p, _| st.change_view(|v, stage, _| v.zoom_at(p / 100.0, [stage[0] * 0.5, stage[1] * 0.5], stage)))
        .button("view-fit", "Fit screen", Button::Secondary, Look::on(v.fit == Fit::Screen), |st| {
            st.cmd("view.fitOnScreen");
        })
        .button("view-100", "100%", Button::Secondary, Look::on(v.zoom == 1.0), |st| {
            st.cmd("view.actualPixels");
        })
        .sep()
        .num("view-angle", "Rotate", Num::new(v.angle, -180.0, 180.0, "°"), "+180°", |st, a, _| st.change_view(|v, _, _| v.angle = a))
        .toggle("view-mirror", &icons::SYMMETRY, "Mirror the view", v.flip, |st, on| st.change_view(|v, _, _| v.flip = on))
        .finish()
}

pub fn overlay(_ui: &Ui, _tool: Tool, _xf: &ViewXform, shape: Shape) -> Shape {
    shape
}

pub fn cancel(_st: &mut AppState, _tool: Tool) -> bool {
    false
}

pub fn confirm(_st: &mut AppState, _tool: Tool) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_from_a_ruler_makes_a_guide_with_one_undo_step() {
        for vertical in [true, false] {
            let mut s = AppState::new(true);
            let (guides, steps) = (s.session().doc.guides.len(), s.session().past.len());
            let at = s.xform().to_stage([120.0, 90.0]);
            guide_to(&mut s, vertical, [at[0] - 40.0, at[1] - 40.0], Phase::Down, false);
            guide_to(&mut s, vertical, at, Phase::Move, false);
            assert!(s.tools.navigate.guide.is_some());
            guide_to(&mut s, vertical, at, Phase::Up, false);
            let g = *s.session().doc.guides.last().unwrap();
            assert_eq!((g.horizontal, g.pos_px), (!vertical, if vertical { 120 } else { 90 }));
            assert_eq!(s.session().past.len(), steps + 1);
            s.cmd("edit.undo");
            assert_eq!(s.session().doc.guides.len(), guides);
        }
    }

    #[test]
    fn the_wheel_zooms_or_moves_the_view() {
        let (none, shift) = (Mods::default(), Mods { shift: true, ..Default::default() });
        let mut s = AppState::new(true);
        let view = |s: &AppState| (s.doc_view().zoom, s.doc_view().center);
        let (zoom, _) = view(&s);
        wheel(&mut s, [0.0, 20.0], false, none);
        assert!(view(&s).0 > zoom, "a turn away from the person makes the picture larger");
        s.settings.wheel_moves = true;
        let (zoom, center) = view(&s);
        wheel(&mut s, [0.0, -30.0], false, none);
        let (z, down) = view(&s);
        assert!(z == zoom && down[1] > center[1] && down[0] == center[0]);
        // With Shift, some systems send the movement to the side, and others send the usual movement.
        for d in [[0.0, -30.0], [-30.0, 0.0]] {
            let before = view(&s).1;
            wheel(&mut s, d, false, shift);
            let (z, right) = view(&s);
            assert!(z == zoom && right[0] > before[0] && right[1] == before[1]);
        }
        for m in [Mods { ctrl: true, ..none }, Mods { alt: true, ..none }, Mods { cmd: true, ..none }] {
            let before = view(&s).0;
            wheel(&mut s, [0.0, 20.0], false, m);
            assert!(view(&s).0 > before, "{m:?}");
        }
    }

    #[test]
    fn two_fingers_move_the_view_and_a_pinch_zooms() {
        let none = Mods::default();
        let mut s = AppState::new(true);
        let view = |s: &AppState| (s.doc_view().zoom, s.doc_view().center);
        let (zoom, center) = view(&s);
        wheel(&mut s, [-12.0, -8.0], true, none);
        let (z, moved) = view(&s);
        assert!(z == zoom && moved[0] > center[0] && moved[1] > center[1], "two fingers never zoom");
        // Many small movements give the same zoom as one large movement.
        let alt = Mods { alt: true, ..none };
        (0..10).for_each(|_| wheel(&mut s, [0.0, 4.0], true, alt));
        assert!((view(&s).0 / zoom - 0.4f32.exp()).abs() < 1e-3, "{}", view(&s).0 / zoom);
        // The point below the fingers stays in its place. The view uses whole pixels of the screen.
        let stage = s.stage_size();
        let at = [stage[0] * 0.4, stage[1] * 0.6];
        let ((zoom, center), point) = (view(&s), s.xform().to_doc(at));
        pinch(&mut s, 1.25, at);
        let after = s.xform().to_doc(at);
        assert!((view(&s).0 / zoom - 1.25).abs() < 1e-3);
        assert!((0..2).all(|k| (after[k] - point[k]).abs() * view(&s).0 <= 1.0), "{point:?} {after:?}");
        // In a browser, one step of the wheel with Ctrl is a large pinch.
        let large = view(&s).0;
        pinch(&mut s, 0.5, at);
        assert!((view(&s).0 / large - 0.8).abs() < 1e-3);
        // Many small steps in both directions end at the start.
        (0..200).for_each(|_| pinch(&mut s, 1.005, at));
        (0..200).for_each(|_| pinch(&mut s, 1.0 / 1.005, at));
        let end = view(&s);
        assert!((end.0 / zoom - 1.0).abs() < 1e-3, "{} {zoom}", end.0);
        assert!((0..2).all(|k| (end.1[k] - center[k]).abs() < 0.05), "{center:?} {:?}", end.1);
    }

    #[test]
    fn a_release_on_the_ruler_makes_no_guide() {
        let mut s = AppState::new(true);
        let guides = s.session().doc.guides.len();
        guide_to(&mut s, true, [-5.0, 50.0], Phase::Up, false);
        guide_to(&mut s, false, [50.0, 60.0], Phase::Up, true);
        assert_eq!(s.session().doc.guides.len(), guides);
    }
}
