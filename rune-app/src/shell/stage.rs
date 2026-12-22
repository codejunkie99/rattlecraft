//! The stage: the picture with the lines and handles above it, and the rulers.

use rune::{
    Cursor, Drag, El, ElementShader, ImageFilter, LineCap, MagnifyEvent, Pixels, PixelsWrap, PointerEvent, Shape, WheelEvent, canvas, el, row, text,
};

use super::{Areas, taskbar};
use crate::app::AppState;
use crate::geometry::{Rect, ViewXform};
use crate::render::{GRID_CELL, Tiles, stage_filter};
use crate::tools::{self, Tool, handles, paint};
use crate::transfer;
use crate::ui::kit::alpha;
use crate::ui::tokens::*;
use crate::ui::{Ui, measure, motion};

/// The visible part of a picture. The renderer moves, scales and turns the textures, so a new view needs no new pixels.
/// The clip is on an inner element, so the caller can give the result a shadow.
fn picture(tiles: &Tiles, grid: Option<&Pixels>, xf: &ViewXform, stage: [f32; 2]) -> Option<El> {
    let part = xf.visible(stage, tiles.size)?.map(|v| v as f32);
    let z = xf.zoom;
    // A turned picture is first drawn upright. The matrix has its place.
    let zero = if xf.straight { xf.to_stage([0.0, 0.0]) } else { [0.0, 0.0] };
    // Edges are on whole points, so two tiles that touch have the same edge. The textures keep their exact place.
    let edge = |k: usize, v: f32| (zero[k] + v * z).round();
    let (x0, y0) = (edge(0, part[0]), edge(1, part[1]));
    let (w, h) = ((edge(0, part[2]) - x0).max(1.0), (edge(1, part[3]) - y0).max(1.0));
    // The corner of the document in this element.
    let corner = [zero[0] - x0, zero[1] - y0];

    let mut inner = el().key("visible").absolute(0.0, 0.0).size(w, h).clip_rounded(0.0);
    if let Some(grid) = grid {
        // The squares start at the corner of the document, so that they move with it.
        let cell = 2.0 * GRID_CELL;
        let first = [corner[0].rem_euclid(cell), corner[1].rem_euclid(cell), cell, cell];
        let squares = el().key("grid").absolute(0.0, 0.0).size(w, h).pixels_wrap(grid, first, PixelsWrap::Repeat);
        inner = inner.child(motion::still(squares.image_filter(ImageFilter::Nearest)));
    }
    for tile in &tiles.list {
        let [x, y, tw, th] = tile.at.map(|v| v as f32);
        let (ax, ay) = (x.max(part[0]), y.max(part[1]));
        let (bx, by) = ((x + tw).min(part[2]), (y + th).min(part[3]));
        if ax >= bx || ay >= by {
            continue;
        }
        let (left, top) = (edge(0, ax) - x0, edge(1, ay) - y0);
        // The texture goes over the edge of the element. Smooth sampling reads the neighbours there.
        let [sx, sy, sw, sh] = tile.texture.map(|v| v as f32 * z);
        let place = [corner[0] + sx - left, corner[1] + sy - top, sw, sh];
        let e = el().key(format!("tile-{x}-{y}")).absolute(left, top).size(edge(0, bx) - x0 - left, edge(1, by) - y0 - top);
        inner = inner.child(motion::still(e.pixels_wrap(&tile.px, place, PixelsWrap::Extend).image_filter(stage_filter(z))));
    }

    // The lines above the picture follow the view at once, so the picture must not glide to its new place.
    let outer = el().size(w, h).inert().instant_changes().child(motion::still(inner));
    Some(motion::still(if xf.straight {
        outer.absolute(x0, y0)
    } else {
        // The element has the size of the zoomed picture. The matrix has only the rotation and the mirror, so the
        // renderer needs no layer that is much larger than the stage.
        let (m, at) = (xf.m.map(|v| v / z), xf.to_stage([x0 / z, y0 / z]));
        outer.absolute(0.0, 0.0).origin(0.0, 0.0).transform_matrix([m[0], m[2], m[1], m[3], at[0], at[1]])
    }))
}

