//! The Properties panel: the settings of the active layer. The content depends on the kind of the layer.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use rattlecraft_engine::color::Rgba8;
use rattlecraft_engine::doc::{FillSpec, Layer, LayerKind, ShapeKind, ShapeStyle};
use rattlecraft_engine::studio5::adjust::auto::Histogram;
use rattlecraft_engine::studio5::adjust::model::LevelsChannel;
use rattlecraft_engine::studio5::blend::{self, BLEND_MODES};
use rattlecraft_engine::studio5::compositor::style::{EffectFill, GradientStyle};
use rattlecraft_engine::studio5::layout::drag::Drag;
use rattlecraft_engine::studio5::smart;
use rattlecraft_engine::studio5::vector::geom::Matrix;
use rattlecraft_engine::studio5::vector::layer::{Paint, ShapeLayer, ShapeStroke};
use rattlecraft_engine::studio5::vector::shapes::Shape;
use rattlecraft_engine::studio5::vector::state::redraw;
use rattlecraft_engine::studio5::vector::stroke::{Align, StrokeStyle};
use rattlecraft_engine::text_engine::TypeFont;
use rune::{El, Icon, col, el, row};
use serde_json::{Value, json};

use super::{Panel, W};
use crate::app::AppState;
use crate::commands;
use crate::layers;
use crate::scenes::Scene;
use crate::ui::tokens::*;
use crate::ui::{Button, Edit, Look, Num, Ui, icons, measure};
use crate::widgets::curve::CurveDrag;
use crate::widgets::gradient::StopDrag;
use crate::widgets::{adjust, params};

/// What the panel and the shared editors remember. Nothing here belongs to a document.
#[derive(Default)]
pub struct State {
    /// The selected group of controls, for example a color channel, by the prefix of the controls.
    pub groups: HashMap<String, usize>,
    /// The last values of each command with parameters.
    pub last: HashMap<&'static str, Value>,
    /// The selected point of a curve or stop of a gradient.
    pub point: Option<usize>,
    pub curve_drag: Option<CurveDrag>,
    pub stop_drag: Option<StopDrag>,
    /// The handle of the levels editor that a person drags, and the values at the start.
    pub handle: Option<(usize, LevelsChannel)>,
    pub histogram: RefCell<Option<(String, Rc<Histogram>)>>,
    /// The smart filter whose settings are open.
    pub filter: Option<usize>,
    /// The layer that a position field moves, its first position and its first state.
    pub moved: Option<(u32, [i32; 2], Drag)>,
}

/// Two fields side by side.
const HALF: f32 = (W - 8.0) * 0.5;
const FAR: f32 = 32768.0;
const REMOVE_BACKGROUND: &str = "ai.removeBackground";

// ---- Changes ----

/// Changes the settings of the active layer that are no parameters. Each press is one undo step.
fn toggle(st: &mut AppState, label: &str, f: impl FnOnce(&mut Layer)) {
    let phase = Edit::End;
    st.edit_layer(label, phase, true, f);
}

fn reset(st: &mut AppState) {
    let Some(fresh) = st.active_layer().and_then(|l| adjust::new(adjust::of_layer(st, l).key())) else {
        return;
    };
    adjust::edit_layer(st, Edit::Begin, Box::new(|_| {}));
    adjust::edit_layer(st, Edit::End, Box::new(move |m| *m = fresh));
}

/// Moves the visible content of the active layer to a position.
fn move_to(st: &mut AppState, axis: usize, v: f32, phase: Edit) {
    let Some(id) = st.active_layer().map(|l| l.id) else { return };
    let Some(r) = st.layer_bounds(id) else {
        return;
    };
    let now = [r.x.round() as i32, r.y.round() as i32];
    // The linked masks move with the layer. Each step of one change starts again from the first state, so a mask does not
    // lose its parts outside of the canvas.
    let old = st.panels.properties.moved.take().filter(|m| m.0 == id && phase != Edit::Begin);
    let (_, first, drag) = old.unwrap_or_else(|| (id, now, Drag::new(st.session(), &[id])));
    let mut d = [now[0] - first[0], now[1] - first[1]];
    d[axis] = v.round() as i32 - first[axis];
    st.edit("Move layer", phase, now[axis] != v.round() as i32, |s| drag.to(s, d[0], d[1]));
    if phase != Edit::End {
        st.panels.properties.moved = Some((id, first, drag));
    }
}

fn edit_shape(st: &mut AppState, phase: Edit, f: impl FnOnce(&mut ShapeStyle)) {
    let Some(l) = st.active_layer().filter(|l| l.kind == LayerKind::Shape) else {
        return;
    };
    let mut next = l.shape;
    f(&mut next);
    let changed = next != l.shape;
    st.edit_layer("Edit shape", phase, changed, move |l| l.shape = next);
}

/// Sets the color or gradient of a fill layer. Extended parameters from another program would hide it, so they go.
fn edit_fill(st: &mut AppState, phase: Edit, next: FillSpec) {
    let Some(l) = st.active_layer().filter(|l| l.kind == LayerKind::Fill) else {
        return;
    };
    let id = l.id;
    let changed = shown_fill(st, l) != Some(next);
    st.edit("Edit fill", phase, changed, move |s| {
        s.v5.compositor.fills.remove(&id);
        if let Some(l) = s.doc.layers.iter_mut().find(|l| l.id == id) {
            l.fill = next;
        }
    });
}

#[derive(Clone, Copy, PartialEq)]
enum MaskValue {
    Density,
    Feather,
    VectorDensity,
    VectorFeather,
}

/// Density as a percent value, feather in pixels.
fn mask_value(st: &AppState, id: u32, which: MaskValue) -> f32 {
    let m = st.session().v5.compositor.masks.get(&id).copied().unwrap_or_default();
    match which {
        MaskValue::Density => m.density * 100.0,
        MaskValue::Feather => m.feather,
        MaskValue::VectorDensity => m.vector_density * 100.0,
        MaskValue::VectorFeather => m.vector_feather,
    }
}