pub fn view(ui: &Ui, a: &Areas) -> El {
    let (s, t) = (ui.s, ui.t);
    let r = a.stage;
    let size = [r.w, r.h];
    let xf = s.xform();
    let cursor = if s.dialog.is_some() && !matches!(s.tools.tool, Tool::Hand | Tool::Zoom) { Cursor::Crosshair } else { tools::cursor(s) };
    let mut stage = el()
        .key("stage")
        .absolute(r.x, r.y)
        .size(r.w, r.h)
        .fill(t.stage)
        .cursor(cursor)
        .hit()
        .on_drag(tools::on_stage_drag)
        .on_wheel(on_wheel)
        .on_magnify(|st: &mut AppState, ev: MagnifyEvent, _| {
            tools::navigate::pinch(st, 1.0 + ev.delta, [ev.x, ev.y]);
            true
        })
        .on_pointer_move_local(|st: &mut AppState, e: PointerEvent, _| st.hover = Some([e.x, e.y]))
        .on_drop_files(|st: &mut AppState, files: &[std::path::PathBuf], _| {
            st.drop_over = false;
            transfer::drop_files(st, files, transfer::Target::Canvas);
        })
        .on_drop_hover(|st: &mut AppState, over: bool, _| st.drop_over = over);

    let grid = s.grid();
    if let Some(mut art) = picture(&s.stage_tiles(), Some(&grid), &xf, size) {
        if xf.straight {
            art = art.shadow(18.0, 60.0, t.shadow);
        }
        stage = stage.child(art.key("canvas-artboard"));
    }
    if let Some(art) = s.quick_tiles(&xf, size).and_then(|q| picture(&q, Some(&grid), &xf, size)) {
        stage = stage.child(art.key("quick-preview"));
    }
    if let Some(split) = s.view.compare
        && let Some(art) = s.tiles_before().and_then(|b| picture(&b, Some(&grid), &xf, size))
    {
        let left = el().key("compare-before").absolute(0.0, 0.0).size(r.w * split, r.h).clip_rounded(0.0).inert();
        stage = stage.child(left.instant_changes().child(art));
    }
    if let Some(art) = s.mask_tiles().and_then(|m| picture(&m, None, &xf, size)) {
        stage = stage.child(art.key("quick-mask"));
    }

    if let Some(edge) = selection_edge(ui, &xf, size) {
        stage = stage.child(edge);
    }
    stage = stage.child(canvas(lines(ui, &xf, size)).key("stage-lines").absolute(0.0, 0.0).size(r.w, r.h).inert());
    if let Some(split) = s.view.compare {
        stage = stage.child(compare_handle(ui, r.w, r.h, split));
    }
    if s.drop_over {
        stage = stage.child(drop_hint(ui, r.w, r.h));
    }
    if let Some(bar) = taskbar::view(ui, a) {
        stage = stage.child(bar);
    }
    if !s.view.rulers || s.view.clean {
        return stage;
    }
    let ruler = size::RULER;
    el().absolute(0.0, 0.0)
        .size(ui.win[0], ui.win[1])
        .child(stage)
        .child(horizontal_ruler(ui, a, &xf).key("ruler-top").on_drag(|st: &mut AppState, d: &mut Drag, tx| {
            tools::navigate::ruler_drag(st, false, d);
            st.flush(tx);
        }))
        .child(vertical_ruler(ui, a, &xf).key("ruler-left").on_drag(|st: &mut AppState, d: &mut Drag, tx| {
            tools::navigate::ruler_drag(st, true, d);
            st.flush(tx);
        }))
        .child(el().absolute(r.x - ruler, r.y - ruler).size(ruler, ruler).fill(t.chrome).border_sides([0.0, 1.0, 1.0, 0.0], t.line))
}

/// Shows the result of a drop while a person holds files over the canvas.
fn drop_hint(ui: &Ui, w: f32, h: f32) -> El {
    let t = ui.t;
    let label = "Drop to place in this document";
    let width = measure::width(label, 12.0, 500.0) + 28.0;
    el().key("drop-hint").absolute(0.0, 0.0).size(w, h).border(2.0, t.accent).inert().child(
        row()
            .absolute((w - width) * 0.5, h - 56.0)
            .size(width, 32.0)
            .radius(16.0)
            .fill(t.accent)
            .items_center()
            .child(el().w(14.0))
            .child(text(label).font(TY_MED).color(t.on_accent)),
    )
}

fn on_wheel(st: &mut AppState, ev: WheelEvent, tx: &mut rune::Tx) -> bool {
    if [ev.dx, ev.dy] == [0.0; 2] {
        return false;
    }
    tools::navigate::wheel(st, [ev.dx, ev.dy], ev.precise, tx.mods());
    true
}

/// Moves the dashes of the selection. Stripes across the window go over the line, one step of eight points each second.
/// Where the GPU cannot run it, the still dashes below stay visible.
const ANTS: &str = r#"
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let line = rune_sample(in.uv);
    let p = in.pos.xy / u_rune.scale;
    let light = step(0.5, fract((p.x + p.y) / 8.0 - u_rune.time));
    return vec4<f32>(vec3<f32>(light * line.a), line.a);
}
"#;