fn edit_mask(st: &mut AppState, which: MaskValue, v: f32, phase: Edit) {
    let Some(id) = st.active_layer_id() else {
        return;
    };
    let changed = mask_value(st, id, which) != v;
    st.edit("Mask properties", phase, changed, move |s| {
        let m = s.v5.compositor.masks.entry(id).or_default();
        match which {
            MaskValue::Density => m.density = v / 100.0,
            MaskValue::Feather => m.feather = v,
            MaskValue::VectorDensity => m.vector_density = v / 100.0,
            MaskValue::VectorFeather => m.vector_feather = v,
        }
    });
}

/// Multiplies the pixels with the mask and removes the mask.
fn apply_mask(st: &mut AppState) {
    st.run_now("layer.layerMask.apply", json!({}));
}

fn remove_background(st: &mut AppState) {
    if commands::exists(REMOVE_BACKGROUND) {
        st.run_now(REMOVE_BACKGROUND, json!({}));
    } else if st.run_now(commands::SELECT_SUBJECT, json!({})) && st.cmd("select.inverse") {
        // Without the command: hide all pixels that are not part of the subject.
        st.cmd("layer.layerMask.hideSelection");
        st.cmd("select.deselect");
    }
}

// ---- Parts of the panel ----

pub fn header(ui: &Ui) -> Option<El> {
    let l = ui.s.active_layer()?;
    let mut out = row().gap(2.0).items_center();
    if l.kind == LayerKind::Adjustment {
        out = out.child(ui.icon_btn_sm("properties-reset", &icons::RESET, "Reset to the default values", Look::Idle).on_press(reset));
    }
    let clipped = l.flags.clipped;
    if l.kind != LayerKind::Group {
        let name = if clipped { "Release from the layer below" } else { "Clip to the layer below" };
        out = out.child(ui.icon_btn_sm("properties-clip", &icons::CLIP, name, Look::on(clipped)).on_press(move |st: &mut AppState| {
            toggle(st, "Clip to layer below", move |l| l.flags.clipped = !clipped);
        }));
    }
    let visible = l.flags.visible;
    let (icon, name) = if visible { (&icons::EYE, "Hide the layer") } else { (&icons::EYE_OFF, "Show the layer") };
    Some(
        out.child(ui.icon_btn_sm("properties-visible", icon, name, Look::Idle).on_press(move |st: &mut AppState| {
            toggle(st, if visible { "Hide layer" } else { "Show layer" }, move |l| l.flags.visible = !visible);
        }))
        .child(ui.icon_btn_sm("properties-delete", &icons::TRASH, "Delete the layer", Look::Idle).on_press(|st: &mut AppState| {
            st.cmd("layer.delete.layer");
        })),
    )
}

pub fn view(ui: &Ui) -> El {
    let Some(l) = ui.s.active_layer() else {
        let add = ui.btn("properties-new", "New layer", Button::Secondary).on_press(|st: &mut AppState| {
            st.cmd("layer.new.layer");
        });
        return ui.empty("No layer selected", "Select a layer to see and change its settings.", Some(add));
    };
    let mut out = col().w(W).gap(6.0).child(title(ui, l));
    if l.flags.locked_all {
        out = out.child(ui.paragraph("The layer is locked. Unlock it in the Layers panel to change it.", W));
    }
    out = match l.kind {
        LayerKind::Adjustment => {
            let m = adjust::of_layer(ui.s, l);
            out.child(adjust::editor(ui, "layer", &m, W, adjust::layer_histogram(ui.s, l), adjust::edit_layer))
        }
        LayerKind::Raster if let Some(s) = ui.s.session().v5.vector.shapes.get(&l.id) => out.child(vector_shape(ui, l, s)).child(align(ui)),
        LayerKind::Raster => out.child(place(ui, l)).child(align(ui)).child(ui.gap(4.0)).child(quick_actions(ui)),
        LayerKind::Group => out.child(group(ui, l)),
        LayerKind::Fill => out.child(fill(ui, l)),
        LayerKind::Text => out.child(type_layer(ui, l)).child(place(ui, l)).child(align(ui)),
        LayerKind::Shape => out.child(shape(ui, l)).child(align(ui)),
        LayerKind::SmartObject => out.child(smart_object(ui, l)).child(place(ui, l)).child(align(ui)),
    };
    out.child(ui.gap(4.0)).child(masks(ui, l))
}

fn title(ui: &Ui, l: &Layer) -> El {
    let vector = ui.s.session().v5.vector.shapes.contains_key(&l.id);
    let name = match l.kind {
        LayerKind::Adjustment => adjust::label(adjust::of_layer(ui.s, l).key()),
        LayerKind::Raster if vector => "Vector shape",
        _ => layers::kind_label(l),
    };
    let own = layers::name(l);
    let kind_w = measure::med(name);
    row()
        .w(W)
        .h(28.0)
        .gap(8.0)
        .items_center()
        .child(ui.icon(layers::kind_icon(l), 16.0, ui.t.text2))
        .child(ui.text(name, TY_MED, ui.t.text))
        // An adjustment has the name of its type if the person gave it no other name.
        .child(if own == name { el() } else { ui.hint(measure::fit(&own, W - kind_w - 40.0, 11.0, 450.0)) })
}

/// Position and size of the visible pixels.
fn place(ui: &Ui, l: &Layer) -> El {
    let Some(r) = ui.s.layer_bounds(l.id) else {
        return ui.paragraph("The layer has no visible pixels.", W);
    };
    let field = |key: &'static str, name: &str, axis: usize, v: f32| {
        ui.num_field(key, name, Num::new(v, -FAR, FAR, "px"), HALF, move |st: &mut AppState, v, phase| move_to(st, axis, v, phase))
    };
    let size = |name: &str, v: f32| row().w(HALF).h(size::FIELD_H).px(8.0).items_center().justify_between().child(ui.label2(name)).child(ui.label(format!("{v:.0} px")));
    col()
        .w(W)
        .gap(8.0)
        .child(row().gap(8.0).child(field("properties-x", "X", 0, r.x)).child(field("properties-y", "Y", 1, r.y)))
        .child(row().gap(8.0).child(size("Width", r.w)).child(size("Height", r.h)))
}

fn align(ui: &Ui) -> El {
    let buttons = commands::ALIGN.iter().fold(row().gap(4.0).items_center(), |r, (key, icon, name, id)| {
        let id: &'static str = *id;
        r.child(ui.icon_btn(format!("properties-{key}"), *icon, name, Look::Idle).on_press(move |st: &mut AppState| {
            st.cmd(id);
        }))
    });
    col().w(W).child(ui.section("Align")).child(buttons)
}

fn quick_actions(ui: &Ui) -> El {
    col()
        .w(W)
        .gap(4.0)
        .child(ui.section("Quick actions"))
        .child(ui.action_btn("properties-remove-background", &icons::CUTOUT, "Remove background").on_press(remove_background))
        .child(ui.action_btn("properties-select-subject", &icons::SUBJECT, "Select subject").on_press(|st: &mut AppState| {
            st.run_now(commands::SELECT_SUBJECT, json!({}));
        }))
}

fn group(ui: &Ui, l: &Layer) -> El {
    let count = layers::family(&ui.s.session().doc, l.id).len().saturating_sub(1);
    let board = ui.s.session().v5.layout.content.artboards.iter().find(|a| a.layer_id == l.id);
    let text = match count {
        0 => "The group is empty. Drag layers into it in the Layers panel.".to_string(),
        1 => "The group has 1 layer.".to_string(),
        n => format!("The group has {n} layers."),
    };
    let mut out = col().w(W).gap(6.0);
    if board.is_some() {
        out = out.child(artboard(ui, l.id));
    }
    out.child(ui.paragraph(text, W))
}

/// Name, size and background of an artboard.
fn artboard(ui: &Ui, id: u32) -> El {
    let s = ui.s.session();
    let Some(r) = rattlecraft_engine::studio5::layout::artboards::rect_of(s, &s.doc, id) else {
        return el();
    };
    let line = |name: &str, v: String| ui.prop_row(name, ui.label(v));
    col().w(W).child(line("Artboard", format!("{} × {} px", r.w, r.h))).child(line("Position", format!("{}, {}", r.x, r.y))).child(row().w(W).child(
        ui.btn("properties-artboard-size", "Change size", Button::Secondary).on_press(|st: &mut AppState| {
            st.cmd("layer.artboard.resize");
        }),
    ))
}

// ---- Fill layers ----

/// The fill as one of the simple forms. `None` for a pattern.
fn shown_fill(st: &AppState, l: &Layer) -> Option<FillSpec> {
    let color = |c: [u8; 3]| Rgba8::new(c[0], c[1], c[2], 255);
    match st.session().v5.compositor.fills.get(&l.id) {
        None => Some(l.fill),
        Some(EffectFill::Color(c)) => Some(FillSpec::Solid { color: color(*c) }),
        Some(EffectFill::Gradient(g)) => {
            let (a, b) = (g.stops.first().map_or([0; 3], |s| s.color), g.stops.last().map_or([255; 3], |s| s.color));
            let (a, b) = if g.reverse { (color(b), color(a)) } else { (color(a), color(b)) };
            Some(match g.style {
                GradientStyle::Radial => FillSpec::RadialGradient { inner: a, outer: b },
                _ => FillSpec::LinearGradient { start: a, end: b, angle_deg: g.angle_deg.round() as i32 },
            })
        }
        Some(EffectFill::Pattern(_)) => None,
    }
}

fn fill(ui: &Ui, l: &Layer) -> El {
    let Some(now) = shown_fill(ui.s, l) else {
        return pattern(ui, l);
    };
    let (a, b) = match now {
        FillSpec::Solid { color } => (color, Rgba8::white()),
        FillSpec::LinearGradient { start, end, .. } => (start, end),
        FillSpec::RadialGradient { inner, outer } => (inner, outer),
    };
    let kind = match now {
        FillSpec::Solid { .. } => 0,
        FillSpec::LinearGradient { .. } => 1,
        FillSpec::RadialGradient { .. } => 2,
    };
    let out = col().w(W).gap(6.0).child(ui.segmented("properties-fill-kind", &["Color", "Linear", "Radial"], kind, W, move |st, i| {
        let next = match i {
            1 => FillSpec::LinearGradient { start: a, end: b, angle_deg: 90 },
            2 => FillSpec::RadialGradient { inner: a, outer: b },
            _ => FillSpec::Solid { color: a },
        };
        edit_fill(st, Edit::End, next);
    }));
    match now {
        FillSpec::Solid { color } => out.child(params::color_row(ui, "properties-fill-color", "Color", color, |st, c, phase| edit_fill(st, phase, FillSpec::Solid { color: c }))),
        FillSpec::LinearGradient { start, end, angle_deg } => out
            .child(params::color_row(ui, "properties-fill-start", "Start color", start, move |st, c, phase| {
                edit_fill(st, phase, FillSpec::LinearGradient { start: c, end, angle_deg });
            }))
            .child(params::color_row(ui, "properties-fill-end", "End color", end, move |st, c, phase| {
                edit_fill(st, phase, FillSpec::LinearGradient { start, end: c, angle_deg });
            }))
            .child(ui.slider("properties-fill-angle", "Angle", Num::new(angle_deg as f32, -180.0, 360.0, "°"), 90.0, W, move |st, v, phase| {
                edit_fill(st, phase, FillSpec::LinearGradient { start, end, angle_deg: v.round() as i32 });
            })),
        FillSpec::RadialGradient { inner, outer } => out
            .child(params::color_row(ui, "properties-fill-start", "Center color", inner, move |st, c, phase| {
                edit_fill(st, phase, FillSpec::RadialGradient { inner: c, outer });
            }))
            .child(params::color_row(ui, "properties-fill-end", "Outer color", outer, move |st, c, phase| {
                edit_fill(st, phase, FillSpec::RadialGradient { inner, outer: c });
            })),
    }
}