/// The edge of the selection. The element is as small as possible, because the GPU draws it again in each frame.
fn selection_edge(ui: &Ui, xf: &ViewXform, stage: [f32; 2]) -> Option<El> {
    let s = ui.s;
    if !s.view.selection_edges || s.quick_mask {
        return None;
    }
    let mut rings = s.selection_outline(xf, stage);
    rings.iter_mut().flatten().for_each(|p| *p = xf.to_stage(*p));
    let all: Vec<[f32; 2]> = rings.iter().flatten().copied().collect();
    let r = Rect::around(&all)?.inset(-2.0).intersect(&Rect::new(0.0, 0.0, stage[0], stage[1]))?;
    let (x, y) = (r.x.floor(), r.y.floor());
    rings.iter_mut().flatten().for_each(|p| *p = [p[0] - x, p[1] - y]);
    let shape = rings.iter().fold(Shape::new(), |shape, ring| handles::dashes(shape, ring, true));
    let edge = canvas(shape).key("selection-edge").absolute(x, y).size(r.right().ceil() - x, r.bottom().ceil() - y);
    Some(motion::still(edge.inert().instant_changes().shader(ElementShader::new(ANTS).clock(ui.moves))))
}

/// Everything that is drawn with lines: grids, guides, and the handles of the tool or the dialog.
fn lines(ui: &Ui, xf: &ViewXform, size: [f32; 2]) -> Shape {
    let s = ui.s;
    let doc = s.doc_size();
    let mut shape = Shape::new();
    if let Some(part) = xf.visible(size, doc) {
        if s.view.pixel_grid && xf.zoom >= 8.0 {
            shape = grid(shape, xf, part, 1, alpha(rgb(128, 128, 128), 0.35));
        }
        if s.view.grid {
            // The lines keep a distance of at least 8 pixels on the screen.
            let step = [10, 50, 100, 500, 1000].into_iter().find(|n| *n as f32 * xf.zoom >= 8.0).unwrap_or(5000);
            shape = grid(shape, xf, part, step, alpha(rgb(120, 150, 200), 0.4));
        }
    }
    if s.view.guides {
        for g in &s.session().doc.guides {
            let p = g.pos_px as f32;
            let far = 1.0e4 / xf.zoom;
            let (a, b) = if g.horizontal { ([-far, p], [doc[0] as f32 + far, p]) } else { ([p, -far], [p, doc[1] as f32 + far]) };
            shape = handles::line(shape, xf.to_stage(a), xf.to_stage(b), handles::GUIDE);
        }
    }
    if let Some(d) = &s.dialog {
        return d.overlay(ui, xf, shape);
    }
    let tool = s.tools.working();
    shape = tools::overlay(ui, tool, xf, shape);
    if tool.has_tip() {
        shape = paint::tip_outline(ui, tool, xf, shape);
    }
    shape
}

fn grid(mut shape: Shape, xf: &ViewXform, part: [i32; 4], step: i32, color: rune::Color) -> Shape {
    let [x0, y0, x1, y1] = part;
    for x in (x0.div_euclid(step) * step..=x1).step_by(step as usize).filter(|x| *x > x0) {
        shape = handles::line(shape, xf.to_stage([x as f32, y0 as f32]), xf.to_stage([x as f32, y1 as f32]), color);
    }
    for y in (y0.div_euclid(step) * step..=y1).step_by(step as usize).filter(|y| *y > y0) {
        shape = handles::line(shape, xf.to_stage([x0 as f32, y as f32]), xf.to_stage([x1 as f32, y as f32]), color);
    }
    shape
}

/// The line between the earlier state (left) and the current state (right).
fn compare_handle(ui: &Ui, w: f32, h: f32, split: f32) -> El {
    let x = (w * split).round();
    let label = |name: &str, at: f32| {
        el().absolute(at, 10.0)
            .h(20.0)
            .px(6.0)
            .radius(4.0)
            .items_center()
            .fill(rgba(0, 0, 0, 0.6))
            .child(text(name.to_string()).font(TY_SMALL).color(rgb(255, 255, 255)))
    };
    el().absolute(0.0, 0.0)
        .size(w, h)
        .child(
            el().key("compare-handle")
                .absolute(x - 8.0, 0.0)
                .size(16.0, h)
                .cursor(Cursor::Grab)
                .hit()
                .on_drag(move |st: &mut AppState, d: &mut Drag, _| {
                    if let Some(v) = &mut st.view.compare {
                        // The position of the pointer is relative to the handle, and the line is in its middle.
                        *v = (*v + (d.x - 8.0) / w.max(1.0)).clamp(0.02, 0.98);
                    }
                })
                .child(el().absolute(7.0, 0.0).size(2.0, h).fill(handles::LIGHT))
                .child(el().absolute(3.0, h * 0.5 - 14.0).size(10.0, 28.0).radius(5.0).fill(handles::LIGHT).border(1.0, ui.t.line_strong)),
        )
        .child(label("Before", x - 58.0).inert())
        .child(label("After", x + 14.0).inert())
}