fn pattern(ui: &Ui, l: &Layer) -> El {
    let Some(EffectFill::Pattern(p)) = ui.s.session().v5.compositor.fills.get(&l.id) else {
        return el();
    };
    let (id, scale) = (l.id, p.scale);
    let name = if p.name.is_empty() { "Without name" } else { p.name.as_str() };
    let mut out = col().w(W).gap(6.0).child(ui.prop_row("Pattern", ui.label(measure::fit(name, W - 70.0, 12.0, 450.0))));
    if let Some(tile) = &p.tile {
        out = out.child(ui.thumb(&crate::render::surface_pixels(tile), 64.0, 64.0));
    }
    // The scale is a factor. The panel shows it as a percent value.
    out.child(ui.slider("properties-pattern-scale", "Scale", Num::new(scale * 100.0, 1.0, 1000.0, "%").curve(2.0), 100.0, W, move |st, v, phase| {
        let v = v / 100.0;
        let changed = matches!(st.session().v5.compositor.fills.get(&id), Some(EffectFill::Pattern(p)) if p.scale != v);
        st.edit("Pattern scale", phase, changed, move |s| {
            if let Some(EffectFill::Pattern(p)) = s.v5.compositor.fills.get_mut(&id) {
                p.scale = v;
            }
        });
    }))
}

// ---- Shape layers ----

const SHAPES: [(ShapeKind, &str); 7] = [
    (ShapeKind::Rect, "Rectangle"),
    (ShapeKind::RoundedRect, "Rounded rectangle"),
    (ShapeKind::Ellipse, "Ellipse"),
    (ShapeKind::Triangle, "Triangle"),
    (ShapeKind::Polygon, "Polygon"),
    (ShapeKind::Star, "Star"),
    (ShapeKind::Line, "Line"),
];

fn shape(ui: &Ui, l: &Layer) -> El {
    let s = l.shape;
    let field = |key: &'static str, name: &str, v: f32, min: f32, set: fn(&mut ShapeStyle, f32)| {
        ui.num_field(key, name, Num::new(v, min, FAR, "px"), HALF, move |st: &mut AppState, v, phase| edit_shape(st, phase, |s| set(s, v)))
    };
    let kinds: Vec<(&'static Icon, &str)> = SHAPES.iter().map(|(k, name)| (layers::shape_icon(*k), *name)).collect();
    let now = SHAPES.iter().position(|(k, _)| *k == s.kind).unwrap_or(0);
    let mut out = col()
        .w(W)
        .gap(8.0)
        .child(ui.segmented_icons("properties-shape-kind", &kinds, now, |st, i| {
            if let Some((k, _)) = SHAPES.get(i) {
                edit_shape(st, Edit::End, |s| {
                    s.kind = *k;
                    if matches!(k, ShapeKind::Polygon | ShapeKind::Star) && s.sides < 3 {
                        s.sides = 5;
                    }
                    if *k == ShapeKind::RoundedRect && s.corner_radius == 0 {
                        s.corner_radius = 16;
                    }
                    if *k == ShapeKind::Line {
                        // A line has only the color and the width of the stroke.
                        (s.sides, s.stroke_width, s.stroke.a) = (0, s.stroke_width.max(1), 255);
                    }
                });
            }
        }))
        .child(
            row()
                .gap(8.0)
                .child(field("properties-x", "X", s.x as f32, -FAR, |s, v| s.x = v.round() as i32))
                .child(field("properties-y", "Y", s.y as f32, -FAR, |s, v| s.y = v.round() as i32)),
        )
        .child(row().gap(8.0).child(field("properties-w", "W", s.w as f32, 1.0, |s, v| s.w = v.round().max(1.0) as u32)).child(field(
            "properties-h",
            "H",
            s.h as f32,
            1.0,
            |s, v| s.h = v.round().max(1.0) as u32,
        )));
    if s.kind == ShapeKind::RoundedRect {
        let most = (s.w.min(s.h) as f32 * 0.5).max(1.0);
        let r = Num::new((s.corner_radius as f32).min(most), 0.0, most, "px");
        out = out.child(ui.slider("properties-radius", "Corner radius", r, 16.0_f32.min(most), W, |st, v, phase| {
            edit_shape(st, phase, |s| s.corner_radius = v.round() as u16);
        }));
    }
    if matches!(s.kind, ShapeKind::Polygon | ShapeKind::Star) {
        let name = if s.kind == ShapeKind::Star { "Points" } else { "Sides" };
        out = out.child(ui.slider("properties-sides", name, Num::new(s.sides as f32, 3.0, 24.0, ""), 5.0, W, |st, v, phase| {
            edit_shape(st, phase, |s| s.sides = v.round() as u8);
        }));
    }
    let line = s.kind == ShapeKind::Line;
    if !line {
        out = out.child(params::color_row(ui, "properties-shape-fill", "Fill", s.fill, |st, c, phase| edit_shape(st, phase, |s| s.fill = c)));
    }
    let (stroke, width, least) = if line { ("Color", "Width", 1.0) } else { ("Stroke", "Stroke width", 0.0) };
    out.child(params::color_row(ui, "properties-shape-stroke", stroke, s.stroke, |st, c, phase| {
            edit_shape(st, phase, |s| {
                s.stroke = c;
                s.stroke_width = s.stroke_width.max(1);
            });
        }))
        .child(ui.slider("properties-stroke-width", width, Num::new(s.stroke_width as f32, least, 200.0, "px").curve(2.0), least, W, |st, v, phase| {
            edit_shape(st, phase, |s| {
                s.stroke_width = v.round() as u16;
                s.stroke.a = 255;
            });
        }))
}

// ---- Vector shapes ----

/// Changes the data of a vector shape layer and draws the layer again.
fn edit_vector(st: &mut AppState, phase: Edit, f: impl FnOnce(&mut ShapeLayer)) {
    let Some(l) = st.active_layer() else { return };
    let (id, x, y) = (l.id, l.offset_x, l.offset_y);
    let Some(old) = st.session().v5.vector.shapes.get(&id).cloned() else { return };
    let mut now = (*old).clone();
    // The Move tool changes only the layer offset.
    let d = (x - old.offset.0, y - old.offset.1);
    if d != (0, 0) && now.transform(Matrix::translate(d.0 as f64, d.1 as f64)).is_err() {
        return;
    }
    now.offset = (x, y);
    let before = now.clone();
    f(&mut now);
    st.edit("Edit shape", phase, now != before, move |s| {
        s.v5.vector.shapes.insert(id, Arc::new(now));
        // A shape without a valid outline keeps its last pixels.
        let _ = redraw(s, id);
    });
}

/// Gives a shape a new box: x, y, width and height. The stroke keeps its width.
fn set_box(s: &mut ShapeLayer, set: impl FnOnce(&mut [f64; 4])) {
    let Some(b) = s.path().ok().and_then(|p| p.bounds()) else { return };
    let old = [b.x0, b.y0, b.w().max(1e-6), b.h().max(1e-6)];
    let mut new = old;
    set(&mut new);
    if let [item] = &mut s.items[..]
        && item.matrix == Matrix::IDENTITY
        && let Shape::Rectangle { x, y, w, h, .. } | Shape::Ellipse { x, y, w, h } | Shape::Triangle { x, y, w, h, .. } = &mut item.shape
    {
        // The corners of a rectangle keep their radius.
        [*x, *y, *w, *h] = new;
        return;
    }
    let stroke = s.stroke.clone();
    let m = Matrix::translate(-old[0], -old[1]).then(Matrix::scale(new[2] / old[2], new[3] / old[3])).then(Matrix::translate(new[0], new[1]));
    if s.transform(m).is_ok() {
        s.stroke = stroke;
    }
}

fn vector_shape(ui: &Ui, l: &Layer, s: &ShapeLayer) -> El {
    let b = s.path().ok().and_then(|p| p.bounds());
    let b = b.map_or([0.0; 4], |b| [b.x0 + (l.offset_x - s.offset.0) as f64, b.y0 + (l.offset_y - s.offset.1) as f64, b.w(), b.h()]);
    let field = |key: &'static str, name: &str, k: usize| {
        let least = if k < 2 { -FAR } else { 1.0 };
        ui.num_field(key, name, Num::new(b[k] as f32, least, FAR, "px").step(1.0, 1), HALF, move |st: &mut AppState, v, phase| {
            edit_vector(st, phase, |s| set_box(s, |b| b[k] = v as f64));
        })
    };
    let mut out = col()
        .w(W)
        .gap(8.0)
        .child(row().gap(8.0).child(field("properties-x", "X", 0)).child(field("properties-y", "Y", 1)))
        .child(row().gap(8.0).child(field("properties-w", "W", 2)).child(field("properties-h", "H", 3)));
    if let [item] = &s.items[..] {
        match &item.shape {
            Shape::Rectangle { w, h, radii, .. } => {
                let most = (w.min(*h) as f32 * 0.5).max(1.0);
                let r = Num::new((radii[0] as f32).min(most), 0.0, most, "px");
                out = out.child(ui.slider("properties-radius", "Corner radius", r, 0.0, W, |st, v, phase| {
                    edit_vector(st, phase, |s| {
                        if let Some(Shape::Rectangle { radii, .. }) = s.items.first_mut().map(|i| &mut i.shape) {
                            *radii = [v.round() as f64; 4];
                        }
                    });
                }));
            }
            Shape::Polygon { sides, .. } => {
                out = out.child(ui.slider("properties-sides", "Sides", Num::new(*sides as f32, 3.0, 24.0, ""), 5.0, W, |st, v, phase| {
                    edit_vector(st, phase, |s| {
                        if let Some(Shape::Polygon { sides, .. }) = s.items.first_mut().map(|i| &mut i.shape) {
                            *sides = v.round() as u32;
                        }
                    });
                }));
            }
            _ => {}
        }
    }
    let color = |p: &Paint| {
        let [r, g, b, a] = p.main_color();
        Rgba8::new(r, g, b, a)
    };
    let solid = |c: Rgba8| Paint::solid([c.r, c.g, c.b, 255]);
    let width = s.stroke.as_ref().map_or(0.0, |k| k.style.width as f32);
    let line = s.stroke.as_ref().map_or(Rgba8::black(), |k| color(&k.paint));
    out = out
        .child(params::color_row(ui, "properties-shape-fill", "Fill", color(&s.fill), move |st, c, phase| edit_vector(st, phase, |s| s.fill = solid(c))))
        .child(params::color_row(ui, "properties-shape-stroke", "Stroke", line, move |st, c, phase| {
            edit_vector(st, phase, |s| match &mut s.stroke {
                Some(k) => k.paint = solid(c),
                None => s.stroke = Some(ShapeStroke { style: StrokeStyle::default(), paint: solid(c) }),
            });
        }))
        .child(ui.slider("properties-stroke-width", "Stroke width", Num::new(width, 0.0, 200.0, "px").curve(2.0), 0.0, W, |st, v, phase| {
            edit_vector(st, phase, |s| {
                let w = v.round() as f64;
                match &mut s.stroke {
                    Some(k) => k.style.width = w,
                    None if w > 0.0 => {
                        s.stroke = Some(ShapeStroke { style: StrokeStyle { width: w, ..Default::default() }, paint: Paint::solid([0, 0, 0, 255]) })
                    }
                    None => {}
                }
            });
        }));
    if let Some(k) = &s.stroke {
        const ALIGN: [(Align, &str); 3] = [(Align::Inside, "Inside"), (Align::Center, "Center"), (Align::Outside, "Outside")];
        let now = ALIGN.iter().position(|a| a.0 == k.style.align).unwrap_or(1);
        out = out.child(ui.segmented("properties-stroke-align", &ALIGN.map(|a| a.1), now, W, |st, i| {
            edit_vector(st, Edit::End, |s| {
                if let (Some(k), Some(a)) = (&mut s.stroke, ALIGN.get(i)) {
                    k.style.align = a.0;
                }
            });
        }));
    }
    let more = |key: &'static str, name: &'static str, id: &'static str| {
        ui.btn(key, name, Button::Secondary).on_press(move |st: &mut AppState| {
            st.cmd(id);
        })
    };
    out.child(
        row()
            .gap(8.0)
            .child(more("properties-vector-fill", "Gradient fill…", "layer.shape.setFill"))
            .child(more("properties-vector-stroke", "Stroke settings…", "layer.shape.setStroke")),
    )
}