/// A round step so that the labels of a ruler are 50 to 120 pixels apart.
fn ruler_step(zoom: f32) -> i32 {
    let mut step = 1;
    for k in [2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2000, 5000, 10000, 20000] {
        if step as f32 * zoom >= 50.0 {
            break;
        }
        step = k;
    }
    step
}

fn horizontal_ruler(ui: &Ui, a: &Areas, xf: &ViewXform) -> El {
    let (r, t, h) = (a.stage, ui.t, size::RULER);
    let mut shape = Shape::new();
    let mut out = el().absolute(r.x, r.y - h).size(r.w, h).fill(t.chrome).border_sides([0.0, 0.0, 1.0, 0.0], t.line).hit();
    if xf.straight {
        let step = ruler_step(xf.zoom);
        let from = (xf.to_doc([0.0, 0.0])[0] as i32).div_euclid(step) - 1;
        let to = (xf.to_doc([r.w, 0.0])[0] as i32).div_euclid(step) + 1;
        for i in from..=to {
            let x = xf.to_stage([(i * step) as f32, 0.0])[0];
            for k in 0..5 {
                let xk = (x + k as f32 * step as f32 * xf.zoom / 5.0).round() + 0.5;
                if (0.0..r.w).contains(&xk) {
                    shape = shape.line([xk, if k == 0 { 4.0 } else { 12.0 }], [xk, h - 1.0], 1.0, LineCap::Butt, t.line_strong);
                }
            }
            if x > -30.0 && x < r.w - 24.0 {
                out = out.child(el().absolute(x.round() + 4.0, 1.0).child(text((i * step).to_string()).font(TY_SMALL).color(t.text3)));
            }
        }
    }
    if let Some(p) = ui.s.hover {
        shape = shape.line([p[0], 0.0], [p[0], h - 1.0], 1.0, LineCap::Butt, t.accent);
    }
    out.child(canvas(shape).absolute(0.0, 0.0).size(r.w, h).inert())
}

fn vertical_ruler(ui: &Ui, a: &Areas, xf: &ViewXform) -> El {
    let (r, t, w) = (a.stage, ui.t, size::RULER);
    let mut shape = Shape::new();
    let mut out = el().absolute(r.x - w, r.y).size(w, r.h).fill(t.chrome).border_sides([0.0, 1.0, 0.0, 0.0], t.line).hit();
    if xf.straight {
        let step = ruler_step(xf.zoom);
        let from = (xf.to_doc([0.0, 0.0])[1] as i32).div_euclid(step) - 1;
        let to = (xf.to_doc([0.0, r.h])[1] as i32).div_euclid(step) + 1;
        for i in from..=to {
            let y = xf.to_stage([0.0, (i * step) as f32])[1];
            for k in 0..5 {
                let yk = (y + k as f32 * step as f32 * xf.zoom / 5.0).round() + 0.5;
                if (0.0..r.h).contains(&yk) {
                    shape = shape.line([if k == 0 { 4.0 } else { 12.0 }, yk], [w - 1.0, yk], 1.0, LineCap::Butt, t.line_strong);
                }
            }
            // The framework has no rotated text, so the digits are below each other.
            for (n, c) in (i * step).to_string().chars().enumerate() {
                let yc = y + 3.0 + n as f32 * 10.0;
                if yc > -10.0 && yc < r.h - 12.0 && (n as f32 + 1.0) * 10.0 < step as f32 * xf.zoom {
                    out = out.child(el().absolute(4.0, yc.round()).child(text(c.to_string()).font(TextStyleSmall::RULER).color(t.text3)));
                }
            }
        }
    }
    if let Some(p) = ui.s.hover {
        shape = shape.line([0.0, p[1]], [w - 1.0, p[1]], 1.0, LineCap::Butt, t.accent);
    }
    out.child(canvas(shape).absolute(0.0, 0.0).size(w, r.h).inert())
}

struct TextStyleSmall;

impl TextStyleSmall {
    const RULER: rune::TextStyle = rune::TextStyle::new(9.0, 450.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruler_labels_keep_their_distance() {
        for zoom in [0.02, 0.1, 0.5, 1.0, 2.0, 6.0, 16.0, 64.0] {
            let px = ruler_step(zoom) as f32 * zoom;
            assert!((50.0..=130.0).contains(&px), "{zoom}: {px}");
        }
    }
}