// ---- Type layers ----

const FONTS: [(TypeFont, &str); 4] =
    [(TypeFont::InterRegular, "Inter Regular"), (TypeFont::InterMedium, "Inter Medium"), (TypeFont::InterSemiBold, "Inter Semi Bold"), (TypeFont::JetBrainsMono, "JetBrains Mono")];

fn type_layer(ui: &Ui, l: &Layer) -> El {
    let link = ui.action_btn("properties-character", &icons::CHARACTER, "Character settings").on_press(|st: &mut AppState| st.show_panel(Panel::Character));
    let Some(spec) = ui.s.session().type_specs.get(&l.id) else {
        return col().w(W).gap(8.0).child(ui.paragraph("The text of this layer is not available. The layer has only pixels.", W)).child(link);
    };
    let id = l.id;
    let font = FONTS.iter().find(|f| f.0 == spec.font).map_or("Font", |f| f.1);
    let text = spec.text.lines().next().unwrap_or("");
    let edit = move |st: &mut AppState, phase: Edit, changed: bool, f: Box<dyn FnOnce(&mut rattlecraft_engine::text_engine::TypeLayerSpec)>| {
        st.edit("Edit type", phase, changed, move |s| {
            if let Some(t) = s.type_specs.get_mut(&id) {
                f(t);
            }
            s.rerasterize_type_layer(id);
        });
    };
    let size = Num::new(spec.size_px, 6.0, 400.0, "px").step(1.0, 1).curve(2.0);
    col()
        .w(W)
        .gap(6.0)
        .child(ui.prop_row("Text", ui.label(measure::fit(text, W - 60.0, 12.0, 450.0))))
        .child(ui.prop_row("Font", ui.label(font)))
        .child(ui.slider("properties-type-size", "Size", size, 48.0, W, move |st, v, phase| {
            let changed = st.session().type_specs.get(&id).is_some_and(|t| t.size_px != v);
            edit(st, phase, changed, Box::new(move |t| t.size_px = v));
        }))
        .child(params::color_row(ui, "properties-type-color", "Color", spec.color, move |st, c, phase| {
            let changed = st.session().type_specs.get(&id).is_some_and(|t| t.color != c);
            edit(st, phase, changed, Box::new(move |t| t.color = c));
        }))
        .child(link)
}

// ---- Smart objects ----

fn smart_object(ui: &Ui, l: &Layer) -> El {
    let state = &ui.s.session().v5.smart;
    let Ok(o) = state.object(l.id) else {
        return ui.paragraph("The content of this smart object is not available. Rasterize the layer to change its pixels.", W);
    };
    let mut out = col().w(W).gap(6.0);
    if let Some(src) = state.sources.get(&o.source) {
        out = out
            .child(ui.prop_row("Source", ui.label(measure::fit_middle(&src.name, W - 70.0, 12.0, 450.0))))
            .child(ui.prop_row("Source size", ui.label(format!("{} × {} px", src.w, src.h))));
        if let Some(link) = src.link() {
            out = out.child(ui.prop_row("Linked file", ui.label(measure::fit_middle(&link.path, W - 90.0, 12.0, 450.0))));
        }
    }
    out = out.child(
        row()
            .w(W)
            .gap(8.0)
            .child(ui.btn("properties-smart-edit", "Edit contents", Button::Secondary).on_press(|st: &mut AppState| {
                st.cmd("layer.smartObjects.editContents");
            }))
            .child(ui.btn("properties-smart-reset", "Reset transform", Button::Quiet).on_press(|st: &mut AppState| {
                st.cmd("layer.smartObjects.resetTransform");
            })),
    );
    let on = o.filters.enabled;
    out = out.child(if o.filters.filters.is_empty() {
        ui.section("Smart filters")
    } else {
        ui.switch_row("properties-filters", "Smart filters", on, |st, on| {
            st.apply("layer.smartFilters.toggleAll", &json!({ "enabled": on }));
        })
    });
    if o.filters.filters.is_empty() {
        out = out.child(ui.paragraph("Use a command of the Filter menu. The filter stays editable.", W));
    }
    // The last filter works on the result of the filters before it, so it is at the top.
    for (i, f) in o.filters.filters.iter().enumerate().rev() {
        out = out.child(smart_filter(ui, i, f, on));
    }
    out
}

fn smart_filter(ui: &Ui, i: usize, f: &smart::filters::SmartFilter, stack_on: bool) -> El {
    let open = ui.s.panels.properties.filter == Some(i);
    let enabled = f.enabled;
    let color = if enabled && stack_on { ui.t.text } else { ui.t.text3 };
    let (eye, eye_name) = if enabled { (&icons::EYE, "Hide the filter") } else { (&icons::EYE_OFF, "Show the filter") };
    let head = row()
        .w(W)
        .h(32.0)
        .gap(4.0)
        .items_center()
        .child(ui.icon_btn_sm(format!("properties-filter-{i}-eye"), eye, eye_name, Look::Idle).on_press(move |st: &mut AppState| {
            st.apply("layer.smartObjects.toggleFilter", &json!({ "index": i, "enabled": !enabled }));
        }))
        .child(
            row()
                .key(format!("properties-filter-{i}"))
                .role("button")
                .help(if open { "Close the settings of the filter" } else { "Open the settings of the filter" })
                .w(W - 64.0)
                .h(28.0)
                .px(6.0)
                .radius(size::R_FIELD)
                .items_center()
                .hover(ui.t.control)
                .hit()
                .on_press(move |st: &mut AppState| st.panels.properties.filter = (!open).then_some(i))
                .child(ui.text(measure::fit(&f.label, W - 80.0, 12.0, 450.0), TY, color)),
        )
        .child(ui.icon_btn_sm(format!("properties-filter-{i}-delete"), &icons::TRASH, "Delete the filter", Look::Idle).on_press(move |st: &mut AppState| {
            st.panels.properties.filter = None;
            st.apply("layer.smartObjects.removeFilter", &json!({ "index": i }));
        }));
    if !open {
        return head;
    }
    // One command for each finished change. The engine draws all filters again, so a drag shows only its last value.
    let edit = move |st: &mut AppState, p: Value| {
        let mut p = p;
        p["index"] = json!(i);
        st.apply("layer.smartFilters.edit", &p);
    };
    let specs = smart::filter_params(&f.id);
    let names: Vec<&str> = BLEND_MODES.iter().map(|b| b.1).collect();
    let mode = BLEND_MODES.iter().position(|b| b.0 == f.blend).unwrap_or(0);
    col()
        .w(W)
        .gap(6.0)
        .child(head)
        .child(params::controls(ui, &format!("properties-filter-{i}-value"), specs, &f.values, W, move |st, key, v, phase| {
            if phase == Edit::End {
                edit(st, json!({ "values": { key: v } }));
            }
        }))
        .child(params::choice(ui, &format!("properties-filter-{i}-blend"), "Blend mode", &names, mode, W, move |st, m| {
            if let Some(b) = BLEND_MODES.get(m) {
                edit(st, json!({ "blend": blend::name(b.0) }));
            }
        }))
        .child(ui.slider(&format!("properties-filter-{i}-opacity"), "Opacity", Num::percent(f.opacity), 100.0, W, move |st, v, phase| {
            if phase == Edit::End {
                edit(st, json!({ "opacity": v }));
            }
        }))
}

// ---- Masks ----

fn masks(ui: &Ui, l: &Layer) -> El {
    let mut out = col().w(W).gap(6.0);
    out = out.child(if l.has_mask {
        let on = l.flags.mask_enabled;
        ui.switch_row("properties-mask", "Layer mask", on, |st, on| toggle(st, "Layer mask", move |l| l.flags.mask_enabled = on))
    } else {
        row().w(W).h(32.0).items_center().justify_between().child(ui.text("Layer mask", TY_MED, ui.t.text)).child(
            ui.icon_btn_sm("properties-mask-add", &icons::PLUS, "Add a layer mask", Look::Idle).on_press(|st: &mut AppState| {
                st.cmd("layer.layerMask.revealAll");
            }),
        )
    });
    let slider = |key: &str, name: &str, which: MaskValue| {
        let v = mask_value(ui.s, l.id, which);
        let (num, default) = match which {
            MaskValue::Density | MaskValue::VectorDensity => (Num::percent(v), 100.0),
            _ => (Num::new(v, 0.0, 250.0, "px").step(1.0, 1).curve(2.0), 0.0),
        };
        ui.slider(key, name, num, default, W, move |st, v, phase| edit_mask(st, which, v, phase))
    };
    if l.has_mask {
        let mut buttons = row().w(W).gap(4.0).child(ui.btn("properties-mask-invert", "Invert", Button::Secondary).on_press(|st: &mut AppState| {
            st.cmd("layer.layerMask.invert");
        }));
        if l.kind == LayerKind::Raster {
            buttons = buttons.child(ui.btn("properties-mask-apply", "Apply", Button::Secondary).on_press(apply_mask));
        }
        out = out.child(slider("properties-mask-density", "Density", MaskValue::Density)).child(slider("properties-mask-feather", "Feather", MaskValue::Feather)).child(
            buttons.child(ui.btn("properties-mask-delete", "Delete", Button::Quiet).on_press(|st: &mut AppState| {
                st.cmd("layer.layerMask.delete");
            })),
        );
    }
    if ui.s.session().vector_masks.contains_key(&l.id) {
        out = out
            .child(ui.section("Vector mask"))
            .child(slider("properties-vector-density", "Density", MaskValue::VectorDensity))
            .child(slider("properties-vector-feather", "Feather", MaskValue::VectorFeather))
            .child(row().w(W).child(ui.btn("properties-vector-delete", "Delete", Button::Quiet).on_press(|st: &mut AppState| {
                st.cmd("layer.vectorMask.delete");
            })));
    }
    out
}

// ---- Scenes and tests ----

/// Adds an adjustment layer above the active layer and changes some of its values.
fn adjusted(st: &mut AppState, id: &str, values: &[(&'static str, Value)]) {
    st.apply(id, &json!({ "clip": false }));
    for (key, v) in values.iter().cloned() {
        adjust::edit_layer(
            st,
            Edit::End,
            Box::new(move |m| {
                adjust::set_value(m, key, v);
            }),
        );
    }
    st.show_panel(Panel::Properties);
}

fn select_kind(st: &mut AppState, kind: LayerKind) -> bool {
    let at = st.session().doc.layers.iter().position(|l| l.kind == kind);
    if let Some(i) = at {
        st.select_layer(i);
    }
    at.is_some()
}

pub fn scenes() -> Vec<Scene> {
    vec![
        ("properties-curves", |s| adjusted(s, "layer.newAdjustmentLayer.curves", &[])),
        ("properties-levels", |s| adjusted(s, "layer.newAdjustmentLayer.levels", &[])),
        ("properties-hue-saturation", |s| {
            adjusted(s, "layer.newAdjustmentLayer.hueSaturation", &[("hue", json!(-18)), ("saturation", json!(24))]);
        }),
        ("properties-vector", |s| {
            select_kind(s, LayerKind::Shape);
            s.run_now("layer.shape.setStroke", json!({"width": 6, "color": "#fff2c0", "align": "outside"}));
        }),
        ("properties-shape", |s| {
            select_kind(s, LayerKind::Shape);
            s.show_panel(Panel::Properties);
        }),
        ("properties-type", |s| {
            select_kind(s, LayerKind::Text);
            s.show_panel(Panel::Properties);
        }),
        ("properties-smart-object", |s| {
            select_kind(s, LayerKind::Raster);
            s.apply("layer.smartObjects.convertToSmartObject", &json!({}));
            s.apply("layer.smartObjects.addFilter", &json!({ "filter": "gaussianBlur", "param": 6 }));
            s.show_panel(Panel::Properties);
        }),
        ("properties-mask", |s| {
            select_kind(s, LayerKind::Raster);
            s.apply("layer.layerMask.revealAll", &json!({}));
            s.show_panel(Panel::Properties);
        }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AppState {
        AppState::new(true)
    }

    #[test]
    fn a_vector_shape_has_its_own_settings() {
        let mut st = AppState::new(true);
        assert!(select_kind(&mut st, LayerKind::Shape));
        let steps = st.session().past.len();
        // This command makes a complete vector shape.
        assert!(st.run_now("layer.shape.setStroke", json!({"width": 3, "color": "#00ff00"})));
        let shape = |st: &AppState| st.session().v5.vector.shapes[&st.active_layer().unwrap().id].clone();
        let id = st.active_layer().unwrap().id;
        edit_vector(&mut st, Edit::Begin, |_| {});
        for w in [90.0, 80.0] {
            edit_vector(&mut st, Edit::Change, |s| set_box(s, |b| b[2] = w));
        }
        edit_vector(&mut st, Edit::End, |s| set_box(s, |b| b[2] = 70.0));
        assert_eq!(st.session().past.len(), steps + 2, "one drag is one undo step");
        let bounds = |st: &AppState| shape(st).path().unwrap().bounds().unwrap();
        assert!((bounds(&st).w() - 70.0).abs() < 1e-6);
        assert_eq!(shape(&st).stroke.as_ref().unwrap().style.width, 3.0);
        // The Move tool changes the offset. The next change starts at the new place.
        let x = bounds(&st).x0;
        let i = st.session().doc.find_layer_index(id).unwrap();
        st.session_mut().doc.layers[i].offset_x += 25;
        edit_vector(&mut st, Edit::End, |s| s.fill = Paint::solid([1, 2, 3, 255]));
        assert!((bounds(&st).x0 - x - 25.0).abs() < 1e-6);
        assert_eq!(shape(&st).fill.main_color(), [1, 2, 3, 255]);
    }

    #[test]
    fn a_shape_changes_in_one_step() {
        let mut st = state();
        assert!(select_kind(&mut st, LayerKind::Shape));
        let steps = st.session().past.len();
        edit_shape(&mut st, Edit::Begin, |_| {});
        for w in [50.0, 60.0, 70.0] {
            edit_shape(&mut st, Edit::Change, |s| s.w = w as u32);
        }
        edit_shape(&mut st, Edit::End, |s| s.w = 70);
        assert_eq!(st.active_layer().unwrap().shape.w, 70);
        assert_eq!(st.session().past.len(), steps + 1);
    }

    #[test]
    fn a_field_moves_the_visible_pixels() {
        let mut st = state();
        for kind in [LayerKind::Shape, LayerKind::Text] {
            assert!(select_kind(&mut st, kind));
            let id = st.active_layer_id().unwrap();
            move_to(&mut st, 0, 40.0, Edit::End);
            assert_eq!(st.layer_bounds(id).unwrap().x, 40.0, "{kind:?}");
        }
    }

    #[test]
    fn a_position_field_keeps_the_mask_during_a_long_change() {
        let mut st = state();
        assert!(select_kind(&mut st, LayerKind::Raster));
        assert!(st.run_now("layer.new.layer", json!({})));
        st.apply("select.rect", &json!({"x": 20, "y": 30, "w": 80, "h": 50}));
        st.apply("edit.fill", &json!({}));
        assert!(st.run_now("layer.layerMask.revealSelection", json!({})));
        let mask = st.active_layer().unwrap().mask.data.clone();
        let steps = st.session().past.len();
        move_to(&mut st, 0, 20.0, Edit::Begin);
        for x in [-60.0, -4000.0, 4000.0, 90.0] {
            move_to(&mut st, 0, x, Edit::Change);
        }
        assert_ne!(st.active_layer().unwrap().mask.data, mask, "the mask moves");
        move_to(&mut st, 0, 20.0, Edit::End);
        assert!(st.active_layer().unwrap().mask.data == mask, "the complete mask is back");
        assert_eq!(st.session().past.len(), steps + 1);
    }

    #[test]
    fn mask_values_and_apply() {
        let mut st = state();
        assert!(select_kind(&mut st, LayerKind::Raster));
        let id = st.active_layer_id().unwrap();
        st.apply("layer.layerMask.revealAll", &json!({}));
        edit_mask(&mut st, MaskValue::Density, 40.0, Edit::End);
        assert_eq!(mask_value(&st, id, MaskValue::Density), 40.0);
        let steps = st.session().past.len();
        apply_mask(&mut st);
        assert!(!st.active_layer().unwrap().has_mask);
        assert_eq!(st.session().past.len(), steps + 1);
    }

    #[test]
    fn a_fill_layer_changes_its_kind() {
        let mut st = state();
        st.apply("layer.newFillLayer.solidColor", &json!({ "color": [10, 20, 30] }));
        let next = FillSpec::LinearGradient { start: Rgba8::white(), end: Rgba8::new(0, 0, 0, 255), angle_deg: 30 };
        edit_fill(&mut st, Edit::End, next);
        let l = st.active_layer().unwrap();
        assert_eq!(l.kind, LayerKind::Fill);
        assert_eq!(shown_fill(&st, l), Some(next));
    }

    #[test]
    fn reset_gives_the_default_values() {
        let mut st = state();
        adjusted(&mut st, "layer.newAdjustmentLayer.hueSaturation", &[("hue", json!(30))]);
        let steps = st.session().past.len();
        reset(&mut st);
        let l = st.active_layer().unwrap();
        assert!(*adjust::of_layer(&st, l) == adjust::new("hueSaturation").unwrap());
        assert_eq!(st.session().past.len(), steps + 1);
    }
}
